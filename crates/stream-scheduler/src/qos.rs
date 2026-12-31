//! Connection policy over render acknowledgements, not an estimate of pure RTT.
use crate::SchedulingStrategy;
use serde::Serialize;
use serde_json::json;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const SAMPLE_INTERVAL: Duration = Duration::from_millis(500);
const QUALITY_COOLDOWN: Duration = Duration::from_secs(2);
const FLOOR_WINDOW: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct RateTarget {
    /// Nominal codec clock only. Live frames have no scheduling clock.
    pub fps: u32,
    /// Encoder budget relative to the configured per-frame quality, not a
    /// perceptual quality measurement. Quality first always keeps this at100.
    pub quality_percent: u32,
}

#[derive(Clone)]
pub(crate) struct AdaptiveRate {
    configured_fps: u32,
    strategy: SchedulingStrategy,
    scalable: bool,
    target: RateTarget,
    baseline: Option<Duration>,
    delays: VecDeque<Duration>,
    excess: Duration,
    last_sample: Option<Instant>,
    changed_at: Option<Instant>,
    last_quality_cut: Option<Instant>,
    last_recovery: Option<Instant>,
    last_brake: Option<Instant>,
    stall_ticks: u32,
    bad: u32,
    good: u32,
    reason: &'static str,
}

impl AdaptiveRate {
    pub(crate) fn new(configured_fps: u32, strategy: SchedulingStrategy) -> Self {
        Self {
            configured_fps,
            strategy,
            scalable: false,
            target: RateTarget {
                fps: configured_fps,
                quality_percent: 100,
            },
            baseline: None,
            delays: VecDeque::new(),
            excess: Duration::ZERO,
            last_sample: None,
            changed_at: None,
            last_quality_cut: None,
            last_recovery: None,
            last_brake: None,
            stall_ticks: 0,
            bad: 0,
            good: 0,
            reason: "startup",
        }
    }
    pub(crate) fn set_quality_scalable(&mut self, scalable: bool) {
        self.scalable = scalable;
        if !scalable {
            self.target.quality_percent = 100;
        }
    }
    pub(crate) fn reset(&mut self, strategy: SchedulingStrategy) {
        let scalable = self.scalable;
        *self = Self::new(self.configured_fps, strategy);
        self.scalable = scalable;
    }
    pub(crate) fn target(&self) -> RateTarget {
        self.target
    }
    pub(crate) fn baseline_delay(&self) -> Option<Duration> {
        self.baseline
    }
    fn threshold(&self) -> Duration {
        Duration::from_millis(match self.strategy {
            SchedulingStrategy::LowLatency => 100,
            SchedulingStrategy::Smooth | SchedulingStrategy::RefreshFirst => 220,
            _ => 150,
        })
    }
    fn quality_scalable(&self) -> bool {
        self.scalable && self.strategy != SchedulingStrategy::QualityFirst
    }
    fn learn_floor(&mut self, delay: Duration) {
        self.baseline = Some(self.baseline.unwrap_or(delay).min(delay));
        if self.delays.len() == FLOOR_WINDOW {
            self.delays.pop_front();
        }
        self.delays.push_back(delay);
        if self.delays.len() == FLOOR_WINDOW {
            let low = *self.delays.iter().min().unwrap();
            let high = *self.delays.iter().max().unwrap();
            let older_min = *self.delays.iter().take(FLOOR_WINDOW / 2).min().unwrap();
            let recent_min = *self.delays.iter().skip(FLOOR_WINDOW / 2).min().unwrap();
            // A settled new path may replace an old minimum. Even a slow
            // growing queue must not be absorbed into the path baseline.
            if high.saturating_sub(low) <= Duration::from_millis(20) && recent_min <= older_min {
                let floor = self.baseline.unwrap();
                self.baseline =
                    Some(floor + low.saturating_sub(floor).min(Duration::from_millis(25)));
            }
        }
        self.excess = delay.saturating_sub(self.baseline.unwrap());
    }
    fn changed(&mut self, now: Instant, reason: &'static str) {
        self.changed_at = Some(now);
        self.reason = reason;
    }
    pub(crate) fn observe(&mut self, sent: Instant, now: Instant) {
        if self.last_brake.is_some_and(|at| sent <= at)
            || self.changed_at.is_some_and(|at| sent < at)
            || self
                .last_sample
                .is_some_and(|at| now.saturating_duration_since(at) < SAMPLE_INTERVAL)
        {
            return;
        }
        self.last_sample = Some(now);
        self.stall_ticks = 0;
        self.learn_floor(now.saturating_duration_since(sent));
        if self.excess >= self.threshold() {
            self.good = 0;
            self.bad = self.bad.saturating_add(1);
            // Keep text readable under pressure. Flight credit still bounds
            // the number of pending pictures, even for a stalled receiver.
            let floor = if self.strategy == SchedulingStrategy::Auto {
                60
            } else {
                20
            };
            if self.bad >= 2
                && self.quality_scalable()
                && self.target.quality_percent > floor
                && self
                    .last_quality_cut
                    .is_none_or(|at| now.saturating_duration_since(at) >= QUALITY_COOLDOWN)
            {
                // Avoid large visible quality steps on a short queue spike.
                // Keep aggressive braking for sustained stalls and low latency.
                let percent = if self.strategy == SchedulingStrategy::Auto {
                    85
                } else {
                    75
                };
                self.target.quality_percent =
                    (self.target.quality_percent * percent / 100).max(floor);
                self.last_quality_cut = Some(now);
                self.bad = 0;
                self.changed(now, "encoder_budget");
            }
            return;
        }
        self.bad = 0;
        if self.excess > self.threshold() / 2 {
            self.good = 0;
            return;
        }
        self.good = self.good.saturating_add(1);
        if self.good >= 2
            && self
                .last_recovery
                .is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_secs(1))
        {
            let before = self.target;
            if self.strategy != SchedulingStrategy::Auto
                || self
                    .last_quality_cut
                    .is_none_or(|at| now.saturating_duration_since(at) >= QUALITY_COOLDOWN)
            {
                self.target.quality_percent = (self.target.quality_percent + 10).min(100);
            }
            self.last_recovery = Some(now);
            if self.target != before {
                self.changed(now, "recovery");
            }
        }
    }
    pub(crate) fn stall(&mut self, now: Instant) {
        if self
            .last_brake
            .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(1))
        {
            return;
        }
        self.last_brake = Some(now);
        self.stall_ticks = self.stall_ticks.saturating_add(1);
        self.good = 0;
        self.bad = 0;
        if self.stall_ticks >= 2
            && self.quality_scalable()
            && self
                .last_quality_cut
                .is_none_or(|at| now.saturating_duration_since(at) >= QUALITY_COOLDOWN)
        {
            let floor = if self.strategy == SchedulingStrategy::Auto {
                60
            } else {
                20
            };
            self.target.quality_percent = (self.target.quality_percent / 2).max(floor);
            self.last_quality_cut = Some(now);
        }
        self.reason = "stall";
    }
    pub(crate) fn summary(&self) -> serde_json::Value {
        json!({"target": self.target,"baseline_ms":self.baseline.map(|v|v.as_secs_f64()*1000.0),
            "excess_ms":self.excess.as_secs_f64()*1000.0,"reason":self.reason})
    }
}
