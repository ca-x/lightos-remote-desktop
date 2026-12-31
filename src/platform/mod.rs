//! Host lifecycle and native desktop capabilities, independent of transport.
use std::sync::{Arc, atomic::AtomicBool};

use anyhow::{Result, ensure};
use display_control::{DisplayController, DisplayOutput};
use serde::Serialize;

use crate::{
    audio::AudioCaptureFactory,
    backend::{BackendKind, BackendReport, DesktopBackend},
    config::Config,
};

#[cfg(any(windows, target_os = "macos"))]
mod capture;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(any(target_os = "windows", target_os = "macos"))]
pub mod native;
#[cfg(windows)]
mod richedit;
#[cfg(any(windows, target_os = "macos"))]
mod viewport;
#[cfg(windows)]
pub use viewport::display_owner;
#[cfg(target_os = "windows")]
pub mod windows;
#[cfg(windows)]
#[doc(hidden)]
pub mod windows_vdd;

pub mod permissions;

pub trait SessionLifecycle: Send {
    fn healthy(&mut self) -> bool;
    fn is_owned(&self) -> bool;
    #[cfg(target_os = "linux")]
    fn accessibility_bus(&self) -> Option<String> {
        None
    }
}

pub struct HostSession {
    pub backend: Arc<dyn DesktopBackend>,
    pub displays: Arc<dyn DisplayController>,
    pub lifecycle: Box<dyn SessionLifecycle>,
    pub audio: Arc<dyn AudioCaptureFactory>,
    pub output: Option<String>,
    pub outputs: Vec<DisplayOutput>,
}

/// Native primary displays share the authenticated console. An unknown
/// topology is never evidence that the user disconnected the last display.
pub struct PrimaryDisplays {
    pub physical: bool,
    pub virtual_supported: bool,
    pub unavailable_reason: &'static str,
    pub virtual_setup: Option<&'static str>,
}

pub trait HostPlatform: Send + Sync {
    fn primary_displays(&self) -> Option<PrimaryDisplays> {
        None
    }
    fn physical_displays(&self, config: &Config) -> Result<Arc<dyn DisplayController>>;
    fn physical_key(&self, config: &Config) -> Result<String>;
    fn probe_physical(
        &self,
        config: &Config,
        cancelled: Option<&AtomicBool>,
    ) -> Result<BackendReport>;
    fn virtual_availability(&self, config: &Config) -> Result<(), String>;
    fn supports_virtual(&self, config: &Config) -> bool {
        self.virtual_availability(config).is_ok()
    }
    fn open_virtual_primary(
        &self,
        config: &Config,
        cancelled: Arc<AtomicBool>,
        _initial: Option<display_control::DisplayMode>,
        _standby: bool,
    ) -> Result<HostSession> {
        self.open_virtual(config, cancelled)
    }
    fn open_virtual(&self, _config: &Config, _cancelled: Arc<AtomicBool>) -> Result<HostSession> {
        anyhow::bail!("Independent virtual desktop is unavailable on this host")
    }
    fn open(&self, config: &Config, cancelled: Arc<AtomicBool>) -> Result<HostSession>;
    fn open_physical(
        &self,
        config: &Config,
        output: Option<String>,
        cancelled: Arc<AtomicBool>,
        authorization: tokio::sync::oneshot::Sender<bool>,
    ) -> Result<HostSession>;
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionState {
    Granted,
    Denied,
    NeedsUserAction,
}

#[derive(Clone, Debug, Serialize)]
pub struct Permissions {
    pub screen: PermissionState,
    pub input: PermissionState,
    pub reason: Option<String>,
}

impl Permissions {
    pub fn require_granted(&self) -> Result<()> {
        ensure!(
            matches!(self.screen, PermissionState::Granted)
                && matches!(self.input, PermissionState::Granted),
            "{}",
            self.reason
                .as_deref()
                .unwrap_or("screen capture and input permission required")
        );
        Ok(())
    }
}

pub trait PermissionProvider: Send + Sync {
    /// Read-only: must never trigger a permission prompt.
    fn permissions(&self) -> Result<Permissions>;
}

pub fn current() -> Arc<dyn HostPlatform> {
    #[cfg(target_os = "linux")]
    {
        Arc::new(linux::LinuxHost)
    }
    #[cfg(target_os = "windows")]
    {
        Arc::new(native::NativeHost::new(windows::provider()))
    }
    #[cfg(target_os = "macos")]
    {
        Arc::new(native::NativeHost::new(macos::provider()))
    }
}

/// Native capture delivers packed RGBA pixels; callers retain only the newest frame.
#[cfg(any(target_os = "windows", target_os = "macos"))]
pub trait NativeCapture: Send {
    fn next_frame(&mut self, timeout: std::time::Duration)
    -> Result<Option<crate::backend::Frame>>;
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NativeSurface {
    Desktop,
    LockScreen,
    #[cfg(windows)]
    WindowsConsent(u64),
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl NativeSurface {
    pub fn sensitive(self) -> bool {
        self != Self::Desktop
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NativeAccess {
    Surface(NativeSurface),
    Unavailable,
    // No capture or input provider exists for this state. In particular it
    // must never be routed through the Windows lock-screen worker.
    #[cfg(windows)]
    Protected,
    #[cfg(windows)]
    AwaitingWindowsConsent,
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl NativeAccess {
    pub fn surface(self) -> Option<NativeSurface> {
        match self {
            Self::Surface(surface) => Some(surface),
            _ => None,
        }
    }

    pub fn is_protected(self) -> bool {
        #[cfg(windows)]
        {
            matches!(self, Self::Protected | Self::AwaitingWindowsConsent)
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub trait NativePlatform: PermissionProvider {
    fn supports_cursor(&self) -> bool {
        false
    }
    fn cursor_frame(
        &self,
        _: &DisplayOutput,
        _: Option<&crate::backend::CursorFrame>,
    ) -> Result<Option<crate::backend::CursorFrame>> {
        Ok(None)
    }
    fn probe_input(&self) -> Result<()> {
        native::probe_input()
    }
    fn move_pointer(&self, enigo: &mut enigo::Enigo, x: i32, y: i32) -> Result<()> {
        use enigo::Mouse as _;
        enigo.move_mouse(x, y, enigo::Coordinate::Abs)?;
        Ok(())
    }
    fn kind(&self) -> BackendKind;
    fn session_key(&self) -> Result<String>;
    /// False means locked or an inaccessible secure desktop. Errors end this host.
    fn session_active(&self) -> Result<bool>;
    fn session_surface(&self, key: &str) -> Result<Option<NativeSurface>> {
        ensure!(
            self.session_key()? == key,
            "interactive user session changed"
        );
        Ok(
            (self.session_active()? && self.permissions()?.require_granted().is_ok())
                .then_some(NativeSurface::Desktop),
        )
    }
    fn capture_access(&self, key: &str) -> Result<NativeAccess> {
        Ok(self
            .session_surface(key)?
            .map_or(NativeAccess::Unavailable, NativeAccess::Surface))
    }
    /// An open capture has already negotiated its API capabilities. Still
    /// revalidate the session and the current desktop at each frame boundary.
    fn stream_access(&self, key: &str) -> Result<NativeAccess> {
        self.capture_access(key)
    }
    fn displays(&self) -> Result<Vec<DisplayOutput>>;
    fn refresh_display(&self, previous: &DisplayOutput) -> Result<DisplayOutput> {
        self.displays()?
            .into_iter()
            .find(|o| o.name == previous.name)
            .ok_or_else(|| anyhow::anyhow!("selected display disconnected"))
    }
    fn display_for_surface(
        &self,
        output: &DisplayOutput,
        _: NativeSurface,
    ) -> Result<DisplayOutput> {
        self.refresh_display(output)
    }
    fn lock_display_asleep(&self) -> bool {
        false
    }
    fn can_prepare_lock_display(&self) -> bool {
        self.lock_display_asleep()
    }
    fn wake_lock_display(&self) -> Result<()> {
        Ok(())
    }
    fn lock_screen_input(&self, _: &crate::backend::InputCommand) -> Option<Result<()>> {
        None
    }
    fn capture(
        &self,
        output: &DisplayOutput,
        fps: u32,
        surface: NativeSurface,
    ) -> Result<Box<dyn NativeCapture>>;
    fn audio(&self) -> Arc<dyn AudioCaptureFactory>;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_permissions_are_required_and_probe_does_not_request_consent() {
        for (screen, input) in [
            (PermissionState::Denied, PermissionState::Granted),
            (PermissionState::Granted, PermissionState::Denied),
            (PermissionState::NeedsUserAction, PermissionState::Granted),
        ] {
            assert!(
                Permissions {
                    screen,
                    input,
                    reason: Some("system grant required".into())
                }
                .require_granted()
                .is_err()
            );
        }
        assert!(
            Permissions {
                screen: PermissionState::Granted,
                input: PermissionState::Granted,
                reason: None
            }
            .require_granted()
            .is_ok()
        );
    }
}
