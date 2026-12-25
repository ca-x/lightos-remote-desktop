//! Read-only WoL eligibility checks, run only when the owner enables WoL.
//! No firmware, driver or system power settings are changed.
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(super) struct Adapter {
    mac: String,
    lan: String,
}

#[cfg(windows)]
pub(super) async fn probe() -> Vec<Adapter> {
    use tokio::process::Command;
    let Ok(root) = std::env::var("SystemRoot") else {
        return vec![];
    };
    let path =
        std::path::PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let script = r#"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$armed = @(& (Join-Path $env:SystemRoot 'System32\powercfg.exe') /devicequery wake_armed)
$result = @(foreach ($adapter in (Get-NetAdapter -Physical)) {
    if ($adapter.Status -ne 'Up' -or $adapter.MediaType -ne '802.3' -or $armed -notcontains $adapter.InterfaceDescription) { continue }
    $power = Get-NetAdapterPowerManagement -Name $adapter.Name -ErrorAction SilentlyContinue
    $magic = $power.WakeOnMagicPacket
    if ($magic -ne 'Enabled') {
        # Some drivers only publish the standard advanced property, and reading
        # their power cmdlet requires elevation.
        if ($magic -in @('Disabled', 'Unsupported')) { continue }
        $property = Get-NetAdapterAdvancedProperty -Name $adapter.Name -RegistryKeyword '*WakeOnMagicPacket' -ErrorAction SilentlyContinue
        if ($property.RegistryValue -ne '1') { continue }
    }
    foreach ($ip in (Get-NetIPAddress -InterfaceIndex $adapter.ifIndex -AddressFamily IPv4 -ErrorAction SilentlyContinue)) {
        if ($ip.AddressState -eq 'Preferred') {
            @{mac=$adapter.MacAddress; lan=('{0}/{1}' -f $ip.IPAddress,$ip.PrefixLength)}
        }
    }
})
ConvertTo-Json -Compress -InputObject @($result | Select-Object -First 8)
"#;
    let mut command = Command::new(path);
    command
        .creation_flags(0x08000000)
        .args(["-NoProfile", "-NonInteractive", "-Command", script]);
    let Some(data) = output(command).await else {
        return vec![];
    };
    serde_json::from_slice(&data).unwrap_or_default()
}

#[cfg(any(target_os = "macos", windows))]
async fn output(mut command: tokio::process::Command) -> Option<Vec<u8>> {
    use std::time::Duration;
    command.kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(5), command.output())
        .await
        .ok()?
        .ok()?;
    (out.status.success() && out.stdout.len() < 32 * 1024).then_some(out.stdout)
}

#[cfg(target_os = "macos")]
pub(super) async fn probe() -> Vec<Adapter> {
    use tokio::process::Command;
    let mut power = Command::new("/usr/bin/pmset");
    power.arg("-g");
    let Some(data) = output(power).await else {
        return vec![];
    };
    if !String::from_utf8_lossy(&data)
        .lines()
        .any(|line| line.split_whitespace().eq(["womp", "1"]))
    {
        return vec![];
    }
    let mut ports = Command::new("/usr/sbin/networksetup");
    ports.arg("-listallhardwareports");
    let Some(data) = output(ports).await else {
        return vec![];
    };
    let mut adapters = Vec::new();
    let ipv4 = ipv4_interfaces();
    for port in String::from_utf8_lossy(&data).split("\n\n") {
        let info = |key| port.lines().find_map(|line| line.strip_prefix(key));
        if !info("Hardware Port: ")
            .is_some_and(|name| name.contains("Ethernet") || name.contains("LAN"))
        {
            continue;
        }
        if let (Some(name), Some(mac)) = (info("Device: "), info("Ethernet Address: ")) {
            extend_adapters(&mut adapters, &ipv4, name, mac);
        }
    }
    adapters.truncate(8);
    adapters
}

#[cfg(target_os = "linux")]
pub(super) async fn probe() -> Vec<Adapter> {
    use std::{
        fs,
        os::fd::{AsRawFd, FromRawFd, OwnedFd},
        path::Path,
    };
    let ipv4 = ipv4_interfaces();
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
    if fd < 0 {
        return vec![];
    }
    // SAFETY: socket() returned a fresh, owned descriptor.
    let socket = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut adapters = Vec::new();
    let mut checked = std::collections::HashSet::new();
    for (name, _) in &ipv4 {
        if !checked.insert(name) {
            continue;
        }
        let iface = Path::new("/sys/class/net").join(name);
        if !iface.join("device").exists()
            || iface.join("wireless").exists()
            || iface.join("phy80211").exists()
        {
            continue;
        }
        // Linux UAPI struct ethtool_wolinfo (ETHTOOL_GWOL), through SIOCETHTOOL.
        #[repr(C)]
        struct WolInfo {
            cmd: u32,
            supported: u32,
            options: u32,
            password: [u8; 6],
        }
        let mut wol = WolInfo {
            cmd: 5,
            supported: 0,
            options: 0,
            password: [0; 6],
        };
        // SAFETY: ifreq is a plain C struct with a union; zero initializes its
        // name and padding, and ioctl only accesses the provided live buffer.
        let mut req: libc::ifreq = unsafe { std::mem::zeroed() };
        if name.len() >= req.ifr_name.len() {
            continue;
        }
        for (dst, byte) in req.ifr_name.iter_mut().zip(name.bytes()) {
            *dst = byte as _;
        }
        req.ifr_ifru.ifru_data = (&mut wol as *mut WolInfo).cast();
        if unsafe { libc::ioctl(socket.as_raw_fd(), 0x8946, &mut req) } != 0
            || wol.supported & wol.options & (1 << 5) == 0
        {
            continue;
        }
        if let Ok(mac) = fs::read_to_string(iface.join("address")) {
            extend_adapters(&mut adapters, &ipv4, name, mac.trim());
        }
    }
    adapters.truncate(8);
    adapters
}

#[cfg(unix)]
fn extend_adapters(out: &mut Vec<Adapter>, ipv4: &[(String, String)], name: &str, mac: &str) {
    out.extend(
        ipv4.iter()
            .filter(|(iface, _)| iface == name)
            .map(|(_, lan)| Adapter {
                mac: mac.into(),
                lan: lan.clone(),
            }),
    );
}

#[cfg(unix)]
fn ipv4_interfaces() -> Vec<(String, String)> {
    use std::{ffi::CStr, net::Ipv4Addr, ptr};
    let mut head = ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return vec![];
    }
    let mut addr = head;
    let mut interfaces = Vec::new();
    // SAFETY: getifaddrs() owns the list until freeifaddrs(). IPv4 socket
    // addresses are cast only after checking the address family.
    unsafe {
        while let Some(row) = addr.as_ref() {
            addr = row.ifa_next;
            let flags = (libc::IFF_UP | libc::IFF_BROADCAST) as libc::c_uint;
            if row.ifa_flags & flags != flags
                || row.ifa_addr.is_null()
                || row.ifa_netmask.is_null()
                || row.ifa_name.is_null()
                || i32::from((*row.ifa_addr).sa_family) != libc::AF_INET
            {
                continue;
            }
            let ip = (*row.ifa_addr.cast::<libc::sockaddr_in>()).sin_addr.s_addr;
            let mask = u32::from_be(
                (*row.ifa_netmask.cast::<libc::sockaddr_in>())
                    .sin_addr
                    .s_addr,
            );
            let prefix = mask.leading_ones();
            if !(8..=30).contains(&prefix) || mask.count_ones() != prefix {
                continue;
            }
            let ip = Ipv4Addr::from(ip.to_ne_bytes());
            if ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() {
                continue;
            }
            if let Ok(name) = CStr::from_ptr(row.ifa_name).to_str() {
                interfaces.push((name.to_owned(), format!("{ip}/{prefix}")));
            }
        }
        libc::freeifaddrs(head);
    }
    interfaces
}
