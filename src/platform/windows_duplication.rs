//! Desktop Duplication for explicitly selected Windows capture sessions.
//! Never opened for the lock screen. Only the requested monitor is eligible.
use super::{Frame, NativeCapture, open_wgc, pack_rgba, session_active};
use anyhow::{Context, Result, ensure};
use media_codec::texture::TexturePool;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use windows::{Win32::Graphics::Dxgi::Common::DXGI_MODE_ROTATION_IDENTITY, core::Interface};
use windows_capture::{
    dxgi_duplication_api::{DxgiDuplicationApi, DxgiDuplicationFormat, Error},
    monitor::Monitor,
};

pub(super) struct Capture {
    source: Option<DxgiDuplicationApi>,
    monitor: Monitor,
    name: String,
    size: (u32, u32),
    fps: u32,
    next: Instant,
    first_deadline: Option<Instant>,
    textures: TexturePool,
    demand: Arc<AtomicBool>,
    fallback: Option<Box<dyn NativeCapture>>,
}

impl Capture {
    pub(super) fn open(monitor: Monitor, fps: u32, size: (u32, u32)) -> Result<Self> {
        unsafe extern "C" {
            fn lrd_hdr_display(monitor: *mut std::ffi::c_void) -> bool;
        }
        let sdr = || {
            DxgiDuplicationApi::new_options(
                monitor,
                &[DxgiDuplicationFormat::Bgra8, DxgiDuplicationFormat::Rgba8],
            )
        };
        let source = if crate::hdr::ffmpeg().is_some()
            && unsafe { lrd_hdr_display(monitor.as_raw_hmonitor()) }
        {
            DxgiDuplicationApi::new_options(monitor, &[DxgiDuplicationFormat::Rgba16F])
                .or_else(|_| sdr())?
        } else {
            sdr()?
        };
        // A rotated duplication texture is in the unrotated coordinate space.
        // Let WGC compose it rather than guessing a transform for input.
        ensure!(
            source.duplication_desc().Rotation == DXGI_MODE_ROTATION_IDENTITY
                && (source.width(), source.height()) == size,
            "DXGI geometry does not match the monitor"
        );
        tracing::info!(?size, "DXGI desktop capture opened");
        let now = Instant::now();
        Ok(Self {
            source: Some(source),
            monitor,
            name: monitor.device_name()?,
            size,
            fps,
            next: now,
            first_deadline: Some(now + Duration::from_millis(400)),
            textures: TexturePool::default(),
            demand: Arc::new(AtomicBool::new(false)),
            fallback: None,
        })
    }

    fn read(&mut self, timeout: Duration) -> Result<Option<Frame>> {
        let remaining = self.next.saturating_duration_since(Instant::now());
        if !remaining.is_zero() {
            std::thread::park_timeout(remaining.min(timeout));
            if remaining >= timeout || self.next > Instant::now() {
                return Ok(None);
            }
        }
        let source = self.source.as_mut().context("DXGI capture is closed")?;
        let wait = timeout.saturating_sub(remaining).as_millis().min(100) as u32;
        let mut frame = match source.acquire_next_frame(wait) {
            Ok(frame) => frame,
            Err(Error::Timeout) if self.first_deadline.is_none_or(|end| Instant::now() < end) => {
                return Ok(None);
            }
            Err(error) => return Err(error.into()),
        };
        // Cursor-only changes are sent independently by the cursor channel.
        if self.first_deadline.is_none() && frame.frame_info().LastPresentTime == 0 {
            return Ok(None);
        }
        let started = Instant::now();
        let (width, height) = (frame.width(), frame.height());
        ensure!((width, height) == self.size, "DXGI output resized");
        let bgra = match frame.format() {
            DxgiDuplicationFormat::Bgra8 => true,
            DxgiDuplicationFormat::Rgba8 => false,
            DxgiDuplicationFormat::Rgba16F => false,
        };
        let hdr = matches!(frame.format(), DxgiDuplicationFormat::Rgba16F);
        let native = if !hdr && self.demand.load(Ordering::Relaxed) {
            // SAFETY: the acquired texture is owned by this frame until the
            // next acquire. snapshot copies it to an independently held slot.
            unsafe {
                self.textures
                    .snapshot(frame.texture().as_raw(), width, height)
            }
        } else {
            self.textures = TexturePool::default();
            None
        };
        let mut result = if hdr {
            let mut buffer = frame.buffer()?;
            crate::hdr::linear(
                width,
                height,
                buffer.row_pitch() as usize,
                buffer.as_raw_buffer(),
                80.,
            )?
        } else if let Some(texture) = native {
            let mut next = Frame::new(width, height, Arc::from([]));
            next.native = Some(texture);
            next
        } else {
            let mut buffer = frame.buffer()?;
            let stride = buffer.row_pitch();
            let mut pixels = pack_rgba(buffer.as_raw_buffer(), width, height, stride)?;
            if bgra {
                for pixel in Arc::make_mut(&mut pixels).as_chunks_mut::<4>().0 {
                    pixel.swap(0, 2);
                }
            }
            Frame::new(width, height, pixels)
        };
        result.capture_duration = Some(started.elapsed());
        result.texture_demand = Some(self.demand.clone());
        result.cursor_embedded = false;
        self.first_deadline = None;
        let period = Duration::from_secs_f64(1.0 / f64::from(self.fps));
        self.next = if started.saturating_duration_since(self.next) < period / 4 {
            self.next
        } else {
            started
        } + period;
        Ok(Some(result))
    }
}

impl NativeCapture for Capture {
    fn next_frame(&mut self, timeout: Duration) -> Result<Option<Frame>> {
        if let Some(fallback) = self.fallback.as_mut() {
            return fallback.next_frame(timeout);
        }
        if !session_active()? {
            return Ok(None);
        }
        match self.read(timeout) {
            Ok(frame) => Ok(frame),
            Err(error) => {
                self.source.take();
                self.textures = TexturePool::default();
                ensure!(
                    session_active()? && self.monitor.device_name()? == self.name,
                    "Windows desktop or selected output changed"
                );
                tracing::warn!(%error, "DXGI capture interrupted, switching this output to WGC");
                self.fallback = Some(open_wgc(self.monitor, self.fps)?);
                Ok(None)
            }
        }
    }
}
