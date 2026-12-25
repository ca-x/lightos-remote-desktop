//! Temporary desktop modes belong to the controller. Acquire a primary before
//! opening capture, then resize only with input paused and old frames cleared.
use anyhow::{Context, Result, bail, ensure};
use display_control::DisplayMode;
use std::{
    ffi::{CStr, CString, c_char},
    sync::Mutex,
    time::Duration,
};
use tokio::sync::oneshot;

static PRIMARY_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static GOVERNOR: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
unsafe extern "C" {
    fn lrd_viewport_apply(
        name: *const c_char,
        width: u32,
        height: u32,
        scale: f64,
        target: *mut c_char,
        length: usize,
        #[cfg(windows)] max_hz: u32,
    ) -> i32;
    fn lrd_viewport_reset() -> i32;
    fn lrd_virtual_status() -> i32;
    fn lrd_virtual_output(name: *const c_char) -> bool;
    fn lrd_virtual_start(
        target: *mut c_char,
        length: usize,
        width: u32,
        height: u32,
        scale: f64,
        max_hz: u32,
        standby: bool,
    ) -> i32;
    fn lrd_virtual_stop() -> i32;
}

pub(super) enum Request {
    Resize(DisplayMode, oneshot::Sender<Result<DisplayMode>>),
    Restore,
}

#[derive(Default)]
pub(super) struct Mailbox(Mutex<Option<Request>>);
impl Mailbox {
    pub async fn resize(&self, mode: DisplayMode) -> Result<DisplayMode> {
        mode.validate()?;
        let (reply, waiting) = oneshot::channel();
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Request::Resize(mode, reply));
        tokio::time::timeout(Duration::from_secs(10), waiting)
            .await
            .context("调整桌面尺寸超时")?
            .context("桌面尺寸请求已取消")?
    }
    pub fn restore(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Request::Restore);
    }
    pub fn take(&self) -> Option<Request> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

pub(super) fn status() -> super::PrimaryDisplays {
    let flags = unsafe { lrd_virtual_status() };
    let virtual_supported = flags >= 0 && flags & 1 != 0;
    #[cfg(windows)]
    // A captureable Windows placeholder can keep ordinary access working
    // before the user has approved driver setup. It is not a physical screen
    // for headless startup, and a lock screen must use the protected route.
    let fallback = super::windows::locked_console_session()
        || (flags >= 0
            && flags & 8 != 0
            && !virtual_supported
            && !super::windows_vdd::relay_can_install());
    #[cfg(not(windows))]
    let fallback = false;
    super::PrimaryDisplays {
        physical: flags < 0
            || flags & 2 != 0
            || flags & 4 != 0 && PRIMARY_ACTIVE.load(std::sync::atomic::Ordering::Acquire)
            || fallback,
        virtual_supported,
        #[cfg(windows)]
        virtual_setup: (flags >= 0 && flags & 1 == 0 && super::windows_vdd::supported())
            .then(super::windows_vdd::setup_state),
        #[cfg(not(windows))]
        virtual_setup: None,
        unavailable_reason: if flags < 0 {
            "无法确认当前显示配置，请刷新后重试"
        } else if cfg!(windows) {
            "The Windows virtual display is unavailable."
        } else {
            "当前 macOS 不支持虚拟主屏"
        },
    }
}

pub(super) fn is_virtual(name: &str) -> bool {
    CString::new(name).is_ok_and(|name| unsafe { lrd_virtual_output(name.as_ptr()) })
}

pub(super) fn virtual_only() -> bool {
    let flags = unsafe { lrd_virtual_status() };
    flags >= 0 && flags & 3 == 1
}

fn start_primary(initial: Option<DisplayMode>, max_hz: u32, standby: bool) -> Result<String> {
    let mut target = [0u8; 128];
    let (width, height, scale) = initial.map_or((0, 0, 1.), |m| (m.width, m.height, m.scale));
    let code = unsafe {
        lrd_virtual_start(
            target.as_mut_ptr().cast(),
            target.len(),
            width,
            height,
            scale,
            max_hz,
            standby,
        )
    };
    #[cfg(target_os = "macos")]
    match code {
        -2 => bail!("macOS 未能创建虚拟显示器，请重新连接"),
        -3 => bail!("macOS 已创建虚拟显示器，但未能将它设为主屏，请重新连接"),
        -4 => bail!("macOS 配置虚拟显示器时发生异常，请重新连接"),
        -5 => bail!("macOS 无法停用本机显示器，请切回普通桌面或重试"),
        _ => {}
    }
    ensure!(code == 0, "无法启用虚拟主屏 ({code})");
    let name = CStr::from_bytes_until_nul(&target)?.to_str()?;
    ensure!(!name.is_empty(), "无法识别虚拟主屏");
    Ok(name.to_owned())
}

#[cfg(windows)]
fn owner_process() -> Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    Ok(Command::new(std::env::current_exe()?)
        .arg("--internal-display-owner")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .spawn()?)
}

// The physical display owner has one immutable target. Its pipe is private to
// this session. On EOF, including a crashed capture host, restore the display.
#[cfg(windows)]
fn own_physical(mut input: impl std::io::Read) -> Result<()> {
    use std::io::Write;

    let mut len = [0u8];
    input.read_exact(&mut len)?;
    ensure!((1..32).contains(&len[0]), "invalid display name length");
    let mut bytes = vec![0; usize::from(len[0])];
    input.read_exact(&mut bytes)?;
    let name = std::str::from_utf8(&bytes)?;
    ensure!(
        name.strip_prefix(r"\\.\DISPLAY")
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())),
        "invalid physical display"
    );
    let name = CString::new(bytes)?;
    let session = (|| -> Result<()> {
        let mut output = std::io::stdout().lock();
        let mut size = [0; 4];
        while input.read(&mut size[..1])? != 0 {
            input.read_exact(&mut size[1..])?;
            let [a, b, c, d] = size;
            let mode = DisplayMode {
                width: u16::from_le_bytes([a, b]).into(),
                height: u16::from_le_bytes([c, d]).into(),
                scale: 1.,
            };
            mode.validate()?;
            let mut target = [0u8; 128];
            let status = unsafe {
                lrd_viewport_apply(
                    name.as_ptr(),
                    mode.width,
                    mode.height,
                    1.,
                    target.as_mut_ptr().cast(),
                    target.len(),
                    0,
                )
            };
            output.write_all(&status.to_le_bytes())?;
            output.flush()?;
        }
        Ok(())
    })();
    ensure!(unsafe { lrd_viewport_reset() } == 0, "无法恢复原显示布局");
    session
}

#[cfg(windows)]
struct PhysicalOwner {
    name: String,
    child: std::process::Child,
}

#[cfg(windows)]
impl PhysicalOwner {
    fn open(name: &str) -> Result<Self> {
        use std::io::Write;
        let mut owner = Self {
            name: name.to_owned(),
            child: owner_process()?,
        };
        let input = owner
            .child
            .stdin
            .as_mut()
            .context("missing display owner input")?;
        input.write_all(&[2, name.len().try_into()?])?;
        input.write_all(name.as_bytes())?;
        Ok(owner)
    }

    fn apply(&mut self, name: &str, mode: DisplayMode) -> Result<String> {
        use std::io::{Read, Write};
        ensure!(name == self.name, "display changed during resize");
        let [a, b] = u16::try_from(mode.width)?.to_le_bytes();
        let [c, d] = u16::try_from(mode.height)?.to_le_bytes();
        self.child
            .stdin
            .as_mut()
            .context("missing display owner input")?
            .write_all(&[a, b, c, d])?;
        let mut result = [0u8; 4];
        self.child
            .stdout
            .as_mut()
            .context("missing display owner output")?
            .read_exact(&mut result)?;
        let status = i32::from_le_bytes(result);
        ensure!(status == 0, "当前显示器不支持请求的尺寸或布局 ({status})");
        Ok(self.name.clone())
    }

    fn close(&mut self) -> Result<()> {
        self.child.stdin.take();
        ensure!(
            self.child.wait()?.success(),
            "无法自动恢复显示模式，请检查本机显示设置"
        );
        Ok(())
    }
}

#[cfg(windows)]
impl Drop for PhysicalOwner {
    fn drop(&mut self) {
        if self.child.stdin.is_some() {
            let _ = self.close();
        }
    }
}

// A temporary Windows topology can outlive a crashed capture process.
// A companion holds the saved topology until the host closes its pipe.
#[cfg(windows)]
pub fn display_owner() -> Result<()> {
    use std::io::{Read, Write};
    let mut input = std::io::stdin().lock();
    let mut command = [0u8];
    input.read_exact(&mut command)?;
    let _layout_lock = super::windows::display_layout_lock()?;
    if command == [2] {
        return own_physical(input);
    }
    // 1 = virtual primary, 2 = physical, 3 = virtual with monitor standby.
    let standby = command == [3];
    ensure!(command == [1] || standby, "invalid display request");
    let mut dimensions = [0u8; 5];
    input.read_exact(&mut dimensions)?;
    let [a, b, c, d, rate] = dimensions;
    ensure!(
        matches!(rate, 60 | 90 | 120),
        "invalid virtual refresh rate"
    );
    let mode = DisplayMode {
        width: u16::from_le_bytes([a, b]).into(),
        height: u16::from_le_bytes([c, d]).into(),
        scale: 1.,
    };
    // The Windows display owner always activates only the MttVDD path.
    let name = start_primary(mode.validate().ok().map(|_| mode), u32::from(rate), standby)?;
    let session = (|| -> std::io::Result<()> {
        let mut output = std::io::stdout().lock();
        writeln!(output, "{name}")?;
        output.flush()?;
        let _ = input.read(&mut command)?;
        Ok(())
    })();
    ensure!(unsafe { lrd_virtual_stop() } == 0, "无法恢复原显示布局");
    session?;
    Ok(())
}

struct Primary {
    #[cfg(windows)]
    process: std::process::Child,
}
impl Primary {
    #[cfg(target_os = "macos")]
    fn open(initial: Option<DisplayMode>, max_hz: u32, standby: bool) -> Result<(Self, String)> {
        let name = start_primary(initial, max_hz, standby)?;
        Ok((Self {}, name))
    }

    #[cfg(windows)]
    fn open(initial: Option<DisplayMode>, max_hz: u32, standby: bool) -> Result<(Self, String)> {
        use std::io::{BufRead, BufReader, Write};
        let process = owner_process()?;
        let mut owner = Self { process };
        let pipe = owner
            .process
            .stdout
            .take()
            .context("missing display owner pipe")?;
        let (reply, wait) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("display-owner-ready".into())
            .spawn(move || {
                let _ = reply.send(BufReader::new(pipe).lines().next());
            })?;
        // The display owner is the same executable. Send the validated
        // dimensions and rate before it picks a mode, retaining EOF for restoration.
        let (width, height) = initial.map_or((0, 0), |m| (m.width as u16, m.height as u16));
        let [a, b] = width.to_le_bytes();
        let [c, d] = height.to_le_bytes();
        owner
            .process
            .stdin
            .as_mut()
            .context("missing display control pipe")?
            .write_all(&[if standby { 3 } else { 1 }, a, b, c, d, max_hz as u8])?;
        let name = wait
            .recv_timeout(Duration::from_secs(8))
            .context("虚拟主屏初始化超时")?
            .context("无法启用虚拟主屏，请检查 MttVDD 驱动和显示设置")??;
        ensure!(
            name.starts_with(r"\\.\DISPLAY"),
            "无效的 Windows 虚拟显示器"
        );
        Ok((owner, name))
    }
}
impl Drop for Primary {
    fn drop(&mut self) {
        #[cfg(windows)]
        let restored = {
            self.process.stdin.take();
            self.process.wait().is_ok_and(|s| s.success())
        };
        #[cfg(target_os = "macos")]
        let restored = unsafe { lrd_virtual_stop() } == 0;
        PRIMARY_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
        if !restored {
            tracing::warn!("could not restore virtual primary layout");
        }
    }
}

pub(super) struct Lease {
    primary: Option<Primary>,
    pub standby: bool,
    #[cfg(windows)]
    physical: Option<PhysicalOwner>,
    #[cfg(windows)]
    max_hz: u32,
    changed: bool,
    _lock: tokio::sync::MutexGuard<'static, ()>,
}
impl Lease {
    pub fn acquire(
        virtual_primary: bool,
        initial: Option<DisplayMode>,
        fps: u32,
        standby: bool,
    ) -> Result<(Self, Option<String>)> {
        let lock = GOVERNOR
            .try_lock()
            .context("另一连接正在恢复显示器，请稍后重试")?;
        // Only change the temporary virtual primary. At 60 FPS, let WGC
        // sample every other refresh on drivers that support 120 Hz. Keep
        // the encoder cap and the original mode fallback order.
        let max_hz = match fps {
            120.. => 120,
            90.. => 90,
            #[cfg(windows)]
            60 => 120,
            _ => 60,
        };
        let (primary, name) = if virtual_primary {
            let (owner, name) = Primary::open(initial, max_hz, standby)?;
            ensure!(
                !standby || virtual_only(),
                "本机显示器仍在输出，无法进入待机"
            );
            PRIMARY_ACTIVE.store(true, std::sync::atomic::Ordering::Release);
            (Some(owner), Some(name))
        } else {
            (None, None)
        };
        Ok((
            Self {
                primary,
                standby,
                #[cfg(windows)]
                physical: None,
                #[cfg(windows)]
                max_hz: if virtual_primary { max_hz } else { 0 },
                changed: false,
                _lock: lock,
            },
            name,
        ))
    }
    pub fn is_virtual(&self) -> bool {
        self.primary.is_some()
    }
    pub fn active(&self) -> bool {
        self.changed
    }
    pub fn apply(&mut self, output: &str, mode: DisplayMode) -> Result<String> {
        #[cfg(windows)]
        if !self.is_virtual() {
            if self.physical.is_none() {
                self.physical = Some(PhysicalOwner::open(output)?);
            }
            self.changed = true;
            return self
                .physical
                .as_mut()
                .context("missing display owner")?
                .apply(output, mode);
        }
        let name = CString::new(output)?;
        let mut target = [0u8; 128];
        self.changed = true;
        let code = unsafe {
            lrd_viewport_apply(
                name.as_ptr(),
                mode.width,
                mode.height,
                mode.scale,
                target.as_mut_ptr().cast(),
                target.len(),
                #[cfg(windows)]
                self.max_hz,
            )
        };
        ensure!(code == 0, "当前显示器不支持请求的尺寸或布局 ({code})");
        let name = CStr::from_bytes_until_nul(&target)?.to_str()?;
        ensure!(!name.is_empty(), "无法识别当前屏幕");
        Ok(name.to_owned())
    }
    pub fn restore(&mut self) -> Result<()> {
        if self.active() {
            #[cfg(windows)]
            if let Some(mut owner) = self.physical.take() {
                self.changed = false;
                return owner.close();
            }
            if unsafe { lrd_viewport_reset() } != 0 {
                bail!("无法自动恢复显示模式，请检查本机显示设置")
            }
            self.changed = false;
        }
        Ok(())
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        // On Mac the CGVirtualDisplay itself disappears on drop. Avoid
        // another mode change while tearing down its capture stream.
        if !(cfg!(target_os = "macos") && self.is_virtual())
            && let Err(error) = self.restore()
        {
            tracing::warn!(%error, "could not restore desktop mode");
        }
    }
}
