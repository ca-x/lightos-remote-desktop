//! Interactive Windows desktop host. The SCM process never constructs this provider.

#[path = "windows_consent_capture.rs"]
pub(super) mod consent_capture;
#[path = "windows_cursor.rs"]
mod windows_cursor;
#[path = "windows_input_recovery.rs"]
mod windows_input_recovery;
pub(super) use windows_input_recovery::FocusTicket;
pub use windows_input_recovery::recover_input_focus;
#[path = "windows_service.rs"]
mod windows_service;
#[cfg(feature = "windows-consent")]
pub(super) use windows_service::consent_mode::can_setup_virtual_display;
pub(crate) use windows_service::consent_mode::clipboard_supported;
#[cfg(feature = "windows-consent")]
pub(crate) use windows_service::consent_mode::reveal_upload;
#[cfg(feature = "windows-consent")]
pub use windows_service::consent_mode::{
    configure as configure_consent_host, configure_driver_access, configure_first_access,
    managed_enabled as managed_consent_host, show_settings as show_consent_settings,
    start_relay as start_consent_relay,
};
pub(crate) use windows_service::consent_mode::{desktop_home, with_desktop_user};
pub use windows_service::consent_mode::{
    enabled as consent_host_enabled, host_settings as service_host_settings,
};
pub(super) use windows_service::{display_layout_lock, windows_vdd_stage};
pub use windows_service::{install_service, run_service, wait_for_stop_event};

pub(crate) fn consent_host_warning(step: &str, error: &anyhow::Error) {
    if consent_host_enabled() {
        windows_service::lock_screen::event_warning(
            windows::core::w!("LightOSRemoteDesktop"),
            step,
            error,
        );
    }
}

use std::{
    ffi::c_void,
    mem::{size_of, size_of_val},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, bail, ensure};
use display_control::DisplayOutput;
use enigo::Enigo;
use wasapi::{
    AudioCaptureClient, AudioClient, DeviceEnumerator, Direction, Handle as WasapiEvent,
    SampleType, StreamMode, WaveFormat,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_ACCESS_DENIED, HANDLE, HLOCAL, LocalFree},
        Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO},
        Security::Authorization::ConvertSidToStringSidW,
        Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser},
        System::{
            Power::{
                ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, EXECUTION_STATE,
                SetThreadExecutionState,
            },
            RemoteDesktop::{
                ProcessIdToSessionId, WTS_SESSIONSTATE_LOCK, WTS_SESSIONSTATE_UNLOCK, WTSActive,
                WTSFreeMemory, WTSGetActiveConsoleSessionId, WTSINFOEXW,
                WTSQuerySessionInformationW, WTSSessionInfoEx,
            },
            StationsAndDesktops::{
                CloseDesktop, DESKTOP_READOBJECTS, GetUserObjectInformationW, OpenInputDesktop,
                UOI_NAME,
            },
            Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcessToken},
        },
        UI::HiDpi::{
            AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT,
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            GetDpiAwarenessContextForProcess, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
            SetProcessDpiAwarenessContext, SetThreadDpiAwarenessContext,
        },
        UI::Input::KeyboardAndMouse::{
            INPUT, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE, MOUSEEVENTF_VIRTUALDESK,
            MOUSEINPUT, SendInput,
        },
        UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
        },
    },
    core::PWSTR,
};
use windows_capture::{
    capture::{CaptureControl, Context, GraphicsCaptureApiHandler},
    frame::Frame as CaptureFrame,
    graphics_capture_api::{GraphicsCaptureApi, InternalCaptureControl},
    monitor::Monitor,
    settings::{
        ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
        MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
    },
};

use super::{
    NativeAccess, NativeCapture, NativePlatform, NativeSurface, PermissionProvider,
    PermissionState, Permissions, capture::CaptureEvents,
};
use crate::{
    audio::{AudioCapture, AudioCaptureFactory, AudioFormat, AudioStream, PcmWriter},
    backend::{BackendKind, Frame},
};

// RTP pacing deadlines are often just 1–2 ms apart. Request finer waits
// only while the peer is actually sending video. Failure leaves the system
// timer unchanged and the normal pacing/backpressure rules still apply.
#[derive(Default)]
pub(crate) struct VideoTimer(Option<std::time::Instant>);

#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(period: u32) -> u32;
    fn timeEndPeriod(period: u32) -> u32;
}

impl VideoTimer {
    pub(crate) fn on_frame(&mut self, needs_pacing: bool) {
        // Keep a short grace period across adjacent delta frames. RTP
        // packets need tighter spacing than whole WebSocket messages.
        if !needs_pacing {
            self.release_if_idle();
        } else if self.0.is_some() || unsafe { timeBeginPeriod(1) } == 0 {
            self.0 = Some(std::time::Instant::now());
        }
    }

    pub(crate) fn release_if_idle(&mut self) {
        if self
            .0
            .is_some_and(|at| at.elapsed() >= Duration::from_millis(200))
        {
            *self = Self::default();
        }
    }
}

impl Drop for VideoTimer {
    fn drop(&mut self) {
        if self.0.is_some() {
            // SAFETY: this guard owns one matching request for one millisecond.
            unsafe { timeEndPeriod(1) };
        }
    }
}

pub fn provider() -> Arc<dyn NativePlatform> {
    if let Err(error) = process_dpi_ready() {
        tracing::warn!(%error, "Windows physical-pixel DPI setup failed");
    }
    Arc::new(WindowsPlatform)
}

struct WindowsPlatform;

// Windows can stop composing wallpaper while the display is idle even
// though WGC still delivers the desktop icons. The request is thread-local.
pub(super) struct DisplayRequest {
    previous: EXECUTION_STATE,
}

impl DisplayRequest {
    pub(super) fn system_only() -> Self {
        // Keep the machine available without requesting display power.
        let previous = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        if previous.0 == 0 {
            tracing::warn!("could not prevent idle sleep during remote access");
        }
        Self { previous }
    }

    pub(super) fn acquire() -> Self {
        // A continuous request can leave an already dark console asleep.
        // Reset its display timer once before holding the thread request.
        unsafe { SetThreadExecutionState(ES_DISPLAY_REQUIRED) };
        let previous = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED) };
        if previous.0 == 0 {
            tracing::warn!("could not keep the Windows display active for capture");
        }
        Self { previous }
    }
}

impl Drop for DisplayRequest {
    fn drop(&mut self) {
        if self.previous.0 != 0 {
            unsafe { SetThreadExecutionState(self.previous | ES_CONTINUOUS) };
        }
    }
}

use windows_service::lock_screen;
#[cfg(feature = "windows-consent")]
pub use windows_service::lock_screen::apply_service_update;
pub(crate) use windows_service::lock_screen::request_security_options;
pub use windows_service::lock_screen::{
    install as install_lock_screen_service, run_service as run_lock_screen_service,
    run_worker as run_lock_screen_worker,
};

pub(super) fn locked_console_session() -> bool {
    current_session_id().is_ok_and(|id| session_details(id).is_ok_and(|s| s.locked_console(id)))
}

// Windows 11 can keep a locked console on the user's interactive desktop
// while the system LockApp cover is in front. Never capture that desktop.
// A viewer can request the sign-in UI only when the system package owns focus.
fn lock_cover() -> Option<windows::Win32::Foundation::HWND> {
    use windows::Win32::{
        Storage::Packaging::Appx::GetPackageFamilyName,
        System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    };
    let mut pid = 0;
    let window = unsafe { GetForegroundWindow() };
    if window.is_invalid() || unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) } == 0 {
        return None;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut family = [0u16; 128];
    let mut length = family.len() as u32;
    let result =
        unsafe { GetPackageFamilyName(process, &mut length, Some(PWSTR(family.as_mut_ptr()))) };
    let _ = unsafe { CloseHandle(process) };
    let name = family.get(..length.checked_sub(1)? as usize)?;
    (result.is_ok()
        && name
            .iter()
            .copied()
            .eq("Microsoft.LockApp_cw5n1h2txyewy".encode_utf16()))
    .then_some(window)
}

pub(super) fn request_sign_in_screen() -> bool {
    dismiss_lock_cover(|| locked_console_session() && lock_screen::authorized())
}

pub(in crate::platform) fn dismiss_lock_cover(still_locked: impl Fn() -> bool) -> bool {
    use windows::Win32::UI::{
        Input::KeyboardAndMouse::{INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_SPACE},
        WindowsAndMessaging::GetForegroundWindow,
    };
    if !still_locked() {
        return false;
    }
    let Some(cover) = lock_cover() else {
        return false;
    };
    let space = |up| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: windows::Win32::UI::Input::KeyboardAndMouse::INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_SPACE,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    Default::default()
                },
                ..Default::default()
            },
        },
    };
    let keys = [space(false), space(true)];
    // One ordinary Space gesture only. Never submit an account, PIN or
    // password, never replay viewer input, never interact with consent UI.
    still_locked()
        && unsafe {
            GetForegroundWindow() == cover && SendInput(&keys, size_of::<INPUT>() as i32) == 2
        }
}

pub(super) fn permission_report(request: bool) -> Result<super::permissions::PermissionReport> {
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
    struct Apartment(bool);
    impl Drop for Apartment {
        fn drop(&mut self) {
            if self.0 {
                unsafe { RoUninitialize() };
            }
        }
    }
    let _apartment = Apartment(unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok());
    use lock_screen::LockState;
    let initial = lock_screen::state();
    let blank_password =
        initial == LockState::NotApproved && lock_screen::current_console_has_blank_password();
    let mut report = desktop_permission_report(request)?;
    let status = initial;
    #[cfg(feature = "windows-consent")]
    if status.approved()
        && lock_screen::supports_consent_settings()
        && let Err(error) = windows_service::consent_mode::install_user_settings_link()
    {
        tracing::debug!(%error, "Windows administrator confirmation shortcut unavailable");
    }
    report.lock_screen_authorized = status.approved();
    report.lock_screen_status = status.code();
    report.lock_screen_setup_required = status == LockState::NotApproved && !blank_password;
    report.lock_screen_update_available =
        status == LockState::Running && lock_screen::update_available();
    report.lock_screen_console_required = (report.lock_screen_setup_required
        || report.lock_screen_update_available
        || status == LockState::Stopped)
        && !lock_screen::setup_session_available();
    Ok(report)
}

pub(crate) fn recover_lock_access() -> &'static str {
    lock_screen::recover().unwrap_or("service_not_ready")
}

pub(crate) fn refresh_lock_access() -> &'static str {
    if !lock_screen::update_available() || !session_active().unwrap_or(false) {
        return "no_action";
    }
    lock_screen::request_setup(lock_screen::Setup::Refresh).unwrap_or_else(|error| {
        tracing::warn!(%error, "Windows remote desktop service update did not complete");
        "failed"
    })
}

pub(crate) fn request_driver_access() -> &'static str {
    if !cfg!(feature = "windows-consent") || !session_active().unwrap_or(false) {
        return "unlock_required";
    }
    lock_screen::request_setup(lock_screen::Setup::Driver).unwrap_or("failed")
}

pub(crate) fn request_unified_access() -> &'static str {
    if !cfg!(feature = "windows-consent") || !session_active().unwrap_or(false) {
        return "unlock_required";
    }
    lock_screen::request_setup(lock_screen::Setup::Access).unwrap_or_else(|error| {
        tracing::warn!(%error, "Windows remote desktop authorization did not complete");
        "failed"
    })
}

// Local administrator entry only. Managed install/update and the screen
// capture permission request must never request optional lock-screen access.
pub fn request_local_lock_access() -> Result<()> {
    ensure!(
        session_active()?,
        "Unlock Windows and run this on the controlled computer"
    );
    println!("{}", lock_screen::request_setup(lock_screen::Setup::Local)?);
    Ok(())
}

fn desktop_permission_report(request: bool) -> Result<super::permissions::PermissionReport> {
    use windows::{
        Foundation::Metadata::ApiInformation,
        Graphics::Capture::{GraphicsCaptureAccess, GraphicsCaptureAccessKind},
        Security::Authorization::AppCapabilityAccess::{AppCapability, AppCapabilityAccessStatus},
        core::HSTRING,
    };
    let platform = WindowsPlatform;
    let permissions = match platform.permissions() {
        Ok(permissions) => permissions,
        Err(error) => {
            return Ok(super::permissions::PermissionReport::unavailable(
                error.to_string(),
                "permission_check_failed",
            ));
        }
    };
    if !matches!(permissions.input, PermissionState::Granted) {
        if platform
            .session_key()
            .and_then(|key| platform.capture_access(&key))
            .is_ok_and(|access| access == NativeAccess::Protected)
        {
            // This grants permission to start only the idle HTTP transport.
            // Actual capture and input still wait for the authorized desktop.
            let mut report = super::permissions::PermissionReport::windows(
                permissions,
                "none",
                "windows_protected_desktop",
            );
            report.can_start = true;
            return Ok(report);
        }
        let locked = locked_console_session();
        return Ok(super::permissions::PermissionReport::unavailable(
            permissions.reason.unwrap_or_default(),
            if locked {
                "session_locked"
            } else {
                "session_unavailable"
            },
        ));
    }
    if locked_console_session() && lock_screen::authorized() {
        if !lock_screen::endpoint_present() && lock_cover().is_none() {
            return Ok(super::permissions::PermissionReport::unavailable(
                "Windows 锁屏服务尚未就绪，请稍后重试或在本机解锁".into(),
                "session_locked",
            ));
        }
        return Ok(super::permissions::PermissionReport::windows(
            permissions,
            "none",
            "lock_screen_ready",
        ));
    }
    if !matches!(permissions.screen, PermissionState::Granted) {
        let code = if permissions
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("display"))
        {
            "display_unavailable"
        } else {
            "capture_unsupported"
        };
        return Ok(super::permissions::PermissionReport::unavailable(
            permissions.reason.unwrap_or_default(),
            code,
        ));
    }
    let mut access = AppCapability::Create(&HSTRING::from("graphicsCaptureProgrammatic"))
        .and_then(|capability| capability.CheckAccess())
        .ok();
    if request
        && ApiInformation::IsTypePresent(&HSTRING::from(
            "Windows.Graphics.Capture.GraphicsCaptureAccess",
        ))
        .unwrap_or(false)
    {
        access = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Programmatic)
            .and_then(|operation| operation.join())
            .ok()
            .or(access);
    }
    // Traditional unpackaged Win32 hosts use CreateForMonitor; NotDeclared is
    // not a denial of that interop API. Real policy/user denials remain visible.
    match access {
        Some(AppCapabilityAccessStatus::UserPromptRequired) => {
            Ok(super::permissions::PermissionReport::windows(
                Permissions {
                    screen: PermissionState::NeedsUserAction,
                    input: PermissionState::Granted,
                    reason: Some("Windows requires approval for screen capture".into()),
                },
                "system",
                "permission_required",
            ))
        }
        Some(AppCapabilityAccessStatus::DeniedByUser) => {
            Ok(super::permissions::PermissionReport::windows(
                Permissions {
                    screen: PermissionState::Denied,
                    input: PermissionState::Granted,
                    reason: Some("Screen capture is disabled in Windows privacy settings".into()),
                },
                "settings",
                "permission_required",
            ))
        }
        Some(AppCapabilityAccessStatus::DeniedBySystem) => {
            Ok(super::permissions::PermissionReport::windows(
                Permissions {
                    screen: PermissionState::Denied,
                    input: PermissionState::Granted,
                    reason: Some("Screen capture is disabled by system policy".into()),
                },
                "none",
                "system_policy_denied",
            ))
        }
        _ => Ok(super::permissions::PermissionReport::windows(
            permissions,
            "none",
            "ready",
        )),
    }
}

impl PermissionProvider for WindowsPlatform {
    fn permissions(&self) -> Result<Permissions> {
        process_dpi_ready()?;
        if consent_host_enabled() {
            let available = self
                .capture_access(&self.session_key()?)?
                .surface()
                .is_some();
            let permission = if available {
                PermissionState::Granted
            } else {
                PermissionState::Denied
            };
            return Ok(Permissions {
                screen: permission.clone(),
                input: permission,
                reason: (!available)
                    .then(|| "the authorized Windows console is unavailable".into()),
            });
        }
        let active = session_active()?;
        if !active && locked_console_session() && lock_screen::authorized() {
            return Ok(Permissions {
                screen: PermissionState::Granted,
                input: PermissionState::Granted,
                reason: None,
            });
        }
        let supported =
            GraphicsCaptureApi::is_supported().context("query Windows capture support")?;
        let cursor = supported
            && GraphicsCaptureApi::is_cursor_settings_supported()
                .context("query Windows cursor capture support")?;
        // A display is selected only after the viewer has authenticated.
        // Do not turn a missing monitor into a permissions failure.
        let granted = active && supported && cursor;
        Ok(Permissions {
            screen: if granted {
                PermissionState::Granted
            } else {
                PermissionState::Denied
            },
            input: if active {
                PermissionState::Granted
            } else {
                PermissionState::Denied
            },
            reason: (!granted).then(|| {
                if !active {
                    "the interactive desktop is locked, secure, or inactive"
                } else if !supported {
                    "Windows Graphics Capture is unavailable"
                } else {
                    "Windows cursor capture is unavailable"
                }
                .to_owned()
            }),
        })
    }
}

// Under the per-monitor-aware thread context rcMonitor reports the current
// physical desktop rectangle, including rotation and negative origins. Read
// both axes together so a mode change cannot mix two DEVMODE snapshots.
fn display_geometry(monitor: &Monitor, name: String, description: String) -> Result<DisplayOutput> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        rcMonitor: Default::default(),
        rcWork: Default::default(),
        dwFlags: 0,
    };
    unsafe { GetMonitorInfoW(HMONITOR(monitor.as_raw_hmonitor()), &mut info).ok()? };
    let mut xdpi = 96;
    let mut ydpi = 96;
    unsafe {
        GetDpiForMonitor(
            HMONITOR(monitor.as_raw_hmonitor()),
            MDT_EFFECTIVE_DPI,
            &mut xdpi,
            &mut ydpi,
        )?
    };
    let rect = info.rcMonitor;
    let width = u32::try_from(i64::from(rect.right) - i64::from(rect.left))?;
    let height = u32::try_from(i64::from(rect.bottom) - i64::from(rect.top))?;
    ensure!(
        width > 0 && height > 0 && xdpi > 0,
        "invalid Windows display geometry"
    );
    Ok(DisplayOutput {
        name,
        description,
        width,
        height,
        x: rect.left,
        y: rect.top,
        scale: f64::from(xdpi) / 96.0,
    })
}

impl WindowsPlatform {
    fn check_access(key: &str, check_capture_support: bool) -> Result<NativeAccess> {
        // One fresh WTS snapshot per check. Re-querying it independently for
        // identity, lock state and permissions can mix different sessions and
        // adds several round trips for every pointer event. Never cache it
        // across checks. A desktop switch must still fence each injection.
        let id = current_session_id()?;
        let session = session_details(id)?;
        ensure!(session.key(id)? == key, "interactive user session changed");
        if session.locked_console(id) && lock_screen::authorized() {
            return Ok(NativeAccess::Surface(NativeSurface::LockScreen));
        }
        if id == 0 || !session.active || !session.unlocked {
            return Ok(NativeAccess::Unavailable);
        }
        process_dpi_ready()?;
        // The opted-in SYSTEM host uses DXGI/GDI, not the user's WinRT
        // capture API. Some Windows 10 builds fail even its support probe.
        if consent_host_enabled() {
            ensure!(
                windows_service::consent_mode::current_console(),
                "authorized Windows console ended"
            );
        } else if check_capture_support
            && !GraphicsCaptureApi::is_cursor_settings_supported()
                .context("query Windows desktop capture support")?
        {
            return Ok(NativeAccess::Unavailable);
        }
        match input_desktop_access()? {
            InputDesktopAccess::Default => Ok(NativeAccess::Surface(NativeSurface::Desktop)),
            InputDesktopAccess::Protected if windows_service::consent_mode::current_console() => {
                Ok(
                    consent_capture::observe().map_or(NativeAccess::AwaitingWindowsConsent, |id| {
                        NativeAccess::Surface(NativeSurface::WindowsConsent(id))
                    }),
                )
            }
            InputDesktopAccess::Protected => Ok(NativeAccess::Protected),
            InputDesktopAccess::Unavailable => Ok(NativeAccess::Unavailable),
        }
    }
}

impl NativePlatform for WindowsPlatform {
    fn supports_cursor(&self) -> bool {
        true
    }

    fn cursor_frame(
        &self,
        output: &DisplayOutput,
        _: Option<&crate::backend::CursorFrame>,
    ) -> Result<Option<crate::backend::CursorFrame>> {
        let _dpi = PhysicalPixelContext::enter()?;
        windows_cursor::capture(output).map(Some)
    }

    fn move_pointer(&self, _: &mut Enigo, x: i32, y: i32) -> Result<()> {
        let left = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let top = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        let (dx, dy) = virtual_pointer(x, y, left, top, width, height)?;
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: windows::Win32::UI::Input::KeyboardAndMouse::INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    ..Default::default()
                },
            },
        };
        if unsafe { SendInput(&[input], size_of::<INPUT>() as i32) } != 1 {
            return Err(anyhow::Error::new(enigo::InputError::Simulate(
                "Windows virtual-desktop pointer injection failed",
            ))
            .context(std::io::Error::last_os_error()));
        }
        Ok(())
    }

    fn kind(&self) -> BackendKind {
        BackendKind::Windows
    }

    fn session_key(&self) -> Result<String> {
        let id = current_session_id()?;
        let details = session_details(id)?;
        details.key(id)
    }

    fn session_active(&self) -> Result<bool> {
        session_active()
    }

    fn session_surface(&self, key: &str) -> Result<Option<NativeSurface>> {
        Ok(self.capture_access(key)?.surface())
    }

    fn capture_access(&self, key: &str) -> Result<NativeAccess> {
        Self::check_access(key, true)
    }

    fn stream_access(&self, key: &str) -> Result<NativeAccess> {
        Self::check_access(key, false)
    }

    fn lock_screen_input(&self, command: &crate::backend::InputCommand) -> Option<Result<()>> {
        Some(lock_screen::send_input(command))
    }

    fn can_prepare_lock_display(&self) -> bool {
        locked_console_session() && lock_screen::authorized()
    }

    fn wake_lock_display(&self) -> Result<()> {
        // A connection racing the lock transition can precede worker startup.
        // Cover one supervisor retry. Never buffer credentials or desktop input.
        let deadline = std::time::Instant::now() + Duration::from_millis(3600);
        let mut requested = false;
        loop {
            ensure!(
                std::time::Instant::now() < deadline
                    && locked_console_session()
                    && lock_screen::authorized(),
                "Windows 锁屏服务尚未就绪，请稍后重试或在本机解锁"
            );
            if !requested {
                requested = request_sign_in_screen();
            }
            if lock_screen::endpoint_present() {
                // The user process cannot always reach the Windows lock
                // cover after boot. Ask the scoped SYSTEM worker to wake it.
                match lock_screen::wake_display() {
                    Ok(()) => return Ok(()),
                    // A previous viewer can be closing its read. Only wake
                    // operations are idempotent. Never retry a click or key.
                    Err(error)
                        if error.downcast_ref::<std::io::Error>().is_some_and(|err| {
                            matches!(err.raw_os_error(), Some(109 | 232 | 233))
                        }) => {}
                    Err(error) => return Err(error).context("Windows 锁屏界面暂时不可用"),
                }
            }
            std::thread::sleep(Duration::from_millis(80));
        }
    }

    fn displays(&self) -> Result<Vec<DisplayOutput>> {
        let _dpi = PhysicalPixelContext::enter()?;
        let mut displays = Vec::new();
        let monitors = if locked_console_session() && lock_screen::authorized() {
            vec![Monitor::primary().context("enumerate Windows lock-screen monitor")?]
        } else {
            Monitor::enumerate().context("enumerate Windows monitors")?
        };
        for monitor in monitors {
            let name = monitor.device_name().context("read Windows display name")?;
            let description = monitor
                .name()
                .or_else(|_| monitor.device_string())
                .unwrap_or_default();
            displays.push(display_geometry(&monitor, name, description)?);
        }
        Ok(displays)
    }

    fn refresh_display(&self, previous: &DisplayOutput) -> Result<DisplayOutput> {
        let _dpi = PhysicalPixelContext::enter()?;
        // This runs during capture and mode changes. Friendly names require a
        // full CCD path query and belong only in the monitor menu.
        for monitor in Monitor::enumerate().context("enumerate Windows monitors")? {
            let name = monitor.device_name().context("read Windows display name")?;
            if name == previous.name {
                return display_geometry(&monitor, name, previous.description.clone());
            }
        }
        bail!("selected display disconnected")
    }

    fn display_for_surface(
        &self,
        output: &DisplayOutput,
        surface: NativeSurface,
    ) -> Result<DisplayOutput> {
        if matches!(surface, NativeSurface::WindowsConsent(_)) {
            let _dpi = PhysicalPixelContext::enter()?;
            let primary = Monitor::primary()?;
            return display_geometry(
                &primary,
                primary.device_name()?,
                "Windows administrator confirmation".into(),
            );
        }
        if surface == NativeSurface::LockScreen {
            return self
                .displays()?
                .into_iter()
                .next()
                .context("Windows lock-screen monitor unavailable");
        }
        self.refresh_display(output)
    }

    fn capture(
        &self,
        output: &DisplayOutput,
        fps: u32,
        surface: NativeSurface,
    ) -> Result<Box<dyn NativeCapture>> {
        if surface == NativeSurface::LockScreen {
            return Ok(Box::new(lock_screen::Capture));
        }
        if let NativeSurface::WindowsConsent(id) = surface {
            return Ok(Box::new(consent_capture::Capture::open(
                output.clone(),
                Some(id),
            )?));
        }
        if consent_host_enabled() {
            consent_capture::attach_input_desktop()?;
            ensure!(
                session_active()?,
                "interactive Windows desktop is unavailable"
            );
            // WGC interop is not reliable in SYSTEM hosts on Windows 10.
            // Use duplication where the adapter supports it, then GDI.
            let monitor = Monitor::enumerate()?
                .into_iter()
                .find(|m| m.device_name().ok().as_deref() == Some(output.name.as_str()))
                .context("selected Windows display is unavailable")?;
            if let Ok(stream) = duplication::Capture::open(monitor, (output.width, output.height)) {
                return Ok(Box::new(stream));
            }
            return Ok(Box::new(consent_capture::Capture::open(
                output.clone(),
                None,
            )?));
        }
        let _dpi = PhysicalPixelContext::enter()?;
        ensure!((1..=1_000).contains(&fps), "invalid nominal capture rate");
        ensure!(
            session_active()?,
            "interactive Windows desktop is unavailable"
        );
        ensure!(
            GraphicsCaptureApi::is_supported()?,
            "Windows Graphics Capture is unavailable"
        );
        ensure!(
            GraphicsCaptureApi::is_cursor_settings_supported()?,
            "cursor capture is unavailable"
        );
        let monitor = Monitor::enumerate()?
            .into_iter()
            .find(|monitor| monitor.device_name().ok().as_deref() == Some(output.name.as_str()))
            .context("selected Windows display is unavailable")?;
        if std::env::var("LIGHTOS_REMOTE_DESKTOP_WINDOWS_CAPTURE").as_deref() == Ok("dxgi") {
            match duplication::Capture::open(monitor, (output.width, output.height)) {
                Ok(capture) => return Ok(Box::new(capture)),
                Err(error) => {
                    tracing::warn!(%error, "DXGI unavailable on selected output, using WGC")
                }
            }
        }
        ensure!(
            session_active()? && monitor.device_name()? == output.name,
            "selected Windows desktop changed during capture setup"
        );
        open_wgc(monitor)
    }

    fn audio(&self) -> Arc<dyn AudioCaptureFactory> {
        Arc::new(WasapiAudio {
            available: AtomicBool::new(probe_audio().is_ok()),
        })
    }
}

fn virtual_pointer(
    x: i32,
    y: i32,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> Result<(i32, i32)> {
    ensure!(
        width > 0 && height > 0,
        "virtual desktop has invalid dimensions"
    );
    let relative_x = i64::from(x) - i64::from(left);
    let relative_y = i64::from(y) - i64::from(top);
    ensure!(
        (0..i64::from(width)).contains(&relative_x) && (0..i64::from(height)).contains(&relative_y),
        "selected pointer position lies outside the current virtual desktop"
    );
    let normalize = |position: i64, extent: i32| -> i32 {
        if extent == 1 {
            0
        } else {
            ((position * 65_535 + i64::from(extent - 1) / 2) / i64::from(extent - 1)) as i32
        }
    };
    Ok((normalize(relative_x, width), normalize(relative_y, height)))
}

#[cfg(test)]
mod pointer_tests {
    use super::virtual_pointer;

    #[test]
    fn two_monitor_virtual_desktop_maps_negative_origin_and_all_edges() {
        assert_eq!(
            virtual_pointer(-1920, 0, -1920, 0, 3840, 1080).unwrap(),
            (0, 0)
        );
        assert_eq!(
            virtual_pointer(-1, 1079, -1920, 0, 3840, 1080).unwrap().1,
            65_535
        );
        assert_eq!(
            virtual_pointer(0, 0, -1920, 0, 3840, 1080).unwrap().0,
            32_776
        );
        assert_eq!(
            virtual_pointer(1919, 1079, -1920, 0, 3840, 1080).unwrap(),
            (65_535, 65_535)
        );
        assert!(virtual_pointer(-1921, 0, -1920, 0, 3840, 1080).is_err());
        assert!(virtual_pointer(1920, 0, -1920, 0, 3840, 1080).is_err());
        assert_eq!(
            virtual_pointer(0, -1080, 0, -1080, 1920, 2160).unwrap().1,
            0
        );
        assert_eq!(
            virtual_pointer(0, 1079, 0, -1080, 1920, 2160).unwrap().1,
            65_535
        );
        assert_eq!(virtual_pointer(-5, -8, -5, -8, 1, 1).unwrap(), (0, 0));
    }
}

struct WasapiAudio {
    available: AtomicBool,
}

impl AudioCaptureFactory for WasapiAudio {
    fn available(&self) -> bool {
        // This host may have been created on the lock screen. SessionAudio
        // only reaches the source again once the ordinary desktop is visible.
        if self.available.load(Ordering::Acquire) {
            return true;
        }
        let available = probe_audio().is_ok();
        self.available.store(available, Ordering::Release);
        available
    }

    fn start(&self, format: AudioFormat) -> Result<Box<dyn AudioCapture>> {
        let probe = probe_audio();
        self.available.store(probe.is_ok(), Ordering::Release);
        probe.context("initialize Windows system audio loopback")?;
        Ok(Box::new(AudioStream::capture(
            "wasapi-loopback",
            format,
            run_audio,
        )?))
    }
}

struct ComApartment;
impl ComApartment {
    fn enter() -> Result<Self> {
        wasapi::initialize_mta()
            .ok()
            .context("initialize WASAPI COM apartment")?;
        Ok(Self)
    }
}
impl Drop for ComApartment {
    fn drop(&mut self) {
        wasapi::deinitialize();
    }
}

struct Loopback {
    client: AudioClient,
    capture: AudioCaptureClient,
    event: WasapiEvent,
}

impl Loopback {
    fn open() -> Result<Self> {
        let enumerator = DeviceEnumerator::new()?;
        let device = enumerator.get_default_device(&Direction::Render)?;
        let mut client = device.get_iaudioclient()?;
        let format = WaveFormat::new(32, 32, &SampleType::Float, 48_000, 2, None);
        let (period, _) = client.get_device_period()?;
        client.initialize_client(
            &format,
            &Direction::Capture,
            &StreamMode::EventsShared {
                autoconvert: true,
                buffer_duration_hns: period,
            },
        )?;
        let event = client.set_get_eventhandle()?;
        let capture = client.get_audiocaptureclient()?;
        Ok(Self {
            client,
            capture,
            event,
        })
    }
}

fn require_audio_desktop() -> Result<()> {
    ensure!(
        session_active()?,
        "interactive desktop is unavailable for audio"
    );
    Ok(())
}

fn probe_audio() -> Result<()> {
    require_audio_desktop()?;
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("wasapi-probe".into())
        .spawn(move || {
            // The WASAPI COM objects must be opened and released on the
            // impersonating thread, including during the availability probe.
            let result = with_desktop_user(|| {
                require_audio_desktop()?;
                let _com = ComApartment::enter()?;
                let loopback = Loopback::open()?;
                loopback.client.start_stream()?;
                loopback.client.stop_stream()?;
                require_audio_desktop()
            });
            let _ = sender.send(result);
        })
        .context("start WASAPI probe")?;
    receiver
        .recv_timeout(Duration::from_secs(2))
        .context("WASAPI probe timed out or stopped")?
}

fn run_audio(stop: &AtomicBool, writer: &mut PcmWriter) -> Result<()> {
    with_desktop_user(|| capture_desktop_audio(stop, writer))
}

fn capture_desktop_audio(stop: &AtomicBool, writer: &mut PcmWriter) -> Result<()> {
    require_audio_desktop()?;
    let _com = ComApartment::enter()?;
    let loopback = Loopback::open()?;
    loopback.client.start_stream()?;
    let mut buffer = Vec::new();
    let result = (|| -> Result<()> {
        while !stop.load(Ordering::Acquire) {
            require_audio_desktop()?;
            while let Some(frames) = loopback.capture.get_next_packet_size()? {
                if frames == 0 {
                    break;
                }
                require_audio_desktop()?;
                let bytes = usize::try_from(frames)?
                    .checked_mul(8)
                    .context("WASAPI packet overflow")?;
                buffer.resize(bytes, 0);
                let (read, info) = loopback.capture.read_from_device(&mut buffer)?;
                let size = usize::try_from(read)?
                    .checked_mul(8)
                    .context("WASAPI packet overflow")?;
                if info.flags.silent {
                    buffer[..size].fill(0);
                }
                require_audio_desktop()?;
                writer.push(&buffer[..size])?;
            }
            match loopback.event.wait_for_event(100) {
                Ok(()) | Err(wasapi::WasapiError::EventTimeout) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    })();
    let stopped = loopback.client.stop_stream();
    result?;
    stopped?;
    Ok(())
}

struct CaptureHandler {
    damage: bool,
    frames: Arc<CaptureEvents>,
    texture_demand: Arc<AtomicBool>,
    textures: media_codec::texture::TexturePool,
}

impl GraphicsCaptureApiHandler for CaptureHandler {
    type Flags = Arc<CaptureEvents>;
    type Error = Box<dyn std::error::Error + Send + Sync>;

    fn new(ctx: Context<Self::Flags>) -> std::result::Result<Self, Self::Error> {
        Ok(Self {
            frames: ctx.flags,
            damage: GraphicsCaptureApi::is_dirty_region_supported().unwrap_or(false),
            // Start on the GPU. The first consumer can request CPU frames
            // for a software codec, and can read this first snapshot back.
            texture_demand: Arc::new(AtomicBool::new(true)),
            textures: media_codec::texture::TexturePool::default(),
        })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut CaptureFrame,
        _control: InternalCaptureControl,
    ) -> std::result::Result<(), Self::Error> {
        if !session_active()? {
            self.frames.clear_frame();
            return Ok(());
        }
        let started = std::time::Instant::now();
        let width = frame.width();
        let height = frame.height();
        if frame.color_format() != ColorFormat::Rgba8 {
            return Err("unexpected Windows capture pixel format".into());
        }
        let native = if self.texture_demand.load(Ordering::Relaxed) {
            use windows::core::Interface;
            // SAFETY: the WGC callback holds a live ID3D11Texture2D. The
            // snapshot is copied before Windows can reclaim the surface.
            unsafe {
                self.textures
                    .snapshot(frame.as_raw_texture().as_raw(), width, height)
            }
        } else {
            self.textures = Default::default();
            None
        };
        let mut result = if let Some(native) = native {
            let mut next = Frame::new(width, height, Arc::from([]));
            next.native = Some(native);
            next
        } else {
            let mut buffer = frame.buffer()?;
            let stride = buffer.row_pitch();
            let pixels = pack_rgba(buffer.as_raw_buffer(), width, height, stride)?;
            Frame::new(width, height, pixels)
        };
        result.capture_duration = Some(started.elapsed());
        result.texture_demand = Some(self.texture_demand.clone());
        result.cursor_embedded = false;
        let measure_damage = self.damage && result.has_native_pixels();
        self.frames.publish(result, |damage| {
            if !measure_damage {
                return None;
            }
            damage.sample(width, height, || {
                Some(
                    frame
                        .dirty_regions()
                        .ok()?
                        .into_iter()
                        .map(|r| (f64::from(r.width), f64::from(r.height))),
                )
            })
        });
        Ok(())
    }

    fn on_closed(&mut self) -> std::result::Result<(), Self::Error> {
        self.frames.fail("Windows capture item closed".into());
        Ok(())
    }
}

#[path = "windows_duplication.rs"]
mod duplication;

fn open_wgc(monitor: Monitor) -> Result<Box<dyn NativeCapture>> {
    let border = if GraphicsCaptureApi::is_border_settings_supported()? {
        DrawBorderSettings::WithoutBorder
    } else {
        DrawBorderSettings::Default
    };
    let update_interval = if GraphicsCaptureApi::is_minimum_update_interval_supported()? {
        MinimumUpdateIntervalSettings::Custom(Duration::ZERO)
    } else {
        MinimumUpdateIntervalSettings::Default
    };
    let events = Arc::new(CaptureEvents::default());
    let settings = Settings::new(
        monitor,
        CursorCaptureSettings::WithoutCursor,
        border,
        SecondaryWindowSettings::Default,
        update_interval,
        DirtyRegionSettings::Default,
        ColorFormat::Rgba8,
        events.clone(),
    );
    let control =
        CaptureHandler::start_free_threaded(settings).context("start Windows screen capture")?;
    Ok(Box::new(WindowsCapture {
        events,
        control: Some(control),
    }))
}

struct WindowsCapture {
    events: Arc<CaptureEvents>,
    control: Option<CaptureControl<CaptureHandler, Box<dyn std::error::Error + Send + Sync>>>,
}

impl NativeCapture for WindowsCapture {
    fn next_frame(&mut self, timeout: Duration) -> Result<Option<Frame>> {
        // The callback checks the session before taking a snapshot. The
        // capture loop checks access before waiting and again before publish.
        let frame = self.events.next(timeout.min(Duration::from_secs(2)))?;
        if self
            .control
            .as_ref()
            .is_some_and(|control| control.is_finished())
        {
            bail!("Windows capture stopped");
        }
        Ok(frame)
    }
}

impl Drop for WindowsCapture {
    fn drop(&mut self) {
        if let Some(control) = self.control.take() {
            // The crate's stop joins its capture thread without a deadline.
            control.halt_handle().store(true, Ordering::Release);
            if let Err(error) = std::thread::Builder::new()
                .name("windows-capture-stop".into())
                .spawn(move || {
                    let _ = control.stop();
                })
            {
                tracing::warn!(%error, "unable to start Windows capture cleanup");
            }
        }
    }
}

fn pack_rgba(source: &[u8], width: u32, height: u32, stride: u32) -> Result<Arc<[u8]>> {
    let row = usize::try_from(width)?
        .checked_mul(4)
        .context("frame row overflow")?;
    let height = usize::try_from(height)?;
    let stride = usize::try_from(stride)?;
    ensure!(stride >= row, "capture stride is shorter than a pixel row");
    let required = height.checked_mul(stride).context("frame size overflow")?;
    ensure!(
        source.len() >= required,
        "capture buffer is shorter than its stride"
    );
    // Both capture APIs map a borrowed staging surface. On a packed
    // texture copy straight into the shared frame without a second 4K copy.
    if row == stride {
        return Ok(Arc::from(&source[..required]));
    }
    let mut pixels = Vec::with_capacity(row.checked_mul(height).context("frame size overflow")?);
    for y in 0..height {
        pixels.extend_from_slice(&source[y * stride..y * stride + row]);
    }
    Ok(pixels.into())
}

pub(crate) fn current_session_id() -> Result<u32> {
    let mut id = 0;
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut id)? };
    Ok(id)
}

pub(crate) fn active_console_session_id() -> Option<u32> {
    let id = unsafe { WTSGetActiveConsoleSessionId() };
    (id != u32::MAX).then_some(id)
}

struct SessionDetails {
    active: bool,
    unlocked: bool,
    locked: bool,
    logon_time: i64,
}

impl SessionDetails {
    fn key(&self, id: u32) -> Result<String> {
        let sid = current_user_sid()?;
        Ok(format!("windows:{id}:{sid}:{}", self.logon_time))
    }

    fn locked_console(&self, id: u32) -> bool {
        self.active && self.locked && self.logon_time > 0 && active_console_session_id() == Some(id)
    }
}

struct PhysicalPixelContext(DPI_AWARENESS_CONTEXT);

impl PhysicalPixelContext {
    fn enter() -> Result<Self> {
        process_dpi_ready()?;
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        ensure!(
            !previous.0.is_null(),
            "per-monitor DPI awareness is unavailable"
        );
        Ok(Self(previous))
    }
}

fn process_dpi_ready() -> Result<()> {
    static DPI: OnceLock<std::result::Result<(), String>> = OnceLock::new();
    DPI.get_or_init(|| {
        let aware = |context| unsafe {
            AreDpiAwarenessContextsEqual(context, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE).as_bool()
                || AreDpiAwarenessContextsEqual(context, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
                    .as_bool()
        };
        if aware(unsafe { GetDpiAwarenessContextForProcess(GetCurrentProcess()) }) {
            return Ok(());
        }
        let set =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if aware(unsafe { GetDpiAwarenessContextForProcess(GetCurrentProcess()) }) {
            Ok(())
        } else {
            Err(format!(
                "per-monitor process DPI awareness is unavailable: {:?}",
                set.err()
            ))
        }
    })
    .as_ref()
    .map_err(|error| anyhow::anyhow!("{error}"))
    .copied()
}

impl Drop for PhysicalPixelContext {
    fn drop(&mut self) {
        unsafe { SetThreadDpiAwarenessContext(self.0) };
    }
}

fn session_details(id: u32) -> Result<SessionDetails> {
    let mut ptr = PWSTR::null();
    let mut bytes = 0;
    unsafe { WTSQuerySessionInformationW(None, id, WTSSessionInfoEx, &mut ptr, &mut bytes)? };
    let result = (|| {
        ensure!(
            bytes as usize >= size_of::<WTSINFOEXW>(),
            "short Windows session information"
        );
        let info = unsafe { &*(ptr.0.cast::<WTSINFOEXW>()) };
        ensure!(
            info.Level == 1,
            "unsupported Windows session information level"
        );
        let detail = unsafe { info.Data.WTSInfoExLevel1 };
        Ok(SessionDetails {
            active: detail.SessionState == WTSActive,
            unlocked: detail.SessionFlags == WTS_SESSIONSTATE_UNLOCK as i32,
            locked: detail.SessionFlags == WTS_SESSIONSTATE_LOCK as i32,
            logon_time: detail.LogonTime,
        })
    })();
    unsafe { WTSFreeMemory(ptr.0.cast::<c_void>()) };
    result
}

pub(crate) fn console_session_ready(id: u32) -> Result<bool> {
    let details = session_details(id)?;
    Ok(details.active && details.unlocked)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputDesktopAccess {
    Default,
    Protected,
    Unavailable,
}

// A host policy may place UAC on the ordinary desktop. Never rely on
// UI privilege isolation alone, including when the host itself is elevated.
// Recheck the foreground identity at each desktop boundary, without caching.
fn foreground_access() -> InputDesktopAccess {
    use windows::Win32::{
        System::Threading::{
            OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    };
    let window = unsafe { GetForegroundWindow() };
    if window.is_invalid() {
        return InputDesktopAccess::Default;
    }
    let mut pid = 0;
    if unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) } == 0 {
        return InputDesktopAccess::Unavailable;
    }
    let process = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(process) => process,
        Err(error) => return InputDesktopAccess::inaccessible(error),
    };
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    let read = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_FORMAT(0),
            PWSTR(path.as_mut_ptr()),
            &mut len,
        )
    };
    let _ = unsafe { CloseHandle(process) };
    if let Err(error) = read {
        InputDesktopAccess::inaccessible(error)
    } else if String::from_utf16_lossy(&path[..len as usize])
        .rsplit('\\')
        .next()
        .is_some_and(|name| {
            name.eq_ignore_ascii_case("consent.exe")
                || name.eq_ignore_ascii_case("CredentialUIBroker.exe")
        })
    {
        InputDesktopAccess::Protected
    } else {
        InputDesktopAccess::Default
    }
}

/// Windows prevents ordinary remote input into higher-integrity programs
/// even when their pixels are visible on the normal desktop. This probe is
/// advisory only; it never requests elevation or changes the injection path.
pub(super) fn foreground_input_restricted() -> bool {
    use windows::Win32::{
        Security::{
            GetSidSubAuthority, GetSidSubAuthorityCount, TOKEN_MANDATORY_LABEL,
            TokenIntegrityLevel, TokenUIAccess,
        },
        System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    };
    fn integrity(process: HANDLE, check_ui_access: bool) -> Result<Option<u32>> {
        let mut token = HANDLE::default();
        unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token)? };
        let result = (|| -> Result<Option<u32>> {
            let mut needed = 0;
            if check_ui_access {
                let mut ui_access = 0u32;
                unsafe {
                    GetTokenInformation(
                        token,
                        TokenUIAccess,
                        Some((&raw mut ui_access).cast()),
                        size_of::<u32>() as u32,
                        &mut needed,
                    )?
                };
                if ui_access != 0 {
                    return Ok(None);
                }
            }
            let _ =
                unsafe { GetTokenInformation(token, TokenIntegrityLevel, None, 0, &mut needed) };
            ensure!(
                (size_of::<TOKEN_MANDATORY_LABEL>()..=65536).contains(&(needed as usize)),
                "invalid Windows integrity label"
            );
            let mut storage = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
            unsafe {
                GetTokenInformation(
                    token,
                    TokenIntegrityLevel,
                    Some(storage.as_mut_ptr().cast()),
                    needed,
                    &mut needed,
                )?;
                let sid = (*storage.as_ptr().cast::<TOKEN_MANDATORY_LABEL>())
                    .Label
                    .Sid;
                let count = *GetSidSubAuthorityCount(sid);
                Ok((count != 0).then(|| *GetSidSubAuthority(sid, u32::from(count - 1))))
            }
        })();
        let _ = unsafe { CloseHandle(token) };
        result
    }
    static HOST: OnceLock<Option<u32>> = OnceLock::new();
    let Some(level) = *HOST.get_or_init(|| {
        integrity(unsafe { GetCurrentProcess() }, true)
            .ok()
            .flatten()
    }) else {
        return false;
    };
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() {
        return false;
    }
    let mut pid = 0;
    if unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) } == 0 {
        return false;
    }
    let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
    else {
        return false;
    };
    let foreground = integrity(process, false).ok().flatten();
    let _ = unsafe { CloseHandle(process) };
    foreground.is_some_and(|foreground| foreground > level)
        && unsafe { GetForegroundWindow() } == hwnd
}

/// Resolve the system Explorer rather than an executable from PATH or a
/// window with a merely Explorer-like caption.
fn explorer_executable() -> Result<std::path::PathBuf> {
    use std::{os::windows::ffi::OsStringExt, path::PathBuf};
    use windows::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;

    let mut path = [0u16; 260];
    let length = unsafe { GetSystemWindowsDirectoryW(Some(&mut path)) } as usize;
    ensure!(
        (1..path.len()).contains(&length),
        "Windows directory unavailable"
    );
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&path[..length])).join("explorer.exe"))
}

/// Ask Windows to activate an existing normal Explorer window. Windows may
/// decline the request; no input is sent to the higher-integrity window.
pub(super) fn focus_standard_desktop(active: impl Fn() -> bool) -> Result<Option<bool>> {
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM},
            Security::{TOKEN_ELEVATION, TokenElevation},
            System::Threading::{
                OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
            UI::WindowsAndMessaging::{
                EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
                SetForegroundWindow,
            },
        },
        core::BOOL,
    };
    struct Search<'a> {
        expected_image: &'a str,
        candidate: HWND,
        pid: u32,
    }
    unsafe extern "system" fn find_explorer(hwnd: HWND, context: LPARAM) -> BOOL {
        // SAFETY: EnumWindows invokes the callback synchronously with the
        // Search allocated below; it is not retained after enumeration.
        let search = unsafe { &mut *(context.0 as *mut Search<'_>) };
        let mut class = [0u16; 32];
        let len = unsafe { GetClassNameW(hwnd, &mut class) };
        if len <= 0
            || !unsafe { IsWindowVisible(hwnd) }.as_bool()
            || unsafe { IsIconic(hwnd) }.as_bool()
            || String::from_utf16_lossy(&class[..len as usize]) != "CabinetWClass"
        {
            return BOOL(1);
        }
        let mut pid = 0;
        if unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) } == 0 {
            return BOOL(1);
        }
        let Ok(process) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
        else {
            return BOOL(1);
        };
        let mut image = [0u16; 512];
        let mut len = image.len() as u32;
        let read = unsafe {
            QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_FORMAT(0),
                PWSTR(image.as_mut_ptr()),
                &mut len,
            )
        };
        let mut token = HANDLE::default();
        let ordinary = if read.is_ok()
            && unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.is_ok()
        {
            let mut elevation = TOKEN_ELEVATION::default();
            let mut written = 0;
            let queried = unsafe {
                GetTokenInformation(
                    token,
                    TokenElevation,
                    Some((&raw mut elevation).cast()),
                    size_of::<TOKEN_ELEVATION>() as u32,
                    &mut written,
                )
            };
            let _ = unsafe { CloseHandle(token) };
            queried.is_ok() && elevation.TokenIsElevated == 0
        } else {
            false
        };
        let _ = unsafe { CloseHandle(process) };
        if ordinary
            && String::from_utf16_lossy(&image[..len as usize])
                .eq_ignore_ascii_case(search.expected_image)
        {
            search.candidate = hwnd;
            search.pid = pid;
            return BOOL(0);
        }
        BOOL(1)
    }
    let executable = explorer_executable()?;
    let mut search = Search {
        expected_image: &executable.to_string_lossy(),
        candidate: HWND::default(),
        pid: 0,
    };
    // EnumWindows also returns failure when our callback stops at a match.
    let _ = unsafe { EnumWindows(Some(find_explorer), LPARAM((&raw mut search) as isize)) };
    if search.candidate.is_invalid() {
        return Ok(None);
    }
    let mut current_pid = 0;
    if !active()
        || !foreground_input_restricted()
        || unsafe { GetWindowThreadProcessId(search.candidate, Some(&mut current_pid)) } == 0
        || current_pid != search.pid
    {
        return Ok(Some(false));
    }
    Ok(Some(
        unsafe { SetForegroundWindow(search.candidate) }.as_bool(),
    ))
}

/// Open one ordinary shell window if none was available for recovery.
pub(super) fn open_standard_desktop(active: impl Fn() -> bool) -> Result<bool> {
    let explorer = explorer_executable()?;
    if !foreground_input_restricted() || !active() {
        return Ok(false);
    }
    std::process::Command::new(explorer)
        .arg("/n,/e,::{20D04FE0-3AEA-1069-A2D8-08002B30309D}")
        .spawn()
        .context("open ordinary Windows desktop")?;
    Ok(true)
}

impl InputDesktopAccess {
    fn inaccessible(error: windows::core::Error) -> Self {
        if error.code() == windows::core::HRESULT::from_win32(ERROR_ACCESS_DENIED.0) {
            Self::Protected
        } else {
            Self::Unavailable
        }
    }
}

fn input_desktop_is_default() -> Result<bool> {
    Ok(input_desktop_access()? == InputDesktopAccess::Default)
}

fn input_desktop_access() -> Result<InputDesktopAccess> {
    let desktop = match unsafe { OpenInputDesktop(Default::default(), false, DESKTOP_READOBJECTS) }
    {
        Ok(desktop) => desktop,
        Err(error) => return Ok(InputDesktopAccess::inaccessible(error)),
    };
    let result = (|| {
        let mut name = [0u16; 64];
        let mut needed = 0;
        unsafe {
            GetUserObjectInformationW(
                HANDLE(desktop.0),
                UOI_NAME,
                Some(name.as_mut_ptr().cast()),
                size_of_val(&name) as u32,
                Some(&mut needed),
            )?;
        }
        let len = name.iter().position(|ch| *ch == 0).unwrap_or(name.len());
        if !String::from_utf16_lossy(&name[..len]).eq_ignore_ascii_case("Default") {
            return Ok(InputDesktopAccess::Protected);
        }
        Ok(foreground_access())
    })();
    unsafe { CloseDesktop(desktop)? };
    result
}

/// An admitted viewer waits here before opening capture or input. Only an
/// explicitly protected desktop is waitable; a lock screen, a different
/// logon, or an unavailable desktop still goes through the normal checks.
pub(crate) fn wait_for_viewer_desktop(
    key: &str,
    cancelled: &std::sync::atomic::AtomicBool,
    waiting: impl FnOnce(),
) -> Result<bool> {
    use NativeAccess::{AwaitingWindowsConsent, Protected};
    let mut access = WindowsPlatform.capture_access(key)?;
    if !matches!(access, Protected | AwaitingWindowsConsent) {
        return Ok(false);
    }
    let start = Instant::now();
    let mut notice = Some(waiting);
    loop {
        ensure!(
            !cancelled.load(Ordering::Acquire),
            "desktop startup cancelled"
        );
        if (access == Protected || start.elapsed() >= Duration::from_secs(2))
            && let Some(notify) = notice.take()
        {
            notify();
        }
        if start.elapsed() >= Duration::from_secs(180) {
            return Err(ProtectedDesktopTimeout.into());
        }
        std::thread::sleep(Duration::from_millis(100));
        access = WindowsPlatform.capture_access(key)?;
        if !matches!(access, Protected | AwaitingWindowsConsent) {
            return Ok(true);
        }
    }
}

pub(crate) fn viewer_session_key() -> Result<String> {
    WindowsPlatform.session_key()
}

#[derive(Debug)]
pub(crate) struct ProtectedDesktopTimeout;

impl std::fmt::Display for ProtectedDesktopTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the Windows protected desktop did not close")
    }
}
impl std::error::Error for ProtectedDesktopTimeout {}

fn session_active() -> Result<bool> {
    let id = current_session_id()?;
    if id == 0 {
        return Ok(false);
    }
    let details = session_details(id)?;
    if !details.active
        || !details.unlocked
        || (consent_host_enabled()
            && !windows_service::consent_mode::matches_console(id, details.logon_time))
    {
        return Ok(false);
    }
    input_desktop_is_default()
}

pub(crate) fn virtual_output_replaced(name: &str) -> bool {
    // A compositor/driver takeover is not a lock or a UAC transition. Only
    // hand the viewer to another virtual output on the same ordinary desktop.
    session_active().unwrap_or(false)
        && WindowsPlatform.displays().is_ok_and(|outputs| {
            !outputs.iter().any(|output| output.name == name)
                && outputs
                    .iter()
                    .any(|output| super::viewport::is_virtual(&output.name))
        })
}

pub(crate) fn current_user_sid() -> Result<String> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)? };
    let result = token_sid(token);
    unsafe { CloseHandle(token)? };
    result
}

pub(crate) fn token_sid(token: HANDLE) -> Result<String> {
    let mut needed = 0;
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    ensure!(
        needed as usize >= size_of::<TOKEN_USER>(),
        "invalid Windows token user"
    );
    let words = (needed as usize).div_ceil(size_of::<usize>());
    let mut storage = vec![0usize; words];
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(storage.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )?
    };
    let user = unsafe { &*(storage.as_ptr().cast::<TOKEN_USER>()) };
    let mut sid = PWSTR::null();
    unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid)? };
    let result = (|| {
        let mut len = 0;
        while len < 256 && unsafe { *sid.0.add(len) } != 0 {
            len += 1;
        }
        ensure!(len < 256, "Windows SID string is unexpectedly long");
        Ok(String::from_utf16(unsafe {
            std::slice::from_raw_parts(sid.0, len)
        })?)
    })();
    unsafe { LocalFree(Some(HLOCAL(sid.0.cast()))) };
    result
}

#[cfg(test)]
mod tests {
    use super::pack_rgba;

    #[test]
    fn packed_rgba_skips_row_padding() {
        let pixels = pack_rgba(&[1, 2, 3, 4, 99, 99, 5, 6, 7, 8, 88, 88], 1, 2, 6).unwrap();
        assert_eq!(pixels.as_ref(), &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(pack_rgba(&[1, 2, 3, 4], 1, 2, 4).is_err());
    }
}
