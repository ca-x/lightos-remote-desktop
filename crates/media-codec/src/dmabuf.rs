//! Linear XRGB capture buffers. A compositor may write only into an exclusive
//! slot. Consumers pin the slot through completion of encoding or readback.
use anyhow::{Context, Result, ensure};
use kodecs_vaapi::dmabuf::{DmaBuf, Plane};
use std::{
    ffi::c_void,
    fs::OpenOptions,
    io,
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
        unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    sync::{Arc, Mutex},
};

#[derive(Clone, Debug)]
pub struct NativePixelBuffer(Arc<Allocation>);

#[derive(Debug)]
struct Allocation {
    width: u32,
    height: u32,
    pitch: u32,
    fd: OwnedFd,
    cpu: Mutex<()>,
}

impl NativePixelBuffer {
    pub const FORMAT: u32 = u32::from_le_bytes(*b"XR24");
    pub fn allocate_linear(device: u64, width: u32, height: u32) -> Result<Self> {
        Self::allocate(device, width, height, Self::FORMAT)
    }
    fn allocate(device: u64, width: u32, height: u32, format: u32) -> Result<Self> {
        ensure!(
            cfg!(target_endian = "little")
                && (1..=4096).contains(&width)
                && (1..=4096).contains(&height)
                && width * height <= 3840 * 2160,
            "invalid DMA-BUF size"
        );
        let minor = libc::minor(device);
        ensure!(
            libc::major(device) == 226 && (128..192).contains(&minor),
            "not a DRM render node"
        );
        let node = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(format!("/dev/dri/renderD{minor}"))?;
        let stat = node.metadata()?;
        ensure!(
            stat.file_type().is_char_device() && stat.rdev() == device,
            "render node mismatch"
        );
        // Load GBM only on supported desktops. Resolve the full API before
        // creating resources and export one owned fd before releasing the BO.
        type Ptr = *mut c_void;
        // SAFETY: these are libgbm.so.1 ABI signatures. The device and BO
        // are checked before use, never leave this thread, and are destroyed
        // in reverse order before dropping the library and render node.
        let (fd, pitch, modifier, count, offset) = unsafe {
            let gbm = libloading::Library::new("libgbm.so.1")?;
            let device = gbm.get::<unsafe extern "C" fn(i32) -> Ptr>(b"gbm_create_device")?;
            let destroy = gbm.get::<unsafe extern "C" fn(Ptr)>(b"gbm_device_destroy")?;
            let allocate = gbm
                .get::<unsafe extern "C" fn(Ptr, u32, u32, u32, *const u64, u32) -> Ptr>(
                    b"gbm_bo_create_with_modifiers",
                )?;
            let release = gbm.get::<unsafe extern "C" fn(Ptr)>(b"gbm_bo_destroy")?;
            let export = gbm.get::<unsafe extern "C" fn(Ptr) -> i32>(b"gbm_bo_get_fd")?;
            let stride = gbm.get::<unsafe extern "C" fn(Ptr) -> u32>(b"gbm_bo_get_stride")?;
            let layout = gbm.get::<unsafe extern "C" fn(Ptr) -> u64>(b"gbm_bo_get_modifier")?;
            let planes = gbm.get::<unsafe extern "C" fn(Ptr) -> i32>(b"gbm_bo_get_plane_count")?;
            let start = gbm.get::<unsafe extern "C" fn(Ptr, i32) -> u32>(b"gbm_bo_get_offset")?;
            let dev = device(node.as_raw_fd());
            ensure!(!dev.is_null(), "cannot open GBM device");
            let bo = allocate(dev, width, height, format, &0u64, 1);
            if bo.is_null() {
                destroy(dev);
                anyhow::bail!("GBM linear XRGB unavailable");
            }
            let info = (export(bo), stride(bo), layout(bo), planes(bo), start(bo, 0));
            release(bo);
            destroy(dev);
            info
        };
        ensure!(fd >= 0, "cannot export GBM buffer");
        // SAFETY: gbm_bo_get_fd transfers ownership of a new descriptor.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        ensure!(
            modifier == 0
                && count == 1
                && offset == 0
                && pitch >= width * 4
                && pitch <= width * 4 + 4096,
            "unsupported DMA-BUF layout"
        );
        // DMA-BUF exposes the backing length via SEEK_END. A successful
        // mmap alone does not guarantee the last row can be accessed.
        // SAFETY: the descriptor is owned here and has not yet been shared.
        let length = unsafe { libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_END) };
        ensure!(
            length >= i64::from(pitch) * i64::from(height),
            "short DMA-BUF allocation"
        );
        // SAFETY: restore this new descriptor's offset before exporting it.
        ensure!(
            unsafe { libc::lseek(fd.as_raw_fd(), 0, libc::SEEK_SET) } == 0,
            "DMA-BUF seek failed"
        );
        let reference = Self(Arc::new(Allocation {
            width,
            height,
            pitch,
            fd,
            cpu: Mutex::new(()),
        }));
        // Only use buffers which can also service a JPEG or software fallback.
        reference.map()?;
        reference.sync(1)?;
        reference.sync(5)?;
        Ok(reference)
    }
    pub fn pitch(&self) -> u32 {
        self.0.pitch
    }
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.0.fd.as_fd()
    }
    pub fn exclusive(&mut self) -> bool {
        Arc::get_mut(&mut self.0).is_some()
    }
    pub fn dimensions(&self) -> (u32, u32) {
        (self.0.width, self.0.height)
    }
    // Wait for the producer's implicit write fence; do not enqueue a busy
    // surface in the encoder or hold up the capture loop indefinitely.
    pub fn wait_ready(&self) -> Result<()> {
        let mut p = libc::pollfd {
            fd: self.fd().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd borrowing a live exported fd.
        ensure!(
            unsafe { libc::poll(&mut p, 1, 80) } == 1 && p.revents == libc::POLLIN,
            "DMA-BUF producer did not finish"
        );
        Ok(())
    }
    pub(super) fn video_input(&self) -> Result<DmaBuf> {
        Ok(DmaBuf {
            drm_format: Self::FORMAT,
            modifier: 0,
            width: self.0.width,
            height: self.0.height,
            planes: vec![Plane {
                offset: 0,
                pitch: self.0.pitch,
            }],
            fd: self.0.fd.try_clone()?,
            color: None,
        })
    }
    fn map(&self) -> Result<memmap2::Mmap> {
        let len = self.0.pitch as usize * self.0.height as usize;
        // SAFETY: a GBM-owned allocation has immutable size and the validated
        // single plane starts at byte zero. Reads are bracketed by sync below.
        Ok(unsafe { memmap2::MmapOptions::new().len(len).map(&self.0.fd)? })
    }
    fn sync(&self, flags: u64) -> Result<()> {
        let op = libc::_IOW::<u64>(b'b' as u32, 0);
        let mut retries = 7;
        loop {
            // SAFETY: DMA_BUF_IOCTL_SYNC accepts a pointer to one u64.
            if unsafe { libc::ioctl(self.fd().as_raw_fd(), op, &flags) } == 0 {
                return Ok(());
            }
            let err = io::Error::last_os_error();
            if retries == 0 || !matches!(err.raw_os_error(), Some(libc::EINTR | libc::EAGAIN)) {
                return Err(err.into());
            }
            retries -= 1;
            std::thread::yield_now();
        }
    }
    pub fn rgba(&self) -> Result<Arc<[u8]>> {
        let _guard = self
            .0
            .cpu
            .lock()
            .map_err(|_| anyhow::anyhow!("DMA-BUF read unavailable"))?;
        self.wait_ready()?;
        let map = self.map()?;
        let (w, h) = self.dimensions();
        let mut result = Arc::<[u8]>::new_uninit_slice((w * h * 4) as usize);
        let output = Arc::get_mut(&mut result).context("DMA-BUF readback storage")?;
        self.sync(1)?; // START | READ
        for (row, line) in map
            .chunks_exact(self.pitch() as usize)
            .zip(output.chunks_exact_mut(w as usize * 4))
        {
            for (b, p) in row
                .as_chunks::<4>()
                .0
                .iter()
                .zip(line.as_chunks_mut::<4>().0)
            {
                for (dst, byte) in p.iter_mut().zip([b[2], b[1], b[0], 255]) {
                    dst.write(byte);
                }
            }
        }
        self.sync(5)?; // END | READ
        // SAFETY: the map has exactly h rows with at least w whole pixels,
        // and every iteration wrote all four destination bytes.
        Ok(unsafe { result.assume_init() })
    }
}

/// A private linear RGBX upload surface for captures without a DMA-BUF.
/// VA-API consumes it synchronously. Never publish it as an XRGB capture.
pub(crate) struct Upload {
    buffer: NativePixelBuffer,
    map: memmap2::MmapMut,
}
impl Upload {
    const FORMAT: u32 = u32::from_le_bytes(*b"XB24");
    pub fn new(path: &std::path::Path, (w, h): (u32, u32)) -> Result<Self> {
        let device = path.metadata()?.rdev();
        let buffer = NativePixelBuffer::allocate(device, w, h, Self::FORMAT)?;
        // SAFETY: private allocation with validated length and pitch. No CPU
        // alias escapes. The previous VPP submission finishes before reuse.
        let map = unsafe {
            memmap2::MmapOptions::new()
                .len(buffer.pitch() as usize * h as usize)
                .map_mut(&buffer.0.fd)?
        };
        Ok(Self { buffer, map })
    }
    pub fn dimensions(&self) -> (u32, u32) {
        self.buffer.dimensions()
    }
    pub fn write(&mut self, rgba: &[u8]) -> Result<DmaBuf> {
        let (w, h) = self.dimensions();
        let row = w as usize * 4;
        ensure!(rgba.len() == row * h as usize, "invalid upload length");
        self.buffer.sync(2)?; // START | WRITE
        for (dst, src) in self
            .map
            .chunks_exact_mut(self.buffer.pitch() as usize)
            .zip(rgba.chunks_exact(row))
        {
            dst[..row].copy_from_slice(src);
        }
        self.buffer.sync(6)?; // END | WRITE
        let mut input = self.buffer.video_input()?;
        input.drm_format = Self::FORMAT;
        Ok(input)
    }
}
