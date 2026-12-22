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
}

#[derive(Default)]
pub(super) struct Metrics {
    key: Option<StreamKey>,
    since: Option<Instant>,
    source: u32,
    pub encoded: u32,
    pub native: u32,
    previous_capture: u64,
    capture: LatencySamples,
    queue: LatencySamples,
    age: LatencySamples,
    pub encode: LatencySamples,
    capture_encode: LatencySamples,
    pub send: LatencySamples,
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
        self.source = self.source.saturating_add(1);
        if let Some(elapsed) = frame.capture_duration {
            self.capture.record(elapsed);
        }
        self.queue
            .record(started.saturating_duration_since(frame.published_at));
        self.age
            .record(started.saturating_duration_since(frame.captured_at));
    }
    pub fn completed(&mut self, timing: &rtc::FrameTiming) {
        self.encode.record(timing.started.elapsed());
        if !timing.refinement {
            self.capture_encode.record(timing.captured.elapsed());
        }
    }
}

impl Media<'_> {
    pub fn metrics(&mut self, id: u64, value: &serde_json::Value) -> Message {
        if let Some(hz @ (60 | 90 | 120)) = value["refresh_hz"].as_u64() {
            self.flow.send_modify(|flow| flow.set_viewer_hz(hz as u32));
        }
        let flow = self.flow.borrow();
        let live = self.live();
        let socket_video = self.socket_video();
        let budget = self.live_link().map(|link| link.budget);
        let pipe = &self.pipeline;
        let max_fps = pipe.fps(self.state.config.fps);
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
        let message = text(json!({"type":"pong","id":id,"video_metrics":{
            "scene":self.detail.activity.scene.label(),
            "fps_limit":flow.strategy().fps_limit(flow.viewer_hz().min(max_fps)),
            "sample_ms":elapsed*1000.,
            "capture_fps":(elapsed>=0.25&&capture>0).then(||captured as f64/elapsed),
            "capture":metrics.capture.summary(),"queue":metrics.queue.summary(),
            "source_fps":f64::from(metrics.source)/elapsed,"encode_fps":f64::from(metrics.encoded)/elapsed,
            "native_buffer_fps":f64::from(metrics.native)/elapsed,
            "hardware":(pipe.socket_h264||live)&&pipe.selected.is_some_and(|b|b.is_hardware()),
            "budget":budget,
            "ack":flow.ack_summary(),"encode":metrics.encode.summary(),"send":metrics.send.summary(),
            "capture_age":metrics.age.summary(),"capture_encode":metrics.capture_encode.summary(),
            "in_flight":flow.in_flight(),"window":flow.window(),"strategy":flow.strategy(),
            "transport":if live {"webrtc"}else if socket_video{"websocket"}else{"pending"},
            "encoder_pipeline":if pipe.selected.is_some_and(|b|b.is_hardware())
                ||pipe.encoder.as_ref().is_some_and(|encoder|encoder.accepts_native()){
                "native"
            }else{"compatibility"},
            "qos":flow.qos_summary(),"encoder_backend":pipe.selected.map(EncoderBackend::id).unwrap_or("turbojpeg"),
            "fallback_reason":pipe.fallback_reason,"encoder_rate":pipe.applied_rate,"jpeg_quality":pipe.applied_jpeg_quality
        }}));
        metrics.source = 0;
        metrics.native = 0;
        metrics.encoded = 0;
        message
    }
}
