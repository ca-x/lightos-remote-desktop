//! Track the exact physical login and let native backends reach its lock screen.
pub(crate) mod unlock;
use super::{BackendKind, DesktopBackend, Frame, InputCommand, InputGuard};
use anyhow::{Context, Result, bail, ensure};
use display_control::SessionTarget;
use futures_util::future::BoxFuture;
use std::{
    fs::File,
    io::Read,
    os::unix::{ffi::OsStringExt, fs::MetadataExt},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use zbus::zvariant::OwnedObjectPath;

#[derive(Debug)]
struct SessionLock {
    connection: zbus::Connection,
    path: OwnedObjectPath,
}
impl SessionLock {
    async fn discover(target: &SessionTarget) -> Result<Option<Self>> {
        if !std::path::Path::new("/run/dbus/system_bus_socket").exists()
            && std::env::var_os("DBUS_SYSTEM_BUS_ADDRESS").is_none()
        {
            return Ok(None);
        }
        let connection = zbus::Connection::system().await?;
        let bus = zbus::Proxy::new(
            &connection,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
        )
        .await?;
        let running: bool = bus
            .call("NameHasOwner", &("org.freedesktop.login1",))
            .await?;
        if !running {
            let activatable: Vec<String> = bus.call("ListActivatableNames", &()).await?;
            if !activatable
                .iter()
                .any(|name| name == "org.freedesktop.login1")
            {
                return Ok(None);
            }
        }
        let manager = zbus::Proxy::new(
            &connection,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )
        .await?;
        // The selected Wayland socket's peer PID is stronger evidence than a
        // user manager's inherited DISPLAY. Keep the connection open while
        // asking logind which login owns that compositor process.
        let peer = if let Some(socket) = target.wayland_socket.as_ref() {
            Some(selected_wayland_peer(socket).await?)
        } else {
            None
        };
        let peer_session: Option<OwnedObjectPath> = if let Some((pid, _)) = peer.as_ref() {
            manager.call("GetSessionByPID", &(*pid,)).await.ok()
        } else {
            None
        };
        let peer_login = peer.as_ref().and_then(|(pid, _)| {
            peer_wayland_environment(*pid)
                .ok()
                .and_then(|environment| verified_peer_login(target, environment).ok().flatten())
        });
        let wayland_login = if peer.is_some() && peer_session.is_none() {
            peer_login.clone().or_else(|| {
                exact_wayland_login(
                    target,
                    std::env::var_os("WAYLAND_DISPLAY").map(std::path::PathBuf::from),
                    std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from),
                    std::env::var("XDG_SESSION_ID").ok(),
                )
                .ok()
                .flatten()
            })
        } else {
            None
        };
        let user_manager_login =
            peer.is_some() && peer_session.is_none() && wayland_login.is_none();
        let sessions: Vec<(String, u32, String, String, OwnedObjectPath)> =
            manager.call("ListSessions", &()).await?;
        let uid = unsafe { libc::geteuid() };
        let mut matches = Vec::new();
        let mut graphical_logins = 0;
        for (id, owner, _, _, path) in sessions {
            if owner != uid
                || peer_session
                    .as_ref()
                    .is_some_and(|expected| expected != &path)
                || wayland_login
                    .as_ref()
                    .is_some_and(|expected| expected != &id)
            {
                continue;
            }
            let session = zbus::Proxy::new(
                &connection,
                "org.freedesktop.login1",
                path.as_str(),
                "org.freedesktop.login1.Session",
            )
            .await?;
            let kind: String = session.get_property("Type").await?;
            let remote: bool = session.get_property("Remote").await?;
            let state: String = session.get_property("State").await?;
            if remote || state == "closing" {
                continue;
            }
            if matches!(kind.as_str(), "wayland" | "x11") {
                graphical_logins += 1;
            }
            let matches_target = if target.wayland_socket.is_some() {
                wayland_login_kind(&kind, &id, peer_login.as_deref())
            } else if let Some(display) = &target.x11_display {
                let selected: String = session.get_property("Display").await?;
                kind == "x11" && display_number(&selected) == display_number(display)
            } else {
                false
            };
            if matches_target {
                matches.push(path);
            }
        }
        // A logind user's default display may be another session. Never use it
        // when there is more than one possible owner for this selected target.
        if matches.len() > 1 {
            bail!(
                "multiple graphical login sessions match the attached desktop; lock-state identity is ambiguous"
            );
        }
        ensure!(
            !matches.is_empty(),
            "no graphical login session matches the selected desktop"
        );
        if user_manager_login {
            ensure!(
                graphical_logins == 1,
                "selected Wayland server has no login ID and multiple graphical logins are possible"
            );
            verify_user_manager_login(
                &connection,
                &manager,
                target,
                peer.as_ref().unwrap().0,
                uid,
                &matches[0],
            )
            .await?;
        }
        Ok(matches.pop().map(|path| Self { connection, path }))
    }
    async fn locked(&self) -> Result<bool> {
        let session = zbus::Proxy::new(
            &self.connection,
            "org.freedesktop.login1",
            self.path.as_str(),
            "org.freedesktop.login1.Session",
        )
        .await?;
        Ok(session.get_property("LockedHint").await?)
    }
}

// A user-service compositor need not inherit XDG_SESSION_ID or belong to a
// login scope. Associate it only when logind names one local graphical login,
// its user service actually contains the socket peer, and that peer serves the
// sole Wayland socket in logind's private runtime. Never use the remote
// transport's virtual display or simply pick the user's default session.
async fn verify_user_manager_login(
    connection: &zbus::Connection,
    manager: &zbus::Proxy<'_>,
    target: &SessionTarget,
    pid: u32,
    uid: u32,
    session: &OwnedObjectPath,
) -> Result<()> {
    let path: OwnedObjectPath = manager.call("GetUser", &(uid,)).await?;
    let user = zbus::Proxy::new(
        connection,
        "org.freedesktop.login1",
        path.as_str(),
        "org.freedesktop.login1.User",
    )
    .await?;
    let runtime: String = user.get_property("RuntimePath").await?;
    let service: String = user.get_property("Service").await?;
    let display: (String, OwnedObjectPath) = user.get_property("Display").await?;
    ensure!(
        display.1 == *session && !display.0.is_empty(),
        "logind does not associate the selected desktop with its graphical login"
    );
    let runtime = std::path::PathBuf::from(runtime);
    ensure!(
        target.runtime == runtime
            && target
                .wayland_socket
                .as_ref()
                .and_then(|socket| socket.parent())
                == Some(runtime.as_path()),
        "selected Wayland socket is outside the logind user runtime"
    );
    let directory = std::fs::symlink_metadata(&runtime)?;
    ensure!(
        directory.is_dir()
            && !directory.file_type().is_symlink()
            && directory.uid() == uid
            && directory.mode() & 0o077 == 0,
        "logind user runtime is not private or belongs to another user"
    );
    let sockets = crate::session::wayland_sockets(&runtime, uid)?;
    ensure!(
        sockets.len() == 1 && target.wayland_socket.as_ref() == sockets.first(),
        "login has multiple Wayland servers; lock-state identity is ambiguous"
    );
    let file = File::open(format!("/proc/{pid}/cgroup"))?;
    ensure!(
        file.metadata()?.uid() == uid,
        "Wayland server identity changed during login discovery"
    );
    let mut bytes = Vec::new();
    file.take(64 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 64 * 1024 && !service.is_empty(),
        "Wayland user-service identity is unavailable"
    );
    let cgroup = std::str::from_utf8(&bytes)?;
    ensure!(
        cgroup.lines().any(|line| line
            .splitn(3, ':')
            .nth(2)
            .is_some_and(|group| group.split('/').any(|part| part == service))),
        "Wayland server is outside logind's user service"
    );
    Ok(())
}

async fn selected_wayland_peer(socket: &std::path::Path) -> Result<(u32, tokio::net::UnixStream)> {
    let stream = tokio::time::timeout(
        Duration::from_secs(1),
        tokio::net::UnixStream::connect(socket),
    )
    .await
    .context("selected Wayland peer connection timed out")??;
    let credential = stream.peer_cred()?;
    ensure!(
        credential.uid() == unsafe { libc::geteuid() },
        "selected Wayland peer belongs to another user"
    );
    let pid = u32::try_from(
        credential
            .pid()
            .context("selected Wayland peer has no process ID")?,
    )
    .context("selected Wayland peer has an invalid process ID")?;
    Ok((pid, stream))
}

struct PeerWaylandEnvironment {
    display: Option<std::path::PathBuf>,
    runtime: Option<std::path::PathBuf>,
    id: Option<String>,
    session_type: Option<String>,
}

fn peer_wayland_environment(pid: u32) -> Result<PeerWaylandEnvironment> {
    let path = std::path::PathBuf::from(format!("/proc/{pid}/environ"));
    let file = File::open(&path)?;
    ensure!(
        file.metadata()?.uid() == unsafe { libc::geteuid() },
        "Wayland peer environment belongs to another user"
    );
    let mut bytes = Vec::new();
    file.take(128 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= 128 * 1024,
        "Wayland peer environment is too large"
    );
    let value = |key: &[u8]| {
        bytes
            .split(|byte| *byte == 0)
            .find_map(|entry| entry.strip_prefix(key).map(|value| value.to_vec()))
    };
    let display = value(b"WAYLAND_DISPLAY=")
        .map(std::ffi::OsString::from_vec)
        .map(std::path::PathBuf::from);
    let runtime = value(b"XDG_RUNTIME_DIR=")
        .map(std::ffi::OsString::from_vec)
        .map(std::path::PathBuf::from);
    let id = value(b"XDG_SESSION_ID=").and_then(|value| String::from_utf8(value).ok());
    let session_type = value(b"XDG_SESSION_TYPE=").and_then(|value| String::from_utf8(value).ok());
    Ok(PeerWaylandEnvironment {
        display,
        runtime,
        id,
        session_type,
    })
}
// UWSM starts the compositor in the user manager, outside the login's
// process scope. Its startup environment knows the exact login ID but cannot
// yet contain WAYLAND_DISPLAY, because the compositor creates that socket.
// This fallback is only for the verified socket peer, never the service's env.
fn verified_peer_login(
    target: &SessionTarget,
    environment: PeerWaylandEnvironment,
) -> Result<Option<String>> {
    let PeerWaylandEnvironment {
        display,
        runtime,
        id,
        session_type,
    } = environment;
    if display.is_some() {
        return exact_wayland_login(target, display, runtime, id);
    }
    ensure!(
        session_type.as_deref() == Some("wayland"),
        "peer is not a Wayland login compositor"
    );
    let socket = target
        .wayland_socket
        .as_ref()
        .context("no selected Wayland socket")?;
    ensure!(
        runtime
            .as_deref()
            .is_some_and(|runtime| socket.parent() == Some(runtime)),
        "selected socket is outside the peer runtime"
    );
    Ok(Some(
        id.filter(|id| !id.is_empty())
            .context("Wayland peer has no login session ID")?,
    ))
}

fn wayland_login_kind(kind: &str, id: &str, peer_login: Option<&str>) -> bool {
    kind == "wayland" || (kind == "tty" && peer_login == Some(id))
}

fn exact_wayland_login(
    target: &SessionTarget,
    display: Option<std::path::PathBuf>,
    runtime: Option<std::path::PathBuf>,
    session_id: Option<String>,
) -> Result<Option<String>> {
    let Some(selected) = target.wayland_socket.as_ref() else {
        return Ok(None);
    };
    let socket = display.map(|path| {
        if path.is_absolute() {
            path
        } else {
            runtime.unwrap_or_default().join(path)
        }
    });
    ensure!(
        socket.as_ref() == Some(selected),
        "selected Wayland socket is not associated with this login session"
    );
    let id = session_id
        .filter(|id| !id.is_empty())
        .context("selected Wayland socket has no exact login session ID")?;
    Ok(Some(id))
}
fn display_number(display: &str) -> &str {
    display.split('.').next().unwrap_or(display)
}

trait LockMonitor: Send + Sync {
    fn local_seat_active(&self) -> BoxFuture<'_, bool> {
        Box::pin(async { false })
    }
    fn locked(&self) -> BoxFuture<'_, Result<bool>>;
}

impl LockMonitor for SessionLock {
    fn local_seat_active(&self) -> BoxFuture<'_, bool> {
        Box::pin(async {
            let Ok(proxy) = zbus::Proxy::new(
                &self.connection,
                "org.freedesktop.login1",
                self.path.as_str(),
                "org.freedesktop.login1.Session",
            )
            .await
            else {
                return false;
            };
            proxy.get_property::<bool>("Active").await.unwrap_or(false)
                && proxy
                    .get_property::<String>("Class")
                    .await
                    .is_ok_and(|c| c == "user")
                && proxy
                    .get_property::<(String, OwnedObjectPath)>("Seat")
                    .await
                    .is_ok_and(|(seat, _)| seat == "seat0")
                && self.locked().await.is_ok_and(|locked| !locked)
        })
    }
    fn locked(&self) -> BoxFuture<'_, Result<bool>> {
        Box::pin(SessionLock::locked(self))
    }
}

enum LockSource {
    Discover(SessionTarget),
    #[cfg(test)]
    Known(Option<Arc<dyn LockMonitor>>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Desktop,
    LockScreen,
    Blocked,
}

fn supports_lock_screen(backend: BackendKind) -> bool {
    matches!(backend, BackendKind::X11 | BackendKind::Wayland)
}

pub struct GuardedBackend {
    pen: Arc<AtomicBool>,
    pen_failure: CancellationToken,
    inner: Arc<dyn DesktopBackend>,
    frames: watch::Receiver<Option<Arc<Frame>>>,
    input: mpsc::Sender<InputCommand>,
    access: watch::Receiver<Access>,
    stopped: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    worker: std::sync::Mutex<Option<thread::JoinHandle<()>>>,
}

/// Verify the login and report whether attachment would start at the lock screen.
pub(crate) fn require_attachable(target: &SessionTarget, backend: BackendKind) -> Result<bool> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let locked = runtime.block_on(async {
        let authority = tokio::time::timeout(Duration::from_secs(2), SessionLock::discover(target))
            .await
            .context("lock-state discovery timed out")??;
        match authority {
            Some(authority) => tokio::time::timeout(Duration::from_secs(1), authority.locked())
                .await
                .context("lock-state query timed out")?,
            None => Ok(false),
        }
    })?;
    if locked && !supports_lock_screen(backend) {
        return Err(super::CapabilityError::new(
            "session_locked",
            "当前桌面的屏幕共享接口不支持锁屏控制，请在被控电脑解锁后重连",
        )
        .into());
    }
    Ok(locked)
}

/// Blocking setup. On systems without logind no lock authority is invented;
/// native desktop authorization remains authoritative. Loss of a known login's
/// lock state blocks capture and input for every backend.
pub fn attach(
    inner: Arc<dyn DesktopBackend>,
    target: SessionTarget,
) -> Result<Arc<dyn DesktopBackend>> {
    let allow_lock_screen = supports_lock_screen(inner.kind());
    attach_with_source(inner, LockSource::Discover(target), allow_lock_screen)
}

#[cfg(test)]
fn attach_with_monitor(
    inner: Arc<dyn DesktopBackend>,
    monitor: Option<Arc<dyn LockMonitor>>,
) -> Result<Arc<dyn DesktopBackend>> {
    attach_with_source(inner, LockSource::Known(monitor), false)
}

fn attach_with_source(
    inner: Arc<dyn DesktopBackend>,
    source: LockSource,
    allow_lock_screen: bool,
) -> Result<Arc<dyn DesktopBackend>> {
    let (frames_tx, frames) = watch::channel(None);
    let (input, mut commands) = mpsc::channel::<InputCommand>(128);
    let (access_tx, access) = watch::channel(Access::Blocked);
    let stopped = Arc::new(AtomicBool::new(false));
    let generation = Arc::new(AtomicU64::new(0));
    let worker_generation = generation.clone();
    let pen = Arc::new(AtomicBool::new(false));
    let pen_enabled = pen.clone();
    let pen_failure = CancellationToken::new();
    let disable_pen = {
        let failure = pen_failure.clone();
        let enabled = pen.clone();
        move |tablet: &mut crate::pen::Device| {
            *tablet = crate::pen::Device::default();
            if enabled.swap(false, Ordering::AcqRel) {
                failure.cancel();
            }
        }
    };
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
    let worker_inner = inner.clone();
    let worker_stopped = stopped.clone();
    let worker = thread::Builder::new().name("desktop-lock-guard".into()).spawn(move || {
        let result = (|| -> Result<()> {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
            runtime.block_on(async {
                let authority: Option<Arc<dyn LockMonitor>> = match source {
                    LockSource::Discover(target) => tokio::time::timeout(Duration::from_secs(2), SessionLock::discover(&target))
                        .await.context("lock-state discovery timed out")??
                        .map(|session| Arc::new(session) as Arc<dyn LockMonitor>),
                    #[cfg(test)]
                    LockSource::Known(monitor) => monitor,
                };
                // uinput targets the local seat. Never offer it for a virtual
                // session, a Portal grant or a different user's active seat.
                let mut tablet=crate::pen::Device::default();
                if worker_inner.kind()!=BackendKind::Portal && crate::pen::supported()
                    && let Some(monitor)=&authority {
                    pen_enabled.store(tokio::time::timeout(Duration::from_millis(500),monitor.local_seat_active()).await.unwrap_or(false),Ordering::Release);
                }
                let initial = match &authority {
                    Some(authority) => tokio::time::timeout(Duration::from_secs(1), authority.locked()).await.context("lock-state query timed out")??,
                    None => false,
                };
                ensure!(!initial || allow_lock_screen, "selected desktop is locked");
                let mut current_access = if initial { Access::LockScreen } else { Access::Desktop };
                access_tx.send_replace(current_access);
                let mut source = worker_inner.frames();
                let mut fresh_after = if initial { Some(Instant::now()) } else { None };
                if !initial {
                    frames_tx.send_replace(source.borrow().clone());
                }
                let _ = ready_tx.send(Ok(()));
                let mut ticks = tokio::time::interval(Duration::from_millis(250));
                ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                let mut input_gate = CancellationToken::new();
                let monitored: Result<()> = async {
                loop {
                    if worker_stopped.load(Ordering::Acquire) { break; }
                    tokio::select! {
                        command = commands.recv() => {
                            let Some(command) = command else { break; };
                            if let InputCommand::Pen { sample } = &command {
                                if current_access == Access::Desktop && pen_enabled.load(Ordering::Acquire)
                                    && let Some(monitor)=&authority
                                    && tokio::time::timeout(Duration::from_millis(300),monitor.local_seat_active()).await.unwrap_or(false) {
                                    if let Err(error)=tablet.apply(sample,(0,0),(65536.,65536.)) {
                                        tracing::warn!(%error,"tablet unavailable");
                                        disable_pen(&mut tablet);
                                    }
                                } else if current_access == Access::Desktop {
                                    disable_pen(&mut tablet);
                                } else {
                                    tablet=crate::pen::Device::default();
                                }
                                continue;
                            }
                            if release_command(&command) {
                                if let Err(error)=tablet.release() {
                                    tracing::warn!(%error,"tablet release failed");
                                    disable_pen(&mut tablet);
                                }
                                tokio::time::timeout(Duration::from_millis(500), worker_inner.input().send(unwrapped_release(command))).await.context("input queue timed out")??;
                            } else if allow_input(&command, current_access, worker_generation.load(Ordering::Acquire)) {
                                let command = match command {
                                    InputCommand::Guarded { command, mut guard } => {
                                        guard.lock_cancellation = Some(input_gate.clone());
                                        InputCommand::Guarded { command, guard }
                                    }
                                    command => InputCommand::Guarded {
                                        command: Box::new(command),
                                        guard: InputGuard::new(input_gate.clone(), Instant::now() + Duration::from_secs(3600)),
                                    },
                                };
                                tokio::time::timeout(Duration::from_millis(500), worker_inner.input().send(command)).await.context("input queue timed out")??;
                            }
                        },
                        changed = source.changed() => { if changed.is_err() { break; } },
                        _ = ticks.tick() => {
                            if let Some(authority) = &authority {
                                let next_access = match tokio::time::timeout(Duration::from_secs(1), authority.locked()).await {
                                    Ok(Ok(false)) => Access::Desktop,
                                    Ok(Ok(true)) if allow_lock_screen => Access::LockScreen,
                                    _ => Access::Blocked,
                                };
                                if next_access != current_access {
                                    access_tx.send_replace(Access::Blocked);
                                    tablet=crate::pen::Device::default();
                                    input_gate.cancel();
                                    worker_generation.fetch_add(1, Ordering::AcqRel);
                                    // Drop queued input and cached pixels before exposing the
                                    // next screen, including a native lock screen.
                                    frames_tx.send_replace(None);
                                    if current_access != Access::Blocked {
                                        let backend = worker_inner.clone();
                                        let released = tokio::task::spawn_blocking(move || backend.release_input()).await.unwrap_or(false);
                                        if !released { worker_inner.stop(); bail!("could not release input on desktop lock transition"); }
                                    }
                                    input_gate = CancellationToken::new();
                                    fresh_after = Some(Instant::now());
                                    current_access = next_access;
                                    access_tx.send_replace(current_access);
                                }
                            }
                        }
                    }
                    let next = if current_access == Access::Blocked {
                        None
                    } else {
                        source.borrow().clone().filter(|frame| {
                            fresh_after.is_none_or(|after| frame.captured_at > after)
                        })
                    };
                    frames_tx.send_if_modified(|current| {
                        let changed = match (&*current, &next) {
                            (Some(old), Some(new)) => !Arc::ptr_eq(&old.pixels, &new.pixels) || old.width != new.width || old.height != new.height,
                            (None, None) => false,
                            _ => true,
                        };
                        *current = next;
                        changed
                    });
                }
                Ok(())
                }.await;
                input_gate.cancel();
                monitored
            })
        })();
        if let Err(error) = result { let _ = ready_tx.send(Err(format!("{error:#}"))); }
        worker_stopped.store(true, Ordering::Release);
        access_tx.send_replace(Access::Blocked);
        frames_tx.send_replace(None);
        worker_inner.stop();
    })?;
    match ready_rx.recv_timeout(Duration::from_secs(4)) {
        Ok(Ok(())) => Ok(Arc::new(GuardedBackend {
            pen,
            pen_failure,
            inner,
            frames,
            input,
            access,
            stopped,
            generation,
            worker: std::sync::Mutex::new(Some(worker)),
        })),
        result => {
            stopped.store(true, Ordering::Release);
            inner.stop();
            let _ = worker.join();
            bail!(
                "attached desktop lock guard: {}",
                match result {
                    Ok(Err(message)) => message,
                    _ => "initialization timed out".into(),
                }
            )
        }
    }
}
fn allow_input(command: &InputCommand, access: Access, epoch: u64) -> bool {
    match command {
        InputCommand::Guarded { command, guard } if guard.lock_screen_epoch.is_some() => {
            access == Access::LockScreen
                && guard.lock_screen_epoch == Some(epoch)
                && matches!(command.as_ref(), InputCommand::Text { .. })
        }
        InputCommand::Guarded { command, .. } => allow_input(command, access, epoch),
        InputCommand::Text { .. } => access == Access::Desktop,
        _ => access != Access::Blocked,
    }
}

fn release_command(command: &InputCommand) -> bool {
    match command {
        InputCommand::Release | InputCommand::ReleaseSync { .. } => true,
        InputCommand::Guarded { command, .. } => release_command(command),
        _ => false,
    }
}
fn unwrapped_release(command: InputCommand) -> InputCommand {
    match command {
        InputCommand::Guarded { command, .. } => unwrapped_release(*command),
        command => command,
    }
}
impl DesktopBackend for GuardedBackend {
    fn pen_supported(&self) -> bool {
        self.pen.load(Ordering::Acquire)
    }
    fn pen_failure(&self) -> Option<CancellationToken> {
        Some(self.pen_failure.clone())
    }
    fn portal_monitors(&self) -> Option<(Vec<display_control::DisplayOutput>, String)> {
        self.inner.portal_monitors()
    }
    fn switch_monitor<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Result<Arc<Frame>>> {
        Box::pin(async move {
            let generation = self.generation.load(Ordering::Acquire);
            ensure!(!self.clipboard_blocked(), "desktop locked or unavailable");
            let first = tokio::select! {
                result=self.inner.switch_monitor(name)=>result?,
                _=self.wait_for_lock(generation)=>bail!("desktop locked during monitor switch"),
            };
            // The guard forwards capture updates asynchronously. Do not acknowledge
            // the change while the old display can still be read by the encoder.
            let mut frames = self.frames.clone();
            tokio::time::timeout(
                Duration::from_secs(2),
                frames.wait_for(|frame| {
                    frame
                        .as_ref()
                        .is_none_or(|f| f.captured_at >= first.captured_at)
                }),
            )
            .await
            .context("monitor frame not forwarded")??;
            ensure!(
                self.generation.load(Ordering::Acquire) == generation && !self.clipboard_blocked(),
                "desktop changed"
            );
            Ok(first)
        })
    }
    fn clipboard_text_input(&self) -> bool {
        self.inner.clipboard_text_input()
    }
    fn paste_keycodes(&self, shift: bool) -> Vec<u32> {
        self.inner.paste_keycodes(shift)
    }
    fn text_paste_keycodes(&self, shift: bool) -> BoxFuture<'_, Vec<u32>> {
        self.inner.text_paste_keycodes(shift)
    }
    fn kind(&self) -> BackendKind {
        self.inner.kind()
    }
    fn cursor_embedded(&self) -> bool {
        self.inner.cursor_embedded()
    }
    fn cursor_frames(&self) -> Option<watch::Receiver<Option<Arc<super::CursorFrame>>>> {
        self.inner.cursor_frames()
    }
    fn begin_cursor(&self, owner: u64) {
        self.inner.begin_cursor(owner);
    }
    fn release_cursor(&self, owner: u64) {
        self.inner.release_cursor(owner);
    }
    fn separate_cursor(&self, owner: u64) {
        if !self.paused() && !self.is_stopped() {
            self.inner.separate_cursor(owner);
        }
    }
    fn cursor_target(&self) -> Result<(std::path::PathBuf, i32, Option<String>)> {
        ensure!(
            !self.paused() && !self.is_stopped(),
            "desktop locked or unavailable"
        );
        self.inner.cursor_target()
    }
    fn supports_image_clipboard(&self) -> bool {
        self.inner.supports_image_clipboard()
    }
    fn supports_clipboard_sync(&self) -> bool {
        self.inner.supports_clipboard_sync()
    }
    fn clipboard_revision(&self) -> BoxFuture<'_, Result<super::ClipboardRevision>> {
        Box::pin(async {
            let generation = self.generation.load(Ordering::Acquire);
            ensure!(!self.clipboard_blocked(), "desktop locked or unavailable");
            let revision = tokio::select! {
                result=self.inner.clipboard_revision()=>result?,
                _=self.wait_for_lock(generation)=>bail!("desktop locked during clipboard read"),
            };
            ensure!(
                self.generation.load(Ordering::Acquire) == generation && !self.clipboard_blocked(),
                "desktop locked during clipboard read"
            );
            Ok(revision)
        })
    }
    fn file_manager(&self) -> tokio::process::Command {
        self.inner.file_manager()
    }
    fn clipboard_files(&self) -> BoxFuture<'_, Result<Vec<std::path::PathBuf>>> {
        Box::pin(async {
            let generation = self.generation.load(Ordering::Acquire);
            ensure!(!self.clipboard_blocked(), "desktop locked");
            let files = tokio::select! {
                result=self.inner.clipboard_files()=>result?,
                _=self.wait_for_lock(generation)=>bail!("desktop locked"),
            };
            ensure!(
                self.generation.load(Ordering::Acquire) == generation && !self.clipboard_blocked(),
                "desktop changed"
            );
            Ok(files)
        })
    }
    fn clipboard_html(&self) -> BoxFuture<'_, Result<Option<String>>> {
        Box::pin(async {
            let generation = self.generation.load(Ordering::Acquire);
            ensure!(!self.clipboard_blocked(), "desktop locked or unavailable");
            let image = tokio::select! {
                result=self.inner.clipboard_html()=>result?,
                _=self.wait_for_lock(generation)=>bail!("desktop locked during clipboard read"),
            };
            ensure!(
                self.generation.load(Ordering::Acquire) == generation && !self.clipboard_blocked(),
                "desktop locked during clipboard read"
            );
            Ok(image)
        })
    }
    fn clipboard_write_html<'a>(
        &'a self,
        text: &'a str,
        html: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let generation = self.generation.load(Ordering::Acquire);
            ensure!(!self.clipboard_blocked(), "desktop locked or unavailable");
            tokio::select! {
                biased;
                _ = self.wait_for_lock(generation) => bail!("desktop locked during clipboard write"),
                result = self.inner.clipboard_write_html(text,html) => result?,
            }
            ensure!(
                self.generation.load(Ordering::Acquire) == generation && !self.clipboard_blocked(),
                "desktop locked during clipboard write"
            );
            Ok(())
        })
    }
    fn clipboard_read_png(&self) -> BoxFuture<'_, Result<Option<Vec<u8>>>> {
        Box::pin(async {
            let generation = self.generation.load(Ordering::Acquire);
            ensure!(!self.clipboard_blocked(), "desktop locked or unavailable");
            let image = tokio::select! {
                result=self.inner.clipboard_read_png()=>result?,
                _=self.wait_for_lock(generation)=>bail!("desktop locked during clipboard read"),
            };
            ensure!(
                self.generation.load(Ordering::Acquire) == generation && !self.clipboard_blocked(),
                "desktop locked during clipboard read"
            );
            Ok(image)
        })
    }
    fn clipboard_write_png<'a>(&'a self, data: &'a [u8]) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let generation = self.generation.load(Ordering::Acquire);
            ensure!(!self.clipboard_blocked(), "desktop locked or unavailable");
            tokio::select! {
                biased;
                _ = self.wait_for_lock(generation) => bail!("desktop locked during clipboard write"),
                result = self.inner.clipboard_write_png(data) => result?,
            }
            ensure!(
                self.generation.load(Ordering::Acquire) == generation && !self.clipboard_blocked(),
                "desktop locked during clipboard write"
            );
            Ok(())
        })
    }
    fn paused(&self) -> bool {
        *self.access.borrow() == Access::Blocked || self.inner.paused()
    }
    fn lock_screen_epoch(&self) -> Option<u64> {
        let access = self.access.borrow();
        (*access == Access::LockScreen && !self.inner.paused() && !self.is_stopped())
            .then(|| self.generation.load(Ordering::Acquire))
    }
    fn audio_paused(&self) -> bool {
        self.clipboard_blocked()
    }
    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire) || self.inner.is_stopped()
    }
    fn privacy_epoch(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
    fn frames(&self) -> watch::Receiver<Option<Arc<Frame>>> {
        self.frames.clone()
    }
    fn input(&self) -> mpsc::Sender<InputCommand> {
        self.input.clone()
    }
    fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.inner.stop();
        if let Some(worker) = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = worker.join();
        }
    }
    fn clipboard_read(&self) -> BoxFuture<'_, Result<String>> {
        Box::pin(async {
            let generation = self.generation.load(Ordering::Acquire);
            ensure!(!self.clipboard_blocked(), "desktop locked or unavailable");
            let text = tokio::select! {
                result = self.inner.clipboard_read() => result?,
                _ = self.wait_for_lock(generation) => bail!("desktop locked during clipboard read"),
            };
            ensure!(
                self.generation.load(Ordering::Acquire) == generation && !self.clipboard_blocked(),
                "desktop locked during clipboard read"
            );
            Ok(text)
        })
    }
    fn clipboard_write<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let generation = self.generation.load(Ordering::Acquire);
            ensure!(!self.clipboard_blocked(), "desktop locked or unavailable");
            tokio::select! {
                result = self.inner.clipboard_write(text) => result?,
                _ = self.wait_for_lock(generation) => bail!("desktop locked during clipboard write"),
            }
            ensure!(
                self.generation.load(Ordering::Acquire) == generation && !self.clipboard_blocked(),
                "desktop locked during clipboard write"
            );
            Ok(())
        })
    }
}
impl GuardedBackend {
    fn clipboard_blocked(&self) -> bool {
        *self.access.borrow() != Access::Desktop || self.inner.paused() || self.is_stopped()
    }

    async fn wait_for_lock(&self, generation: u64) {
        let mut updates = self.frames.clone();
        loop {
            if self.clipboard_blocked() || self.generation.load(Ordering::Acquire) != generation {
                return;
            }
            if updates.changed().await.is_err() {
                return;
            }
        }
    }
}

impl Drop for GuardedBackend {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
#[path = "guarded/tests.rs"]
mod lifecycle_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_cleanup_commands_cross_a_lock_boundary() {
        assert!(release_command(&InputCommand::Release));
        let (done, _) = std::sync::mpsc::sync_channel(1);
        assert!(release_command(&InputCommand::ReleaseSync { done }));
        assert!(!release_command(&InputCommand::Key {
            code: 30,
            pressed: true
        }));
        assert!(!release_command(&InputCommand::Text {
            text: "secret".into()
        }));
    }
    #[test]
    fn wayland_lock_authority_requires_exact_inherited_session_identity() {
        let target =
            SessionTarget::wayland("/run/user/1000/wayland-2".into(), "/run/user/1000".into());
        let runtime = Some(std::path::PathBuf::from("/run/user/1000"));
        assert_eq!(
            exact_wayland_login(
                &target,
                Some("wayland-2".into()),
                runtime.clone(),
                Some("42".into())
            )
            .unwrap(),
            Some("42".into())
        );
        assert!(exact_wayland_login(&target, None, runtime.clone(), Some("42".into())).is_err());
        assert!(
            exact_wayland_login(
                &target,
                Some("wayland-1".into()),
                runtime.clone(),
                Some("42".into())
            )
            .is_err()
        );
        assert!(exact_wayland_login(&target, Some("wayland-2".into()), runtime, None).is_err());
    }
    #[test]
    fn uwsm_socket_peer_retains_exact_tty_login_without_inheriting_a_display() {
        let target =
            SessionTarget::wayland("/run/user/1000/wayland-2".into(), "/run/user/1000".into());
        let environment = || PeerWaylandEnvironment {
            display: None,
            runtime: Some("/run/user/1000".into()),
            id: Some("c16".into()),
            session_type: Some("wayland".into()),
        };
        assert_eq!(
            verified_peer_login(&target, environment())
                .unwrap()
                .as_deref(),
            Some("c16")
        );
        assert!(wayland_login_kind("tty", "c16", Some("c16")));
        assert!(!wayland_login_kind("tty", "c17", Some("c16")));
        assert!(!wayland_login_kind("tty", "c16", None));
        for invalid in [
            PeerWaylandEnvironment {
                id: None,
                ..environment()
            },
            PeerWaylandEnvironment {
                runtime: Some("/run/user/1001".into()),
                ..environment()
            },
            PeerWaylandEnvironment {
                session_type: Some("tty".into()),
                ..environment()
            },
            PeerWaylandEnvironment {
                display: Some("wayland-1".into()),
                ..environment()
            },
        ] {
            assert!(verified_peer_login(&target, invalid).is_err());
        }
    }
    #[tokio::test]
    async fn wayland_socket_peer_identifies_the_server_process() {
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("wayland-peer");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let accepted = std::thread::spawn(move || listener.accept().unwrap());
        let (pid, stream) = selected_wayland_peer(&socket).await.unwrap();
        assert_eq!(pid, std::process::id());
        drop(stream);
        accepted.join().unwrap();
    }
    #[test]
    fn x11_screens_share_the_same_login_display() {
        assert_eq!(display_number(":1.0"), display_number(":1.2"));
        assert_ne!(display_number(":1"), display_number(":2"));
    }
}
