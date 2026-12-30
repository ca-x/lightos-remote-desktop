//! Administrator-approved access to the current user's Windows lock screen.
#[path = "windows_lock_recovery.rs"]
mod recovery;
#[cfg(feature = "windows-consent")]
#[path = "windows_service_update.rs"]
pub(in crate::platform::windows::windows_service) mod update;
#[cfg(feature = "windows-consent")]
pub use update::apply as apply_service_update;

pub(in crate::platform) use recovery::recover;
pub(super) use recovery::verified_service_config;

use super::*;
use crate::backend::{Frame, InputCommand};
use crate::platform::native::Held;
use display_control::DisplayOutput;
use enigo::{Enigo, Keyboard, Settings};
use std::{
    io::Read,
    sync::{Arc, Mutex, OnceLock},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    time::timeout,
};
use windows::Win32::{
    Foundation::ERROR_INVALID_PARAMETER,
    Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO},
    Security::{
        DuplicateTokenEx, SecurityImpersonation, SetTokenInformation, TOKEN_ALL_ACCESS,
        TOKEN_DUPLICATE, TOKEN_QUERY, TokenPrimary, TokenSessionId,
    },
    Storage::FileSystem::{
        DELETE, FILE_FLAG_DELETE_ON_CLOSE, FILE_GENERIC_READ, FILE_WRITE_DATA, OPEN_EXISTING,
        SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
    },
    System::{
        Pipes::GetNamedPipeClientSessionId,
        Power::{ES_DISPLAY_REQUIRED, SetThreadExecutionState},
        StationsAndDesktops::{
            CloseDesktop, DESKTOP_READOBJECTS, GetThreadDesktop, GetUserObjectInformationW,
            OpenInputDesktop, UOI_NAME,
        },
        Threading::{
            GetCurrentProcess, GetCurrentThreadId, GetExitCodeProcess, OpenProcess,
            OpenProcessToken, PROCESS_SYNCHRONIZE,
        },
    },
    UI::{
        Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_HIDE,
    },
};
use windows_capture::{
    dxgi_duplication_api::{DxgiDuplicationApi, DxgiDuplicationFormat, Error as DuplicationError},
    monitor::Monitor,
};

pub(super) const NAME: &str = "LightOSRemoteDesktopLockScreen";
const SERVICE_COMMAND: &str = "lock-screen-service";
const MAX_INPUT: usize = 96 * 1024;
const MAX_FRAME: usize = 64 * 1024 * 1024;
const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(2);
const SYSTEM: &str = "S-1-5-18";
const SECURITY_OPTIONS: u32 = 128;

// Only an explicit Services or Both policy permits the installed service.
// Never write policy, request elevation or synthesize a key sequence.
fn service_sas_allowed() -> bool {
    use windows::Win32::System::Registry::{
        HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
    };
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            windows::core::w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Policies\\System"),
            windows::core::w!("SoftwareSASGeneration"),
            RRF_RT_REG_DWORD | RRF_SUBKEY_WOW6464KEY,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    result.is_ok() && size == 4 && matches!(value, 1 | 3)
}

pub(crate) fn request_security_options(current: impl Fn() -> bool) -> &'static str {
    use windows_service::service::UserEventCode;
    if !current() {
        return "inactive";
    }
    if !service_sas_allowed() {
        return "policy";
    }
    if !authorized() || !installed_protocol_is_compatible_with_sas() {
        return "service";
    }
    let Ok(service) = service_manager(ServiceManagerAccess::CONNECT)
        .and_then(|manager| Ok(manager.open_service(NAME, ServiceAccess::USER_DEFINED_CONTROL)?))
    else {
        return "denied";
    };
    let Ok(code) = UserEventCode::from_raw(SECURITY_OPTIONS) else {
        return "denied";
    };
    if !current_session_id().is_ok_and(|id| {
        id != 0
            && active_console_session_id() == Some(id)
            && session_details(id).is_ok_and(|s| s.active && s.unlocked && s.logon_time > 0)
    }) || !super::super::input_desktop_is_default().unwrap_or(false)
        || !current()
    {
        return "inactive";
    }
    if service.notify(code).is_ok() {
        "requested"
    } else {
        "denied"
    }
}

// The SCM checks SERVICE_USER_DEFINED_CONTROL. Recheck the pinned owner
// and live console at execution time. This is not a lock-worker input.
fn security_options_for_owner() -> Result<()> {
    let id = active_console_session_id()
        .filter(|&v| v != 0)
        .context("no console")?;
    let session = session_details(id)?;
    ensure!(
        session.active && session.unlocked && session.logon_time > 0,
        "inactive console"
    );
    let owner = console_user_sid(id)?;
    ensure!(
        installed_owner(&executable_dir()?, &owner)?,
        "owner changed"
    );
    ensure!(
        service_sas_allowed()
            && active_console_session_id() == Some(id)
            && session_details(id)
                .is_ok_and(|s| s.active && s.unlocked && s.logon_time == session.logon_time),
        "security options are not available"
    );
    // SendSAS returns no indication of whether the system displayed a UI.
    unsafe { windows::Win32::Security::Authentication::Identity::SendSAS(false) };
    Ok(())
}

pub(super) fn executable_dir() -> Result<PathBuf> {
    Ok(known_folder(&FOLDERID_ProgramFiles)?.join("LightOS Remote Desktop Lock Screen"))
}

fn installed_owner(dir: &Path, sid: &str) -> Result<bool> {
    let owner = dir.join(OWNER_FILE);
    if !managed_exists(&owner)? {
        return Ok(false);
    }
    validate_root_chain(dir)?;
    validate_managed_path(dir, true, sid)?;
    validate_managed_path(&owner, false, sid)?;
    Ok(fs::read_to_string(owner)? == sid)
}

// An already installed helper can still use its original protected owner file.
// New helpers keep it beside the executable, under the same trusted ancestors.
fn existing_service_owner(binaries: &Path, sid: &str) -> Result<bool> {
    if managed_exists(&binaries.join(OWNER_FILE))? {
        return installed_owner(binaries, sid);
    }
    let legacy = known_folder(&FOLDERID_ProgramData)?.join(NAME);
    installed_owner(&legacy, sid)
}

pub(super) fn session_account_sid(session: u32) -> Result<String> {
    use windows::Win32::{
        Security::{LookupAccountNameW, SID_NAME_USE},
        System::RemoteDesktop::{
            WTS_INFO_CLASS, WTSDomainName, WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName,
        },
    };
    fn information(session: u32, field: WTS_INFO_CLASS) -> Result<String> {
        let mut buffer = PWSTR::null();
        let mut length = 0;
        unsafe { WTSQuerySessionInformationW(None, session, field, &mut buffer, &mut length)? };
        let value = if length >= 2 && !buffer.0.is_null() {
            let chars = unsafe { std::slice::from_raw_parts(buffer.0, length as usize / 2) };
            let end = chars.iter().position(|&ch| ch == 0).unwrap_or(chars.len());
            String::from_utf16(&chars[..end]).map_err(anyhow::Error::from)
        } else {
            Ok(String::new())
        };
        unsafe { WTSFreeMemory(buffer.0.cast()) };
        value
    }
    let user = information(session, WTSUserName)?;
    let domain = information(session, WTSDomainName)?;
    ensure!(!user.is_empty(), "Windows console user is unavailable");
    let account = if domain.is_empty() {
        user
    } else {
        format!("{domain}\\{user}")
    };
    let account = wide(OsStr::new(&account));
    let mut sid = [0u32; 17];
    let mut sid_size = size_of_val(&sid) as u32;
    let mut name = [0u16; 256];
    let mut name_size = name.len() as u32;
    let mut account_type = SID_NAME_USE::default();
    let sid = PSID(sid.as_mut_ptr().cast());
    unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            PCWSTR(account.as_ptr()),
            Some(sid),
            &mut sid_size,
            Some(PWSTR(name.as_mut_ptr())),
            &mut name_size,
            &mut account_type,
        )?
    };
    sid_string(sid)
}

/// Only suppress the setup prompt on a positive result for the console owner.
/// Evaluating this policy is read-only. Never apply it or attempt a logon.
pub(in crate::platform) fn current_console_has_blank_password() -> bool {
    use windows::Security::ExchangeActiveSyncProvisioning::{
        EasClientSecurityPolicy, EasMinPasswordComplexCharactersResult, EasMinPasswordLengthResult,
    };
    use windows::Win32::Foundation::EAS_E_CURRENT_USER_HAS_BLANK_PASSWORD;

    let check = || -> Result<bool> {
        let session = current_session_id()?;
        if active_console_session_id() != Some(session)
            || current_user_sid()? != session_account_sid(session)?
        {
            return Ok(false);
        }
        let evaluate = || -> windows::core::Result<bool> {
            let policy = EasClientSecurityPolicy::new()?;
            policy.SetMinPasswordLength(1)?;
            policy.SetMinPasswordComplexCharacters(1)?;
            let compliance = policy.CheckCompliance()?;
            let length = compliance.MinPasswordLengthResult();
            let complexity = compliance.MinPasswordComplexCharactersResult();
            Ok(matches!(
                length,
                Ok(EasMinPasswordLengthResult::CurrentUserHasBlankPassword)
            ) || matches!(
                complexity,
                Ok(EasMinPasswordComplexCharactersResult::CurrentUserHasBlankPassword)
            ) || [length.err(), complexity.err()]
                .into_iter()
                .flatten()
                .any(|error| error.code() == EAS_E_CURRENT_USER_HAS_BLANK_PASSWORD))
        };
        Ok(match evaluate() {
            Ok(blank) => blank,
            Err(error) => error.code() == EAS_E_CURRENT_USER_HAS_BLANK_PASSWORD,
        })
    };
    check().unwrap_or(false)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::platform) enum LockState {
    NotApproved,
    Running,
    Starting,
    Stopped,
    Disabled,
    Unavailable,
    Unknown,
}

impl LockState {
    pub(in crate::platform) fn approved(self) -> bool {
        !matches!(self, Self::NotApproved | Self::Unknown)
    }

    pub(in crate::platform) fn code(self) -> &'static str {
        match self {
            Self::NotApproved => "not_approved",
            Self::Running => "running",
            Self::Starting => "starting",
            Self::Stopped => "stopped",
            Self::Disabled => "disabled",
            Self::Unavailable | Self::Unknown => "unavailable",
        }
    }
}

pub(in crate::platform) fn state() -> LockState {
    static CHECK: OnceLock<Mutex<Option<(Instant, LockState)>>> = OnceLock::new();
    let mut cached = CHECK
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if let Some((checked, status)) = *cached
        && checked.elapsed() < Duration::from_millis(500)
    {
        return status;
    }
    let status = probe_state();
    *cached = Some((Instant::now(), status));
    status
}

pub(in crate::platform) fn probe_state() -> LockState {
    let approved =
        executable_dir().and_then(|dir| existing_service_owner(&dir, &current_user_sid()?));
    match approved {
        Ok(false) => LockState::NotApproved,
        Err(_) => LockState::Unknown,
        Ok(true) => service_state().unwrap_or(LockState::Unavailable),
    }
}

fn service_state() -> Result<LockState> {
    let manager = service_manager(ServiceManagerAccess::CONNECT)?;
    let service = match manager.open_service(NAME, ServiceAccess::QUERY_STATUS) {
        Ok(service) => service,
        Err(windows_service::Error::Winapi(error))
            if error.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST.0 as i32) =>
        {
            return Ok(LockState::Stopped);
        }
        Err(error) => return Err(error.into()),
    };
    Ok(match service.query_status()?.current_state {
        ServiceState::Running => LockState::Running,
        ServiceState::StartPending | ServiceState::ContinuePending | ServiceState::StopPending => {
            LockState::Starting
        }
        ServiceState::Stopped => {
            let config = manager
                .open_service(NAME, ServiceAccess::QUERY_CONFIG)?
                .query_config()?;
            if config.start_type == ServiceStartType::Disabled {
                LockState::Disabled
            } else {
                LockState::Stopped
            }
        }
        _ => LockState::Unavailable,
    })
}

pub(in crate::platform) fn authorized() -> bool {
    if consent_mode::enabled() {
        // The same SCM service launched this pinned SYSTEM host. Its
        // separately authorized lock worker still checks session and logon.
        return consent_mode::current_console()
            && service_state().is_ok_and(|s| s == LockState::Running);
    }
    state() == LockState::Running
}

// Installation receipt for maintenance and optional security options only.
// Lock authorization must not depend on it. Keep it stable across
// desktop-only updates and invalidate it if the helper binary changes.
const RECEIPT: &str = "lock-screen.protocol";
#[cfg(not(feature = "windows-consent"))]
const INSTALL_PROTOCOL: u8 = 7;
// Service revisions are independent of PC and viewer releases. v18 added
// console-user clipboard access. v19 changed only the embedded fallback UI.
// v20 supports signed maintenance. v21 adds console-user file transfers.
// v22 adds console-user audio on the managed relay.
#[cfg(feature = "windows-consent")]
const INSTALL_PROTOCOL: u8 = include!("../../config/windows-service-revision");
// Offer maintenance for services missing desktop capabilities. Older
// services keep their authorization and relay until the update succeeds.
#[cfg(feature = "windows-consent")]
const MAINTENANCE_BELOW: u8 = 22;
#[cfg(not(feature = "windows-consent"))]
const MAINTENANCE_BELOW: u8 = INSTALL_PROTOCOL;

fn receipt(dir: &Path, sid: &str, protocol: u8) -> Result<String> {
    let exe = dir.join(BINARY_FILE);
    validate_managed_path(&exe, false, sid)?;
    let meta = fs::metadata(exe)?;
    Ok(format!(
        "{protocol} {} {}",
        meta.file_size(),
        meta.last_write_time()
    ))
}

fn installed_protocol(dir: &Path, sid: &str) -> Result<Option<u8>> {
    let path = dir.join(RECEIPT);
    if !managed_exists(&path)? {
        return Ok(None);
    }
    validate_managed_path(&path, false, sid)?;
    let mut installed = String::new();
    fs::File::open(path)?
        .take(128)
        .read_to_string(&mut installed)?;
    let Some(protocol) = installed
        .split_once(' ')
        .and_then(|(version, _)| version.parse::<u8>().ok())
    else {
        return Ok(None);
    };
    Ok((installed == receipt(dir, sid, protocol)?).then_some(protocol))
}

#[cfg(feature = "windows-consent")]
pub(in crate::platform) fn supports_consent_settings() -> bool {
    matches!(
        executable_dir().and_then(|dir| installed_protocol(&dir, &current_user_sid()?)),
        Ok(Some(8..=INSTALL_PROTOCOL))
    )
}

fn installed_protocol_is_compatible_with_sas() -> bool {
    // Recovery support was added in v4; the old v3 SAS helper still works.
    matches!(
        executable_dir().and_then(|dir| installed_protocol(&dir, &current_user_sid()?)),
        Ok(Some(3..=INSTALL_PROTOCOL))
    )
}

pub(in crate::platform) fn update_available() -> bool {
    let check = || -> Result<bool> {
        let dir = executable_dir()?;
        let sid = current_user_sid()?;
        Ok(existing_service_owner(&dir, &sid)?
            && installed_protocol(&dir, &sid)?.is_none_or(|v| v < MAINTENANCE_BELOW))
    };
    check().unwrap_or(false)
}

fn record_install(dir: &Path, sid: &str, revision: u8) -> Result<()> {
    let data = receipt(dir, sid, revision)?;
    let staged = dir.join(format!("protocol-{:032x}.tmp", rand::random::<u128>()));
    write_secure_staging_file(&staged, &settings_sddl(sid, false), sid, |file| {
        file.write_all(data.as_bytes())?;
        Ok(())
    })?;
    let result = replace(&staged, &dir.join(RECEIPT), sid);
    if result.is_err() {
        let _ = fs::remove_file(staged);
    }
    result
}

// Only the user's own unlocked, interactive logon may approve maintenance.
// The lock worker and security options remain bound to the physical console.
pub(super) fn setup_logon(id: u32, owner: &str) -> Result<i64> {
    use windows::Win32::System::RemoteDesktop::{
        WTS_PROTOCOL_TYPE_RDP, WTSClientProtocolType, WTSFreeMemory, WTSQuerySessionInformationW,
    };
    ensure!(
        id != 0 && current_session_id()? == id,
        "invalid Windows setup session"
    );
    let details = session_details(id)?;
    ensure!(
        details.active && details.unlocked && details.logon_time > 0,
        "Windows desktop is locked or inactive"
    );
    if active_console_session_id() != Some(id) {
        let mut protocol = PWSTR::null();
        let mut bytes = 0;
        unsafe {
            WTSQuerySessionInformationW(None, id, WTSClientProtocolType, &mut protocol, &mut bytes)?
        };
        let rdp = !protocol.is_null()
            && bytes as usize >= size_of::<u16>()
            && u32::from(unsafe { *protocol.0 }) == WTS_PROTOCOL_TYPE_RDP;
        unsafe { WTSFreeMemory(protocol.0.cast()) };
        ensure!(rdp, "not an interactive Windows desktop");
    }
    ensure!(
        session_account_sid(id)? == owner,
        "Windows login owner changed"
    );
    Ok(details.logon_time)
}

pub(in crate::platform) fn setup_session_available() -> bool {
    current_session_id()
        .and_then(|session| setup_logon(session, &current_user_sid()?))
        .is_ok()
}

fn legacy_setup_result(session: u32, logon: i64, owner: &str) -> Option<&'static str> {
    use windows::Win32::System::RemoteDesktop::WTSSendMessageW;
    use windows::Win32::UI::WindowsAndMessaging::{
        IDNO, IDTIMEOUT, IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_SETFOREGROUND, MB_TOPMOST,
        MB_YESNO, MESSAGEBOX_RESULT, MessageBoxW,
    };
    let title = windows::core::w!("懒猫远程");
    let message = windows::core::w!(
        "是否允许这台 Windows 电脑在锁屏时继续接受远程连接？Windows 可能要求管理员确认。"
    );
    let style = MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2;
    let mut choice = MESSAGEBOX_RESULT::default();
    let sent = unsafe {
        WTSSendMessageW(
            None,
            session,
            title,
            (title.len() * 2) as u32,
            message,
            (message.len() * 2) as u32,
            style,
            60,
            &mut choice,
            true,
        )
    };
    if sent.is_err() {
        if setup_logon(session, owner).ok() != Some(logon)
            || !super::super::session_active().unwrap_or(false)
        {
            return Some("session_changed");
        }
        choice =
            unsafe { MessageBoxW(None, message, title, style | MB_SETFOREGROUND | MB_TOPMOST) };
    }
    match choice {
        IDYES => None,
        IDNO => Some("declined"),
        IDTIMEOUT => Some("timed_out"),
        _ => Some("prompt_failed"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::platform) enum Setup {
    Local,
    Access,
    Refresh,
    Driver,
}

pub(in crate::platform) fn request_setup(kind: Setup) -> Result<&'static str> {
    let state = probe_state();
    let unified = matches!(kind, Setup::Access | Setup::Driver);
    let updating = state == LockState::Running && update_available();
    if (kind == Setup::Refresh && !updating)
        || (kind == Setup::Driver && state != LockState::Running)
    {
        return Ok("no_action");
    }
    let repairing = state == LockState::Stopped;
    if !unified
        && repairing
        && let Ok(result) = recovery::recover()
    {
        return Ok(result);
    }
    if !(unified || updating || repairing || state == LockState::NotApproved) {
        return Ok(if state == LockState::Running {
            "authorized"
        } else {
            "service_not_ready"
        });
    }
    let session = current_session_id()?;
    let owner = current_user_sid()?;
    let Ok(logon) = setup_logon(session, &owner) else {
        return Ok("console_required");
    };
    if !unified
        && !updating
        && let Some(result) = legacy_setup_result(session, logon, &owner)
    {
        return Ok(result);
    }
    if setup_logon(session, &owner).ok() != Some(logon)
        || !super::super::session_active().unwrap_or(false)
    {
        return Ok("session_changed");
    }
    let source = std::env::current_exe()?;
    let file = wide(source.as_os_str());
    let operation = wide(OsStr::new("runas"));
    let mut args = vec![
        "install-lock-screen-service".into(),
        owner.into(),
        session.to_string().into(),
        logon.to_string().into(),
    ];
    if kind == Setup::Driver {
        args[0] = "windows-driver-access".into();
    } else if unified {
        args.push("--authorize-managed-access".into());
    }
    let command = command_line(&args);
    let mut launch = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(operation.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(command.as_ptr()),
        // Only the installer console. Consent and the system UAC dialog
        // are owned by Windows and still require the user's decision.
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if let Err(error) = unsafe { ShellExecuteExW(&mut launch) } {
        if error.code()
            == windows::core::HRESULT::from_win32(windows::Win32::Foundation::ERROR_CANCELLED.0)
        {
            return Ok("declined");
        }
        return Err(error).context("request Windows administrator approval");
    }
    ensure!(
        !launch.hProcess.is_invalid(),
        "Windows did not return the installer process"
    );
    let installer = OwnedHandle::new(launch.hProcess);
    match unsafe { WaitForSingleObject(installer.raw(), if unified { 90_000 } else { 30_000 }) } {
        WAIT_OBJECT_0 => {}
        WAIT_TIMEOUT => return Ok("submitted"),
        _ => bail!("could not wait for the Windows lock-screen installer"),
    }
    let mut exit_code = 0;
    unsafe { GetExitCodeProcess(installer.raw(), &mut exit_code)? };
    if unified && exit_code == 33 {
        return Ok("declined");
    }
    if unified && exit_code == consent_mode::APPROVAL_TIMED_OUT {
        return Ok("timed_out");
    }
    if exit_code != 0 {
        tracing::warn!(exit_code, "Windows remote desktop permission setup failed");
        return Ok("install_failed");
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while !authorized() || update_available() {
        if Instant::now() >= deadline {
            return Ok("service_not_ready");
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok("authorized")
}

pub fn install(owner_sid: &str, session: u32, logon: i64) -> Result<()> {
    let result = install_for_session(owner_sid, session, logon);
    if let Err(error) = &result
        && unsafe { windows::Win32::UI::Shell::IsUserAnAdmin() }.as_bool()
    {
        startup_warning("Install lock screen service", error);
    }
    result
}

fn installation_lock(binaries: &Path) -> Result<fs::File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .access_mode(FILE_GENERIC_WRITE.0 | DELETE.0)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(binaries.join("install.lock"))
        .context("lock Windows lock-screen service installation")
}

fn install_for_session(owner_sid: &str, session: u32, logon: i64) -> Result<()> {
    ensure!(
        setup_logon(session, owner_sid)? == logon,
        "Windows login changed during administrator approval"
    );
    let sid = owner_sid.to_owned();
    let binaries = executable_dir()?;
    let owner = binaries.join(OWNER_FILE);
    let executable = binaries.join(BINARY_FILE);
    validate_root_chain(&binaries)?;
    let manager =
        service_manager(ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;
    let access = ServiceAccess::QUERY_CONFIG
        | ServiceAccess::QUERY_STATUS
        | ServiceAccess::START
        | ServiceAccess::STOP
        | ServiceAccess::CHANGE_CONFIG
        | ServiceAccess::DELETE
        | recovery::CHANGE_START_ACCESS;
    match manager.open_service(NAME, access) {
        Ok(service) => {
            validate_managed_path(&binaries, true, &sid)?;
            let _install_lock = installation_lock(&binaries)?;
            let info = recovery::verified_service_config(&service, &executable)?;
            ensure!(
                existing_service_owner(&binaries, &sid)?,
                "Windows lock-screen access belongs to another user"
            );
            validate_managed_path(&executable, false, &sid)?;
            ensure!(
                info.start_type != ServiceStartType::Disabled,
                "Windows lock-screen service is disabled"
            );
            configure_recovery(&service)?;
            let candidate = fs::read(std::env::current_exe()?)?;
            refresh_existing_service(&service, &binaries, &sid, &candidate, INSTALL_PROTOCOL)?;
            return recovery::grant_start(&service, &sid);
        }
        Err(windows_service::Error::Winapi(error))
            if error.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST.0 as i32) => {}
        Err(error) => return Err(error.into()),
    }
    if managed_exists(&owner)? {
        ensure!(
            installed_owner(&binaries, &sid)?,
            "Windows lock-screen access belongs to another user"
        );
    }
    prepare_directory(&binaries, &binary_sddl(&sid, true), &sid)?;
    // The executable and the pinned owner are writable only by administrators and SYSTEM.
    let suffix = rand::random::<u128>();
    let staged = binaries.join(format!("host-{suffix:032x}.exe"));
    let staged_owner = binaries.join(format!("owner-{suffix:032x}.sid"));
    let result = (|| -> Result<()> {
        write_secure_staging_file(&staged, &binary_sddl(&sid, false), &sid, |file| {
            io::copy(&mut fs::File::open(std::env::current_exe()?)?, file)?;
            Ok(())
        })?;
        write_secure_staging_file(&staged_owner, &settings_sddl(&sid, false), &sid, |file| {
            file.write_all(sid.as_bytes())?;
            Ok(())
        })?;
        replace(&staged, &executable, &sid)?;
        replace(&staged_owner, &owner, &sid)?;
        let info = ServiceInfo {
            name: NAME.into(),
            display_name: "Lazycat Remote Desktop".into(),
            service_type: ServiceType::OWN_PROCESS,
            start_type: ServiceStartType::AutoStart,
            error_control: ServiceErrorControl::Normal,
            executable_path: executable.clone(),
            launch_arguments: vec![SERVICE_COMMAND.into()],
            dependencies: vec![],
            account_name: None,
            account_password: None,
        };
        let service = manager.create_service(&info, access)?;
        if let Err(error) = configure_recovery(&service)
            .and_then(|()| recovery::grant_start(&service, &sid))
            .and_then(|()| start_lock_screen_service(&service))
        {
            let _ = stop_lock_screen_service(&service);
            let _ = service.delete();
            return Err(error);
        }
        record_install(&binaries, &sid, INSTALL_PROTOCOL)
    })();
    for path in [&staged, &staged_owner] {
        let _ = fs::remove_file(path);
    }
    result
}

fn configure_recovery(service: &Service) -> Result<()> {
    use windows_service::service::{
        ServiceAction, ServiceActionType, ServiceFailureActions, ServiceFailureResetPeriod,
    };
    let restart = |delay| ServiceAction {
        action_type: ServiceActionType::Restart,
        delay: Duration::from_secs(delay),
    };
    service.update_failure_actions(ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(600)),
        reboot_msg: Some(OsString::new()),
        command: Some(OsString::new()),
        actions: Some(vec![
            restart(2),
            restart(10),
            ServiceAction {
                action_type: ServiceActionType::None,
                delay: Duration::ZERO,
            },
        ]),
    })?;
    service.set_failure_actions_on_non_crash_failures(true)?;
    Ok(())
}

fn refresh_existing_service(
    service: &Service,
    binaries: &Path,
    sid: &str,
    candidate: &[u8],
    revision: u8,
) -> Result<()> {
    let owner = &binaries.join(OWNER_FILE);
    let executable = &binaries.join(BINARY_FILE);
    let migrate_owner = !managed_exists(owner)?;
    let previous_revision = installed_protocol(binaries, sid)?;
    ensure!(
        previous_revision.is_none_or(|old| old <= revision),
        "a newer Windows service is already installed"
    );
    let installed =
        fs::read(executable).context("read installed Windows lock-screen executable")?;
    let stale = installed != candidate;
    if !stale && !migrate_owner {
        start_lock_screen_service(service)?;
        return record_install(binaries, sid, revision);
    }

    let suffix = rand::random::<u128>();
    let staged = binaries.join(format!("host-{suffix:032x}.exe"));
    let previous = binaries.join(format!("host-{suffix:032x}.previous.exe"));
    let staged_owner = binaries.join(format!("owner-{suffix:032x}.sid"));
    let was_running = matches!(
        service.query_status()?.current_state,
        ServiceState::Running | ServiceState::StartPending
    );
    let mut stop_attempted = false;
    let mut migrated = false;
    let mut replaced = false;
    let result = (|| -> Result<()> {
        if stale {
            let sddl = binary_sddl(sid, false);
            for (path, bytes) in [(&staged, candidate), (&previous, installed.as_slice())] {
                write_secure_staging_file(path, &sddl, sid, |file| {
                    file.write_all(bytes)?;
                    Ok(())
                })?;
            }
        }
        if migrate_owner {
            // The legacy owner was validated before entering the upgrade.
            write_secure_staging_file(&staged_owner, &settings_sddl(sid, false), sid, |file| {
                file.write_all(sid.as_bytes())?;
                Ok(())
            })?;
        }
        if stale {
            stop_attempted = true;
            stop_lock_screen_service(service)?;
        }
        if migrate_owner {
            replace(&staged_owner, owner, sid).context("migrate Windows lock-screen owner")?;
            migrated = true;
        }
        if stale {
            replace(&staged, executable, sid).context("replace Windows lock-screen executable")?;
            replaced = true;
        }
        start_lock_screen_service(service)?;
        if revision > INSTALL_PROTOCOL {
            let pid = service.query_status()?.process_id;
            std::thread::sleep(Duration::from_secs(2));
            let status = service.query_status()?;
            ensure!(
                pid.is_some()
                    && status.process_id == pid
                    && status.current_state == ServiceState::Running,
                "updated Windows service stopped during startup"
            );
        }
        record_install(binaries, sid, revision)
    })();
    let rollback = (|| -> Result<()> {
        if result.is_ok() {
            return Ok(());
        }
        if replaced || (migrated && !was_running) {
            stop_lock_screen_service(service)?;
        }
        if replaced {
            replace(&previous, executable, sid)
                .context("restore Windows lock-screen executable")?;
        }
        if migrated {
            fs::remove_file(owner).context("restore legacy Windows lock-screen owner layout")?;
        }
        if stop_attempted && was_running {
            start_lock_screen_service(service)
                .context("restart previous Windows lock-screen service")?;
        }
        if replaced && let Some(previous_revision) = previous_revision {
            record_install(binaries, sid, previous_revision)?;
        }
        Ok(())
    })();
    for path in [&staged, &staged_owner] {
        let _ = fs::remove_file(path);
    }
    if let (Err(error), Err(rollback_error)) = (&result, rollback) {
        return Err(anyhow::anyhow!(
            "{error:#}; Windows lock-screen rollback failed: {rollback_error:#}"
        ));
    }
    let _ = fs::remove_file(previous);
    result
}

fn stop_lock_screen_service(service: &Service) -> Result<()> {
    let process = match service.query_status()?.process_id {
        Some(id) if id != 0 => match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, id) } {
            Ok(handle) => Some(OwnedHandle::new(handle)),
            Err(error)
                if error.code()
                    == windows::core::HRESULT::from_win32(ERROR_INVALID_PARAMETER.0) =>
            {
                None
            }
            Err(error) => return Err(error).context("open Windows lock-screen service process"),
        },
        _ => None,
    };
    stop_service(service).context("stop Windows lock-screen service")?;
    if let Some(process) = process {
        match unsafe { WaitForSingleObject(process.raw(), STOP_WAIT.as_millis() as u32) } {
            WAIT_OBJECT_0 => {}
            WAIT_FAILED => {
                return Err(windows::core::Error::from_thread())
                    .context("wait for Windows lock-screen service process");
            }
            _ => bail!("Windows lock-screen service process did not exit in time"),
        }
    }
    Ok(())
}

fn start_lock_screen_service(service: &Service) -> Result<()> {
    if service.query_status()?.current_state == ServiceState::StopPending {
        stop_service(service)?;
    }
    if service.query_status()?.current_state == ServiceState::Stopped {
        service.start(&[] as &[&OsStr])?;
    }
    let start = Instant::now();
    loop {
        let status = service.query_status()?;
        match status.current_state {
            ServiceState::Running => return Ok(()),
            ServiceState::StartPending if start.elapsed() < STOP_WAIT => {
                std::thread::sleep(Duration::from_millis(100));
            }
            state => bail!(
                "Windows lock-screen service failed to start: {state:?}, {:?}",
                status.exit_code
            ),
        }
    }
}

fn replace(source: &Path, target: &Path, owner: &str) -> Result<()> {
    use windows::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH};
    if managed_exists(target)? {
        validate_managed_path(target, false, owner)?;
    }
    let source = wide(source.as_os_str());
    let target = wide(target.as_os_str());
    unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(target.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )?
    };
    Ok(())
}

pub fn run_service() -> Result<()> {
    service_dispatcher::start(NAME, lock_screen_main)?;
    Ok(())
}

define_windows_service!(lock_screen_main, service_main);

fn service_main(_: Vec<OsString>) {
    if let Err(error) = supervise() {
        startup_warning("Run lock screen service", &error);
        tracing::error!(%error, "Windows lock-screen service stopped");
    }
}

// Service processes have no stderr console. Record only the failing step and
// OS error number, never an account, input, image or pipe payload.
fn startup_warning(step: &'static str, error: &anyhow::Error) {
    event_warning(
        windows::core::w!("LightOSRemoteDesktopLockScreen"),
        step,
        error,
    );
}

pub(in crate::platform) fn event_warning(source: PCWSTR, step: &str, error: &anyhow::Error) {
    use windows::Win32::System::EventLog::{
        DeregisterEventSource, EVENTLOG_WARNING_TYPE, RegisterEventSourceW, ReportEventW,
    };
    let code = error
        .downcast_ref::<windows::core::Error>()
        .map(|e| e.code().0)
        .or_else(|| {
            error
                .downcast_ref::<io::Error>()
                .and_then(io::Error::raw_os_error)
        })
        .or_else(|| match error.downcast_ref::<windows_service::Error>() {
            Some(windows_service::Error::Winapi(error)) => error.raw_os_error(),
            _ => None,
        });
    let message = wide(OsStr::new(&format!(
        "{step} ({:#x})",
        code.unwrap_or_default()
    )));
    unsafe {
        if let Ok(source) = RegisterEventSourceW(PCWSTR::null(), source) {
            let _ = ReportEventW(
                source,
                EVENTLOG_WARNING_TYPE,
                0,
                1001,
                None,
                0,
                Some(&[PCWSTR(message.as_ptr())]),
                None,
            );
            let _ = DeregisterEventSource(source);
        }
    }
}

fn supervise() -> Result<()> {
    let (stop_tx, stop_rx) = mpsc::channel();
    #[cfg(feature = "windows-consent")]
    let (update_tx, update_rx) = mpsc::sync_channel(1);
    let status = service_control_handler::register(NAME, move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = stop_tx.send(());
            ServiceControlHandlerResult::NoError
        }
        #[cfg(feature = "windows-consent")]
        ServiceControl::UserEvent(code) if code.to_raw() == update::STAGED => {
            let _ = update_tx.try_send(());
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::UserEvent(code) if code.to_raw() == SECURITY_OPTIONS => {
            if security_options_for_owner().is_ok() {
                ServiceControlHandlerResult::NoError
            } else {
                ServiceControlHandlerResult::Other(
                    windows::Win32::Foundation::ERROR_ACCESS_DENIED.0,
                )
            }
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })?;
    status.set_service_status(service_status(
        ServiceState::StartPending,
        ServiceControlAccept::empty(),
        1,
        ServiceExitCode::Win32(0),
    ))?;
    let result = (|| -> Result<()> {
        ensure!(
            current_user_sid()? == SYSTEM && current_session_id()? == 0,
            "Windows lock-screen supervisor requires the service account"
        );
        enable_console_token_access()?;
        let dir = executable_dir()?;
        validate_root_chain(&dir)?;
        let owner = fs::read_to_string(dir.join(OWNER_FILE))?;
        ensure!(
            owner.starts_with("S-1-") && owner.len() < 256 && installed_owner(&dir, &owner)?,
            "Windows lock-screen user is not authorized"
        );
        status.set_service_status(service_status(
            ServiceState::Running,
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
            0,
            ServiceExitCode::Win32(0),
        ))?;
        let profile = consent_mode::supervisor_settings(&dir, &owner).unwrap_or_else(|error| {
            startup_warning("Read remote administrator confirmation settings", &error);
            None
        });
        let mut host = None::<SessionChild>;
        let mut host_retry_at = Instant::now();
        let mut child = None::<LockChild>;
        let mut report_after = Instant::now();
        let mut retry_at = Instant::now();
        while matches!(
            stop_rx.recv_timeout(Duration::from_millis(250)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            if let Some(profile) = &profile {
                let active = active_console_session_id();
                if host.as_ref().is_some_and(|child| {
                    active != Some(child.session)
                        || !session_details(child.session)
                            .is_ok_and(|s| s.active && s.logon_time == child.logon_time)
                        || !console_user_sid(child.session).is_ok_and(|sid| sid == owner)
                        || unsafe { WaitForSingleObject(child.process.raw(), 0) } != WAIT_TIMEOUT
                }) {
                    if let Some(mut child) = host.take() {
                        child.stop();
                    }
                }
                if host.is_none()
                    && Instant::now() >= host_retry_at
                    && let Some(id) =
                        active.filter(|id| console_session_ready(*id).unwrap_or(false))
                {
                    match SessionChild::launch(id, &owner, profile, true) {
                        Ok(child) => host = Some(child),
                        Err(error) => {
                            startup_warning("Start remote administrator confirmation host", &error)
                        }
                    }
                    host_retry_at = Instant::now() + Duration::from_secs(10);
                }
            }
            #[cfg(feature = "windows-consent")]
            if update_rx.try_recv().is_ok()
                && let Some(child) = &host
                && let Err(error) = update::launch(&dir, &owner, child.session, child.logon_time)
            {
                startup_warning("Start Windows service maintenance", &error);
            }
            let locked = active_console_session_id().and_then(|id| {
                let session = session_details(id).ok()?;
                (session.active
                    && session.locked
                    && session.logon_time > 0
                    && console_user_sid(id).is_ok_and(|sid| sid == owner))
                .then_some((id, session.logon_time))
            });
            if child.as_ref().is_some_and(|worker| {
                Some(worker.scope) != locked
                    || unsafe { WaitForSingleObject(worker.process.raw(), 0) } != WAIT_TIMEOUT
            }) {
                child.take();
            }
            if child.is_none()
                && Instant::now() >= retry_at
                && let Some(scope) = locked
            {
                let report = Instant::now() >= report_after;
                if report {
                    report_after = Instant::now() + Duration::from_secs(60);
                }
                match LockChild::launch(scope, &owner, report) {
                    Ok(worker) => child = Some(worker),
                    Err(error) if report => startup_warning("Start lock screen helper", &error),
                    Err(_) => {}
                }
                retry_at = Instant::now() + Duration::from_secs(2);
            }
        }
        if let Some(mut child) = host.take() {
            child.stop();
        }
        Ok(())
    })();
    status.set_service_status(service_status(
        ServiceState::Stopped,
        ServiceControlAccept::empty(),
        0,
        if result.is_ok() {
            ServiceExitCode::Win32(0)
        } else {
            ServiceExitCode::ServiceSpecific(1)
        },
    ))?;
    result
}

pub(super) fn enable_console_token_access() -> Result<()> {
    use windows::Win32::{
        Foundation::{ERROR_NOT_ALL_ASSIGNED, GetLastError, LUID},
        Security::{
            AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
            SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
        },
    };
    let mut id = LUID::default();
    unsafe { LookupPrivilegeValueW(PCWSTR::null(), windows::core::w!("SeTcbPrivilege"), &mut id)? };
    let mut handle = HANDLE::default();
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut handle,
        )?
    };
    let token = OwnedHandle::new(handle);
    let privileges = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: id,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    unsafe { AdjustTokenPrivileges(token.raw(), false, Some(&privileges), 0, None, None)? };
    ensure!(
        unsafe { GetLastError() } != ERROR_NOT_ALL_ASSIGNED,
        "the Windows lock-screen service lacks console token access"
    );
    Ok(())
}

struct LockChild {
    scope: (u32, i64),
    process: OwnedHandle,
    _job: OwnedHandle,
}

impl LockChild {
    fn launch(scope: (u32, i64), owner: &str, report: bool) -> Result<Self> {
        let (session, logon) = scope;
        let token = system_token(session)?;
        let executable = std::env::current_exe()?;
        let mut args = vec![
            executable.as_os_str().to_os_string(),
            "lock-screen-worker".into(),
            session.to_string().into(),
            logon.to_string().into(),
            owner.into(),
        ];
        if report {
            args.push("--report-startup".into());
        }
        let mut command = command_line(&args);
        let path = wide(executable.as_os_str());
        let desktop = wide(OsStr::new("winsta0\\winlogon"));
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(desktop.as_ptr().cast_mut()),
            ..Default::default()
        };
        let mut info = PROCESS_INFORMATION::default();
        let job = create_kill_on_close_job()?;
        unsafe {
            CreateProcessAsUserW(
                Some(token.raw()),
                PCWSTR(path.as_ptr()),
                Some(PWSTR(command.as_mut_ptr())),
                None,
                None,
                false,
                CREATE_SUSPENDED | CREATE_NO_WINDOW,
                None,
                PCWSTR::null(),
                &startup,
                &mut info,
            )?
        };
        let process = OwnedHandle::new(info.hProcess);
        let thread = OwnedHandle::new(info.hThread);
        if let Err(error) = unsafe { AssignProcessToJobObject(job.raw(), process.raw()) } {
            let _ = unsafe { TerminateProcess(process.raw(), 1) };
            return Err(error.into());
        }
        ensure!(
            unsafe { ResumeThread(thread.raw()) } != u32::MAX,
            "start Windows lock-screen worker"
        );
        Ok(Self {
            scope,
            process,
            _job: job,
        })
    }
}

pub(super) fn system_token(session: u32) -> Result<OwnedHandle> {
    let mut source = HANDLE::default();
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY | TOKEN_DUPLICATE,
            &mut source,
        )?
    };
    let source = OwnedHandle::new(source);
    let mut token = HANDLE::default();
    unsafe {
        DuplicateTokenEx(
            source.raw(),
            TOKEN_ALL_ACCESS,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut token,
        )?
    };
    let token = OwnedHandle::new(token);
    unsafe {
        SetTokenInformation(
            token.raw(),
            TokenSessionId,
            (&raw const session).cast(),
            size_of::<u32>() as u32,
        )?
    };
    Ok(token)
}

fn pipe_name(session: u32) -> String {
    format!(r"\\.\pipe\LightOSRemoteDesktopLockScreen-{session}")
}

/// The SCM supervisor can remain active even when its per-session worker
/// never started. Check availability without opening a client, waking the
/// monitor, or exchanging input. This is not an authorization check.
pub(in crate::platform) fn endpoint_present() -> bool {
    use windows::Win32::{
        Foundation::{ERROR_SEM_TIMEOUT, GetLastError},
        System::Pipes::WaitNamedPipeW,
    };
    let Ok(session) = current_session_id() else {
        return false;
    };
    let name = wide(OsStr::new(&pipe_name(session)));
    // The worker serves one exchange at a time. Busy is not missing.
    unsafe {
        WaitNamedPipeW(PCWSTR(name.as_ptr()), 1).as_bool() || GetLastError() == ERROR_SEM_TIMEOUT
    }
}

fn desktop_is_winlogon(handle: HANDLE) -> bool {
    let mut name = [0u16; 32];
    let result = unsafe {
        GetUserObjectInformationW(
            handle,
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            (name.len() * 2) as u32,
            None,
        )
    };
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    result.is_ok() && String::from_utf16_lossy(&name[..end]).eq_ignore_ascii_case("winlogon")
}

fn same_locked_session(session: u32, logon: i64) -> bool {
    active_console_session_id() == Some(session)
        && session_details(session)
            .is_ok_and(|info| info.active && info.locked && info.logon_time == logon)
}

fn locked_console(session: u32, logon: i64) -> bool {
    if !same_locked_session(session, logon) {
        return false;
    }
    let Ok(input) = (unsafe { OpenInputDesktop(Default::default(), false, DESKTOP_READOBJECTS) })
    else {
        return false;
    };
    let secure = desktop_is_winlogon(HANDLE(input.0));
    let _ = unsafe { CloseDesktop(input) };
    secure
}

pub async fn run_worker(session: u32, logon: i64, owner: &str, report: bool) -> Result<()> {
    // Use the process main thread and its existing I/O runtime for the entire
    // desktop lifetime. Never move the desktop, capture or input to a pool.
    let mut step = "Verify console owner";
    let result = open_worker(session, logon, owner, &mut step).await;
    if report
        && let Err(error) = &result
        && current_user_sid().is_ok_and(|sid| sid == SYSTEM)
    {
        startup_warning(step, error);
    }
    result
}

async fn open_worker(session: u32, logon: i64, owner: &str, step: &mut &'static str) -> Result<()> {
    ensure!(
        current_user_sid()? == SYSTEM
            && current_session_id()? == session
            && console_user_sid(session)? == owner
            && owner.starts_with("S-1-")
            && owner
                .chars()
                .skip(4)
                .all(|c| c.is_ascii_digit() || c == '-'),
        "Windows lock-screen worker identity is invalid"
    );
    *step = "Check login desktop";
    let desk = unsafe { GetThreadDesktop(GetCurrentThreadId()) }?;
    ensure!(
        desktop_is_winlogon(HANDLE(desk.0)),
        "Windows lock-screen worker must start on the login desktop"
    );
    // A session lock notification can precede the secure desktop becoming
    // active. Do not create the endpoint or accept any input during this gap.
    // The cover can hold the input desktop before Winlogon is ready. Accept
    // only a scoped wake during that gap, never a capture or viewer input.
    ensure!(
        same_locked_session(session, logon),
        "Windows lock session ended"
    );
    *step = "Prepare local transport";
    // The only writing clients are SYSTEM and this console user. A client gets
    // write-data, never FILE_CREATE_PIPE_INSTANCE, so it cannot impersonate the server.
    let policy =
        SecurityDescriptor::from_sddl(&format!("O:SYG:SYD:P(A;;GA;;;SY)(A;;0x12008b;;;{owner})"))?;
    let pipe = login_pipe(session, &policy, true)?;
    *step = "Initialize login desktop";
    let mut worker = LockWorker::new(session, logon, step)?;
    *step = "Serve local transport";
    worker.serve(pipe, &policy).await
}

fn login_pipe(session: u32, policy: &SecurityDescriptor, first: bool) -> Result<NamedPipeServer> {
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: policy.0.0,
        bInheritHandle: BOOL(0),
    };
    let pipe = unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(pipe_name(session), (&raw mut attributes).cast())?
    };
    Ok(pipe)
}

fn connect() -> Result<fs::File> {
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY};
    let name = wide(OsStr::new(&pipe_name(current_session_id()?)));
    let deadline = Instant::now() + Duration::from_millis(250);
    let handle = loop {
        match unsafe {
            CreateFileW(
                PCWSTR(name.as_ptr()),
                FILE_GENERIC_READ.0 | FILE_WRITE_DATA.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                None,
            )
        } {
            Ok(handle) => break handle,
            Err(error)
                if (error.code() == windows::core::HRESULT::from_win32(ERROR_PIPE_BUSY.0)
                    || error.code()
                        == windows::core::HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0))
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error.into()),
        }
    };
    let file = unsafe { fs::File::from_raw_handle(handle.0) };
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut descriptor),
        )
        .ok()?
    };
    let verified = !owner.0.is_null() && sid_string(owner).is_ok_and(|sid| sid == SYSTEM);
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    ensure!(verified, "Windows lock-screen pipe is not owned by SYSTEM");
    Ok(file)
}

pub(in crate::platform) struct Capture;

impl crate::platform::NativeCapture for Capture {
    fn next_frame(&mut self, _: Duration) -> Result<Option<Frame>> {
        let mut pipe = connect().context("open lock-screen frame stream")?;
        pipe.write_all(&[1]).context("request lock-screen frame")?;
        let mut header = [0u8; 9];
        pipe.read_exact(&mut header)
            .context("receive lock-screen frame header")?;
        if header[0] == 0 {
            pipe.write_all(&[0])?;
            return Ok(None);
        }
        ensure!(header[0] == 1, "invalid Windows lock-screen frame");
        let width = u32::from_le_bytes(header[1..5].try_into()?);
        let height = u32::from_le_bytes(header[5..9].try_into()?);
        let mut rgba = vec![0; frame_size(width, height)?];
        pipe.read_exact(&mut rgba)
            .context("receive lock-screen frame")?;
        pipe.write_all(&[0])
            .context("acknowledge lock-screen frame")?;
        Ok(Some(Frame::new(width, height, Arc::from(rgba))))
    }
}

pub(in crate::platform) fn send_input(command: &InputCommand) -> Result<()> {
    let data = serde_json::to_vec(command)?;
    ensure!(
        data.len() <= MAX_INPUT,
        "Windows lock-screen input is too large"
    );
    let mut pipe = connect()?;
    pipe.write_all(&[2])?;
    pipe.write_all(&(data.len() as u32).to_le_bytes())?;
    pipe.write_all(&data)?;
    let mut result = [0];
    pipe.read_exact(&mut result)?;
    pipe.write_all(&[0])?;
    ensure!(result[0] == 1, "Windows lock-screen input is unavailable");
    Ok(())
}

pub(in crate::platform) fn wake_display() -> Result<()> {
    let mut pipe = connect()?;
    pipe.write_all(&[3])?;
    let mut result = [0];
    pipe.read_exact(&mut result)?;
    pipe.write_all(&[0])?;
    ensure!(result[0] == 1, "could not wake the Windows lock display");
    Ok(())
}

fn frame_size(width: u32, height: u32) -> Result<usize> {
    ensure!(
        (1..=16384).contains(&width) && (1..=16384).contains(&height),
        "invalid Windows lock-screen size"
    );
    let size = width as usize * height as usize * 4;
    ensure!(size <= MAX_FRAME, "Windows lock-screen frame is too large");
    Ok(size)
}

fn try_dismiss_cover(session: u32, logon: i64) -> bool {
    use windows::Win32::{
        Foundation::GENERIC_ALL,
        System::StationsAndDesktops::{DESKTOP_ACCESS_FLAGS, SetThreadDesktop},
    };
    let expires = Instant::now() + Duration::from_millis(300);
    let (done, wait) = std::sync::mpsc::sync_channel(1);
    if std::thread::Builder::new()
        .name("windows-lock-cover".into())
        .spawn(move || {
            let valid = || Instant::now() < expires && same_locked_session(session, logon);
            let run = || -> Result<bool> {
                if !valid() {
                    return Ok(false);
                }
                let previous = unsafe { GetThreadDesktop(GetCurrentThreadId())? };
                let active = unsafe {
                    OpenInputDesktop(
                        Default::default(),
                        false,
                        DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0),
                    )?
                };
                let result = (|| -> Result<bool> {
                    unsafe {
                        SetThreadDesktop(active)?;
                    }
                    let dismissed = super::super::dismiss_lock_cover(valid);
                    unsafe {
                        SetThreadDesktop(previous)?;
                    }
                    Ok(dismissed)
                })();
                let _ = unsafe { CloseDesktop(active) };
                result
            };
            let _ = done.send(run().unwrap_or(false));
        })
        .is_err()
    {
        return false;
    }
    wait.recv_timeout(Duration::from_millis(350))
        .unwrap_or(false)
}

struct LockWorker {
    session: u32,
    logon: i64,
    capture: Option<DxgiDuplicationApi>,
    frame: Option<(u32, u32, Vec<u8>)>,
    output: DisplayOutput,
    input: Enigo,
    held: Held,
    last_input: Instant,
    last_frame_sent: Option<Instant>,
    last_cover_attempt: Option<Instant>,
}

impl LockWorker {
    fn new(session: u32, logon: i64, step: &mut &'static str) -> Result<Self> {
        *step = "Initialize desktop DPI";
        super::super::process_dpi_ready()?;
        *step = "Read primary monitor";
        let monitor = Monitor::primary()?;
        let mut rect = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe { GetMonitorInfoW(HMONITOR(monitor.as_raw_hmonitor()), &mut rect).ok()? };
        let output = DisplayOutput {
            name: monitor.device_name()?,
            description: "Windows lock screen".into(),
            width: u32::try_from(rect.rcMonitor.right - rect.rcMonitor.left)?,
            height: u32::try_from(rect.rcMonitor.bottom - rect.rcMonitor.top)?,
            x: rect.rcMonitor.left,
            y: rect.rcMonitor.top,
            scale: 1.0,
        };
        ensure!(output.width > 0 && output.height > 0, "empty login monitor");
        *step = "Initialize desktop input";
        let input = Enigo::new(&Settings {
            open_prompt_to_get_permissions: false,
            ..Default::default()
        })?;
        Ok(Self {
            session,
            logon,
            capture: None,
            frame: None,
            output,
            input,
            held: Held::default(),
            last_input: Instant::now(),
            last_frame_sent: None,
            last_cover_attempt: None,
        })
    }

    async fn serve(
        &mut self,
        mut pipe: NamedPipeServer,
        policy: &SecurityDescriptor,
    ) -> Result<()> {
        while same_locked_session(self.session, self.logon) {
            if self.last_input.elapsed() >= EXCHANGE_TIMEOUT {
                self.held.release(&mut self.input)?;
            }
            match timeout(Duration::from_millis(100), pipe.connect()).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => return Err(error.into()),
                Err(_) => continue,
            }
            // Every exchange needs a separate async reader. Disconnecting and
            // reconnecting the same handle can deliver the previous client's
            // pending read completion (EOF or stale bytes) to the next one.
            // Keep the original instance open until the next is created with
            // the same owner-only policy. Process clients strictly in order.
            let next = login_pipe(self.session, policy, false)?;
            let mut client_session = u32::MAX;
            if unsafe {
                GetNamedPipeClientSessionId(HANDLE(pipe.as_raw_handle()), &mut client_session)
            }
            .is_ok()
                && client_session == self.session
            {
                let _ = timeout(EXCHANGE_TIMEOUT, self.exchange(&mut pipe)).await;
            }
            let _ = pipe.disconnect();
            pipe = next;
        }
        Ok(())
    }

    fn wake(&mut self) -> bool {
        if !same_locked_session(self.session, self.logon) {
            return false;
        }
        let awake = unsafe { SetThreadExecutionState(ES_DISPLAY_REQUIRED) }.0 != 0;
        // Windows can show the cover again after the sign-in screen idles.
        // When a viewer is still waiting for pixels, check it again rather
        // than holding the now-unusable sign-in frame for the whole lock.
        if awake
            && self
                .last_cover_attempt
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(2))
        {
            self.last_cover_attempt = Some(Instant::now());
            let _ = try_dismiss_cover(self.session, self.logon);
        }
        awake
    }

    async fn exchange(&mut self, pipe: &mut NamedPipeServer) -> Result<()> {
        let action = pipe.read_u8().await?;
        if !same_locked_session(self.session, self.logon)
            || (action != 1 && action != 3 && !locked_console(self.session, self.logon))
        {
            return Ok(());
        }
        match action {
            1 => {
                let changed = self.refresh_frame().unwrap_or(false);
                if self.frame.is_none() {
                    self.wake();
                }
                if let Some((width, height, pixels)) = self.frame.as_ref()
                    && (changed
                        || self
                            .last_frame_sent
                            .is_none_or(|time| time.elapsed() >= Duration::from_millis(500)))
                    && locked_console(self.session, self.logon)
                {
                    pipe.write_u8(1).await?;
                    pipe.write_u32_le(*width).await?;
                    pipe.write_u32_le(*height).await?;
                    pipe.write_all(pixels).await?;
                    self.last_frame_sent = Some(Instant::now());
                } else {
                    pipe.write_all(&[0; 9]).await?;
                }
            }
            2 => {
                let size = pipe.read_u32_le().await? as usize;
                ensure!(size <= MAX_INPUT, "oversized Windows lock-screen input");
                let mut data = vec![0; size];
                pipe.read_exact(&mut data).await?;
                let command: InputCommand = serde_json::from_slice(&data)?;
                data.fill(0);
                super::super::super::native::validate_command(&command)?;
                let session = self.session;
                let logon = self.logon;
                if (self.frame.is_some() || matches!(&command, InputCommand::Release))
                    && locked_console(session, logon)
                {
                    self.last_input = Instant::now();
                    if let InputCommand::Text { text } = &command {
                        ensure!(
                            text.len() <= 1024 && !text.chars().any(char::is_control),
                            "invalid Windows lock-screen text"
                        );
                        self.held.release(&mut self.input)?;
                        for character in text.chars().take_while(|_| locked_console(session, logon))
                        {
                            self.input.text(character.encode_utf8(&mut [0; 4]))?;
                        }
                    } else {
                        self.held.apply(
                            &super::super::WindowsPlatform,
                            &mut self.input,
                            &command,
                            &self.output,
                            || locked_console(session, logon),
                        )?;
                    }
                    pipe.write_u8(1).await?;
                } else {
                    pipe.write_u8(0).await?;
                }
            }
            3 => {
                pipe.write_u8(u8::from(self.wake())).await?;
            }
            _ => return Ok(()),
        }
        // DisconnectNamedPipe discards unread bytes. The client acknowledges
        // receipt before this pipe instance is made available to the next caller.
        ensure!(
            pipe.read_u8().await? == 0,
            "invalid Windows lock-screen acknowledgement"
        );
        Ok(())
    }

    fn refresh_frame(&mut self) -> Result<bool> {
        let session = self.session;
        let logon = self.logon;
        let still_locked = || locked_console(session, logon);
        if !still_locked() {
            self.capture = None;
            self.frame = None;
            return Ok(false);
        }
        if let Ok(changed) = self.refresh_dxgi_frame()
            && self
                .frame
                .as_ref()
                .is_some_and(|(_, _, pixels)| has_picture(pixels))
            && still_locked()
        {
            return Ok(changed);
        }
        // Some adapters produce an empty texture for the first locked
        // desktop after boot. Fall back only on this verified Winlogon desktop.
        self.frame = None;
        let frame = super::super::consent_capture::capture_gdi(&self.output, still_locked)?;
        if !has_picture(&frame.2) || !still_locked() {
            return Ok(false);
        }
        self.frame = Some(frame);
        Ok(true)
    }

    fn refresh_dxgi_frame(&mut self) -> Result<bool> {
        if self.capture.is_none() {
            self.capture = Some(DxgiDuplicationApi::new_options(
                Monitor::primary()?,
                &[DxgiDuplicationFormat::Bgra8],
            )?);
        }
        let capture = self
            .capture
            .as_mut()
            .context("Windows lock-screen capture is missing")?;
        let result = (|| -> Result<bool> {
            let mut frame = match capture.acquire_next_frame(30) {
                Ok(frame) => frame,
                Err(DuplicationError::Timeout) => return Ok(false),
                Err(error) => return Err(error.into()),
            };
            let buffer = frame.buffer()?;
            let width = buffer.width();
            let height = buffer.height();
            let size = frame_size(width, height)?;
            ensure!(
                buffer.format() == DxgiDuplicationFormat::Bgra8,
                "unexpected Windows lock-screen pixel format"
            );
            let mut padded = Vec::new();
            let source = buffer.as_nopadding_buffer(&mut padded);
            ensure!(
                source.len() == size,
                "unexpected Windows lock-screen frame size"
            );
            let mut pixels = source.to_vec();
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
                pixel[3] = 255;
            }
            self.frame = Some((width, height, pixels));
            Ok(true)
        })();
        if result.is_err() {
            self.capture = None;
            self.frame = None;
        }
        result
    }
}

fn has_picture(rgba: &[u8]) -> bool {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .any(|[r, g, b, _]| *r | *g | *b != 0)
}
