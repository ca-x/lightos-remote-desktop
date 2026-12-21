use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use stream_scheduler::{FrameScheduler, LatencySamples, RateTarget, SchedulingStrategy};

use axum::{
    Router,
    body::Body,
    extract::{
        OriginalUri, Query, State, WebSocketUpgrade,
        ws::{CloseFrame, Message, WebSocket},
    },
    http::{HeaderMap, Request, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use display_control::{DisplayController, DisplayMode, DisplayOutput};
use futures_util::{SinkExt, Stream, StreamExt, stream::SplitSink};
use media_codec::{
    BackendPreference, CapabilityCache, EncoderBackend, EncoderFactory, EncoderRate,
    EncoderSettings, HardwareEncoders, RgbaScaler, SoftwareEncoders, VideoCodec, VideoEncoder,
    choose_h264_backend, fit_dimensions,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use subtle::ConstantTimeEq;
use tokio::{
    sync::{mpsc, watch},
    time::timeout,
};

use crate::{
    audio::{AudioCapture, AudioCaptureFactory, AudioFormat},
    audio_channel::{self, AudioHub},
    backend::{self, BackendKind, BackendReport, DesktopBackend, InputCommand, PendingPointerMove},
    clipboard::ImageUpload,
    config::Config,
    platform::{HostPlatform, HostSession, SessionLifecycle},
};

mod input_channel;
mod policy;
mod rtc;
#[cfg(all(test, target_os = "linux"))]
mod scaling_tests;
mod scene;
mod virtual_desktop;

static NEXT_CONNECTION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DesktopMode {
    Virtual,
    Physical,
}

// Negotiate before the first frame. WebRTC still uses the authenticated
// socket for signaling and control.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum VideoTransport {
    #[default]
    Auto,
    WebRtc,
    WebSocket,
}

#[derive(Default, Deserialize)]
struct DesktopRequest {
    #[serde(default)]
    video_transport: VideoTransport,
    desktop: Option<DesktopMode>,
    output: Option<String>,
    #[serde(default)]
    takeover: bool,
    #[serde(default)]
    standby: bool,
    initial_viewport: Option<String>,
}

impl DesktopRequest {
    fn initial_viewport(&self) -> Option<DisplayMode> {
        if self.desktop != Some(DesktopMode::Virtual) || self.output.is_some() {
            return None;
        }
        let (size, scale) = self.initial_viewport.as_deref()?.split_once('@')?;
        let (width, height) = size.split_once('x')?;
        let mode = DisplayMode {
            width: width.parse().ok()?,
            height: height.parse().ok()?,
            scale: match scale {
                "1" => 1.0,
                "2" if cfg!(target_os = "macos") => 2.0,
                _ => return None,
            },
        };
        mode.validate().ok()?;
        (mode.width.is_multiple_of(2) && mode.height.is_multiple_of(2)).then_some(mode)
    }
}

struct BrowserController {
    cancelled: tokio_util::sync::CancellationToken,
    target: Arc<Mutex<DesktopSelection>>,
}

struct DesktopSelection {
    desktop: DesktopMode,
    standby: bool,
    output: Option<String>,
}

#[derive(Deserialize)]
struct AudioRequest {
    session: u64,
    #[serde(default)]
    codec: AudioFormat,
}

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub backend: Arc<dyn DesktopBackend>,
    pub session: Arc<Mutex<Box<dyn SessionLifecycle>>>,
    host: Arc<dyn HostPlatform>,
    audio: Arc<dyn AudioCaptureFactory>,
    controller: Arc<AtomicBool>,
    browser_controller: Arc<tokio::sync::Mutex<Option<BrowserController>>>,
    input_failed: Arc<AtomicBool>,
    audio_hub: Arc<AudioHub>,
    cursor_hub: Arc<crate::cursor::Hub>,
    desktop: DesktopMode,
    standby: bool,
    output: Option<String>,
    outputs: Vec<DisplayOutput>,
    transient_backend: bool,
    displays: Arc<dyn DisplayController>,
    codec_capabilities: Arc<CapabilityCache>,
    physical_capabilities: Arc<Mutex<Option<PhysicalCapabilities>>>,
    virtual_desktop: Arc<virtual_desktop::VirtualDesktop>,
    #[cfg(test)]
    encode_pause: Option<Arc<EncodePause>>,
}

#[cfg(test)]
struct EncodePause {
    entered: tokio::sync::Notify,
    release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

struct PhysicalCapabilities {
    target_key: String,
    checked_at: Instant,
    result: Result<BackendReport, String>,
}

impl AppState {
    #[cfg(target_os = "linux")]
    pub fn new<B: DesktopBackend + 'static>(
        config: Config,
        backend: B,
        session: crate::session::Session,
    ) -> Self {
        Self::with_backend(config, Arc::new(backend), session)
    }
    #[cfg(target_os = "linux")]
    pub fn with_backend(
        config: Config,
        backend: Arc<dyn DesktopBackend>,
        session: crate::session::Session,
    ) -> Self {
        let context = crate::platform::linux::context(&config, backend, session);
        Self::with_host(config, context)
    }
    pub fn with_host(config: Config, context: HostSession) -> Self {
        let HostSession {
            backend,
            displays,
            lifecycle,
            audio,
            output,
            outputs,
        } = context;
        let audio: Arc<dyn AudioCaptureFactory> =
            Arc::new(crate::audio::SessionAudio::new(audio, backend.clone()));
        let desktop = if lifecycle.is_owned() {
            DesktopMode::Virtual
        } else {
            DesktopMode::Physical
        };
        let state = Self {
            codec_capabilities: Arc::new(CapabilityCache::default()),
            physical_capabilities: Arc::new(Mutex::new(None)),
            virtual_desktop: Arc::new(virtual_desktop::VirtualDesktop::default()),
            displays,
            config: Arc::new(config),
            backend,
            session: Arc::new(Mutex::new(lifecycle)),
            host: crate::platform::current(),
            audio,
            controller: Arc::new(AtomicBool::new(false)),
            browser_controller: Arc::new(tokio::sync::Mutex::new(None)),
            input_failed: Arc::new(AtomicBool::new(false)),
            audio_hub: Arc::new(AudioHub::default()),
            cursor_hub: Arc::new(crate::cursor::Hub::default()),
            desktop,
            standby: false,
            output,
            outputs,
            transient_backend: false,
            #[cfg(test)]
            encode_pause: None,
        };
        if desktop == DesktopMode::Virtual {
            state.virtual_desktop.retain(&state);
        }
        state
    }

    /// A failed input-release acknowledgement poisons every controller sharing
    /// this host, including connections using a transient physical backend.
    pub fn input_failed(&self) -> bool {
        self.input_failed.load(Ordering::Acquire)
    }

    pub fn shutdown_virtual_desktop(&self) {
        self.virtual_desktop.stop();
    }

    // Blocking probes use an explicit target and never open a consent dialog.
    fn probe_physical(
        &self,
        refresh: bool,
        cancelled: Option<&AtomicBool>,
    ) -> Result<BackendReport, String> {
        let target_key = self
            .host
            .physical_key(&self.config)
            .map_err(|error| error.to_string())?;
        if !refresh {
            let cache = self
                .physical_capabilities
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(cached) = cache.as_ref()
                && cached.target_key == target_key
                && cached.checked_at.elapsed() < Duration::from_secs(5)
            {
                return cached.result.clone();
            }
        }
        let result = self
            .host
            .probe_physical(&self.config, cancelled)
            .map_err(|error| format!("{error:#}"));
        *self
            .physical_capabilities
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(PhysicalCapabilities {
            target_key,
            checked_at: Instant::now(),
            result: result.clone(),
        });
        result
    }

    // The native virtual primary is leased by a viewer, not a second
    // login. Discovery must never attach a monitor or start a second capture.
    fn primary_options(displays: crate::platform::PrimaryDisplays) -> serde_json::Value {
        json!([
            {"mode":"virtual", "label":"虚拟桌面", "shared_session":true,
             "available":displays.virtual_supported,
             "reason":if displays.virtual_supported { "" } else { displays.unavailable_reason }},
            {"mode":"physical", "label":"物理桌面", "available":displays.physical,
             "reason":if displays.physical { "" } else { "未检测到物理显示器" }}
        ])
    }

    fn uses_viewport(&self) -> bool {
        self.desktop == DesktopMode::Physical || cfg!(any(windows, target_os = "macos"))
    }

    fn desktop_options(&self, physical: Result<BackendReport, String>) -> serde_json::Value {
        let reason = match &physical {
            Ok(report) => report
                .require_available()
                .err()
                .map(|error| error.to_string()),
            Err(error) => Some(error.clone()),
        };
        // A transient physical connection still belongs to the same service.
        // Its base configuration determines whether the retained virtual
        // desktop can be selected again.
        let virtual_available = self.host.supports_virtual(&self.config);
        #[cfg(target_os = "linux")]
        let standby = virtual_available
            && physical
                .as_ref()
                .is_ok_and(|report| report.selected == Some(BackendKind::X11))
            && crate::platform::linux::monitor_standby(&self.config, false).is_ok();
        #[cfg(not(target_os = "linux"))]
        let standby = false;
        let virtual_reason = if virtual_available {
            String::new()
        } else {
            self.host.virtual_unavailable_reason(&self.config)
        };
        json!([
            {"mode":"virtual","label":"虚拟桌面","available":virtual_available,"reason":virtual_reason,"standby_supported":standby},
            {"mode":"physical","label":"物理桌面","available":reason.is_none(),"reason":reason,"capabilities":physical.ok()}
        ])
    }

    fn select_desktop(
        mut self,
        request: DesktopRequest,
        cancelled: Arc<AtomicBool>,
        connection_id: u64,
        authorization: tokio::sync::oneshot::Sender<bool>,
    ) -> anyhow::Result<Self> {
        use anyhow::{Context, ensure};
        let started = Instant::now();
        let primary = self.host.primary_displays();
        let mut mode = request.desktop.unwrap_or(self.desktop);
        ensure!(
            !request.standby || (mode == DesktopMode::Virtual && request.output.is_none()),
            "显示器待机需要虚拟桌面"
        );
        self.standby = request.standby;
        if let Some(displays) = &primary {
            // A reconnect can carry the old physical output after hot-unplug.
            // Only confirmed absence triggers fallback, never a capture error.
            if !displays.physical {
                mode = DesktopMode::Virtual;
            }
            if mode == DesktopMode::Virtual {
                ensure!(
                    displays.virtual_supported,
                    "{}",
                    displays.unavailable_reason
                );
            }
        }
        if mode == DesktopMode::Physical
            && mode == self.desktop
            && self.backend.viewer_can_wake_display()
        {
            let deadline = Instant::now() + Duration::from_secs(4);
            let mut wake_sent = false;
            while !self.backend.is_stopped()
                && !cancelled.load(Ordering::Acquire)
                && Instant::now() < deadline
            {
                if !wake_sent {
                    wake_sent = self.backend.wake_display_for_viewer().is_ok();
                }
                if !self.backend.paused() && self.backend.frame_is_fresh(Duration::from_secs(5)) {
                    return Ok(self);
                }
                std::thread::park_timeout(Duration::from_millis(50));
            }
            anyhow::bail!(
                "系统锁屏画面暂不可用，请重新连接。 / The system lock screen is temporarily unavailable. Please reconnect."
            );
        }
        if mode == self.desktop
            && !request.standby
            && request.output.is_none()
            && !self.backend.is_deferred()
            && (mode == DesktopMode::Virtual || self.backend.frame_is_fresh(Duration::from_secs(5)))
        {
            return Ok(self);
        }
        if mode == DesktopMode::Virtual && primary.is_none() {
            let _ = authorization.send(false);
            self.virtual_desktop
                .acquire(self.host.as_ref(), &self.config, cancelled.clone())?
                .apply(&mut self);
            #[cfg(target_os = "linux")]
            if request.standby {
                ensure!(!cancelled.load(Ordering::Acquire), "连接已取消");
                crate::platform::linux::monitor_standby(&self.config, true)?;
            }
            return Ok(self);
        }
        let context = if mode == DesktopMode::Virtual {
            let _ = authorization.send(false);
            self.host
                .open_virtual_primary(
                    &self.config,
                    cancelled,
                    request.initial_viewport(),
                    request.standby,
                )
                .context("虚拟主屏初始化失败")?
        } else {
            self.host
                .open_physical(&self.config, request.output, cancelled, authorization)
                .context("物理桌面采集或输入初始化失败")?
        };
        let HostSession {
            backend,
            displays,
            lifecycle,
            audio,
            output,
            outputs,
        } = context;
        let audio: Arc<dyn AudioCaptureFactory> =
            Arc::new(crate::audio::SessionAudio::new(audio, backend.clone()));
        tracing::info!(connection_id, elapsed_ms = started.elapsed().as_millis() as u64, kind = ?backend.kind(), desktop = ?mode, "desktop capture and input ready");
        Ok(Self {
            codec_capabilities: self.codec_capabilities,
            physical_capabilities: self.physical_capabilities,
            virtual_desktop: self.virtual_desktop,
            displays,
            config: self.config,
            controller: self.controller,
            browser_controller: self.browser_controller,
            input_failed: self.input_failed,
            audio_hub: self.audio_hub,
            backend,
            cursor_hub: self.cursor_hub,
            session: Arc::new(Mutex::new(lifecycle)),
            host: self.host,
            audio,
            desktop: mode,
            standby: request.standby,
            output,
            outputs,
            transient_backend: true,
            #[cfg(test)]
            encode_pause: self.encode_pause,
        })
    }
}

// Only version the two immutable viewer resources. The index, workers,
// authorization responses and session data always go through the server.
static VIEWER_REVISION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    // Match manager/viewer.go independently of gzip metadata or compression level.
    digest.update(include_str!("../web/dist/app.js").as_bytes());
    digest.update([0]);
    digest.update(include_str!("../web/dist/style.css").as_bytes());
    format!("v={:x}", digest.finalize())
});

#[derive(Clone, Copy)]
struct ViewerAsset;

pub fn router(state: AppState) -> Router {
    let desktop = Router::new()
        .route(
            "/app.js",
            get(|headers: HeaderMap| async move {
                asset(
                    &headers,
                    include_str!("../web/dist/app.js"),
                    include_bytes!("../web/dist/app.js.gz"),
                    "text/javascript; charset=utf-8",
                )
            }),
        )
        .route(
            "/style.css",
            get(|headers: HeaderMap| async move {
                asset(
                    &headers,
                    include_str!("../web/dist/style.css"),
                    include_bytes!("../web/dist/style.css.gz"),
                    "text/css; charset=utf-8",
                )
            }),
        )
        .route("/ws", get(upgrade))
        .route("/viewer-input", get(crate::viewer_input::route))
        .route(
            "/video-worker.js",
            get(|headers: HeaderMap| async move {
                asset(
                    &headers,
                    include_str!("../web/dist/video-worker.js"),
                    include_bytes!("../web/dist/video-worker.js.gz"),
                    "text/javascript; charset=utf-8",
                )
            }),
        )
        .route(
            "/audio-worker.js",
            get(|headers: HeaderMap| async move {
                asset(
                    &headers,
                    include_str!("../web/dist/audio-worker.js"),
                    include_bytes!("../web/dist/audio-worker.js.gz"),
                    "text/javascript; charset=utf-8",
                )
            }),
        )
        .route(
            "/audio-worklet.js",
            get(|headers: HeaderMap| async move {
                asset(
                    &headers,
                    include_str!("../web/dist/audio-worklet.js"),
                    include_bytes!("../web/dist/audio-worklet.js.gz"),
                    "text/javascript; charset=utf-8",
                )
            }),
        )
        .route("/audio", get(upgrade_audio))
        .route("/cursor", get(upgrade_cursor))
        .route("/upload", get(upgrade_upload))
        .route("/clipboard", get(upgrade_clipboard))
        .route("/desktops", get(desktops));
    mount_desktop(desktop, &state.config.subfolder)
        .route_layer(middleware::from_fn_with_state(state.clone(), authenticate))
        .route("/healthz", get(health))
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}

fn mount_desktop<State: Clone + Send + Sync + 'static>(
    desktop: Router<State>,
    prefix: &str,
) -> Router<State> {
    let prefix = prefix.trim_matches('/');
    if prefix.is_empty() {
        return desktop.route("/", get(index));
    }
    let prefix = format!("/{prefix}");
    Router::new()
        .nest(&prefix, desktop)
        .route(&prefix, get(index))
        .route(&format!("{prefix}/"), get(index))
}

fn accepts_gzip(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value.split(',').any(|entry| {
                let mut parts = entry.trim().split(';');
                if !parts
                    .next()
                    .is_some_and(|name| name.trim().eq_ignore_ascii_case("gzip"))
                {
                    return false;
                }
                parts.all(|parameter| match parameter.trim().split_once('=') {
                    Some((name, quality)) if name.trim().eq_ignore_ascii_case("q") => quality
                        .trim()
                        .parse::<f32>()
                        .is_ok_and(|quality| quality > 0.0 && quality <= 1.0),
                    _ => true,
                })
            })
        })
}

fn asset(
    headers: &HeaderMap,
    content: &'static str,
    compressed: &'static [u8],
    mime: &'static str,
) -> Response {
    let compressed_response = accepts_gzip(headers);
    let mut response = if compressed_response {
        compressed.into_response()
    } else {
        content.into_response()
    };
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, mime.parse().unwrap());

    headers.insert(header::VARY, "Accept-Encoding".parse().unwrap());
    if compressed_response {
        headers.insert(header::CONTENT_ENCODING, "gzip".parse().unwrap());
    }
    response.extensions_mut().insert(ViewerAsset);
    response
}

async fn index(OriginalUri(uri): OriginalUri) -> Response {
    if !uri.path().ends_with('/') {
        return axum::response::Redirect::temporary(&format!("{}/", uri.path())).into_response();
    }
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        include_str!("../web/dist/index.html")
            .replace("__LIGHTOS_VERSION__", env!("CARGO_PKG_VERSION"))
            .replace("./app.js", &format!("./app.js?{}", *VIEWER_REVISION))
            .replace("./style.css", &format!("./style.css?{}", *VIEWER_REVISION)),
    )
        .into_response()
}

pub fn credentials_match(headers: &HeaderMap, username: &str, password: &str) -> bool {
    let Some(encoded) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Basic "))
        .filter(|value| value.len() <= 8192)
    else {
        return false;
    };
    let Ok(decoded) = STANDARD.decode(encoded) else {
        return false;
    };
    let Some(separator) = decoded.iter().position(|byte| *byte == b':') else {
        return false;
    };
    let user_ok = decoded[..separator].ct_eq(username.as_bytes());
    let password_ok = decoded[separator + 1..].ct_eq(password.as_bytes());
    bool::from(user_ok & password_ok)
}

async fn authenticate(
    State(state): State<AppState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    if !credentials_match(
        request.headers(),
        &state.config.username,
        &state.config.password,
    ) {
        return (
            StatusCode::UNAUTHORIZED,
            [(
                header::WWW_AUTHENTICATE,
                "Basic realm=\"LightOS remote desktop\", charset=\"UTF-8\"",
            )],
            "Authentication required",
        )
            .into_response();
    }
    next.run(request).await
}

async fn security_headers(request: Request<Body>, next: Next) -> Response {
    let uri = request.uri();
    let versioned_asset = matches!(uri.path().rsplit('/').next(), Some("app.js" | "style.css"))
        && uri.query() == Some(VIEWER_REVISION.as_str());
    let mut response = next.run(request).await;
    let cache = if versioned_asset
        && response.status() == StatusCode::OK
        && response.extensions().get::<ViewerAsset>().is_some()
    {
        "private, max-age=31536000, immutable"
    } else {
        "no-store"
    };
    for (name, value) in [
        ("cache-control", cache),
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "SAMEORIGIN"),
        ("referrer-policy", "no-referrer"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; worker-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' blob: data:; frame-ancestors 'self'; base-uri 'none'; form-action 'none'",
        ),
    ] {
        response.headers_mut().insert(
            axum::http::HeaderName::from_static(name),
            axum::http::HeaderValue::from_static(value),
        );
    }
    response
}

async fn health(State(state): State<AppState>) -> impl IntoResponse {
    let ready = !state.backend.is_stopped()
        && (state.backend.is_deferred()
            || state.backend.viewer_can_wake_display()
            || (!state.backend.paused() && state.backend.capture_healthy(Duration::from_secs(5))))
        && state
            .session
            .lock()
            .is_ok_and(|mut session| session.healthy());
    (
        if ready {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        axum::Json(
            json!({"native":true,"ready":ready,"controller_connected":state.controller.load(Ordering::Acquire),"input_release_failed":state.input_failed.load(Ordering::Acquire),"requires_consent":state.backend.is_deferred() && state.backend.kind()==crate::backend::BackendKind::Portal && !state.config.on_demand_desktops(),"desktop_backend":state.backend.kind(),"pid":std::process::id(),"transport":"websocket","video_codecs":state.codec_capabilities.snapshot().iter().filter(|c| c.available).map(|c| c.codec).collect::<Vec<_>>(),"codec_probe_complete":state.codec_capabilities.initialized()}),
        ),
    )
}

async fn desktops(State(state): State<AppState>) -> impl IntoResponse {
    let selected = state
        .browser_controller
        .lock()
        .await
        .as_ref()
        .filter(|owner| !owner.cancelled.is_cancelled())
        .map(|owner| {
            owner
                .target
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .desktop
        });
    let default = state.desktop;
    let fallback = state.clone();
    let result = tokio::task::spawn_blocking(move || {
        if let Some(displays) = state.host.primary_displays() {
            let current = selected.unwrap_or(if !displays.physical && displays.virtual_supported {
                DesktopMode::Virtual
            } else {
                default
            });
            let outputs = if displays.physical && current != DesktopMode::Virtual {
                state
                    .host
                    .physical_displays(&state.config)
                    .and_then(|d| d.outputs())
            } else {
                Ok(Vec::new())
            };
            return (current, AppState::primary_options(displays), outputs);
        }
        // Refresh is explicit user discovery; ready messages may reuse this short-lived result.
        let physical = state.probe_physical(true, None);
        let options = state.desktop_options(physical.clone());
        let outputs = (|| -> anyhow::Result<Vec<DisplayOutput>> {
            let selection = physical.map_err(anyhow::Error::msg)?;
            selection.require_available()?;
            if selection.requires_consent() {
                return Ok(Vec::new());
            }
            state.host.physical_displays(&state.config)?.outputs()
        })();
        (selected.unwrap_or(state.desktop), options, outputs)
    })
    .await;
    let (current, options, outputs, reason) = match result {
        Ok((current, options, Ok(outputs))) => (current, options, outputs, None),
        Ok((current, options, Err(error))) => {
            (current, options, Vec::new(), Some(error.to_string()))
        }
        Err(_) => (
            default,
            fallback.desktop_options(Err("显示器检测失败".to_owned())),
            Vec::new(),
            Some("显示器检测失败".to_owned()),
        ),
    };
    axum::Json(json!({"current":current,"desktops":options,"outputs":outputs,"reason":reason}))
}

pub fn origin_allowed(headers: &HeaderMap) -> bool {
    let Some(host) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    (origin == format!("https://{host}") || origin == format!("http://{host}"))
        && !headers
            .get("sec-fetch-site")
            .is_some_and(|value| value == "cross-site")
}

struct ControllerLease {
    state: AppState,
}

impl ControllerLease {
    async fn release(self) -> bool {
        // Worker joins must not block the async socket executor. The lease's
        // Drop keeps the controller gate until its input workers have stopped.
        let failed = self.state.input_failed.clone();
        tokio::task::spawn_blocking(move || drop(self))
            .await
            .is_ok()
            && !failed.load(Ordering::Acquire)
    }
}

impl Drop for ControllerLease {
    fn drop(&mut self) {
        self.state.audio_hub.stop();
        let released = if self.state.transient_backend {
            self.state.backend.finish_input()
        } else {
            self.state.backend.release_input()
        };
        if !released {
            self.state.input_failed.store(true, Ordering::Release);
            tracing::error!(
                "input release unacknowledged; barring controllers until host recovery"
            );
        }
        if self.state.transient_backend || !released {
            self.state.backend.stop();
        }
        if released && !self.state.input_failed() {
            self.state.controller.store(false, Ordering::Release);
        }
    }
}

async fn upgrade(
    State(state): State<AppState>,
    Query(mut request): Query<DesktopRequest>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !origin_allowed(&headers) {
        return (StatusCode::FORBIDDEN, "Same-origin WebSocket required").into_response();
    }
    let connection_id = NEXT_CONNECTION.fetch_add(1, Ordering::Relaxed);
    let mode = request.desktop.unwrap_or(state.desktop);
    let transport = request.video_transport;
    let started = Instant::now();
    tracing::info!(connection_id, desktop = ?mode, "desktop connection accepted");
    upgrade
        .max_message_size(128 * 1024)
        .max_frame_size(128 * 1024)
        .on_upgrade(move |mut socket| async move {
            // Serialize browser admission through the entire release barrier.
            // Never clear the shared controller gate on behalf of its owner.
            let mut owner = state.browser_controller.lock().await;
            let occupied = state.controller.load(Ordering::Acquire);
            let browser_active = owner.as_ref().is_some_and(|controller| !controller.cancelled.is_cancelled());
            // Opening the same desktop in a fresh window has no source choice
            // yet. Explicit takeover continues the actual previous selection,
            // not the host's default (which may be a locked physical desktop).
            if occupied && browser_active && request.takeover && request.desktop.is_none() {
                let target = owner.as_ref().unwrap().target.lock().unwrap_or_else(|error| error.into_inner());
                request.desktop = Some(target.desktop);
                request.standby = target.standby;
                // Virtual display names are private to the outgoing lease.
                if target.desktop == DesktopMode::Virtual {
                    request.output = None;
                } else if request.output.is_none() {
                    request.output = target.output.clone();
                }
            }
            let failure = if state.input_failed() {
                Some(json!({"type":"error", "message":"Input release failed. Restart the remote desktop service before reconnecting.", "retryable":false}))
            } else if occupied && (!request.takeover || !browser_active) {
                Some(json!({"type":"controller_busy", "takeover_available":browser_active}))
            } else {
                if occupied {
                    owner.as_ref().unwrap().cancelled.cancel();
                }
                let released = timeout(Duration::from_secs(15), async {
                    while state.controller.load(Ordering::Acquire) && !state.input_failed() {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                }).await.is_ok();
                if !released || state.input_failed() || state.controller
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err() {
                    Some(json!({"type":"error", "message":"Could not release the previous connection. Try again or restart the remote desktop service.", "retryable":false}))
                } else {
                    None
                }
            };
            if let Some(failure) = failure {
                drop(owner);
                let _ = timeout(Duration::from_secs(1), socket.send(Message::Text(failure.to_string().into()))).await;
                let _ = timeout(Duration::from_secs(1), socket.close()).await;
                return;
            }
            let takeover = tokio_util::sync::CancellationToken::new();
            let _controller_finished = takeover.clone().drop_guard();
            let selected_target = Arc::new(Mutex::new(DesktopSelection {
                desktop: request.desktop.unwrap_or(state.desktop),
                standby: request.standby,
                output: request.output.clone(),
            }));
            *owner = Some(BrowserController { cancelled: takeover.clone(), target: selected_target.clone() });
            drop(owner);
            let mut lease = ControllerLease { state: state.clone() };
            // Probe only the encoders, in parallel with desktop startup. The
            // authorized controller still owns all capture and frame delivery.
            let codecs = state.codec_capabilities.clone();
            tokio::spawn(async move { codecs.capabilities(HardwareEncoders::discover()).await; });
            let cancelled = Arc::new(AtomicBool::new(false));
            let initialize_cancelled = cancelled.clone();
            let (authorization, mut authorization_notice) = tokio::sync::oneshot::channel();
            let mut initialize = tokio::task::spawn_blocking(move || {
                let selected = state.select_desktop(request, initialize_cancelled, connection_id, authorization)?;
                *selected_target.lock().unwrap_or_else(|error| error.into_inner()) = DesktopSelection {
                    desktop: selected.desktop,
                    standby: selected.standby,
                    output: selected.output.clone(),
                };
                Ok::<_, anyhow::Error>(selected)
            });
            let mut awaiting_authorization = true;
            let result = loop {
                tokio::select! {
                    biased;
                    _ = takeover.cancelled() => {
                        let _ = timeout(Duration::from_secs(1), socket.send(Message::Text(json!({"type":"controller_replaced"}).to_string().into()))).await;
                        break None;
                    },
                    result = &mut initialize => break Some(result),
                    notice = &mut authorization_notice, if awaiting_authorization => {
                        awaiting_authorization = false;
                        if let Ok(requires_consent) = notice {
                            let message = Message::Text(json!({"type":"desktop_initializing", "requires_consent":requires_consent}).to_string().into());
                            if !matches!(timeout(Duration::from_secs(1), socket.send(message)).await, Ok(Ok(()))) {
                                break None;
                            }
                        }
                    },
                    _ = startup_disconnect(&mut socket) => break None,
                }
            };
            let Some(result) = result else {
                cancelled.store(true, Ordering::Release);
                let _ = timeout(Duration::from_secs(1), socket.close()).await;
                let result = initialize.await;
                let virtual_desktop = lease.state.virtual_desktop.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    drop(result);
                    virtual_desktop.discard_cancelled_startup(&cancelled);
                }).await;
                takeover.cancel();
                lease.release().await;
                tracing::info!(connection_id, elapsed_ms = started.elapsed().as_millis() as u64, "desktop initialization cancelled; controller released");
                return;
            };
            match result {
                Ok(Ok(selected)) => {
                    lease.state = selected.clone();
                    let end = connection(socket, selected, connection_id, started, takeover.clone(), transport).await;
                    takeover.cancel();
                    let released = lease.release().await;
                    tracing::info!(connection_id, "desktop controller released");
                    if let Some(mut end) = end {
                        if end.release_requested && released {
                            let acknowledgement = Message::Text(json!({"type":"released"}).to_string().into());
                            let _ = timeout(Duration::from_secs(1), end.writer.send(acknowledgement)).await;
                        }
                        if end.replaced {
                            let _ = timeout(Duration::from_secs(1), end.writer.send(Message::Close(Some(CloseFrame {
                                code: 4001,
                                reason: "Controller replaced".into(),
                            })))).await;
                        }
                        let close = timeout(Duration::from_secs(1), end.writer.close()).await;
                        tracing::info!(connection_id, flushed = matches!(close, Ok(Ok(()))), "desktop close handshake");
                    }
                    return;
                }
                result => {
                    let error = match result {
                        Ok(Err(error)) => format!("{error:#}"),
                        _ => "桌面连接失败".to_owned(),
                    };
                    tracing::warn!(connection_id, %error, elapsed_ms = started.elapsed().as_millis() as u64, "desktop initialization failed");
                    let failure = Message::Text(json!({"type":"error", "message":error, "retryable":false}).to_string().into());
                    let _ = timeout(Duration::from_secs(3), socket.send(failure)).await;
                    let _ = timeout(Duration::from_secs(1), socket.close()).await;
                }
            }
            takeover.cancel();
            lease.release().await;
            tracing::info!(connection_id, "desktop controller released");
        })
}

async fn startup_disconnect(socket: &mut WebSocket) {
    loop {
        match socket.next().await {
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => {
                if !matches!(
                    timeout(Duration::from_secs(1), socket.flush()).await,
                    Ok(Ok(()))
                ) {
                    return;
                }
            }
            Some(Ok(Message::Text(_) | Message::Binary(_))) => {}
            _ => return,
        }
    }
}

#[derive(Deserialize)]
struct CursorRequest {
    session: String,
}
async fn upgrade_cursor(
    State(state): State<AppState>,
    Query(request): Query<CursorRequest>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !origin_allowed(&headers) {
        return (StatusCode::FORBIDDEN, "Same-origin WebSocket required").into_response();
    }
    let Some(lease) = state.cursor_hub.attach(&request.session) else {
        return (StatusCode::CONFLICT, "Cursor session unavailable").into_response();
    };
    upgrade
        .max_message_size(1024)
        .on_upgrade(move |socket| crate::cursor::connection(socket, lease))
}
async fn upgrade_upload(
    State(state): State<AppState>,
    Query(request): Query<CursorRequest>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !origin_allowed(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(lease) = state.cursor_hub.attach_upload(&request.session) else {
        return StatusCode::CONFLICT.into_response();
    };
    upgrade
        .max_frame_size(64 * 1024)
        .max_message_size(64 * 1024)
        .on_upgrade(move |socket| crate::uploads::connection(socket, lease))
}
async fn upgrade_clipboard(
    State(mut state): State<AppState>,
    Query(request): Query<CursorRequest>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !origin_allowed(&headers) {
        return (StatusCode::FORBIDDEN, "Same-origin WebSocket required").into_response();
    }
    let Some(lease) = state.cursor_hub.attach_clipboard(&request.session) else {
        return (StatusCode::CONFLICT, "Clipboard session unavailable").into_response();
    };
    state.backend = lease.backend();
    upgrade
        .max_message_size(96 * 1024)
        .max_frame_size(96 * 1024)
        .on_upgrade(move |socket| crate::clipboard::connection(socket, lease, state))
}

async fn upgrade_audio(
    State(state): State<AppState>,
    Query(request): Query<AudioRequest>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !origin_allowed(&headers) {
        return (StatusCode::FORBIDDEN, "Same-origin WebSocket required").into_response();
    }
    let Some(lease) = state.audio_hub.attach(request.session) else {
        return (
            StatusCode::CONFLICT,
            "Audio session unavailable or already connected",
        )
            .into_response();
    };
    if !state.config.audio || !lease.available() {
        return (StatusCode::CONFLICT, "Audio unavailable").into_response();
    }
    upgrade
        .max_message_size(1024)
        .max_frame_size(1024)
        .on_upgrade(move |socket| audio_channel::connection(socket, lease, request.codec))
}

struct ConnectionEnd {
    writer: SplitSink<WebSocket, Message>,
    release_requested: bool,
    replaced: bool,
}

async fn connection(
    socket: WebSocket,
    state: AppState,
    connection_id: u64,
    connection_started: Instant,
    takeover: tokio_util::sync::CancellationToken,
    transport: VideoTransport,
) -> Option<ConnectionEnd> {
    let (mut writer, reader) = socket.split();
    // Cover readiness probes as well as the streaming loop: a forgotten
    // window may still be waiting for capabilities when it is taken over.
    let result = tokio::select! {
        biased;
        _ = takeover.cancelled() => None,
        result = stream_connection(&mut writer, reader, state, connection_id, connection_started, transport) => Some(result),
    };
    if result.is_none() {
        let _ = timeout(
            Duration::from_secs(1),
            writer.send(Message::Text(
                json!({"type":"controller_replaced"}).to_string().into(),
            )),
        )
        .await;
    }
    Some(ConnectionEnd {
        writer,
        release_requested: result.flatten().unwrap_or(false),
        replaced: result.is_none(),
    })
}

async fn stream_connection(
    writer: &mut SplitSink<WebSocket, Message>,
    reader: futures_util::stream::SplitStream<WebSocket>,
    state: AppState,
    connection_id: u64,
    connection_started: Instant,
    transport: VideoTransport,
) -> Option<bool> {
    let (control_tx, mut controls) = mpsc::channel(16);
    let (pacing_tx, mut pacing) =
        watch::channel(FrameScheduler::new(state.config.fps).expect("validated frame rate"));
    let mut frames = state.backend.frames();
    // A locked host can finish waking the display before its first frame.
    // Wait for the authorized surface instead of dropping the WebSocket.
    // Do not accept any controller input while its geometry is unknown.
    if frames.borrow().is_none() && state.backend.viewer_can_wake_display() {
        let first = frames.wait_for(|slot| slot.is_some());
        if !matches!(timeout(Duration::from_secs(4), first).await, Ok(Ok(_))) {
            let message = json!({"type":"error","message":"系统锁屏画面暂不可用，请重新连接。 / The system lock screen is temporarily unavailable. Please reconnect."});
            let _ = timeout(
                STREAM_WRITE_TIMEOUT,
                writer.send(Message::Text(message.to_string().into())),
            )
            .await;
            return None;
        }
    }
    let (width, height) = frames
        .borrow()
        .as_ref()
        .map(|frame| (frame.width, frame.height))?;
    let audio_available = state.config.audio && state.audio.available();
    let audio_source = audio_available.then_some("available");
    let audio_session = state.config.audio.then(|| {
        let backend = state.backend.clone();
        state.audio_hub.start(
            state.audio.clone(),
            Arc::new(move || {
                (!backend.audio_paused() && !backend.is_stopped()).then(|| backend.privacy_epoch())
            }),
        )
    });
    // The base physical backend can outlive a controller. Reset when this
    // stream is cancelled too, including takeover during a pending resize.
    struct RestoreDisplay(Arc<dyn DisplayController>);
    impl Drop for RestoreDisplay {
        fn drop(&mut self) {
            self.0.restore();
        }
    }
    let _restore = RestoreDisplay(state.displays.clone());
    let setup_ms = connection_started.elapsed().as_millis() as u64;
    let discovery = state.clone();
    let mut menu = tokio::task::spawn_blocking(move || {
        discovery
            .host
            .primary_displays()
            .map(AppState::primary_options)
            .unwrap_or_else(|| discovery.desktop_options(discovery.probe_physical(false, None)))
    });
    let display_capabilities = state.displays.capabilities().await;
    let display_ms = connection_started.elapsed().as_millis() as u64 - setup_ms;
    let cursor_scope = state.cursor_hub.start(state.backend.clone());
    let clipboard_cancellation = cursor_scope.cancellation();
    let (rtc_input, ingress, mut input_ack) = input_channel::pair();
    let receive = receive_commands(
        reader,
        state.backend.input(),
        control_tx,
        pacing_tx.clone(),
        Some((
            ClipboardInput {
                backend: state.backend.clone(),
                requests: cursor_scope.clipboard_sender(),
                stop: cursor_scope.cancellation(),
                gate: cursor_scope.clipboard_gate(),
            },
            ingress,
        )),
    );
    let mut capability_updates = state.codec_capabilities.subscribe();
    let mut codec_capabilities = state
        .codec_capabilities
        .capabilities(HardwareEncoders::discover())
        .await;
    let video_codecs: Vec<_> = codec_capabilities
        .iter()
        .filter(|c| c.available)
        .map(|c| c.codec)
        .collect();
    let codec_ms = connection_started.elapsed().as_millis() as u64 - setup_ms - display_ms;
    // The selected desktop is already authorized and ready. Discovery of
    // *other* desktops can involve a slow portal or session bus. Deliver
    // those choices later without blocking pixels or granting access.
    let (desktop_options, mut menu_pending) =
        match timeout(Duration::from_millis(8), &mut menu).await {
            Ok(Ok(items)) => (items, false),
            Ok(Err(_)) => (json!([]), false),
            Err(_) => (json!([]), true),
        };
    let mut lock_screen_epoch = state.backend.lock_screen_epoch();
    let mut manifest = json!({
        "type":"ready",
        "rtc": transport != VideoTransport::WebSocket,
        "data_channel": transport != VideoTransport::WebSocket,
        "viewport": display_capabilities.resize && cfg!(any(windows,target_os="macos")),
        "lock_screen_epoch": lock_screen_epoch,
        "key_chords": true,
        "text_clipboard": true,
        "clipboard_text_input": state.backend.clipboard_text_input(),
        "image_clipboard": state.backend.supports_image_clipboard(),
        "clipboard_sync": state.backend.supports_clipboard_sync(),
        "upload": true,
        "clipboard_binary": true,
        "rich_clipboard": true,
        "clipboard_session": Some(cursor_scope.token()),
        "backend_selection": true,
        "video_request_ids": true,
        "video_scaling": true,
        "control_release": true,
        "resize_scale": display_capabilities.resize_scale,
        "resize_scales": if display_capabilities.resize_scale { DisplayMode::SUPPORTED_SCALES.as_slice() } else { &[] },
        "cursor_session": if state.backend.kind() == BackendKind::Wayland || state.backend.cursor_frames().is_some() { Some(cursor_scope.token()) } else { None },
        "version": env!("CARGO_PKG_VERSION"),
        "width": width,
        "height": height,
        "cursor": if state.backend.cursor_embedded() { "embedded" } else { "default" },
        "audio": audio_available,
        "audio_session": audio_session,
        "audio_codecs": ["opus","pcm"],
        "frame_ack": true,
        "frame_ids": true,
        "video_flow_window": 12,
        "metrics": true,
        "video_codecs": video_codecs,
        "codec_capabilities": codec_capabilities,
        "desktop": state.desktop,
        "desktop_backend": state.backend.kind(),
        "desktops": desktop_options,
        "resize": display_capabilities.resize,
        "resize_reason": display_capabilities.reason,
        "outputs": state.outputs,
        "output": state.output
    });
    manifest["video_transport"] = json!(transport);
    manifest["stream_strategies_v2"] = json!(true);
    manifest["standby"] = state.standby.into();
    manifest["standby_supported"] = cfg!(any(windows, target_os = "macos")).into();
    #[cfg(windows)]
    {
        manifest["security_options"] = true.into();
    }
    if state.desktop == DesktopMode::Virtual && state.uses_viewport() {
        manifest["outputs"] = json!([]);
        if let Some(output) = state
            .outputs
            .iter()
            .find(|o| Some(&o.name) == state.output.as_ref())
        {
            manifest["output_scale"] = output.scale.into();
        }
    }
    manifest["desktops_pending"] = menu_pending.into();
    let ready = Message::Text(manifest.to_string().into());
    if !matches!(
        timeout(Duration::from_secs(3), writer.send(ready)).await,
        Ok(Ok(()))
    ) {
        return None;
    }
    tracing::info!(
        connection_id,
        elapsed_ms = connection_started.elapsed().as_millis() as u64,
        setup_ms,
        display_ms,
        codec_ms,
        menu_pending,
        "desktop ready sent"
    );
    pacing_tx.send_modify(|flow| flow.set_quality_scalable(state.config.quality > 20));
    let mut h264_dynamic_rate = codec_capabilities
        .iter()
        .any(|c| c.codec == VideoCodec::H264 && c.available && c.dynamic_bitrate);
    let mut audio = None;
    let mut clipboard_upload = None;
    let mut audio_buffer = vec![0_u8; 3840];
    let mut heartbeat = tokio::time::interval(Duration::from_secs(15));
    let mut qos_ticks = tokio::time::interval(Duration::from_millis(250));
    let mut applied_rate = None;
    let mut applied_jpeg_quality = None;
    let hardware = HardwareEncoders::discover();
    let mut backend_preference = BackendPreference::Auto;
    let mut excluded_backends = Vec::new();
    let mut backend_failures: Vec<(EncoderBackend, String)> = Vec::new();
    let mut selected_backend: Option<EncoderBackend> = None;
    let mut fallback_reason: Option<String> = None;
    let mut h264 = false;
    let mut video_request_id = None;
    let mut video_bounds = VideoBounds::default();
    let mut refresh_scale = policy::RefreshScale::default();
    let mut strategy = SchedulingStrategy::Auto;
    let mut scaler = None;
    let mut encoder: Option<Box<dyn VideoEncoder>> = None;
    #[cfg(windows)]
    let mut socket_timer = crate::platform::windows::VideoTimer::default();
    let mut rtc: Option<rtc::Link> = None;
    let (media, mut feedback) = mpsc::channel(16);
    let rtc_events = rtc::Events {
        media,
        input: rtc_input,
    };
    let mut last_offer = 0;

    let mut codec = None;
    let video_started = std::time::Instant::now();
    let mut frame_id = 0_u64;
    let mut first_video_sent = false;
    let mut metric_stream = None;
    let mut counts = (Instant::now(), 0u32, 0u32);
    let mut native_buffer_count = 0u32;
    let mut previous_capture = 0;
    let mut capture_samples = LatencySamples::default();
    let mut queue_samples = LatencySamples::default();
    let mut last_sample = None;
    let mut activity = scene::Activity::default();
    // Keep the scheduled idle interval, not the capture age, which can
    // change on a liveness update or grow while the network is blocked.
    let mut refine_deadline: Option<(Instant, u32)> = None;
    let mut refinements = 0;
    let mut recovery_pass = false;
    let mut encode_samples = LatencySamples::default();
    let mut capture_age_samples = LatencySamples::default();
    let mut capture_encode_samples = LatencySamples::default();
    let mut send_samples = LatencySamples::default();
    let transmit = async {
        let removed = wait_for_output_removal(&state);
        tokio::pin!(removed);
        let socket_video = transport != VideoTransport::WebRtc;
        let mut capture_paused = false;
        let mut observed_epoch = state.backend.privacy_epoch();
        macro_rules! reset_video_delivery {
            () => {
                scaler = None;
                codec = None;
                applied_rate = None;
                applied_jpeg_quality = None;
                last_sample = None;
                metric_stream = None;
                video_bounds.transition = None;
                activity = scene::Activity::default();
                refine_deadline = None;
                refinements = 0;
                pacing_tx.send_modify(FrameScheduler::reset);
            };
        }
        // An old H264 encoder can retain raw pixels even when a lock and
        // unlock complete before the next frame is published.
        macro_rules! reset_private_video {
            () => {
                encoder.take();
                reset_video_delivery!();
            };
        }
        macro_rules! discard_stale_frame {
            ($epoch:expr) => {
                if !frame_privacy_current(state.backend.as_ref(), $epoch) {
                    reset_private_video!();
                    continue;
                }
            };
        }
        macro_rules! pause_capture {
            () => {
                capture_paused = true;
                let paused = Message::Text(json!({"type":"desktop_state","available":false}).to_string().into());
                if !matches!(timeout(STREAM_WRITE_TIMEOUT, writer.send(paused)).await, Ok(Ok(()))) { break; }
            };
        }
        macro_rules! stop_rtc {
            () => {
                if let Some(old)=rtc.take() {
                    let id=old.id;
                    rtc_events.input.activate(0);
                    let was_live = old.live;
                    drop(old);
                    // Until Ready the existing WebSocket encoder owns the stream.
                    // A failed ICE probe must not restart its GOP or ACK window.
                    if was_live {
                        reset_private_video!();
                        selected_backend=if h264 {choose_h264_backend(backend_preference,&codec_capabilities,&excluded_backends)}else{None};
                    }
                    // A lock or display change can stop RTC before the capture
                    // notification arrives. Retire the viewer's peer as paused,
                    // not failed, and recheck even a very fast unlock.
                    if !socket_video && !capture_paused && !frame_privacy_current(state.backend.as_ref(), observed_epoch) {
                        pause_capture!();
                        frames.mark_changed();
                    }
                    let stopped=Message::Text(json!({"type":"rtc_stopped","id":id}).to_string().into());
                    if !matches!(timeout(STREAM_WRITE_TIMEOUT,writer.send(stopped)).await,Ok(Ok(()))){break;}
                }
            };
        }
        loop {
            let current_epoch = state.backend.privacy_epoch();
            if current_epoch != observed_epoch {
                stop_rtc!();
                reset_private_video!();
                observed_epoch = current_epoch;
            }
            let live = rtc.as_ref().is_some_and(|link| link.live);
            let requested = pacing.borrow().strategy();
            if requested != strategy {
                strategy = requested;
                refresh_scale = policy::RefreshScale::default();
                applied_rate = None;
                applied_jpeg_quality = None;
                refinements = 0;
                refine_deadline = None;
                recovery_pass = false;
                if let Some(link) = rtc.as_mut().filter(|link| link.live) {
                    link.strategy_changed();
                }
                // Keep the reference picture when only the bitrate changes.
                // A resize opens a fresh encoder below. A strategy refresh on
                // an idle desktop must also arm its bounded detail passes.
                last_sample = None;
            }
            #[cfg(windows)]
            socket_timer.release_if_idle();
            let can_encode = if live {
                rtc.as_ref().is_some_and(|link| link.writable)
            } else {
                socket_video && !pacing.borrow().waiting()
            };
            let hevc = live && rtc.as_ref().is_some_and(|link| link.hevc);
            // Do not attribute the opening JPEG's cost to the negotiated
            // encoder, or carry an old desktop's samples across an epoch.
            let stream = (live, h264, hevc, selected_backend, current_epoch, strategy);
            if metric_stream != Some(stream) {
                metric_stream = Some(stream);
                activity = scene::Activity::default();
                counts = (Instant::now(), 0, 0);
                native_buffer_count = 0;
                previous_capture = frames.borrow().as_ref().map_or(0, |f| f.capture_sequence);
                capture_samples = LatencySamples::default();
                queue_samples = LatencySamples::default();
                encode_samples = LatencySamples::default();
                capture_age_samples = LatencySamples::default();
                capture_encode_samples = LatencySamples::default();
                send_samples = LatencySamples::default();
            }
            let frame_deadline = if live {
                rtc.as_ref().map(|link| link.deadline)
            } else {
                pacing.borrow().next_frame_at()
            };
            let refresh_requested = !capture_paused
                && if live {
                    rtc.as_ref().is_some_and(|link| link.refresh)
                } else {
                    pacing.borrow().refresh_requested()
                };
            let mut outgoing_epoch = None;
            let outgoing = tokio::select! {
                choices = &mut menu, if menu_pending => {
                    menu_pending = false;
                    let Ok(items) = choices else { continue };
                    Some(Message::Text(json!({"type":"desktop_choices","desktops":items}).to_string().into()))
                }
                outputs = &mut removed => {
                    rtc_events.input.activate(0);
                    rtc.take();
                    let message = Message::Text(json!({"type":"output_removed","outputs":outputs}).to_string().into());
                    let _ = timeout(STREAM_WRITE_TIMEOUT,writer.send(message)).await;
                    break;
                }
                changed = wait_for_capture(&mut frames, refresh_requested, frame_deadline, refine_deadline.map(|(at,_)| at)), if ((!first_video_sent && !live) || state.codec_capabilities.initialized()) && (can_encode || capture_paused || state.backend.paused()) => {
                    if changed.is_err() { break; }
                    // A cold hardware probe may take seconds. Send one current,
                    // privacy-checked JPEG without changing the negotiated codec.
                    // Wait for the real probe before selecting any video encoder.
                    let bootstrap = match state.codec_capabilities.initialized_snapshot() {
                        Some(current) => { codec_capabilities = current; false }
                        None if !first_video_sent && !live => true,
                        None => continue,
                    };
                    if h264 && !live && !bootstrap {
                        let next = choose_h264_backend(backend_preference, &codec_capabilities, &excluded_backends);
                        if next != selected_backend {
                            selected_backend = next;
                            encoder.take(); codec = None; applied_rate = None;
                            pacing_tx.send_modify(FrameScheduler::reset);
                        }
                        h264_dynamic_rate = selected_backend.is_some_and(|backend| codec_capabilities.iter().any(|cap| cap.backend == backend.id() && cap.available && cap.dynamic_bitrate));
                        pacing_tx.send_modify(|flow| flow.set_quality_scalable(h264_dynamic_rate));
                        if backend_preference.requested_backend().is_some_and(|backend| Some(backend) == selected_backend) {
                            fallback_reason = None;
                        }
                    }
                    let frame_epoch = state.backend.privacy_epoch();
                    if frame_epoch != observed_epoch {
                        reset_private_video!();
                        observed_epoch = frame_epoch;
                    }
                    let frame = frames.borrow_and_update().clone();
                    let Some(frame) = frame else {
                        if state.backend.is_stopped() { break; }
                        if !capture_paused {
                            pause_capture!();
                            stop_rtc!();
                            scaler = None;
                            encoder.take(); codec = None;
                            pacing_tx.send_modify(FrameScheduler::reset);
                        }
                        continue;
                    };
                    discard_stale_frame!(frame_epoch);
                    let current_lock_screen = state.backend.lock_screen_epoch();
                    if capture_paused || current_lock_screen != lock_screen_epoch {
                        capture_paused = false;
                        lock_screen_epoch = current_lock_screen;
                        let resumed = Message::Text(json!({"type":"desktop_state","available":true,"lock_screen_epoch":lock_screen_epoch,"audio":state.config.audio && state.audio.available()}).to_string().into());
                        if !matches!(timeout(STREAM_WRITE_TIMEOUT, writer.send(resumed)).await, Ok(Ok(()))) { break; }
                        discard_stale_frame!(frame_epoch);
                    }
                    // Observe resume even while waiting for ICE, without
                    // bootstrapping a WebSocket image or a fallback encoder.
                    if !live && !socket_video { continue; }
                    let cursor_embedded = frame.cursor_embedded;
                    let source_size = (frame.width, frame.height);
                    let bounds = {
                        let flow = pacing.borrow();
                        if flow.sequenced() {
                            refresh_scale.bounds(strategy, source_size, video_bounds.for_frame(source_size),
                                rtc.as_ref().filter(|link| link.live).map(|link| link.budget),
                                flow.viewer_hz().min(state.config.fps))
                        } else { None }
                    };
                    // A physical display may exceed the video worker's 4K
                    // limits. Fit the original frame once, including in quality
                    // mode, instead of rejecting every encoder for this session.
                    let bounds = if (h264 || live) && source_size.0 >= 320 && source_size.1 >= 200 {
                        let (w,h) = bounds.unwrap_or(source_size);
                        Some((w.min(source_size.0).min(3840) & !1, h.min(source_size.1).min(2160) & !1))
                    } else { bounds };
                    let (width, height) = fit_dimensions(source_size, bounds);
                    if !live {pacing_tx.send_modify(|flow| flow.begin_frame((width, height)));}
                    let target = pacing.borrow().target();
                    let encode_started = Instant::now();
                    let captured_at = frame.captured_at;
                    // A new source frame always supersedes a pending refinement.
                    // Never keep an old pixel buffer across an epoch or a resize.
                    // A silent liveness update can replace captured_at without
                    // publishing new pixels. Only watch notifications re-arm.
                    let refinement = matches!(changed,Ok(false)) && !refresh_requested;
                    let idle_ms = refine_deadline.filter(|_| refinement).map(|(_,ms)| ms);
                    if matches!(changed,Ok(true)) || last_sample.is_none() {
                        let moving = last_sample.is_some_and(|t| captured_at.saturating_duration_since(t)<Duration::from_millis(200));
                        last_sample = Some(captured_at);
                        recovery_pass = false;
                        counts.1 = counts.1.saturating_add(1);
                        if let Some(elapsed) = frame.capture_duration {
                            capture_samples.record(elapsed);
                        }
                        queue_samples.record(encode_started.saturating_duration_since(frame.published_at));
                        capture_age_samples.record(encode_started.saturating_duration_since(captured_at));
                        activity.update(&frame,moving);
                        refinements = match strategy {
                            SchedulingStrategy::DataSaver => 0,
                            SchedulingStrategy::QualityFirst if h264 || live => 4,
                            _ if h264 || live => activity.scene.refinements(moving),
                            _ if moving && target.quality_percent < 100 => 1,
                            _ => 0,
                        };
                        refine_deadline = (refinements>0).then_some((encode_started+Duration::from_millis(95),95));
                    } else if refinement {
                        refinements -= 1;
                        // On a constrained link, reserve a longer idle interval
                        // for the final pass. New captures still supersede it.
                        let delay = if (selected_backend == Some(EncoderBackend::Nvenc)
                            || (selected_backend == Some(EncoderBackend::VideoToolbox) && state.config.fps > 60))
                            && rtc.as_ref().is_some_and(|link|link.live && link.budget < 3_000_000)
                        { rtc::RECOVERY_MS } else { 80 };
                        refine_deadline = (refinements>0).then_some((encode_started+Duration::from_millis(u64::from(delay)),delay));
                    }
                    if !live {pacing_tx.send_modify(|flow| flow.frame_started(encode_started));}
                    // Hand the capture thread a hint only after negotiation. WGC
                    // still supplies ordinary pixels for JPEG, resizing and MFTs.
                    let direct_texture = !bootstrap && (h264 || live) && (width,height)==source_size
                        && matches!(selected_backend,Some(EncoderBackend::Nvenc | EncoderBackend::Vaapi))
                        && encoder.as_ref().is_some_and(|e|e.accepts_native());
                    #[cfg(any(windows,target_os = "linux"))]
                    if let Some(demand) = &frame.texture_demand {
                        demand.store(direct_texture, Ordering::Relaxed);
                    }
                    let native_path=!bootstrap && (h264 || live) && frame.has_native_pixels()
                        && (selected_backend==Some(EncoderBackend::VideoToolbox) || direct_texture);
                    let scaled_pixels = if !native_path && (width, height) != source_size {
                        let mut worker = scaler.take().unwrap_or_else(RgbaScaler::default);
                        let source_frame = frame.clone();
                        let result = tokio::task::spawn_blocking(move || {
                            let pixels = match source_frame.rgba_pixels() { Ok(pixels) => pixels, Err(error) => return (worker, Err(error)) };
                            let pixels = worker.resize(pixels, source_size, (width, height));
                            (worker, pixels)
                        }).await;
                        let pixels = match result {
                            Ok((worker, Ok(pixels))) => { scaler = Some(worker); pixels }
                            Ok((_, Err(error))) => { tracing::warn!(%error, "video scaling failed"); break; }
                            Err(error) => { tracing::warn!(%error, "video scaling worker failed"); break; }
                        };
                        discard_stale_frame!(frame_epoch);
                        Some(pixels)
                    } else { scaler = None; None };
                    let mut packet = None;
                    if bootstrap && h264 {
                        // A static screen still needs a keyframe on probe completion.
                        pacing_tx.send_modify(FrameScheduler::frame_skipped);
                    }
                    if !bootstrap && (h264 || live) {
                        // OpenH264 clamps its codec clock to 60 internally. Keep
                        // that compatibility backend's rate readback valid;
                        // hardware encoders retain the configured 120 FPS clock.
                        let encoder_fps = if selected_backend == Some(EncoderBackend::OpenH264) {
                            state.config.fps.min(60)
                        } else {
                            state.config.fps
                        };
                        let result = async {
                            if encoder.as_ref().is_none_or(|encoder| encoder.dimensions() != (width, height)) {
                                let settings = EncoderSettings {width,height,fps:encoder_fps,quality:state.config.quality};
                                let backend = selected_backend.ok_or_else(|| anyhow::anyhow!("no validated H264 backend"))?;
                                encoder = Some(if backend.is_hardware() { hardware.create_format(backend,settings,hevc)? } else { SoftwareEncoders.create(VideoCodec::H264, settings)? });
                                codec = None;
                            }
                            let encoder = encoder.as_mut().ok_or_else(|| anyhow::anyhow!("encoder missing"))?;
                            let rate = if let Some(link) = rtc.as_ref().filter(|link|link.live) {
                                link.rate(width, height, encoder_fps, selected_backend.zip(idle_ms), strategy)
                            } else {
                                // A slow ACK window reduces WebSocket quality even
                                // after scrolling stops. Charge at most three reduced
                                // frame slots or two normal ones to a scheduled pass.
                                // Keep the ACK window and the live rate target intact.
                                let mut rate = encoder_rate(width, height, encoder_fps, target);
                                rate.bitrate_bps = strategy.bitrate(rate.bitrate_bps);
                                if refinement && target.quality_percent < 100
                                    && selected_backend == Some(EncoderBackend::Nvenc)
                                {
                                    let base = media_codec::default_bitrate_for_fps(width, height, encoder_fps);
                                    rate.bitrate_bps = (rate.bitrate_bps * 3).min(base * 2);
                                }
                                rate
                            };
                            if live || h264_dynamic_rate { encoder.set_rate(rate)?; }
                            #[cfg(any(windows,target_os = "macos",target_os = "linux"))]
                            let encoded = if native_path && encoder.accepts_native() && let Some(pixels) = frame.native.clone() {
                                encoder.encode_native(pixels).await?
                            } else {
                                encoder.encode(match &scaled_pixels { Some(p) => p.clone(), None => frame.rgba_pixels()? }).await?
                            };
                            #[cfg(not(any(windows,target_os = "macos",target_os = "linux")))]
                            let encoded = encoder.encode(scaled_pixels.as_ref().unwrap_or(&frame.pixels).clone()).await?;
                            // A failed import may have retried this exact frame as
                            // RGBA. Count only successful native submissions.
                            if native_path && encoder.accepts_native() && !encoded.data.is_empty() {
                                native_buffer_count = native_buffer_count.saturating_add(1);
                            }
                            applied_rate = (live || h264_dynamic_rate).then_some(rate);
                            applied_jpeg_quality = None;
                            Ok::<_, anyhow::Error>(encoded)
                        }.await;
                        discard_stale_frame!(frame_epoch);
                        match result {
                            Ok(encoded) => {
                                if frame.pixels.is_empty() && matches!(changed,Ok(true)) && !encoded.key {
                                    activity.observe_inter((width,height),encoded.data.len(),hevc);
                                }
                                if let Some(link)=rtc.as_mut().filter(|link|link.live) {
                                    encode_samples.record(encode_started.elapsed());
                                    if !refinement { capture_encode_samples.record(captured_at.elapsed()); }
                                    let meta=(source_size.0,source_size.1,cursor_embedded);
                                    if link.metadata!=Some(meta){
                                        link.metadata=Some(meta);
                                        let msg=Message::Text(json!({"type":"rtc_frame","id":link.id,"source_width":meta.0,"source_height":meta.1,"cursor_embedded":meta.2}).to_string().into());
                                        if !matches!(timeout(STREAM_WRITE_TIMEOUT,writer.send(msg)).await,Ok(Ok(()))){break;}
                                        discard_stale_frame!(frame_epoch);
                                    }
                                    if !encoded.data.is_empty() { counts.2=counts.2.saturating_add(1); }
                                    let limit = strategy.fps_limit(encoder_fps.min(pacing.borrow().viewer_hz()));
                                    let timing = rtc::FrameTiming { captured: captured_at, started: encode_started, refinement };
                                    // A late loss repair can replace both settled passes with a
                                    // low-budget IDR. A constrained final pass can also run out of
                                    // bits before the link recovers. Allow one last, paced update
                                    // per changed capture, never a timer that feeds itself.
                                    let settle = strategy != SchedulingStrategy::DataSaver && !recovery_pass && refinements == 0 && !encoded.data.is_empty()
                                        && selected_backend == Some(EncoderBackend::Nvenc) && encoder_fps >= 30
                                        && link.budget >= 400_000
                                        && ((refresh_requested && encoded.key && link.repair_pending())
                                            || (idle_ms == Some(rtc::RECOVERY_MS) && link.budget < 1_800_000));
                                    if link.submit(timing,encoded.data,limit,(width,height),strategy,activity.scene).is_err() {
                                        // An encoded reference frame was lost before transmission.
                                        encoder.take();
                                    } else if settle {
                                        recovery_pass = true;
                                        refinements = 1;
                                        let delay = rtc::RECOVERY_MS;
                                        refine_deadline = Some((encode_started + Duration::from_millis(u64::from(delay)),delay));
                                    }
                                    continue;
                                }
                                if encoded.data.is_empty() {
                                    // OpenH264 skipped this raw input to honor its
                                    // bitrate. Retry the latest raw capture after
                                    // pacing, including when the desktop is static.
                                    pacing_tx.send_modify(FrameScheduler::frame_skipped);
                                    encode_samples.record(encode_started.elapsed());
                                    continue;
                                }
                                if let Some(configuration) = encoded.codec
                                    && codec.as_ref() != Some(&configuration) {
                                        discard_stale_frame!(frame_epoch);
                                        let message = Message::Text(json!({"type":"video_config","request_id":video_request_id,"codec":configuration,"width":width,"height":height,"backend":selected_backend.map(EncoderBackend::id),"fallback_reason":fallback_reason}).to_string().into());
                                        if !matches!(timeout(STREAM_WRITE_TIMEOUT, writer.send(message)).await, Ok(Ok(()))) { break; }
                                        discard_stale_frame!(frame_epoch);
                                        codec = Some(configuration);
                                }
                                let mut bytes = Vec::with_capacity(encoded.data.len() + 10);
                                bytes.extend_from_slice(&[3, u8::from(encoded.key)]);
                                bytes.extend_from_slice(&(video_started.elapsed().as_micros() as u64).to_le_bytes());
                                bytes.extend_from_slice(&encoded.data);
                                packet = Some(bytes);
                            }
                            Err(error) => {
                                if live {
                                    tracing::warn!(%error, ?transport, "RTC encoder failed");
                                    if !hevc && let Some(b)=selected_backend && !excluded_backends.contains(&b) {excluded_backends.push(b);}
                                    stop_rtc!();
                                    continue;
                                }
                                tracing::warn!(%error, ?selected_backend, "H264 backend failed; selecting fallback");
                                if let Some(backend) = selected_backend.take() {
                                    excluded_backends.push(backend);
                                    backend_failures.push((backend, format!("{error:#}")));
                                }
                                fallback_reason = Some(format!("{error:#}"));
                                selected_backend = choose_h264_backend(backend_preference, &codec_capabilities, &excluded_backends);
                                h264 = selected_backend.is_some();
                                h264_dynamic_rate = selected_backend.is_some_and(|backend| codec_capabilities.iter().any(|cap| cap.backend == backend.id() && cap.available && cap.dynamic_bitrate));
                                pacing_tx.send_modify(|flow| { flow.reset(); flow.set_quality_scalable(if h264 { h264_dynamic_rate } else { state.config.quality > 20 }); });
                                encoder.take(); codec = None;
                                applied_rate = None;
                                if h264 { continue; }
                                discard_stale_frame!(frame_epoch);
                                let message = Message::Text(json!({"type":"video_config","request_id":video_request_id,"codec":"jpeg","backend":"turbojpeg","fallback_reason":fallback_reason}).to_string().into());
                                if !matches!(timeout(STREAM_WRITE_TIMEOUT, writer.send(message)).await, Ok(Ok(()))) { break; }
                                discard_stale_frame!(frame_epoch);
                            }
                        }
                    }
                    let packet = match packet {
                        Some(packet) => packet,
                        None => {
                            let quality = match strategy {
                                SchedulingStrategy::QualityFirst => 95,
                                SchedulingStrategy::DataSaver => jpeg_quality(state.config.quality.min(45), target.quality_percent),
                                SchedulingStrategy::RefreshFirst => jpeg_quality(state.config.quality.min(65), target.quality_percent),
                                _ => jpeg_quality(state.config.quality, if refinement {100} else {target.quality_percent}),
                            };
                            applied_jpeg_quality = Some(quality);
                            applied_rate = None;
                            #[cfg(test)]
                            let encode_pause = state.encode_pause.clone();
                            let jpeg = match tokio::task::spawn_blocking(move || {
                                #[cfg(test)]
                                if let Some(pause) = encode_pause {
                                    let release = pause.release.lock().unwrap().take();
                                    if let Some(release) = release {
                                        pause.entered.notify_one();
                                        release.recv_timeout(Duration::from_secs(3)).expect("resume JPEG encode");
                                    }
                                }
                                match scaled_pixels {
                                    Some(pixels) => media_codec::encode_jpeg(width, height, &pixels, quality),
                                    None => frame.jpeg(quality),
                                }
                            }).await {
                                Ok(Ok(jpeg)) => jpeg,
                                result => {
                                    tracing::warn!(?result, "JPEG encoding failed");
                                    break;
                                }
                            };
                            discard_stale_frame!(frame_epoch);
                            let mut packet = Vec::with_capacity(jpeg.len() + 1);
                            packet.push(1); packet.extend_from_slice(&jpeg); packet
                        }
                    };
                    discard_stale_frame!(frame_epoch);
                    counts.2=counts.2.saturating_add(1);
                    frame_id += 1;
                    pacing_tx.send_modify(|flow| flow.sent(frame_id, Instant::now()));
                    if pacing.borrow().sequenced() {
                        discard_stale_frame!(frame_epoch);
                        let metadata = Message::Text(json!({"type":"frame_id","id":frame_id,"source_width":source_size.0,"source_height":source_size.1,"cursor_embedded":if state.backend.kind() == BackendKind::Wayland || state.backend.cursor_frames().is_some() { Some(cursor_embedded) } else { None }}).to_string().into());
                        if !matches!(timeout(STREAM_WRITE_TIMEOUT, writer.send(metadata)).await, Ok(Ok(()))) { break; }
                        discard_stale_frame!(frame_epoch);
                    }
                    encode_samples.record(encode_started.elapsed());
                    if !refinement { capture_encode_samples.record(captured_at.elapsed()); }
                    #[cfg(windows)]
                    socket_timer.on_frame(packet.len() >= 8192);
                    outgoing_epoch = Some(frame_epoch);
                    Some(Message::Binary(packet.into()))
                }
                changed = capability_updates.changed() => {
                    if changed.is_err() { break; }
                    codec_capabilities = state.codec_capabilities.snapshot();
                    if h264 && !live {
                        let next = choose_h264_backend(backend_preference, &codec_capabilities, &excluded_backends);
                        if next != selected_backend {
                            selected_backend = next;
                            encoder.take(); codec = None; applied_rate = None;
                            pacing_tx.send_modify(FrameScheduler::reset);
                        }
                        h264_dynamic_rate = selected_backend.is_some_and(|backend| codec_capabilities.iter().any(|cap| cap.backend == backend.id() && cap.available && cap.dynamic_bitrate));
                        pacing_tx.send_modify(|flow| flow.set_quality_scalable(h264_dynamic_rate));
                        if backend_preference.requested_backend().is_some_and(|backend| Some(backend) == selected_backend) {
                            fallback_reason = None;
                        }
                    }
                    let codecs: Vec<_> = codec_capabilities.iter().filter(|cap| cap.available).map(|cap| cap.codec).collect();
                    Some(Message::Text(json!({"type":"codec_capabilities","video_codecs":codecs,"codec_capabilities":codec_capabilities}).to_string().into()))
                }
                Ok(()) = input_ack.changed() => {
                    let (id,seq) = *input_ack.borrow_and_update();
                    Some(Message::Text(json!({"type":"rtc_input_ack","id":id,"seq":seq}).to_string().into()))
                }
                Some((id,event))=feedback.recv()=>{
                    let Some(link)=rtc.as_mut().filter(|link|link.id==id) else{continue;};
                    match event {
                        rtc::Event::Signal(body)=>Some(Message::Text(body.to_string().into())),
                        rtc::Event::Ready(backend,h265)=>{
                            // Avoid tearing down and reopening the same VA display
                            // on different workers during the WS to RTC handoff.
                            // The encode path still checks dimensions and applies
                            // the RTC rate before sending a fresh random access frame.
                            let reuse = h264 && !link.live && !h265 && backend == EncoderBackend::Vaapi
                                && selected_backend == Some(backend)
                                && frame_privacy_current(state.backend.as_ref(), observed_epoch)
                                && encoder.as_mut().is_some_and(|current| current.request_keyframe());
                            if !reuse { encoder.take(); }
                            reset_video_delivery!();
                            link.live=true;link.hevc=h265;link.refresh=true;
                            selected_backend=Some(backend);
                            tracing::info!(?backend,h265,"RTC media connected");
                            None
                        }
                        rtc::Event::Writable=>{link.writable=true;None}
                        rtc::Event::Key(idle)=>{
                            // Satisfy a PLI on the next changed frame only when
                            // this viewer already rendered the exact last frame.
                            let deferred = idle.is_some() && idle == link.presented;
                            if (deferred || link.request_repair(true)) && encoder.as_mut().is_some_and(|current| !current.request_keyframe()) {
                                encoder.take();
                            }
                            None
                        }
                        rtc::Event::Rate(bps)=>{link.budget=bps;None}
                        rtc::Event::Stop=>{stop_rtc!();None}
                    }
                }
                _ = qos_ticks.tick() => {
                    if live {continue;}
                    pacing_tx.send_if_modified(|flow| {
                        let before = flow.target();
                        flow.tick(Instant::now());
                        before != flow.target()
                    });
                    None
                }
                changed = pacing.changed() => {
                    if changed.is_err() { break; }
                    None
                }
                packet = read_audio(&mut audio, &mut audio_buffer) => {
                    match packet {
                        Ok(length) if length > 0 => {
                            let mut bytes = vec![2]; bytes.extend_from_slice(&audio_buffer[..length]);
                            Some(Message::Binary(bytes.into()))
                        }
                        _ => { audio.take(); Some(error_message("Audio stream stopped")) }
                    }
                }
                _ = heartbeat.tick() => {
                    Some(Message::Ping(bytes::Bytes::new()))
                }
                incoming = controls.recv() => {
                    match incoming {
                        Some(text) => {
                            if let Ok(value)=serde_json::from_str::<serde_json::Value>(&text)
                                && let Some(id)=value["id"].as_u64(){
                                match value["type"].as_str(){
                                    Some("rtc_offer")=>{
                                        if transport == VideoTransport::WebSocket { continue; }
                                        if id<=last_offer || id>9_007_199_254_740_991 {continue;}
                                        last_offer=id;
                                        stop_rtc!();
                                        let Some(sdp)=value["sdp"].as_str().filter(|s|s.len()<=65536) else{continue;};
                                        if !socket_video && let Some(preference) = value.get("backend").and_then(|v| serde_json::from_value(v.clone()).ok()) {
                                            backend_preference = preference;
                                        }
                                        let avc_only = value["video_codec"] == "h264";
                                        rtc_events.input.activate(id);
                                        rtc=Some(rtc::Link::open(id,sdp.to_owned(),avc_only,backend_preference,excluded_backends.clone(),&state,rtc_events.clone()));
                                        continue;
                                    }
                                    Some("rtc_stop")=>{
                                        if rtc.as_ref().is_some_and(|link|link.id==id) {stop_rtc!();}
                                        continue;
                                    }
                                    Some("rtc_presented")=>{
                                        if !state.backend.paused()
                                            && let Some(link) = rtc.as_mut().filter(|link| link.id == id && link.live)
                                        {
                                            link.presented = value["rtp"].as_u64().and_then(|n| u32::try_from(n).ok());
                                        }
                                        continue;
                                    }
                                    Some("rtc_refresh")=>{
                                        if !state.backend.paused()
                                            && let Some(link) = rtc.as_mut().filter(|link| link.id == id)
                                            && link.request_repair(false)
                                            && encoder.as_mut().is_some_and(|current| !current.request_keyframe()) {
                                            encoder.take();
                                        }
                                        continue;
                                    }
                                    Some("rtc_audio")=>{
                                        if let Some(link)=rtc.as_ref().filter(|link|link.id==id) {link.audio(value["enabled"]==true);}
                                        continue;
                                    }
                                    _=>{}
                                }
                            }
                            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
                                && value.get("type").and_then(|kind| kind.as_str()) == Some("ping")
                                && let Some(id) = value.get("id").and_then(|id| id.as_u64())
                            {
                                if let Some(hz @ (60 | 90 | 120)) = value.get("refresh_hz").and_then(|v| v.as_u64()) {
                                    pacing_tx.send_modify(|flow| flow.set_viewer_hz(hz as u32));
                                }
                                let flow = pacing.borrow();
                                let elapsed=counts.0.elapsed().as_secs_f64().max(0.001);
                                let capture = frames.borrow().as_ref().map_or(0, |f| f.capture_sequence);
                                let captured = capture.checked_sub(previous_capture).unwrap_or(capture);
                                previous_capture = capture;
                                let max_fps = if selected_backend == Some(EncoderBackend::OpenH264) {
                                    state.config.fps.min(60)
                                } else { state.config.fps };
                                let message = Message::Text(json!({"type":"pong","id":id,"video_metrics":{
                                    "scene":activity.scene.label(),"fps_limit":flow.strategy().fps_limit(flow.viewer_hz().min(max_fps)),
                                    "sample_ms":elapsed * 1000.0,
                                    "capture_fps":(elapsed >= 0.25 && capture > 0).then(|| captured as f64 / elapsed),
                                    "capture":capture_samples.summary(),"queue":queue_samples.summary(),
                                    "source_fps":f64::from(counts.1)/elapsed,"encode_fps":f64::from(counts.2)/elapsed,
                                    "native_buffer_fps":f64::from(native_buffer_count)/elapsed,
                                    "hardware":(h264||live) && selected_backend.is_some_and(|b| b.is_hardware()),
                                    "budget":rtc.as_ref().filter(|link| link.live).map(|link| link.budget),
                                    "ack":flow.ack_summary(),"encode":encode_samples.summary(),"send":send_samples.summary(),
                                    "capture_age":capture_age_samples.summary(),"capture_encode":capture_encode_samples.summary(),
                                    "in_flight":flow.in_flight(),"window":flow.window(),"strategy":flow.strategy(),
                                    "transport":if live {"webrtc"} else if socket_video {"websocket"} else {"pending"},
                                    "encoder_pipeline":if selected_backend.is_some_and(|b| b.is_hardware())
                                        || encoder.as_ref().is_some_and(|encoder| encoder.accepts_native()) {
                                        "native"
                                    } else {
                                        "compatibility"
                                    },
                                    "qos":flow.qos_summary(),"encoder_backend":selected_backend.map(EncoderBackend::id).unwrap_or("turbojpeg"),"fallback_reason":fallback_reason,"encoder_rate":applied_rate,"jpeg_quality":applied_jpeg_quality
                                }}).to_string().into());
                                drop(flow);
                                counts=(Instant::now(),0,0);
                                native_buffer_count=0;
                                Some(message)
                            } else {
                            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
                                && value.get("type").and_then(|kind| kind.as_str()) == Some("video_scale")
                            {
                                match parse_video_bounds(&value) {
                                    Ok(bounds) => {
                                        if video_bounds.limit != bounds {
                                            video_bounds.limit = bounds;
                                            // begin_frame resets pacing if the actual encoded
                                            // dimensions changed. A new bound alone is not a resize.
                                            if let Some(link)=rtc.as_mut().filter(|link|link.live) {
                                                link.refresh=true;
                                            } else {
                                                pacing_tx.send_modify(FrameScheduler::frame_skipped);
                                            }
                                        }
                                    }
                                    Err(error) => {
                                        let message = error_message(&error.to_string());
                                        if !matches!(timeout(STREAM_WRITE_TIMEOUT, writer.send(message)).await, Ok(Ok(()))) { break; }
                                    }
                                }
                                continue;
                            }
                            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
                                && value.get("type").and_then(|kind| kind.as_str()) == Some("video")
                            {
                                if !socket_video { continue; }
                                stop_rtc!();
                                video_request_id = value.get("request_id").and_then(|id| id.as_u64()).filter(|id| (1..=9_007_199_254_740_991).contains(id));
                                fallback_reason = None;
                                if let Some(preference) = value.get("backend").and_then(|v| serde_json::from_value(v.clone()).ok()) { backend_preference = preference; }
                                if let Some(rejected) = value.get("rejected_backend").and_then(|v| v.as_str())
                                    && let Some(active) = selected_backend
                                    && active.id() == rejected {
                                        if !excluded_backends.contains(&active) { excluded_backends.push(active); }
                                        let detail = value.get("decoder_failure").and_then(|v| v.as_str()).map(|s| s.chars().take(240).collect::<String>());
                                        let reason = detail.map(|s| format!("Browser decoder: {s}")).unwrap_or_else(|| format!("Browser rejected {rejected} H264 profile"));
                                        backend_failures.push((active, reason.clone()));
                                        fallback_reason = Some(reason);
                                }
                                selected_backend = choose_h264_backend(backend_preference, &codec_capabilities, &excluded_backends);
                                if let Some(requested) = backend_preference.requested_backend()
                                    && selected_backend != Some(requested) {
                                        fallback_reason = Some(backend_failures.iter().rev().find(|(backend, _)| *backend == requested).map(|(_, reason)| reason.clone()).or_else(|| codec_capabilities.iter().find(|cap| cap.backend == requested.id()).and_then(|cap| cap.reason.clone())).unwrap_or_else(|| format!("{} unavailable for this connection", requested.id())));
                                }
                                h264 = value.get("codec").and_then(|codec| codec.as_str()) == Some("h264") && pacing.borrow().sequenced() && selected_backend.is_some();
                                if !h264 { selected_backend = None; }
                                h264_dynamic_rate = selected_backend.is_some_and(|backend| codec_capabilities.iter().any(|cap| cap.backend == backend.id() && cap.available && cap.dynamic_bitrate));
                                encoder.take(); codec = None;
                                pacing_tx.send_modify(|flow| {
                                    flow.reset();
                                    flow.set_quality_scalable(if h264 { h264_dynamic_rate } else { state.config.quality > 20 });
                                });
                                applied_rate = None; applied_jpeg_quality = None;
                                if !h264 {
                                    let message = Message::Text(json!({"type":"video_config","request_id":video_request_id,"codec":"jpeg","backend":"turbojpeg","fallback_reason":fallback_reason}).to_string().into());
                                    if !matches!(timeout(STREAM_WRITE_TIMEOUT, writer.send(message)).await, Ok(Ok(()))) { break; }
                                }
                                continue;
                            }
                            match handle_command(&state, &text, &mut audio, audio_source, &mut clipboard_upload,Some(&clipboard_cancellation),(first_video_sent || live).then_some(&mut video_bounds)).await {
                                Ok(response) => response,
                                Err(error) => Some(error_message(&error.to_string())),
                            }
                            }
                        }
                        _ => break,
                    }
                }
            };
            if let Some(message) = outgoing {
                let video_packet = matches!(&message, Message::Binary(bytes) if matches!(bytes.first(), Some(1 | 3)));
                if let Some(epoch) = outgoing_epoch {
                    discard_stale_frame!(epoch);
                }
                let audio_packet = matches!(&message, Message::Binary(bytes) if matches!(bytes.first(), Some(2 | 4)));
                if audio_packet
                    && (state.backend.audio_paused()
                        || !frame_privacy_current(state.backend.as_ref(), current_epoch))
                {
                    audio.take();
                    continue;
                }
                if video_packet && (!socket_video || state.backend.paused()) {
                    continue;
                }
                let started = Instant::now();
                if !matches!(
                    timeout(STREAM_WRITE_TIMEOUT, writer.send(message)).await,
                    Ok(Ok(()))
                ) {
                    break;
                }
                if video_packet {
                    send_samples.record(started.elapsed());
                    if !first_video_sent {
                        first_video_sent = true;
                        tracing::info!(
                            connection_id,
                            elapsed_ms = connection_started.elapsed().as_millis() as u64,
                            "first desktop frame sent"
                        );
                    }
                }
            }
        }
    };
    let release_requested =
        tokio::select! { requested = receive => requested, _ = transmit => false };
    cursor_scope.cancel();
    audio.take();
    // A transient native backend gets its final release directly from the
    // lease. Do not wait for space in the obsolete input queue first.
    if cfg!(target_os = "linux") || !state.transient_backend {
        let _ = timeout(
            Duration::from_secs(1),
            state.backend.input().send(InputCommand::Release),
        )
        .await;
    }
    Some(release_requested)
}

// Some compositors retain a disabled output and the last successful
// screenshot. A fresh, nonempty topology must confirm the disappearance
// twice. A transient probe failure or lock transition is not an unplug.
async fn wait_for_output_removal(state: &AppState) -> Vec<DisplayOutput> {
    let Some(name) = state
        .output
        .as_ref()
        .filter(|_| state.desktop == DesktopMode::Physical && state.outputs.len() > 1)
    else {
        return std::future::pending().await;
    };
    let mut missing = false;
    loop {
        tokio::time::sleep(Duration::from_millis(if missing { 300 } else { 1200 })).await;
        if state.backend.paused() || state.backend.lock_screen_epoch().is_some() {
            missing = false;
            continue;
        }
        let displays = state.displays.clone();
        let current = tokio::task::spawn_blocking(move || displays.outputs()).await;
        match current {
            Ok(Ok(outputs)) if !outputs.is_empty() && !outputs.iter().any(|o| &o.name == name) => {
                if missing {
                    return outputs;
                }
                missing = true;
            }
            _ => missing = false,
        }
    }
}

// A transient slow link must not tear down an otherwise live desktop. Input
// receive remains independently polled while a video write waits. A timed-out
// write still closes the transport: a partial WS frame cannot be retried.
const STREAM_WRITE_TIMEOUT: Duration = Duration::from_secs(15);

fn frame_privacy_current(backend: &dyn DesktopBackend, epoch: u64) -> bool {
    !backend.paused() && !backend.is_stopped() && backend.privacy_epoch() == epoch
}

fn encoder_rate(width: u32, height: u32, cap: u32, target: RateTarget) -> EncoderRate {
    // Pacing already limits the number of frames sent. Keep the codec clock
    // stable so FPS adaptation does not recreate a hardware session/IDR.
    // The per-frame budget stays base * quality / cap in both cases.
    let bitrate = u64::from(media_codec::default_bitrate_for_fps(width, height, cap))
        * u64::from(target.quality_percent)
        / 100;
    EncoderRate {
        bitrate_bps: bitrate.max(1_000) as u32,
        fps: cap,
    }
}
/// null explicitly restores native encoding. Missing/malformed bounds must not
/// silently alter a running stream or trigger an unbounded allocation.
// Display mode switches and capture callbacks are asynchronous. Keep applying
// the previous video limit to old frames so a rotation does not create a third,
// short-lived encoder for the old desktop fitted into the new viewport.
#[derive(Default)]
pub(crate) struct VideoBounds {
    limit: Option<(u32, u32)>,
    transition: Option<ResizeTransition>,
}

struct ResizeTransition {
    target: (u32, u32),
    previous: Option<(u32, u32)>,
    since: Instant,
}

impl VideoBounds {
    fn resizing(&mut self, target: (u32, u32)) {
        let previous = self.transition.as_ref().map_or(self.limit, |t| t.previous);
        self.transition = Some(ResizeTransition {
            target,
            previous,
            since: Instant::now(),
        });
    }

    fn for_frame(&mut self, source: (u32, u32)) -> Option<(u32, u32)> {
        if let Some(t) = &self.transition {
            // Some compositors report logical rather than backing dimensions.
            // Never block delivery or wait indefinitely for an exact match.
            if source != t.target && t.since.elapsed() < Duration::from_millis(350) {
                return t.previous;
            }
            self.transition = None;
        }
        self.limit
    }
}

fn parse_video_bounds(value: &serde_json::Value) -> anyhow::Result<Option<(u32, u32)>> {
    #[derive(Deserialize)]
    struct Bounds {
        width: u32,
        height: u32,
    }
    let bounds: Option<Bounds> = serde_json::from_value(
        value
            .get("max_size")
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("missing video max_size"))?,
    )?;
    bounds
        .map(|bounds| {
            anyhow::ensure!(
                (1..=8192).contains(&bounds.width)
                    && (1..=8192).contains(&bounds.height)
                    && u64::from(bounds.width) * u64::from(bounds.height) <= 33_554_432,
                "invalid video max_size"
            );
            Ok((bounds.width, bounds.height))
        })
        .transpose()
}

fn jpeg_quality(configured: u8, percent: u32) -> u8 {
    configured
        .saturating_sub(((100 - percent.min(100)) / 2) as u8)
        .max(configured.min(20))
}

// Wait before reading the latest capture so stale raw frames are discarded.
// Refreshes (policy changes, native skips) also work without a pixel notification.
async fn wait_for_capture<T>(
    frames: &mut watch::Receiver<T>,
    refresh: bool,
    deadline: Option<Instant>,
    refine: Option<Instant>,
) -> Result<bool, watch::error::RecvError> {
    if let Some(at) = refine.filter(|_| !refresh) {
        tokio::select! {
            biased;
            result = wait_for_video_frame(frames, false, deadline) => result.map(|_|true),
            _ = tokio::time::sleep_until(deadline.unwrap_or(at).max(at).into()) => Ok(false),
        }
    } else {
        wait_for_video_frame(frames, refresh, deadline)
            .await
            .map(|_| !refresh)
    }
}

async fn wait_for_video_frame<T>(
    frames: &mut watch::Receiver<T>,
    refresh: bool,
    deadline: Option<Instant>,
) -> Result<(), watch::error::RecvError> {
    if let Some(deadline) = deadline.filter(|at| *at > Instant::now()) {
        tokio::time::sleep_until(deadline.into()).await;
    }
    if refresh {
        Ok(())
    } else {
        frames.changed().await
    }
}

struct ClipboardInput {
    backend: Arc<dyn DesktopBackend>,
    requests: mpsc::Sender<crate::clipboard::CopyRequest>,
    stop: tokio_util::sync::CancellationToken,
    gate: Arc<crate::clipboard::Gate>,
}

impl ClipboardInput {
    async fn paste_text(&self, value: &serde_json::Value) -> anyhow::Result<()> {
        let text = value["text"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("missing clipboard text"))?;
        anyhow::ensure!(text.len() <= 64 * 1024, "clipboard text too large");
        let _gate = self.gate.lock.lock().await;
        let operation = self.stop.child_token();
        let result = async {
            // Flush preceding key events before changing the selection. In
            // particular, an earlier Backspace must not erase newly pasted text.
            let backend = self.backend.clone();
            anyhow::ensure!(
                tokio::task::spawn_blocking(move || backend.release_input()).await?,
                "preceding input did not complete"
            );
            let hash = crate::clipboard::fingerprint(crate::clipboard::text_data(text, value))
                .await?
                .1;
            *self
                .gate
                .last_selection
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(hash);
            crate::clipboard::write_text(self.backend.as_ref(), text, value).await?;
            let revision = self.backend.clipboard_revision().await?;
            *self
                .gate
                .local_revision
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(revision);
            let codes = self
                .backend
                .text_paste_keycodes(value["shift"] == true)
                .await;
            let guard = crate::backend::InputGuard::new(
                operation.clone(),
                Instant::now() + Duration::from_secs(2),
            );
            self.backend
                .input()
                .send(InputCommand::Guarded {
                    command: Box::new(InputCommand::Chord { codes }),
                    guard,
                })
                .await?;
            let backend = self.backend.clone();
            anyhow::ensure!(
                tokio::task::spawn_blocking(move || backend.release_input()).await?,
                "text paste did not complete"
            );
            anyhow::Ok(())
        };
        let result = tokio::select! {
            _ = self.stop.cancelled() => Err(anyhow::anyhow!("text input cancelled")),
            result = timeout(Duration::from_secs(3), result) => result.map_err(anyhow::Error::from).and_then(|r| r),
        };
        operation.cancel();
        result
    }
}

async fn receive_commands(
    mut reader: impl Stream<Item = Result<Message, axum::Error>> + Unpin,
    input: mpsc::Sender<InputCommand>,
    controls: mpsc::Sender<String>,
    pacing: watch::Sender<FrameScheduler>,
    session: Option<(ClipboardInput, input_channel::Receiver)>,
) -> bool {
    let (clipboard, mut ingress) = session.unzip();
    // Sending Ctrl+V completes before GTK/Qt asynchronously request the
    // Wayland selection. Don't replace it with the following IME commit
    // until the recipient has had time to fetch it. The first commit and
    // all non-clipboard input (including native Mac/Windows text) stay immediate.
    let mut next_selection = Instant::now();
    #[cfg(windows)]
    let mut next_security_options = Instant::now();
    let mut pending_move: Option<PendingPointerMove> = None;
    loop {
        let next = async {
            if let (Some(scope), Some(data)) = (&clipboard, &mut ingress) {
                data.next(&mut reader, scope).await
            } else {
                reader.next().await?.ok()
            }
        };
        let Ok(Some(message)) = timeout(Duration::from_secs(60), next).await else {
            break;
        };
        match message {
            Message::Text(text) => {
                if text.len() > 96 * 1024 {
                    break;
                }
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
                    && value["type"] == "clipboard_paste_text"
                    && let Some(scope) = &clipboard
                {
                    pending_move = None;
                    if let Some(order) = value["order"].as_u64() {
                        scope
                            .gate
                            .latest
                            .fetch_max(order, std::sync::atomic::Ordering::AcqRel);
                    }
                    if next_selection > Instant::now() {
                        tokio::select! {
                            _ = scope.stop.cancelled() => break,
                            _ = tokio::time::sleep_until(next_selection.into()) => {}
                        }
                    }
                    if let Err(error) = scope.paste_text(&value).await {
                        let _ = controls
                            .send(
                                json!({"type":"input_error","message":error.to_string()})
                                    .to_string(),
                            )
                            .await;
                    }
                    if scope.backend.clipboard_text_input() {
                        next_selection = Instant::now() + Duration::from_millis(100);
                    }
                    continue;
                }
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
                    && value["type"] == "clipboard_copy_key"
                    && let (Some(id), Some(code)) = (value["id"].as_u64(), value["code"].as_u64())
                    && (1..=9007199254740991).contains(&id)
                    && matches!(code, 45 | 46)
                {
                    pending_move = None;
                    let _gate = if let Some(scope) = &clipboard {
                        scope
                            .gate
                            .latest
                            .fetch_max(id, std::sync::atomic::Ordering::AcqRel);
                        Some(scope.gate.lock.lock().await)
                    } else {
                        None
                    };
                    let before = if let Some(scope) = &clipboard {
                        timeout(
                            Duration::from_millis(500),
                            scope.backend.clipboard_revision(),
                        )
                        .await
                        .ok()
                        .and_then(Result::ok)
                    } else {
                        None
                    };
                    let command = if value["semantic"] == true {
                        let Some(scope) = &clipboard else {
                            continue;
                        };
                        let mut codes = scope.backend.text_paste_keycodes(false).await;
                        if let Some(last) = codes.last_mut() {
                            *last = code as u32;
                        }
                        InputCommand::Chord { codes }
                    } else if let Some(codes) = value.get("chord") {
                        match serde_json::from_value::<Vec<u32>>(codes.clone()) {
                            Ok(codes) => {
                                let command = InputCommand::Chord { codes };
                                if command.validate().is_err() {
                                    continue;
                                }
                                command
                            }
                            Err(_) => continue,
                        }
                    } else {
                        InputCommand::Key {
                            code: code as u32,
                            pressed: true,
                        }
                    };
                    let command = if let Some(scope) = &clipboard {
                        InputCommand::Guarded {
                            command: Box::new(command),
                            guard: crate::backend::InputGuard::new(
                                scope.stop.clone(),
                                Instant::now() + Duration::from_secs(1),
                            ),
                        }
                    } else {
                        command
                    };
                    if !matches!(
                        timeout(Duration::from_millis(500), input.send(command)).await,
                        Ok(Ok(()))
                    ) {
                        break;
                    }
                    if let Some(scope) = &clipboard {
                        let _ = scope.requests.try_send(crate::clipboard::CopyRequest {
                            id,
                            before,
                            epoch: scope.backend.privacy_epoch(),
                        });
                    }
                    continue;
                }
                if let Ok(command) = serde_json::from_str::<InputCommand>(&text)
                    && command.validate().is_ok()
                {
                    let command = if let InputCommand::Move { x, y } = command {
                        // One queued position per uninterrupted run of moves.
                        // The backend takes it closest to actual input injection.
                        if pending_move
                            .as_ref()
                            .is_some_and(|position| position.replace(x, y))
                        {
                            continue;
                        }
                        let position = PendingPointerMove::new(x, y);
                        pending_move = Some(position.clone());
                        InputCommand::PendingMove { position }
                    } else {
                        // A discrete input must see the cursor at the position
                        // that preceded it, even if more movement arrives.
                        pending_move = None;
                        command
                    };
                    let _gate = if !matches!(
                        command,
                        InputCommand::Release
                            | InputCommand::ReleaseSync { .. }
                            | InputCommand::PendingMove { .. }
                            | InputCommand::Scroll { .. }
                            | InputCommand::Key { pressed: false, .. }
                    ) {
                        if let Some(scope) = &clipboard {
                            Some(scope.gate.lock.lock().await)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if !matches!(
                        timeout(Duration::from_millis(500), input.send(command)).await,
                        Ok(Ok(()))
                    ) {
                        break;
                    }
                    continue;
                }
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                    match value.get("type").and_then(|kind| kind.as_str()) {
                        Some("disconnect") => return true,
                        #[cfg(windows)]
                        Some("security_options") => {
                            let Some(scope) = &clipboard else { continue };
                            pending_move = None;
                            let now = Instant::now();
                            let status = if now < next_security_options {
                                "busy"
                            } else {
                                next_security_options = now + Duration::from_secs(2);
                                let backend = scope.backend.clone();
                                let stop = scope.stop.clone();
                                let epoch = backend.privacy_epoch();
                                tokio::task::spawn_blocking(move || {
                                    crate::platform::windows::request_security_options(|| {
                                        !stop.is_cancelled()
                                            && now.elapsed() < Duration::from_secs(1)
                                            && backend.kind() == BackendKind::Windows
                                            && backend.lock_screen_epoch().is_none()
                                            && backend.capture_healthy(Duration::from_secs(5))
                                            && frame_privacy_current(backend.as_ref(), epoch)
                                    })
                                })
                                .await
                                .unwrap_or("denied")
                            };
                            let result = json!({"type":"security_options","status":status});
                            if controls.send(result.to_string()).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        Some("lock_screen_text") => {
                            let Some(scope) = &clipboard else {
                                continue;
                            };
                            let (Some(epoch), Some(text)) =
                                (value["epoch"].as_u64(), value["text"].as_str())
                            else {
                                continue;
                            };
                            if scope.backend.lock_screen_epoch() != Some(epoch)
                                || !scope.backend.frame_is_fresh(Duration::from_secs(5))
                                || text.is_empty()
                                || text.chars().any(char::is_control)
                            {
                                continue;
                            }
                            let command = InputCommand::Text {
                                text: text.to_owned(),
                            };
                            if command.validate().is_err() {
                                continue;
                            }
                            pending_move = None;
                            let mut guard = crate::backend::InputGuard::new(
                                scope.stop.clone(),
                                Instant::now() + Duration::from_secs(1),
                            );
                            guard.lock_screen_epoch = Some(epoch);
                            if !matches!(
                                timeout(
                                    Duration::from_millis(500),
                                    input.send(InputCommand::Guarded {
                                        command: Box::new(command),
                                        guard,
                                    })
                                )
                                .await,
                                Ok(Ok(()))
                            ) {
                                break;
                            }
                            continue;
                        }
                        Some("video_flow") => {
                            let strategy = match value.get("strategy") {
                                Some(value) => match serde_json::from_value::<SchedulingStrategy>(
                                    value.clone(),
                                ) {
                                    Ok(strategy) => strategy,
                                    Err(_) => {
                                        let _ = controls.send(text.to_string()).await;
                                        continue;
                                    }
                                },
                                None => SchedulingStrategy::Auto,
                            };
                            pacing.send_modify(|flow| {
                                flow.configure(
                                    value.get("enabled").and_then(|v| v.as_bool()) == Some(true),
                                    value.get("sequenced").and_then(|v| v.as_bool()) == Some(true),
                                    strategy,
                                );
                                flow.negotiate_window(
                                    value
                                        .get("max_in_flight")
                                        .and_then(|n| n.as_u64())
                                        .map(|n| n.min(12) as usize),
                                );
                            });
                            continue;
                        }
                        Some("frame_ack") => {
                            pacing.send_modify(|flow| {
                                flow.acknowledge(
                                    value.get("id").and_then(|id| id.as_u64()),
                                    Instant::now(),
                                );
                            });
                            continue;
                        }
                        _ => {}
                    }
                }
                pending_move = None;
                if controls.try_send(text.to_string()).is_err() {
                    break;
                }
            }
            Message::Ping(_) | Message::Pong(_) => {}
            _ => break,
        }
    }
    false
}

async fn read_audio(
    audio: &mut Option<Box<dyn AudioCapture>>,
    buffer: &mut [u8],
) -> std::io::Result<usize> {
    match audio {
        Some(stream) => stream.read(buffer).await,
        None => std::future::pending().await,
    }
}

async fn send_clipboard_paste(
    state: &AppState,
    value: &serde_json::Value,
    cancellation: Option<&tokio_util::sync::CancellationToken>,
) -> anyhow::Result<()> {
    let shift = value.get("shift").and_then(|v| v.as_bool()) == Some(true);
    let codes = if value["type"] == "clipboard_paste_text" {
        state.backend.text_paste_keycodes(shift).await
    } else {
        state.backend.paste_keycodes(shift)
    };
    let command = InputCommand::Chord { codes };
    let command = if let Some(cancellation) = cancellation {
        InputCommand::Guarded {
            command: Box::new(command),
            guard: crate::backend::InputGuard::new(
                cancellation.clone(),
                Instant::now() + Duration::from_secs(1),
            ),
        }
    } else {
        command
    };
    timeout(
        Duration::from_millis(500),
        state.backend.input().send(command),
    )
    .await??;
    Ok(())
}

pub(crate) async fn handle_command(
    state: &AppState,
    text: &str,
    audio: &mut Option<Box<dyn AudioCapture>>,
    source: Option<&str>,
    clipboard_upload: &mut Option<ImageUpload>,
    cancellation: Option<&tokio_util::sync::CancellationToken>,
    video: Option<&mut VideoBounds>,
) -> anyhow::Result<Option<Message>> {
    anyhow::ensure!(text.len() <= 96 * 1024, "control message too large");
    let value: serde_json::Value = serde_json::from_str(text)?;
    let kind = value
        .get("type")
        .and_then(|kind| kind.as_str())
        .unwrap_or_default();
    match kind {
        #[cfg(windows)]
        "security_options" => {
            let status = value["status"].as_str().unwrap_or("denied");
            return Ok(Some(Message::Text(
                json!({"type":"security_options", "status":status})
                    .to_string()
                    .into(),
            )));
        }
        "input_error" => {
            return Ok(Some(error_message(
                value["message"].as_str().unwrap_or("Text input failed"),
            )));
        }
        "clipboard_paste_text" => {
            let content = value
                .get("text")
                .and_then(|value| value.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing clipboard text"))?;
            anyhow::ensure!(content.len() <= 64 * 1024, "clipboard text too large");
            crate::clipboard::write_text(state.backend.as_ref(), content, &value).await?;
            send_clipboard_paste(state, &value, cancellation).await?;
        }
        "clipboard_image_start"
        | "clipboard_image_chunk"
        | "clipboard_image_paste"
        | "clipboard_image_set" => {
            let id = value
                .get("id")
                .and_then(|value| value.as_u64())
                .unwrap_or(0);
            let step = value
                .get("step")
                .and_then(|value| value.as_u64())
                .unwrap_or(u64::MAX);
            let result = async {
                match kind {
                    "clipboard_image_start" => {
                        anyhow::ensure!(step == 0, "invalid clipboard start");
                        *clipboard_upload = None;
                        *clipboard_upload = Some(ImageUpload::start(
                            id,
                            value
                                .get("size")
                                .and_then(|value| value.as_u64())
                                .unwrap_or(0),
                        )?);
                    }
                    "clipboard_image_chunk" => {
                        clipboard_upload
                            .as_mut()
                            .ok_or_else(|| anyhow::anyhow!("no clipboard image transfer"))?
                            .append(
                                id,
                                step,
                                value
                                    .get("data")
                                    .and_then(|value| value.as_str())
                                    .unwrap_or(""),
                            )?;
                    }
                    _ => {
                        let image = clipboard_upload
                            .take()
                            .ok_or_else(|| anyhow::anyhow!("no clipboard image transfer"))?
                            .finish(id, step)?;
                        state.backend.clipboard_write_png(&image).await?;
                        if kind == "clipboard_image_paste" {
                            send_clipboard_paste(state, &value, cancellation).await?;
                        }
                    }
                }
                anyhow::Ok(())
            }
            .await;
            let mut ack = json!({"type":"clipboard_ack", "id":id, "step":step});
            if let Err(error) = result {
                *clipboard_upload = None;
                ack["error"] = error.to_string().into();
            }
            return Ok(Some(Message::Text(ack.to_string().into())));
        }
        "ping" => {
            let id = value.get("id").and_then(|id| id.as_u64());
            anyhow::ensure!(id.is_some(), "invalid ping id");
            return Ok(Some(Message::Text(
                json!({"type":"pong","id":id}).to_string().into(),
            )));
        }
        "clipboard_cancel" => {
            *clipboard_upload = None;
        }
        "clipboard_get" => {
            let content = state.backend.clipboard_read().await?;
            return Ok(Some(Message::Text(
                json!({"type":"clipboard","text":content})
                    .to_string()
                    .into(),
            )));
        }
        "clipboard_set" => {
            let content = value
                .get("text")
                .and_then(|text| text.as_str())
                .unwrap_or_default();
            anyhow::ensure!(
                content.len() <= backend::MAX_CLIPBOARD_BYTES,
                "clipboard too large"
            );
            let result =
                crate::clipboard::write_text(state.backend.as_ref(), content, &value).await;
            if let Some(id) = value["id"].as_u64() {
                let mut ack = json!({"type":"clipboard_ack","id":id,"step":value["step"]});
                if let Err(error) = result {
                    ack["error"] = error.to_string().into();
                }
                return Ok(Some(Message::Text(ack.to_string().into())));
            }
            result?;
        }
        "restore_display" if state.uses_viewport() => {
            state.displays.restore();
        }
        "resize" => {
            if state.uses_viewport()
                && (value["viewport"] != true
                    || state.backend.paused()
                    || state.backend.lock_screen_epoch().is_some())
            {
                let status = json!({"type":"viewport","id":value["id"],"error":"请先解锁桌面并选择适应窗口"});
                return Ok(Some(Message::Text(status.to_string().into())));
            }
            let width = value.get("width").and_then(|v| v.as_u64()).unwrap_or(0);
            let height = value.get("height").and_then(|v| v.as_u64()).unwrap_or(0);
            let resolution = DisplayMode {
                width: u32::try_from(width).map_err(|_| anyhow::anyhow!("invalid dimensions"))?,
                height: u32::try_from(height).map_err(|_| anyhow::anyhow!("invalid dimensions"))?,
                scale: match value.get("scale") {
                    None => 1.0,
                    Some(value) => value
                        .as_f64()
                        .ok_or_else(|| anyhow::anyhow!("invalid desktop scale"))?,
                },
            };
            let result = state
                .displays
                .resize(state.output.as_deref(), resolution, state.config.fps)
                .await;
            if let (Some(video), Ok(actual)) = (video, &result) {
                video.resizing((actual.width, actual.height));
            }
            if state.uses_viewport() {
                let mut status = json!({"type":"viewport","id":value["id"]});
                match result {
                    Ok(actual) => {
                        status["width"] = actual.width.into();
                        status["height"] = actual.height.into();
                        status["scale"] = actual.scale.into();
                    }
                    Err(error) => status["error"] = error.to_string().into(),
                }
                return Ok(Some(Message::Text(status.to_string().into())));
            }
            result?;
        }
        "video_flow" => anyhow::bail!("unsupported scheduling strategy"),
        "audio" => {
            audio.take();
            if value.get("enabled").and_then(|value| value.as_bool()) == Some(true) {
                anyhow::ensure!(state.config.audio, "audio disabled");
                anyhow::ensure!(
                    source.is_some()
                        && state.audio.available()
                        && !state.backend.audio_paused()
                        && !state.backend.is_stopped(),
                    "audio unavailable"
                );
                *audio = Some(state.audio.start(AudioFormat::Pcm)?);
            }
        }
        _ => {
            let input: InputCommand = serde_json::from_value(value)?;
            input.validate()?;
            timeout(
                Duration::from_millis(500),
                state.backend.input().send(input),
            )
            .await??;
        }
    }
    Ok(None)
}

fn error_message(message: &str) -> Message {
    Message::Text(json!({"type":"error","message":message}).to_string().into())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::{platform::linux::physical_output_selection, session::Session};
    use tower::ServiceExt;

    #[tokio::test]
    async fn unacknowledged_input_release_bars_handoff_for_base_and_transient_backends() {
        use clap::Parser;
        struct BarrierBackend {
            acknowledge: bool,
            stopped: AtomicBool,
            input: mpsc::Sender<InputCommand>,
        }
        impl DesktopBackend for BarrierBackend {
            fn kind(&self) -> BackendKind {
                BackendKind::X11
            }
            fn frames(&self) -> watch::Receiver<Option<Arc<backend::Frame>>> {
                watch::channel(None).1
            }
            fn input(&self) -> mpsc::Sender<InputCommand> {
                self.input.clone()
            }
            fn release_input(&self) -> bool {
                self.acknowledge
            }
            fn stop(&self) {
                self.stopped.store(true, Ordering::Release);
            }
        }
        for transient in [false, true] {
            for acknowledge in [false, true] {
                let directory = tempfile::tempdir().unwrap();
                let config = Config::try_parse_from(["test"]).unwrap();
                let backend = Arc::new(BarrierBackend {
                    acknowledge,
                    stopped: AtomicBool::new(false),
                    input: mpsc::channel(1).0,
                });
                let session = Session::attached(
                    directory.path().into(),
                    directory.path().join("wayland-test"),
                    None,
                    None,
                    None,
                    None,
                );
                let state = AppState::with_backend(config, backend.clone(), session);
                let mut connection = state.clone();
                connection.transient_backend = transient;
                state.controller.store(true, Ordering::Release);
                let released = ControllerLease { state: connection }.release().await;
                assert_eq!(released, acknowledge);
                assert_eq!(state.input_failed(), !acknowledge);
                assert_eq!(
                    backend.stopped.load(Ordering::Acquire),
                    transient || !acknowledge
                );
                assert_eq!(
                    state
                        .controller
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok(),
                    acknowledge,
                    "a missing release acknowledgement must prevent every new controller"
                );
            }
        }
    }

    #[test]
    fn physical_connection_still_advertises_the_services_virtual_desktop() {
        use clap::Parser;
        let directory = tempfile::tempdir().unwrap();
        let mut config = Config::try_parse_from(["test"]).unwrap();
        let session = Session::attached(
            directory.path().into(),
            directory.path().join("wayland-test"),
            None,
            None,
            None,
            None,
        );
        let mut state = AppState::new(
            config.clone(),
            backend::DeferredPortalBackend::new(),
            session,
        );
        state.desktop = DesktopMode::Physical;
        assert_eq!(
            state.desktop_options(Err("unavailable".into()))[0]["available"],
            true
        );
        config.wayland_socket = Some(directory.path().join("physical-wayland"));
        state.config = Arc::new(config.clone());
        assert_eq!(
            state.desktop_options(Err("unavailable".into()))[0]["available"],
            false
        );
        config.wayland_socket = None;
        config.x11_display = Some(":1".into());
        state.config = Arc::new(config);
        assert_eq!(
            state.desktop_options(Err("unavailable".into()))[0]["available"],
            false
        );
    }

    struct MissingOutputMetadata(std::sync::atomic::AtomicUsize);
    impl DisplayController for MissingOutputMetadata {
        fn outputs(&self) -> anyhow::Result<Vec<DisplayOutput>> {
            self.0.fetch_add(1, Ordering::Relaxed);
            anyhow::bail!("RandR extension unavailable")
        }
        fn capabilities(
            &self,
        ) -> futures_util::future::BoxFuture<'_, display_control::DisplayCapabilities> {
            Box::pin(async {
                display_control::DisplayCapabilities {
                    resize: false,
                    resize_scale: false,
                    reason: Some("test display".into()),
                }
            })
        }
        fn resize<'a>(
            &'a self,
            _: Option<&'a str>,
            _: DisplayMode,
            _: u32,
        ) -> futures_util::future::BoxFuture<'a, anyhow::Result<DisplayMode>> {
            Box::pin(async { anyhow::bail!("read-only test display") })
        }
    }

    #[test]
    fn x11_root_capture_survives_missing_randr_but_named_outputs_fail() {
        let displays = MissingOutputMetadata(std::sync::atomic::AtomicUsize::new(0));
        let (outputs, selected) =
            physical_output_selection(BackendKind::X11, None, &displays).unwrap();
        assert!(outputs.is_empty());
        assert!(selected.is_none());
        assert!(physical_output_selection(BackendKind::X11, Some("HDMI-1"), &displays).is_err());
        assert!(physical_output_selection(BackendKind::Wayland, None, &displays).is_err());
    }

    #[test]
    fn portal_chooser_does_not_depend_on_separate_output_metadata() {
        let displays = MissingOutputMetadata(std::sync::atomic::AtomicUsize::new(0));
        let (outputs, selected) =
            physical_output_selection(BackendKind::Portal, None, &displays).unwrap();
        assert!(outputs.is_empty());
        assert!(selected.is_none());
        assert!(physical_output_selection(BackendKind::Portal, Some("eDP-1"), &displays).is_err());
        assert_eq!(displays.0.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn deferred_portal_transport_stays_ready_after_controller_release() {
        use clap::Parser;
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let socket_path = directory.path().join("wayland-test");
        let _socket = std::os::unix::net::UnixListener::bind(&socket_path).unwrap();
        let mut config =
            Config::try_parse_from(["test", "--password", "test-pending-portal-secret"]).unwrap();
        config.wayland_socket = Some(socket_path);
        let session = Session::start(&config).unwrap();
        let backend = Arc::new(crate::backend::DeferredPortalBackend::new());
        let state = AppState::with_backend(config, backend.clone(), session);
        assert_eq!(state.desktop, DesktopMode::Physical);
        assert!(state.backend.frames().borrow().is_none());
        let response = health(State(state.clone())).await.into_response();
        assert_eq!(response.status(), StatusCode::OK);
        let body = axum::body::to_bytes(response.into_body(), 4096)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["requires_consent"], true);
        assert_eq!(body["ready"], true);

        drop(ControllerLease {
            state: state.clone(),
        });
        assert!(
            !backend.is_stopped(),
            "failed consent must leave the base transport available"
        );
        assert_eq!(
            health(State(state)).await.into_response().status(),
            StatusCode::OK
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lock_and_unlock_during_encode_never_publish_old_pixels() {
        use clap::Parser;
        use futures_util::StreamExt;
        use tokio_tungstenite::{
            connect_async,
            tungstenite::{Message as ClientMessage, client::IntoClientRequest},
        };

        struct Lockable {
            frames: watch::Receiver<Option<Arc<crate::backend::Frame>>>,
            input: mpsc::Sender<InputCommand>,
            locked: Arc<AtomicBool>,
            epoch: Arc<AtomicU64>,
        }
        impl DesktopBackend for Lockable {
            fn kind(&self) -> BackendKind {
                BackendKind::X11
            }
            fn frames(&self) -> watch::Receiver<Option<Arc<crate::backend::Frame>>> {
                self.frames.clone()
            }
            fn input(&self) -> mpsc::Sender<InputCommand> {
                self.input.clone()
            }
            fn stop(&self) {}
            fn paused(&self) -> bool {
                self.locked.load(Ordering::Acquire)
            }
            fn privacy_epoch(&self) -> u64 {
                self.epoch.load(Ordering::Acquire)
            }
        }

        let directory = tempfile::tempdir().unwrap();
        let socket_path = directory.path().join("wayland-test");
        let _socket = std::os::unix::net::UnixListener::bind(&socket_path).unwrap();
        let session = Session::attached(
            directory.path().to_owned(),
            socket_path,
            None,
            None,
            None,
            None,
        );
        let mut config =
            Config::try_parse_from(["test", "--password", "test-privacy-secret"]).unwrap();
        config.physical_wayland_socket = Some(directory.path().join("no-physical-desktop"));
        let pixels = [230, 10, 10, 255].repeat(16 * 16);
        let (capture, frames) = watch::channel(Some(Arc::new(crate::backend::Frame::new(
            16,
            16,
            pixels.into(),
        ))));
        let (input, mut commands) = mpsc::channel(128);
        let input_worker = tokio::spawn(async move { while commands.recv().await.is_some() {} });
        let locked = Arc::new(AtomicBool::new(false));
        let epoch = Arc::new(AtomicU64::new(0));
        let mut state = AppState::new(
            config,
            Lockable {
                frames,
                input,
                locked: locked.clone(),
                epoch: epoch.clone(),
            },
            session,
        );
        state.displays = Arc::new(MissingOutputMetadata(std::sync::atomic::AtomicUsize::new(
            0,
        )));
        let (resume_encode, release) = std::sync::mpsc::sync_channel(1);
        let pause = Arc::new(EncodePause {
            entered: tokio::sync::Notify::new(),
            release: Mutex::new(Some(release)),
        });
        state.encode_pause = Some(pause.clone());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async { axum::serve(listener, router(state)).await.unwrap() });
        let mut request = format!("ws://{address}/ws").into_client_request().unwrap();
        request
            .headers_mut()
            .insert("Origin", format!("http://{address}").parse().unwrap());
        request.headers_mut().insert(
            "Authorization",
            format!("Basic {}", STANDARD.encode("lightos:test-privacy-secret"))
                .parse()
                .unwrap(),
        );
        let (mut client, _) = connect_async(request).await.unwrap();
        timeout(Duration::from_secs(3), pause.entered.notified())
            .await
            .unwrap();

        locked.store(true, Ordering::Release);
        epoch.fetch_add(1, Ordering::AcqRel);
        capture.send_replace(None);
        locked.store(false, Ordering::Release);
        epoch.fetch_add(1, Ordering::AcqRel);
        let pixels = [10, 10, 230, 255].repeat(16 * 16);
        capture.send_replace(Some(Arc::new(crate::backend::Frame::new(
            16,
            16,
            pixels.into(),
        ))));
        resume_encode.send(()).unwrap();

        loop {
            let event = timeout(Duration::from_secs(3), client.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            if let ClientMessage::Binary(bytes) = event
                && bytes.first() == Some(&1)
            {
                let image = image::load_from_memory(&bytes[1..]).unwrap().to_rgb8();
                let pixel = image.get_pixel(8, 8);
                assert!(
                    pixel[2] > pixel[0],
                    "pre-lock pixels were published after unlock: {pixel:?}"
                );
                break;
            }
        }
        server.abort();
        input_worker.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn paused_backend_retains_websocket_and_resumes_after_unlock() {
        use clap::Parser;
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::{
            connect_async,
            tungstenite::{Message as ClientMessage, client::IntoClientRequest},
        };
        struct Pausable {
            frames: watch::Receiver<Option<Arc<crate::backend::Frame>>>,
            input: mpsc::Sender<InputCommand>,
            paused: Arc<AtomicBool>,
        }
        impl DesktopBackend for Pausable {
            fn kind(&self) -> BackendKind {
                BackendKind::X11
            }
            fn frames(&self) -> watch::Receiver<Option<Arc<crate::backend::Frame>>> {
                self.frames.clone()
            }
            fn input(&self) -> mpsc::Sender<InputCommand> {
                self.input.clone()
            }
            fn paused(&self) -> bool {
                self.paused.load(Ordering::Acquire)
            }
            fn stop(&self) {}
        }
        struct TestDisplays;
        impl DisplayController for TestDisplays {
            fn outputs(&self) -> anyhow::Result<Vec<DisplayOutput>> {
                Ok(Vec::new())
            }
            fn capabilities(
                &self,
            ) -> futures_util::future::BoxFuture<'_, display_control::DisplayCapabilities>
            {
                Box::pin(async {
                    display_control::DisplayCapabilities {
                        resize: false,
                        resize_scale: false,
                        reason: Some("test read-only display".into()),
                    }
                })
            }
            fn resize<'a>(
                &'a self,
                _: Option<&'a str>,
                _: DisplayMode,
                _: u32,
            ) -> futures_util::future::BoxFuture<'a, anyhow::Result<DisplayMode>> {
                Box::pin(async { anyhow::bail!("test read-only display") })
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let socket_path = directory.path().join("wayland-test");
        let _socket = std::os::unix::net::UnixListener::bind(&socket_path).unwrap();
        let session = Session::attached(
            directory.path().to_owned(),
            socket_path,
            None,
            None,
            None,
            None,
        );
        let mut config =
            Config::try_parse_from(["test", "--password", "test-pause-secret"]).unwrap();
        config.physical_wayland_socket = Some(directory.path().join("no-physical-desktop"));
        let (capture, frames) =
            watch::channel(Some(Arc::new(crate::backend::Frame::test_frame(8, 8))));
        let (input, mut commands) = mpsc::channel(128);
        let input_worker = tokio::spawn(async move {
            while let Some(command) = commands.recv().await {
                if let InputCommand::ReleaseSync { done } = command {
                    let _ = done.send(());
                }
            }
        });
        let paused = Arc::new(AtomicBool::new(false));
        let mut state = AppState::new(
            config,
            Pausable {
                frames,
                input,
                paused: paused.clone(),
            },
            session,
        );
        state.displays = Arc::new(TestDisplays);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async { axum::serve(listener, router(state)).await.unwrap() });
        let mut request = format!("ws://{address}/ws").into_client_request().unwrap();
        request
            .headers_mut()
            .insert("Origin", format!("http://{address}").parse().unwrap());
        request.headers_mut().insert(
            "Authorization",
            format!("Basic {}", STANDARD.encode("lightos:test-pause-secret"))
                .parse()
                .unwrap(),
        );
        let (mut client, _) = connect_async(request).await.unwrap();
        async fn next_event<S>(client: &mut S) -> ClientMessage
        where
            S: futures_util::Stream<
                    Item = Result<ClientMessage, tokio_tungstenite::tungstenite::Error>,
                > + Unpin,
        {
            timeout(Duration::from_secs(3), client.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
        }
        let mut saw_ready = false;
        loop {
            match next_event(&mut client).await {
                ClientMessage::Text(text) => {
                    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                    if value["type"] == "ready" {
                        assert_eq!(
                            value["cursor"], "default",
                            "X11 capture excludes the pointer"
                        );
                        saw_ready = true;
                    }
                }
                ClientMessage::Binary(_) => {
                    assert!(saw_ready);
                    break;
                }
                _ => {}
            }
        }
        paused.store(true, Ordering::Release);
        capture.send_replace(None);
        loop {
            if let ClientMessage::Text(text) = next_event(&mut client).await {
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "desktop_state" {
                    assert_eq!(value["available"], false);
                    break;
                }
            }
        }
        // Policy changes while locked must not refresh a cached raw frame.
        client.send(ClientMessage::Text(r#"{"type":"video_flow","enabled":true,"sequenced":true,"strategy":"quality_first"}"#.into())).await.unwrap();
        assert!(
            timeout(Duration::from_millis(350), client.next())
                .await
                .is_err()
        );
        paused.store(false, Ordering::Release);
        capture.send_replace(Some(Arc::new(crate::backend::Frame::test_frame(8, 8))));
        let mut resumed = false;
        loop {
            match next_event(&mut client).await {
                ClientMessage::Text(text) => {
                    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                    if value["type"] == "desktop_state" {
                        assert_eq!(value["available"], true);
                        resumed = true;
                    }
                }
                ClientMessage::Binary(_) => {
                    assert!(resumed);
                    break;
                }
                ClientMessage::Close(_) => panic!("lock closed the desktop connection"),
                _ => {}
            }
        }
        client.close(None).await.unwrap();
        server.abort();
        input_worker.abort();
    }

    #[tokio::test]
    async fn static_frames_refresh_after_policy_change_or_native_skip_with_pacing() {
        let (captures, mut frames) = watch::channel(1_u32);
        let mut flow = FrameScheduler::new(30).unwrap();
        flow.configure(true, true, SchedulingStrategy::Auto);
        flow.frame_started(Instant::now());
        assert!(
            timeout(
                Duration::from_millis(15),
                wait_for_video_frame(&mut frames, flow.refresh_requested(), None,)
            )
            .await
            .is_err(),
            "a static desktop must stay idle"
        );
        flow.configure(true, true, SchedulingStrategy::QualityFirst);
        timeout(
            Duration::from_millis(100),
            wait_for_video_frame(&mut frames, flow.refresh_requested(), flow.next_frame_at()),
        )
        .await
        .expect("strategy must refresh without a new capture")
        .unwrap();
        flow.begin_frame((800, 600));
        let started = Instant::now();
        flow.frame_started(started);
        flow.frame_skipped();
        let deadline = flow.next_frame_at().unwrap();
        assert!(
            timeout(
                Duration::from_millis(15),
                wait_for_video_frame(&mut frames, flow.refresh_requested(), Some(deadline),)
            )
            .await
            .is_err(),
            "native skip retries must honor pacing"
        );
        // A newer raw capture arriving during pacing must replace the old one.
        captures.send_replace(2);
        wait_for_video_frame(&mut frames, flow.refresh_requested(), Some(deadline))
            .await
            .unwrap();
        assert!(Instant::now() >= deadline);
        assert_eq!(*frames.borrow_and_update(), 2);
        flow.frame_started(Instant::now());
        assert!(
            timeout(
                Duration::from_millis(15),
                wait_for_video_frame(&mut frames, flow.refresh_requested(), None,)
            )
            .await
            .is_err(),
            "one refresh must not repeatedly encode a static image"
        );
    }

    #[tokio::test]
    async fn input_is_delivered_while_control_writer_is_not_draining() {
        let (input, mut received) = mpsc::channel(4);
        let (controls, _blocked_writer) = mpsc::channel(1);
        let (pacing, _) = watch::channel(FrameScheduler::default());
        let messages = [
            "{\"type\":\"clipboard_get\"}",
            "{\"type\":\"move\",\"x\":0.5,\"y\":0.25}",
            "{\"type\":\"button\",\"button\":0,\"pressed\":true}",
            "{\"type\":\"button\",\"button\":0,\"pressed\":false}",
        ];
        let reader = futures_util::stream::iter(
            messages
                .into_iter()
                .map(|message| Ok(Message::Text(message.into()))),
        );
        receive_commands(reader, input, controls, pacing, None).await;
        assert!(matches!(
            received.recv().await.and_then(InputCommand::into_active),
            Some((InputCommand::Move { .. }, None))
        ));
        assert!(matches!(
            received.recv().await,
            Some(InputCommand::Button { pressed: true, .. })
        ));
        assert!(matches!(
            received.recv().await,
            Some(InputCommand::Button { pressed: false, .. })
        ));
    }

    #[tokio::test]
    async fn frame_acknowledgement_releases_only_the_video_gate() {
        let (input, _) = mpsc::channel(1);
        let (controls, _responses) = mpsc::channel(1);
        let mut flow = FrameScheduler::default();
        flow.configure(true, false, SchedulingStrategy::Auto);
        flow.sent(1, Instant::now());
        let (pacing, state) = watch::channel(flow);
        assert!(state.borrow().waiting());
        let reader =
            futures_util::stream::iter([Ok(Message::Text("{\"type\":\"frame_ack\"}".into()))]);
        receive_commands(reader, input, controls, pacing, None).await;
        assert!(!state.borrow().waiting());
        assert!(state.borrow().enabled());
    }

    #[tokio::test]
    async fn stale_jpeg_ack_cannot_release_a_new_h264_keyframe() {
        let (input, _) = mpsc::channel(1);
        let (controls, _) = mpsc::channel(1);
        let mut flow = FrameScheduler::default();
        flow.configure(true, true, SchedulingStrategy::Auto);
        flow.sent(2, Instant::now());
        let (pacing, state) = watch::channel(flow);
        let reader = futures_util::stream::iter([Ok(Message::Text(
            "{\"type\":\"frame_ack\",\"id\":1}".into(),
        ))]);
        receive_commands(
            reader,
            input.clone(),
            controls.clone(),
            pacing.clone(),
            None,
        )
        .await;
        assert!(state.borrow().waiting());
        let reader = futures_util::stream::iter([Ok(Message::Text(
            "{\"type\":\"frame_ack\",\"id\":2}".into(),
        ))]);
        receive_commands(reader, input, controls, pacing, None).await;
        assert!(!state.borrow().waiting());
    }

    #[tokio::test]
    async fn prefixed_index_redirects_without_overlapping_routes() {
        let router = mount_desktop(Router::<()>::new(), "/native/test");
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/native/test")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(response.headers()[header::LOCATION], "/native/test/");
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/native/test/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body = axum::body::to_bytes(response.into_body(), 128 * 1024)
            .await
            .unwrap();
        let html = std::str::from_utf8(&body).unwrap();
        assert!(html.contains(&format!("v{}", env!("CARGO_PKG_VERSION"))));
        assert!(!html.contains("__LIGHTOS_VERSION__"));
    }

    #[tokio::test]
    async fn embedded_logo_is_allowed_by_production_content_security_policy() {
        let desktop =
            mount_desktop(Router::<()>::new(), "/").layer(middleware::from_fn(security_headers));
        let response = desktop
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let policy = response.headers()["content-security-policy"]
            .to_str()
            .unwrap();
        let sources = |directive: &str| {
            policy
                .split(';')
                .find_map(|entry| {
                    let mut words = entry.split_whitespace();
                    (words.next() == Some(directive)).then(|| words.collect::<Vec<_>>())
                })
                .unwrap()
        };
        // Vite's ?inline import embeds the About logo in app.js as a data URI.
        assert!(include_str!("../web/dist/app.js").contains("data:image/webp;base64,"));
        assert!(sources("img-src").contains(&"data:"));
        assert_eq!(sources("script-src"), vec!["'self'"]);
        assert_eq!(sources("default-src"), vec!["'none'"]);
        let html = axum::body::to_bytes(response.into_body(), 128 * 1024)
            .await
            .unwrap();
        assert!(std::str::from_utf8(&html).unwrap().contains("./app.js"));
    }

    #[test]
    fn quality_first_rate_keeps_per_frame_budget_when_fps_falls() {
        let full = encoder_rate(
            1280,
            720,
            30,
            stream_scheduler::RateTarget {
                fps: 30,
                quality_percent: 100,
            },
        );
        let slow = encoder_rate(
            1280,
            720,
            30,
            stream_scheduler::RateTarget {
                fps: 10,
                quality_percent: 100,
            },
        );
        let reduced = encoder_rate(
            1280,
            720,
            30,
            stream_scheduler::RateTarget {
                fps: 30,
                quality_percent: 50,
            },
        );
        assert_eq!(full, slow);
        assert_eq!(full.bitrate_bps / full.fps, slow.bitrate_bps / slow.fps);
        assert_eq!(full.bitrate_bps / 2, reduced.bitrate_bps);
        assert_eq!(jpeg_quality(75, 100), 75);
        assert_eq!(jpeg_quality(75, 20), 35);
        assert_eq!(jpeg_quality(10, 20), 10);
    }

    #[test]
    fn credentials_are_exact_and_allow_colons_in_passwords() {
        let mut headers = HeaderMap::new();
        assert!(!credentials_match(&headers, "user", "secret:one"));
        headers.insert(
            header::AUTHORIZATION,
            format!("Basic {}", STANDARD.encode("user:secret:one"))
                .parse()
                .unwrap(),
        );
        assert!(credentials_match(&headers, "user", "secret:one"));
        assert!(!credentials_match(&headers, "other", "secret:one"));
        assert!(!credentials_match(&headers, "user", "wrong"));
    }

    #[test]
    fn gzip_negotiation_respects_quality_and_raw_clients() {
        let mut headers = HeaderMap::new();
        assert!(!accepts_gzip(&headers));
        for value in ["gzip", "br, gzip;q=0.5", "GZIP; Q=1"] {
            headers.insert(header::ACCEPT_ENCODING, value.parse().unwrap());
            assert!(accepts_gzip(&headers), "{value}");
        }
        for value in [
            "br",
            "gzip;q=0",
            "gzip;Q=0",
            "gzip;q=invalid",
            "gzip;q=2",
            "gzip;q=NaN",
        ] {
            headers.insert(header::ACCEPT_ENCODING, value.parse().unwrap());
            assert!(!accepts_gzip(&headers), "{value}");
        }
    }

    #[tokio::test]
    async fn embedded_asset_selects_encoding_without_cache_mixups() {
        // Cache policy belongs to security_headers, after routing and auth.
        let viewer = mount_desktop(
            Router::<()>::new().route(
                "/app.js",
                get(|headers: HeaderMap| async move {
                    asset(
                        &headers,
                        include_str!("../web/dist/app.js"),
                        include_bytes!("../web/dist/app.js.gz"),
                        "text/javascript; charset=utf-8",
                    )
                }),
            ),
            "/native/test",
        )
        .layer(middleware::from_fn(security_headers));
        for (suffix, cache) in [
            (String::new(), "no-store"),
            ("?v=stale".to_owned(), "no-store"),
            (
                format!("?{}", *VIEWER_REVISION),
                "private, max-age=31536000, immutable",
            ),
        ] {
            for encoding in ["identity", "gzip"] {
                let response = viewer
                    .clone()
                    .oneshot(
                        Request::builder()
                            .uri(format!("/native/test/app.js{suffix}"))
                            .header(header::ACCEPT_ENCODING, encoding)
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                assert_eq!(response.headers()[header::VARY], "Accept-Encoding");
                assert_eq!(response.headers()[header::CACHE_CONTROL], cache);
                let bytes: &[u8] = if encoding == "gzip" {
                    assert_eq!(response.headers()[header::CONTENT_ENCODING], "gzip");
                    include_bytes!("../web/dist/app.js.gz")
                } else {
                    assert!(!response.headers().contains_key(header::CONTENT_ENCODING));
                    include_bytes!("../web/dist/app.js")
                };
                let body = axum::body::to_bytes(response.into_body(), bytes.len())
                    .await
                    .unwrap();
                assert!(body.as_ref() == bytes);
            }
        }
    }

    #[test]
    fn websocket_rejects_foreign_or_missing_origins() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "desktop.example".parse().unwrap());
        assert!(!origin_allowed(&headers));
        headers.insert(header::ORIGIN, "https://attacker.example".parse().unwrap());
        assert!(!origin_allowed(&headers));
        headers.insert(header::ORIGIN, "https://desktop.example".parse().unwrap());
        assert!(origin_allowed(&headers));
        headers.insert("sec-fetch-site", "cross-site".parse().unwrap());
        assert!(!origin_allowed(&headers));
    }
}
