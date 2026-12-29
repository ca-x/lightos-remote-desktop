//! Optional libei sender. All objects live on the Portal session's event thread.
//! The only transport we accept is the fd returned by this session's ConnectToEIS.
use super::{Monitor, RemoteDesktop, Session};
use libloading::Library;
use std::{
    collections::BTreeMap,
    ffi::{CStr, c_void},
    os::fd::IntoRawFd,
    time::Duration,
};

type Obj = *mut c_void;
const ABS: u32 = 1 << 1;
const KEY: u32 = 1 << 2;
const SCROLL: u32 = 1 << 4;
const BUTTON: u32 = 1 << 5;
const DISCONNECT: u32 = 2;
const SEAT_ADDED: u32 = 3;
const REMOVED: u32 = 6;
const PAUSED: u32 = 7;
const RESUMED: u32 = 8;

// Resolve the whole ABI before requesting the session fd. Older installations
// without region mapping support continue using RemoteDesktop.Notify*.
macro_rules! api {
    ($($name:ident : $ty:ty),+ $(,)?)=>{
        struct Api { _library:Library, $($name:$ty),+ }
        impl Api {
            fn load()->Option<Self>{
                // SAFETY: the signatures below match the libei.so.1 sender ABI.
                unsafe{
                    let library=Library::new("libei.so.1").ok()?;
                    Some(Self{$($name:*library.get(concat!("ei_",stringify!($name),"\0").as_bytes()).ok()?),+, _library:library})
                }
            }
        }
    }
}
api! {
    new_sender:unsafe extern "C" fn(Obj)->Obj,
    unref:unsafe extern "C" fn(Obj)->Obj,
    setup_backend_fd:unsafe extern "C" fn(Obj,i32)->i32,
    dispatch:unsafe extern "C" fn(Obj),
    get_event:unsafe extern "C" fn(Obj)->Obj,
    now:unsafe extern "C" fn(Obj)->u64,
    event_get_type:unsafe extern "C" fn(Obj)->u32,
    event_get_device:unsafe extern "C" fn(Obj)->Obj,
    event_get_seat:unsafe extern "C" fn(Obj)->Obj,
    event_unref:unsafe extern "C" fn(Obj)->Obj,
    seat_bind_capabilities:unsafe extern "C" fn(Obj,...),
    device_start_emulating:unsafe extern "C" fn(Obj,u32),
    device_stop_emulating:unsafe extern "C" fn(Obj),
    device_ref:unsafe extern "C" fn(Obj)->Obj,
    device_unref:unsafe extern "C" fn(Obj)->Obj,
    device_has_capability:unsafe extern "C" fn(Obj,u32)->bool,
    device_get_region:unsafe extern "C" fn(Obj,usize)->Obj,
    region_get_mapping_id:unsafe extern "C" fn(Obj)->*const libc::c_char,
    region_get_width:unsafe extern "C" fn(Obj)->u32,
    region_get_height:unsafe extern "C" fn(Obj)->u32,
    region_get_x:unsafe extern "C" fn(Obj)->u32,
    region_get_y:unsafe extern "C" fn(Obj)->u32,
    device_keyboard_key:unsafe extern "C" fn(Obj,u32,bool),
    device_button_button:unsafe extern "C" fn(Obj,u32,bool),
    device_pointer_motion_absolute:unsafe extern "C" fn(Obj,f64,f64),
    device_scroll_delta:unsafe extern "C" fn(Obj,f64,f64),
    device_scroll_stop:unsafe extern "C" fn(Obj,bool,bool),
    device_frame:unsafe extern "C" fn(Obj,u64),
}

pub(super) struct Sender {
    api: Api,
    context: Obj,
    devices: Vec<Obj>,
    held: BTreeMap<(u32, u32), Obj>,
    connected: bool,
    serial: u32,
}
impl Sender {
    pub async fn open(portal: &RemoteDesktop, session: &Session<RemoteDesktop>) -> Option<Self> {
        if portal.version() < 2 {
            return None;
        }
        let api = Api::load()?;
        let fd = tokio::time::timeout(
            Duration::from_secs(1),
            portal.connect_to_eis(session, Default::default()),
        )
        .await
        .ok()?
        .ok()?;
        // SAFETY: the context owns the descriptor after setup, even on failure.
        let context = unsafe { (api.new_sender)(std::ptr::null_mut()) };
        if context.is_null() {
            return None;
        }
        let mut sender = Self {
            api,
            context,
            devices: Vec::new(),
            held: BTreeMap::new(),
            connected: true,
            serial: 0,
        };
        if unsafe { (sender.api.setup_backend_fd)(context, fd.into_raw_fd()) } != 0 {
            return None;
        }
        for _ in 0..50 {
            sender.dispatch();
            if !sender.connected {
                return None;
            }
            if sender.device(KEY).is_some() && sender.device(ABS).is_some() {
                return Some(sender);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        (!sender.devices.is_empty()).then_some(sender)
    }
    pub fn dispatch(&mut self) {
        if !self.connected {
            return;
        }
        let api = &self.api;
        // SAFETY: borrowed seats and events remain live until event_unref.
        // Only resumed devices are retained, each with a matching device_ref.
        unsafe {
            (api.dispatch)(self.context);
            loop {
                let event = (api.get_event)(self.context);
                if event.is_null() {
                    break;
                }
                match (api.event_get_type)(event) {
                    SEAT_ADDED => (api.seat_bind_capabilities)(
                        (api.event_get_seat)(event),
                        ABS,
                        KEY,
                        BUTTON,
                        SCROLL,
                        std::ptr::null::<c_void>(),
                    ),
                    RESUMED => {
                        let device = (api.event_get_device)(event);
                        if !device.is_null() && !self.devices.contains(&device) {
                            self.serial = self.serial.wrapping_add(1);
                            (api.device_start_emulating)(device, self.serial);
                            self.devices.push((api.device_ref)(device));
                        }
                    }
                    REMOVED | PAUSED => {
                        let device = (api.event_get_device)(event);
                        if let Some(index) = self.devices.iter().position(|d| *d == device) {
                            self.held.retain(|_, d| *d != device);
                            (api.device_unref)(self.devices.swap_remove(index));
                        }
                    }
                    DISCONNECT => {
                        self.connected = false;
                        self.held.clear();
                    }
                    _ => {}
                }
                (api.event_unref)(event);
                if !self.connected {
                    break;
                }
            }
        }
    }
    fn device(&self, cap: u32) -> Option<Obj> {
        if !self.connected {
            return None;
        }
        self.devices
            .iter()
            .copied()
            .find(|d| unsafe { (self.api.device_has_capability)(*d, cap) })
    }
    fn frame(&self, d: Obj) {
        unsafe {
            (self.api.device_frame)(d, (self.api.now)(self.context));
        }
    }
    pub fn motion(&self, monitor: &Monitor, x: f64, y: f64) -> bool {
        let Some(mapping) = monitor.mapping.as_deref().filter(|id| !id.is_empty()) else {
            return false;
        };
        if !self.connected {
            return false;
        }
        let api = &self.api;
        // SAFETY: regions and mapping IDs are borrowed from the retained device.
        unsafe {
            for &d in &self.devices {
                if !(api.device_has_capability)(d, ABS) {
                    continue;
                }
                for i in 0..64 {
                    let region = (api.device_get_region)(d, i);
                    if region.is_null() {
                        break;
                    }
                    let id = (api.region_get_mapping_id)(region);
                    if id.is_null() || CStr::from_ptr(id).to_bytes() != mapping.as_bytes() {
                        continue;
                    }
                    let (w, h) = (
                        (api.region_get_width)(region),
                        (api.region_get_height)(region),
                    );
                    if w == 0 || h == 0 {
                        return false;
                    }
                    (api.device_pointer_motion_absolute)(
                        d,
                        f64::from((api.region_get_x)(region)) + x * f64::from(w - 1),
                        f64::from((api.region_get_y)(region)) + y * f64::from(h - 1),
                    );
                    self.frame(d);
                    return true;
                }
            }
        }
        false
    }
    pub fn has_keyboard(&self) -> bool {
        self.device(KEY).is_some()
    }
    pub fn key(&mut self, code: u32, down: bool) -> bool {
        self.press(KEY, code, down)
    }
    pub fn button(&mut self, code: u32, down: bool) -> bool {
        self.press(BUTTON, code, down)
    }
    fn press(&mut self, cap: u32, code: u32, down: bool) -> bool {
        let d = if down {
            if self.held.contains_key(&(cap, code)) {
                return true;
            }
            let Some(d) = self.device(cap) else {
                return false;
            };
            self.held.insert((cap, code), d);
            d
        } else {
            let Some(d) = self.held.remove(&(cap, code)) else {
                return false;
            };
            d
        };
        unsafe {
            if cap == KEY {
                (self.api.device_keyboard_key)(d, code, down);
            } else {
                (self.api.device_button_button)(d, code, down);
            }
        }
        self.frame(d);
        true
    }
    pub fn scroll(&self, x: f64, y: f64) -> bool {
        let Some(d) = self.device(SCROLL) else {
            return false;
        };
        unsafe {
            (self.api.device_scroll_delta)(d, x, y);
        }
        self.frame(d);
        unsafe {
            (self.api.device_scroll_stop)(d, x != 0., y != 0.);
        }
        self.frame(d);
        true
    }
    pub fn release(&mut self) {
        while let Some((&(cap, code), _)) = self.held.first_key_value() {
            self.press(cap, code, false);
        }
    }
}
impl Drop for Sender {
    fn drop(&mut self) {
        self.release();
        unsafe {
            for d in self.devices.drain(..) {
                if self.connected {
                    (self.api.device_stop_emulating)(d);
                }
                (self.api.device_unref)(d);
            }
            if self.connected {
                (self.api.dispatch)(self.context);
            }
            (self.api.unref)(self.context);
        }
    }
}
