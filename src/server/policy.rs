//! A strategy changes the encoded stream only. The desktop, cursor and input
//! coordinates continue to refer to the original capture on both transports.
use super::{EncoderBackend, EncoderRate, RateTarget, SchedulingStrategy, backend, rtc, scene};
use std::time::{Duration, Instant};

/// Largest even AVC picture at the confirmed receiver level. Keep the
/// exact desktop aspect when an integer multiple is within 5% of the fit.
/// The source still runs on damage, independently of this format hint.
pub(super) fn avc_picture(size: (u32, u32), clock: u32, level: u8) -> (u32, u32) {
    // Legacy peers signal the browser's default level without probing.
    // Retain their existing sizing policy instead of forcing a low resolution.
    let (frame, second) = match level {
        52 => (36_864, 2_073_600),
        51 => (36_864, 983_040),
        50 => (22_080, 589_824),
        _ => return size,
    };
    let (w, h) = size;
    let limit = frame.min(second / clock.max(1));
    let fits = |(x, y): (u32, u32)| x.div_ceil(16) * y.div_ceil(16) <= limit;
    if fits(size) || w < 320 || h < 200 {
        return size;
    }
    let mut lo = 0;
    let mut hi = w / 2;
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if fits((mid * 2, (mid * h / w) * 2)) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let mut best = (lo * 2, (lo * h / w) * 2);
    let (mut a, mut b) = (w, h);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let (uw, uh) = (w / a * 2, h / a * 2);
    let units = (best.0 / uw).min(best.1 / uh);
    if units * uw * 20 >= best.0 * 19 {
        best = (units * uw, units * uh);
    }
    if best.0 < 320 || best.1 < 200 {
        size
    } else {
        best
    }
}

#[derive(Default)]
pub(super) struct LinkScale {
    limit: Option<u32>,
    candidate: Option<(u32, Instant)>,
}

impl LinkScale {
    // Quantize the link estimate. A resolution change recreates the encoder,
    // so a transient bandwidth dip must not cause a pair of keyframes.
    fn long_edge(&mut self, bps: u64, fps: u32, automatic: bool) -> u32 {
        // Size the *encoded* surface from the same usable rate as the pacer.
        // Auto budgets for readable desktop content at 30 updates/s. Refresh
        // first accepts fewer bits per pixel to reach the viewer's full rate.
        let (cadence, milli_bpp) = if automatic {
            (fps.min(30), 24)
        } else {
            (fps, 12)
        };
        let pixels =
            rtc::video_budget(bps).saturating_mul(1000) / (u64::from(cadence.max(1)) * milli_bpp);
        let requested = match pixels {
            0..230_400 => 480,
            230_400..518_400 => 640,
            518_400..921_600 => 960,
            921_600..2_073_600 => 1280,
            2_073_600..3_686_400 => 1920,
            3_686_400..8_294_400 => 2560,
            _ => 3840,
        };
        // The first estimate is a startup default, not a path measurement.
        let current = *self
            .limit
            .get_or_insert(if automatic { 3840 } else { requested });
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
            SchedulingStrategy::Auto => {
                let Some(bps) = link_bps else { return viewport };
                let edge = self.long_edge(bps, fps, true);
                // Avoid an unnecessary resize of square or portrait viewports.
                if source.0.max(source.1) <= edge {
                    return viewport;
                }
                (edge, edge)
            }
            SchedulingStrategy::RefreshFirst => {
                // On the socket path ACK pressure governs quality and pacing.
                let edge = link_bps.map_or(1920, |bps| self.long_edge(bps, fps, false));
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

pub(super) fn encoder_rate(width: u32, height: u32, cap: u32, target: RateTarget) -> EncoderRate {
    // A stable codec clock avoids recreating a hardware session on every
    // rate change. Actual timestamps follow the source.
    let bitrate = u64::from(media_codec::default_bitrate_for_fps(width, height, cap))
        * u64::from(target.quality_percent)
        / 100;
    EncoderRate {
        bitrate_bps: bitrate.max(1_000) as u32,
        fps: cap,
    }
}

pub(super) fn jpeg_quality(configured: u8, percent: u32) -> u8 {
    configured
        .saturating_sub(((100 - percent.min(100)) / 2) as u8)
        .max(configured.min(20))
}

/// A refinement never owns pixels. If a fresh capture is available it wins
/// over the timer, including after a period of transport backpressure.
#[derive(Default)]
pub(super) struct Refinements {
    pub activity: scene::Activity,
    last: Option<Instant>,
    // Preserve the scheduled idle interval. A silent liveness update can
    // change captured_at without publishing new pixels.
    next: Option<(Instant, u32)>,
    native_at: Option<Instant>,
    capture_period: Option<Duration>,
    remaining: u8,
    after_keyframe: bool,
    recovery: bool,
}

pub(super) struct Policy {
    pub strategy: SchedulingStrategy,
    pub backend: Option<EncoderBackend>,
    pub budget: Option<u64>,
    pub fps: u32,
    pub target: RateTarget,
}

impl Policy {
    fn delay(&self) -> u32 {
        if matches!(
            self.backend,
            Some(EncoderBackend::Nvenc | EncoderBackend::VideoToolbox)
        ) && self.budget.is_some_and(|bps| bps < 3_000_000)
        {
            rtc::RECOVERY_MS
        } else {
            80
        }
    }
    pub fn socket_rate(&self, (width, height): (u32, u32), refinement: bool) -> EncoderRate {
        let mut rate = encoder_rate(width, height, self.fps, self.target);
        rate.bitrate_bps = self.strategy.bitrate(rate.bitrate_bps);
        // Charge at most three reduced or two ordinary slots for detail.
        // The actual ACK window and live rate target are unchanged.
        if refinement
            && self.target.quality_percent < 100
            && matches!(
                self.backend,
                Some(EncoderBackend::Nvenc | EncoderBackend::VideoToolbox)
            )
        {
            let base = media_codec::default_bitrate_for_fps(width, height, self.fps);
            rate.bitrate_bps = (rate.bitrate_bps * 3).min(base * 2).min(80_000_000);
        }
        rate
    }
    pub fn jpeg_quality(&self, configured: u8, refinement: bool) -> u8 {
        let percent = self.target.quality_percent;
        match self.strategy {
            SchedulingStrategy::QualityFirst => 95,
            SchedulingStrategy::DataSaver => jpeg_quality(configured.min(45), percent),
            SchedulingStrategy::RefreshFirst => jpeg_quality(configured.min(65), percent),
            _ => jpeg_quality(configured, if refinement { 100 } else { percent }),
        }
    }
}

impl Refinements {
    pub fn deadline(&self) -> Option<Instant> {
        self.next.map(|(at, _)| at).or(self.native_at)
    }
    pub fn restore_due(&mut self) -> bool {
        if self.next.is_none() && self.native_at.is_some_and(|at| Instant::now() >= at) {
            self.native_at = None;
            return true;
        }
        false
    }
    pub fn restore_when_idle(&mut self, at: Instant) {
        // Let short pauses between scroll events pass without an encoder
        // restart. A new capture supersedes this one-shot deadline.
        self.native_at = Some(at + Duration::from_millis(450));
    }

    // x264's low-delay mode replenishes VBV once per *nominal* tick. An
    // on-damage source often supplies far fewer pictures. Estimate the time
    // between fresh inputs, never count a static interval as spare bandwidth.
    pub fn software_rate(&self, mut rate: EncoderRate, idle: bool) -> EncoderRate {
        let period = self.capture_period.map_or(0., |p| p.as_secs_f64());
        let ticks = if idle {
            4.
        } else {
            // Quantize to quarter ticks to avoid reconfiguring for tiny
            // scheduling variations at a steady capture cadence.
            (period * f64::from(rate.fps) * 4.).round().clamp(4., 16.) / 4.
        };
        rate.bitrate_bps = (f64::from(rate.bitrate_bps) * ticks).min(100_000_000.) as u32;
        rate
    }
    pub fn idle_ms(&self) -> Option<u32> {
        self.next.map(|(_, ms)| ms)
    }
    pub fn needs_sample(&self, changed: bool) -> bool {
        changed || self.last.is_none()
    }

    fn schedule(&mut self, at: Instant, delay: u32) {
        self.next =
            (self.remaining > 0).then_some((at + Duration::from_millis(u64::from(delay)), delay));
    }

    pub fn sample(&mut self, frame: &backend::Frame, at: Instant, policy: &Policy, video: bool) {
        self.native_at = None;
        if policy.backend == Some(EncoderBackend::X264) {
            self.capture_period = self.last.and_then(|last| {
                let delta = frame.captured_at.checked_duration_since(last)?;
                if delta > Duration::from_millis(100) {
                    return None;
                }
                let old = self.capture_period.unwrap_or(delta);
                Some(if delta < old {
                    (old + delta) / 2
                } else {
                    (old * 7 + delta) / 8
                })
            });
        }
        let moving = self.last.is_some_and(|t| {
            frame.captured_at.saturating_duration_since(t) < Duration::from_millis(200)
        });
        self.last = Some(frame.captured_at);
        self.recovery = false;
        self.after_keyframe = false;
        self.activity.update(frame, moving);
        self.remaining = match policy.strategy {
            SchedulingStrategy::DataSaver => 0,
            SchedulingStrategy::QualityFirst if video => 4,
            SchedulingStrategy::Auto if policy.backend == Some(EncoderBackend::X264) => 2,
            _ if video => self.activity.scene.refinements(moving),
            _ if moving && policy.target.quality_percent < 100 => 1,
            _ => 0,
        };
        self.schedule(at, 95);
    }

    pub fn advance(&mut self, at: Instant, policy: &Policy) {
        self.remaining = self.remaining.saturating_sub(1);
        // Space out the later passes so they can spend the preceding idle
        // interval on detail instead of competing with interactive frames.
        let delay = if self.after_keyframe && self.remaining <= 4 {
            rtc::RECOVERY_MS
        } else {
            policy.delay()
        };
        self.schedule(at, delay);
    }

    // Short encoder burst windows keep moving desktops responsive, but the first
    // picture alone can be too coarse for dense text. Refine a still keyframe
    // without retaining pixels. New captures replace this schedule in sample().
    pub fn keyframe(&mut self, at: Instant, policy: &Policy) {
        let passes = match (policy.backend, policy.strategy) {
            (Some(EncoderBackend::X264), SchedulingStrategy::Auto) => 2,
            (Some(EncoderBackend::X264), SchedulingStrategy::QualityFirst) => 4,
            (Some(EncoderBackend::Nvenc), SchedulingStrategy::QualityFirst) if cfg!(windows) => 8,
            (Some(EncoderBackend::Nvenc), SchedulingStrategy::Auto) if cfg!(windows) => 6,
            (Some(EncoderBackend::Nvenc), SchedulingStrategy::RefreshFirst) if cfg!(windows) => 2,
            (Some(EncoderBackend::VideoToolbox), SchedulingStrategy::QualityFirst) => 4,
            (Some(EncoderBackend::VideoToolbox), SchedulingStrategy::Auto) => 3,
            (Some(EncoderBackend::VideoToolbox), SchedulingStrategy::RefreshFirst) => 1,
            _ => return,
        };
        self.after_keyframe = true;
        self.remaining = self.remaining.max(passes);
        self.schedule(at, 95);
    }

    // A late loss repair may replace both detail passes with a low-budget
    // keyframe. Allow one paced update per capture, never a self-feeding timer.
    pub fn settle(&mut self, at: Instant, policy: &Policy, idle_ms: Option<u32>, repair: bool) {
        if policy.strategy == SchedulingStrategy::DataSaver
            || self.recovery
            || self.remaining != 0
            || policy.backend != Some(EncoderBackend::Nvenc)
            || policy.fps < 30
        {
            return;
        }
        if let Some(bps) = policy.budget
            && bps >= 400_000
            && (repair || (idle_ms == Some(rtc::RECOVERY_MS) && bps < 1_800_000))
        {
            self.recovery = true;
            self.remaining = 1;
            self.schedule(at, rtc::RECOVERY_MS);
        }
    }
}
