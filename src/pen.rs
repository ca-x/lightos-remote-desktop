//! Single pen owned by the input thread. A release barrier also leaves proximity.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    x: f64,
    y: f64,
    pressure: f64,
    tilt_x: i32,
    tilt_y: i32,
    contact: bool,
    eraser: bool,
    barrel: bool,
    leave: bool,
}
impl Sample {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            [self.x, self.y, self.pressure]
                .iter()
                .all(|v| (0.0..=1.0).contains(v))
                && (-90..=90).contains(&self.tilt_x)
                && (-90..=90).contains(&self.tilt_y)
                && !(self.leave && self.contact),
            "invalid pen sample"
        );
        Ok(())
    }
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Point {
    x: i32,
    y: i32,
    pressure: i32,
    tilt_x: i32,
    tilt_y: i32,
    contact: i32,
    eraser: i32,
    barrel: i32,
    in_range: i32,
}
unsafe extern "C" {
    fn lrd_pen_supported() -> i32;
    fn lrd_pen_send(device: *mut usize, before: *const Point, current: *const Point) -> i32;
    fn lrd_pen_close(device: usize);
}

pub fn supported() -> bool {
    unsafe { lrd_pen_supported() != 0 }
}

#[derive(Default)]
pub(crate) struct Device {
    handle: usize,
    last: Point,
}
impl Device {
    fn send(&mut self, p: Point) -> Result<()> {
        ensure!(
            unsafe { lrd_pen_send(&mut self.handle, &self.last, &p) != 0 },
            "pen injection unavailable"
        );
        self.last = p;
        Ok(())
    }
    pub fn apply(&mut self, sample: &Sample, origin: (i32, i32), size: (f64, f64)) -> Result<()> {
        sample.validate()?;
        if sample.leave {
            return self.release();
        }
        if self.last.in_range != 0 && self.last.eraser != sample.eraser as i32 {
            self.release()?;
        }
        let p = Point {
            x: origin.0 + (sample.x * (size.0 - 1.).max(0.)).round() as i32,
            y: origin.1 + (sample.y * (size.1 - 1.).max(0.)).round() as i32,
            pressure: if sample.contact {
                (sample.pressure * 1024.).round() as i32
            } else {
                0
            },
            tilt_x: sample.tilt_x,
            tilt_y: sample.tilt_y,
            contact: sample.contact as i32,
            eraser: sample.eraser as i32,
            barrel: sample.barrel as i32,
            in_range: 1,
        };
        if self.last.in_range == 0 && sample.contact {
            self.send(Point {
                contact: 0,
                pressure: 0,
                ..p
            })?;
        }
        self.send(p)
    }
    pub fn release(&mut self) -> Result<()> {
        if self.last.contact != 0 {
            self.send(Point {
                contact: 0,
                pressure: 0,
                barrel: 0,
                ..self.last
            })?;
        }
        if self.last.in_range != 0 {
            self.send(Point {
                in_range: 0,
                barrel: 0,
                ..self.last
            })?;
        }
        Ok(())
    }
}
impl Drop for Device {
    fn drop(&mut self) {
        let _ = self.release();
        if self.handle != 0 {
            unsafe { lrd_pen_close(self.handle) };
        }
    }
}
