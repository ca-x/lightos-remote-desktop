//! On-demand installation of the pinned Windows display driver. Discovery is
//! read-only; only a deliberate viewer action can request local Windows UAC.
use std::{
    ffi::{OsStr, c_void},
    fs::OpenOptions,
    io::{self, Write},
    mem::size_of,
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicU8, Ordering},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_CANCELLED, FILETIME, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{
            DETACHED_PROCESS, GetCurrentProcess, GetExitCodeProcess, GetProcessTimes, OpenProcess,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
        },
        UI::{
            Shell::{
                IsUserAnAdmin, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
                ShellExecuteExW,
            },
            WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW, SW_HIDE},
        },
    },
    core::{HRESULT, PCWSTR, w},
};

use super::windows::{
    active_console_session_id, console_session_ready, current_session_id, windows_vdd_stage,
};
use tokio_util::sync::CancellationToken;

const IDLE: u8 = 0;
const PENDING: u8 = 1;
const DECLINED: u8 = 2;
const FAILED: u8 = 3;
const REBOOT: u8 = 4;
const UNAVAILABLE: u8 = 5;
const NO_OUTPUT: u8 = 6;
const SETUP_OK: u32 = 0;
const SETUP_REBOOT: u32 = 32;
const SETUP_NO_OUTPUT: u32 = 35;
static STATE: AtomicU8 = AtomicU8::new(IDLE);

unsafe extern "C" {
    fn lrd_vdd_supported() -> bool;
    fn lrd_vdd_owned() -> bool;
    fn lrd_vdd_install(inf: *const u16, quiet: bool) -> u32;
    fn lrd_vdd_stage_package(inf: *const u16) -> u32;
    fn lrd_vdd_remove() -> u32;
    fn lrd_vdd_save_layout() -> *mut c_void;
    fn lrd_vdd_restore_layout(snapshot: *mut c_void) -> bool;
    fn lrd_vdd_can_remove() -> bool;
    fn lrd_vdd_display_counts(counts: *mut u32);
}

pub(crate) fn supported() -> bool {
    cfg!(target_arch = "x86_64") && unsafe { lrd_vdd_supported() }
}

pub(crate) fn setup_state() -> &'static str {
    match STATE.load(Ordering::Acquire) {
        PENDING => "pending",
        DECLINED => "declined",
        FAILED => "failed",
        REBOOT => "restart_required",
        UNAVAILABLE => "console_required",
        NO_OUTPUT => "no_output",
        _ => "required",
    }
}

fn local_console() -> Result<()> {
    let session = current_session_id()?;
    ensure!(
        session != 0
            && active_console_session_id() == Some(session)
            && console_session_ready(session)?,
        "Windows virtual display setup requires the unlocked local console"
    );
    Ok(())
}

pub(crate) fn request(controller: Option<CancellationToken>) -> bool {
    let relay = super::windows::consent_host_enabled();
    if relay
        && (controller
            .as_ref()
            .is_none_or(CancellationToken::is_cancelled)
            || !relay_can_install())
    {
        return false;
    }
    let mut state = STATE.load(Ordering::Acquire);
    loop {
        if matches!(state, PENDING | REBOOT) {
            return true;
        }
        match STATE.compare_exchange_weak(state, PENDING, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(current) => state = current,
        }
    }
    let worker = std::thread::Builder::new()
        .name("windows-vdd-setup".into())
        .spawn(move || {
            let state = if super::viewport::status().virtual_supported {
                IDLE
            } else if !relay && local_console().is_err() {
                UNAVAILABLE
            } else {
                let result = if let Some(controller) = controller.as_ref().filter(|_| relay) {
                    install_in_approved_service(controller).map(Some)
                } else {
                    launch_driver_prompt()
                };
                match result {
                    Ok(Some(SETUP_OK)) if super::viewport::status().virtual_supported => IDLE,
                    Ok(Some(SETUP_REBOOT)) => REBOOT,
                    Ok(Some(SETUP_NO_OUTPUT)) | Ok(Some(SETUP_OK)) => NO_OUTPUT,
                    Ok(None) => DECLINED,
                    Ok(Some(code)) => {
                        tracing::warn!(
                            code,
                            "Windows virtual display setup did not make a monitor available"
                        );
                        FAILED
                    }
                    Err(error) => {
                        super::windows::consent_host_warning(
                            "Prepare Windows virtual display",
                            &error,
                        );
                        tracing::warn!(%error, "Windows virtual display setup failed");
                        FAILED
                    }
                }
            };
            STATE.store(state, Ordering::Release);
        });
    if worker.is_err() {
        STATE.store(FAILED, Ordering::Release);
        return false;
    }
    true
}

/// Called only after viewer admission and a positive CCD headless result.
/// Never prompt on the protected route; a lost connection cancels preparation.
pub(crate) fn prepare_headless(cancelled: &std::sync::atomic::AtomicBool) -> Result<()> {
    ensure!(
        relay_can_install() && supported(),
        "Windows headless virtual display is unavailable"
    );
    let displays = super::viewport::status();
    if displays.physical || displays.virtual_supported {
        return Ok(());
    }
    ensure!(
        !cancelled.load(Ordering::Acquire),
        "desktop startup cancelled"
    );
    let scope = CancellationToken::new();
    let _cancel_on_drop = scope.clone().drop_guard();
    ensure!(
        request(Some(scope)),
        "could not start Windows virtual display setup"
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while STATE.load(Ordering::Acquire) == PENDING {
        ensure!(
            !cancelled.load(Ordering::Acquire),
            "desktop startup cancelled"
        );
        ensure!(
            Instant::now() < deadline,
            "Windows virtual display setup is still in progress"
        );
        std::thread::sleep(Duration::from_millis(120));
    }
    let displays = super::viewport::status();
    ensure!(
        displays.physical || displays.virtual_supported,
        "{}",
        match setup_state() {
            "restart_required" =>
                "Restart the Windows computer to finish installing the virtual display driver.",
            "no_output" =>
                "Windows accepted the virtual display driver but did not provide a virtual monitor. Check the graphics driver on the Windows computer.",
            _ => "Windows could not start the headless virtual display.",
        }
    );
    Ok(())
}

pub(crate) fn relay_can_install() -> bool {
    #[cfg(feature = "windows-consent")]
    {
        super::windows::can_setup_virtual_display()
    }
    #[cfg(not(feature = "windows-consent"))]
    {
        false
    }
}

fn install_in_approved_service(controller: &CancellationToken) -> Result<u32> {
    #[cfg(target_arch = "x86_64")]
    {
        let created = birth(unsafe { GetCurrentProcess() })?;
        install(std::process::id(), created, Some(controller))
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = controller;
        bail!("This Windows CPU architecture is unsupported")
    }
}

fn launch_driver_prompt() -> Result<Option<u32>> {
    let created = birth(unsafe { GetCurrentProcess() })?;
    launch_elevated(&format!(
        "windows-virtual-display-setup {} {created}",
        std::process::id()
    ))
}

fn birth(process: HANDLE) -> Result<u64> {
    let (mut created, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe { GetProcessTimes(process, &mut created, &mut exit, &mut kernel, &mut user)? };
    Ok((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain([0]).collect()
}

struct Process(HANDLE);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

// No caller-supplied paths, environment-derived command names or driver flags.
// An already elevated host must still route user-initiated setup through Windows.
fn launch_elevated(action: &str) -> Result<Option<u32>> {
    let executable = wide(std::env::current_exe()?.as_os_str());
    let parameters = wide(OsStr::new(action));
    let mut launch = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(executable.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if let Err(error) = unsafe { ShellExecuteExW(&mut launch) } {
        if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
            return Ok(None);
        }
        return Err(error).context("request local Windows administrator approval");
    }
    ensure!(
        !launch.hProcess.is_invalid(),
        "Windows returned no installer process"
    );
    let process = Process(launch.hProcess);
    // Do not orphan a still-running installer or allow a second UAC prompt.
    // The viewer can abandon its wait while this independent operation ends.
    ensure!(
        unsafe { WaitForSingleObject(process.0, u32::MAX) } == WAIT_OBJECT_0,
        "wait for Windows display driver setup"
    );
    let mut code = 0;
    unsafe { GetExitCodeProcess(process.0, &mut code)? };
    Ok(Some(code))
}

struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        for name in ["MttVDD.inf", "MttVDD.cat", "MttVDD.dll"] {
            let _ = std::fs::remove_file(self.0.join(name));
        }
        let _ = std::fs::remove_dir(&self.0);
    }
}

#[cfg(target_arch = "x86_64")]
fn stage_payload() -> Result<Stage> {
    let stage = Stage(windows_vdd_stage()?);
    for (name, bytes) in [
        (
            "MttVDD.inf",
            include_bytes!("../../native/mttvdd/x64/MttVDD.inf").as_slice(),
        ),
        (
            "MttVDD.cat",
            include_bytes!("../../native/mttvdd/x64/MttVDD.cat").as_slice(),
        ),
        (
            "MttVDD.dll",
            include_bytes!("../../native/mttvdd/x64/MttVDD.dll").as_slice(),
        ),
    ] {
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(stage.0.join(name))?
            .write_all(bytes)?;
    }
    Ok(stage)
}

/// The already approved installer can stage the catalog without creating a
/// monitor. If Windows asks about the publisher, its native UI owns the answer.
pub(super) fn prepare_during_first_approval() -> Result<()> {
    #[cfg(target_arch = "x86_64")]
    {
        if !supported() || super::viewport::status().virtual_supported {
            return Ok(());
        }
        local_console()?;
        ensure!(
            unsafe { IsUserAnAdmin() }.as_bool(),
            "Windows administrator approval is required"
        );
        let stage = stage_payload()?;
        let code =
            unsafe { lrd_vdd_stage_package(wide(stage.0.join("MttVDD.inf").as_os_str()).as_ptr()) };
        if code != 0 {
            return Err(io::Error::from_raw_os_error(code as i32))
                .context("Windows did not accept the bundled virtual display driver");
        }
    }
    Ok(())
}

#[cfg(target_arch = "x86_64")]
fn install(parent_id: u32, created: u64, controller: Option<&CancellationToken>) -> Result<u32> {
    ensure!(supported(), "Windows x64 build 19041 or later is required");
    ensure!(
        unsafe { IsUserAnAdmin() }.as_bool(),
        "Windows administrator approval is required"
    );
    if let Some(controller) = controller {
        ensure!(
            !controller.is_cancelled() && relay_can_install(),
            "Windows console authorization ended"
        );
    } else {
        local_console()?;
    }
    // An old UAC prompt must not install a driver after the viewer host has
    // stopped or been uninstalled. Check process identity, not just its PID.
    let parent = Process(unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            parent_id,
        )?
    });
    ensure!(
        birth(parent.0)? == created,
        "Windows desktop host changed during approval"
    );
    let still_running = || unsafe { WaitForSingleObject(parent.0, 0) == WAIT_TIMEOUT };
    ensure!(
        still_running(),
        "Windows desktop host stopped during approval"
    );
    if super::viewport::status().virtual_supported {
        return Ok(SETUP_OK);
    }
    let stage = stage_payload()?;
    ensure!(still_running(), "Windows desktop host stopped during setup");
    ensure!(
        controller.is_none_or(|controller| !controller.is_cancelled() && relay_can_install()),
        "the approved Windows display controller ended"
    );
    let layout = unsafe { lrd_vdd_save_layout() };
    let code = unsafe {
        lrd_vdd_install(
            wide(stage.0.join("MttVDD.inf").as_os_str()).as_ptr(),
            controller.is_some(),
        )
    };
    let mut ready = false;
    if code == 0 {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            ready = super::viewport::status().virtual_supported;
            if ready {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    ensure!(
        unsafe { lrd_vdd_restore_layout(layout) },
        "restore the physical display layout after setup"
    );
    if !still_running() && code == 0 {
        if let Err(error) = remove_owned() {
            eprintln!("Virtual display driver kept: {error:#}");
        }
        bail!("Windows desktop host stopped during setup");
    }
    let missing_display = || {
        let mut counts = [0; 4];
        unsafe { lrd_vdd_display_counts(counts.as_mut_ptr()) };
        let diagnostic = format!(
            "Windows did not publish a virtual display (CCD paths: {}, MttVDD GDI sources: {}, MttVDD CCD paths: {}, available paths: {})",
            counts[0], counts[1], counts[2], counts[3]
        );
        let error = anyhow::anyhow!(diagnostic.clone());
        super::windows::consent_host_warning(&diagnostic, &error);
        tracing::warn!(%error);
    };
    match code {
        0 if ready && super::viewport::status().virtual_supported => Ok(SETUP_OK),
        0 => {
            missing_display();
            Ok(SETUP_NO_OUTPUT)
        }
        3010 => Ok(SETUP_REBOOT),
        code => Err(io::Error::from_raw_os_error(code as i32)).context("install or enable MttVDD"),
    }
}

pub fn elevated_setup(parent_id: u32, created: u64) -> ! {
    #[cfg(target_arch = "x86_64")]
    let result = install(parent_id, created, None);
    #[cfg(not(target_arch = "x86_64"))]
    let result: Result<u32> = Err(anyhow::anyhow!(
        "This Windows CPU architecture is unsupported"
    ));
    std::process::exit(match result {
        Ok(code) => code as i32,
        Err(error) => {
            eprintln!("{error:#}");
            1
        }
    });
}

pub(super) fn remove_owned() -> Result<()> {
    if !unsafe { lrd_vdd_owned() } {
        return Ok(());
    }
    ensure!(
        unsafe { IsUserAnAdmin() }.as_bool(),
        "Windows administrator approval is required"
    );
    local_console()?;
    ensure!(
        unsafe { lrd_vdd_can_remove() },
        "no confirmed active physical screen, or the virtual screen is still in use"
    );
    let code = unsafe { lrd_vdd_remove() };
    match code {
        0 => Ok(()),
        3010 => bail!("Windows requires a restart to finish removing the virtual display device"),
        1168 => {
            bail!("the virtual display driver is shared or its ownership could not be confirmed")
        }
        code => Err(io::Error::from_raw_os_error(code as i32))
            .context("remove the owned virtual display driver"),
    }
}

fn notice(text: &str) {
    let text = wide(OsStr::new(text));
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            w!("懒猫远程 · Lazycat Remote"),
            MB_OK | MB_ICONINFORMATION,
        )
    };
}

// The v2 PC installer probes the removal-only replacement after stopping the
// old runtime. Schedule at most once per replacement directory; --version and
// all normal host permission probes stay read-only. Do not block PC removal on UAC.
pub fn removal_probe() {
    if !unsafe { lrd_vdd_owned() } {
        return;
    }
    let Ok(executable) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = executable.parent() else {
        return;
    };
    let flag = dir.join("vdd-removal-requested");
    if OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&flag)
        .is_err()
    {
        return;
    }
    if Command::new(executable)
        .arg("cleanup-virtual-display")
        .creation_flags(DETACHED_PROCESS.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_err()
    {
        let _ = std::fs::remove_file(flag);
    }
}

pub fn removal_worker() {
    if !unsafe { lrd_vdd_owned() } {
        return;
    }
    if local_console().is_err() {
        return;
    }
    if !unsafe { lrd_vdd_can_remove() } {
        notice(
            "已保留虚拟显示驱动：未确认有可用的实体屏，或虚拟屏仍在使用。\nThe virtual display driver was kept because a physical screen could not be confirmed or the virtual display is still active.",
        );
        return;
    }
    match launch_elevated("remove-owned-virtual-display") {
        Ok(Some(0)) => {}
        Ok(None) => notice(
            "未获管理员批准，已保留虚拟显示驱动。\nThe virtual display driver was kept because administrator approval was declined.",
        ),
        _ => notice(
            "无法确认驱动归属或安全卸载条件，未强制删除虚拟显示驱动。\nThe virtual display driver was not forcibly removed because ownership or safe removal could not be confirmed.",
        ),
    }
}

pub fn elevated_removal() -> Result<()> {
    remove_owned()
}
