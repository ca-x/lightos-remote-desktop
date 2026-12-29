//! Transport owned by one authenticated desktop socket. Capture, encoding,
//! control and the WebSocket fallback stay in the host.
mod feedback;
use super::media::FrameTiming;
use super::*;
use anyhow::{Context, Result, bail, ensure};
use lzc_rtc::{
    Config as RtcConfig, Decoder, Encoder, Error, Output, Session, VideoCodec as Codec, VideoPath,
};
use std::net::{Ipv4Addr, SocketAddr};
use tokio::net::UdpSocket;

pub(super) enum Event {
    Signal(serde_json::Value),
    Ready(EncoderBackend, bool),
    Writable,
    #[cfg(windows)]
    ResizeReady,
    Key(Option<u32>),
    Resumed,
    Rate(u64, u64),
    Stop,
}
#[derive(Clone)]
pub(super) struct Events {
    pub media: mpsc::Sender<(u64, Event)>,
    pub input: input_channel::Sender,
}

pub(super) const RECOVERY_MS: u32 = 220;

/// Reserve room for audio/control and transport headers before admitting video.
pub(super) fn video_budget(bps: u64) -> u64 {
    bps.saturating_sub(96_000).saturating_mul(9) / 10
}

const QUALITY_BITS_PER_PIXEL: f64 = 0.080;
const MIN_PACED_FPS: f64 = 6.;
const MIN_PICTURE_BITS: f64 = 15_000.;

pub(super) struct Link {
    pub id: u64,
    pub live: bool,
    pub hevc: bool,
    pub refresh: bool,
    last_repair: Option<Instant>,
    pub presented: Option<u32>,
    pub writable: bool,
    pub deadline: Instant,
    pub estimate: u64,
    pub budget: u64,
    cadence: f64,
    following_capture: bool,
    cost_ms: f64,
    recent_bits: Option<((u32, u32), scene::Scene, f64)>,
    pub metadata: Option<(u32, u32, bool)>,
    video: mpsc::Sender<(Instant, Vec<u8>)>,
    audio: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Link {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Link {
    pub fn open(
        id: u64,
        offer: String,
        avc_only: bool,
        selection: EncoderSelection,
        state: &AppState,
        events: Events,
    ) -> Self {
        let (video, frames) = mpsc::channel(1);
        let (audio, enabled) = watch::channel(false);
        let state = state.clone();
        let task = tokio::spawn(async move {
            let session = Transport {
                id,
                events: events.clone(),
                epoch: state.backend.privacy_epoch(),
                state,
                frames,
                enabled,
            };
            if let Err(error) = session.run(offer, avc_only, selection).await {
                tracing::info!(%error,"WebRTC media stopped");
            }
            let _ = events.media.send((id, Event::Stop)).await;
        });
        Self {
            id,
            live: false,
            hevc: false,
            refresh: true,
            last_repair: None,
            presented: None,
            writable: false,
            deadline: Instant::now(),
            budget: feedback::INITIAL_BPS,
            estimate: feedback::INITIAL_BPS,
            cadence: 0.,
            following_capture: false,
            cost_ms: 0.,
            recent_bits: None,
            metadata: None,
            video,
            audio,
            task,
        }
    }
    // Receiver stats are a backup for a late PLI, never an unlimited IDR
    // trigger. A genuine RTCP request always has priority over this hint.
    pub fn request_repair(&mut self, from_rtcp: bool) -> bool {
        if !self.live
            || (!from_rtcp
                && (self.refresh
                    || self
                        .last_repair
                        .is_some_and(|t| t.elapsed() < Duration::from_millis(950))))
        {
            return false;
        }
        self.last_repair = Some(Instant::now());
        self.refresh = true;
        true
    }
    pub fn repair_pending(&self) -> bool {
        self.refresh && self.last_repair.is_some()
    }
    pub fn strategy_changed(&mut self) {
        self.deadline = Instant::now();
        self.cadence = 0.;
        self.following_capture = false;
        self.recent_bits = None;
        self.refresh = true;
    }

    pub fn audio(&self, enabled: bool) {
        self.audio.send_replace(enabled);
    }

    fn estimated_bits(&self, (width, height): (u32, u32), weight: f64) -> f64 {
        let pixels = f64::from(width) * f64::from(height);
        (pixels * weight * if self.hevc { 0.74 } else { 1. }).max(MIN_PICTURE_BITS)
    }

    pub fn rate(
        &self,
        width: u32,
        height: u32,
        cap: u32,
        refinement: Option<(EncoderBackend, u32)>,
        strategy: SchedulingStrategy,
    ) -> EncoderRate {
        let base = strategy.bitrate(media_codec::default_bitrate_for_fps(width, height, cap));
        let budget = video_budget(self.budget).clamp(96_000, 80_000_000) as u32;
        // Only scheduled refinements can spend the preceding idle
        // interval on detail. The hardware codec clock stays fixed.
        // Keep the live frame budget and RTP pacer independent of this hint.
        let bitrate_bps = match refinement {
            Some((EncoderBackend::Vaapi, _)) if cap >= 30 && budget >= 1_000_000 => {
                base.min(budget * 2)
            }
            Some((backend, idle_ms))
                if budget >= 250_000
                    && cap >= 30
                    && matches!(
                        backend,
                        EncoderBackend::Nvenc | EncoderBackend::VideoToolbox
                    ) =>
            {
                let ceiling = if idle_ms == RECOVERY_MS {
                    base * 2
                } else {
                    base
                };
                ceiling.min(budget.saturating_mul(cap * idle_ms / 1000))
            }
            _ => base.min(budget),
        };
        // The codec clock stays at cap even when admission trades updates
        // for detail. Give a quality-first picture the bits reserved by the
        // pacer, bounded by the link's share at the minimum admission rate.
        // An idle pass must never reduce this live picture budget.
        let bitrate_bps = if strategy == SchedulingStrategy::QualityFirst {
            let bits = self
                .estimated_bits((width, height), QUALITY_BITS_PER_PIXEL)
                .min(f64::from(budget) / MIN_PACED_FPS);
            bitrate_bps.max(base.min((bits * f64::from(cap)) as u32))
        } else {
            bitrate_bps
        };
        EncoderRate {
            fps: cap,
            bitrate_bps: bitrate_bps.min(80_000_000),
        }
    }
    pub fn submit(
        &mut self,
        timing: FrameTiming,
        encoded: media_codec::EncodedFrame,
        fps: u32,
        size: (u32, u32),
        strategy: SchedulingStrategy,
        scene: scene::Scene,
    ) -> Result<(), ()> {
        let FrameTiming {
            captured,
            started: at,
            refinement,
        } = timing;
        let data = encoded.data;
        // Keep the encoder clock stable. Only pace admission of raw frames.
        // The writable grant is still the authoritative RTP backpressure.
        let weight = match strategy {
            SchedulingStrategy::QualityFirst => QUALITY_BITS_PER_PIXEL,
            SchedulingStrategy::RefreshFirst => 0.010,
            SchedulingStrategy::DataSaver => 0.025,
            SchedulingStrategy::Smooth => 0.018,
            SchedulingStrategy::LowLatency => 0.027,
            SchedulingStrategy::Auto => scene.bits_per_pixel(),
        };
        let nominal = self.estimated_bits(size, weight);
        // A scrolling region can compress to much less than a full screen.
        // Ease the pixel-based admission limit only on sustained motion.
        // Never raise the encoder budget or bypass the sender's writable grant.
        let mut bits = nominal;
        if matches!(
            strategy,
            SchedulingStrategy::Auto | SchedulingStrategy::RefreshFirst
        ) && matches!(scene, scene::Scene::Motion | scene::Scene::Scroll)
            && !self.refresh
            && !encoded.key
            && !data.is_empty()
            && at.saturating_duration_since(self.deadline) < Duration::from_millis(100)
        {
            let previous = self
                .recent_bits
                .filter(|(s, kind, _)| *s == size && *kind == scene)
                .map_or(nominal, |(_, _, estimate)| estimate);
            // Reserve room for headers and variation between frames. Fall
            // back to the conservative estimate faster than we ease it.
            let sample = (data.len() as f64 * 8.0 * 1.15).clamp(MIN_PICTURE_BITS, nominal);
            // HEVC scrolls often alternate small updates and larger strips.
            // Let cheaper frames lower the estimate before the next strip.
            let gain = if sample > previous {
                0.5
            } else if self.hevc && scene == scene::Scene::Scroll {
                1. / 3.
            } else {
                0.125
            };
            bits = previous + (sample - previous) * gain;
            self.recent_bits = Some((size, scene, bits));
        } else {
            self.recent_bits = None;
        }
        let available = video_budget(self.budget) as f64;
        let network = available / bits;
        let ceiling = f64::from(fps.max(1));
        // Do not budget every live update as an encoder initialization,
        // keyframe or idle pass. Estimate only steady inter-frame work.
        // The writable grant still paces the actual bytes of every picture.
        if self.refresh
            || encoded.key
            || at.saturating_duration_since(self.deadline) > Duration::from_millis(350)
        {
            self.cost_ms = 0.;
        } else if !refinement && !data.is_empty() {
            let sample = (at.elapsed().as_secs_f64() * 1000.).min(4000. / ceiling);
            self.cost_ms += (sample - self.cost_ms) * 0.15;
        }
        let target = network
            .min(950. / self.cost_ms.max(1.))
            .max(MIN_PACED_FPS)
            .min(ceiling);
        if self.cadence == 0.
            || target < self.cadence * 0.65
            || (target == ceiling && ceiling - self.cadence < 0.5)
        {
            self.cadence = target;
        } else if (self.cadence - target).abs() >= 0.5 {
            self.cadence += (target - self.cadence) * 0.2;
        }
        self.cadence = self.cadence.min(ceiling);
        // An idle refinement re-encodes the same surface. Its actual cost is
        // known and can be much smaller than a new screen update. Charge it
        // for the bytes sent plus headroom, without lowering the estimated
        // cost of the next live picture or exceeding the viewer/encoder cap.
        let mut period = Duration::from_secs_f64(1. / self.cadence);
        if refinement
            && strategy == SchedulingStrategy::Auto
            && !data.is_empty()
            && !self.refresh
            && available > 0.
        {
            let wire_bits = (data.len() as f64 * 1.15 + 128.) * 8.;
            let seconds = (wire_bits / available)
                .max(1. / ceiling)
                .max(self.cost_ms / 950.);
            period = period.min(Duration::from_secs_f64(seconds));
        }
        let mut anchor = stream_scheduler::pacing_anchor(self.deadline, at, period);
        // A gradual bandwidth ramp can reach display rate with the sender
        // still almost one refresh behind capture. Rephase once on reaching
        // the cap. Never borrow another slot on small estimate fluctuations.
        if self.cadence < ceiling * 0.9 || at.saturating_duration_since(self.deadline) > period {
            self.following_capture = false;
        }
        if !self.following_capture
            && !refinement
            && !self.refresh
            && ceiling >= 40.
            && self.cadence == ceiling
        {
            self.following_capture = true;
            anchor = at
                - at.saturating_duration_since(anchor.min(captured))
                    .min(period);
        }
        self.deadline = anchor + period;
        // Skipping a raw frame for rate control preserves the reference chain.
        // Only dropping a completed access unit requires a new keyframe.
        self.refresh = true;
        if !data.is_empty() {
            self.video.try_send((captured, data)).map_err(|_| ())?;
            self.presented = None;
            self.writable = false;
            self.refresh = false;
        }
        Ok(())
    }
}
struct Transport {
    id: u64,
    events: Events,
    state: AppState,
    epoch: u64,
    frames: mpsc::Receiver<(Instant, Vec<u8>)>,
    enabled: watch::Receiver<bool>,
}

/// The UDP peer can recover before TCP signaling catches up. Count pictures
/// accepted since its last authenticated packet, never wall time spent idle.
#[derive(Default)]
struct Feedback {
    first: Option<Instant>,
    last: Option<Instant>,
    pictures: u32,
}

impl Feedback {
    fn sent(&mut self, now: Instant) {
        self.first.get_or_insert(now);
        self.last = Some(now);
        self.pictures = self.pictures.saturating_add(1);
    }

    fn silent(&self, now: Instant) -> bool {
        self.pictures >= 4
            && self
                .first
                .is_some_and(|at| now.saturating_duration_since(at) >= Duration::from_millis(1500))
    }

    fn received(&mut self, now: Instant) -> bool {
        let resumed = self.silent(now);
        *self = Self::default();
        resumed
    }

    fn next_probe(&self, now: Instant) -> Option<Instant> {
        self.last
            .filter(|_| self.silent(now))
            .map(|last| last + Duration::from_millis(250))
            .filter(|deadline| *deadline > now)
    }
}

fn local_ip() -> Ipv4Addr {
    // Route lookup only. No probe or signaling traffic leaves the socket.
    (|| {
        let route = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
        route.connect("192.0.2.1:9").ok()?;
        match route.local_addr().ok()?.ip() {
            std::net::IpAddr::V4(addr) => Some(addr),
            _ => None,
        }
    })()
    .unwrap_or(Ipv4Addr::LOCALHOST)
}
impl Transport {
    async fn event(&self, event: Event) -> Result<()> {
        self.events
            .media
            .send((self.id, event))
            .await
            .map_err(|_| anyhow::anyhow!("controller closed"))
    }
    async fn signal(&self, mut body: serde_json::Value) -> Result<()> {
        body["id"] = self.id.into();
        self.event(Event::Signal(body)).await
    }
    fn current(&self) -> bool {
        frame_privacy_current(self.state.backend.as_ref(), self.epoch)
    }
    async fn run(
        mut self,
        offer: String,
        avc_only: bool,
        selection: EncoderSelection,
    ) -> Result<()> {
        ensure!(self.current(), "desktop paused");
        let socket = UdpSocket::bind("0.0.0.0:0").await?;
        let ip = local_ip();
        let port = socket.local_addr()?.port();
        let mut paths = vec![];
        // Browser power hints do not establish decoder support. With equal
        // decoder evidence lzc-rtc prefers HEVC, subject to SDP profile
        // compatibility and a successful encoder probe on this host.
        // The offer can arrive before the first native probe. Wait off the
        // control task, with a deadline so a wedged driver cannot block input.
        let cache = &self.state.codec_capabilities;
        let mut changed = cache.subscribe();
        if !cache.initialized() {
            let _ = timeout(Duration::from_millis(1800), changed.changed()).await;
        }
        let profiles = cache.avc_profiles(&selection);
        let hevc = if !avc_only && offer.to_ascii_lowercase().contains("h265/90000") {
            cache.hevc_backend(&selection).await
        } else {
            None
        };
        for (codec, backend) in [
            (Codec::H264Main, profiles.main),
            (Codec::H264, profiles.baseline),
            (Codec::H265, hevc),
        ] {
            if let Some(backend) = backend {
                paths.push(VideoPath {
                    codec,
                    encoder: if backend.is_hardware() {
                        Encoder::Hardware
                    } else {
                        Encoder::Software
                    },
                    decoder: Decoder::Unknown,
                });
            }
        }
        let mut config = RtcConfig::new(SocketAddr::from((ip, port)), paths);
        config.connect_timeout = Duration::from_secs(5);
        config.initial_bps = feedback::INITIAL_BPS;
        config.stats_interval = Duration::from_millis(250);
        config.desired_bps = 24_000_000;
        // Stop admitting new pictures after roughly two display intervals.
        // Preserve accepted references and let capture replace only raw frames.
        config.max_queue_delay = Duration::from_micros(
            (2_000_000 / u64::from(self.state.config.fps.max(1))).clamp(16_000, 67_000),
        );
        let start = Instant::now();
        let (mut rtc, mut answer) = Session::accept(config, &offer, start)?;
        let mut last_video: Option<Instant> = None;
        #[cfg(windows)]
        let mut video_timer = crate::platform::windows::VideoTimer::default();
        let mut last_audio: Option<Instant> = None;
        let selected = rtc.negotiated();
        let h265 = selected.video.codec == Codec::H265;
        let backend = match selected.video.codec {
            Codec::H265 => hevc,
            Codec::H264Main => profiles.main,
            Codec::H264 => profiles.baseline,
        }
        .context("encoder unavailable")?;
        if !ip.is_loopback() {
            answer=answer.replace("a=end-of-candidates",&format!("a=candidate:2 1 udp 2113929215 127.0.0.1 {port} typ host\r\na=end-of-candidates"));
        }
        self.signal(
            json!({"type":"rtc_answer","picture_refresh":true,"idle_feedback":true,"sdp":answer,"backend":backend.id(),
            "codec":if h265{"h265"}else{"h264"},"opus":selected.opus_pt.is_some()}),
        )
        .await?;
        let mut buf = vec![0; 65536];
        let mut audio = None;
        let mut opus = [0; 3840];
        let mut samples = 0u64;
        let mut connected = false;
        let mut granted = false;
        let mut feedback = Feedback::default();
        let mut reports = feedback::Reports::new(start);
        let mut resumed = false;
        let mut audio_start: Option<tokio::task::JoinHandle<_>> = None;
        loop {
            ensure!(self.current(), "desktop changed");
            let next = loop {
                match rtc.poll_output()? {
                    Output::Transmit { destination, data } => {
                        ensure!(self.current(), "desktop changed");
                        socket.send_to(&data, destination).await?;
                    }
                    Output::Data { stream, data } => {
                        if connected && self.current() {
                            self.events.input.deliver(self.id, stream, data);
                        }
                    }
                    Output::Timeout(t) => break t,
                    Output::Connected => {
                        connected = true;
                        self.event(Event::Ready(backend, h265)).await?;
                    }
                    Output::KeyframeRequested(kind) => {
                        // Chromium can send periodic PLIs for a completely still
                        // desktop. A FIR or a recent frame always needs repair now.
                        let idle = !resumed
                            && matches!(kind, lzc_rtc::KeyframeRequest::Pli)
                            && last_video
                                .is_some_and(|at| at.elapsed() >= Duration::from_millis(1500));
                        resumed = false;
                        self.event(Event::Key(if idle {
                            rtc.last_video_timestamp()
                        } else {
                            None
                        }))
                        .await?;
                    }
                    Output::BandwidthEstimate(bps) => {
                        if let Some((estimate, budget)) = reports.update(Some(bps), Instant::now())
                        {
                            self.event(Event::Rate(estimate, budget)).await?;
                        }
                    }
                    Output::Stats(s) => {
                        #[cfg(windows)]
                        video_timer.release_if_idle();
                        let now = Instant::now();
                        let check = reports.observe(now, s, rtc.last_video_timestamp());
                        if let Some((estimate, budget)) = reports.update(None, now) {
                            self.event(Event::Rate(estimate, budget)).await?;
                        }
                        if let Some((rtp, idle)) = check {
                            self.signal(json!({"type":"rtc_checkpoint","rtp":rtp,"idle":idle}))
                                .await?;
                        }
                        let Some(bps) = reports.bitrate(now, s.bytes_sent) else {
                            continue;
                        };
                        self.signal(
                            json!({"type":"rtc_stats","rtt_ms":s.rtt.map(|d|d.as_millis()),
                        "loss":s.loss_fraction,"bps":bps,"packets":s.video_packets,
                        "nacks":s.video_nacks,"plis":s.video_plis,"firs":s.video_firs,
                        "retransmits":s.video_retransmits,"opus_packets":samples}),
                        )
                        .await?
                    }
                    Output::Closed(reason) => bail!("RTC closed: {reason:?}"),
                }
            };
            // Grant one frame at a time. While the RTP pacer drains, the
            // capture watch retains just the latest raw frame. Dropping an
            // already encoded reference would require another IDR.
            if resumed {
                self.event(Event::Resumed).await?;
                resumed = false;
            }
            let now = Instant::now();
            let writable = connected && rtc.video_ready(now);
            // During a shared outage, limit *new* permits to four per
            // second. Always accept a picture already granted to the codec.
            let probe = feedback.next_probe(now).filter(|_| !granted);
            let next = probe.map_or(next, |at| at.min(next));
            if writable && !granted && probe.is_none() {
                self.event(Event::Writable).await?;
                granted = true;
            }
            if self.state.backend.audio_paused() {
                audio.take();
                audio_start.take();
            }
            tokio::select! {
                result=socket.recv_from(&mut buf)=>{
                    let (len,peer)=result?;
                    let now = Instant::now();
                    if rtc.receive(now,peer,&buf[..len])? && connected {
                        resumed = feedback.received(now);
                    }
                }
                _=tokio::time::sleep_until(next.into())=>rtc.handle_timeout(Instant::now())?,
                next=self.frames.recv(),if writable && granted=>{
                    granted = false;
                    let Some((captured,data))=next else {break};
                    #[cfg(windows)]
                    // Even a small scroll update often spans multiple paced RTP packets.
                    video_timer.on_frame(data.len() > 1_150);
                    // Use the capture clock for live frames. An initial static
                    // screen or a repeated keyframe needs a fresh timestamp.
                    let now = Instant::now();
                    let at = if captured >= start && captured <= now &&
                        last_video.is_none_or(|prev| captured.saturating_duration_since(prev) >= Duration::from_micros(100)) {
                        captured
                    } else { now };
                    match rtc.write_video(selected.video.codec,at,data) {
                        Ok(())=>{last_video=Some(at);feedback.sent(now);},
                        Err(Error::Backpressure|Error::KeyframeRequired)=>self.event(Event::Key(None)).await?,
                        Err(error)=>return Err(error.into()),
                    }
                }
                update=self.enabled.changed(),if connected=>{
                    update?;
                    let enable=*self.enabled.borrow_and_update();
                    if !enable {audio.take();audio_start.take();}
                    else if selected.opus_pt.is_some() && self.state.config.audio && !self.state.backend.audio_paused() && audio.is_none() && audio_start.is_none(){
                        let factory=self.state.audio.clone();
                        audio_start=Some(tokio::task::spawn_blocking(move||factory.start(AudioFormat::Opus)));
                    }
                }
                result=async{audio_start.as_mut().unwrap().await},if audio_start.is_some()=>{
                    audio_start.take();
                    audio=result.ok().and_then(Result::ok);
                    if audio.is_none(){self.signal(json!({"type":"rtc_audio_failed"})).await?;}
                }
                result=read_audio(&mut audio,&mut opus)=>{
                    if let Ok(len @ 1..=1100)=result && self.current() && !self.state.backend.audio_paused() {
                        // Opus carries 960 samples per packet. Suppress callback
                        // jitter but preserve real gaps after stalls or drops.
                        let now = Instant::now();
                        let sampled = audio.as_ref().and_then(|a|a.captured_at()).unwrap_or(now).max(start);
                        // Windows and Linux packetizers already count samples
                        // before queuing. Clamping to wakeup time adds jitter
                        // back when several packets arrive in one callback.
                        #[cfg(any(windows, target_os="linux"))]
                        let at = last_audio.map_or(sampled, |prev| sampled.max(prev + Duration::from_millis(20)));
                        #[cfg(not(any(windows, target_os="linux")))]
                        let sampled=sampled.min(now);
                        #[cfg(not(any(windows, target_os="linux")))]
                        let at = match last_audio {
                            Some(prev) => {
                                let expected = prev + Duration::from_millis(20);
                                let drift = expected.max(sampled).duration_since(expected.min(sampled));
                                if drift <= Duration::from_millis(6) { expected }
                                else { sampled.max(prev + Duration::from_micros(100)) }
                            }
                            None => sampled,
                        };
                        rtc.write_opus(at,&opus[..len])?;
                        last_audio=Some(at);
                        samples+=1;
                    }else{audio.take();self.signal(json!({"type":"rtc_audio_failed"})).await?;}
                }
            }
        }
        Ok(())
    }
}
