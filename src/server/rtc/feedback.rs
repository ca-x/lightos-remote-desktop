//! Leave retransmissions room on a congested path. Never change the RTC
//! pacer or its bandwidth estimate, only the encoder and picture admission.
use super::{Duration, Instant};
use lzc_rtc::Stats;

pub(super) const INITIAL_BPS: u64 = 4_000_000;

pub(super) struct Reports {
    previous: Stats,
    last_loss: Option<Instant>,
    estimate: u64,
    budget: u64,
    checked: Option<u32>,
    idle: Option<u32>,
    since: Instant,
    bytes: u64,
}

impl Reports {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            previous: Stats::default(),
            last_loss: None,
            estimate: INITIAL_BPS,
            budget: INITIAL_BPS,
            checked: None,
            idle: None,
            since: now,
            bytes: 0,
        }
    }

    pub(super) fn update(&mut self, rate: Option<u64>, now: Instant) -> Option<(u64, u64)> {
        let estimate = rate.unwrap_or(self.estimate);
        let percent = match self
            .last_loss
            .map(|t| now.saturating_duration_since(t).as_millis())
        {
            Some(0..=1250) => 60,
            Some(1251..=1750) => 80,
            _ => 100,
        };
        let allowed = estimate.saturating_mul(percent) / 100;
        if self.budget == allowed && self.estimate == estimate {
            return None;
        }
        self.budget = allowed;
        self.estimate = estimate;
        Some((estimate, allowed))
    }

    pub(super) fn observe(
        &mut self,
        now: Instant,
        stats: Stats,
        rtp: Option<u32>,
    ) -> Option<(u32, bool)> {
        let prev = std::mem::replace(&mut self.previous, stats);
        let packets = stats.video_packets.saturating_sub(prev.video_packets);
        let requests = stats.video_nacks.saturating_sub(prev.video_nacks);
        let repairs = stats
            .video_retransmits
            .saturating_sub(prev.video_retransmits);
        // NACK counts are reports, not lost packet counts. A single report
        // can describe many packets, including previously requested ones.
        if (repairs >= 5 && repairs * 20 >= packets) || (requests >= 4 && requests * 25 >= packets)
        {
            self.last_loss = Some(now);
        }
        let rtp = rtp?;
        // If the final picture vanishes in its entirety, no later sequence
        // number reveals the gap. Send one quiet checkpoint even without
        // a NACK. A matching timestamp never requests another picture.
        if packets == 0 && self.idle != Some(rtp) {
            self.idle = Some(rtp);
            self.checked = Some(rtp);
            return Some((rtp, true));
        }
        if requests != 0 && self.checked != Some(rtp) {
            self.checked = Some(rtp);
            return Some((rtp, false));
        }
        None
    }

    // The smaller internal feedback interval must not cause extra browser
    // getStats calls or change the units of the one-second bitrate display.
    pub(super) fn bitrate(&mut self, now: Instant, total: u64) -> Option<u64> {
        let interval = now.saturating_duration_since(self.since);
        if interval < Duration::from_secs(1) {
            return None;
        }
        let sent = total.saturating_sub(self.bytes);
        self.since = now;
        self.bytes = total;
        Some((sent as f64 * 8. / interval.as_secs_f64()) as u64)
    }
}
