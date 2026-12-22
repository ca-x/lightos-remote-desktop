use crate::{
    EncodedFrame, EncoderRate, EncoderSettings, VideoEncoder, default_bitrate_for_fps,
    h264_packet_info,
};
use anyhow::{Result, ensure};
pub use apple_cf::cv::CVPixelBuffer as NativePixelBuffer;
use apple_cf::cv::CVPixelBufferLockFlags;
use futures_util::future::BoxFuture;
use std::{ffi::c_void, ptr::NonNull, sync::Arc, time::Duration};
use tokio::sync::oneshot;

unsafe extern "C" {
    fn lrd_vt_create(
        width: u32,
        height: u32,
        fps: u32,
        bitrate: u32,
        hevc: bool,
        error: *mut i32,
    ) -> *mut c_void;
    fn lrd_vt_destroy(encoder: *mut c_void);
    fn lrd_vt_rate(encoder: *mut c_void, bitrate: u32, fps: u32) -> i32;
    fn lrd_vt_submit(
        encoder: *mut c_void,
        pixels: *mut c_void,
        key: bool,
        context: *mut c_void,
        done: extern "C" fn(*mut c_void, i32, *const EncodedSample),
    );
    fn lrd_vt_snapshot(input: *mut c_void) -> *mut c_void;
    fn lrd_vt_rgba(rgba: *const u8, width: u32, height: u32) -> *mut c_void;
    pub fn lrd_capture_age(sample: *mut c_void) -> f64;
}
mod avc;

#[repr(C)]
struct EncodedSample {
    parameters: *const u8,
    bytes: *const u8,
    parameter_size: usize,
    size: usize,
    length_field: usize,
}

impl EncodedSample {
    // SAFETY: the native callback owns the sample and its optional prefix
    // for this call. Return only the final, owned Annex B access unit.
    unsafe fn annex_b(&self, hevc: bool) -> Result<Vec<u8>> {
        const MAX: usize = 16 * 1024 * 1024;
        let width = self.length_field;
        ensure!(
            (1..=4).contains(&width) && !self.bytes.is_null() && self.size > 0,
            "invalid VideoToolbox sample"
        );
        ensure!(
            self.parameter_size.saturating_add(self.size) <= MAX,
            "VideoToolbox output exceeds limit"
        );
        let mut data = Vec::with_capacity(self.parameter_size + self.size + 16);
        if self.parameter_size > 0 {
            ensure!(
                !self.parameters.is_null(),
                "missing VideoToolbox parameter sets"
            );
            let prefix =
                unsafe { std::slice::from_raw_parts(self.parameters, self.parameter_size) };
            if hevc {
                data.extend_from_slice(prefix);
            } else {
                avc::append_parameters(&mut data, prefix);
            }
        }
        let mut remaining = unsafe { std::slice::from_raw_parts(self.bytes, self.size) };
        while !remaining.is_empty() {
            ensure!(remaining.len() >= width, "truncated VideoToolbox length");
            let (length, rest) = remaining.split_at(width);
            let n = length
                .iter()
                .fold(0usize, |n, &byte| n << 8 | usize::from(byte));
            ensure!(n > 0 && n <= rest.len(), "invalid VideoToolbox NAL unit");
            ensure!(
                data.len() + 4 + n <= MAX,
                "VideoToolbox output exceeds limit"
            );
            data.extend_from_slice(&[0, 0, 0, 1]);
            data.extend_from_slice(&rest[..n]);
            remaining = &rest[n..];
        }
        Ok(data)
    }
}

type Reply = (oneshot::Sender<Result<EncodedFrame>>, bool);
extern "C" fn completed(context: *mut c_void, status: i32, sample: *const EncodedSample) {
    // The native callback consumes the transferred Box exactly once. It never
    // references the Rust encoder, so cancelled requests cannot leave a dangling borrow.
    let (sender, hevc) = *unsafe { Box::from_raw(context.cast::<Reply>()) };
    let result = if status != 0 {
        Err(anyhow::anyhow!("VideoToolbox encode: OSStatus {status}"))
    } else {
        // A dropped sample is successful but has no access unit.
        unsafe {
            sample
                .as_ref()
                .map_or_else(|| Ok(Vec::new()), |s| s.annex_b(hevc))
        }
    }
    .map(|data| {
        let (key, codec) = if hevc {
            (crate::hevc_sync(&data), None)
        } else {
            h264_packet_info(&data)
        };
        EncodedFrame { data, key, codec }
    });
    let _ = sender.send(result);
}
pub struct VideoToolbox {
    native: NonNull<c_void>,
    settings: EncoderSettings,
    rate: EncoderRate,
    key: bool,
    hevc: bool,
}
// Submission is serialized by &mut self; callback state is independently owned.
unsafe impl Send for VideoToolbox {}
impl VideoToolbox {
    pub fn new(settings: EncoderSettings) -> Result<Self> {
        Self::open(settings, false)
    }
    pub fn open(settings: EncoderSettings, hevc: bool) -> Result<Self> {
        crate::worker_protocol::validate_settings(settings)?;
        let rate = EncoderRate {
            fps: settings.fps,
            bitrate_bps: default_bitrate_for_fps(settings.width, settings.height, settings.fps),
        };
        let mut error = 0;
        let native = unsafe {
            lrd_vt_create(
                settings.width,
                settings.height,
                rate.fps,
                rate.bitrate_bps,
                hevc,
                &mut error,
            )
        };
        Ok(Self {
            native: NonNull::new(native).ok_or_else(|| {
                anyhow::anyhow!("create native VideoToolbox session: OSStatus {error}")
            })?,
            settings,
            rate,
            key: true,
            hevc,
        })
    }
}
impl Drop for VideoToolbox {
    fn drop(&mut self) {
        unsafe { lrd_vt_destroy(self.native.as_ptr()) }
    }
}
impl VideoEncoder for VideoToolbox {
    fn request_keyframe(&mut self) -> bool {
        self.key = true;
        true
    }
    fn dimensions(&self) -> (u32, u32) {
        (self.settings.width, self.settings.height)
    }
    fn accepts_native(&self) -> bool {
        true
    }
    fn set_rate(&mut self, rate: EncoderRate) -> Result<()> {
        rate.validate()?;
        if rate != self.rate {
            let status = unsafe { lrd_vt_rate(self.native.as_ptr(), rate.bitrate_bps, rate.fps) };
            ensure!(status == 0, "update VideoToolbox rate: {status}");
            self.rate = rate;
        }
        Ok(())
    }
    fn encode(&mut self, pixels: Arc<[u8]>) -> BoxFuture<'_, Result<EncodedFrame>> {
        Box::pin(async move {
            crate::worker_protocol::validate_pixels(self.settings, &pixels)?;
            let raw =
                unsafe { lrd_vt_rgba(pixels.as_ptr(), self.settings.width, self.settings.height) };
            let buffer = unsafe { NativePixelBuffer::from_raw(raw) }
                .ok_or_else(|| anyhow::anyhow!("allocate VideoToolbox input"))?;
            self.encode_native(buffer).await
        })
    }
    fn encode_native(&mut self, pixels: NativePixelBuffer) -> BoxFuture<'_, Result<EncodedFrame>> {
        Box::pin(async move {
            let (sender, reply) = oneshot::channel::<Result<EncodedFrame>>();
            let context = Box::into_raw(Box::new((sender, self.hevc)));
            unsafe {
                lrd_vt_submit(
                    self.native.as_ptr(),
                    pixels.as_ptr(),
                    self.key,
                    context.cast(),
                    completed,
                )
            };
            let result = tokio::time::timeout(Duration::from_secs(3), reply)
                .await
                .map_err(|_| anyhow::anyhow!("VideoToolbox output timed out"))?
                .map_err(|_| anyhow::anyhow!("VideoToolbox callback ended"))??;
            if !result.data.is_empty() {
                self.key = false;
            }
            Ok(result)
        })
    }
}
pub fn rgba(buffer: &NativePixelBuffer) -> Result<Arc<[u8]>> {
    let packed;
    let buffer = if buffer.is_planar() {
        // SAFETY: the input stays alive during transfer. The returned +1
        // reference is owned by the new buffer until after the read lock.
        packed = unsafe { NativePixelBuffer::from_raw(lrd_vt_snapshot(buffer.as_ptr())) }
            .ok_or_else(|| anyhow::anyhow!("convert native video snapshot to BGRA"))?;
        &packed
    } else {
        buffer
    };
    ensure!(
        buffer.pixel_format() == u32::from_be_bytes(*b"BGRA"),
        "unexpected native snapshot format"
    );
    let guard = buffer
        .lock(CVPixelBufferLockFlags::READ_ONLY)
        .map_err(|e| anyhow::anyhow!("lock native snapshot: {e:?}"))?;
    let (width, height, stride) = (guard.width(), guard.height(), guard.bytes_per_row());
    ensure!(
        width > 0 && height > 0 && width <= 16384 && height <= 16384,
        "invalid native snapshot dimensions"
    );
    let source = unsafe { guard.as_slice() }
        .ok_or_else(|| anyhow::anyhow!("native snapshot is not packed BGRA"))?;
    ensure!(
        stride >= width * 4 && source.len() >= stride * (height - 1) + width * 4,
        "invalid native snapshot stride"
    );
    let mut pixels = vec![0; width * height * 4];
    for y in 0..height {
        for (source, target) in source[y * stride..y * stride + width * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(
                pixels[y * width * 4..(y + 1) * width * 4]
                    .as_chunks_mut::<4>()
                    .0,
            )
        {
            target.copy_from_slice(&[source[2], source[1], source[0], source[3]]);
        }
    }
    Ok(pixels.into())
}
