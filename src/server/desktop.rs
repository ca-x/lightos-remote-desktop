//! A desktop owns the latest raw capture and the resize transition. Waiting
//! for the transport does not pin any previous capture in a per-viewer queue.
use super::*;

pub(super) type Frames = watch::Receiver<Option<Arc<backend::Frame>>>;

pub(super) async fn open(state: &AppState) -> Result<Option<(Frames, (u32, u32))>, &'static str> {
    let mut frames = state.backend.frames();
    // A locked host can finish waking the display before its first frame.
    // Wait for the authorized surface instead of dropping the WebSocket.
    // Do not accept any controller input while its geometry is unknown.
    if frames.borrow().is_none() && state.backend.viewer_can_wake_display() {
        let first = frames.wait_for(|slot| slot.is_some());
        if !matches!(timeout(Duration::from_secs(4), first).await, Ok(Ok(_))) {
            return Err(
                "系统锁屏画面暂不可用，请重新连接。 / The system lock screen is temporarily unavailable. Please reconnect.",
            );
        }
    }
    let size = frames
        .borrow()
        .as_ref()
        .map(|frame| (frame.width, frame.height));
    Ok(size.map(|size| (frames, size)))
}

// The base physical backend can outlive a controller. Reset when this
// stream is cancelled too, including takeover during a pending resize.
pub(super) struct RestoreDisplay(pub(super) Arc<dyn DisplayController>);
impl Drop for RestoreDisplay {
    fn drop(&mut self) {
        self.0.restore();
    }
}

pub(super) fn discover_options(discovery: AppState) -> tokio::task::JoinHandle<serde_json::Value> {
    tokio::task::spawn_blocking(move || {
        discovery
            .host
            .primary_displays()
            .map(AppState::primary_options)
            .unwrap_or_else(|| discovery.desktop_options(discovery.probe_physical(false, None)))
    })
}

// Some compositors retain a disabled output and the last successful
// screenshot. A fresh, nonempty topology must confirm the disappearance
// twice. A transient probe failure or lock transition is not an unplug.
pub(super) async fn wait_for_output_removal(state: &AppState) -> Vec<DisplayOutput> {
    let Some(name) = state
        .output
        .as_ref()
        .filter(|_| state.desktop == DesktopMode::Physical && state.outputs.len() > 1)
    else {
        return std::future::pending().await;
    };
    let mut missing = false;
    loop {
        tokio::time::sleep(Duration::from_millis(if missing { 300 } else { 1200 })).await;
        if state.backend.paused() || state.backend.lock_screen_epoch().is_some() {
            missing = false;
            continue;
        }
        let displays = state.displays.clone();
        let current = tokio::task::spawn_blocking(move || displays.outputs()).await;
        match current {
            Ok(Ok(outputs)) if !outputs.is_empty() && !outputs.iter().any(|o| &o.name == name) => {
                if missing {
                    return outputs;
                }
                missing = true;
            }
            _ => missing = false,
        }
    }
}

pub(super) async fn wait_for_virtual_replacement(_state: &AppState) {
    #[cfg(windows)]
    if _state.desktop == DesktopMode::Virtual
        && let Some(name) = &_state.output
    {
        let mut missing = false;
        loop {
            tokio::time::sleep(Duration::from_millis(if missing { 300 } else { 1200 })).await;
            if _state.backend.lock_screen_epoch().is_some() {
                missing = false;
                continue;
            }
            let name = name.clone();
            let replaced = tokio::task::spawn_blocking(move || {
                crate::platform::windows::virtual_output_replaced(&name)
            })
            .await
            .unwrap_or(false);
            if missing && replaced {
                return;
            }
            missing = replaced;
        }
    }
    std::future::pending().await
}

pub(super) fn frame_privacy_current(backend: &dyn DesktopBackend, epoch: u64) -> bool {
    !backend.paused() && !backend.is_stopped() && backend.privacy_epoch() == epoch
}

// Display mode switches and capture callbacks are asynchronous. Keep applying
// the previous video limit to old frames so a rotation does not create a third,
// short-lived encoder for the old desktop fitted into the new viewport.
#[derive(Default)]
pub(crate) struct VideoBounds {
    limit: Option<(u32, u32)>,
    transition: Option<ResizeTransition>,
}

struct ResizeTransition {
    target: (u32, u32),
    previous: Option<(u32, u32)>,
    since: Instant,
}

impl VideoBounds {
    pub(super) fn cancel_resize(&mut self) {
        self.transition = None;
    }
    pub(super) fn update(&mut self, request: &serde_json::Value) -> anyhow::Result<bool> {
        let limit = parse_video_bounds(request)?;
        let changed = self.limit != limit;
        self.limit = limit;
        Ok(changed)
    }

    pub(super) fn resizing(&mut self, target: (u32, u32)) {
        let previous = self.transition.as_ref().map_or(self.limit, |t| t.previous);
        self.transition = Some(ResizeTransition {
            target,
            previous,
            since: Instant::now(),
        });
    }

    pub(super) fn for_frame(&mut self, source: (u32, u32)) -> Option<(u32, u32)> {
        if let Some(t) = &self.transition {
            // Some compositors report logical rather than backing dimensions.
            // Never block delivery or wait indefinitely for an exact match.
            if source != t.target && t.since.elapsed() < Duration::from_millis(350) {
                return t.previous;
            }
            self.transition = None;
        }
        self.limit
    }
}

/// null explicitly restores native encoding. Missing/malformed bounds must not
/// silently alter a running stream or trigger an unbounded allocation.
pub(super) fn parse_video_bounds(value: &serde_json::Value) -> anyhow::Result<Option<(u32, u32)>> {
    #[derive(Deserialize)]
    struct Bounds {
        width: u32,
        height: u32,
    }
    let bounds: Option<Bounds> = serde_json::from_value(
        value
            .get("max_size")
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("missing video max_size"))?,
    )?;
    bounds
        .map(|bounds| {
            anyhow::ensure!(
                (1..=8192).contains(&bounds.width)
                    && (1..=8192).contains(&bounds.height)
                    && u64::from(bounds.width) * u64::from(bounds.height) <= 33_554_432,
                "invalid video max_size"
            );
            Ok((bounds.width, bounds.height))
        })
        .transpose()
}

// Wait before reading the latest capture so stale raw frames are discarded.
// Refreshes (policy changes, native skips) also work without a pixel notification.
pub(super) async fn wait_for_capture<T>(
    frames: &mut watch::Receiver<T>,
    refresh: bool,
    deadline: Option<Instant>,
    refine: Option<Instant>,
    next_picture: Option<Instant>,
) -> Result<bool, watch::error::RecvError> {
    // The selected cadence gates raw capture only. This future is cancelled
    // by control, input or transport events without consuming a watch update.
    if let Some(at) = next_picture.filter(|at| *at > Instant::now()) {
        tokio::time::sleep_until(at.into()).await;
    }
    if let Some(at) = refine.filter(|_| !refresh) {
        tokio::select! {
            biased;
            result = wait_for_video_frame(frames, false, deadline) => result.map(|_|true),
            _ = tokio::time::sleep_until(deadline.unwrap_or(at).max(at).into()) => Ok(false),
        }
    } else {
        wait_for_video_frame(frames, refresh, deadline)
            .await
            .map(|_| !refresh)
    }
}

pub(super) async fn wait_for_video_frame<T>(
    frames: &mut watch::Receiver<T>,
    refresh: bool,
    deadline: Option<Instant>,
) -> Result<(), watch::error::RecvError> {
    // Back off only a retry of the same skipped frame. New damage always
    // wins, even when a retry timer is pending.
    if refresh && let Some(at) = deadline.filter(|at| *at > Instant::now()) {
        return tokio::select! {
            changed = frames.changed() => changed,
            _ = tokio::time::sleep_until(at.into()) => Ok(()),
        };
    }
    if refresh {
        Ok(())
    } else {
        frames.changed().await
    }
}
