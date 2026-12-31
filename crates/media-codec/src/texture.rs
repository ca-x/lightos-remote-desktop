//! Owned WGC and Desktop Duplication snapshots. An Arc prevents recycling during encode or still-frame
//! refinement. GPU access across devices is synchronized by an IDXGIKeyedMutex.
use anyhow::{Context, Result, ensure};
use std::{
    ffi::c_void,
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use windows_sys::Win32::{
    Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE},
    System::Threading::GetCurrentProcess,
};

unsafe extern "C" {
    fn lrd_slot_create(src: *mut c_void, width: u32, height: u32) -> *mut c_void;
    fn lrd_slot_free(slot: *mut c_void);
    fn lrd_slot_copy(slot: *mut c_void, src: *mut c_void) -> bool;
    fn lrd_slot_read(slot: *mut c_void, bytes: *mut u8, length: usize) -> bool;
    fn lrd_slot_handle(slot: *mut c_void) -> HANDLE;
}

#[derive(Debug)]
struct Slot {
    raw: NonNull<c_void>,
    retired: AtomicBool,
}

// SAFETY: creation requires D3D multithread protection. Captures require
// exclusive ownership, reads on other threads use the texture's keyed mutex.
unsafe impl Send for Slot {}
unsafe impl Sync for Slot {}
impl Drop for Slot {
    fn drop(&mut self) {
        // SAFETY: Slot is the sole owner of the native allocation.
        unsafe { lrd_slot_free(self.raw.as_ptr()) }
    }
}

pub(crate) const SLOT_COUNT: usize = 3;
static NEXT_TEXTURE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug)]
pub struct NativePixelBuffer {
    // A recreated pool can reuse both an index and an NT handle value.
    // Only this allocation ID identifies the same underlying GPU resource.
    pub(crate) index: u8,
    pub(crate) allocation: u64,
    slot: Arc<Slot>,
    width: u32,
    height: u32,
}

impl NativePixelBuffer {
    // A worker may die while holding the keyed mutex. Neither another
    // device nor the producer may reuse that shared texture afterwards.
    pub(crate) fn retire(&self) {
        self.slot.retired.store(true, Ordering::Release);
    }

    pub fn is_retired(&self) -> bool {
        self.slot.retired.load(Ordering::Acquire)
    }

    pub(crate) fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub(crate) fn duplicate(&self, child: &tokio::process::Child) -> Result<u64> {
        let process = child.raw_handle().context("video worker exited")?;
        let mut target = std::ptr::null_mut();
        // SAFETY: slot owns a read-only texture handle. The duplicate belongs
        // to this one live worker and is consumed on receipt or process exit.
        let ok = unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                lrd_slot_handle(self.slot.raw.as_ptr()),
                process,
                &mut target,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        };
        ensure!(
            ok != 0,
            "could not share the video texture with the encoder"
        );
        Ok(target as usize as u64)
    }

    pub fn rgba(&self) -> Result<Arc<[u8]>> {
        let mut bytes =
            Arc::<[u8]>::new_uninit_slice(self.width as usize * self.height as usize * 4);
        let output = Arc::get_mut(&mut bytes).unwrap();
        // SAFETY: lrd_slot_read checks the length and writes every row before
        // reporting success. Discard any partial readback on failure.
        ensure!(
            unsafe {
                lrd_slot_read(
                    self.slot.raw.as_ptr(),
                    output.as_mut_ptr().cast(),
                    output.len(),
                )
            },
            "D3D11 texture readback failed"
        );
        // SAFETY: the successful read above initialized the entire allocation.
        Ok(unsafe { bytes.assume_init() })
    }
}

#[derive(Default)]
pub struct TexturePool {
    slots: Vec<NativePixelBuffer>,
}

impl TexturePool {
    /// Copy the current capture surface before the producer reclaims it.
    ///
    /// # Safety
    /// The pointer must be a live ID3D11Texture2D for this callback.
    pub unsafe fn snapshot(
        &mut self,
        source: *mut c_void,
        width: u32,
        height: u32,
    ) -> Option<NativePixelBuffer> {
        if source.is_null()
            || !(1..=3840).contains(&width)
            || !(1..=3840).contains(&height)
            || width * height > 3840 * 2160
        {
            return None;
        }
        self.slots
            .retain(|s| (s.width, s.height) == (width, height));
        let index = self
            .slots
            .iter()
            .position(|s| Arc::strong_count(&s.slot) == 1)
            .unwrap_or(self.slots.len());
        // Current frame, frame in flight, and the pending frame. Never
        // hold up capture waiting for a client or grow an unbounded pool.
        if index >= SLOT_COUNT {
            return None;
        }
        if self
            .slots
            .get(index)
            .is_none_or(NativePixelBuffer::is_retired)
        {
            // SAFETY: the capture callback owns source until we return.
            let raw = NonNull::new(unsafe { lrd_slot_create(source, width, height) })?;
            let next = NativePixelBuffer {
                index: index as u8,
                allocation: NEXT_TEXTURE.fetch_add(1, Ordering::Relaxed),
                slot: Arc::new(Slot {
                    raw,
                    retired: AtomicBool::new(false),
                }),
                width,
                height,
            };
            if let Some(slot) = self.slots.get_mut(index) {
                *slot = next;
            } else {
                self.slots.push(next);
            }
        }
        let entry = &mut self.slots[index];
        let slot = Arc::get_mut(&mut entry.slot)?;
        // SAFETY: no published Frame references the exclusively borrowed slot.
        if !unsafe { lrd_slot_copy(slot.raw.as_ptr(), source) } {
            self.slots.clear();
            return None;
        }
        Some(entry.clone())
    }
}
