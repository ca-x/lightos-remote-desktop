//! Only the controller already admitted to this exact physical desktop may
//! request unlock. Screen sharing still requires a separate Portal grant.
use super::{SessionLock, selected_wayland_peer};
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
pub(crate) fn available(target: &SessionTarget) -> bool {
    if !Path::new(PAM).is_file() || !Path::new("/etc/pam.d/gdm-password").is_file() {
        return false;
    }
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return false;
    };
    rt.block_on(async {
        matches!(
            timeout(Duration::from_secs(3), eligible(target)).await,
            Ok(Ok(_))
        )
    })
}
fn reserve() -> Result<()> {
    let mut attempts = ATTEMPTS.lock().unwrap_or_else(|e| e.into_inner());
    attempts.retain(|at| at.elapsed() < Duration::from_secs(60));
    ensure!(attempts.len() < 5, "unlock rate limit reached");
    attempts.push(Instant::now());
    Ok(())
}
async fn authenticate(name: &str, bytes: &[u8]) -> Result<bool> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= 512 && !bytes.iter().any(|b| matches!(b, 0 | 10 | 13)),
        "invalid password input"
    );
    reserve()?;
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
        .spawn()?;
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
    let target = tokio::task::spawn_blocking(move || {
        let target = crate::session::Session::physical_target(&config).ok()?;
        if target.wayland_socket.is_none() || !Path::new(PAM).is_file() {
            return None;
        }
        if !available(&target) {
            return None;
        }
        let report = crate::backend::probe(&target, true, None).ok()?;
        (report.selected == Some(crate::backend::BackendKind::Portal)
            && report
                .candidates
                .iter()
                .any(|c| Some(c.backend) == report.selected && c.authorized == Some(true)))
        .then_some(target)
    })
    .await?;
    let Some(target) = target else { return Ok(()) };
    let (authority, name) = eligible(&target).await?;
    for retry in 0..5 {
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
            result=timeout(Duration::from_secs(15),authenticate(&name,&data))=>result??,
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
        bail!("session stayed locked");
    }
    bail!("unlock attempts exhausted")
}
