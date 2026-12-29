//! Only the installed supervisor can apply a newer, publisher-signed service.
//! Neither the PC agent nor the microserver is a source of executable trust.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::signature::{ED25519, UnparsedPublicKey};
use sha2::{Digest, Sha256};
use windows_service::service::UserEventCode;

pub(in crate::platform::windows::windows_service) const REVISION: u8 = INSTALL_PROTOCOL;
pub(in crate::platform::windows::windows_service) const LIMIT: usize = (64 << 20) + 65;
pub(super) const STAGED: u32 = 129;
const PENDING: &str = "service.update";
const RUNNER: &str = "service-maintenance.exe";
const PIN: &str = match option_env!("LIGHTOS_WINDOWS_UPDATE_PIN") {
    Some(pin) => pin,
    None => "",
};
const PRIVATE: &str = "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)";

pub(in crate::platform::windows::windows_service) fn enabled() -> bool {
    !PIN.is_empty() && consent_mode::current_console() && consent_mode::managed_enabled()
}

pub(in crate::platform::windows::windows_service) fn ready() -> bool {
    enabled()
        && current_session_id()
            .and_then(session_details)
            .is_ok_and(|s| s.active && s.unlocked)
}

// The revision and target are signed along with the SHA-256 of the exact
// installed bytes. The signing identity is pinned at build time, never fetched.
pub(in crate::platform::windows::windows_service) fn verify(data: &[u8]) -> Result<u8> {
    ensure!(
        data.len() <= LIMIT && data.len() > 65 && data[65..].starts_with(b"MZ"),
        "invalid service image"
    );
    let revision = data[0];
    ensure!(
        revision > INSTALL_PROTOCOL,
        "refusing an older or identical service"
    );
    let key = STANDARD.decode(PIN)?;
    ensure!(key.len() == 32, "no pinned update publisher");
    let mut message = b"lightos/windows-consent/win32-x64/v1\0".to_vec();
    message.push(revision);
    message.extend_from_slice(&Sha256::digest(&data[65..]));
    UnparsedPublicKey::new(&ED25519, key)
        .verify(&message, &data[1..65])
        .map_err(|_| anyhow::anyhow!("invalid Windows service signature"))?;
    Ok(revision)
}

pub(in crate::platform::windows::windows_service) fn stage(data: &[u8]) -> Result<()> {
    ensure!(
        enabled() && current_user_sid()? == SYSTEM,
        "no active managed console"
    );
    enable_console_token_access()?;
    let dir = executable_dir()?;
    let session = current_session_id()?;
    let owner = console_user_sid(session)?;
    ensure!(
        installed_owner(&dir, &owner)? && session_details(session)?.unlocked,
        "console changed"
    );
    let _lock = installation_lock(&dir)?;
    let pending = dir.join(PENDING);
    if managed_exists(&pending)? {
        validate_private_service_file(&pending)?;
        fs::remove_file(&pending)?;
    }
    write_staging_file(
        &pending,
        PRIVATE,
        |file| {
            file.write_all(data)?;
            Ok(())
        },
        validate_private_service_file,
    )?;
    let service = service_manager(ServiceManagerAccess::CONNECT)?
        .open_service(NAME, ServiceAccess::USER_DEFINED_CONTROL)?;
    let code =
        UserEventCode::from_raw(STAGED).map_err(|_| anyhow::anyhow!("invalid service control"))?;
    drop(_lock);
    service.notify(code)?;
    Ok(())
}

fn fresh_pending(dir: &Path) -> Result<fs::File> {
    let file = open_private_service_file(&dir.join(PENDING))?;
    let meta = file.metadata()?;
    ensure!(
        meta.len() <= LIMIT as u64 && meta.modified()?.elapsed()? < Duration::from_secs(12),
        "expired service maintenance"
    );
    Ok(file)
}

// Windows keeps a running image mapped. Use a protected copy of the current
// supervisor to perform the stop/swap/start transaction outside its child job.
// Never spawn the download or accept a path from a client.
pub(super) fn launch(dir: &Path, owner: &str, session: u32, logon: i64) -> Result<()> {
    let _lock = installation_lock(dir)?;
    fresh_pending(dir)?;
    let installed = dir.join(BINARY_FILE);
    ensure!(
        std::env::current_exe()? == installed && installed_owner(dir, owner)?,
        "unexpected service path"
    );
    validate_managed_path(&installed, false, owner)?;
    let runner = dir.join(RUNNER);
    if managed_exists(&runner)? {
        validate_private_service_file(&runner)?;
        fs::remove_file(&runner)?;
    }
    write_staging_file(
        &runner,
        PRIVATE,
        |file| {
            io::copy(&mut fs::File::open(installed)?, file)?;
            Ok(())
        },
        validate_private_service_file,
    )?;
    drop(_lock);
    std::process::Command::new(runner)
        .current_dir(dir)
        .arg("apply-service-update")
        .arg(session.to_string())
        .arg(logon.to_string())
        .spawn()?;
    Ok(())
}

pub fn apply(session: u32, logon: i64) -> Result<()> {
    let result = apply_checked(session, logon);
    if let Err(error) = &result {
        startup_warning("Apply signed Windows service update", error);
    }
    result
}

fn apply_checked(session: u32, logon: i64) -> Result<()> {
    ensure!(
        current_user_sid()? == SYSTEM && current_session_id()? == 0,
        "service account required"
    );
    enable_console_token_access()?;
    let dir = executable_dir()?;
    let owner = console_user_sid(session)?;
    ensure!(installed_owner(&dir, &owner)?, "service owner changed");
    let _lock = installation_lock(&dir)?;
    let exe = dir.join(BINARY_FILE);
    let runner = dir.join(RUNNER);
    validate_private_service_file(&runner)?;
    validate_managed_path(&exe, false, &owner)?;
    ensure!(
        std::env::current_exe()? == runner
            && installed_protocol(&dir, &owner)? == Some(INSTALL_PROTOCOL)
            && fs::read(&runner)? == fs::read(&exe)?,
        "service installation changed"
    );
    let service = service_manager(ServiceManagerAccess::CONNECT)?.open_service(
        NAME,
        ServiceAccess::QUERY_CONFIG
            | ServiceAccess::QUERY_STATUS
            | ServiceAccess::STOP
            | ServiceAccess::START,
    )?;
    ensure!(
        verified_service_config(&service, &exe)?.start_type == ServiceStartType::AutoStart
            && service.query_status()?.current_state == ServiceState::Running,
        "service is not running"
    );
    let mut data = Vec::new();
    fresh_pending(&dir)?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut data)?;
    fs::remove_file(dir.join(PENDING))?;
    let revision = verify(&data)?;
    ensure!(
        active_console_session_id() == Some(session)
            && session_details(session)
                .is_ok_and(|s| s.active && s.unlocked && s.logon_time == logon)
            && consent_mode::managed_profile(&dir)?,
        "managed console no longer active"
    );
    refresh_existing_service(&service, &dir, &owner, &data[65..], revision)
}
