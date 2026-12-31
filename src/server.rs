use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use stream_scheduler::{
    FrameScheduler, LatencySamples, RateTarget, SchedulingStrategy, StreamProfile,
};

use axum::{
    Extension, Router,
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
    CapabilityCache, EncoderBackend, EncoderRate, EncoderSelection, EncoderSettings,
    HardwareEncoders, RgbaScaler, SoftwareEncoders, VideoEncoder, fit_dimensions,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use subtle::ConstantTimeEq;
use tokio::{
    sync::{mpsc, watch},
    time::timeout,
};

use crate::cursor::FileChannel;
use crate::{
    audio::{AudioCapture, AudioCaptureFactory, AudioFormat},
    audio_channel::{self, AudioHub},
    backend::{self, BackendKind, BackendReport, DesktopBackend, InputCommand, PendingPointerMove},
    clipboard::ImageUpload,
    config::Config,
    platform::{HostPlatform, HostSession, SessionLifecycle},
};

mod control;
mod desktop;
mod media;
mod session;
pub(crate) use control::handle_parsed_command;
use control::{ClipboardInput, read_audio};
use desktop::{VideoBounds, frame_privacy_current};
use session::stream_connection;
#[cfg(all(test, target_os = "linux"))]
use {
    control::receive_commands,
    desktop::{parse_video_bounds, wait_for_video_frame},
    policy::{encoder_rate, jpeg_quality},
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

#[derive(Clone, Default, Deserialize)]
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
             "available":displays.virtual_supported, "setup":displays.virtual_setup,
             "reason":if displays.virtual_supported || displays.virtual_setup.is_some() { "" } else { displays.unavailable_reason }},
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
        // A single dependency check supplies both the flag and reason.
        let virtual_status = self.host.virtual_availability(&self.config);
        let virtual_available = virtual_status.is_ok();
        #[cfg(target_os = "linux")]
        let standby = virtual_available
            && physical
                .as_ref()
                .is_ok_and(|report| report.selected == Some(BackendKind::X11))
            && crate::platform::linux::monitor_standby(&self.config, false).is_ok();
        #[cfg(not(target_os = "linux"))]
        let standby = false;
        let virtual_reason = virtual_status.err().unwrap_or_default();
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
        #[cfg(windows)]
        let (primary, authorization) = if primary.as_ref().is_some_and(|displays| {
            !displays.physical && !displays.virtual_supported && displays.virtual_setup.is_some()
        }) && crate::platform::windows_vdd::relay_can_install()
        {
            // First frame can require PnP on an authorized headless machine.
            // Announce startup without opening a new system approval dialog.
            let _ = authorization.send(false);
            crate::platform::windows_vdd::prepare_headless(&cancelled)?;
            (
                self.host.primary_displays(),
                tokio::sync::oneshot::channel().0,
            )
        } else {
            (primary, authorization)
        };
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
    #[cfg(windows)]
    let privileged = crate::platform::windows::consent_host_enabled();
    #[cfg(not(windows))]
    let privileged = false;
    let mut desktop = Router::new()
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
        .route("/desktops", get(desktops));
    #[cfg(windows)]
    if !privileged {
        desktop = desktop.route("/desktops", axum::routing::post(prepare_virtual_display));
    }
    if !privileged {
        desktop = desktop.route("/viewer-input", get(crate::viewer_input::route));
    }
    if crate::files::supported() {
        desktop = desktop
            .route(
                "/upload",
                get(upgrade_files).layer(Extension(FileChannel::Upload)),
            )
            .route(
                "/files",
                get(upgrade_files).layer(Extension(FileChannel::Browse)),
            );
    }
    if crate::clipboard::supported() {
        desktop = desktop.route("/clipboard", get(upgrade_clipboard));
    }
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

#[cfg(windows)]
async fn prepare_virtual_display(State(state): State<AppState>, headers: HeaderMap) -> StatusCode {
    if !origin_allowed(&headers)
        || headers
            .get("x-lightos-virtual-display")
            .is_none_or(|value| value != "prepare")
    {
        return StatusCode::FORBIDDEN;
    }
    let Ok(displays) = tokio::task::spawn_blocking(move || state.host.primary_displays()).await
    else {
        return StatusCode::SERVICE_UNAVAILABLE;
    };
    match displays {
        Some(displays) if displays.virtual_supported => StatusCode::NO_CONTENT,
        Some(displays) if displays.virtual_setup.is_some() => {
            crate::platform::windows_vdd::request(None);
            StatusCode::ACCEPTED
        }
        _ => StatusCode::CONFLICT,
    }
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
            #[cfg(windows)]
            crate::platform::windows::consent_host_warning(
                "Windows controller input release unacknowledged",
                &anyhow::anyhow!("input release barrier failed"),
            );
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

// glibc keeps large, freed frame allocations in worker arenas. Give normal
// reconnects time to reuse them. The browser slot retains this selection only
// until the next controller, so a stale timer cannot trim on every disconnect.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim_after_disconnect(selection: std::sync::Weak<Mutex<DesktopSelection>>) {
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(15)).await;
        if selection.strong_count() == 0 {
            return;
        }
        let _ = tokio::task::spawn_blocking(move || {
            if selection.strong_count() != 0 {
                // malloc_trim is thread-safe and only releases unused pages.
                unsafe { libc::malloc_trim(0) };
            }
        })
        .await;
    });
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
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            let current_target = Arc::downgrade(&selected_target);
            *owner = Some(BrowserController { cancelled: takeover.clone(), target: selected_target.clone() });
            drop(owner);
            let mut lease = ControllerLease { state: state.clone() };
            #[cfg(target_os="linux")]
            if request.desktop.unwrap_or(state.desktop)==DesktopMode::Physical
                && (state.config.on_demand_desktops() || state.backend.kind()==crate::backend::BackendKind::Portal) {
                let unlocked=tokio::select!{
                    biased;
                    _=takeover.cancelled()=>return,
                    outcome=timeout(Duration::from_secs(120),crate::backend::guarded::unlock::before_capture(state.config.clone(),&mut socket))=>outcome,
                };
                if !matches!(unlocked,Ok(Ok(()))){
                    let error=unlocked.ok().and_then(Result::err);
                    let (code,message)=crate::backend::guarded::unlock::failure(error.as_ref());
                    let _=socket.send(Message::Text(json!({"type":"error","code":code,"message":message,"retryable":false}).to_string().into())).await;
                    return;
                }
            }
            // Probe only the encoders, in parallel with desktop startup. The
            // authorized controller still owns all capture and frame delivery.
            let codecs = state.codec_capabilities.clone();
            tokio::spawn(async move { codecs.capabilities(HardwareEncoders::discover()).await; });
            let cancelled = Arc::new(AtomicBool::new(false));
            let initialize_cancelled = cancelled.clone();
            let (authorization, mut authorization_notice) = tokio::sync::oneshot::channel();
            let (_protected_notice_tx, mut protected_notice) = tokio::sync::oneshot::channel::<()>();
            let mut initialize = tokio::task::spawn_blocking(move || {
                #[cfg(windows)]
                let selected = {
                    use crate::platform::windows::{viewer_session_key, wait_for_viewer_desktop};
                    let key = viewer_session_key()?;
                    let mut notice = Some(_protected_notice_tx);
                    let mut waiting = || {
                        if let Some(sender) = notice.take() {
                            let _ = sender.send(());
                        }
                    };
                    let waited = wait_for_viewer_desktop(&key, &initialize_cancelled, &mut waiting)?;
                    match state.clone().select_desktop(request.clone(), initialize_cancelled.clone(), connection_id, authorization) {
                        // Windows can switch after the initial check. Only a
                        // positively identified protected desktop permits retry.
                        Err(_) if !waited && wait_for_viewer_desktop(&key, &initialize_cancelled, waiting)? => {
                            state.select_desktop(request, initialize_cancelled, connection_id, tokio::sync::oneshot::channel().0)?
                        }
                        result => result?,
                    }
                };
                #[cfg(not(windows))]
                let selected = state.select_desktop(request, initialize_cancelled, connection_id, authorization)?;
                *selected_target.lock().unwrap_or_else(|error| error.into_inner()) = DesktopSelection {
                    desktop: selected.desktop,
                    standby: selected.standby,
                    output: selected.output.clone(),
                };
                Ok::<_, anyhow::Error>(selected)
            });
            let mut awaiting_authorization = true;
            let mut awaiting_protected = cfg!(windows);
            let result = loop {
                tokio::select! {
                    biased;
                    _ = takeover.cancelled() => {
                        let _ = timeout(Duration::from_secs(1), socket.send(Message::Text(json!({"type":"controller_replaced"}).to_string().into()))).await;
                        break None;
                    },
                    notice = &mut protected_notice, if awaiting_protected => {
                        awaiting_protected = false;
                        if notice.is_ok() {
                            let message = Message::Text(json!({"type":"desktop_state", "available":false, "reason":"windows_protected_desktop"}).to_string().into());
                            if !matches!(timeout(Duration::from_secs(1), socket.send(message)).await, Ok(Ok(()))) {
                                break None;
                            }
                        }
                    },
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
                    result = &mut initialize => break Some(result),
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
                    #[cfg(all(target_os = "linux", target_env = "gnu"))]
                    if released { trim_after_disconnect(current_target); }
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
                    #[cfg(windows)]
                    let waiting_expired = matches!(&result, Ok(Err(error)) if error.is::<crate::platform::windows::ProtectedDesktopTimeout>());
                    #[cfg(not(windows))]
                    let waiting_expired = false;
                    let error = match result {
                        Ok(Err(error)) => format!("{error:#}"),
                        _ => "桌面连接失败".to_owned(),
                    };
                    tracing::warn!(connection_id, %error, elapsed_ms = started.elapsed().as_millis() as u64, "desktop initialization failed");
                    let message = if waiting_expired {
                        "Finish the prompt on the Windows PC, then reconnect.".to_owned()
                    } else {
                        error
                    };
                    let failure = Message::Text(json!({"type":"error", "message":message, "retryable":false}).to_string().into());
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
    #[cfg(windows)]
    epoch: Option<u64>,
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
async fn upgrade_files(
    Extension(channel): Extension<FileChannel>,
    State(state): State<AppState>,
    Query(request): Query<CursorRequest>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !origin_allowed(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(lease) = state.cursor_hub.attach_files(&request.session, channel) else {
        return StatusCode::CONFLICT.into_response();
    };
    upgrade
        .max_frame_size(64 * 1024)
        .max_message_size(64 * 1024)
        .on_upgrade(move |socket| async move {
            match channel {
                FileChannel::Upload => crate::uploads::connection(socket, lease).await,
                FileChannel::Browse => crate::file_browser::connection(socket, lease).await,
            }
        })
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
    let epoch = state.backend.privacy_epoch();
    #[cfg(windows)]
    if crate::platform::windows::consent_host_enabled()
        && (request.epoch != Some(epoch)
            || !frame_privacy_current(&*state.backend, epoch)
            || state.backend.lock_screen_epoch().is_some())
    {
        return (StatusCode::CONFLICT, "Clipboard desktop changed").into_response();
    }
    upgrade
        .max_message_size(96 * 1024)
        .max_frame_size(96 * 1024)
        .on_upgrade(move |socket| crate::clipboard::connection(socket, lease, state, epoch))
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
        // The heartbeat and the async codec probe can finish after the pause.
        // Ignore only these control messages, keeping a single deadline.
        assert!(
            timeout(Duration::from_millis(350), async {
                loop {
                    let event = next_event(&mut client).await;
                    match event {
                        ClientMessage::Ping(_) => continue,
                        ClientMessage::Text(text)
                            if serde_json::from_str::<serde_json::Value>(&text).unwrap()["type"]
                                == "codec_capabilities" =>
                        {
                            continue;
                        }
                        _ => return event,
                    }
                }
            })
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
    async fn skipped_static_frames_back_off_but_fresh_pixels_win_immediately() {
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
        // A new capture must immediately interrupt a pending static retry.
        let deadline = Instant::now() + Duration::from_secs(1);
        captures.send_replace(2);
        wait_for_video_frame(&mut frames, flow.refresh_requested(), Some(deadline))
            .await
            .unwrap();
        assert!(
            Instant::now() < deadline,
            "fresh pixels must preempt the retry"
        );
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
    fn verified_avc_levels_fit_without_scheduling_frame_delays() {
        use super::policy::avc_picture;
        assert_eq!(avc_picture((3840, 2160), 120, 52), (2784, 1566));
        assert_eq!(avc_picture((3840, 2160), 60, 52), (3840, 2160));
        assert_eq!(avc_picture((2560, 1440), 120, 52), (2560, 1440));
        assert_eq!(avc_picture((1920, 1080), 240, 52), (1920, 1080));
        assert_eq!(avc_picture((1920, 1080), 120, 31), (1920, 1080));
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
