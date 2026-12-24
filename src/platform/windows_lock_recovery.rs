//! Non-interactive start of an existing, administrator-approved Windows service.
//! Installation grants only SERVICE_START to the approved Windows user. It
//! doesn't delegate service edits, stop, delete, impersonation or new grants.
use super::*;
use windows::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, WIN32_ERROR},
    Security::{
        ACL,
        Authorization::{
            ConvertStringSidToSidW, EXPLICIT_ACCESS_W, GRANT_ACCESS, SetEntriesInAclW,
            TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
        },
        InitializeSecurityDescriptor, SECURITY_DESCRIPTOR, SetSecurityDescriptorDacl,
    },
    System::Services::{QueryServiceObjectSecurity, SC_HANDLE, SetServiceObjectSecurity},
};

pub(super) const CHANGE_START_ACCESS: ServiceAccess = ServiceAccess::from_bits_retain(0x0006_0000);

// Validating the protected installation happens before granting or using this
// privilege. Keep the rest of the existing Windows service ACL intact.
pub(super) fn grant_start(service: &Service, owner: &str) -> Result<()> {
    struct Local(*mut c_void);
    impl Drop for Local {
        fn drop(&mut self) {
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0)));
            }
        }
    }

    let handle = SC_HANDLE(service.raw_handle());
    let mut bytes = 0;
    let required = unsafe {
        QueryServiceObjectSecurity(handle, DACL_SECURITY_INFORMATION.0, None, 0, &mut bytes)
    };
    ensure!(
        required.is_err_and(
            |e| e.code() == windows::core::HRESULT::from_win32(ERROR_INSUFFICIENT_BUFFER.0)
        ) && bytes > 0
            && bytes <= 8192,
        "could not read Windows service security"
    );
    let mut storage = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
    let current = PSECURITY_DESCRIPTOR(storage.as_mut_ptr().cast());
    unsafe {
        QueryServiceObjectSecurity(
            handle,
            DACL_SECURITY_INFORMATION.0,
            Some(current),
            bytes,
            &mut bytes,
        )?;
    }
    let mut present = BOOL::default();
    let mut defaulted = BOOL::default();
    let mut dacl = ptr::null_mut();
    unsafe {
        GetSecurityDescriptorDacl(current, &mut present, &mut dacl, &mut defaulted)?;
    }
    ensure!(
        present.as_bool() && !dacl.is_null(),
        "Windows service must have a non-null ACL"
    );
    let owner = wide(OsStr::new(owner));
    let mut sid = PSID::default();
    unsafe {
        ConvertStringSidToSidW(PCWSTR(owner.as_ptr()), &mut sid)?;
    }
    let _sid = Local(sid.0);
    let access = EXPLICIT_ACCESS_W {
        grfAccessPermissions: ServiceAccess::START.bits(),
        grfAccessMode: GRANT_ACCESS,
        Trustee: TRUSTEE_W {
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_USER,
            ptstrName: PWSTR(sid.0.cast()),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut merged: *mut ACL = ptr::null_mut();
    let outcome: WIN32_ERROR =
        unsafe { SetEntriesInAclW(Some(&[access]), Some(dacl), &mut merged) };
    outcome.ok()?;
    let _merged = Local(merged.cast());
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let update = PSECURITY_DESCRIPTOR((&raw mut descriptor).cast());
    unsafe {
        const SECURITY_DESCRIPTOR_REVISION: u32 = 1;
        InitializeSecurityDescriptor(update, SECURITY_DESCRIPTOR_REVISION)?;
        SetSecurityDescriptorDacl(update, true, Some(merged), false)?;
        SetServiceObjectSecurity(handle, DACL_SECURITY_INFORMATION, update)?;
    }
    Ok(())
}

pub(in crate::platform) fn verified_service_config(
    service: &Service,
    executable: &Path,
) -> Result<windows_service::service::ServiceConfig> {
    let arguments = command_line(&[
        executable.as_os_str().to_owned(),
        OsString::from(SERVICE_COMMAND),
    ]);
    let info = service.query_config()?;
    ensure!(
        info.service_type == ServiceType::OWN_PROCESS
            && info.account_name.as_ref().is_some_and(|account| {
                let name = account.to_string_lossy();
                name.eq_ignore_ascii_case("LocalSystem")
                    || name.eq_ignore_ascii_case("NT AUTHORITY\\SYSTEM")
            })
            && info.executable_path.as_os_str()
                == OsString::from_wide(&arguments[..arguments.len() - 1]),
        "unexpected existing Windows lock-screen service"
    );
    Ok(info)
}

pub(in crate::platform) fn recover() -> Result<&'static str> {
    let binaries = executable_dir()?;
    let owner = current_user_sid()?;
    ensure!(
        existing_service_owner(&binaries, &owner)?,
        "lock-screen access is not approved"
    );
    let executable = binaries.join(BINARY_FILE);
    validate_managed_path(&executable, false, &owner)?;
    let manager = service_manager(ServiceManagerAccess::CONNECT)?;
    let service = manager.open_service(
        NAME,
        ServiceAccess::START | ServiceAccess::QUERY_CONFIG | ServiceAccess::QUERY_STATUS,
    )?;
    // A disabled service or one reconfigured by an administrator is not ours
    // to enable. This path never requests credentials or rewrites a service.
    ensure!(
        verified_service_config(&service, &executable)?.start_type == ServiceStartType::AutoStart,
        "Windows lock-screen access is not configured for automatic startup"
    );
    start_lock_screen_service(&service)?;
    Ok("authorized")
}
