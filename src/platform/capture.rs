//! One pending raw frame for asynchronous native capture. Only the latest
//! surface matters. Stream failure always takes precedence over queued pixels.
use super::native::DamageSample;
use crate::backend::Frame;
use anyhow::{Result, bail};
use std::{
    sync::{Condvar, Mutex},
    time::Duration,
};

#[derive(Default)]
struct CaptureState {
    damage: DamageSample,
    frame: Option<Frame>,
    error: Option<String>,
}

#[derive(Default)]
pub(super) struct CaptureEvents {
    state: Mutex<CaptureState>,
    ready: Condvar,
}

impl CaptureEvents {
    pub(super) fn publish(
        &self,
        mut frame: Frame,
        sample: impl FnOnce(&mut DamageSample) -> Option<f64>,
    ) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.error.is_some() {
            return;
        }
        frame.damage = sample(&mut state.damage);
        let old = state.frame.replace(frame);
        drop(state);
        self.ready.notify_one();
        // Releasing a GPU surface can involve driver work.
        drop(old);
    }

    pub(super) fn next(&self, timeout: Duration) -> Result<Option<Frame>> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let (mut state, _) = self
            .ready
            .wait_timeout_while(state, timeout, |s| s.error.is_none() && s.frame.is_none())
            .unwrap_or_else(|e| e.into_inner());
        if let Some(error) = &state.error {
            bail!("{error}");
        }
        Ok(state.frame.take())
    }

    pub(super) fn clear_frame(&self) {
        let old = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .frame
            .take();
        drop(old);
    }

    pub(super) fn fail(&self, error: String) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.error.get_or_insert(error);
        let old = state.frame.take();
        drop(state);
        self.ready.notify_all();
        drop(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stream_error_clears_queued_frame() {
        let events = CaptureEvents::default();
        events.state.lock().unwrap().frame = Some(Frame::new(1, 1, vec![0; 4].into()));
        events.fail("revoked".into());
        let state = events.state.lock().unwrap();
        assert!(state.frame.is_none());
        assert_eq!(state.error.as_deref(), Some("revoked"));
    }
}
