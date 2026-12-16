//! Ext-image-copy capture negotiates a DRM device and per-format modifiers.
//! Keep SHM until the encoder actually requests same-size VA-API frames.
use super::*;
use media_codec::NativePixelBuffer;
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1::{self as params, ZwpLinuxBufferParamsV1},
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
};

pub(super) struct Slot {
    pub handle: wl_buffer::WlBuffer,
    pub pixels: NativePixelBuffer,
}
impl Drop for Slot {
    fn drop(&mut self) {
        self.handle.destroy();
    }
}
delegate_noop!(State: ignore ZwpLinuxDmabufV1);
impl Dispatch<ZwpLinuxBufferParamsV1, ()> for State {
    fn event(
        s: &mut Self,
        _: &ZwpLinuxBufferParamsV1,
        e: params::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let params::Event::Created { buffer } = e {
            s.imported = Some(buffer);
        }
    }
    wayland_client::event_created_child!(State, ZwpLinuxBufferParamsV1, [
        params::EVT_CREATED_OPCODE => (wl_buffer::WlBuffer, ())
    ]);
}

pub(super) struct Pool {
    manager: ZwpLinuxDmabufV1,
    slots: Vec<Slot>,
    shape: (u64, u32, u32),
}
impl Drop for Pool {
    fn drop(&mut self) {
        self.slots.clear();
        self.manager.destroy();
    }
}
impl Pool {
    pub fn new(manager: ZwpLinuxDmabufV1) -> Self {
        Self {
            manager,
            slots: vec![],
            shape: (0, 0, 0),
        }
    }
    pub fn next(
        &mut self,
        queue: &mut EventQueue<State>,
        state: &mut State,
    ) -> Result<Option<&Slot>> {
        let Some(device) = state.render_node.filter(|_| state.linear_xrgb) else {
            return Ok(None);
        };
        let (w, h) = state.size;
        if self.shape != (device, w, h) {
            self.slots.clear();
            self.shape = (device, w, h);
        }
        // The compositor is finished on ready. Arc ownership also accounts
        // for latest-frame, async encoder and compatibility readback users.
        if let Some(index) = self.slots.iter_mut().position(|s| s.pixels.exclusive()) {
            return Ok(Some(&self.slots[index]));
        }
        if self.slots.len() >= 3 {
            return Ok(None);
        }
        let pixels = NativePixelBuffer::allocate_linear(device, w, h)?;
        let params = self.manager.create_params(&queue.handle(), ());
        params.add(pixels.fd(), 0, 0, pixels.pitch(), 0, 0);
        // Async create can fail cleanly without a fatal protocol error.
        params.create(
            w as i32,
            h as i32,
            NativePixelBuffer::FORMAT,
            params::Flags::empty(),
        );
        let reply = queue.roundtrip(state);
        params.destroy();
        reply?;
        let handle = state
            .imported
            .take()
            .context("Wayland could not import linear DMA-BUF")?;
        let slot = Slot { handle, pixels };
        if !state.constraints
            || state.size != (w, h)
            || state.render_node != Some(device)
            || !state.linear_xrgb
        {
            return Ok(None);
        }
        self.slots.push(slot);
        Ok(self.slots.last())
    }
}
