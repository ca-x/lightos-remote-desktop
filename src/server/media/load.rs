//! Network capacity and encoding capacity can change independently. Measure
//! work before the socket write, excluding startup, repairs and static passes.
use super::{Instant, SchedulingStrategy, frame::Picture};
use std::time::Duration;

const EDGES: [u32; 9] = [640, 800, 960, 1280, 1600, 1920, 2560, 3200, 3840];

struct Window {
    start: Instant,
    last: Instant,
    size: (u32, u32),
    busy: Duration,
    longest: Duration,
    codec: Duration,
    frames: u32,
}

#[derive(Default)]
pub(super) struct EncodeLoad {
    source: (u32, u32),
    limit: Option<u32>,
    requested_edge: u32,
    window: Option<Window>,
    slow: u8,
    fast: u8,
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
        let Some(edge) = self.limit else {
            return requested;
        };
        let (w, h) = super::fit_dimensions(source, requested);
        self.requested_edge = w.max(h);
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
        if let Some(w) = &self.window
            && (w.size != picture.size
                || started.saturating_duration_since(w.last) > Duration::from_millis(350))
        {
            self.window = None;
            self.slow = 0;
            self.fast = 0;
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
        let cost = work * f64::from(fps) / f64::from(w.frames - 1);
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
        let floor = if automatic { 960 } else { 640 };
        let threshold = if automatic { 1.35 } else { 0.95 };
        // A slow receiver can leave the encoder idle between equally
        // expensive frames. Only count mixed pressure when encoding alone
        // substantially exceeds the target frame time.
        if (busy > 0.70 && cost > threshold) || (busy > 0.40 && cost > threshold * 1.5) {
            self.fast = 0;
            self.slow += 1;
            if self.slow >= 2 {
                self.slow = 0;
                if let Some(&next) = EDGES
                    .iter()
                    .rev()
                    .find(|&&n| n >= floor && n * 8 <= edge * 7)
                {
                    self.limit = Some(next);
                }
            }
        } else {
            self.slow = 0;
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
            if estimate * scale * scale < threshold * 0.8 {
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
