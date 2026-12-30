//! Service-backed console consent mode. The protected host authenticates its
//! own viewer; the interactive user's processes never get an input IPC port.
use super::*;
use crate::{config::Config, install::HostSettings};
use std::{io::Read, sync::OnceLock};

pub(super) const SETTINGS: &str = "uac-host.json";
pub(super) const APPROVAL_TIMED_OUT: u32 = 34;
const SYSTEM: &str = "S-1-5-18";
#[cfg(feature = "windows-consent")]
const PRIVATE_SDDL: &str = "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)";
const AVAILABLE: bool = cfg!(feature = "windows-consent");
#[cfg(feature = "windows-consent")]
#[path = "windows_consent_relay.rs"]
mod relay;

static CONSENT_CONSOLE: OnceLock<(u32, i64)> = OnceLock::new();
#[cfg(feature = "windows-consent")]
static MANAGED: OnceLock<relay::Authority> = OnceLock::new();
#[cfg(feature = "windows-consent")]
static MANAGED_VDD: OnceLock<bool> = OnceLock::new();

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(untagged)]
enum Profile {
    #[cfg(feature = "windows-consent")]
    Managed {
        host: HostSettings,
        authority: relay::Authority,
        #[serde(default)]
        allow_embedded_vdd: bool,
    },
    Direct(HostSettings),
}

impl Profile {
    fn config(&self) -> Result<Config> {
        let settings = match self {
            #[cfg(feature = "windows-consent")]
            Self::Managed { host, .. } => host,
            Self::Direct(host) => host,
        };
        let mut config = settings
            .config()
            .map_err(|_| anyhow::anyhow!("invalid administrator confirmation host settings"))?;
        ensure!(
            config.listen.is_loopback(),
            "administrator confirmation requires a private loopback listener"
        );
        ensure!(
            config.password.len() >= 32,
            "set a separate strong password for the service-backed host"
        );
        // Only the paired relay can access the signed-in user's audio.
        // Preserve an explicit opt-out and keep private test listeners silent.
        if matches!(self, Self::Direct(_)) {
            config.audio = false;
        }
        Ok(config)
    }

    #[cfg(feature = "windows-consent")]
    fn authority(&self) -> Option<&relay::Authority> {
        match self {
            Self::Managed { authority, .. } => Some(authority),
            Self::Direct(_) => None,
        }
    }
}

#[cfg(feature = "windows-consent")]
pub fn managed_enabled() -> bool {
    MANAGED.get().is_some()
}

#[cfg(feature = "windows-consent")]
pub(in crate::platform) fn can_setup_virtual_display() -> bool {
    current_console() && MANAGED.get().is_some() && MANAGED_VDD.get() == Some(&true)
}

#[cfg(feature = "windows-consent")]
pub fn start_relay(password: String) -> (relay::Listener, tokio_util::sync::DropGuard) {
    let (incoming, listener) = tokio::sync::mpsc::channel(8);
    let stop = tokio_util::sync::CancellationToken::new();
    let authority = MANAGED
        .get()
        .cloned()
        .expect("managed profile was verified");
    let task_stop = stop.clone();
    tokio::spawn(async move {
        if authority.run(incoming, password, task_stop).await.is_err() {
            tracing::warn!("Windows administrator confirmation relay stopped");
        }
    });
    (relay::Listener(listener), stop.drop_guard())
}

// An interactive user's config may lie behind a junction, UNC path, or
// replaced file. The SYSTEM relay must only read it with that user's access.
#[cfg(feature = "windows-consent")]
pub(in crate::platform) fn install_user_settings_link() -> Result<()> {
    use windows::Win32::UI::Shell::{FOLDERID_Programs, IsUserAnAdmin};
    // Never follow the console user's Start Menu path from an elevated
    // installer or service. The shortcut is maintained by the user probe.
    let session = current_session_id()?;
    if unsafe { IsUserAnAdmin() }.as_bool()
        || active_console_session_id() != Some(session)
        || !session_details(session)?.unlocked
    {
        return Ok(());
    }
    let programs = known_folder(&FOLDERID_Programs)?;
    let shortcut = programs.join("懒猫远程 - Windows 管理员确认.lnk");
    if shortcut.try_exists()? {
        return Ok(());
    }
    let executable = lock_screen::executable_dir()?.join(BINARY_FILE);
    std::thread::spawn(move || create_settings_link(&executable, &programs, &shortcut))
        .join()
        .map_err(|_| anyhow::anyhow!("Windows settings shortcut worker stopped"))?
}

#[cfg(feature = "windows-consent")]
fn create_settings_link(executable: &Path, programs: &Path, shortcut: &Path) -> Result<()> {
    use windows::Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize, IPersistFile,
        },
        UI::Shell::{IShellLinkW, ShellLink},
    };
    use windows::core::Interface;
    let temporary = programs.join(format!("lrd-settings-{:032x}.lnk", rand::random::<u128>()));
    let result = (|| -> Result<()> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                unsafe { CoUninitialize() };
            }
        }
        let _com = Apartment;
        let shell: IShellLinkW =
            unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)? };
        let path = wide(executable.as_os_str());
        let staged = wide(temporary.as_os_str());
        unsafe {
            shell.SetPath(PCWSTR(path.as_ptr()))?;
            shell.SetArguments(windows::core::w!("windows-consent-settings"))?;
            shell.SetDescription(windows::core::w!("选择是否允许远程操作 Windows 管理员确认"))?;
            shell
                .cast::<IPersistFile>()?
                .Save(PCWSTR(staged.as_ptr()), true)?;
        }
        fs::rename(&temporary, shortcut)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(feature = "windows-consent")]
pub async fn show_settings() -> Result<()> {
    use windows::Win32::UI::{
        Shell::{IsUserAnAdmin, ShellExecuteW},
        WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_TOPMOST, MessageBoxW, SW_HIDE},
    };
    let title = windows::core::w!("懒猫远程 · Windows 管理员确认");
    let result = async {
        let dir = lock_screen::executable_dir()?;
        let executable = dir.join(BINARY_FILE);
        ensure!(
            std::env::current_exe()? == executable,
            "请从 Windows 开始菜单打开此设置。"
        );
        let sid = lock_screen::session_account_sid(current_session_id()?)?;
        validate_root_chain(&dir)?;
        validate_managed_path(&dir, true, &sid)?;
        validate_managed_path(&executable, false, &sid)?;
        if !unsafe { IsUserAnAdmin() }.as_bool() {
            let path = wide(executable.as_os_str());
            let started = unsafe {
                ShellExecuteW(
                    None,
                    windows::core::w!("runas"),
                    PCWSTR(path.as_ptr()),
                    windows::core::w!("windows-consent-settings"),
                    PCWSTR::null(),
                    SW_HIDE,
                )
            };
            ensure!(
                started.0 as isize > 32,
                "未获得 Windows 管理员确认，设置未更改。"
            );
            return Ok(());
        }
        let enabled = managed_exists(&dir.join(SETTINGS))?;
        configure(enabled, !enabled).await
    }
    .await;
    if let Err(error) = &result {
        let text = wide(OsStr::new(&format!("无法更改设置。{error}")));
        unsafe {
            MessageBoxW(
                None,
                PCWSTR(text.as_ptr()),
                title,
                MB_ICONERROR | MB_OK | MB_TOPMOST,
            );
        }
    }
    result
}

#[cfg(feature = "windows-consent")]
fn read_console_client_config(path: &Path) -> Result<Vec<u8>> {
    as_console_user(|_| {
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(64 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    })
}

#[cfg(feature = "windows-consent")]
fn console_token() -> Result<OwnedHandle> {
    ensure!(current_console(), "approved Windows console ended");
    lock_screen::enable_console_token_access()?;
    let mut token = HANDLE::default();
    unsafe { WTSQueryUserToken(current_session_id()?, &mut token)? };
    let token = OwnedHandle::new(token);
    ensure!(current_console(), "approved Windows console changed");
    Ok(token)
}

// The token and its impersonation must stay on one synchronous worker thread.
#[cfg(feature = "windows-consent")]
fn as_console_user<T>(operation: impl FnOnce(HANDLE) -> Result<T>) -> Result<T> {
    use windows::Win32::Security::{ImpersonateLoggedOnUser, RevertToSelf};
    let token = console_token()?;
    struct Impersonation;
    impl Drop for Impersonation {
        fn drop(&mut self) {
            if unsafe { RevertToSelf() }.is_err() {
                std::process::abort();
            }
        }
    }
    unsafe { ImpersonateLoggedOnUser(token.raw())? };
    let _restricted = Impersonation;
    operation(token.raw())
}

pub(crate) fn clipboard_supported() -> bool {
    #[cfg(feature = "windows-consent")]
    if managed_enabled() {
        return true;
    }
    !enabled()
}

pub(crate) fn with_desktop_user<T>(operation: impl FnOnce() -> Result<T>) -> Result<T> {
    if !enabled() {
        return operation();
    }
    #[cfg(feature = "windows-consent")]
    if managed_enabled() {
        return as_console_user(|_| operation());
    }
    bail!("desktop user unavailable on this Windows service")
}

// The service process's environment points at the SYSTEM profile. Resolve
// the signed-in user's home from the same console token as file operations.
pub(crate) fn desktop_home() -> Result<PathBuf> {
    if !enabled() {
        return std::env::home_dir().context("home unavailable");
    }
    #[cfg(feature = "windows-consent")]
    if managed_enabled() {
        return as_console_user(|token| {
            use windows::{Win32::UI::Shell::GetUserProfileDirectoryW, core::PWSTR};
            let mut buffer = vec![0u16; 32768];
            let mut len = buffer.len() as u32;
            unsafe {
                GetUserProfileDirectoryW(token, Some(PWSTR(buffer.as_mut_ptr())), &mut len)?;
            }
            Ok(PathBuf::from(String::from_utf16(
                &buffer[..len as usize - 1],
            )?))
        });
    }
    bail!("desktop user unavailable on this Windows service")
}

// A managed host cannot use Command::spawn here: Explorer would inherit
// service privileges. Launch only Windows Explorer with the pinned user's
// token and environment, and only select the item, never open the file.
#[cfg(feature = "windows-consent")]
pub(crate) fn reveal_upload(folder: &Path, single: Option<&Path>) -> Result<()> {
    use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
    ensure!(managed_enabled(), "managed desktop required");
    let token = console_token()?;
    let mut dir = [0u16; 32768];
    let len = unsafe { GetWindowsDirectoryW(Some(&mut dir)) } as usize;
    ensure!(len > 0 && len < dir.len(), "Windows directory unavailable");
    let system = PathBuf::from(OsString::from_wide(&dir[..len]));
    let explorer = system.join("explorer.exe");
    let executable = wide(explorer.as_os_str());
    let cwd = wide(system.as_os_str());
    let mut args = vec![explorer.into_os_string()];
    if let Some(path) = single {
        args.push("/select,".into());
        args.push(path.into());
    } else {
        args.push(folder.into());
    }
    let mut command = command_line(&args);
    let mut desktop = wide(OsStr::new("winsta0\\default"));
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        lpDesktop: PWSTR(desktop.as_mut_ptr()),
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    let mut environment = ptr::null_mut();
    unsafe {
        CreateEnvironmentBlock(&mut environment, Some(token.raw()), false)?;
        let result = CreateProcessAsUserW(
            Some(token.raw()),
            PCWSTR(executable.as_ptr()),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_UNICODE_ENVIRONMENT,
            Some(environment.cast_const()),
            PCWSTR(cwd.as_ptr()),
            &startup,
            &mut info,
        );
        let _ = DestroyEnvironmentBlock(environment);
        result?;
        let _ = CloseHandle(info.hProcess);
        let _ = CloseHandle(info.hThread);
    }
    Ok(())
}

pub fn enabled() -> bool {
    CONSENT_CONSOLE.get().is_some()
}

pub(in crate::platform) fn matches_console(id: u32, logon: i64) -> bool {
    CONSENT_CONSOLE.get() == Some(&(id, logon)) && active_console_session_id() == Some(id)
}

pub(in crate::platform) fn current_console() -> bool {
    CONSENT_CONSOLE.get().is_some_and(|&(id, _)| {
        session_details(id).is_ok_and(|s| s.active && matches_console(id, s.logon_time))
    })
}

fn read_profile(path: &Path) -> Result<Profile> {
    let mut json = Vec::new();
    const LIMIT: u64 = 64 * 1024;
    open_private_service_file(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut json)?;
    ensure!(
        json.len() as u64 <= LIMIT,
        "administrator confirmation profile is too large"
    );
    serde_json::from_slice(&json)
        .map_err(|_| anyhow::anyhow!("invalid administrator confirmation profile"))
}

#[cfg(feature = "windows-consent")]
pub(super) fn managed_profile(dir: &Path) -> Result<bool> {
    Ok(read_profile(&dir.join(SETTINGS))?.authority().is_some())
}

pub(super) fn supervisor_settings(dir: &Path, owner: &str) -> Result<Option<PathBuf>> {
    let path = dir.join(SETTINGS);
    if !managed_exists(&path)? {
        return Ok(None);
    }
    ensure!(
        AVAILABLE,
        "this build does not support the Windows consent profile"
    );
    ensure!(
        current_user_sid()? == SYSTEM && current_session_id()? == 0,
        "administrator confirmation requires the Windows service"
    );
    validate_root_chain(dir)?;
    validate_managed_path(dir, true, owner)?;
    validate_managed_path(&dir.join(OWNER_FILE), false, owner)?;
    read_profile(&path)?.config()?;
    Ok(Some(path))
}

pub fn host_settings(path: &Path, stop_event: Option<&str>) -> Result<Config> {
    let dir = lock_screen::executable_dir()?;
    let protected = dir.join(SETTINGS);
    if path != protected {
        return HostSettings::load(path)?.config();
    }
    ensure!(
        AVAILABLE,
        "this build does not support the Windows consent profile"
    );
    let session = current_session_id()?;
    ensure!(
        session != 0
            && active_console_session_id() == Some(session)
            && current_user_sid()? == SYSTEM
            && stop_event.is_some(),
        "administrator confirmation must start through the Windows service"
    );
    let executable = dir.join(BINARY_FILE);
    ensure!(
        std::env::current_exe()? == executable,
        "untrusted Windows service executable"
    );
    validate_root_chain(&dir)?;
    validate_root_chain(
        executable
            .parent()
            .context("missing Windows service directory")?,
    )?;
    let owner = fs::read_to_string(dir.join(OWNER_FILE))?;
    validate_managed_path(&dir, true, &owner)?;
    validate_managed_path(&dir.join(OWNER_FILE), false, &owner)?;
    validate_managed_path(&executable, false, &owner)?;
    ensure!(
        console_user_sid(session)? == owner,
        "Windows service is for a different console user"
    );
    let logon = session_details(session)?.logon_time;
    ensure!(logon > 0, "no active Windows user logon");
    let profile = read_profile(path)?;
    let config = profile.config()?;
    #[cfg(feature = "windows-consent")]
    if let Profile::Managed {
        authority,
        allow_embedded_vdd,
        ..
    } = &profile
    {
        MANAGED
            .set(authority.clone())
            .map_err(|_| anyhow::anyhow!("administrator confirmation relay already configured"))?;
        MANAGED_VDD
            .set(*allow_embedded_vdd)
            .map_err(|_| anyhow::anyhow!("driver setup scope already configured"))?;
    }
    CONSENT_CONSOLE
        .set((session, logon))
        .map_err(|_| anyhow::anyhow!("administrator confirmation already configured"))?;
    Ok(config)
}

/// Local, explicit option on an already installed Windows service. Nothing in
/// a remote viewer or a normal user agent can enable this profile.
#[cfg(feature = "windows-consent")]
pub async fn configure(disable: bool, managed: bool) -> Result<()> {
    configure_mode(disable, managed, false).await.map(|_| ())
}

#[cfg(feature = "windows-consent")]
pub async fn configure_first_access() -> Result<bool> {
    configure_mode(false, true, false).await
}

#[cfg(feature = "windows-consent")]
pub async fn configure_driver_access(owner: &str, session: u32, logon: i64) -> Result<bool> {
    ensure!(
        lock_screen::setup_logon(session, owner)? == logon,
        "Windows login changed"
    );
    configure_mode(false, true, true).await
}

#[cfg(feature = "windows-consent")]
async fn configure_mode(disable: bool, managed: bool, driver_only: bool) -> Result<bool> {
    use windows::Win32::{
        Storage::FileSystem::{DELETE, FILE_FLAG_DELETE_ON_CLOSE},
        UI::WindowsAndMessaging::{
            IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_TOPMOST, MB_YESNO, MessageBoxW,
        },
    };
    let session = current_session_id()?;
    ensure!(
        unsafe { windows::Win32::UI::Shell::IsUserAnAdmin() }.as_bool()
            && session != 0
            && active_console_session_id() == Some(session)
            && console_session_ready(session)?,
        "open these settings as an administrator on the signed-in Windows PC"
    );
    let dir = lock_screen::executable_dir()?;
    let executable = dir.join(BINARY_FILE);
    validate_root_chain(&dir)?;
    validate_root_chain(
        executable
            .parent()
            .context("missing Windows service directory")?,
    )?;
    let grant = dir.join(OWNER_FILE);
    let owner = lock_screen::session_account_sid(session)?;
    validate_managed_path(&dir, true, &owner)?;
    validate_managed_path(&grant, false, &owner)?;
    ensure!(
        fs::read_to_string(&grant)? == owner,
        "the installed service is for a different Windows user"
    );
    validate_managed_path(&executable, false, &owner)?;
    let _settings_lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .access_mode(FILE_GENERIC_WRITE.0 | DELETE.0)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(dir.join("install.lock"))
        .context("Windows remote desktop maintenance is already running")?;
    let manager = service_manager(ServiceManagerAccess::CONNECT)?;
    let service = manager.open_service(
        lock_screen::NAME,
        ServiceAccess::QUERY_STATUS
            | ServiceAccess::QUERY_CONFIG
            | ServiceAccess::START
            | ServiceAccess::STOP,
    )?;
    let info = lock_screen::verified_service_config(&service, &executable)?;
    ensure!(
        info.start_type != ServiceStartType::Disabled,
        "Windows has disabled the remote desktop service"
    );
    let path = dir.join(SETTINGS);
    let existed = managed_exists(&path)?;
    if existed {
        validate_private_service_file(&path)?;
    }
    if disable && !existed {
        return Ok(true);
    }
    let previous = existed.then(|| read_profile(&path)).transpose()?;
    let old_authority = previous.as_ref().and_then(Profile::authority);
    ensure!(
        !driver_only || old_authority.is_some(),
        "driver setup requires existing managed access"
    );
    // A local opt-out remains effective if the microserver is offline.
    // Remember the old enrollment only to reconcile it on an explicit opt-in;
    // the Windows supervisor never opens this file to launch a host.
    let revoked = dir.join("uac-revoked.json");
    let prior_enrollment = if managed && managed_exists(&revoked)? {
        Some(read_profile(&revoked)?)
    } else {
        None
    };
    let existing = old_authority.or_else(|| prior_enrollment.as_ref().and_then(Profile::authority));
    ensure!(
        disable || managed || old_authority.is_none(),
        "disable the managed profile before configuring a private test listener"
    );
    let authority = if managed {
        ensure!(
            current_user_sid()? == owner,
            "open these settings as the console user who signed in to Lazycat"
        );
        let client = dirs::home_dir()
            .context("could not find the active Lazycat client")?
            .join(".config/lzc-client-desktop/core.cfg");
        Some(relay::Authority::prepare(client, existing).await?)
    } else {
        None
    };
    let text = if driver_only {
        "允许懒猫远程在使用虚拟显示时安装随包签名的虚拟显示驱动？此操作保留现有远程控制授权。"
            .into()
    } else if disable {
        "关闭此电脑的远程 Windows 管理员确认？".into()
    } else if let Some(scope) = &authority {
        format!(
            "允许懒猫远程在锁屏时连接、由远程操作者确认 Windows 管理员提示，并按需安装随包签名的虚拟显示驱动？服务可在空闲时自动安装同一发布者签名的更新。\n\n仅限 {} 上取得当前控制权的连接。不改变 Windows 的安全策略。若 Windows 首次要求确认驱动发布者，请在此电脑上决定；拒绝驱动不影响其他已批准的权限。",
            scope.manager
        )
    } else {
        "允许获得独立连接密码的操作者查看和操作此电脑上的 Windows 管理员确认？此设置不改变 Windows 的提权策略。".into()
    };
    let text = wide(OsStr::new(&text));
    let logon = session_details(session)?.logon_time;
    // This is a dedicated elevated setup process, not the desktop server.
    // An unanswered application prompt must exit before changing the profile
    // or service, so it cannot keep a retired executable mapped indefinitely.
    let (dismissed, waiting) = std::sync::mpsc::channel();
    let timeout = std::thread::Builder::new()
        .name("windows-approval-deadline".into())
        .spawn(move || {
            if waiting.recv_timeout(Duration::from_secs(60))
                == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            {
                std::process::exit(APPROVAL_TIMED_OUT as i32);
            }
        })?;
    let choice = unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            windows::core::w!("懒猫远程 · Windows 管理员确认"),
            MB_ICONWARNING | MB_YESNO | MB_DEFBUTTON2 | MB_TOPMOST,
        )
    };
    let _ = dismissed.send(());
    timeout
        .join()
        .map_err(|_| anyhow::anyhow!("Windows approval deadline stopped"))?;
    if choice != IDYES {
        return Ok(false);
    }
    ensure!(
        active_console_session_id() == Some(session)
            && lock_screen::session_account_sid(session)? == owner
            && session_details(session)
                .is_ok_and(|s| s.active && s.unlocked && s.logon_time == logon),
        "Windows logon changed during approval"
    );
    // Finish Windows' publisher decision before publishing the driver scope
    // or switching the viewer to the protected host. An open viewer can
    // reconnect on its own and start headless preparation as soon as that
    // host is reachable.
    let mut driver_prepared = false;
    if authority.is_some() {
        match crate::platform::windows_vdd::prepare_during_first_approval() {
            Ok(()) => driver_prepared = true,
            Err(error) => {
                lock_screen::event_warning(
                    windows::core::w!("LightOSRemoteDesktop"),
                    "Prepare signed virtual display driver",
                    &error,
                );
                tracing::warn!(%error, "Windows driver preparation was not completed");
            }
        }
        ensure!(
            active_console_session_id() == Some(session)
                && session_details(session)
                    .is_ok_and(|s| s.active && s.unlocked && s.logon_time == logon),
            "Windows logon changed during driver approval"
        );
    }
    ensure!(
        !driver_only || driver_prepared,
        "virtual display driver not prepared"
    );
    let settings = if driver_only {
        let Some(Profile::Managed {
            host, authority, ..
        }) = previous.as_ref()
        else {
            bail!("managed access unavailable");
        };
        Some(Profile::Managed {
            host: HostSettings {
                arguments: host.arguments.clone(),
            },
            authority: authority.clone(),
            allow_embedded_vdd: true,
        })
    } else if disable {
        None
    } else if let Some(scope) = authority.as_ref() {
        let host = HostSettings {
            arguments: vec![
                "--listen".into(),
                "127.0.0.1".into(),
                "--password".into(),
                format!(
                    "{:032x}{:032x}",
                    rand::random::<u128>(),
                    rand::random::<u128>()
                ),
            ],
        };
        Some(Profile::Managed {
            host,
            authority: scope.clone(),
            allow_embedded_vdd: driver_prepared,
        })
    } else {
        Some(Profile::Direct(HostSettings::from_environment()?))
    };
    if let Some(settings) = &settings {
        settings.config()?;
    }
    let nonce = rand::random::<u128>();
    let staged = dir.join(format!("uac-{nonce:032x}.new"));
    let backup = dir.join(format!("uac-{nonce:032x}.old"));
    if let Some(settings) = settings {
        write_staging_file(
            &staged,
            PRIVATE_SDDL,
            |out| {
                serde_json::to_writer(out, &settings)?;
                Ok(())
            },
            validate_private_service_file,
        )
        .context("write administrator confirmation profile")?;
    }
    if !driver_only
        && let Some(scope) = &authority
        && let Err(error) = scope.enrollment(true, false).await
    {
        let _ = fs::remove_file(&staged);
        return Err(error);
    }
    let previously_running = service.query_status()?.current_state != ServiceState::Stopped;
    let mut moved = false;
    let mut replaced = false;
    let result = (|| -> Result<()> {
        stop_service(&service)?;
        if existed {
            fs::rename(&path, &backup)?;
            moved = true;
        }
        if !disable {
            fs::rename(&staged, &path)?;
            replaced = true;
            read_profile(&path)?.config()?;
        }
        service.start(&[] as &[&OsStr])?;
        let deadline = Instant::now() + STOP_WAIT;
        loop {
            let status = service.query_status()?;
            match status.current_state {
                ServiceState::Running => return Ok(()),
                ServiceState::StartPending if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(100))
                }
                _ => bail!(
                    "Windows did not start the remote desktop service: {:?}, {:?}",
                    status.current_state,
                    status.exit_code
                ),
            }
        }
    })();
    let _ = fs::remove_file(&staged);
    if let Err(error) = result {
        if moved || replaced {
            stop_service(&service)?;
            if replaced {
                fs::remove_file(&path)?;
            }
            if moved {
                fs::rename(&backup, &path)?;
            }
        }
        if previously_running && service.query_status()?.current_state == ServiceState::Stopped {
            let _ = service.start(&[] as &[&OsStr]);
        }
        if old_authority.is_none()
            && let Some(scope) = &authority
        {
            let _ = scope.enrollment(false, false).await;
        }
        return Err(error);
    }
    if disable && let Some(scope) = old_authority {
        if scope.enrollment(false, false).await.is_err() && moved {
            fs::rename(&backup, &revoked)?;
            moved = false;
        }
    } else if managed && managed_exists(&revoked)? {
        fs::remove_file(&revoked)?;
    }
    if moved {
        fs::remove_file(&backup)?;
    }
    if driver_prepared && let Some(scope) = authority {
        scope.enrollment(true, true).await?;
    }
    Ok(true)
}
