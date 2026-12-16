//! A single pagefile-backed RGBA slot shared only with the native encoder
//! child. There is no global name or file on disk. The pipe carries the
//! request and its completion, which serialize access to the slot.
use anyhow::{Context, Result, ensure};
use std::{io, ptr};
use windows_sys::Win32::{
    Foundation::{CloseHandle, DuplicateHandle, HANDLE, INVALID_HANDLE_VALUE},
    System::{
        Memory::{
            CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS,
            MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
        },
        Threading::GetCurrentProcess,
    },
};

struct View {
    address: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}

// SAFETY: file mapping views have process lifetime and no thread affinity.
// Only Writer exposes mutation and it requires exclusive access.
unsafe impl Send for View {}

impl View {
    fn map(handle: HANDLE, access: u32, len: usize) -> Result<Self> {
        ensure!(
            (1..=super::MAX_MESSAGE).contains(&len),
            "invalid shared frame length"
        );
        // SAFETY: the OS validates the handle, access and complete byte range.
        let address = unsafe { MapViewOfFile(handle, access, 0, 0, len) };
        if address.Value.is_null() {
            return Err(io::Error::last_os_error()).context("map shared video frame");
        }
        Ok(Self { address, len })
    }
}
impl Drop for View {
    fn drop(&mut self) {
        // SAFETY: this object uniquely owns the view returned by MapViewOfFile.
        unsafe {
            UnmapViewOfFile(self.address);
        }
    }
}

pub(crate) struct Writer(View);
impl Writer {
    pub(crate) fn new(child: &tokio::process::Child, len: usize) -> Result<(Self, u64)> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        let target = child.raw_handle().context("video worker exited")?;
        ensure!(
            (1..=super::MAX_MESSAGE).contains(&len),
            "invalid video slot"
        );
        // SAFETY: unnamed non-inheritable section, no caller-supplied pointers.
        let handle = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                ptr::null(),
                PAGE_READWRITE,
                0,
                len as u32,
                ptr::null(),
            )
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error()).context("allocate shared video frame");
        }
        // SAFETY: the handle was newly allocated above and is owned here.
        let mapping = unsafe { OwnedHandle::from_raw_handle(handle) };
        let view = View::map(mapping.as_raw_handle(), FILE_MAP_WRITE, len)?;
        let mut remote = ptr::null_mut();
        // SAFETY: target belongs to the live, private encoder child. It gets
        // read access only. The returned handle is meaningful only there.
        if unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                mapping.as_raw_handle(),
                target,
                &mut remote,
                FILE_MAP_READ,
                0,
                0,
            )
        } == 0
        {
            return Err(io::Error::last_os_error()).context("share video frame with encoder");
        }
        Ok((Self(view), remote as usize as u64))
    }
    pub(crate) fn write(&mut self, pixels: &[u8]) -> Result<()> {
        ensure!(
            pixels.len() == self.0.len,
            "shared video frame size changed"
        );
        // SAFETY: both non-overlapping regions span len bytes. Worker::exchange
        // cannot re-enter before the reply. Abandoned exchanges retire the child.
        unsafe {
            ptr::copy_nonoverlapping(pixels.as_ptr(), self.0.address.Value.cast(), self.0.len);
        }
        Ok(())
    }
}

pub(crate) struct Reader(View);
// SAFETY: this view is mapped read-only, and the parent waits for the encoder
// thread to finish with a frame before overwriting any bytes.
unsafe impl Sync for Reader {}
impl Reader {
    pub(crate) fn open(value: u64, len: usize) -> Result<Self> {
        let handle = usize::try_from(value)? as HANDLE;
        ensure!(
            !handle.is_null() && handle != INVALID_HANDLE_VALUE,
            "invalid video handle"
        );
        let view = View::map(handle, FILE_MAP_READ, len)?;
        // SAFETY: the duplicate is owned by the child. The view retains the
        // section after the handle is closed.
        unsafe {
            CloseHandle(handle);
        }
        Ok(Self(view))
    }
    pub(crate) fn pixels(&self) -> &[u8] {
        // SAFETY: mapped and validated at initialization. The only writer
        // cannot submit a new frame until the current reply has been sent.
        unsafe { std::slice::from_raw_parts(self.0.address.Value.cast(), self.0.len) }
    }
}
