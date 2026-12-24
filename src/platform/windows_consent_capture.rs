//! Capture the real consent UI only inside an administrator-authorized host.
//! No public Windows IPC is involved. Admission remains the native host's
//! authenticated controller lease, and policy and consent remain with Windows.
use super::{windows_service, *};
use crate::backend::{Frame, InputCommand};
use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::Instant,
};
use windows::Win32::{
    Foundation::{GENERIC_ALL, POINT},
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, HDC, HGDIOBJ, ReleaseDC, SRCCOPY,
        SelectObject,
    },
    System::{
        StationsAndDesktops::{
            DESKTOP_ACCESS_FLAGS, DESKTOP_SWITCHDESKTOP, DESKTOP_WRITEOBJECTS, HDESK,
            SetThreadDesktop,
        },
        Threading::{
            OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
    UI::{
        Shell::FOLDERID_System,
        WindowsAndMessaging::{
            GA_ROOT, GetAncestor, GetForegroundWindow, GetPhysicalCursorPos,
            GetWindowThreadProcessId, SetPhysicalCursorPos, WindowFromPhysicalPoint,
        },
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Window {
    handle: usize,
    pid: u32,
}

#[derive(Clone, Copy)]
struct Seen {
    window: Window,
    id: u64,
    at: Instant,
}

static OBSERVED: Mutex<Option<Seen>> = Mutex::new(None);
static OBSERVER: OnceLock<()> = OnceLock::new();
static CONSENT_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

struct InputDesk(HDESK);
impl Drop for InputDesk {
    fn drop(&mut self) {
        let _ = unsafe { CloseDesktop(self.0) };
    }
}
thread_local! { static DESK: RefCell<Option<InputDesk>> = const { RefCell::new(None) }; }

// Only called on dedicated Windows threads, never on the network executor.
pub(in crate::platform) fn attach_input_desktop() -> Result<()> {
    // SendInput is subject to the assigned desktop handle's access rights.
    // This handle stays on the input thread of the opted-in SYSTEM host.
    attach(DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0))
}

fn attach_capture_desktop() -> Result<()> {
    attach(DESKTOP_ACCESS_FLAGS(
        DESKTOP_READOBJECTS.0 | DESKTOP_WRITEOBJECTS.0 | DESKTOP_SWITCHDESKTOP.0,
    ))
}

fn attach(access: DESKTOP_ACCESS_FLAGS) -> Result<()> {
    ensure!(
        windows_service::consent_mode::current_console(),
        "authorized Windows console ended"
    );
    let desk = InputDesk(unsafe { OpenInputDesktop(Default::default(), false, access)? });
    unsafe { SetThreadDesktop(desk.0)? };
    DESK.with(|current| *current.borrow_mut() = Some(desk));
    Ok(())
}

fn current_window() -> Option<Window> {
    if !windows_service::consent_mode::current_console() {
        return None;
    }
    let path = CONSENT_PATH
        .get_or_init(|| {
            windows_service::known_folder(&FOLDERID_System)
                .ok()
                .map(|path| path.join("consent.exe"))
        })
        .as_deref()?;
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() {
        return None;
    }
    let mut pid = 0;
    if unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) } == 0 {
        return None;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let authentic = (|| -> Option<bool> {
        let mut data = [0u16; 1024];
        let mut size = data.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_FORMAT(0),
                PWSTR(data.as_mut_ptr()),
                &mut size,
            )
        }
        .ok()?;
        if !String::from_utf16_lossy(&data[..size as usize])
            .eq_ignore_ascii_case(&path.as_os_str().to_string_lossy())
        {
            return Some(false);
        }
        let mut token = HANDLE::default();
        unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.ok()?;
        let sid = token_sid(token).ok();
        let _ = unsafe { CloseHandle(token) };
        Some(sid.as_deref() == Some("S-1-5-18"))
    })()
    .unwrap_or(false);
    let _ = unsafe { CloseHandle(process) };
    (authentic && unsafe { GetForegroundWindow() } == hwnd).then_some(Window {
        handle: hwnd.0 as usize,
        pid,
    })
}

pub(super) fn observe() -> Option<u64> {
    if !windows_service::consent_mode::enabled() {
        return None;
    }
    OBSERVER.get_or_init(|| {
        let _ = std::thread::Builder::new()
            .name("windows-consent-observer".into())
            .spawn(|| {
                while windows_service::consent_mode::current_console() {
                    let next = attach_capture_desktop()
                        .ok()
                        .and_then(|()| current_window());
                    let mut slot = OBSERVED.lock().unwrap_or_else(|e| e.into_inner());
                    *slot = next.map(|window| Seen {
                        window,
                        id: slot
                            .filter(|last| last.window == window)
                            .map_or_else(|| rand::random::<u64>().max(1), |last| last.id),
                        at: Instant::now(),
                    });
                    drop(slot);
                    std::thread::sleep(Duration::from_millis(55));
                }
                *OBSERVED.lock().unwrap_or_else(|e| e.into_inner()) = None;
            });
    });
    OBSERVED
        .lock()
        .ok()?
        .filter(|seen| seen.at.elapsed() < Duration::from_millis(250))
        .map(|seen| seen.id)
}

pub(super) fn current(id: u64) -> bool {
    let expected = OBSERVED
        .lock()
        .ok()
        .and_then(|s| s.filter(|s| s.id == id && s.at.elapsed() < Duration::from_millis(250)));
    expected.is_some_and(|expected| current_window() == Some(expected.window))
}

pub(in crate::platform) fn accepts_input(id: u64, command: &InputCommand) -> bool {
    if !current(id) {
        return false;
    }
    match command {
        // A SYSTEM process must never send a click to a different window,
        // including on systems where UAC uses the regular desktop.
        InputCommand::Button { pressed: true, .. } | InputCommand::Scroll { .. } => {
            let mut point = POINT::default();
            let hwnd = unsafe {
                if GetPhysicalCursorPos(&mut point).is_err() {
                    return false;
                }
                GetAncestor(WindowFromPhysicalPoint(point), GA_ROOT)
            };
            !hwnd.is_invalid() && unsafe { GetForegroundWindow() } == hwnd
        }
        InputCommand::Key { code, .. } => !matches!(code, 125 | 126 | 116 | 142 | 143 | 99 | 127),
        InputCommand::Chord { .. } => false,
        _ => true,
    }
}

pub(in crate::platform) fn move_pointer(output: &DisplayOutput, x: f64, y: f64) -> Result<()> {
    // Winlogon need not report the ordinary desktop's virtual-screen metrics.
    // The prompt stream already uses the active monitor's physical rectangle.
    let x = output.x + (x * f64::from(output.width.saturating_sub(1))).round() as i32;
    let y = output.y + (y * f64::from(output.height.saturating_sub(1))).round() as i32;
    unsafe { SetPhysicalCursorPos(x, y) }.context("move pointer on the Windows consent desktop")
}

pub(super) struct Capture {
    output: DisplayOutput,
    prompt: Option<u64>,
    last: Option<Instant>,
}
impl Capture {
    pub(super) fn open(output: DisplayOutput, prompt: Option<u64>) -> Result<Self> {
        attach_capture_desktop()?;
        ensure!(
            capture_surface_current(prompt),
            "the Windows desktop changed"
        );
        Ok(Self {
            output,
            prompt,
            last: None,
        })
    }
}

fn capture_surface_current(prompt: Option<u64>) -> bool {
    prompt.map_or_else(
        || {
            windows_service::consent_mode::current_console()
                && super::session_active().unwrap_or(false)
        },
        current,
    )
}

struct ScreenDc(HDC);
impl Drop for ScreenDc {
    fn drop(&mut self) {
        unsafe {
            ReleaseDC(None, self.0);
        }
    }
}
struct MemoryDc(HDC);
impl Drop for MemoryDc {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}
struct Dib(HGDIOBJ);
impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.0);
        }
    }
}
struct Selection(HDC, HGDIOBJ);
impl Drop for Selection {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.0, self.1);
        }
    }
}

impl NativeCapture for Capture {
    fn next_frame(&mut self, _: Duration) -> Result<Option<crate::backend::Frame>> {
        if let Some(at) = self.last {
            std::thread::sleep(Duration::from_millis(67).saturating_sub(at.elapsed()));
        }
        let (w, h, rgba) = capture_gdi(&self.output, || capture_surface_current(self.prompt))?;
        self.last = Some(Instant::now());
        Ok(Some(Frame::new(w, h, rgba.into())))
    }
}

/// Run on a capture thread already attached to the desktop being checked.
/// This function does not switch desktops or decide who may view the pixels.
pub(in crate::platform) fn capture_gdi(
    output: &DisplayOutput,
    current: impl Fn() -> bool,
) -> Result<(u32, u32, Vec<u8>)> {
    ensure!(current(), "the Windows desktop changed");
    let w = i32::try_from(output.width)?;
    let h = i32::try_from(output.height)?;
    let size = output.width as usize * output.height as usize * 4;
    ensure!(
        w > 0 && h > 0 && size <= 64 * 1024 * 1024,
        "Windows display is too large"
    );
    let screen = ScreenDc(unsafe { GetDC(None) });
    ensure!(!screen.0.is_invalid(), "cannot read the Windows display");
    let memory = MemoryDc(unsafe { CreateCompatibleDC(Some(screen.0)) });
    ensure!(
        !memory.0.is_invalid(),
        "could not allocate the Windows display buffer"
    );
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = std::ptr::null_mut();
    let bitmap =
        unsafe { CreateDIBSection(Some(memory.0), &info, DIB_RGB_COLORS, &mut pixels, None, 0)? };
    let _dib = Dib(HGDIOBJ(bitmap.0));
    ensure!(!pixels.is_null(), "empty Windows display buffer");
    let previous = unsafe { SelectObject(memory.0, HGDIOBJ(bitmap.0)) };
    ensure!(
        !previous.is_invalid(),
        "cannot select the Windows display buffer"
    );
    let _selection = Selection(memory.0, previous);
    unsafe {
        BitBlt(
            memory.0,
            0,
            0,
            w,
            h,
            Some(screen.0),
            output.x,
            output.y,
            SRCCOPY,
        )?;
        ensure!(
            GdiFlush().as_bool(),
            "could not finish Windows desktop capture"
        );
    }
    ensure!(current(), "the Windows desktop changed during capture");
    let mut rgba = unsafe { std::slice::from_raw_parts(pixels.cast::<u8>(), size) }.to_vec();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    Ok((w as u32, h as u32, rgba))
}
