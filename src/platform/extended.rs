//! Optional extension of the current login. This must never satisfy an
//! independent Linux session request or be selected on the lock screen.
use super::*;
use anyhow::Context;
use serde_json::json;
use std::{ffi::CStr, sync::Mutex, time::Duration};

static GOVERNOR: Mutex<()> = Mutex::new(());
const ADD: &str = "lzc-extended";
const REMOVE: &str = "lzc-release-extended";
unsafe extern "C" {
    fn lrd_extended(action: i32, name: *mut std::ffi::c_char, len: usize) -> i32;
}
fn apply(action: i32) -> (i32, String) {
    let mut name = [0u8; 128];
    let status = unsafe { lrd_extended(action, name.as_mut_ptr().cast(), name.len()) };
    let name = CStr::from_bytes_until_nul(&name)
        .ok()
        .and_then(|s| s.to_str().ok())
        .unwrap_or_default();
    (status, name.to_owned())
}
pub fn info() -> serde_json::Value {
    let Ok(_guard) = GOVERNOR.try_lock() else {
        return serde_json::Value::Null;
    };
    let (code, name) = apply(0);
    json!({"available":code>=0,"owned":code==1,"name":name,
        "reason":if code>=0 {""} else if cfg!(windows){"未检测到可用的 Virtual Display Driver (MttVDD)"}else{"系统暂不支持创建虚拟扩展屏"}})
}
pub fn select(
    platform: &dyn NativePlatform,
    output: Option<String>,
    surface: NativeSurface,
    cancelled: &AtomicBool,
) -> Result<Option<String>> {
    let action = match output.as_deref() {
        Some(ADD) => 1,
        Some(REMOVE) => 2,
        _ => return Ok(output),
    };
    ensure!(
        matches!(surface, NativeSurface::Desktop),
        "请先解锁当前登录会话"
    );
    let _guard = GOVERNOR
        .lock()
        .map_err(|_| anyhow::anyhow!("display control unavailable"))?;
    let (before, previous) = apply(0);
    ensure!(before >= 0, "虚拟扩展屏不可用，请检查系统或显示驱动");
    if action == 2 {
        if before == 0 {
            return Ok(None);
        }
        ensure!(before == 1, "只能释放由懒猫远程创建的扩展屏");
        ensure!(
            platform.displays()?.iter().any(|o| o.name != previous),
            "请先连接其他显示器"
        );
    }
    let (code, name) = apply(action);
    ensure!(code >= 0, "创建或释放虚拟扩展屏失败，已保留其他显示器");
    for _ in 0..50 {
        if cancelled.load(std::sync::atomic::Ordering::Acquire) {
            break;
        }
        if let Ok(displays) = platform
            .displays()
            .inspect_err(|e| tracing::debug!(%e,"waiting for extended display geometry"))
        {
            if action == 1 && !name.is_empty() && displays.iter().any(|o| o.name == name) {
                return Ok(Some(name));
            }
            if action == 2 && displays.iter().all(|o| o.name != previous) {
                return Ok(Some(
                    displays.first().context("找不到可用的物理屏")?.name.clone(),
                ));
            }
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    if action == 1 && before == 0 {
        apply(2);
    }
    anyhow::bail!("虚拟扩展屏未就绪，请选择其他显示器")
}
