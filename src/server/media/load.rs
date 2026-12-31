//! Network capacity and encoding capacity can change independently. Measure
//! work before the socket write, excluding startup, repairs and static passes.
use super::{Instant, SchedulingStrategy, frame::Picture};
use std::time::Duration;

const EDGES: [u32; 9] = [640, 800, 960, 1280, 1600, 1920, 2560, 3200, 3840];

// Missing a high-refresh deadline alone is not a reason to blur desktop
// text. Keep up to QHD native unless encoding takes over 1/15 s per frame.
// Larger surfaces can save substantially more work by stepping down to QHD.
// These thresholds only decide whether to resize, never when to send.
fn resize_threshold(automatic: bool, edge: u32, fps: u32) -> f64 {
    if !automatic {
        return 0.95;
    }
    let cadence = if edge <= 2560 { 15. } else { 25. };
    (f64::from(fps) / cadence).max(1.35)
}

struct Window {
    start: Instant,
    last: Instant,
    size: (u32, u32),
    busy: Duration,
    longest: Duration,
    codec: Duration,
    frames: u32,
}

// A smaller frame may still be waiting on the same capture GPU or paying
// for a resize. Compare two live windows on each side of an Auto downshift.
#[derive(Clone, Copy)]
struct Sample {
    work_s: f64,
    period_s: f64,
}

impl Sample {
    fn mean(self, other: Self) -> Self {
        Self {
            work_s: (self.work_s + other.work_s) / 2.,
            period_s: (self.period_s + other.period_s) / 2.,
        }
    }
}

struct Downshift {
    previous: Option<u32>,
    before: Sample,
    first: Option<Sample>,
}

#[derive(Default)]
pub(super) struct EncodeLoad {
    source: (u32, u32),
    limit: Option<u32>,
    requested_edge: u32,
    window: Option<Window>,
    slow: Option<Sample>,
    fast: u8,
    downshift: Option<Downshift>,
    retry_after: Option<Instant>,
}

impl EncodeLoad {
    pub fn limit(&self) -> Option<u32> {
        self.limit
    }

    pub fn bounds(
        &mut self,
        source: (u32, u32),
        requested: Option<(u32, u32)>,
    ) -> Option<(u32, u32)> {
        if self.source != source {
            *self = Self {
                source,
                ..Self::default()
            };
        }
        let (w, h) = super::fit_dimensions(source, requested);
        if self.requested_edge != w.max(h) {
            // A change in the user's viewport or the network budget makes
            // samples incomparable. Do not attribute that resize to encode.
            self.requested_edge = w.max(h);
            self.downshift = None;
            self.retry_after = None;
            self.slow = None;
            self.fast = 0;
            self.window = None;
        }
        let Some(edge) = self.limit else {
            return requested;
        };
        let (w, h) = requested.unwrap_or(source);
        Some((w.min(edge), h.min(edge)))
    }

    pub fn observe(&mut self, picture: &Picture, viewer_hz: u32, codec_start: Instant) {
        let automatic = match picture.policy.strategy {
            SchedulingStrategy::Auto => true,
            SchedulingStrategy::RefreshFirst => false,
            _ => return,
        };
        if picture.timing.refinement || picture.refresh {
            return;
        }
        let now = Instant::now();
        let started = picture.timing.started;
        let fps = picture.policy.fps.min(viewer_hz).max(1);
        if let Some(w) = &self.window {
            let gap = started.saturating_duration_since(w.last) > Duration::from_millis(350);
            if gap {
                self.downshift = None;
            }
            if w.size != picture.size || gap {
                self.window = None;
                self.slow = None;
                self.fast = 0;
            }
        }
        let w = self.window.get_or_insert(Window {
            start: started,
            last: started,
            size: picture.size,
            busy: Duration::ZERO,
            longest: Duration::ZERO,
            codec: Duration::ZERO,
            frames: 0,
        });
        w.last = now;
        // Remove the largest outlier rather than truncating every long
        // frame. Under CPU contention repeated stalls are real busy time.
        let elapsed = now.duration_since(started);
        w.busy += elapsed;
        w.codec += now.duration_since(codec_start);
        w.longest = w.longest.max(elapsed);
        w.frames += 1;
        let span = now.duration_since(w.start);
        if span < Duration::from_secs(1) || w.frames < 4 {
            return;
        }
        let work = (w.busy - w.longest).as_secs_f64();
        let sample = Sample {
            work_s: work / f64::from(w.frames - 1),
            period_s: span.as_secs_f64() / f64::from(w.frames),
        };
        let cost = sample.work_s * f64::from(fps);
        let busy = work / (span - w.longest).as_secs_f64().max(0.001);
        let codec_cost = w.codec.as_secs_f64() * f64::from(fps) / f64::from(w.frames);
        // Retain the boundary to detect idle gaps and a size change even
        // when they happen immediately after completing a window.
        w.start = now;
        w.frames = 0;
        w.busy = Duration::ZERO;
        w.codec = Duration::ZERO;
        w.longest = Duration::ZERO;
        let edge = picture.size.0.max(picture.size.1);
        // On a capable link Auto should keep desktop text legible. Encoding
        // pressure alone may step down to Full HD, never below it. A smaller
        // source, viewport, receiver or network budget still takes precedence.
        let floor = if automatic { 1920 } else { 640 };
        let threshold = resize_threshold(automatic, edge, fps);
        if let Some(trial) = &mut self.downshift {
            if let Some(first) = trial.first {
                let after = first.mean(sample);
                // Require at least 1/8 less work or time per delivered
                // picture to justify losing an entire resolution step.
                let restore = after.work_s > trial.before.work_s * 0.875
                    && after.period_s > trial.before.period_s * 0.875;
                if restore {
                    self.limit = trial.previous;
                    self.retry_after = Some(now + Duration::from_secs(30));
                }
                self.downshift = None;
                if restore {
                    self.slow = None;
                    self.fast = 0;
                    return;
                }
            } else {
                trial.first = Some(sample);
            }
        }
        // A slow receiver can leave the encoder idle between equally
        // expensive frames. Only count mixed pressure when encoding alone
        // substantially exceeds the target frame time.
        if (busy > 0.70 && cost > threshold) || (busy > 0.40 && cost > threshold * 1.5) {
            self.fast = 0;
            if self.retry_after.is_some_and(|until| now < until) {
                return;
            }
            if let Some(previous) = self.slow.take() {
                if let Some(&next) = EDGES
                    .iter()
                    .rev()
                    .find(|&&n| n >= floor && n * 8 <= edge * 7)
                {
                    if automatic {
                        self.downshift = Some(Downshift {
                            previous: self.limit,
                            before: previous.mean(sample),
                            first: None,
                        });
                    }
                    self.limit = Some(next);
                }
            } else {
                self.slow = Some(sample);
            }
        } else {
            self.slow = None;
            // Require enough headroom for the larger surface, and a longer
            // quiet period than the downshift to avoid encoder churn.
            let Some(limit) = self.limit else { return };
            let source_edge = self.source.0.max(self.source.1);
            let next = EDGES
                .into_iter()
                .find(|&n| n > limit && n < self.requested_edge);
            let target = next.unwrap_or(self.requested_edge);
            let scale = f64::from(target) / f64::from(edge.max(1));
            // Native-sized frames no longer pay for the CPU resize. Keep
            // that cost for targets which will still need the scaler.
            let estimate = if target == source_edge && picture.size != self.source {
                codec_cost
            } else {
                cost
            };
            let target_cost = resize_threshold(automatic, target, fps);
            if estimate * scale * scale < target_cost * 0.8 {
                self.fast += 1;
                if self.fast >= 6 {
                    self.fast = 0;
                    self.limit = next;
                }
            } else {
                self.fast = 0;
            }
        }
    }
}
