//! Shared native host runtime. OS providers own capture/session APIs; enigo and
//! arboard own native input and clipboard integration.
use super::viewport::{Lease, Mailbox, Request};
use super::*;
use crate::backend::{BackendAvailability, Frame, InputCommand, MAX_CLIPBOARD_BYTES};
use anyhow::{Context, bail};
use display_control::{DisplayCapabilities, DisplayMode};
use enigo::{Axis, Button, Direction, Enigo, Keyboard, Mouse, Settings};
use futures_util::future::BoxFuture;
use std::{
    collections::BTreeSet,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};

// Query optional damage metadata at most once per display sample window.
// Rectangles may overlap, so use only a conservative upper bound. Keep
// neither coordinates nor a copy of the pixels.
#[derive(Default)]
pub(super) struct DamageSample {
    last: Option<(Instant, u32, u32)>,
    fraction: Option<f64>,
}
impl DamageSample {
    pub(super) fn sample<I: Iterator<Item = (f64, f64)>>(
        &mut self,
        width: u32,
        height: u32,
        regions: impl FnOnce() -> Option<I>,
    ) -> Option<f64> {
        if let Some((at, w, h)) = self.last
            && (width, height) == (w, h)
            && at.elapsed() < Duration::from_millis(80)
        {
            return self.fraction;
        }
        self.last = Some((Instant::now(), width, height));
        self.fraction = None;
        let mut area = 0.;
        let full = f64::from(width) * f64::from(height);
        for (w, h) in regions()? {
            if !(w.is_finite() && h.is_finite() && w > 0. && h > 0.) {
                return None;
            }
            area += w * h;
            if area >= full {
                break;
            }
        }
        self.fraction = (area > 0. && full > 0.).then(|| (area / full).min(1.));
        self.fraction
    }
}

pub struct NativeHost {
    platform: Arc<dyn NativePlatform>,
}
impl NativeHost {
    pub fn new(platform: Arc<dyn NativePlatform>) -> Self {
        Self { platform }
    }
}
struct NativeSession {
    platform: Arc<dyn NativePlatform>,
    key: String,
}
impl SessionLifecycle for NativeSession {
    fn healthy(&mut self) -> bool {
        self.platform.session_key().is_ok_and(|key| key == self.key)
    }
    fn is_owned(&self) -> bool {
        false
    }
}
struct NativeDisplays(Arc<dyn NativePlatform>, Option<Arc<Mailbox>>);
impl DisplayController for NativeDisplays {
    fn outputs(&self) -> Result<Vec<DisplayOutput>> {
        Ok(self
            .0
            .displays()?
            .into_iter()
            .filter(|d| !viewport::is_virtual(&d.name))
            .collect())
    }
    fn capabilities(&self) -> BoxFuture<'_, DisplayCapabilities> {
        Box::pin(async {
            DisplayCapabilities {
                resize: self.1.is_some(),
                resize_scale: self.1.is_some() && cfg!(target_os = "macos"),
                reason: None,
            }
        })
    }
    fn restore(&self) {
        if let Some(mailbox) = &self.1 {
            mailbox.restore();
        }
    }
    fn resize<'a>(
        &'a self,
        _: Option<&'a str>,
        mode: DisplayMode,
        _: u32,
    ) -> BoxFuture<'a, Result<DisplayMode>> {
        Box::pin(async move {
            self.1
                .as_ref()
                .context("desktop is not connected")?
                .resize(mode)
                .await
        })
    }
}

impl HostPlatform for NativeHost {
    fn physical_displays(&self, _: &Config) -> Result<Arc<dyn DisplayController>> {
        Ok(Arc::new(NativeDisplays(self.platform.clone(), None)))
    }
    fn physical_key(&self, _: &Config) -> Result<String> {
        self.platform.session_key()
    }
    fn primary_displays(&self) -> Option<PrimaryDisplays> {
        let status = viewport::status();
        #[cfg(windows)]
        let status = if super::windows_vdd::setup_state() == "pending" {
            PrimaryDisplays {
                virtual_supported: false,
                virtual_setup: Some("pending"),
                ..status
            }
        } else {
            status
        };
        Some(status)
    }
    fn virtual_availability(&self, _: &Config) -> Result<(), String> {
        match self.primary_displays() {
            Some(status) if status.virtual_supported => Ok(()),
            Some(status) => Err(status.unavailable_reason.to_owned()),
            None => Err("此主机尚不支持独立虚拟桌面".into()),
        }
    }
    fn probe_physical(
        &self,
        config: &Config,
        cancelled: Option<&AtomicBool>,
    ) -> Result<BackendReport> {
        let result = probe_native(self.platform.clone(), config.fps, cancelled);
        Ok(BackendReport {
            selected: result.as_ref().ok().map(|_| self.platform.kind()),
            candidates: vec![BackendAvailability {
                backend: self.platform.kind(),
                available: result.is_ok(),
                requires_consent: false,
                reason: result.err().map(|e| format!("{e:#}")),
                reason_code: None,
                authorized: None,
            }],
        })
    }
    fn open(&self, _: &Config, cancelled: Arc<AtomicBool>) -> Result<HostSession> {
        // Keep the host alive across monitor removal. Creating a screen or
        // opening capture is only allowed after taking the controller gate.
        ensure!(
            !cancelled.load(Ordering::Acquire),
            "desktop startup cancelled"
        );
        // A deferred transport may listen on the same live Windows session
        // while UAC owns the input desktop. Viewer admission still checks the
        // actual surface and never opens capture or input in this state.
        let key = self.platform.session_key()?;
        #[cfg(windows)]
        let verify = !super::windows::consent_host_enabled()
            && !matches!(
                self.platform.capture_access(&key),
                Ok(NativeAccess::Protected)
            );
        #[cfg(not(windows))]
        let verify = true;
        if verify {
            self.platform.permissions()?.require_granted()?;
        }
        Ok(HostSession {
            backend: Arc::new(crate::backend::DeferredBackend::for_kind(
                self.platform.kind(),
            )),
            displays: Arc::new(NativeDisplays(self.platform.clone(), None)),
            lifecycle: Box::new(NativeSession {
                platform: self.platform.clone(),
                key,
            }),
            audio: self.platform.audio(),
            output: None,
            outputs: Vec::new(),
        })
    }
    fn open_virtual(&self, config: &Config, cancelled: Arc<AtomicBool>) -> Result<HostSession> {
        self.open_virtual_primary(config, cancelled, None, false)
    }
    fn open_virtual_primary(
        &self,
        config: &Config,
        cancelled: Arc<AtomicBool>,
        initial: Option<DisplayMode>,
        standby: bool,
    ) -> Result<HostSession> {
        self.open_primary(config, None, cancelled, true, initial, standby)
    }
    fn open_physical(
        &self,
        config: &Config,
        output: Option<String>,
        cancelled: Arc<AtomicBool>,
        _: tokio::sync::oneshot::Sender<bool>,
    ) -> Result<HostSession> {
        self.open_primary(config, output, cancelled, false, None, false)
    }
}

impl NativeHost {
    fn open_primary(
        &self,
        config: &Config,
        output: Option<String>,
        cancelled: Arc<AtomicBool>,
        virtual_primary: bool,
        initial: Option<DisplayMode>,
        standby: bool,
    ) -> Result<HostSession> {
        ensure!(
            !cancelled.load(Ordering::Acquire),
            "desktop startup cancelled"
        );
        self.platform.permissions()?.require_granted()?;
        let key = self.platform.session_key()?;
        let surface = self
            .platform
            .session_surface(&key)?
            .context("desktop is locked or unavailable")?;
        if surface == NativeSurface::LockScreen && !standby {
            self.platform.wake_lock_display()?;
        }
        let initial = initial.filter(|_| virtual_primary && surface == NativeSurface::Desktop);
        let (lease, primary) = Lease::acquire(virtual_primary, initial, config.fps, standby)?;
        let requested = primary.as_deref().or_else(|| {
            (surface == NativeSurface::Desktop)
                .then_some(output.as_deref())
                .flatten()
        });
        // Both WindowServer and WGC publish hotplug changes asynchronously.
        // Never substitute an unrelated screen for an explicit selection.
        let deadline = Instant::now() + Duration::from_secs(3);
        let (mut outputs, selected) = loop {
            ensure!(
                !cancelled.load(Ordering::Acquire),
                "desktop startup cancelled"
            );
            let result = self.platform.displays().and_then(|mut outputs| {
                if !virtual_primary {
                    outputs.retain(|d| !viewport::is_virtual(&d.name));
                    outputs.sort_by_key(|d| (d.x != 0 || d.y != 0) as u8);
                }
                let selected = outputs
                    .iter()
                    .find(|d| requested.is_none_or(|name| d.name == name))
                    .context("所选显示器尚未就绪")?
                    .clone();
                if virtual_primary {
                    ensure!(
                        viewport::is_virtual(&selected.name),
                        "虚拟主屏尚未就绪，已停止连接物理屏"
                    );
                }
                Ok((outputs, selected))
            });
            match result {
                Ok(found) => break found,
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(100))
                }
                Err(error) => return Err(error),
            }
        };
        if virtual_primary {
            // Keep the measured backing scale for the ready message, without
            // offering this synthetic output in the physical monitor menu.
            outputs.retain(|d| d.name == selected.name);
            if standby && surface == NativeSurface::LockScreen {
                // Only prepare sign-in once the local monitors are detached.
                ensure!(viewport::virtual_only(), "本机显示器尚未停用");
                self.platform.wake_lock_display()?;
            }
        }
        let backend = Arc::new(NativeBackend::start(
            self.platform.clone(),
            key.clone(),
            selected.clone(),
            config.fps,
            cancelled,
            lease,
        )?);
        Ok(HostSession {
            displays: Arc::new(NativeDisplays(
                self.platform.clone(),
                Some(backend.shared.viewport.clone()),
            )),
            backend,
            lifecycle: Box::new(NativeSession {
                platform: self.platform.clone(),
                key,
            }),
            audio: self.platform.audio(),
            output: Some(selected.name),
            outputs,
        })
    }
}

struct Shared {
    stopped: AtomicBool,
    paused: AtomicBool,
    protected_desktop: AtomicBool,
    epoch: AtomicU64,
    lock_screen: AtomicBool,
    #[cfg(windows)]
    consent: AtomicU64,
    #[cfg(windows)]
    input_restricted: AtomicBool,
    frames: watch::Sender<Option<Arc<Frame>>>,
    cursors: watch::Sender<Option<Arc<crate::backend::CursorFrame>>>,
    output: Mutex<DisplayOutput>,
    publish_gate: Mutex<()>,
    viewport: Arc<Mailbox>,
    final_release: OnceLock<std::sync::mpsc::SyncSender<()>>,
    input_released: AtomicBool,
    last_display_check: Mutex<Option<Instant>>,
    awaiting_change: Mutex<Option<Instant>>,
}
impl Shared {
    fn pause(&self) {
        self.pause_capture(false);
    }
    fn pause_capture(&self, protected: bool) {
        let _gate = self.publish_gate.lock().unwrap_or_else(|e| e.into_inner());
        let changed = self.protected_desktop.swap(protected, Ordering::AcqRel) != protected;
        let was_paused = self.paused.swap(true, Ordering::AcqRel);
        if !was_paused {
            self.epoch.fetch_add(1, Ordering::AcqRel);
        }
        if !was_paused || changed {
            self.frames.send_replace(None);
            self.cursors.send_replace(None);
        }
    }
    fn stop(&self) {
        let _gate = self.publish_gate.lock().unwrap_or_else(|e| e.into_inner());
        self.stopped.store(true, Ordering::Release);
        self.paused.store(true, Ordering::Release);
        self.epoch.fetch_add(1, Ordering::AcqRel);
        self.frames.send_replace(None);
        self.cursors.send_replace(None);
    }
    fn publish(&self, mut frame: Frame, epoch: u64, surface: NativeSurface) -> bool {
        let _gate = self.publish_gate.lock().unwrap_or_else(|e| e.into_inner());
        if self.stopped.load(Ordering::Acquire) || self.epoch.load(Ordering::Acquire) != epoch {
            return false;
        }
        self.lock_screen
            .store(surface == NativeSurface::LockScreen, Ordering::Release);
        #[cfg(windows)]
        self.consent.store(
            if let NativeSurface::WindowsConsent(id) = surface {
                id
            } else {
                0
            },
            Ordering::Release,
        );
        self.protected_desktop.store(false, Ordering::Release);
        self.paused.store(false, Ordering::Release);
        self.frames.send_if_modified(|latest| {
            let changed = latest.as_ref().is_none_or(|previous| {
                frame.has_native_pixels()
                    || previous.width != frame.width
                    || previous.height != frame.height
                    || previous.pixels.as_ref() != frame.pixels.as_ref()
            });
            if !changed && let Some(previous) = latest.as_ref() {
                frame.pixels = previous.pixels.clone();
                frame.jpeg = previous.jpeg.clone();
            }
            frame.mark_published(latest.as_deref());
            *latest = Some(Arc::new(frame));
            changed
        });
        true
    }

    fn displayed_surface(&self) -> Option<NativeSurface> {
        if self.paused.load(Ordering::Acquire) {
            return None;
        }
        #[cfg(windows)]
        if let id @ 1.. = self.consent.load(Ordering::Acquire) {
            return Some(NativeSurface::WindowsConsent(id));
        }
        Some(if self.lock_screen.load(Ordering::Acquire) {
            NativeSurface::LockScreen
        } else {
            NativeSurface::Desktop
        })
    }
}
const WORKER_STOP_TIMEOUT: Duration = Duration::from_secs(2);
const STATIC_RECAPTURE_INTERVAL: Duration = Duration::from_secs(2);

pub struct NativeBackend {
    platform: Arc<dyn NativePlatform>,
    key: String,
    shared: Arc<Shared>,
    input: mpsc::Sender<InputCommand>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}
impl NativeBackend {
    fn start(
        platform: Arc<dyn NativePlatform>,
        key: String,
        output: DisplayOutput,
        fps: u32,
        cancelled: Arc<AtomicBool>,
        lease: Lease,
    ) -> Result<Self> {
        let (frames, _) = watch::channel(None);
        let (cursors, _) = watch::channel(None);
        let shared = Arc::new(Shared {
            stopped: AtomicBool::new(false),
            paused: AtomicBool::new(true),
            protected_desktop: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            lock_screen: AtomicBool::new(false),
            #[cfg(windows)]
            consent: AtomicU64::new(0),
            #[cfg(windows)]
            input_restricted: AtomicBool::new(false),
            frames,
            cursors,
            output: Mutex::new(output),
            publish_gate: Mutex::new(()),
            viewport: Arc::default(),
            final_release: OnceLock::new(),
            input_released: AtomicBool::new(false),
            last_display_check: Mutex::new(None),
            awaiting_change: Mutex::new(None),
        });
        let (input, receive) = mpsc::channel(64);
        let (ready, started) = std::sync::mpsc::sync_channel(2);
        let backend = Self {
            platform: platform.clone(),
            key: key.clone(),
            shared: shared.clone(),
            input,
            workers: Mutex::new(Vec::new()),
        };
        let capture_platform = platform.clone();
        if platform.supports_cursor() {
            let cursor_platform = platform.clone();
            let cursor_state = shared.clone();
            let cursor_cancelled = cancelled.clone();
            let worker = std::thread::Builder::new()
                .name("native-cursor".into())
                .spawn(move || {
                    while !cursor_state.stopped.load(Ordering::Acquire)
                        && !cursor_cancelled.load(Ordering::Acquire)
                    {
                        let epoch = cursor_state.epoch.load(Ordering::Acquire);
                        if !cursor_state.paused.load(Ordering::Acquire) {
                            let output = cursor_state
                                .output
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .clone();
                            let previous = cursor_state.cursors.borrow().clone();
                            let frame = cursor_platform.cursor_frame(&output, previous.as_deref());
                            let _gate = cursor_state
                                .publish_gate
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            if !cursor_state.paused.load(Ordering::Acquire)
                                && !cursor_state.stopped.load(Ordering::Acquire)
                                && cursor_state.epoch.load(Ordering::Acquire) == epoch
                            {
                                cursor_state.cursors.send_if_modified(|latest| {
                                    // A failed sample must not clear the last usable
                                    // pointer within the same desktop epoch.
                                    let next = match frame {
                                        Ok(Some(frame)) => Some(Arc::new(frame)),
                                        _ if cfg!(target_os = "macos")
                                            && !cursor_state
                                                .lock_screen
                                                .load(Ordering::Acquire) =>
                                        {
                                            return false;
                                        }
                                        _ => None,
                                    };
                                    if *latest == next {
                                        return false;
                                    }
                                    *latest = next;
                                    true
                                });
                            }
                        }
                        std::thread::sleep(Duration::from_millis(16));
                    }
                })?;
            backend.workers.lock().unwrap().push(worker);
        }
        let capture_state = shared.clone();
        let capture_key = key.clone();
        let capture_cancelled = cancelled.clone();
        let capture_ready = ready.clone();
        let worker = std::thread::Builder::new()
            .name("native-capture".into())
            .spawn(move || {
                let result = run_capture(
                    capture_platform.as_ref(),
                    &capture_key,
                    fps,
                    &capture_state,
                    &capture_cancelled,
                    capture_ready.clone(),
                    lease,
                );
                if let Err(error) = result {
                    let _ = capture_ready.try_send(Err(anyhow::anyhow!("{error:#}")));
                    #[cfg(windows)]
                    super::windows::consent_host_warning("Windows capture worker stopped", &error);
                    tracing::warn!(%error, "native capture stopped");
                }
                capture_state.stop();
            })?;
        backend.workers.lock().unwrap().push(worker);
        let worker = std::thread::Builder::new()
            .name("native-input".into())
            .spawn(move || {
                let result = run_input(
                    platform.as_ref(),
                    &key,
                    &shared,
                    receive,
                    &cancelled,
                    ready.clone(),
                );
                shared
                    .input_released
                    .store(result.is_ok(), Ordering::Release);
                if let Err(error) = result {
                    let _ = ready.try_send(Err(anyhow::anyhow!("{error:#}")));
                    #[cfg(windows)]
                    super::windows::consent_host_warning("Windows input worker stopped", &error);
                    tracing::warn!(%error, "native input stopped");
                }
                shared.stop();
            })?;
        backend.workers.lock().unwrap().push(worker);
        let deadline = Instant::now() + Duration::from_secs(8);
        for _ in 0..2 {
            started
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .context("native desktop first frame/input initialization timed out")??;
        }
        Ok(backend)
    }
    fn clipboard_ready(&self) -> Result<()> {
        ensure!(crate::clipboard::supported(), "clipboard unavailable");
        ensure!(
            !self.is_stopped() && !self.paused() && self.platform.session_active()?,
            "desktop locked or unavailable"
        );
        self.platform.permissions()?.require_granted()
    }

    async fn clipboard_task<T: Send + 'static>(
        &self,
        operation: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let epoch = self.privacy_epoch();
        self.clipboard_ready()?;
        let shared = self.shared.clone();
        let platform = self.platform.clone();
        let result = tokio::task::spawn_blocking(move || {
            platform.permissions()?.require_granted()?;
            let run = || {
                ensure!(
                    !shared.stopped.load(Ordering::Acquire)
                        && shared.displayed_surface() == Some(NativeSurface::Desktop)
                        && shared.epoch.load(Ordering::Acquire) == epoch
                        && platform.session_active()?,
                    "clipboard desktop changed"
                );
                operation()
            };
            #[cfg(windows)]
            return super::windows::with_desktop_user(run);
            #[cfg(not(windows))]
            run()
        })
        .await??;
        ensure!(self.privacy_epoch() == epoch, "clipboard desktop changed");
        self.clipboard_ready()?;
        Ok(result)
    }
}
impl DesktopBackend for NativeBackend {
    fn pen_supported(&self) -> bool {
        crate::pen::supported()
    }
    fn paste_keycodes(&self, shift: bool) -> Vec<u32> {
        let modifier = if cfg!(target_os = "macos") { 125 } else { 29 };
        if shift {
            vec![modifier, 42, 47]
        } else {
            vec![modifier, 47]
        }
    }
    fn kind(&self) -> BackendKind {
        self.platform.kind()
    }
    fn cursor_embedded(&self) -> bool {
        false
    }
    fn cursor_frames(&self) -> Option<watch::Receiver<Option<Arc<crate::backend::CursorFrame>>>> {
        self.platform
            .supports_cursor()
            .then(|| self.shared.cursors.subscribe())
    }
    fn frames(&self) -> watch::Receiver<Option<Arc<Frame>>> {
        self.shared.frames.subscribe()
    }
    fn input(&self) -> mpsc::Sender<InputCommand> {
        self.input.clone()
    }
    fn release_input(&self) -> bool {
        // A hot-unplug can close the capture worker first. In that case the
        // input worker releases all held keys on exit and cannot read a new
        // barrier. Never admit another viewer without either acknowledgement.
        let deadline = Instant::now() + Duration::from_secs(1);
        let (done, ack) = std::sync::mpsc::sync_channel(1);
        if self
            .input
            .try_send(InputCommand::ReleaseSync { done })
            .is_ok()
            && ack.recv_timeout(Duration::from_secs(1)).is_ok()
        {
            return true;
        }
        while self.is_stopped()
            && Instant::now() < deadline
            && !self.shared.input_released.load(Ordering::Acquire)
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.shared.input_released.load(Ordering::Acquire)
    }
    fn finish_input(&self) -> bool {
        // The normal FIFO may be full or contain seconds of obsolete events.
        // Only the input worker can acknowledge releasing the held keys.
        if self.shared.input_released.load(Ordering::Acquire) {
            return true;
        }
        let (done, ack) = std::sync::mpsc::sync_channel(1);
        if self.shared.final_release.set(done).is_err() {
            return false;
        }
        if ack.recv_timeout(Duration::from_secs(1)).is_ok()
            || self.shared.input_released.load(Ordering::Acquire)
        {
            return true;
        }
        tracing::warn!(
            stopped = self.is_stopped(),
            pending = self.input.max_capacity() - self.input.capacity(),
            "native final input release timed out"
        );
        false
    }
    fn stop(&self) {
        self.shared.stop();
        let deadline = Instant::now() + WORKER_STOP_TIMEOUT;
        let workers = std::mem::take(&mut *self.workers.lock().unwrap_or_else(|e| e.into_inner()));
        for worker in workers {
            join_until(worker, deadline);
        }
    }
    fn is_stopped(&self) -> bool {
        self.shared.stopped.load(Ordering::Acquire)
    }
    fn paused(&self) -> bool {
        self.shared.paused.load(Ordering::Acquire)
    }
    fn windows_protected_desktop(&self) -> bool {
        self.paused() && self.shared.protected_desktop.load(Ordering::Acquire)
    }
    #[cfg(windows)]
    fn windows_consent(&self) -> bool {
        matches!(
            self.shared.displayed_surface(),
            Some(NativeSurface::WindowsConsent(_))
        )
    }
    #[cfg(windows)]
    fn windows_input_restricted(&self) -> bool {
        !self.is_stopped()
            && self.shared.displayed_surface() == Some(NativeSurface::Desktop)
            && self.shared.input_restricted.load(Ordering::Acquire)
    }
    fn capture_healthy(&self, max_age: Duration) -> bool {
        // Only a health probe may use display liveness. Admission and lock
        // input must continue to require actual pixels of the current epoch.
        self.frame_is_fresh(max_age)
            || (self.shared.displayed_surface() == Some(NativeSurface::Desktop)
                && self
                    .shared
                    .last_display_check
                    .lock()
                    .is_ok_and(|last| last.is_some_and(|at| at.elapsed() <= max_age)))
    }
    fn privacy_epoch(&self) -> u64 {
        self.shared.epoch.load(Ordering::Acquire)
    }
    fn lock_screen_epoch(&self) -> Option<u64> {
        let epoch = self.privacy_epoch();
        (self
            .shared
            .displayed_surface()
            .is_some_and(NativeSurface::sensitive)
            && self.privacy_epoch() == epoch)
            .then_some(epoch)
    }
    fn audio_paused(&self) -> bool {
        self.shared.displayed_surface() != Some(NativeSurface::Desktop)
    }
    fn viewer_can_wake_display(&self) -> bool {
        self.platform.can_prepare_lock_display()
            && self
                .platform
                .session_surface(&self.key)
                .is_ok_and(|surface| surface == Some(NativeSurface::LockScreen))
    }
    fn wake_display_for_viewer(&self) -> Result<()> {
        if self.viewer_can_wake_display() {
            self.platform.wake_lock_display()?;
        }
        Ok(())
    }
    fn supports_image_clipboard(&self) -> bool {
        true
    }
    fn supports_clipboard_sync(&self) -> bool {
        true
    }
    fn clipboard_revision(&self) -> BoxFuture<'_, Result<crate::backend::ClipboardRevision>> {
        Box::pin(async move {
            ensure!(
                !self.paused() && !self.is_stopped() && self.lock_screen_epoch().is_none(),
                "desktop unavailable"
            );
            #[cfg(target_os = "macos")]
            let serial = {
                unsafe extern "C" {
                    fn lrd_pasteboard_revision() -> u64;
                }
                unsafe { lrd_pasteboard_revision() }
            };
            #[cfg(windows)]
            let serial = {
                #[link(name = "user32")]
                unsafe extern "system" {
                    fn GetClipboardSequenceNumber() -> u32;
                }
                u64::from(unsafe { GetClipboardSequenceNumber() })
            };
            Ok(crate::backend::ClipboardRevision {
                epoch: self.privacy_epoch(),
                serial,
            })
        })
    }
    fn clipboard_files(&self) -> BoxFuture<'_, Result<Vec<std::path::PathBuf>>> {
        Box::pin(async move {
            // A path supplied by the interactive clipboard must never be opened
            // by the SYSTEM host, even after impersonation has ended.
            #[cfg(windows)]
            if super::windows::consent_host_enabled() {
                return Ok(Vec::new());
            }
            self.clipboard_task(|| -> Result<_> {
                Ok(arboard::Clipboard::new()?
                    .get()
                    .file_list()
                    .unwrap_or_default())
            })
            .await
        })
    }
    fn clipboard_html(&self) -> BoxFuture<'_, Result<Option<String>>> {
        Box::pin(async move {
            self.clipboard_task(|| -> Result<_> {
                Ok(arboard::Clipboard::new()?
                    .get()
                    .html()
                    .ok()
                    .filter(|h| !h.is_empty() && h.len() <= MAX_CLIPBOARD_BYTES))
            })
            .await
        })
    }
    fn clipboard_write_html<'a>(
        &'a self,
        text: &'a str,
        html: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            ensure!(
                text.len() <= MAX_CLIPBOARD_BYTES && html.len() <= MAX_CLIPBOARD_BYTES,
                "clipboard too large"
            );
            let (text, html) = (text.to_owned(), html.to_owned());
            self.clipboard_task(move || -> Result<()> {
                let mut board = arboard::Clipboard::new()?;
                if board.set_html(&html[..], Some(&text[..])).is_err() {
                    board.set_text(text)?;
                }
                Ok(())
            })
            .await
        })
    }
    fn clipboard_read_png(&self) -> BoxFuture<'_, Result<Option<Vec<u8>>>> {
        Box::pin(async move {
            self.clipboard_task(|| -> Result<_> {
                use image::ImageEncoder;
                let mut board = arboard::Clipboard::new()?;
                let image = match board.get_image() {
                    Ok(img) => img,
                    #[cfg(target_os = "macos")]
                    Err(arboard::Error::ContentNotAvailable) => {
                        return Ok(super::macos::pasteboard_attachment());
                    }
                    #[cfg(windows)]
                    Err(arboard::Error::ContentNotAvailable) => {
                        drop(board);
                        return Ok(super::richedit::attachment());
                    }
                    Err(e) => return Err(e.into()),
                };
                ensure!(
                    image.width <= 8192
                        && image.height <= 8192
                        && image.width * image.height <= 33554432,
                    "clipboard image too large"
                );
                let mut bytes = Vec::new();
                image::codecs::png::PngEncoder::new(&mut bytes).write_image(
                    &image.bytes,
                    image.width as u32,
                    image.height as u32,
                    image::ExtendedColorType::Rgba8,
                )?;
                ensure!(bytes.len() <= 8 * 1024 * 1024, "clipboard image too large");
                Ok(Some(bytes))
            })
            .await
        })
    }
    fn clipboard_write_png<'a>(&'a self, bytes: &'a [u8]) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let epoch = self.privacy_epoch();
            self.clipboard_ready()?;
            ensure!(bytes.len() <= 8 * 1024 * 1024, "clipboard image too large");
            let bytes = bytes.to_vec();
            let pixels = tokio::task::spawn_blocking(move || -> Result<_> {
                let mut reader = image::ImageReader::with_format(
                    std::io::Cursor::new(bytes),
                    image::ImageFormat::Png,
                );
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(8192);
                limits.max_image_height = Some(8192);
                limits.max_alloc = Some(128 * 1024 * 1024);
                reader.limits(limits);
                let img = reader.decode()?.into_rgba8();
                Ok(arboard::ImageData {
                    width: img.width() as usize,
                    height: img.height() as usize,
                    bytes: img.into_raw().into(),
                })
            })
            .await??;
            ensure!(self.privacy_epoch() == epoch, "clipboard desktop changed");
            self.clipboard_task(move || -> Result<()> {
                arboard::Clipboard::new()?.set_image(pixels)?;
                Ok(())
            })
            .await
        })
    }
    fn clipboard_read(&self) -> BoxFuture<'_, Result<String>> {
        Box::pin(async {
            let text = self
                .clipboard_task(|| Ok(arboard::Clipboard::new()?.get_text()?))
                .await?;
            ensure!(
                text.len() <= MAX_CLIPBOARD_BYTES,
                "clipboard text too large"
            );
            Ok(text)
        })
    }
    fn clipboard_write<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            ensure!(
                text.len() <= MAX_CLIPBOARD_BYTES,
                "clipboard text too large"
            );
            let text = text.to_owned();
            self.clipboard_task(move || -> Result<()> {
                arboard::Clipboard::new()?.set_text(text)?;
                Ok(())
            })
            .await
        })
    }
}
impl Drop for NativeBackend {
    fn drop(&mut self) {
        self.stop();
    }
}

fn validate_frame(frame: &Frame) -> Result<()> {
    ensure!(
        frame.width > 0
            && frame.height > 0
            && frame.width <= 16384
            && frame.height <= 16384
            && (frame.has_native_pixels()
                || frame.pixels.len() == frame.width as usize * frame.height as usize * 4),
        "invalid native RGBA frame"
    );
    Ok(())
}

static PROBE_BUSY: AtomicBool = AtomicBool::new(false);
fn probe_native(
    platform: Arc<dyn NativePlatform>,
    fps: u32,
    cancelled: Option<&AtomicBool>,
) -> Result<()> {
    ensure!(
        !cancelled.is_some_and(|c| c.load(Ordering::Acquire)),
        "probe cancelled"
    );
    ensure!(
        PROBE_BUSY
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok(),
        "native capability probe is already running or awaiting OS recovery"
    );
    let (reply, response) = std::sync::mpsc::sync_channel(1);
    let stopping = Arc::new(AtomicBool::new(false));
    let stop = stopping.clone();
    let worker = std::thread::Builder::new()
        .name("native-capability-probe".into())
        .spawn(move || {
            struct Release;
            impl Drop for Release {
                fn drop(&mut self) {
                    PROBE_BUSY.store(false, Ordering::Release);
                }
            }
            let _release = Release;
            let result = (|| -> Result<()> {
                platform.permissions()?.require_granted()?;
                platform.probe_input()?;
                let key = platform.session_key()?;
                let surface = platform
                    .session_surface(&key)?
                    .context("desktop locked or unavailable")?;
                #[cfg(windows)]
                ensure!(
                    !matches!(surface, NativeSurface::WindowsConsent(_)),
                    "Windows has an administrator prompt open"
                );
                let output = platform
                    .displays()?
                    .into_iter()
                    .next()
                    .context("no physical display")?;
                let output = platform.display_for_surface(&output, surface)?;
                let mut capture = platform.capture(&output, fps, surface)?;
                let deadline = Instant::now() + Duration::from_secs(3);
                while !stop.load(Ordering::Acquire) {
                    if let Some(frame) = capture.next_frame(Duration::from_millis(50))? {
                        validate_frame(&frame)?;
                        return Ok(());
                    }
                    ensure!(
                        Instant::now() < deadline,
                        "screen capture produced no validated frame"
                    );
                }
                bail!("native capability probe cancelled")
            })();
            let _ = reply.send(result);
        });
    let worker = match worker {
        Ok(worker) => worker,
        Err(error) => {
            PROBE_BUSY.store(false, Ordering::Release);
            return Err(error.into());
        }
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let result = loop {
        match response.recv_timeout(Duration::from_millis(25)) {
            Ok(result) => break result,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                break Err(anyhow::anyhow!("native capability probe worker stopped"));
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        }
        if cancelled.is_some_and(|c| c.load(Ordering::Acquire)) {
            break Err(anyhow::anyhow!("probe cancelled"));
        }
        if Instant::now() >= deadline {
            break Err(anyhow::anyhow!("native capability probe timed out"));
        }
    };
    stopping.store(true, Ordering::Release);
    join_until(worker, Instant::now() + Duration::from_millis(25));
    result
}

pub(super) fn probe_input() -> Result<()> {
    open_input()?;
    Ok(())
}

fn open_input() -> Result<Enigo> {
    let settings = Settings {
        open_prompt_to_get_permissions: false,
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    return super::macos::open_input(&settings);
    #[cfg(target_os = "windows")]
    Ok(Enigo::new(&settings)?)
}

fn join_until(worker: JoinHandle<()>, deadline: Instant) {
    while !worker.is_finished() && Instant::now() < deadline {
        std::thread::park_timeout(Duration::from_millis(5));
    }
    if worker.is_finished() {
        let _ = worker.join();
    } else {
        tracing::error!(
            "native API worker exceeded shutdown deadline; host supervision will reclaim the process"
        );
    }
}

fn keep_running(shared: &Shared, cancelled: &AtomicBool) -> bool {
    !shared.stopped.load(Ordering::Acquire) && !cancelled.load(Ordering::Acquire)
}

fn run_capture(
    platform: &dyn NativePlatform,
    key: &str,
    fps: u32,
    shared: &Shared,
    cancelled: &AtomicBool,
    ready: std::sync::mpsc::SyncSender<Result<()>>,
    mut lease: Lease,
) -> Result<()> {
    let mut capture: Option<Box<dyn NativeCapture>> = None;
    let mut ready = Some(ready);
    let mut capture_epoch = shared.epoch.load(Ordering::Acquire);
    let selected = shared
        .output
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let mut target = selected.clone();
    let mut pending: Option<tokio::sync::oneshot::Sender<Result<DisplayMode>>> = None;
    let mut last_check = None;
    let mut capture_warning = None;
    #[cfg(windows)]
    let mut sign_in_until = None;
    #[cfg(target_os = "macos")]
    let mut missing_since: Option<Instant> = None;
    let mut capture_surface = None;
    let mut surface_started = Instant::now();
    #[cfg(windows)]
    let mut stream_produced_frame = false;
    #[cfg(windows)]
    let mut display_request = None;
    #[cfg(windows)]
    let _prevent_sleep = lease
        .standby
        .then(super::windows::DisplayRequest::system_only);
    let mut check_standby = Instant::now();
    let mut last_frame = Instant::now();
    let mut waiting_for_first = true;
    while keep_running(shared, cancelled) {
        // Recheck platform support on open and during regular display checks.
        // A live stream still needs fresh desktop and session checks on both
        // sides of the wait, but not another WinRT feature probe per frame.
        let check_display =
            last_check.is_none_or(|t: Instant| t.elapsed() >= Duration::from_millis(500));
        let access = if !check_display
            && capture.is_some()
            && capture_surface == Some(NativeSurface::Desktop)
        {
            platform.stream_access(key)?
        } else {
            platform.capture_access(key)?
        };
        let current_surface = access.surface();
        if lease.standby && Instant::now() >= check_standby {
            ensure!(
                viewport::virtual_only(),
                "本机显示布局已改变，无法保持显示器待机"
            );
            check_standby = Instant::now() + Duration::from_secs(2);
        }
        // Only an active viewer of the unlocked physical desktop may keep
        // the monitor awake. Probes and virtual desktops never request it.
        #[cfg(windows)]
        if current_surface == Some(NativeSurface::Desktop) && !lease.is_virtual() {
            display_request.get_or_insert_with(super::windows::DisplayRequest::acquire);
        } else {
            display_request.take();
        }
        let mut request = shared.viewport.take();
        if current_surface != Some(NativeSurface::Desktop) {
            if let Some(Request::Resize(_, reply)) = request.take() {
                let _ = reply.send(Err(anyhow::anyhow!("请先解锁当前桌面")));
            }
            if lease.active() {
                request = Some(Request::Restore);
            }
        }
        if pending
            .as_ref()
            .is_some_and(|r| r.is_closed() || surface_started.elapsed() > Duration::from_secs(4))
        {
            request = Some(Request::Restore);
        }
        if let Some(change) = request {
            let reset = matches!(&change, Request::Restore);
            if !reset || lease.active() {
                shared.pause_capture(access.is_protected());
                capture.take();
                pending.take();
                target = selected.clone();
                if let Request::Resize(mode, reply) = change {
                    let result = lease.apply(&selected.name, mode);
                    tracing::info!(requested = ?mode, target = ?result, "desktop viewport requested");
                    match result {
                        Ok(name) => {
                            target.name = name;
                            pending = Some(reply);
                        }
                        Err(err) => {
                            lease.restore()?;
                            let _ = reply.send(Err(err));
                        }
                    }
                } else {
                    lease.restore()?;
                }
                surface_started = Instant::now();
                last_check = None;
                continue;
            }
        }
        // Windows can briefly report no accessible surface between the user
        // desktop and LockApp. Remember only the deadline across that gap.
        // New locked connections have their own wake_lock_display path.
        #[cfg(windows)]
        if capture_surface == Some(NativeSurface::Desktop)
            && current_surface != Some(NativeSurface::Desktop)
        {
            sign_in_until = Some(Instant::now() + Duration::from_secs(5));
        }
        let Some(surface) = current_surface else {
            shared.pause_capture(access.is_protected());
            capture.take();
            capture_surface = None;
            last_check = None;
            std::thread::park_timeout(Duration::from_millis(25));
            continue;
        };
        if capture_surface != Some(surface) {
            shared.pause();
            capture.take();
            capture_surface = Some(surface);
            surface_started = Instant::now();
            last_check = None;
        }
        #[cfg(windows)]
        if let Some(deadline) = sign_in_until
            && (surface != NativeSurface::LockScreen
                || Instant::now() >= deadline
                // Wait out the initial switch to the secure desktop. LockApp
                // can own focus briefly before it accepts a viewer gesture.
                || (surface_started.elapsed() >= Duration::from_millis(450)
                    && super::windows::request_sign_in_screen()))
        {
            sign_in_until = None;
        }
        if surface == NativeSurface::LockScreen
            && ready.is_some()
            && platform.can_prepare_lock_display()
            && let Some(ready) = ready.take()
        {
            let _ = ready.send(Ok(()));
        }
        if surface == NativeSurface::LockScreen && platform.lock_display_asleep() {
            shared.pause();
            capture.take();
            std::thread::park_timeout(Duration::from_millis(100));
            continue;
        }
        let may_retry = surface.sensitive()
            || pending.is_some()
            || surface_started.elapsed() < Duration::from_secs(4);
        if check_display || last_check.is_none() {
            // The macOS mirror source can stay online after its last
            // physical sink is detached. Reconnect through desktop selection.
            #[cfg(target_os = "macos")]
            if !lease.is_virtual() && !viewport::status().physical {
                // While a sleeping display wakes, WindowServer can publish only
                // its placeholder for several hundred milliseconds. Discard the
                // old frames and suspend input immediately, but do not move the
                // session to a virtual display on a single transient sample.
                shared.pause();
                capture.take();
                if missing_since.get_or_insert_with(Instant::now).elapsed()
                    >= Duration::from_millis(1500)
                {
                    bail!("物理显示器已断开");
                }
                std::thread::park_timeout(Duration::from_millis(100));
                continue;
            } else {
                missing_since = None;
            }
            let old = shared
                .output
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let current = match platform.display_for_surface(&target, surface) {
                Ok(output) => output,
                Err(_) if may_retry => {
                    shared.pause();
                    capture.take();
                    std::thread::park_timeout(Duration::from_millis(250));
                    continue;
                }
                Err(error) => return Err(error),
            };
            if lease.is_virtual() {
                ensure!(current.name == target.name, "虚拟主屏已改变，停止采集");
            }
            if current.name != old.name
                || current.width != old.width
                || current.height != old.height
                || current.x != old.x
                || current.y != old.y
                || current.scale != old.scale
            {
                shared.pause();
                *shared.output.lock().unwrap_or_else(|e| e.into_inner()) = current;
                capture.take();
            }
            last_check = Some(Instant::now());
            *shared
                .last_display_check
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = last_check;
        }
        if capture.is_none() || shared.epoch.load(Ordering::Acquire) != capture_epoch {
            let output = shared
                .output
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            capture.take();
            capture_epoch = shared.epoch.load(Ordering::Acquire);
            match platform.capture(&output, fps, surface) {
                Ok(stream) => capture = Some(stream),
                Err(_) if may_retry || platform.session_surface(key)? != Some(surface) => {
                    std::thread::park_timeout(Duration::from_millis(250));
                    continue;
                }
                Err(error) => return Err(error),
            }
            last_frame = Instant::now();
            waiting_for_first = true;
        }
        let epoch = capture_epoch;
        let next = capture
            .as_mut()
            .context("native capture missing")?
            .next_frame(Duration::from_millis(10));
        if !keep_running(shared, cancelled) {
            break;
        }
        let access = if surface == NativeSurface::Desktop {
            platform.stream_access(key)?
        } else {
            platform.capture_access(key)?
        };
        if access.surface() != Some(surface) {
            shared.pause_capture(access.is_protected());
            capture.take();
            continue;
        }
        let next = match next {
            Ok(next) => next,
            // Windows Graphics Capture can close a healthy primary stream
            // when a *different* display is detached. Invalidate old pixels
            // immediately and give that same output one bounded reopen window.
            // Never move its input to the remaining monitor on disconnect.
            #[cfg(windows)]
            Err(error) if stream_produced_frame && surface == NativeSurface::Desktop => {
                tracing::info!(%error, "reopening Windows display after capture invalidation");
                shared.pause();
                capture.take();
                stream_produced_frame = false;
                surface_started = Instant::now();
                last_check = None;
                std::thread::park_timeout(Duration::from_millis(100));
                continue;
            }
            Err(error) if may_retry => {
                if surface == NativeSurface::LockScreen
                    && capture_warning
                        .is_none_or(|last: Instant| last.elapsed() >= Duration::from_secs(5))
                {
                    capture_warning = Some(Instant::now());
                    tracing::warn!(error = %format_args!("{error:#}"), "lock-screen frame unavailable");
                }
                shared.pause();
                capture.take();
                std::thread::park_timeout(Duration::from_millis(250));
                continue;
            }
            Err(error) => return Err(error),
        };
        // A still desktop might never produce another damage event after
        // an encoder exit. Reopen once to replace an abandoned final frame.
        #[cfg(windows)]
        if next.is_none()
            && !waiting_for_first
            && shared
                .frames
                .borrow()
                .as_ref()
                .is_some_and(|frame| frame.surface_retired())
        {
            capture.take();
            continue;
        }
        if let Some(mut frame) = next {
            validate_frame(&frame)?;
            if pending.is_some() {
                // A stale frame can arrive just after a display mode change.
                // Acknowledge only pixels from the newly selected geometry.
                let output = shared
                    .output
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let current = platform.display_for_surface(&target, surface);
                if (frame.width, frame.height) != (output.width, output.height)
                    || !current.is_ok_and(|actual| {
                        actual.name == output.name
                            && actual.width == output.width
                            && actual.height == output.height
                            && actual.scale == output.scale
                    })
                {
                    capture.take();
                    last_check = None;
                    std::thread::park_timeout(Duration::from_millis(50));
                    continue;
                }
            }
            frame.cursor_embedded = false;
            if shared.publish(frame, epoch, surface) {
                if let Some(reply) = pending.take() {
                    let output = shared.output.lock().unwrap_or_else(|e| e.into_inner());
                    tracing::info!(
                        width = output.width,
                        height = output.height,
                        scale = output.scale,
                        "desktop viewport captured"
                    );
                    let _ = reply.send(Ok(DisplayMode {
                        width: output.width,
                        height: output.height,
                        scale: output.scale,
                    }));
                }
                #[cfg(windows)]
                {
                    stream_produced_frame = true;
                }
                waiting_for_first = false;
                last_frame = Instant::now();
                shared
                    .awaiting_change
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                if let Some(ready) = ready.take() {
                    let _ = ready.send(Ok(()));
                }
            }
        } else if last_frame.elapsed() >= STATIC_RECAPTURE_INTERVAL {
            // Both desktop sources are event driven. Reopening a quiet
            // source creates a new GPU texture for an unchanged desktop.
            // Still recover a stalled first frame or unresponsive input,
            // and keep the stricter lock-screen heartbeat below.
            if surface == NativeSurface::Desktop && !waiting_for_first {
                let mut pending = shared
                    .awaiting_change
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if pending.is_none_or(|at| at.elapsed() < Duration::from_millis(500)) {
                    continue;
                }
                pending.take();
            }
            if surface.sensitive()
                && shared
                    .frames
                    .borrow()
                    .as_ref()
                    .is_some_and(|frame| frame.captured_at.elapsed() >= Duration::from_secs(5))
            {
                shared.pause();
            }
            capture.take();
        }
    }
    Ok(())
}

fn discard_input(command: InputCommand) {
    if let InputCommand::ReleaseSync { done } = command {
        let _ = done.send(());
    }
}
// Input is consumed on the native event thread. Register the receiver's
// waker before parking so an arrival between poll_recv and park cannot be lost.
struct InputWake(std::thread::Thread);

impl std::task::Wake for InputWake {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

#[cfg(windows)]
#[derive(Default)]
struct WindowsInputRecovery {
    next_attempt: Option<Instant>,
    settling: Option<Instant>,
    launched_explorer: bool,
    tried_focus_task: bool,
    focus_task: Option<super::windows::FocusTicket>,
    retry_focus: Option<(tokio_util::sync::CancellationToken, Instant, Instant)>,
    suspended: bool,
    ignored_keys: BTreeSet<u32>,
    ignored_buttons: BTreeSet<u32>,
}

#[cfg(windows)]
impl WindowsInputRecovery {
    fn track(&mut self, command: &InputCommand, discard: bool) -> bool {
        let (ignored, code, pressed) = match *command {
            InputCommand::Key { code, pressed } => (&mut self.ignored_keys, code, pressed),
            InputCommand::Button { button, pressed } => {
                (&mut self.ignored_buttons, button, pressed)
            }
            _ => return discard,
        };
        if pressed {
            if discard {
                ignored.insert(code);
            }
            discard || ignored.contains(&code)
        } else {
            ignored.remove(&code) || discard
        }
    }

    fn poll_focus(&mut self, active: impl Fn() -> bool) {
        if self.focus_task.as_ref().is_some_and(|task| {
            !task.poll(|| active() && super::windows::foreground_input_restricted())
        }) {
            self.focus_task = None;
        }
        let Some((controller, next, expires)) = self.retry_focus.as_mut() else {
            return;
        };
        let now = Instant::now();
        if controller.is_cancelled() || now >= *expires {
            self.retry_focus = None;
            return;
        }
        if now < *next {
            return;
        }
        if !super::windows::foreground_input_restricted() {
            self.retry_focus = None;
            return;
        }
        *next = now + Duration::from_millis(250);
        if super::windows::focus_standard_desktop(|| !controller.is_cancelled() && active())
            .is_ok_and(|result| result == Some(true))
        {
            self.retry_focus = None;
        }
    }

    fn intercept(
        &mut self,
        command: &InputCommand,
        guard: &crate::backend::InputGuard,
        shared: &Shared,
        held: &mut Held,
        enigo: &mut Enigo,
        active: impl Fn() -> bool,
    ) -> Result<bool> {
        let now = Instant::now();
        let moving = matches!(command, InputCommand::Move { .. });
        if self.settling.is_some_and(|until| now < until) {
            return Ok(self.track(command, true));
        }
        if moving {
            if shared.input_restricted.load(Ordering::Acquire) {
                return Ok(true);
            }
            if !self.suspended {
                return Ok(false);
            }
        }
        if !active() {
            return Ok(true);
        }
        if !super::windows::foreground_input_restricted() {
            self.settling = None;
            self.next_attempt = None;
            self.launched_explorer = false;
            self.tried_focus_task = false;
            self.focus_task = None;
            self.retry_focus = None;
            if std::mem::take(&mut self.suspended) {
                // Release inputs previously delivered to Windows, not any of
                // the gestures suppressed during the focus change.
                held.release(enigo)?;
                shared.input_restricted.store(false, Ordering::Release);
            }
            return Ok(self.track(command, false));
        }
        if moving {
            return Ok(true);
        }
        self.suspended = true;
        shared.input_restricted.store(true, Ordering::Release);
        let tries_to_interact = !matches!(
            command,
            InputCommand::Key { pressed: false, .. } | InputCommand::Button { pressed: false, .. }
        ) || !held.keys.is_empty()
            || !held.buttons.is_empty();
        if tries_to_interact && self.next_attempt.is_none_or(|after| now >= after) {
            self.next_attempt = Some(now + Duration::from_secs(2));
            // An Explorer process starting doesn't mean it received focus.
            // Prefer activating an existing ordinary window and keep the same
            // controller lease while waiting briefly for Windows to respond.
            let result = (|| -> Result<bool> {
                let existing = super::windows::focus_standard_desktop(&active)?;
                if existing == Some(true) {
                    return Ok(true);
                }
                if existing.is_none() && !self.launched_explorer {
                    self.launched_explorer = super::windows::open_standard_desktop(&active)?;
                }
                if !self.tried_focus_task && active() {
                    self.tried_focus_task = true;
                    self.focus_task =
                        Some(super::windows::FocusTicket::start(&guard.cancellation)?);
                }
                Ok(self.launched_explorer || self.focus_task.is_some())
            })();
            match result {
                Ok(transition) => {
                    if transition {
                        self.settling = Some(Instant::now() + Duration::from_millis(750));
                    }
                    self.retry_focus = Some((
                        guard.cancellation.clone(),
                        now + Duration::from_millis(250),
                        now + Duration::from_millis(1500),
                    ));
                }
                Err(error) => {
                    tracing::warn!(%error, "Windows input recovery could not activate Explorer")
                }
            }
        }
        // Never deliver the action intended for the administrator window to
        // whatever Windows puts in the foreground after recovery.
        Ok(self.track(command, true))
    }
}

fn run_input(
    platform: &dyn NativePlatform,
    key: &str,
    shared: &Shared,
    mut input: mpsc::Receiver<InputCommand>,
    cancelled: &AtomicBool,
    ready: std::sync::mpsc::SyncSender<Result<()>>,
) -> Result<()> {
    let mut enigo = open_input()?;
    ready
        .send(Ok(()))
        .map_err(|_| anyhow::anyhow!("native startup cancelled"))?;
    let mut held = Held::default();
    let wake = std::task::Waker::from(Arc::new(InputWake(std::thread::current())));
    let mut context = std::task::Context::from_waker(&wake);
    let mut input_epoch = None;
    #[cfg(windows)]
    let (mut next_integrity_check, mut recovery) =
        (Instant::now(), WindowsInputRecovery::default());
    let result = (|| -> Result<()> {
        while keep_running(shared, cancelled) {
            let access = platform.capture_access(key)?;
            let surface = access.surface();
            #[cfg(windows)]
            if surface != Some(NativeSurface::Desktop) || super::windows::consent_host_enabled() {
                shared.input_restricted.store(false, Ordering::Release);
                next_integrity_check = Instant::now();
            } else if Instant::now() >= next_integrity_check {
                shared.input_restricted.store(
                    super::windows::foreground_input_restricted(),
                    Ordering::Release,
                );
                next_integrity_check = Instant::now() + Duration::from_millis(250);
            }
            if surface != shared.displayed_surface() {
                shared.pause_capture(access.is_protected());
            }
            let epoch = shared.epoch.load(Ordering::Acquire);
            let active = surface.is_some() && surface == shared.displayed_surface();
            if !active || input_epoch != Some(epoch) {
                held.release(&mut enigo)?;
                #[cfg(windows)]
                {
                    recovery = WindowsInputRecovery::default();
                }
                // Drop input from the previous surface before accepting keys again.
                while let Ok(command) = input.try_recv() {
                    discard_input(command);
                }
                #[cfg(windows)]
                if active
                    && surface != Some(NativeSurface::LockScreen)
                    && super::windows::consent_host_enabled()
                    && super::windows::consent_capture::attach_input_desktop().is_err()
                {
                    input_epoch = None;
                    std::thread::park_timeout(Duration::from_millis(25));
                    continue;
                }
            }
            input_epoch = active.then_some(epoch);
            let final_release = shared.final_release.get();
            #[cfg(windows)]
            if active && final_release.is_none() && surface == Some(NativeSurface::Desktop) {
                recovery.poll_focus(|| {
                    keep_running(shared, cancelled)
                        && shared.final_release.get().is_none()
                        && shared.epoch.load(Ordering::Acquire) == epoch
                        && shared.displayed_surface() == surface
                        && platform
                            .session_surface(key)
                            .is_ok_and(|current| current == surface)
                });
            }
            if !active && final_release.is_none() {
                std::thread::park_timeout(Duration::from_millis(10));
                continue;
            }
            let next = match final_release {
                Some(done) => {
                    std::task::Poll::Ready(Some(InputCommand::ReleaseSync { done: done.clone() }))
                }
                None => input.poll_recv(&mut context),
            };
            let command = match next {
                std::task::Poll::Ready(Some(command)) => command,
                std::task::Poll::Ready(None) => break,
                std::task::Poll::Pending => {
                    // Keep checking for a changed session even without input.
                    // Preserve the tighter release deadline while keys are held.
                    let idle = held.keys.is_empty()
                        && held.buttons.is_empty()
                        && surface == Some(NativeSurface::Desktop);
                    std::thread::park_timeout(Duration::from_millis(if idle { 20 } else { 5 }));
                    continue;
                }
            };
            let locked = surface == Some(NativeSurface::LockScreen);
            if let InputCommand::ReleaseSync { done } = command {
                held.release(&mut enigo)?;
                if !locked
                    || platform
                        .lock_screen_input(&InputCommand::Release)
                        .is_none_or(|result| result.is_ok())
                    || platform.session_surface(key)? != surface
                {
                    let _ = done.send(());
                } else if final_release.is_some() {
                    bail!("lock-screen input release failed");
                }
                if final_release.is_some() {
                    break;
                }
                continue;
            }
            if matches!(command, InputCommand::Release) {
                held.release(&mut enigo)?;
                #[cfg(windows)]
                {
                    recovery.ignored_keys.clear();
                    recovery.ignored_buttons.clear();
                }
                if locked {
                    let _ = platform.lock_screen_input(&InputCommand::Release);
                }
                continue;
            }
            let Some((command, guard)) = command.into_active() else {
                continue;
            };
            #[cfg(windows)]
            if super::windows::consent_host_enabled()
                && !guard
                    .as_ref()
                    .is_some_and(|g| g.desktop_epoch == Some(epoch))
            {
                continue;
            }
            if matches!(command, InputCommand::Pen { .. })
                && surface != Some(NativeSurface::Desktop)
            {
                continue;
            }
            if let Err(error) = validate_command(&command) {
                tracing::debug!(%error, "unsupported native input ignored");
                continue;
            }
            let output = shared
                .output
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let authorized = || {
                keep_running(shared, cancelled)
                    && shared.final_release.get().is_none()
                    && shared.epoch.load(Ordering::Acquire) == epoch
                    && shared.displayed_surface() == surface
                    && guard.as_ref().is_none_or(|g| {
                        g.active()
                            && g.lock_screen_epoch.is_none_or(|lock_epoch| {
                                lock_epoch == epoch && surface.is_some_and(NativeSurface::sensitive)
                            })
                    })
            };
            #[cfg(target_os = "macos")]
            if surface == Some(NativeSurface::Desktop)
                && matches!(command, InputCommand::Move { .. })
            {
                // capture_access above checked this GUI session and both
                // permissions in this iteration. poll_recv never waits: a
                // wakeup restarts the loop with a fresh check. Keep the
                // release, guard and epoch check directly at the HID post.
                // The next iteration checks the surface again. Repeating
                // those synchronous TCC queries on both sides of every
                // move otherwise coalesces much of a touch sweep.
                held.apply(platform, &mut enigo, &command, &output, authorized)?;
                continue;
            }
            let active = || {
                authorized()
                    && platform
                        .session_surface(key)
                        .is_ok_and(|current| current == surface)
            };
            #[cfg(windows)]
            if surface == Some(NativeSurface::Desktop)
                && !super::windows::consent_host_enabled()
                && let Some(guard) = &guard
                && recovery.intercept(&command, guard, shared, &mut held, &mut enigo, active)?
            {
                continue;
            }
            // Held::apply revalidates the OS surface immediately before
            // desktop injection. Lock-screen paths can bypass Held::apply,
            // so keep the extra surface check for those commands.
            #[cfg(windows)]
            if let Some(NativeSurface::WindowsConsent(id)) = surface {
                use super::windows::consent_capture;
                let still_consent = || authorized() && consent_capture::accepts_input(id, &command);
                if guard
                    .as_ref()
                    .is_some_and(|g| g.lock_screen_epoch == Some(epoch))
                    && still_consent()
                {
                    let result = match &command {
                        InputCommand::Move { x, y } => {
                            consent_capture::move_pointer(&output, *x, *y)
                        }
                        InputCommand::Text { text } => {
                            held.release(&mut enigo)?;
                            text.chars()
                                .take_while(|_| still_consent())
                                .try_for_each(|ch| {
                                    enigo
                                        .text(ch.encode_utf8(&mut [0; 4]))
                                        .map_err(anyhow::Error::from)
                                })
                        }
                        _ => held.apply(platform, &mut enigo, &command, &output, still_consent),
                    };
                    if let Err(error) = result {
                        // Do not replay a failed event, and do not tear down a
                        // live prompt just because Windows refused one input.
                        if still_consent() {
                            super::windows::consent_host_warning(
                                "Windows consent input rejected",
                                &error,
                            );
                        }
                        held.release(&mut enigo)?;
                    }
                }
                continue;
            }
            let result = if !authorized()
                || (locked
                    && (!active()
                        || (matches!(&command, InputCommand::Text { .. })
                            && !guard
                                .as_ref()
                                .is_some_and(|g| g.lock_screen_epoch == Some(epoch)))))
            {
                Ok(())
            } else if locked {
                if let Some(result) = platform.lock_screen_input(&command) {
                    if let Err(error) = result {
                        tracing::debug!(%error, "Windows lock-screen input unavailable");
                    }
                } else if let InputCommand::Text { text } = &command {
                    held.release(&mut enigo)?;
                    for character in text.chars().take_while(|_| active()) {
                        enigo.text(character.encode_utf8(&mut [0; 4]))?;
                    }
                } else {
                    held.apply(platform, &mut enigo, &command, &output, active)?;
                }
                Ok(())
            } else {
                if !matches!(
                    command,
                    InputCommand::Move { .. } | InputCommand::PendingMove { .. }
                ) {
                    shared
                        .awaiting_change
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get_or_insert_with(Instant::now);
                }
                held.apply(platform, &mut enigo, &command, &output, active)
            };
            let still_active = active();
            #[cfg(windows)]
            if result.as_ref().is_err_and(|error| {
                matches!(
                    error.downcast_ref::<enigo::InputError>(),
                    Some(enigo::InputError::Simulate(_))
                )
            }) && surface == Some(NativeSurface::Desktop)
                && still_active
                && held.keys.is_empty()
                && held.buttons.is_empty()
                && super::windows::foreground_input_restricted()
            {
                // No keys or buttons were left held. Keep showing the desktop;
                // this one input was refused by Windows and is never replayed.
                shared.input_restricted.store(true, Ordering::Release);
                continue;
            }
            result?;
            if !still_active {
                let access = platform.capture_access(key)?;
                if access.surface() != surface {
                    shared.pause_capture(access.is_protected());
                    held.release(&mut enigo)?;
                }
            }
        }
        Ok(())
    })();
    let release = held.release(&mut enigo);
    while let Ok(command) = input.try_recv() {
        discard_input(command);
    }
    result.and(release)
}

#[derive(Default)]
pub(super) struct Held {
    pen: crate::pen::Device,
    keys: BTreeSet<u16>,
    #[cfg(target_os = "macos")]
    caps_press: Option<(Instant, bool)>,
    #[cfg(target_os = "macos")]
    caps_input_source: Option<super::macos::CapsInputSource>,
    buttons: BTreeSet<u32>,
    scroll_x: f64,
    scroll_y: f64,
}
fn keycode(code: u32) -> Result<u16> {
    let mapping = keycode::KeyMap::from_key_mapping(keycode::KeyMapping::Evdev(code as u16))
        .map_err(|_| anyhow::anyhow!("unsupported native key"))?;
    #[cfg(target_os = "windows")]
    let raw = mapping.win;
    #[cfg(target_os = "windows")]
    ensure!(raw != 0, "key has no Windows mapping");
    #[cfg(target_os = "macos")]
    let raw = mapping.mac;
    ensure!(raw != 0xffff, "key has no native mapping");
    Ok(raw)
}
pub(super) fn validate_command(command: &InputCommand) -> Result<()> {
    command.validate()?;
    match command {
        InputCommand::Key { code, .. } => {
            keycode(*code)?;
        }
        InputCommand::Chord { codes } => {
            for code in codes {
                keycode(*code)?;
            }
        }
        _ => {}
    }
    Ok(())
}
fn button(code: u32) -> Result<Button> {
    match code {
        0 => Ok(Button::Left),
        1 => Ok(Button::Middle),
        2 => Ok(Button::Right),
        _ => bail!("unsupported mouse button"),
    }
}
impl Held {
    #[cfg(target_os = "macos")]
    fn complete_caps_press(&mut self, enigo: &mut Enigo, held_for: Duration, plain: bool) {
        // macOS uses a tap for its configured input-source switch, and a
        // hold for capitalization. A tap while capitalized first exits it.
        // Wait for key-up; repeats never reclassify or repeat the gesture.
        if enigo.virtual_caps_lock() {
            enigo.set_virtual_caps_lock(false);
            self.caps_input_source.take();
        } else if held_for >= Duration::from_millis(400)
            || !plain
            || !super::macos::switch_input_source()
        {
            // A non-ASCII IME (e.g. Pinyin) can ignore synthetic alpha-shift.
            // Temporarily use the system's ASCII layout, then restore it.
            self.caps_input_source = super::macos::CapsInputSource::begin();
            enigo.set_virtual_caps_lock(true);
        }
    }

    pub(super) fn release(&mut self, enigo: &mut Enigo) -> Result<()> {
        #[cfg(target_os = "macos")]
        {
            enigo.reset_pointer_target();
            enigo.set_virtual_caps_lock(false);
            self.caps_input_source.take();
            self.caps_press = None;
        }
        self.scroll_x = 0.0;
        self.scroll_y = 0.0;
        let mut result = self.pen.release();
        for code in std::mem::take(&mut self.keys) {
            if let Err(error) = enigo.raw(code, Direction::Release) {
                result = Err(error.into());
            }
        }
        for code in std::mem::take(&mut self.buttons) {
            if let Err(error) = enigo.button(button(code)?, Direction::Release) {
                result = Err(error.into());
            }
        }
        result
    }
    pub(super) fn apply(
        &mut self,
        platform: &dyn NativePlatform,
        enigo: &mut Enigo,
        command: &InputCommand,
        output: &DisplayOutput,
        active: impl Fn() -> bool,
    ) -> Result<()> {
        if !active() {
            return Ok(());
        }
        match command {
            InputCommand::Pen { sample } => {
                let scale = if cfg!(target_os = "macos") {
                    output.scale
                } else {
                    1.
                };
                self.pen.apply(
                    sample,
                    (output.x, output.y),
                    (
                        f64::from(output.width) / scale,
                        f64::from(output.height) / scale,
                    ),
                )?;
            }
            InputCommand::Move { x, y } => {
                #[cfg(target_os = "macos")]
                let scale = output.scale;
                #[cfg(target_os = "windows")]
                let scale = 1.0;
                let x = output.x
                    + (x * (f64::from(output.width) / scale - 1.0).max(0.0)).round() as i32;
                let y = output.y
                    + (y * (f64::from(output.height) / scale - 1.0).max(0.0)).round() as i32;
                platform.move_pointer(enigo, x, y)?;
            }
            #[cfg(target_os = "macos")]
            InputCommand::Key { code: 58, pressed } => {
                if *pressed {
                    self.caps_press
                        .get_or_insert_with(|| (Instant::now(), self.keys.is_empty()));
                } else if let Some((started, plain)) = self.caps_press.take() {
                    self.complete_caps_press(enigo, started.elapsed(), plain);
                }
            }
            #[cfg(target_os = "macos")]
            InputCommand::Chord { codes } if codes.as_slice() == [58] => {
                if self.caps_press.is_none() {
                    self.complete_caps_press(enigo, Duration::ZERO, self.keys.is_empty());
                }
            }
            InputCommand::Key { code, pressed } => {
                let raw = keycode(*code)?;
                enigo.raw(
                    raw,
                    if *pressed {
                        Direction::Press
                    } else {
                        Direction::Release
                    },
                )?;
                if *pressed {
                    self.keys.insert(raw);
                } else {
                    self.keys.remove(&raw);
                }
            }
            InputCommand::Button {
                button: code,
                pressed,
            } => {
                enigo.button(
                    button(*code)?,
                    if *pressed {
                        Direction::Press
                    } else {
                        Direction::Release
                    },
                )?;
                if *pressed {
                    self.buttons.insert(*code);
                } else {
                    self.buttons.remove(code);
                }
            }
            InputCommand::Chord { codes } => {
                let mapped = codes
                    .iter()
                    .map(|c| keycode(*c))
                    .collect::<Result<Vec<_>>>()?;
                let newly_pressed: Vec<_> = mapped
                    .into_iter()
                    .filter(|raw| !self.keys.contains(raw))
                    .collect();
                for raw in newly_pressed.iter().copied() {
                    if !active() {
                        break;
                    }
                    enigo.raw(raw, Direction::Press)?;
                    self.keys.insert(raw);
                }
                for raw in newly_pressed.into_iter().rev() {
                    enigo.raw(raw, Direction::Release)?;
                    self.keys.remove(&raw);
                }
            }
            InputCommand::Scroll { x, y } => {
                #[cfg(target_os = "macos")]
                {
                    // CoreGraphics posts an event even for a zero delta.
                    // Accumulate fractions but skip the inactive axis.
                    let vertical = scroll_steps(&mut self.scroll_y, *y, 1.0);
                    let horizontal = scroll_steps(&mut self.scroll_x, *x, 1.0);
                    if vertical != 0 {
                        enigo.smooth_scroll(vertical, Axis::Vertical)?;
                    }
                    if horizontal != 0 {
                        enigo.smooth_scroll(horizontal, Axis::Horizontal)?;
                    }
                }
                #[cfg(target_os = "windows")]
                {
                    // Browser wheel ticks are 100 CSS px, Win32 uses 120 units.
                    const UNIT: f64 = 100.0 / 120.0;
                    enigo
                        .scroll_delta(scroll_steps(&mut self.scroll_y, *y, UNIT), Axis::Vertical)?;
                    enigo.scroll_delta(
                        scroll_steps(&mut self.scroll_x, *x, UNIT),
                        Axis::Horizontal,
                    )?;
                }
            }
            InputCommand::Text { text } => {
                // IMEs already resolved the layout and modifiers. Mapping their
                // committed text back to physical keys can turn it into "a".
                for character in text.chars() {
                    if !active() {
                        break;
                    }
                    match character {
                        '\n' | '\r' => enigo.key(enigo::Key::Return, Direction::Click)?,
                        '\t' => enigo.key(enigo::Key::Tab, Direction::Click)?,
                        c => enigo.text(c.encode_utf8(&mut [0; 4]))?,
                    }
                }
            }
            InputCommand::Release | InputCommand::ReleaseSync { .. } => self.release(enigo)?,
            InputCommand::Guarded { .. } | InputCommand::PendingMove { .. } => {
                bail!("unresolved input command")
            }
        }
        Ok(())
    }
}

fn scroll_steps(remainder: &mut f64, pixels: f64, unit: f64) -> i32 {
    let total = *remainder + pixels;
    let exact = total / unit;
    // A Win32 wheel unit is 100/120 CSS pixels. Rounding error there
    // can hold back a whole unit and bias an equal reverse gesture.
    let nearest = exact.round();
    if (exact - nearest).abs() <= 1.0e-9 {
        *remainder = 0.0;
        return nearest as i32;
    }
    let steps = exact.trunc();
    *remainder = total - steps * unit;
    steps as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn evdev_keys_are_translated_before_native_injection() {
        #[cfg(target_os = "windows")]
        assert_eq!(keycode(30).unwrap(), 0x1e);
        #[cfg(target_os = "macos")]
        assert_eq!(keycode(30).unwrap(), 0);
        assert!(keycode(767).is_err());
    }
    struct TestPlatform {
        permitted: bool,
        invalid_frame: bool,
        input_available: bool,
        started: std::sync::atomic::AtomicUsize,
    }
    impl PermissionProvider for TestPlatform {
        fn permissions(&self) -> Result<Permissions> {
            Ok(Permissions {
                screen: if self.permitted {
                    PermissionState::Granted
                } else {
                    PermissionState::Denied
                },
                input: PermissionState::Granted,
                reason: None,
            })
        }
    }
    impl NativePlatform for TestPlatform {
        fn kind(&self) -> BackendKind {
            #[cfg(target_os = "windows")]
            {
                BackendKind::Windows
            }
            #[cfg(target_os = "macos")]
            {
                BackendKind::Macos
            }
        }
        fn probe_input(&self) -> Result<()> {
            ensure!(self.input_available, "native input initialization failed");
            Ok(())
        }
        fn session_key(&self) -> Result<String> {
            Ok("test-session".into())
        }
        fn session_active(&self) -> Result<bool> {
            Ok(true)
        }
        fn displays(&self) -> Result<Vec<DisplayOutput>> {
            Ok(vec![DisplayOutput {
                name: "primary".into(),
                description: "Test output".into(),
                width: 2,
                height: 2,
                x: 0,
                y: 0,
                scale: 1.0,
            }])
        }
        fn capture(
            &self,
            _: &DisplayOutput,
            _: u32,
            _: NativeSurface,
        ) -> Result<Box<dyn NativeCapture>> {
            self.started.fetch_add(1, Ordering::Relaxed);
            struct Capture(bool);
            impl NativeCapture for Capture {
                fn next_frame(&mut self, _: Duration) -> Result<Option<Frame>> {
                    Ok(Some(Frame::new(
                        2,
                        2,
                        vec![0; if self.0 { 12 } else { 16 }].into(),
                    )))
                }
            }
            Ok(Box::new(Capture(self.invalid_frame)))
        }
        fn audio(&self) -> Arc<dyn AudioCaptureFactory> {
            Arc::new(crate::audio::UnavailableAudio)
        }
    }
    #[test]
    fn probe_requires_real_valid_pixels_and_denial_never_opens_capture() {
        use clap::Parser;
        let config =
            Config::try_parse_from(["test", "--password", "native-test-password"]).unwrap();
        for (permitted, invalid_frame, input_available, available) in [
            (false, false, true, false),
            (true, true, true, false),
            (true, false, false, false),
            (true, false, true, true),
        ] {
            let platform = Arc::new(TestPlatform {
                permitted,
                invalid_frame,
                input_available,
                started: Default::default(),
            });
            let host = NativeHost::new(platform.clone());
            let report = host.probe_physical(&config, None).unwrap();
            assert_eq!(report.require_available().is_ok(), available);
            assert_eq!(
                platform.started.load(Ordering::Relaxed),
                usize::from(permitted && input_available)
            );
            // Discovery and the idle listener must not open capture. Whether
            // a virtual screen is supported depends on the OS and driver.
            let _ = host.supports_virtual(&config);
            let idle = host.open(&config, Arc::new(AtomicBool::new(false)));
            assert_eq!(idle.is_ok(), permitted);
            if let Ok(session) = idle {
                assert!(session.backend.is_deferred());
                assert!(session.backend.frames().borrow().is_none());
            }
            assert_eq!(
                platform.started.load(Ordering::Relaxed),
                usize::from(permitted && input_available)
            );
        }
    }
    #[test]
    fn stale_pixels_are_not_renewed_by_empty_capture_polls_and_stop_rejects_publish() {
        let mut frame = Frame::new(2, 2, vec![0; 16].into());
        frame.captured_at = Instant::now() - Duration::from_secs(20);
        let (frames, _) = watch::channel(Some(Arc::new(frame)));
        let (input, _) = mpsc::channel(1);
        let output = TestPlatform {
            permitted: true,
            invalid_frame: false,
            input_available: true,
            started: Default::default(),
        }
        .displays()
        .unwrap()
        .remove(0);
        let shared = Arc::new(Shared {
            stopped: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            protected_desktop: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            lock_screen: AtomicBool::new(false),
            #[cfg(windows)]
            consent: AtomicU64::new(0),
            #[cfg(windows)]
            input_restricted: AtomicBool::new(false),
            frames,
            cursors: watch::channel(None).0,
            output: Mutex::new(output),
            publish_gate: Mutex::new(()),
            viewport: Arc::default(),
            final_release: OnceLock::new(),
            input_released: AtomicBool::new(false),
            last_display_check: Mutex::new(None),
            awaiting_change: Mutex::new(None),
        });
        let backend = NativeBackend {
            platform: Arc::new(TestPlatform {
                permitted: true,
                invalid_frame: false,
                input_available: true,
                started: Default::default(),
            }),
            key: "test-session".into(),
            shared: shared.clone(),
            input,
            workers: Mutex::new(Vec::new()),
        };
        assert!(!backend.frame_is_fresh(Duration::from_secs(3)));
        assert!(shared.publish(
            Frame::new(2, 2, vec![0; 16].into()),
            0,
            NativeSurface::Desktop
        ));
        assert!(backend.frame_is_fresh(Duration::from_secs(3)));
        shared.pause();
        assert!(!shared.publish(
            Frame::new(2, 2, vec![0; 16].into()),
            0,
            NativeSurface::Desktop
        ));
        assert!(backend.frames().borrow().is_none());
        backend.stop();
        assert!(!shared.publish(
            Frame::new(2, 2, vec![0; 16].into()),
            shared.epoch.load(Ordering::Acquire),
            NativeSurface::Desktop,
        ));
    }
    #[test]
    fn blocking_native_api_does_not_defeat_join_deadline() {
        let (release, block) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _ = block.recv();
        });
        let started = Instant::now();
        join_until(worker, Instant::now() + Duration::from_millis(20));
        assert!(started.elapsed() < Duration::from_secs(1));
        release.send(()).unwrap();
    }
    #[test]
    fn scroll_converts_browser_pixels_and_keeps_fractional_motion() {
        let mut remainder = 0.0;
        assert_eq!(scroll_steps(&mut remainder, 25.0, 100.0), 0);
        assert_eq!(scroll_steps(&mut remainder, 75.0, 100.0), 1);
        assert_eq!(scroll_steps(&mut remainder, -250.0, 100.0), -2);
        assert_eq!(remainder, -50.0);
        let mut points = 0.0;
        assert_eq!(scroll_steps(&mut points, 0.6, 1.0), 0);
        assert_eq!(scroll_steps(&mut points, 0.6, 1.0), 1);
    }
    #[test]
    fn malformed_capture_is_rejected() {
        assert!(validate_frame(&Frame::new(2, 2, vec![0; 12].into())).is_err());
        assert!(validate_frame(&Frame::new(2, 2, vec![0; 16].into())).is_ok());
    }
}
