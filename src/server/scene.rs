//! Estimate how much of a desktop changes without forcing a native surface
//! through a CPU readback. Never retain full frames or inspect app names.
use std::time::{Duration, Instant};

const COLS: usize = 40;
const ROWS: usize = 24;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Scene {
    #[default]
    Desktop,
    Detail,
    Scroll,
    Motion,
}

impl Scene {
    pub fn label(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Detail => "detail",
            Self::Scroll => "scroll",
            Self::Motion => "motion",
        }
    }

    pub fn bits_per_pixel(self) -> f64 {
        match self {
            Self::Desktop => 0.024,
            Self::Detail => 0.032,
            Self::Scroll => 0.020,
            Self::Motion => 0.018,
        }
    }

    pub fn refinements(self, moving: bool) -> u8 {
        match (self, moving) {
            (Self::Detail, false) => 1,
            (_, false) => 0,
            (Self::Motion, true) => 1,
            _ => 2,
        }
    }
}

#[derive(Default)]
pub(super) struct Activity {
    pub scene: Scene,
    last: Option<Instant>,
    last_capture: u64,
    size: (u32, u32),
    luma: Vec<u8>,
    inter_pixels: u64,
    inter_bits: f64,
    inter_count: u32,
    candidate: Scene,
    votes: u8,
}

impl Activity {
    // Texture-only captures have no CPU luma grid. Use the cost of actual
    // predictive pictures since the previous vote, without reading back a
    // surface. Exclude IDRs, resends, idle refinements and skipped frames.
    pub fn observe_inter(&mut self, size: (u32, u32), bytes: usize, hevc: bool) {
        if bytes == 0 {
            return;
        }
        self.inter_pixels += u64::from(size.0) * u64::from(size.1);
        // Match the HEVC weight used by the sender's admission budget.
        self.inter_bits += bytes as f64 * 8.0 / if hevc { 0.74 } else { 1.0 };
        self.inter_count += 1;
    }

    pub fn update(&mut self, frame: &crate::backend::Frame, moving: bool) {
        let at = frame.captured_at;
        let size = (frame.width, frame.height);
        let rgba = frame.pixels.as_ref();
        if self.size != size {
            *self = Self {
                size,
                ..Self::default()
            };
        }
        if self
            .last
            .is_some_and(|t| at.saturating_duration_since(t) < Duration::from_millis(90))
        {
            return;
        }
        let elapsed = self
            .last
            .replace(at)
            .map(|t| at.saturating_duration_since(t));
        // Count source updates, including frames replaced before encoding.
        // Basing motion only on the pictures admitted at the current rate
        // can trap an inexpensive 4K scroll in the low-rate detail mode.
        let captures = frame.capture_sequence.saturating_sub(self.last_capture);
        self.last_capture = frame.capture_sequence;
        let pixels = std::mem::take(&mut self.inter_pixels);
        let bits = std::mem::take(&mut self.inter_bits);
        let count = std::mem::take(&mut self.inter_count);
        let (w, h) = (size.0 as usize, size.1 as usize);
        if w < 4 || h < 4 || w.checked_mul(h).and_then(|p| p.checked_mul(4)) != Some(rgba.len()) {
            // Slow, cheap changes are typical of typing. Reserve motion
            // mode for sustained, expensive updates. A missing sample,
            // sparse keyframes or a long pause cannot imply motion.
            let cost = bits / pixels.max(1) as f64;
            let recent = pixels > 0 && elapsed.is_some_and(|d| d < Duration::from_secs(1));
            let samples = captures.max(u64::from(count)).min(120) as u32;
            let fast = recent && elapsed.is_some_and(|d| d < Duration::from_millis(42) * samples);
            let local = frame.damage.is_some_and(|area| area < 0.08);
            let small = recent && cost < 0.012;
            self.vote(if (local && (!fast || small)) || (small && !fast) {
                Scene::Detail
            } else if recent && moving && fast && cost > 0.032 {
                Scene::Motion
            } else if moving {
                Scene::Scroll
            } else {
                Scene::Desktop
            });
            return;
        }
        let first = self.luma.is_empty();
        self.luma.resize(COLS * ROWS, 0);
        let luminance = |offset: usize| {
            let p = &rgba[offset..offset + 3];
            ((u16::from(p[0]) + u16::from(p[1]) * 2 + u16::from(p[2])) >> 2) as u8
        };
        let (mut edges, mut changed) = (0, 0);
        for row in 0..ROWS {
            let y = (2 * row + 1) * (h - 2) / (2 * ROWS);
            for col in 0..COLS {
                let x = (2 * col + 1) * (w - 2) / (2 * COLS);
                let offset = (y * w + x) * 4;
                let value = luminance(offset);
                let previous = std::mem::replace(&mut self.luma[row * COLS + col], value);
                changed += usize::from(previous.abs_diff(value) > 12);
                edges += usize::from(
                    value.abs_diff(luminance(offset + 8)) > 48
                        || value.abs_diff(luminance(offset + w * 8)) > 48,
                );
            }
        }
        let n = COLS * ROWS;
        let next = if !first && moving && changed * 10 > n * 3 && edges * 12 < n {
            Scene::Motion
        } else if !first && moving && changed * 16 > n {
            Scene::Scroll
        } else if edges * 25 > n {
            Scene::Detail
        } else {
            Scene::Desktop
        };
        self.vote(next);
    }

    fn vote(&mut self, next: Scene) {
        if self.candidate != next {
            self.candidate = next;
            self.votes = 0;
        }
        self.votes = self.votes.saturating_add(1);
        if self.votes >= 2 {
            self.scene = next;
        }
    }
}
