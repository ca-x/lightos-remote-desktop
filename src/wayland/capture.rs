//! A single output capture session with reusable SHM and optional DMA-BUF.
#[path = "dma.rs"]
mod dma;
use anyhow::{Context, Result, bail, ensure};
use media_codec::NativePixelBuffer;
use std::{
    collections::BTreeMap,
    fs::File,
    os::fd::{AsFd, FromRawFd},
    sync::Arc,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool},
};
use wayland_protocols::ext::{
    image_capture_source::v1::client::{
        ext_image_capture_source_v1::ExtImageCaptureSourceV1,
        ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1},
        ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
        ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
    },
};

pub(super) struct Pixels {
    pub width: u32,
    pub height: u32,
    pub data: Arc<[u8]>,
}
impl Pixels {
    fn oriented(self, transform: u32) -> Result<Self> {
        ensure!(transform < 8, "unsupported capture transform");
        let source_width = self.width as usize;
        let source_height = self.height as usize;
        let length = source_width
            .checked_mul(source_height)
            .and_then(|pixels| pixels.checked_mul(4))
            .context("capture dimensions overflow")?;
        ensure!(
            source_width > 0 && source_height > 0 && self.data.len() == length,
            "invalid capture pixels"
        );
        if transform == 0 {
            return Ok(self);
        }
        let (width, height) = if transform % 2 == 1 {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        };
        let mut data = vec![0; length];
        for (index, pixel) in self.data.as_chunks::<4>().0.iter().enumerate() {
            let column = index % source_width;
            let row = index / source_width;
            let (mut column, row) = match transform % 4 {
                0 => (column, row),
                1 => (source_height - 1 - row, column),
                2 => (source_width - 1 - column, source_height - 1 - row),
                _ => (row, source_width - 1 - column),
            };
            if transform >= 4 {
                column = width as usize - 1 - column;
            }
            let offset = (row * width as usize + column) * 4;
            data[offset..offset + 4].copy_from_slice(pixel);
        }
        Ok(Self {
            width,
            height,
            data: data.into(),
        })
    }
}
#[derive(Debug)]
pub(super) struct Reconfigure;
impl std::fmt::Display for Reconfigure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("capture output changed")
    }
}
impl std::error::Error for Reconfigure {}

#[derive(Default)]
struct Output {
    name: String,
    transform: u32,
}
#[derive(Default)]
struct State {
    outputs: BTreeMap<u32, Output>,
    initialized: bool,
    topology_changed: bool,
    size: (u32, u32),
    formats: Vec<wl_shm::Format>,
    render_node: Option<u64>,
    linear_xrgb: bool,
    imported: Option<wl_buffer::WlBuffer>,
    constraints: bool,
    stopped: bool,
    ready: bool,
    failed: bool,
    transform: u32,
}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        s: &mut Self,
        _: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if s.initialized
            && match e {
                wl_registry::Event::Global { interface, .. } => interface == "wl_output",
                wl_registry::Event::GlobalRemove { name } => s.outputs.contains_key(&name),
                _ => false,
            }
        {
            s.topology_changed = true;
        }
    }
}
impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(
        s: &mut Self,
        _: &wl_output::WlOutput,
        e: wl_output::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let output = s.outputs.entry(*id).or_default();
        match e {
            wl_output::Event::Name { name } => {
                if s.initialized && output.name != name {
                    s.topology_changed = true;
                }
                output.name = name;
            }
            wl_output::Event::Geometry {
                transform: WEnum::Value(value),
                ..
            } => {
                if s.initialized && output.transform != value as u32 {
                    s.topology_changed = true;
                }
                output.transform = value as u32;
            }
            _ => {}
        }
    }
}
impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for State {
    fn event(
        s: &mut Self,
        _: &ExtImageCopyCaptureSessionV1,
        e: ext_image_copy_capture_session_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if s.constraints && !matches!(e, ext_image_copy_capture_session_v1::Event::Stopped) {
            s.formats.clear();
            s.render_node = None;
            s.linear_xrgb = false;
            s.constraints = false;
        }
        match e {
            ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                s.size = (width, height)
            }
            ext_image_copy_capture_session_v1::Event::ShmFormat {
                format: WEnum::Value(format),
            } => s.formats.push(format),
            ext_image_copy_capture_session_v1::Event::DmabufDevice { device } => {
                s.render_node = device.as_slice().try_into().ok().map(u64::from_ne_bytes);
            }
            ext_image_copy_capture_session_v1::Event::DmabufFormat { format, modifiers }
                if format == NativePixelBuffer::FORMAT =>
            {
                s.linear_xrgb |= modifiers.as_chunks::<8>().0.contains(&[0; 8]);
            }
            ext_image_copy_capture_session_v1::Event::Done => s.constraints = true,
            ext_image_copy_capture_session_v1::Event::Stopped => s.stopped = true,
            _ => {}
        }
    }
}
impl Dispatch<ExtImageCopyCaptureFrameV1, ()> for State {
    fn event(
        s: &mut Self,
        _: &ExtImageCopyCaptureFrameV1,
        e: ext_image_copy_capture_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            ext_image_copy_capture_frame_v1::Event::Ready => s.ready = true,
            ext_image_copy_capture_frame_v1::Event::Failed { .. } => s.failed = true,
            ext_image_copy_capture_frame_v1::Event::Transform { transform } => {
                s.transform = match transform {
                    WEnum::Value(value) => value as u32,
                    WEnum::Unknown(value) => value,
                }
            }
            _ => {}
        }
    }
}
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(State: ignore ExtImageCaptureSourceV1);
delegate_noop!(State: ignore ExtImageCopyCaptureManagerV1);

pub(super) enum Surface {
    Dma(NativePixelBuffer),
    Shm(media_codec::ShmPixels),
}

struct Buffer {
    handle: wl_buffer::WlBuffer,
    map: Arc<memmap2::Mmap>,
    width: u32,
    height: u32,
    format: wl_shm::Format,
}
impl Drop for Buffer {
    fn drop(&mut self) {
        self.handle.destroy();
    }
}
impl Buffer {
    fn new(
        shm: &wl_shm::WlShm,
        queue: &QueueHandle<State>,
        width: u32,
        height: u32,
        format: wl_shm::Format,
    ) -> Result<Self> {
        ensure!(
            width > 0
                && height > 0
                && width <= 8192
                && height <= 8192
                && u64::from(width) * u64::from(height) <= 33_554_432,
            "invalid capture buffer dimensions"
        );
        let length = u64::from(width) * u64::from(height) * 4;
        let fd = unsafe {
            libc::memfd_create(
                c"lightos-wayland-frame".as_ptr(),
                libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
            )
        };
        ensure!(
            fd >= 0,
            "create capture buffer: {}",
            std::io::Error::last_os_error()
        );
        // This descriptor has one owner. Both peers retain mappings, and size
        // seals prevent truncation while the compositor writes the buffer.
        let file = unsafe { File::from_raw_fd(fd) };
        file.set_len(length)?;
        ensure!(
            unsafe {
                libc::fcntl(
                    fd,
                    libc::F_ADD_SEALS,
                    libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL,
                )
            } >= 0,
            "seal capture buffer: {}",
            std::io::Error::last_os_error()
        );
        let map = unsafe { memmap2::Mmap::map(&file)? };
        let pool = shm.create_pool(file.as_fd(), length as i32, queue, ());
        let handle = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            (width * 4) as i32,
            format,
            queue,
            (),
        );
        pool.destroy();
        Ok(Self {
            handle,
            map: Arc::new(map),
            width,
            height,
            format,
        })
    }
    fn view(&self) -> media_codec::ShmPixels {
        media_codec::ShmPixels {
            map: self.map.clone(),
            bgra: matches!(
                self.format,
                wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888
            ),
            opaque: matches!(
                self.format,
                wl_shm::Format::Xrgb8888 | wl_shm::Format::Xbgr8888
            ),
        }
    }
}
struct Pending(ExtImageCopyCaptureFrameV1);
impl Drop for Pending {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

pub(super) struct Reusable {
    queue: EventQueue<State>,
    state: State,
    shm: wl_shm::WlShm,
    session: ExtImageCopyCaptureSessionV1,
    source: ExtImageCaptureSourceV1,
    outputs: Vec<wl_output::WlOutput>,
    buffers: [Option<Buffer>; 3],
    pool: Option<dma::Pool>,
}
impl Drop for Reusable {
    fn drop(&mut self) {
        self.pool.take();
        self.buffers = Default::default();
        self.session.destroy();
        self.source.destroy();
        for output in &self.outputs {
            output.release();
        }
    }
}
impl Reusable {
    pub fn try_new(connection: Connection, selected: Option<&str>) -> Result<Option<Self>> {
        let (globals, mut queue) = registry_queue_init::<State>(&connection)?;
        let q = queue.handle();
        let Ok(manager): Result<ExtImageCopyCaptureManagerV1, _> = globals.bind(&q, 1..=1, ())
        else {
            return Ok(None);
        };
        let Ok(sources): Result<ExtOutputImageCaptureSourceManagerV1, _> =
            globals.bind(&q, 1..=1, ())
        else {
            return Ok(None);
        };
        let Ok(shm): Result<wl_shm::WlShm, _> = globals.bind(&q, 1..=1, ()) else {
            return Ok(None);
        };
        let entries: Vec<_> = globals.contents().with_list(|list| {
            list.iter()
                .filter(|g| g.interface == "wl_output")
                .map(|g| (g.name, g.version))
                .collect()
        });
        if entries.is_empty()
            || (selected.is_none() && entries.len() != 1)
            || entries.iter().any(|(_, v)| *v < 4)
        {
            return Ok(None);
        }
        let outputs: Vec<wl_output::WlOutput> = entries
            .iter()
            .map(|(id, _)| globals.registry().bind(*id, 4, &q, *id))
            .collect();
        let mut state = State::default();
        queue.roundtrip(&mut state)?;
        let Some((index, _)) = entries.iter().enumerate().find(|(_, (id, _))| {
            state
                .outputs
                .get(id)
                .is_some_and(|o| selected.is_none_or(|name| o.name == name))
        }) else {
            return Ok(None);
        };
        let source = sources.create_source(&outputs[index], &q, ());
        let session = manager.create_session(&source, Options::empty(), &q, ());
        while !state.constraints && !state.stopped {
            queue.blocking_dispatch(&mut state)?;
        }
        let mut capture = Self {
            queue,
            state,
            shm,
            session,
            source,
            outputs,
            buffers: Default::default(),
            pool: globals.bind(&q, 3..=3, ()).ok().map(dma::Pool::new),
        };
        if capture.state.stopped || capture.format().is_none() {
            return Ok(None);
        }
        capture.state.initialized = true;
        tracing::debug!("using reusable Wayland capture session");
        Ok(Some(capture))
    }
    fn format(&self) -> Option<wl_shm::Format> {
        [
            wl_shm::Format::Xbgr8888,
            wl_shm::Format::Abgr8888,
            wl_shm::Format::Xrgb8888,
            wl_shm::Format::Argb8888,
        ]
        .into_iter()
        .find(|f| self.state.formats.contains(f))
    }
    fn check_output(&self) -> Result<()> {
        if self.state.stopped || self.state.topology_changed {
            return Err(Reconfigure.into());
        }
        Ok(())
    }
    pub fn capture(&mut self, prefer_dma: bool) -> Result<(Pixels, Duration, Option<Surface>)> {
        for _ in 0..3 {
            self.queue.dispatch_pending(&mut self.state)?;
            self.check_output()?;
            while !self.state.constraints {
                self.queue.blocking_dispatch(&mut self.state)?;
                self.check_output()?;
            }
            let (width, height) = self.state.size;
            let format = self
                .format()
                .context("capture has no supported SHM format")?;
            let mut slot = None;
            if prefer_dma && let Some(pool) = &mut self.pool {
                match pool.next(&mut self.queue, &mut self.state) {
                    Ok(buffer) => slot = buffer.map(|s| (s.handle.clone(), s.pixels.clone())),
                    Err(error) => {
                        tracing::info!(%error,"Wayland DMA-BUF unavailable, retaining shared memory");
                        self.pool = None;
                    }
                }
                self.check_output()?;
                if !self.state.constraints
                    || self.state.size != (width, height)
                    || self.format() != Some(format)
                {
                    continue;
                }
            }
            // An encoder may still be reading the previous mapping, including
            // after cancellation. Never let the compositor overwrite such a slot.
            // If all slots are held, retire one handle and keep its mapping alive
            // through the frame owners until the last reader finishes.
            let index = if slot.is_none() {
                let free = self.buffers.iter_mut().position(|b| {
                    b.as_mut()
                        .is_none_or(|b| Arc::get_mut(&mut b.map).is_some())
                });
                let index = free.unwrap_or(0);
                let buffer = &mut self.buffers[index];
                if free.is_none()
                    || buffer.as_ref().is_none_or(|b| {
                        b.width != width || b.height != height || b.format != format
                    })
                {
                    *buffer = Some(Buffer::new(
                        &self.shm,
                        &self.queue.handle(),
                        width,
                        height,
                        format,
                    )?);
                }
                index
            } else {
                0
            };
            self.state.ready = false;
            self.state.failed = false;
            self.state.transform = 0;
            let frame = Pending(self.session.create_frame(&self.queue.handle(), ()));
            let handle = slot
                .as_ref()
                .map(|s| &s.0)
                .unwrap_or_else(|| &self.buffers[index].as_ref().unwrap().handle);
            frame.0.attach_buffer(handle);
            // We do not maintain accumulated damage between capture requests.
            // The protocol requires full buffer damage in that case, even when
            // the allocation is reused; partial updates can retain black areas.
            frame.0.damage_buffer(0, 0, width as i32, height as i32);
            frame.0.capture();
            while !self.state.ready && !self.state.failed {
                self.queue.blocking_dispatch(&mut self.state)?;
                self.check_output()?;
            }
            if self.state.failed {
                if slot.is_some() {
                    self.pool = None;
                }
                continue;
            }
            if let Some((_, pixels)) = slot {
                let start = Instant::now();
                if self.state.transform != 0 || pixels.wait_ready().is_err() {
                    self.pool = None;
                    continue;
                }
                // Do not retain full-resolution CPU copies after transitioning
                // to a validated DMA-BUF capture.
                self.buffers = Default::default();
                return Ok((
                    Pixels {
                        width,
                        height,
                        data: Arc::from([]),
                    },
                    start.elapsed(),
                    Some(Surface::Dma(pixels)),
                ));
            }
            let buffer = self.buffers[index].as_ref().unwrap();
            // Damage may take minutes. Count only work on the returned pixels.
            let start = Instant::now();
            let view = buffer.view();
            if self.state.transform == 0 {
                return Ok((
                    Pixels {
                        width,
                        height,
                        data: Arc::from([]),
                    },
                    start.elapsed(),
                    Some(Surface::Shm(view)),
                ));
            }
            let pixels = Pixels {
                width,
                height,
                data: view.rgba(),
            }
            .oriented(self.state.transform)?;
            return Ok((pixels, start.elapsed(), None));
        }
        bail!("capture buffer constraints did not settle")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(width: u32, height: u32) -> Pixels {
        Pixels {
            width,
            height,
            data: (0..width * height)
                .flat_map(|index| [index as u8, index as u8 + 10, 200, 255])
                .collect::<Vec<_>>()
                .into(),
        }
    }

    #[test]
    fn reusable_capture_orients_all_eight_transforms() {
        let expected = [
            (2, 3, [0, 1, 2, 3, 4, 5]),
            (3, 2, [4, 2, 0, 5, 3, 1]),
            (2, 3, [5, 4, 3, 2, 1, 0]),
            (3, 2, [1, 3, 5, 0, 2, 4]),
            (2, 3, [1, 0, 3, 2, 5, 4]),
            (3, 2, [0, 2, 4, 1, 3, 5]),
            (2, 3, [4, 5, 2, 3, 0, 1]),
            (3, 2, [5, 3, 1, 4, 2, 0]),
        ];
        for (transform, (width, height, order)) in expected.into_iter().enumerate() {
            let source = frame(2, 3);
            let retained = source.data.clone();
            let output = source.oriented(transform as u32).unwrap();
            assert_eq!((output.width, output.height), (width, height));
            let pixels: Vec<_> = order
                .into_iter()
                .flat_map(|index| [index, index + 10, 200, 255])
                .collect();
            assert_eq!(&*output.data, &pixels, "transform {transform}");
            assert_eq!(&*retained, &*frame(2, 3).data);
            if transform == 0 {
                assert!(Arc::ptr_eq(&output.data, &retained));
            }
        }
    }

    #[test]
    fn reusable_capture_transform_handles_singleton_axes_and_rejects_invalid_frames() {
        for (width, height) in [(1, 1), (1, 3), (3, 1)] {
            for transform in 0..8 {
                let output = frame(width, height).oriented(transform).unwrap();
                let mut indices: Vec<_> = output
                    .data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|pixel| pixel[0])
                    .collect();
                indices.sort_unstable();
                assert_eq!(indices, (0..(width * height) as u8).collect::<Vec<_>>());
            }
        }
        assert!(frame(2, 3).oriented(8).is_err());
        assert!(frame(0, 3).oriented(0).is_err());
        assert!(
            Pixels {
                width: 2,
                height: 3,
                data: vec![0; 23].into()
            }
            .oriented(1)
            .is_err()
        );
        assert!(
            Pixels {
                width: u32::MAX,
                height: u32::MAX,
                data: vec![0; 4].into()
            }
            .oriented(0)
            .is_err()
        );
    }
}
