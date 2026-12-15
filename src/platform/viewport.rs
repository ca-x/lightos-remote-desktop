//! Temporary desktop modes belong to the controller. Only the capture thread
//! touches display APIs, with input paused and the old stream closed first.
use anyhow::{Context, Result, bail, ensure};
use display_control::DisplayMode;
use std::{
    ffi::{CStr, CString, c_char},
    sync::{Mutex, MutexGuard},
    time::Duration,
};
use tokio::sync::oneshot;

static GOVERNOR: Mutex<()> = Mutex::new(());
unsafe extern "C" {
    fn lrd_viewport_apply(
        name: *const c_char,
        width: u32,
        height: u32,
        scale: f64,
        target: *mut c_char,
        length: usize,
    ) -> i32;
    fn lrd_viewport_reset() -> i32;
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

#[derive(Default)]
pub(super) struct Lease(Option<MutexGuard<'static, ()>>);
impl Lease {
    pub fn active(&self) -> bool {
        self.0.is_some()
    }
    pub fn apply(&mut self, output: &str, mode: DisplayMode) -> Result<String> {
        let name = CString::new(output)?;
        let mut target = [0u8; 128];
        if self.0.is_none() {
            self.0 = Some(
                GOVERNOR
                    .try_lock()
                    .map_err(|_| anyhow::anyhow!("另一连接正在调整桌面尺寸"))?,
            );
        }
        let code = unsafe {
            lrd_viewport_apply(
                name.as_ptr(),
                mode.width,
                mode.height,
                mode.scale,
                target.as_mut_ptr().cast(),
                target.len(),
            )
        };
        ensure!(code == 0, "当前显示器不支持请求的尺寸或布局 ({code})");
        let name = CStr::from_bytes_until_nul(&target)?.to_str()?;
        ensure!(!name.is_empty(), "无法识别当前屏幕");
        Ok(name.to_owned())
    }
    pub fn restore(&mut self) -> Result<()> {
        if self.active() {
            if unsafe { lrd_viewport_reset() } != 0 {
                bail!("无法自动恢复显示模式，请检查本机显示设置")
            }
            self.0 = None;
        }
        Ok(())
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let Err(error) = self.restore() {
            tracing::warn!(%error, "could not restore desktop mode");
        }
    }
}
