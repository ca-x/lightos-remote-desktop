//! A strategy changes the encoded stream only. The desktop, cursor and input
//! coordinates continue to refer to the original capture on both transports.
use super::SchedulingStrategy;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct RefreshScale {
    limit: Option<u32>,
    candidate: Option<(u32, Instant)>,
}

impl RefreshScale {
    // Quantize the link estimate. A resolution change recreates the encoder,
    // so a transient bandwidth dip must not cause a pair of keyframes.
    fn long_edge(&mut self, bps: u64, fps: u32) -> u32 {
        let per_picture = bps.saturating_sub(96_000) / u64::from(fps.max(1));
        let requested = match per_picture {
            ..=6_000 => 640,
            6_001..=12_000 => 960,
            12_001..=24_000 => 1280,
            24_001..=50_000 => 1920,
            50_001..=100_000 => 2560,
            _ => 3840,
        };
        let current = *self.limit.get_or_insert(requested);
        if requested == current {
            self.candidate = None;
        } else if let Some((next, since)) = self.candidate
            && requested == next
        {
            let wait = if next < current { 1 } else { 4 };
            if since.elapsed() >= Duration::from_secs(wait) {
                self.limit = Some(next);
                self.candidate = None;
                return next;
            }
        } else {
            self.candidate = Some((requested, Instant::now()));
        }
        current
    }

    pub(super) fn bounds(
        &mut self,
        strategy: SchedulingStrategy,
        source: (u32, u32),
        viewport: Option<(u32, u32)>,
        link_bps: Option<u64>,
        fps: u32,
    ) -> Option<(u32, u32)> {
        let (long, short) = match strategy {
            SchedulingStrategy::DataSaver => (960, 540),
            SchedulingStrategy::RefreshFirst => {
                // On the socket path ACK pressure governs quality and pacing.
                let edge = link_bps.map_or(1920, |bps| self.long_edge(bps, fps));
                (edge, edge * 9 / 16)
            }
            SchedulingStrategy::QualityFirst => return None,
            _ => return viewport,
        };
        let (w, h) = viewport.unwrap_or(source);
        Some(if source.0 >= source.1 {
            (w.min(long), h.min(short))
        } else {
            (w.min(short), h.min(long))
        })
    }
}
