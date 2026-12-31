//! Control only the standalone system installation. Managed agents have a
//! separate owner and authorization path through the microserver.
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    num::NonZeroU16,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    process::Command as Process,
    time::{Duration, Instant},
};

const SERVICE: &str = "lightos-remote-desktop.service";
const OWNER: &str = "lightos-remote-desktop-session.service";
const ENV: &str = "/etc/lightos/remote-desktop.env";
const OVERRIDES: &str = "/etc/lightos/remote-desktop-native.env";
const ADDR: &str = "LIGHTOS_REMOTE_DESKTOP_ADDR";
const PORT: &str = "LIGHTOS_REMOTE_DESKTOP_PORT";
const PACKAGE: &str = "lightos-remoted-bin";

#[derive(clap::Subcommand)]
pub enum Command {
    /// Start the installed desktop owner and standalone transport.
    Start,
    /// Stop only the transport, preserving the desktop and its applications.
    Stop,
    /// Inspect or change the standalone service listener.
    Direct {
        #[command(subcommand)]
        action: Direct,
    },
    /// Check for or install an AUR update using the system package helper.
    Update {
        #[arg(long)]
        check: bool,
    },
    /// Send one local Wake-on-LAN packet to the specified Ethernet MAC.
    Wake { mac: String },
}

#[derive(clap::Subcommand)]
pub enum Direct {
    /// Show configuration, systemd state and the transport's actual TCP listeners.
    Status,
    /// Enable direct access on a local interface using existing credentials.
    On {
        #[arg(long, default_value = "0.0.0.0")]
        address: IpAddr,
        #[arg(long)]
        port: Option<NonZeroU16>,
    },
    /// Restrict the standalone listener to the loopback interface.
    Off,
    /// Change the listening port without changing the address.
    Port { port: NonZeroU16 },
}

impl Command {
    pub fn run(self) -> Result<()> {
        match self {
            Self::Start => systemctl(&["start", OWNER, SERVICE]),
            Self::Stop => systemctl(&["stop", SERVICE]),
            Self::Direct { action } => direct(action),
            Self::Update { check } => update(check),
            Self::Wake { mac } => wake(&mac),
        }
    }
}

fn systemctl(args: &[&str]) -> Result<()> {
    let status = Process::new("/usr/bin/systemctl")
        .args(args)
        .status()
        .context("systemctl unavailable")?;
    ensure!(status.success(), "systemctl failed ({status})");
    Ok(())
}

// Read literal installer settings, never evaluate shell expressions or print
// unrelated environment values. Reject ambiguous multiline assignments.
fn setting<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().rev().find_map(|line| {
        let (name, value) = line.split_once('=')?;
        (name.trim() == key).then(|| value.trim().trim_matches(['\'', '"']))
    })
}
fn replace_env(text: &str) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in("/etc/lightos")?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(ENV)?;
    Ok(())
}
struct ServiceState {
    state: String,
    pid: u32,
}

fn service_state() -> Result<ServiceState> {
    let output = Process::new("/usr/bin/systemctl")
        .args(["show", "--property=ActiveState,MainPID,LoadState", SERVICE])
        .output()
        .context("read systemd state")?;
    ensure!(output.status.success(), "cannot inspect {SERVICE}");
    let values = std::str::from_utf8(&output.stdout)?;
    ensure!(
        setting(values, "LoadState") == Some("loaded"),
        "{SERVICE} is not loaded"
    );
    Ok(ServiceState {
        state: setting(values, "ActiveState")
            .context("missing ActiveState")?
            .into(),
        pid: setting(values, "MainPID")
            .context("missing MainPID")?
            .parse()?,
    })
}

// /proc/<pid>/net covers the entire network namespace. Only report LISTEN
// sockets whose inode belongs to the transport, never a different process
// that happens to be occupying the requested port.
fn listeners(pid: u32) -> Result<Vec<SocketAddr>> {
    // Standalone units exec the transport directly. Older session.sh units
    // also own the desktop and start the transport as a direct child. Never
    // count unrelated desktop applications or another service's port.
    let mut addresses = process_listeners(pid)?;
    if fs::read_to_string(format!("/proc/{pid}/comm"))?.trim_end() == "session.sh" {
        let children = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))?;
        for child in children.split_whitespace() {
            let child = child.parse::<u32>()?;
            if fs::read_link(format!("/proc/{child}/exe")).is_ok_and(|exe| {
                exe.file_name()
                    .is_some_and(|name| name == "lightos-remoted")
            }) {
                addresses.extend(process_listeners(child)?);
            }
        }
    }
    addresses.sort_unstable();
    addresses.dedup();
    Ok(addresses)
}

fn process_listeners(pid: u32) -> Result<Vec<SocketAddr>> {
    use std::collections::HashSet;
    let root = format!("/proc/{pid}");
    let mut sockets = HashSet::new();
    for fd in fs::read_dir(format!("{root}/fd"))? {
        let link = match fs::read_link(fd?.path()) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            result => result?,
        };
        if let Some(inode) = link
            .to_str()
            .and_then(|s| s.strip_prefix("socket:["))
            .and_then(|s| s.strip_suffix(']'))
        {
            sockets.insert(inode.to_owned());
        }
    }
    let mut result = Vec::new();
    for table in ["tcp", "tcp6"] {
        let data = match fs::read_to_string(format!("{root}/net/{table}")) {
            Err(e) if table == "tcp6" && e.kind() == std::io::ErrorKind::NotFound => continue,
            data => data?,
        };
        for line in data.lines().skip(1) {
            let fields: Vec<_> = line.split_whitespace().collect();
            if fields.len() < 10 || fields[3] != "0A" || !sockets.contains(fields[9]) {
                continue;
            }
            let (host, port) = fields[1]
                .split_once(':')
                .context("invalid listener address")?;
            // Linux stores each 32-bit word of the address in native order.
            let mut octets = [0u8; 16];
            ensure!(
                matches!(host.len(), 8 | 32) && host.is_ascii(),
                "invalid listener IP"
            );
            let (words, _) = host.as_bytes().as_chunks::<8>();
            let (output, _) = octets.as_chunks_mut::<4>();
            for (chunk, out) in words.iter().zip(output) {
                out.copy_from_slice(
                    &u32::from_str_radix(std::str::from_utf8(chunk)?, 16)?.to_ne_bytes(),
                );
            }
            let ip = if host.len() == 8 {
                IpAddr::V4(Ipv4Addr::new(octets[0], octets[1], octets[2], octets[3]))
            } else {
                IpAddr::from(octets)
            };
            result.push(SocketAddr::new(ip, u16::from_str_radix(port, 16)?));
        }
    }
    Ok(result)
}

fn wait_for_listener(expected: SocketAddr) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let service = service_state()?;
        if service.state == "active" && service.pid != 0 {
            match listeners(service.pid) {
                Ok(bound) if bound.contains(&expected) => return Ok(()),
                Err(e)
                    if e.downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() != std::io::ErrorKind::NotFound) =>
                {
                    return Err(e);
                }
                _ => {}
            }
        }
        ensure!(
            Instant::now() < deadline && !matches!(service.state.as_str(), "failed" | "inactive"),
            "{SERVICE} is {}, listener {expected} not ready",
            service.state
        );
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn direct(action: Direct) -> Result<()> {
    // The directory lock stays valid across the atomic replacement.
    let dir = fs::File::open("/etc/lightos").context("standalone installation not found")?;
    dir.try_lock()?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(ENV)
        .context("open the standalone configuration as administrator")?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == 0 && meta.mode() & 0o022 == 0,
        "unsafe standalone configuration"
    );
    ensure!(
        fs::metadata(ENV)?.ino() == meta.ino(),
        "configuration changed, retry"
    );
    let mut old = String::new();
    file.read_to_string(&mut old)?;
    let extra = match fs::read_to_string(OVERRIDES) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let configured = |key| setting(&extra, key).or_else(|| setting(&old, key));
    let mut addr: IpAddr = configured(ADDR).unwrap_or("0.0.0.0").parse()?;
    let mut port: NonZeroU16 = configured(PORT).unwrap_or("8766").parse()?;
    let previous = SocketAddr::new(addr, port.get());
    match action {
        Direct::Status => {
            println!("Configured: {previous}");
            let service = service_state()?;
            println!("Service: {} (MainPID={})", service.state, service.pid);
            let bound = if service.pid == 0 {
                Vec::new()
            } else {
                listeners(service.pid).context("cannot verify service sockets")?
            };
            if bound.is_empty() {
                println!("Listening: none");
            }
            for address in &bound {
                println!("Listening: {address}");
            }
            println!("Configured listener active: {}", bound.contains(&previous));
            return Ok(());
        }
        Direct::On {
            address,
            port: chosen,
        } => {
            ensure!(
                !address.is_loopback() && !address.is_multicast(),
                "specify a non-loopback interface"
            );
            addr = address;
            port = chosen.unwrap_or(port);
        }
        Direct::Off => addr = Ipv4Addr::LOCALHOST.into(),
        Direct::Port { port: chosen } => port = chosen,
    }
    ensure!(
        setting(&extra, ADDR).is_none() && setting(&extra, PORT).is_none(),
        "listener is overridden in {OVERRIDES}"
    );
    ensure!(
        configured("LIGHTOS_REMOTE_DESKTOP_AUTH_PASSWORD").is_some_and(|p| p.len() >= 12),
        "configure service authentication first"
    );
    ensure!(
        old.lines().all(|line| !line.trim_end().ends_with('\\')),
        "multiline settings require manual editing"
    );
    let mut text = String::new();
    for line in old.lines() {
        if !line
            .split_once('=')
            .is_some_and(|(k, _)| matches!(k.trim(), ADDR | PORT))
        {
            text.push_str(line);
            text.push('\n');
        }
    }
    text.push_str(&format!("{ADDR}={addr}\n{PORT}={port}\n"));
    if text != old {
        let before = service_state()?;
        ensure!(
            matches!(before.state.as_str(), "active" | "inactive" | "failed"),
            "service is {}, retry after it settles",
            before.state
        );
        replace_env(&text)?;
        if before.state == "active" {
            let expected = SocketAddr::new(addr, port.get());
            if let Err(err) =
                systemctl(&["try-restart", SERVICE]).and_then(|_| wait_for_listener(expected))
            {
                replace_env(&old).with_context(|| {
                    format!("listener change failed ({err:#}), could not restore the configuration")
                })?;
                match systemctl(&["restart", SERVICE]).and_then(|_| wait_for_listener(previous)) {
                    Ok(()) => bail!(
                        "listener change failed ({err:#}). Restored configuration and verified the service on {previous}"
                    ),
                    Err(restore) => bail!(
                        "listener change failed ({err:#}). Restored configuration, service recovery failed: {restore:#}"
                    ),
                }
            }
            println!("Verified listener: {expected}");
        } else {
            println!(
                "Service remains {}. The change applies at next start.",
                before.state
            );
        }
    }
    println!("Configured {}", std::net::SocketAddr::new(addr, port.get()));
    Ok(())
}

fn update(check: bool) -> Result<()> {
    let pacman = Path::new("/usr/bin/pacman");
    ensure!(
        pacman.exists()
            && Process::new(pacman)
                .args(["-Qq", PACKAGE])
                .output()?
                .status
                .success(),
        "Not an AUR installation. Update managed hosts in Lazycat Remote, or run install-service from the new standalone bundle."
    );
    let helper = ["/usr/bin/yay", "/usr/bin/paru"]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .context("install yay or paru, then run as a regular user")?;
    ensure!(
        unsafe { libc::geteuid() } != 0,
        "run the AUR helper as a regular user"
    );
    let pending = Process::new(helper).arg("-Qua").output()?;
    ensure!(
        pending.status.success()
            || (pending.status.code() == Some(1)
                && pending.stderr.is_empty()
                && pending.stdout.is_empty()),
        "update check failed ({})",
        pending.status
    );
    let list = String::from_utf8(pending.stdout)?;
    let Some(line) = list
        .lines()
        .find(|s| s.split_whitespace().next() == Some(PACKAGE))
    else {
        println!("{PACKAGE} is up to date");
        return Ok(());
    };
    println!("{line}");
    if !check {
        let status = Process::new(helper).args(["-S", PACKAGE]).status()?;
        ensure!(status.success(), "package update failed ({status})");
    }
    Ok(())
}
fn wake(value: &str) -> Result<()> {
    let mut mac = [0u8; 6];
    let mut parts = value.split([':', '-']);
    for byte in &mut mac {
        let part = parts.next().context("expected six MAC octets")?;
        ensure!(
            part.len() == 2 && part.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid MAC octet"
        );
        *byte = u8::from_str_radix(part, 16)?;
    }
    if parts.next().is_some() || mac == [0; 6] || mac[0] & 1 != 0 {
        bail!("expected a unicast MAC address")
    }
    let mut packet = [0xff; 102];
    for chunk in packet[6..].as_chunks_mut::<6>().0 {
        chunk.copy_from_slice(&mac);
    }
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;
    ensure!(
        socket.send_to(&packet, (Ipv4Addr::BROADCAST, 9))? == packet.len(),
        "short WoL send"
    );
    println!("Wake packet sent. Device status is unconfirmed.");
    Ok(())
}
