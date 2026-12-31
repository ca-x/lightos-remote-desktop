//! Capture, input and clipboard contracts shared by desktop backends.
//!
//! Session discovery and capability-based selection are separate from display
//! management and distribution-specific initialization.
use anyhow::{Result, bail, ensure};
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc as sync_mpsc,
    },
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

#[cfg(target_os = "linux")]
pub mod guarded;
#[cfg(all(target_os = "linux", feature = "portal"))]
pub(crate) mod kwin;
#[cfg(all(target_os = "linux", feature = "portal"))]
pub(crate) mod mutter;
#[cfg(target_os = "linux")]
pub mod portal;
#[cfg(target_os = "linux")]
mod rgba;
#[cfg(target_os = "linux")]
pub mod selector;
#[cfg(target_os = "linux")]
pub(crate) mod wayland_clipboard;
#[cfg(target_os = "linux")]
pub mod x11;

pub(crate) const MAX_TEXT_BYTES: usize = 16 * 1024;
pub(crate) const MAX_EVDEV_CODE: u32 = 767;
pub const MAX_CLIPBOARD_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    Wayland,
    Portal,
    X11,
    #[cfg(target_os = "windows")]
    Windows,
    #[cfg(target_os = "macos")]
    Macos,
}

/// A cursor observed in the selected capture's coordinate space. Pixels are
/// premultiplied BGRA, independent of the video encoder's resolution.
#[derive(Clone, Debug, PartialEq)]
pub struct CursorFrame {
    pub serial: u64,
    pub visible: bool,
    pub x: f64,
    pub y: f64,
    pub width: u32,
    pub height: u32,
    pub hotspot_x: u32,
    pub hotspot_y: u32,
    pub units_width: u32,
    pub units_height: u32,
    pub pixels: Arc<[u8]>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardRevision {
    pub epoch: u64,
    pub serial: u64,
}

pub trait DesktopBackend: Send + Sync {
    fn kind(&self) -> BackendKind;
    fn pen_supported(&self) -> bool {
        false
    }
    fn pen_failure(&self) -> Option<CancellationToken> {
        None
    }
    fn portal_monitors(&self) -> Option<(Vec<display_control::DisplayOutput>, String)> {
        None
    }
    fn switch_monitor<'a>(&'a self, _name: &'a str) -> BoxFuture<'a, Result<Arc<Frame>>> {
        Box::pin(async { bail!("live monitor switching unavailable") })
    }
    #[cfg(target_os = "linux")]
    fn file_manager(&self) -> tokio::process::Command {
        crate::uploads::file_manager()
    }
    fn paste_keycodes(&self, shift: bool) -> Vec<u32> {
        if shift {
            vec![29, 42, 47]
        } else {
            vec![29, 47]
        }
    }
    fn clipboard_text_input(&self) -> bool {
        false
    }
    fn text_paste_keycodes(&self, shift: bool) -> BoxFuture<'_, Vec<u32>> {
        Box::pin(async move { self.paste_keycodes(shift) })
    }
    /// Whether captured pixels already include the pointer cursor.
    fn cursor_embedded(&self) -> bool {
        false
    }
    fn begin_cursor(&self, _owner: u64) {}
    fn separate_cursor(&self, _owner: u64) {}
    fn release_cursor(&self, _owner: u64) {}
    fn cursor_frames(&self) -> Option<watch::Receiver<Option<Arc<CursorFrame>>>> {
        None
    }
    fn cursor_target(&self) -> Result<(std::path::PathBuf, i32, Option<String>)> {
        bail!("independent cursor unavailable for this desktop backend")
    }
    fn supports_image_clipboard(&self) -> bool {
        false
    }
    fn supports_clipboard_sync(&self) -> bool {
        false
    }
    fn clipboard_revision(&self) -> BoxFuture<'_, Result<ClipboardRevision>> {
        Box::pin(async { bail!("clipboard change notifications unavailable") })
    }
    fn clipboard_files(&self) -> BoxFuture<'_, Result<Vec<std::path::PathBuf>>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn clipboard_html(&self) -> BoxFuture<'_, Result<Option<String>>> {
        Box::pin(async { Ok(None) })
    }
    fn clipboard_write_html<'a>(
        &'a self,
        text: &'a str,
        _html: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        self.clipboard_write(text)
    }
    fn clipboard_read_png(&self) -> BoxFuture<'_, Result<Option<Vec<u8>>>> {
        Box::pin(async { Ok(None) })
    }
    fn clipboard_write_png<'a>(&'a self, _data: &'a [u8]) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { bail!("image clipboard unavailable for this desktop backend") })
    }
    fn frames(&self) -> watch::Receiver<Option<Arc<Frame>>>;
    fn input(&self) -> mpsc::Sender<InputCommand>;
    fn stop(&self);
    /// A temporary privacy/permission pause keeps the transport alive while
    /// withholding frames. A stopped backend instead ends the stream.
    fn paused(&self) -> bool {
        false
    }
    /// Distinguishes an inaccessible Windows protected desktop from a lock
    /// screen or a temporary capture failure. This grants no access.
    fn windows_protected_desktop(&self) -> bool {
        false
    }
    fn windows_consent(&self) -> bool {
        false
    }
    fn windows_input_restricted(&self) -> bool {
        false
    }
    /// Identifies the current system lock screen, when it accepts remote input.
    fn lock_screen_epoch(&self) -> Option<u64> {
        None
    }
    /// Some backends can show an OS lock screen while desktop audio is paused.
    fn audio_paused(&self) -> bool {
        self.paused()
    }
    fn viewer_can_wake_display(&self) -> bool {
        false
    }
    fn wake_display_for_viewer(&self) -> Result<()> {
        Ok(())
    }
    fn is_stopped(&self) -> bool {
        false
    }
    /// No capture or input is opened until a controller selects a desktop.
    fn is_deferred(&self) -> bool {
        false
    }
    /// Changes whenever previously captured physical pixels must be discarded.
    fn privacy_epoch(&self) -> u64 {
        0
    }

    /// An acknowledgement means all input held by this backend was released.
    /// A failed barrier requires stopping the backend and barring new controllers
    /// until the host process has been recovered by its supervisor.
    fn release_input(&self) -> bool {
        let (done, completed) = sync_mpsc::sync_channel(1);
        self.input()
            .try_send(InputCommand::ReleaseSync { done })
            .is_ok()
            && completed.recv_timeout(Duration::from_secs(1)).is_ok()
    }
    /// Final release for a per-controller backend that will not be reused.
    /// Unlike a paste barrier, it may discard input that has not run yet.
    fn finish_input(&self) -> bool {
        self.release_input()
    }
    /// A quiet desktop can be healthy even when admission requires new pixels.
    fn capture_healthy(&self, max_age: Duration) -> bool {
        self.frame_is_fresh(max_age)
    }
    fn frame_is_fresh(&self, max_age: Duration) -> bool {
        self.frames()
            .borrow()
            .as_ref()
            .is_some_and(|frame| frame.captured_at.elapsed() <= max_age)
    }
    fn clipboard_read(&self) -> BoxFuture<'_, Result<String>> {
        Box::pin(async { bail!("clipboard read unavailable for this desktop backend") })
    }
    fn clipboard_write<'a>(&'a self, _text: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async { bail!("clipboard write unavailable for this desktop backend") })
    }
}

#[cfg(target_os = "linux")]
pub use selector::{probe, start_auto, start_selected};

#[derive(Clone, Debug, Serialize)]
pub struct BackendAvailability {
    pub backend: BackendKind,
    pub available: bool,
    pub requires_consent: bool,
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authorized: Option<bool>,
}

/// A stable diagnostic code alongside the complete underlying failure.
#[cfg(target_os = "linux")]
#[derive(Debug)]
pub(crate) struct CapabilityError {
    pub code: &'static str,
    detail: String,
}
#[cfg(target_os = "linux")]
impl CapabilityError {
    pub fn new(code: &'static str, detail: impl std::fmt::Display) -> Self {
        Self {
            code,
            detail: detail.to_string(),
        }
    }
}
#[cfg(target_os = "linux")]
impl std::fmt::Display for CapabilityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}
#[cfg(target_os = "linux")]
impl std::error::Error for CapabilityError {}

#[derive(Clone, Debug, Serialize)]
pub struct BackendReport {
    /// A candidate is not ready until it has produced its first validated frame.
    pub selected: Option<BackendKind>,
    pub candidates: Vec<BackendAvailability>,
}
impl BackendReport {
    pub fn require_available(&self) -> Result<BackendKind> {
        self.selected.ok_or_else(|| {
            anyhow::anyhow!(
                "desktop capture/input unavailable: {}",
                self.candidates
                    .iter()
                    .filter_map(|candidate| candidate.reason.as_deref())
                    .collect::<Vec<_>>()
                    .join("; ")
            )
        })
    }
    pub fn requires_consent(&self) -> bool {
        self.candidates
            .iter()
            .any(|candidate| Some(candidate.backend) == self.selected && candidate.requires_consent)
    }
}

/// Keep discovery and authentication alive without holding a display or input.
pub struct DeferredBackend {
    kind: BackendKind,
    frames: watch::Receiver<Option<Arc<Frame>>>,
    input: mpsc::Sender<InputCommand>,
    stopped: AtomicBool,
}

pub type DeferredPortalBackend = DeferredBackend;

impl DeferredBackend {
    pub fn new() -> Self {
        Self::for_kind(BackendKind::Portal)
    }
    pub fn for_kind(kind: BackendKind) -> Self {
        let (_, frames) = watch::channel(None);
        let (input, _) = mpsc::channel(1);
        Self {
            kind,
            frames,
            input,
            stopped: AtomicBool::new(false),
        }
    }
}

impl Default for DeferredBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopBackend for DeferredBackend {
    fn kind(&self) -> BackendKind {
        self.kind
    }
    fn frames(&self) -> watch::Receiver<Option<Arc<Frame>>> {
        self.frames.clone()
    }
    fn input(&self) -> mpsc::Sender<InputCommand> {
        self.input.clone()
    }
    fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
    }
    fn paused(&self) -> bool {
        true
    }
    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
    fn is_deferred(&self) -> bool {
        true
    }
    fn release_input(&self) -> bool {
        true
    }
}

#[derive(Debug)]
pub struct Frame {
    pub(crate) hdr: Option<Arc<[u8]>>,
    pub width: u32,
    pub height: u32,
    pub(crate) jpeg: OnceLock<(u8, Arc<[u8]>)>,
    pub pixels: Arc<[u8]>,
    #[cfg(target_os = "linux")]
    pub(crate) shm: Option<media_codec::ShmPixels>,
    pub captured_at: Instant,
    // Count acquisition at the source, including frames the latest-only
    // mailbox replaces before encoding. A liveness-only refresh isn't one.
    pub(crate) capture_sequence: u64,
    pub(crate) capture_duration: Option<Duration>,
    // A sampled area estimate, never a reason to skip a captured frame.
    pub(crate) damage: Option<f64>,
    pub(crate) published_at: Instant,
    pub cursor_embedded: bool,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub native: Option<media_codec::NativePixelBuffer>,
    #[cfg(any(windows, target_os = "linux"))]
    pub texture_demand: Option<Arc<AtomicBool>>,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    native_rgba: OnceLock<Arc<[u8]>>,
}

impl Frame {
    #[cfg(windows)]
    pub(crate) fn surface_retired(&self) -> bool {
        self.native
            .as_ref()
            .is_some_and(|surface| surface.is_retired())
    }

    pub(crate) fn mark_published(&mut self, previous: Option<&Frame>) {
        self.capture_sequence =
            previous.map_or(1, |frame| frame.capture_sequence.saturating_add(1));
        self.published_at = Instant::now();
    }

    pub fn new(width: u32, height: u32, pixels: Arc<[u8]>) -> Self {
        let now = Instant::now();
        Self {
            width,
            height,
            pixels,
            #[cfg(target_os = "linux")]
            shm: None,
            hdr: None,
            jpeg: OnceLock::new(),
            captured_at: now,
            capture_sequence: 0,
            capture_duration: None,
            damage: None,
            published_at: now,
            cursor_embedded: false,
            #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
            native: None,
            #[cfg(any(windows, target_os = "linux"))]
            texture_demand: None,
            #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
            native_rgba: OnceLock::new(),
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn test_frame(width: u32, height: u32) -> Self {
        Self::new(
            width,
            height,
            [24, 64, 128, 255].repeat((width * height) as usize).into(),
        )
    }

    pub fn jpeg(&self, quality: u8) -> Result<Arc<[u8]>> {
        let pixels = self.rgba_pixels()?;
        ensure!(
            pixels.len() == self.width as usize * self.height as usize * 4,
            "invalid JPEG pixels"
        );
        if let Some((cached_quality, data)) = self.jpeg.get()
            && *cached_quality == quality
        {
            return Ok(data.clone());
        }
        let data = media_codec::encode_jpeg(self.width, self.height, &pixels, quality)?;
        let _ = self.jpeg.set((quality, data.clone()));
        Ok(data)
    }
    pub fn has_native_pixels(&self) -> bool {
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        {
            self.native.is_some()
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        {
            false
        }
    }
    /// For motion estimation only. Its luma approximation weights R and B equally.
    pub(crate) fn sample_pixels(&self) -> &[u8] {
        #[cfg(target_os = "linux")]
        if let Some(shm) = &self.shm {
            return &shm.map;
        }
        &self.pixels
    }

    pub fn rgba_pixels(&self) -> Result<Arc<[u8]>> {
        #[cfg(target_os = "linux")]
        if let Some(shm) = &self.shm {
            return Ok(self.native_rgba.get_or_init(|| shm.rgba()).clone());
        }
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        if let Some(buffer) = &self.native {
            if let Some(pixels) = self.native_rgba.get() {
                return Ok(pixels.clone());
            }
            #[cfg(target_os = "macos")]
            let pixels = media_codec::videotoolbox::rgba(buffer)?;
            #[cfg(any(windows, target_os = "linux"))]
            let pixels = buffer.rgba()?;
            let _ = self.native_rgba.set(pixels.clone());
            return Ok(pixels);
        }
        Ok(self.pixels.clone())
    }
}

/// Internal input authorization survives the async queue and Unicode worker.
#[derive(Debug, Clone)]
pub struct InputGuard {
    pub(crate) cancellation: CancellationToken,
    pub(crate) lock_cancellation: Option<CancellationToken>,
    pub(crate) lock_screen_epoch: Option<u64>,
    #[cfg(windows)]
    pub(crate) desktop_epoch: Option<u64>,
    pub(crate) deadline: Instant,
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) probe: Option<Arc<TextProbe>>,
}
#[cfg(all(test, target_os = "linux"))]
#[derive(Debug)]
pub(crate) struct TextProbe {
    pub(crate) first_batch: sync_mpsc::SyncSender<()>,
    pub(crate) resume: Mutex<sync_mpsc::Receiver<()>>,
}
impl InputGuard {
    pub(crate) fn new(cancellation: CancellationToken, deadline: Instant) -> Self {
        Self {
            cancellation,
            lock_cancellation: None,
            lock_screen_epoch: None,
            #[cfg(windows)]
            desktop_epoch: None,
            deadline,
            #[cfg(all(test, target_os = "linux"))]
            probe: None,
        }
    }
    pub(crate) fn active(&self) -> bool {
        !self.cancellation.is_cancelled()
            && !self
                .lock_cancellation
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
            && Instant::now() < self.deadline
    }
}

/// Absolute moves can replace earlier moves until the input worker takes them.
#[derive(Debug, Clone)]
pub struct PendingPointerMove(Arc<Mutex<Option<(f64, f64)>>>);

impl PendingPointerMove {
    pub(crate) fn new(x: f64, y: f64) -> Self {
        Self(Arc::new(Mutex::new(Some((x, y)))))
    }

    pub(crate) fn replace(&self, x: f64, y: f64) -> bool {
        let mut point = self.0.lock().unwrap_or_else(|error| error.into_inner());
        // A locked or stopped backend may discard the command without taking
        // its position. The producer alone cannot deliver another move.
        if point.is_none() || Arc::strong_count(&self.0) == 1 {
            return false;
        }
        *point = Some((x, y));
        true
    }

    fn take(&self) -> Option<(f64, f64)> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum InputCommand {
    Pen {
        sample: crate::pen::Sample,
    },
    Move {
        x: f64,
        y: f64,
    },
    #[serde(skip)]
    PendingMove {
        position: PendingPointerMove,
    },
    Button {
        button: u32,
        pressed: bool,
    },
    Key {
        code: u32,
        pressed: bool,
    },
    Chord {
        codes: Vec<u32>,
    },
    Scroll {
        x: f64,
        y: f64,
    },
    Release,
    #[serde(skip)]
    Guarded {
        command: Box<InputCommand>,
        guard: InputGuard,
    },
    #[serde(skip)]
    ReleaseSync {
        done: sync_mpsc::SyncSender<()>,
    },
    Text {
        text: String,
    },
}

impl InputCommand {
    pub(crate) fn into_active(self) -> Option<(Self, Option<InputGuard>)> {
        let (command, guard) = match self {
            Self::Guarded { command, guard } => {
                if !guard.active() {
                    return None;
                }
                (*command, Some(guard))
            }
            command => (command, None),
        };
        let command = match command {
            Self::PendingMove { position } => {
                let (x, y) = position.take()?;
                Self::Move { x, y }
            }
            command => command,
        };
        Some((command, guard))
    }
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Pen { sample } => sample.validate()?,
            Self::Move { x, y } => ensure!(
                x.is_finite()
                    && y.is_finite()
                    && (0.0..=1.0).contains(x)
                    && (0.0..=1.0).contains(y),
                "pointer coordinates must be finite and normalized to 0..1"
            ),
            Self::Button { button, .. } => {
                ensure!(*button <= 2, "unsupported mouse button");
            }
            Self::Key { code, .. } => {
                ensure!((1..=MAX_EVDEV_CODE).contains(code), "invalid evdev keycode");
            }
            Self::Chord { codes } => {
                ensure!(!codes.is_empty() && codes.len() <= 8, "invalid key chord");
                ensure!(
                    codes.iter().all(|code| (1..=MAX_EVDEV_CODE).contains(code)),
                    "invalid chord keycode"
                );
                ensure!(
                    codes
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        == codes.len(),
                    "duplicate chord keycode"
                );
            }
            Self::Scroll { x, y } => ensure!(
                x.is_finite() && y.is_finite() && x.abs() <= 1000.0 && y.abs() <= 1000.0,
                "scroll coordinates must be finite and within -1000..1000"
            ),
            Self::Text { text } => {
                ensure!(text.len() <= MAX_TEXT_BYTES, "text exceeds 16 KiB");
                ensure!(
                    text.chars().all(|character| !character.is_control()
                        || matches!(character, '\n' | '\r' | '\t')),
                    "unsupported text control character"
                );
            }
            Self::Guarded { command, .. } => command.validate()?,
            Self::PendingMove { .. } | Self::Release | Self::ReleaseSync { .. } => {}
        }
        Ok(())
    }
}

/// Standard terminal applications use Ctrl+Shift+V, while ordinary text fields
/// use Ctrl+V. Never replace PRIMARY merely to guess which paste binding works:
/// acquiring PRIMARY can clear the destination widget's current selection.
#[cfg(target_os = "linux")]
pub(crate) fn terminal_app(app: &str) -> bool {
    matches!(
        app.to_ascii_lowercase().trim_end_matches(".desktop"),
        "foot"
            | "footclient"
            | "kitty"
            | "alacritty"
            | "ghostty"
            | "com.mitchellh.ghostty"
            | "xterm"
            | "uxterm"
            | "rxvt"
            | "urxvt"
            | "st"
            | "wezterm"
            | "org.wezfurlong.wezterm"
            | "gnome-terminal"
            | "gnome-terminal-server"
            | "org.gnome.terminal"
            | "org.gnome.console"
            | "org.gnome.ptyxis"
            | "ptyxis"
            | "kgx"
            | "konsole"
            | "org.kde.konsole"
            | "yakuake"
            | "org.kde.yakuake"
            | "xfce4-terminal"
            | "org.xfce.terminal"
            | "mate-terminal"
            | "tilix"
            | "com.gexperts.tilix"
            | "terminator"
            | "com.raggesilver.blackbox"
            | "blackbox"
            | "contour"
            | "tabby"
            | "warp"
            | "dev.warp.warp"
    )
}
#[cfg(target_os = "linux")]
pub(crate) fn linux_text_paste_keys(shift: bool, terminal: bool) -> Vec<u32> {
    if shift || terminal {
        vec![29, 42, 47]
    } else {
        vec![29, 47]
    }
}
