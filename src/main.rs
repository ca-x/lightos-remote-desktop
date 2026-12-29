use std::{
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use axum::serve::ListenerExt;
use clap::{Parser, Subcommand};
use lightos_remote_desktop::{
    config::Config,
    server::{AppState, router},
};

#[cfg(target_os = "linux")]
mod linux_cli;
mod managed_log;

#[derive(Parser)]
#[command(name = "lightos-remoted", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    #[cfg(target_os = "linux")]
    #[command(flatten)]
    Linux(linux_cli::Command),
    #[command(about = "Keep device management online; start desktop capture only on request")]
    Agent(lightos_remote_desktop::agent::Options),
    #[command(
        about = "Check native screen and input permissions; optionally request system consent"
    )]
    Permissions {
        #[arg(long, help = "Request missing permissions from the current GUI user")]
        request: bool,
        #[command(flatten)]
        config: Config,
    },
    #[command(about = "Install the native desktop service, or manage its lifecycle")]
    InstallService(lightos_remote_desktop::install::ServiceOptions),
    #[command(about = "Restore the previous standalone service installation")]
    #[command(hide = !cfg!(target_os = "linux"))]
    RollbackService(lightos_remote_desktop::install::ServiceOptions),
    #[cfg(target_os = "windows")]
    #[command(hide = true)]
    ServiceRun,
    #[cfg(windows)]
    #[command(hide = true)]
    WindowsVirtualDisplaySetup {
        parent: u32,
        created: u64,
    },
    #[cfg(windows)]
    #[command(hide = true)]
    WindowsLockAccess,
    #[cfg(windows)]
    #[command(hide = true)]
    WindowsInputRecovery {
        session: u32,
        ticket: String,
    },
    #[cfg(all(windows, feature = "windows-consent"))]
    #[command(hide = true)]
    WindowsConsent {
        #[arg(
            long,
            help = "Return the installed service to the normal desktop profile"
        )]
        disable: bool,
        #[arg(long, conflicts_with = "disable")]
        managed: bool,
    },
    #[cfg(all(windows, feature = "windows-consent"))]
    #[command(hide = true)]
    WindowsConsentSettings,
    #[cfg(all(windows, feature = "windows-consent"))]
    #[command(hide = true)]
    WindowsDriverAccess {
        owner: String,
        session: u32,
        logon: i64,
    },
    #[cfg(target_os = "windows")]
    #[command(hide = true)]
    InstallLockScreenService {
        owner: String,
        session: u32,
        logon: i64,
        #[arg(long)]
        authorize_managed_access: bool,
    },
    #[cfg(target_os = "windows")]
    #[command(hide = true)]
    LockScreenService,
    #[cfg(all(windows, feature = "windows-consent"))]
    #[command(hide = true)]
    ApplyServiceUpdate {
        session: u32,
        logon: i64,
    },
    #[cfg(target_os = "windows")]
    #[command(hide = true)]
    LockScreenWorker {
        session: u32,
        logon: i64,
        owner: String,
        #[arg(long)]
        report_startup: bool,
    },
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[command(hide = true)]
    ServiceHost {
        #[arg(long)]
        config_file: PathBuf,
        #[arg(long)]
        stop_event: Option<String>,
    },
    Serve(Config),
    #[command(about = "Own a persistent desktop independently of the HTTP transport")]
    #[command(hide = !cfg!(target_os = "linux"))]
    DesktopSession(Config),
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    NiriSessionEnvironment {
        #[arg(long)]
        runtime: PathBuf,
    },
    Doctor(Config),
    Probe {
        #[command(flatten)]
        config: Config,
        #[arg(long)]
        expect_pid: Option<u32>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    #[cfg(windows)]
    if std::env::args_os().len() == 2 {
        match std::env::args_os()
            .nth(1)
            .and_then(|s| s.into_string().ok())
            .as_deref()
        {
            Some("--internal-display-owner") => {
                return lightos_remote_desktop::platform::display_owner();
            }
            Some("--internal-avc-worker") => return media_codec::worker_main(false).await,
            Some("--internal-hevc-worker") => return media_codec::worker_main(true).await,
            _ => {}
        }
    }
    #[cfg(target_os = "linux")]
    if std::env::args_os().len() == 2
        && std::env::args_os().nth(1).as_deref()
            == Some(std::ffi::OsStr::new("--internal-x11-worker"))
    {
        return lightos_remote_desktop::backend::x11::worker_main();
    }
    let mut cli = Cli::parse();
    let filter =
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    #[cfg(windows)]
    let filter = if matches!(&cli.command, Action::ServiceHost { .. }) {
        // Even an inherited RUST_LOG must not log Windows input or its text.
        filter.add_directive("enigo=off".parse().expect("valid input log filter"))
    } else {
        filter
    };
    let subscriber = tracing_subscriber::fmt().with_env_filter(filter);
    let client_log = if matches!(&cli.command, Action::Serve(_)) {
        match managed_log::ClientLog::open() {
            Ok(log) => log,
            Err(error) => {
                eprintln!("Could not open remote desktop client log: {error}");
                None
            }
        }
    } else {
        None
    };
    let writes_client_log = client_log.is_some();
    if let Some(log) = client_log {
        use tracing_subscriber::fmt::writer::MakeWriterExt;
        subscriber
            .with_ansi(false)
            .with_writer(std::io::stderr.and(std::sync::Mutex::new(log)))
            .init();
    } else {
        subscriber.with_writer(std::io::stderr).init();
    }
    match &mut cli.command {
        Action::Serve(config)
        | Action::Doctor(config)
        | Action::Probe { config, .. }
        | Action::Permissions { config, .. } => {
            config.apply_service_defaults(
                std::env::var_os("LIGHTOS_REMOTE_DESKTOP_DEFAULT_SESSION_RUNTIME")
                    .map(PathBuf::from),
            );
        }
        _ => {}
    }
    match cli.command {
        #[cfg(target_os = "linux")]
        Action::Linux(command) => command.run(),
        Action::Agent(options) => lightos_remote_desktop::agent::run(options).await,
        Action::Permissions { request, config } => {
            let dispatch = if request {
                lightos_remote_desktop::agent::power::dispatch().await
            } else {
                Ok(false)
            };
            // A failed claim must never open a consent prompt.
            #[cfg(windows)]
            let request = dispatch.unwrap_or(false);
            #[cfg(not(target_os = "windows"))]
            let request = dispatch?;
            #[cfg(target_os = "linux")]
            let report = tokio::task::spawn_blocking(move || {
                lightos_remote_desktop::platform::permissions::report(&config, request)
            })
            .await??;
            #[cfg(not(target_os = "linux"))]
            let report = lightos_remote_desktop::platform::permissions::report(&config, request)?;
            let mut report = serde_json::to_value(report)?;
            if let Some(verifier) = lightos_remote_desktop::agent::power::verifier() {
                report["power_verifier"] = serde_json::Value::String(verifier);
                report["wol_probe_supported"] = serde_json::json!(true);
                #[cfg(windows)]
                {
                    report["windows_lock_lifecycle"] = serde_json::json!(true);
                    report["windows_driver_setup"] =
                        serde_json::json!(cfg!(feature = "windows-consent"));
                    report["windows_unified_access"] =
                        serde_json::json!(cfg!(feature = "windows-consent"));
                }
            }
            println!("{}", serde_json::to_string(&report)?);
            Ok(())
        }
        Action::InstallService(options) => lightos_remote_desktop::install::service(options, false),
        Action::RollbackService(options) => lightos_remote_desktop::install::service(options, true),
        #[cfg(target_os = "windows")]
        Action::ServiceRun => lightos_remote_desktop::platform::windows::run_service(),
        #[cfg(windows)]
        Action::WindowsVirtualDisplaySetup { parent, created } => {
            lightos_remote_desktop::platform::windows_vdd::elevated_setup(parent, created)
        }
        #[cfg(windows)]
        Action::WindowsLockAccess => {
            lightos_remote_desktop::platform::windows::request_local_lock_access()
        }
        #[cfg(all(windows, feature = "windows-consent"))]
        Action::WindowsConsent { disable, managed } => {
            lightos_remote_desktop::platform::windows::configure_consent_host(disable, managed)
                .await
        }
        #[cfg(windows)]
        Action::WindowsInputRecovery { session, ticket } => {
            lightos_remote_desktop::platform::windows::recover_input_focus(session, ticket)
        }
        #[cfg(all(windows, feature = "windows-consent"))]
        Action::WindowsDriverAccess {
            owner,
            session,
            logon,
        } => {
            if !lightos_remote_desktop::platform::windows::configure_driver_access(
                &owner, session, logon,
            )
            .await?
            {
                std::process::exit(33);
            }
            Ok(())
        }
        #[cfg(all(windows, feature = "windows-consent"))]
        Action::WindowsConsentSettings => {
            lightos_remote_desktop::platform::windows::show_consent_settings().await
        }
        #[cfg(target_os = "windows")]
        Action::InstallLockScreenService {
            owner,
            session,
            logon,
            authorize_managed_access,
        } => {
            lightos_remote_desktop::platform::windows::install_lock_screen_service(
                &owner, session, logon,
            )?;
            if authorize_managed_access {
                #[cfg(feature = "windows-consent")]
                if !lightos_remote_desktop::platform::windows::configure_first_access().await? {
                    std::process::exit(33);
                }
                #[cfg(not(feature = "windows-consent"))]
                anyhow::bail!("this build does not support Windows remote approval");
            }
            Ok(())
        }
        #[cfg(target_os = "windows")]
        Action::LockScreenService => {
            lightos_remote_desktop::platform::windows::run_lock_screen_service()
        }
        #[cfg(all(windows, feature = "windows-consent"))]
        Action::ApplyServiceUpdate { session, logon } => {
            lightos_remote_desktop::platform::windows::apply_service_update(session, logon)
        }
        #[cfg(target_os = "windows")]
        Action::LockScreenWorker {
            session,
            logon,
            owner,
            report_startup,
        } => {
            lightos_remote_desktop::platform::windows::run_lock_screen_worker(
                session,
                logon,
                &owner,
                report_startup,
            )
            .await
        }
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        Action::ServiceHost {
            config_file,
            stop_event,
        } => {
            #[cfg(windows)]
            let config = lightos_remote_desktop::platform::windows::service_host_settings(
                &config_file,
                stop_event.as_deref(),
            )?;
            #[cfg(target_os = "macos")]
            let config =
                lightos_remote_desktop::install::HostSettings::load(&config_file)?.config()?;
            serve(config, stop_event).await
        }
        Action::Doctor(config) => doctor(&config),
        Action::Probe { config, expect_pid } => {
            config.validate()?;
            tokio::task::spawn_blocking(move || probe(&config, expect_pid)).await?
        }
        Action::Serve(config) => {
            let result = serve(config, None).await;
            if writes_client_log && let Err(error) = &result {
                tracing::error!(?error, "remote desktop service exited with an error");
            }
            result
        }
        Action::DesktopSession(config) => desktop_session(config).await,
        #[cfg(target_os = "linux")]
        Action::NiriSessionEnvironment { runtime } => {
            tokio::task::spawn_blocking(move || {
                lightos_remote_desktop::session::publish_niri_environment(&runtime)
            })
            .await?
        }
    }
}

#[cfg(target_os = "linux")]
fn doctor(config: &Config) -> Result<()> {
    config.validate()?;
    use lightos_remote_desktop::diagnostics::{SessionMode, dependencies};
    let mode = SessionMode::from_config(config);
    let omarchy = mode == SessionMode::OwnedVirtual && config.omarchy_path()?.is_some();
    let dependencies = dependencies(config, omarchy, platform_detect::find_executable);
    let missing: Vec<_> = dependencies
        .required
        .iter()
        .filter(|dependency| !dependency.available)
        .map(|dependency| dependency.program.display().to_string())
        .collect();
    ensure!(
        missing.is_empty(),
        "missing required executables: {}",
        missing.join(", ")
    );
    if let Some(socket) = &config.wayland_socket {
        lightos_remote_desktop::session::validate_wayland_socket(socket)?;
    }
    if mode == SessionMode::ExternalX11 {
        lightos_remote_desktop::session::Session::configured_target(config)?;
    }
    if mode == SessionMode::OwnedVirtual
        && let Some(directory) = &config.aquamarine_dir
    {
        ensure!(
            directory.join("libaquamarine.so.14").is_file(),
            "private Aquamarine library missing"
        );
    }
    println!(
        "{}",
        serde_json::json!({"distribution": platform_detect::Distribution::detect(), "omarchy": platform_detect::OmarchyInstallation::detect(), "persistent_session":config.session_runtime, "dependencies":dependencies, "ok":true,"native":true,"transport":"websocket","media_transports":["webrtc","websocket"],"video_codecs_compiled":["h265","h264","jpeg"],"codec_probe_complete":false,"desktop_smoke_test":false})
    );
    Ok(())
}

#[cfg(target_os = "linux")]
async fn desktop_session(mut config: Config) -> Result<()> {
    config.session_runtime = None;
    ensure!(
        config.wayland_socket.is_none() && config.x11_display.is_none(),
        "desktop-session cannot own an attached compositor"
    );
    ensure!(
        config.runtime_dir.is_some(),
        "desktop-session requires an explicit persistent --runtime-dir"
    );
    doctor(&config)?;
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let startup_cancelled = cancelled.clone();
    let mut startup = tokio::task::spawn_blocking(move || {
        lightos_remote_desktop::session::Session::start_cancellable(&config, startup_cancelled)
    });
    let mut session = tokio::select! {
        result = &mut startup => result??,
        _ = async { tokio::select! { _ = term.recv() => {}, _ = interrupt.recv() => {} } } => {
            cancelled.store(true, std::sync::atomic::Ordering::Release);
            let _ = startup.await;
            return Ok(());
        }
    };
    lightos_remote_desktop::handoff::Descriptor::publish(&session)?;
    let mut ticks = tokio::time::interval(Duration::from_secs(1));
    let result = loop {
        tokio::select! {
            _ = term.recv() => break Ok(()),
            _ = interrupt.recv() => break Ok(()),
            _ = ticks.tick() => if !session.healthy() { break Err(anyhow::anyhow!("owned desktop process exited")); }
        }
    };
    lightos_remote_desktop::handoff::Descriptor::remove(&session.runtime);
    drop(session);
    result
}

#[cfg(not(target_os = "linux"))]
fn doctor(config: &Config) -> Result<()> {
    config.validate()?;
    let report = lightos_remote_desktop::platform::current().probe_physical(config, None)?;
    println!("{}", serde_json::to_string(&report)?);
    report.require_available()?;
    Ok(())
}

#[cfg(not(target_os = "linux"))]
async fn desktop_session(_: Config) -> Result<()> {
    anyhow::bail!(
        "desktop-session owns Linux virtual desktops; use serve or install-service for the logged-in desktop"
    )
}

async fn shutdown_signal(stop_event: Option<String>) {
    #[cfg(target_os = "linux")]
    {
        let _ = stop_event;
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("register SIGTERM");
        tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
    }
    #[cfg(target_os = "windows")]
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            result = async {
                match stop_event {
                    Some(name) => lightos_remote_desktop::platform::windows::wait_for_stop_event(name).await,
                    None => std::future::pending().await,
                }
            } => { if let Err(error) = result { tracing::error!(%error, "service shutdown event failed"); } }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = stop_event;
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("register SIGTERM");
        tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
    }
}

// A managed capture process must not outlive its supervising client.
async fn managed_parent_closed() {
    if std::env::var("LIGHTOS_REMOTE_DESKTOP_PARENT_PIPE").as_deref() != Ok("1") {
        std::future::pending::<()>().await;
        return;
    }
    // Tokio stdin uses a non-cancellable blocking-pool read. If startup or
    // capture fails first, runtime shutdown would wait forever for that read
    // while the supervisor still keeps the pipe open. A detached OS thread
    // monitors the parent without preventing this process from exiting.
    let (closed, receiver) = tokio::sync::oneshot::channel();
    if std::thread::Builder::new()
        .name("managed-parent".into())
        .spawn(move || {
            let mut input = std::io::stdin().lock();
            let mut buffer = [0u8; 64];
            loop {
                match input.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
            let _ = closed.send(());
        })
        .is_err()
    {
        return;
    }
    let _ = receiver.await;
}

async fn serve(config: Config, stop_event: Option<String>) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn lrd_prepare_display_events() -> bool;
            fn lrd_run_display_events();
            fn lrd_stop_display_events();
        }
        // Only the capture service needs AppKit. Leave the agent, probes and
        // codec workers headless. The multithreaded runtime owns all I/O.
        if unsafe { lrd_prepare_display_events() } {
            struct StopEvents;
            impl Drop for StopEvents {
                fn drop(&mut self) {
                    unsafe { lrd_stop_display_events() };
                }
            }
            let server = tokio::spawn(async move {
                let _stop = StopEvents;
                serve_http(config, stop_event).await
            });
            unsafe { lrd_run_display_events() };
            return server.await?;
        }
    }
    serve_http(config, stop_event).await
}

async fn serve_http(config: Config, stop_event: Option<String>) -> Result<()> {
    config.validate()?;
    #[cfg(target_os = "linux")]
    {
        doctor(&config)?;
        ensure!(
            unsafe { libc::geteuid() } != 0,
            "refusing to run desktop as root"
        );
    }
    if std::env::var("LIGHTOS_REMOTE_DESKTOP_ENABLE").as_deref() == Ok("0") {
        return Ok(());
    }
    #[cfg(all(windows, feature = "windows-consent"))]
    let managed = lightos_remote_desktop::platform::windows::managed_consent_host();
    #[cfg(not(all(windows, feature = "windows-consent")))]
    let managed = false;
    let listener = if managed {
        None
    } else {
        Some(
            tokio::net::TcpListener::bind((config.listen, config.port))
                .await
                .context("binding desktop HTTP listener")?
                .tap_io(|stream| {
                    if let Err(error) = stream.set_nodelay(true) {
                        tracing::warn!(%error, "could not enable TCP_NODELAY");
                    }
                }),
        )
    };
    let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopping = cancelled.clone();
    let settings = config.clone();
    let mut startup = tokio::task::spawn_blocking(move || {
        lightos_remote_desktop::platform::current().open(&settings, stopping)
    });
    let mut shutdown = Box::pin(async move {
        tokio::select! {
            _ = shutdown_signal(stop_event) => {},
            _ = managed_parent_closed() => {},
        }
    });
    let host = tokio::select! {
        result = &mut startup => result??,
        _ = &mut shutdown => {
            cancelled.store(true, std::sync::atomic::Ordering::Release);
            if let Ok(Ok(host)) = startup.await { host.backend.stop(); }
            return Ok(());
        }
    };
    #[cfg(all(windows, feature = "windows-consent"))]
    let (managed_listener, stop_relay) = if managed {
        let (listener, stop) =
            lightos_remote_desktop::platform::windows::start_consent_relay(config.password.clone());
        (Some(listener), Some(stop))
    } else {
        (None, None)
    };
    let state = AppState::with_host(config, host);
    let failed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let monitor = state.clone();
    let monitor_failed = failed.clone();
    let stop = async move {
        let mut ticks = tokio::time::interval(Duration::from_secs(2));
        loop {
            tokio::select! {
                _ = &mut shutdown => break,
                _ = ticks.tick() => {
                    if monitor.input_failed() || !monitor.session.lock().is_ok_and(|mut session| {
                        session.healthy() && !monitor.backend.is_stopped()
                            && (monitor.backend.paused() || monitor.backend.frame_is_fresh(Duration::from_secs(5)))
                    }) {
                        tracing::error!("desktop or capture stopped; exiting for supervised recovery");
                        monitor_failed.store(true, std::sync::atomic::Ordering::Release);
                        break;
                    }
                }
            }
        }
        #[cfg(all(windows, feature = "windows-consent"))]
        drop(stop_relay);
        monitor.backend.stop();
        monitor.shutdown_virtual_desktop();
    };
    #[cfg(all(windows, feature = "windows-consent"))]
    let result = if let Some(listener) = managed_listener {
        axum::serve(listener, router(state.clone()))
            .with_graceful_shutdown(stop)
            .await
    } else {
        axum::serve(
            listener.context("missing desktop HTTP listener")?,
            router(state.clone()),
        )
        .with_graceful_shutdown(stop)
        .await
    };
    #[cfg(not(all(windows, feature = "windows-consent")))]
    let result = axum::serve(
        listener.context("missing desktop HTTP listener")?,
        router(state.clone()),
    )
    .with_graceful_shutdown(stop)
    .await;
    state.backend.stop();
    state.shutdown_virtual_desktop();
    result?;
    ensure!(
        !failed.load(std::sync::atomic::Ordering::Acquire),
        "desktop session failed"
    );
    Ok(())
}

fn probe(config: &Config, expected: Option<u32>) -> Result<()> {
    let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), config.port);
    let deadline = Instant::now() + Duration::from_secs(35);
    loop {
        let ready = (|| -> Result<()> {
            let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(500))?;
            stream.set_read_timeout(Some(Duration::from_secs(1)))?;
            stream.set_write_timeout(Some(Duration::from_secs(1)))?;
            write!(
                stream,
                "GET /healthz HTTP/1.0\r\nHost: {address}\r\nConnection: close\r\n\r\n"
            )?;
            let mut response = String::new();
            stream.take(16 * 1024).read_to_string(&mut response)?;
            let (headers, body) = response
                .split_once("\r\n\r\n")
                .context("invalid health response")?;
            ensure!(
                headers.starts_with("HTTP/1.0 200") || headers.starts_with("HTTP/1.1 200"),
                "desktop not ready"
            );
            let health: serde_json::Value = serde_json::from_str(body)?;
            ensure!(
                health["native"] == true && health["ready"] == true,
                "not a ready native desktop"
            );
            if let Some(pid) = expected {
                ensure!(
                    health["pid"].as_u64() == Some(pid.into()),
                    "health response belongs to another process"
                );
            }
            Ok(())
        })();
        if ready.is_ok() {
            println!("native desktop ready");
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "native desktop failed its readiness probe"
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}
