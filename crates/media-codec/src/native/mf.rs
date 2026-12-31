use super::*;
use std::ffi::c_void;

unsafe extern "C" {
    fn lrd_mf_create(
        vendor: u32,
        width: u32,
        height: u32,
        fps: u32,
        rate: u32,
        hevc: bool,
        hr: *mut i32,
    ) -> *mut c_void;
    fn lrd_mf_encode(
        ctx: *mut c_void,
        pixels: *const u8,
        rate: u32,
        output: *mut u8,
        capacity: u32,
        written: *mut u32,
    ) -> i32;
    fn lrd_mf_release(ctx: *mut c_void);
    fn lrd_nv_create(
        packed: bool,
        width: u32,
        height: u32,
        fps: u32,
        rate: u32,
        hevc: bool,
        hr: *mut i32,
    ) -> *mut c_void;
    fn lrd_nv_encode(
        ctx: *mut c_void,
        pixels: *const u8,
        rate: u32,
        output: *mut u8,
        capacity: u32,
        written: *mut u32,
    ) -> i32;
    fn lrd_nv_encode_texture(
        ctx: *mut c_void,
        texture: *mut c_void,
        index: u32,
        rate: u32,
        output: *mut u8,
        capacity: u32,
        written: *mut u32,
    ) -> i32;
    fn lrd_nv_force_key(ctx: *mut c_void);
    fn lrd_nv_release(ctx: *mut c_void);
}
struct Transform(*mut c_void, bool);
impl Transform {
    // Borrow the owner so the closure retains the driver for its entire lifetime.
    fn handle(&self) -> *mut c_void {
        self.0
    }
}
impl Drop for Transform {
    fn drop(&mut self) {
        unsafe {
            if self.1 {
                lrd_nv_release(self.0)
            } else {
                lrd_mf_release(self.0)
            }
        }
    }
}
pub(super) fn open(
    backend: EncoderBackend,
    s: EncoderSettings,
    hevc: bool,
    rate: u32,
    _device: Option<EncoderDevice>,
    packed: bool,
) -> Result<Driver> {
    let vendor = match backend {
        EncoderBackend::Nvenc => 0x10de,
        EncoderBackend::Qsv => 0x8086,
        EncoderBackend::Amf => 0x1002,
        _ => bail!("unsupported Windows encoder"),
    };
    let mut hr = 0;
    let nv = backend == EncoderBackend::Nvenc;
    let handle = unsafe {
        if nv {
            lrd_nv_create(packed, s.width, s.height, s.fps, rate, hevc, &mut hr)
        } else {
            lrd_mf_create(vendor, s.width, s.height, s.fps, rate, hevc, &mut hr)
        }
    };
    let encode = if nv { lrd_nv_encode } else { lrd_mf_encode };
    ensure!(!handle.is_null(), "{backend:?} creation failed ({hr:#x})");
    let transform = Transform(handle, nv);
    let mut output =
        vec![0; (s.width * s.height * 2).clamp(1024 * 1024, 16 * 1024 * 1024) as usize];
    Ok(Box::new(move |pixels, bps, force_key| {
        let mut written = 0;
        // The synchronous call consumes one packed RGBA or NV12 image and copies bounded output.
        let hr = unsafe {
            if nv && force_key {
                lrd_nv_force_key(transform.handle());
            }
            match pixels {
                Surface::Bytes(bytes) => encode(
                    transform.handle(),
                    bytes.as_ptr(),
                    bps,
                    output.as_mut_ptr(),
                    output.len() as u32,
                    &mut written,
                ),
                Surface::Texture(index, handle) => {
                    use std::os::windows::io::AsRawHandle;
                    ensure!(nv && packed, "encoder cannot import a GPU texture");
                    lrd_nv_encode_texture(
                        transform.handle(),
                        handle.map_or(std::ptr::null_mut(), AsRawHandle::as_raw_handle),
                        u32::from(index),
                        bps,
                        output.as_mut_ptr(),
                        output.len() as u32,
                        &mut written,
                    )
                }
            }
        };
        ensure!(
            hr >= 0 && written as usize <= output.len(),
            "{backend:?} encode failed ({hr:#x})"
        );
        Ok(output[..written as usize].to_vec())
    }))
}
