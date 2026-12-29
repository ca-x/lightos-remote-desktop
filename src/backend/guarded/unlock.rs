//! Only the controller already admitted to this exact physical desktop may
//! request unlock. Screen sharing still requires a separate Portal grant.
use super::{SessionLock, selected_wayland_peer};
use crate::backend::{BackendKind, CapabilityError};
use anyhow::{Context, Result, bail, ensure};
use axum::extract::ws::{Message, WebSocket};
use display_control::SessionTarget;
use std::{
    path::Path,
    process::Stdio,
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::{io::AsyncWriteExt, time::timeout};

const PAM: &str = "/usr/bin/pamtester";
static ATTEMPTS: Mutex<Vec<Instant>> = Mutex::new(Vec::new());

async fn eligible(target: &SessionTarget) -> Result<(SessionLock, String)> {
    let socket = target.wayland_socket.as_deref().context("not Wayland")?;
    let (peer, _stream) = selected_wayland_peer(socket).await?;
    let exe = std::fs::read_link(format!("/proc/{peer}/exe"))?;
    ensure!(
        exe.file_name().is_some_and(|n| n == "gnome-shell"),
        "not a GNOME login"
    );
    let authority = SessionLock::discover(target)
        .await?
        .context("no matching graphical login")?;
    let session = zbus::Proxy::new(
        &authority.connection,
        "org.freedesktop.login1",
        authority.path.as_str(),
        "org.freedesktop.login1.Session",
    )
    .await?;
    let uid = unsafe { libc::geteuid() };
    let (owner, _): (u32, zbus::zvariant::OwnedObjectPath) = session.get_property("User").await?;
    let name: String = session.get_property("Name").await?;
    ensure!(
        uid != 0
            && owner == uid
            && !name.is_empty()
            && !name.starts_with('-')
            && session.get_property::<bool>("Active").await?
            && session.get_property::<String>("Class").await? == "user"
            && session.get_property::<String>("Type").await? == "wayland"
            && authority.locked().await?,
        "not an active locked user desktop"
    );
    drop(session);
    Ok((authority, name))
}
const MISSING: &str =
    "GNOME is locked. Install pamtester and check the gdm-password PAM service, or unlock locally.";
const GRANT: &str =
    "GNOME is locked. Unlock locally and authorize desktop sharing before reconnecting.";
const LIMIT: &str = "Too many unlock attempts. Wait one minute before reconnecting.";
const TIMEOUT: &str = "GNOME unlock timed out. Reconnect to try again.";
const LOGIN: &str = "No unique physical desktop was found. Sign in on the controlled computer and select the correct session.";

pub(crate) fn failure(error: Option<&anyhow::Error>) -> (&'static str, &'static str) {
    let Some(error) = error else {
        return ("unlock_timeout", TIMEOUT);
    };
    let code = error.downcast_ref::<CapabilityError>().map(|e| e.code);
    match code {
        Some("unlock_pam_missing") => ("unlock_pam_missing", MISSING),
        Some("unlock_grant_required") => ("unlock_grant_required", GRANT),
        Some("unlock_rate_limit") => ("unlock_rate_limit", LIMIT),
        Some("unlock_timeout") => ("unlock_timeout", TIMEOUT),
        Some("session_unavailable") => ("session_unavailable", LOGIN),
        Some("session_locked") => (
            "session_locked",
            "GNOME is still locked. Unlock on the controlled computer.",
        ),
        Some("unlock_auth_failed") => (
            "unlock_auth_failed",
            "Authentication failed. Check the account and password.",
        ),
        _ => (
            "unlock_failed",
            "GNOME unlock failed. Unlock locally or retry later.",
        ),
    }
}

fn prerequisites(authorized: bool) -> Result<()> {
    ensure!(
        Path::new(PAM).is_file() && Path::new("/etc/pam.d/gdm-password").is_file(),
        CapabilityError::new("unlock_pam_missing", MISSING)
    );
    ensure!(
        authorized,
        CapabilityError::new("unlock_grant_required", GRANT)
    );
    Ok(())
}

// Only diagnose PAM or consent for an eligible, already logged-in GNOME
// session. An unrelated locked compositor must keep its own diagnostics.
fn locked_gnome(target: &SessionTarget) -> Result<bool> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    Ok(rt.block_on(async {
        matches!(
            timeout(Duration::from_secs(3), eligible(target)).await,
            Ok(Ok(_))
        )
    }))
}

pub(crate) fn available(target: &SessionTarget, authorized: bool) -> Result<bool> {
    if !locked_gnome(target)? {
        return Ok(false);
    }
    prerequisites(authorized)?;
    Ok(true)
}

fn check_limit(reserve: bool) -> Result<()> {
    let mut attempts = ATTEMPTS.lock().unwrap_or_else(|e| e.into_inner());
    attempts.retain(|at| at.elapsed() < Duration::from_secs(60));
    ensure!(
        attempts.len() < 5,
        CapabilityError::new("unlock_rate_limit", LIMIT)
    );
    if reserve {
        attempts.push(Instant::now());
    }
    Ok(())
}
async fn authenticate(name: &str, bytes: &[u8]) -> Result<bool> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= 512 && !bytes.iter().any(|b| matches!(b, 0 | 10 | 13)),
        CapabilityError::new("unlock_auth_failed", "invalid password input")
    );
    check_limit(true)?;
    // Delegate both authentication and account checks to the local PAM
    // policy. No passwords in argv, environment, tracing or serialized JSON.
    let mut child = tokio::process::Command::new(PAM)
        .args(["gdm-password", name, "authenticate", "acct_mgmt"])
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| CapabilityError::new("unlock_pam_missing", MISSING))?;
    let mut input = child.stdin.take().context("no PAM input")?;
    input.write_all(bytes).await?;
    input.write_all(b"\n").await?;
    drop(input);
    Ok(child.wait().await?.success())
}

pub(crate) async fn before_capture(
    config: std::sync::Arc<crate::config::Config>,
    socket: &mut WebSocket,
) -> Result<()> {
    let target = tokio::task::spawn_blocking(move || -> Result<_> {
        let target = crate::session::Session::physical_target(&config)
            .map_err(|_| CapabilityError::new("session_unavailable", LOGIN))?;
        if target.wayland_socket.is_none() {
            return Ok(None);
        }
        if !locked_gnome(&target)? {
            return Ok(None);
        }
        let authorized = crate::backend::probe(&target, true, None).is_ok_and(|report| {
            report.selected == Some(BackendKind::Portal)
                && report
                    .candidates
                    .iter()
                    .any(|c| Some(c.backend) == report.selected && c.authorized == Some(true))
        });
        prerequisites(authorized)?;
        Ok(Some(target))
    })
    .await??;
    let Some(target) = target else { return Ok(()) };
    let (authority, name) = eligible(&target).await?;
    for retry in 0..5 {
        check_limit(false)?;
        socket
            .send(Message::Text(
                serde_json::json!({"type":"gnome_unlock","retry":retry!=0})
                    .to_string()
                    .into(),
            ))
            .await?;
        let data = loop {
            match socket.recv().await {
                Some(Ok(Message::Binary(data))) => break data,
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                _ => bail!("unlock cancelled"),
            }
        };
        if !authority.locked().await? {
            return Ok(());
        }
        let result = tokio::select! {
            biased;
            _=socket.recv()=>bail!("controller disconnected"),
            result=timeout(Duration::from_secs(15),authenticate(&name,&data))=>
                result.map_err(|_|CapabilityError::new("unlock_timeout", TIMEOUT))??,
        };
        drop(data);
        if !result {
            continue;
        }
        let (confirmed, user) = eligible(&target).await?;
        ensure!(
            authority.path == confirmed.path && name == user,
            "login changed"
        );
        let session = zbus::Proxy::new(
            &confirmed.connection,
            "org.freedesktop.login1",
            confirmed.path.as_str(),
            "org.freedesktop.login1.Session",
        )
        .await?;
        tokio::select! {
            biased;
            _=socket.recv()=>bail!("controller disconnected"),
            result=session.call::<_,_,()>("Unlock",&())=>result?,
        }
        for _ in 0..40 {
            if !confirmed.locked().await? {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        bail!(CapabilityError::new(
            "session_locked",
            "session stayed locked"
        ));
    }
    bail!(CapabilityError::new("unlock_rate_limit", LIMIT))
}
