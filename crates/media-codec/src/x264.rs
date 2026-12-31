//! A single synchronous system encoder, confined to its software worker.
use crate::{EncodedFrame, EncoderRate, h264_packet_info};
use anyhow::{Context, Result, ensure};
use std::{ffi::c_void, ptr::NonNull};

unsafe extern "C" {
    fn desktop_avc_new(w: i32, h: i32, fps: i32, kbps: i32) -> *mut c_void;
    fn desktop_avc_free(handle: *mut c_void);
    fn desktop_avc_frame(
        handle: *mut c_void,
        rgba: *const u8,
        bgra: i32,
        sw: i32,
        sh: i32,
        kbps: i32,
        idr: i32,
        output: *mut *const u8,
    ) -> i32;
}

pub(super) struct Encoder {
    handle: NonNull<c_void>,
    size: (usize, usize),
    clock: u32,
}

impl Encoder {
    pub fn new(width: u32, height: u32, rate: EncoderRate) -> Result<Self> {
        rate.validate()?;
        // SAFETY: the worker validated the even, bounded dimensions before launch.
        let handle = unsafe {
            desktop_avc_new(
                width as i32,
                height as i32,
                rate.fps as i32,
                (rate.bitrate_bps / 1000) as i32,
            )
        };
        Ok(Self {
            handle: NonNull::new(handle).context("system x264 unavailable or unsupported")?,
            size: (width as usize, height as usize),
            clock: rate.fps,
        })
    }

    pub fn encode(
        &mut self,
        rgba: &[u8],
        bgra: bool,
        (sw, sh): (u32, u32),
        rate: EncoderRate,
        key: bool,
    ) -> Result<EncodedFrame> {
        let (w, h) = self.size;
        ensure!(
            (1..=16384).contains(&sw)
                && (1..=16384).contains(&sh)
                && rgba.len() == sw as usize * sh as usize * 4,
            "invalid RGBA source"
        );
        if self.clock != rate.fps {
            *self = Self::new(w as u32, h as u32, rate)?;
        }
        let mut data = std::ptr::null();
        // SAFETY: validated RGBA pixels live for the entire synchronous call.
        // The native API returns contiguous Annex B NAL units. Copy the output
        // before another call can invalidate it.
        let size = unsafe {
            desktop_avc_frame(
                self.handle.as_ptr(),
                rgba.as_ptr(),
                bgra.into(),
                sw as i32,
                sh as i32,
                (rate.bitrate_bps / 1000) as i32,
                key.into(),
                &mut data,
            )
        };
        ensure!(size > 0 && !data.is_null(), "x264 returned no access unit");
        let data = unsafe { std::slice::from_raw_parts(data, size as usize) }.to_vec();
        let (key, codec) = h264_packet_info(&data);
        Ok(EncodedFrame { data, key, codec })
    }
}
impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: the worker owns this handle exclusively.
        unsafe { desktop_avc_free(self.handle.as_ptr()) }
    }
}
