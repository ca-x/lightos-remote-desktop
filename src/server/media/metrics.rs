//! Counters are reset on a route/codec/epoch/strategy change, so an opening
//! JPEG never contributes to H.264 latency. Capture, encoded output, native
//! submission and socket send are measured at their respective boundaries.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct StreamKey {
    pub live: bool,
    pub h264: bool,
    pub hevc: bool,
    pub backend: Option<EncoderBackend>,
    pub epoch: u64,
    pub strategy: SchedulingStrategy,
    pub profile: Option<StreamProfile>,
}

// One interval per metrics response. Latency percentiles separately retain
// the last 120 observations for the current stream, even across idle periods.
#[derive(Default)]
struct Interval {
    source: u64,
    encoded: u64,
    submitted: u64,
    native: u64,
    scaled: u64,
    skipped: u64,
    keyframes: u64,
    bytes: u64,
}

#[derive(Default)]
pub(super) struct Metrics {
    key: Option<StreamKey>,
    since: Option<Instant>,
    interval: Interval,
    pub(super) source_size: Option<(u32, u32)>,
    encoded_size: Option<(u32, u32)>,
    native: bool,
    previous_capture: u64,
    capture: LatencySamples,
    queue: LatencySamples,
    age: LatencySamples,
    prepare: LatencySamples,
    codec: LatencySamples,
    encode: LatencySamples,
    capture_encode: LatencySamples,
    pub send: LatencySamples,
    pub viewport_bound: Option<(u32, u32)>,
    pub policy_bound: Option<(u32, u32)>,
}

fn sequence(frames: &desktop::Frames) -> u64 {
    frames.borrow().as_ref().map_or(0, |f| f.capture_sequence)
}
impl Metrics {
    pub fn enter(&mut self, key: StreamKey, frames: &desktop::Frames) -> bool {
        if self.key == Some(key) {
            return false;
        }
        *self = Self {
            key: Some(key),
            since: Some(Instant::now()),
            previous_capture: sequence(frames),
            ..Default::default()
        };
        true
    }
    pub fn captured(&mut self, frame: &backend::Frame, started: Instant) {
        self.interval.source += 1;
        if let Some(elapsed) = frame.capture_duration {
            self.capture.record(elapsed);
        }
        self.queue
            .record(started.saturating_duration_since(frame.published_at));
        self.age
            .record(started.saturating_duration_since(frame.captured_at));
    }
    /// Stop this clock before codec metadata, packet framing and socket writes.
    /// An encoder may skip an input under rate control without producing bytes.
    pub fn encoded(
        &mut self,
        picture: &frame::Picture,
        codec_start: Instant,
        bytes: usize,
        key: bool,
        native: bool,
    ) {
        // Keep the original end-to-end processing counter. The codec call
        // includes queueing, driver waits and any conversion done there.
        let end = Instant::now();
        self.prepare
            .record(codec_start.duration_since(picture.timing.started));
        self.codec.record(end.duration_since(codec_start));
        self.encode
            .record(end.duration_since(picture.timing.started));
        if bytes == 0 {
            self.interval.skipped += 1;
            return;
        }
        if !picture.timing.refinement && !picture.refresh {
            self.capture_encode
                .record(picture.timing.captured.elapsed());
        }
        self.source_size = Some(picture.source);
        self.encoded_size = Some(picture.size);
        self.native = native;
        self.interval.encoded += 1;
        self.interval.native += u64::from(native);
        self.interval.scaled += u64::from(picture.source != picture.size);
        self.interval.keyframes += u64::from(key);
        self.interval.bytes += bytes as u64;
    }

    /// Acceptance by the bounded RTC queue or a successful WS binary write.
    /// Neither is an acknowledgement of presentation at the receiver.
    pub fn submitted(&mut self) {
        self.interval.submitted += 1;
    }
}

impl Media<'_> {
    pub fn metrics(&mut self, id: u64, value: &serde_json::Value) -> Message {
        if let Some(hz @ 1..=1_000) = value["refresh_hz"].as_u64() {
            self.flow.send_modify(|flow| flow.set_viewer_hz(hz as u32));
        }
        let flow = self.flow.borrow();
        let live = self.live();
        let socket_video = self.socket_video();
        let budget = self.live_link().map(|link| link.budget);
        let estimate = self.live_link().map(|link| link.estimate);
        let pipe = &self.pipeline;
        let nominal_fps = pipe.codec_clock(
            self.nominal_fps(),
            pipe.encoder.as_ref().map_or((0, 0), |e| e.dimensions()),
            self.live_link().is_some_and(|link| link.hevc),
        );
        let codec_clock = pipe
            .selected
            .map_or(nominal_fps, |backend| backend.codec_clock(nominal_fps));
        let receive_level = self.live_link().map(|link| link.receive_level);
        let metrics = &mut self.metrics;
        let elapsed = metrics
            .since
            .replace(Instant::now())
            .map_or(0., |t| t.elapsed().as_secs_f64())
            .max(0.001);
        let capture = sequence(&self.frames);
        let captured = capture
            .checked_sub(metrics.previous_capture)
            .unwrap_or(capture);
        metrics.previous_capture = capture;
        let interval = std::mem::take(&mut metrics.interval);
        let fps = |count: u64| count as f64 / elapsed;
        let processing = json!({
            "viewport_bound": metrics.viewport_bound,
            "receive_level": receive_level,
            "policy_bound": metrics.policy_bound,
            "prepare": metrics.prepare.summary(),
            "codec_call": metrics.codec.summary(),
            "codec_clock_hz":codec_clock, "viewer_hz":flow.viewer_hz(),
            "pacing": if live { "rtc_writable" } else { "socket_credit" },
        });
        text(
            json!({"type":"pong","id":id,"windows_input_restricted": self.state.backend.windows_input_restricted(),"video_metrics":{
                "scene":self.detail.activity.scene.label(),
                "fps_limit":self.profile.map(|p| p.fps),
                "target_bps":self.profile.map(|p| p.bitrate_bps),
                "sample_ms":elapsed*1000.,
                "capture_fps":(elapsed>=0.25&&capture>0).then_some(fps(captured)),
                "capture":metrics.capture.summary(),"queue":metrics.queue.summary(),
                "source_fps":fps(interval.source),"encode_fps":fps(interval.encoded),
                "native_buffer_fps":fps(interval.native),"scaled_fps":fps(interval.scaled),
                "source_size":metrics.source_size,"encoded_size":metrics.encoded_size,
                "processing":processing,
                "encoder_edge_limit":self.encode_load.limit(),
                "submitted_fps":fps(interval.submitted),"encoded_bytes":interval.bytes,
                "skipped_frames":interval.skipped,"keyframes":interval.keyframes,
                "hardware":(pipe.socket_h264||live)&&pipe.selected.is_some_and(|b|b.is_hardware()),
                "budget":budget,"link_estimate":estimate,
                "ack":flow.ack_summary(),"encode":metrics.encode.summary(),"send":metrics.send.summary(),
                "capture_age":metrics.age.summary(),"capture_encode":metrics.capture_encode.summary(),
                "in_flight":flow.in_flight(),"window":flow.window(),"strategy":flow.strategy(),
                "transport":if live {"webrtc"}else if socket_video{"websocket"}else{"pending"},
                "encoder_pipeline":if metrics.native{"native"}else{"compatibility"},
                "qos":flow.qos_summary(),"encoder_backend":pipe.selected.map(EncoderBackend::id).unwrap_or("turbojpeg"),
                "fallback_reason":pipe.fallback_reason,"encoder_rate":pipe.applied_rate,"jpeg_quality":pipe.applied_jpeg_quality
            }}),
        )
    }
}
