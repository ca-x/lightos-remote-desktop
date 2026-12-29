//! Control only the standalone system installation. Managed agents have a
//! separate owner and authorization path through the microserver.
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, UdpSocket},
    num::NonZeroU16,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    process::Command as Process,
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
    /// Show configured listening address and port without credentials.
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
    match action {
        Direct::Status => {
            println!("{}", std::net::SocketAddr::new(addr, port.get()));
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
        replace_env(&text)?;
        if let Err(err) = systemctl(&["try-restart", SERVICE]) {
            replace_env(&old).context("failed to restore listener configuration")?;
            return Err(err.context("restored prior configuration, check service status"));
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
    for chunk in packet[6..].chunks_exact_mut(6) {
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
