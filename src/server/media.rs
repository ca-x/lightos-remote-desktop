//! Exactly one video producer per controller. WebSocket continues to own the
//! encoder during an ICE probe. Only a matching Ready event transfers ownership.
//! A live peer paces by its send permits, a socket by the viewer's ACK window.
use super::session::{Closed, Writer, text, write};
use super::*;
use media_codec::{CodecCapability, EncodedFrame};

mod encoder;
mod frame;
mod load;
mod metrics;
#[cfg(windows)]
mod resize;
mod transport;
use encoder::Pipeline;
use metrics::{Metrics, StreamKey};

pub(super) struct FrameTiming {
    pub captured: Instant,
    pub started: Instant,
    pub refinement: bool,
}

pub(super) struct Gate {
    pub enabled: bool,
    pub refresh: bool,
    pub deadline: Option<Instant>,
    pub next_picture: Option<Instant>,
    pub refine_at: Option<Instant>,
    pub epoch: u64,
}

pub(super) enum FrameError {
    Discard,
    Closed,
}
impl From<Closed> for FrameError {
    fn from(_: Closed) -> Self {
        Self::Closed
    }
}
type FrameResult<T> = Result<T, FrameError>;

pub(super) struct Media<'a> {
    state: &'a AppState,
    pub frames: desktop::Frames,
    observed_epoch: u64,
    lock_screen_epoch: Option<u64>,
    announced_desktop_epoch: Option<u64>,
    capture_paused: bool,
    protected_desktop: bool,
    bounds: VideoBounds,
    strategy: SchedulingStrategy,
    profile: Option<StreamProfile>,
    next_picture: Option<Instant>,
    link_scale: policy::LinkScale,
    encode_load: load::EncodeLoad,
    detail: policy::Refinements,
    transport: VideoTransport,
    flow: watch::Sender<FrameScheduler>,
    rtc: Option<rtc::Link>,
    events: rtc::Events,
    last_offer: u64,
    hdr: Option<crate::hdr::Encoder>,
    want_hdr: bool,
    pipeline: Pipeline,
    #[cfg(windows)]
    resize: Option<resize::Pending>,
    metrics: Metrics,
    video_started: Instant,
    frame_id: u64,
    pub first_sent: bool,
    #[cfg(windows)]
    socket_timer: crate::platform::windows::VideoTimer,
}

impl<'a> Media<'a> {
    pub fn new(
        state: &'a AppState,
        transport: VideoTransport,
        flow: watch::Sender<FrameScheduler>,
        events: rtc::Events,
        frames: desktop::Frames,
        lock_screen_epoch: Option<u64>,
        capabilities: Vec<CodecCapability>,
    ) -> Self {
        Self {
            state,
            transport,
            flow,
            events,
            frames,
            lock_screen_epoch,
            announced_desktop_epoch: None,
            observed_epoch: state.backend.privacy_epoch(),
            capture_paused: false,
            protected_desktop: false,
            bounds: VideoBounds::default(),
            strategy: SchedulingStrategy::Auto,
            profile: None,
            next_picture: None,
            link_scale: policy::LinkScale::default(),
            encode_load: Default::default(),
            detail: policy::Refinements::default(),
            rtc: None,
            last_offer: 0,
            hdr: None,
            want_hdr: false,
            pipeline: Pipeline::new(capabilities),
            #[cfg(windows)]
            resize: None,
            metrics: Metrics::default(),
            video_started: Instant::now(),
            frame_id: 0,
            first_sent: false,
            #[cfg(windows)]
            socket_timer: Default::default(),
        }
    }

    pub fn live(&self) -> bool {
        self.rtc.as_ref().is_some_and(|link| link.live)
    }
    fn socket_video(&self) -> bool {
        // Consent frames must follow their privacy marker on the same
        // ordered connection rather than arriving ahead of it over RTC.
        self.transport != VideoTransport::WebRtc || self.state.backend.windows_consent()
    }
    fn live_link(&self) -> Option<&rtc::Link> {
        self.rtc.as_ref().filter(|link| link.live)
    }

    pub fn active_bounds(&mut self) -> Option<&mut VideoBounds> {
        (self.first_sent || self.live()).then_some(&mut self.bounds)
    }

    pub fn scale(&mut self, value: &serde_json::Value) -> anyhow::Result<()> {
        if self.bounds.update(value)? {
            // begin_frame resets pacing if the actual encoded dimensions change.
            if let Some(link) = self.rtc.as_mut().filter(|link| link.live) {
                link.refresh = true
            } else {
                self.flow.send_modify(FrameScheduler::frame_skipped)
            }
        }
        Ok(())
    }

    fn reset_delivery(&mut self) {
        self.next_picture = None;
        self.hdr.take();
        #[cfg(windows)]
        self.resize.take();
        self.pipeline.reset_delivery();
        self.detail = Default::default();
        self.metrics = Default::default();
        self.bounds.cancel_resize();
        self.link_scale = Default::default();
        self.encode_load = Default::default();
        self.flow.send_modify(FrameScheduler::reset);
    }

    // An encoder can retain raw pixels through a complete lock/unlock cycle.
    // Discard the whole reference chain when a privacy boundary is crossed.
    pub(super) fn invalidate(&mut self) {
        self.pipeline.encoder.take();
        self.reset_delivery();
    }

    pub(super) fn monitor_changed(&mut self) {
        self.want_hdr = false;
        self.pipeline.clear_failures();
        self.invalidate();
        self.frames.mark_changed();
    }

    fn guard(&mut self, epoch: u64) -> FrameResult<()> {
        if frame_privacy_current(self.state.backend.as_ref(), epoch) {
            Ok(())
        } else {
            self.invalidate();
            Err(FrameError::Discard)
        }
    }

    fn desktop_epoch_pending(&self, epoch: u64) -> bool {
        #[cfg(windows)]
        let strict_epochs = crate::platform::windows::consent_host_enabled();
        #[cfg(not(windows))]
        let strict_epochs = false;
        strict_epochs && self.announced_desktop_epoch != Some(epoch)
    }

    fn desktop_epoch_to_announce(&mut self, epoch: u64) -> Option<u64> {
        if self.desktop_epoch_pending(epoch) {
            self.announced_desktop_epoch = Some(epoch);
            Some(epoch)
        } else {
            None
        }
    }

    async fn pause(&mut self, writer: &mut Writer, protected_desktop: bool) -> Result<(), Closed> {
        self.capture_paused = true;
        self.announced_desktop_epoch = None;
        self.protected_desktop = protected_desktop;
        let mut status = json!({"type":"desktop_state","available":false});
        if protected_desktop {
            status["reason"] = json!("windows_protected_desktop");
        }
        write(writer, text(status)).await
    }

    pub fn tick(&self) {
        self.flow.send_if_modified(|flow| {
            let before = flow.target();
            flow.tick(Instant::now());
            before != flow.target()
        });
    }

    fn nominal_fps(&self) -> u32 {
        self.profile.map_or(self.state.config.fps, |p| p.fps)
    }

    fn sync_strategy(&mut self) {
        let (requested, profile) = {
            let flow = self.flow.borrow();
            (flow.strategy(), flow.profile())
        };
        if requested != self.strategy || profile != self.profile {
            if self.nominal_fps() != profile.map_or(self.state.config.fps, |p| p.fps) {
                // Hardware timestamps, H.264 levels and GOPs may depend on
                // the opening clock. Change it at a clean reference boundary.
                self.pipeline.encoder.take();
                self.pipeline.codec = None;
                self.next_picture = None;
            }
            self.hdr.take();
            self.profile = profile;
            self.strategy = requested;
            #[cfg(windows)]
            self.resize.take();
            self.link_scale = Default::default();
            // A strategy refresh on an idle desktop must arm bounded detail
            // passes. Keep reference pixels unless dimensions actually change.
            self.detail = Default::default();
            self.pipeline.clear_rates();
            if let Some(link) = self.rtc.as_mut().filter(|link| link.live) {
                link.strategy_changed();
            }
        }
    }

    pub async fn schedule(&mut self, writer: &mut Writer) -> Result<Gate, Closed> {
        let epoch = self.state.backend.privacy_epoch();
        if epoch != self.observed_epoch {
            self.stop_rtc(writer).await?;
            self.invalidate();
            self.observed_epoch = epoch;
        }
        self.sync_strategy();
        #[cfg(windows)]
        self.socket_timer.release_if_idle();
        let live = self.live();
        let stream = StreamKey {
            live,
            h264: self.pipeline.socket_h264,
            hevc: self.live_link().is_some_and(|link| link.hevc),
            backend: self.pipeline.selected,
            epoch,
            strategy: self.strategy,
            profile: self.profile,
        };
        if self.metrics.enter(stream, &self.frames) {
            // A backend change (including an in-place fallback) invalidates
            // the previous encoder's load and dimensional ceiling.
            self.encode_load = Default::default();
            self.detail.activity = Default::default();
        }
        let (writable, deadline, refresh) = match self.live_link() {
            Some(link) => (link.writable, None, link.refresh),
            None => {
                let flow = self.flow.borrow();
                (
                    self.socket_video() && !flow.waiting(),
                    flow.next_frame_at(),
                    flow.refresh_requested(),
                )
            }
        };
        let refine_at = self.detail.deadline();
        #[cfg(windows)]
        let (refresh, refine_at) = if (refresh || refine_at.is_some())
            && self
                .frames
                .borrow()
                .as_ref()
                .is_some_and(|frame| frame.surface_retired())
        {
            // Wait on the capture watch instead of retrying an abandoned
            // keyed mutex on a still desktop.
            (false, None)
        } else {
            (refresh, refine_at)
        };
        Ok(Gate {
            enabled: ((!self.first_sent && !live) || self.state.codec_capabilities.initialized())
                && (writable
                    || self.capture_paused
                    || self.state.backend.paused()
                    || self.desktop_epoch_pending(epoch)
                    || self.state.backend.lock_screen_epoch() != self.lock_screen_epoch),
            refresh: !self.capture_paused && refresh,
            deadline,
            next_picture: self.next_picture.filter(|_| {
                self.profile.is_some()
                    && !self.capture_paused
                    && !self.state.backend.paused()
                    && !self.desktop_epoch_pending(epoch)
                    && self.state.backend.lock_screen_epoch() == self.lock_screen_epoch
            }),
            refine_at,
            epoch,
        })
    }
}
