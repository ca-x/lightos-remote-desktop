//! Transport owned by one authenticated desktop socket. Capture, encoding,
//! control and the WebSocket fallback stay in the host.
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
    Key(Option<u32>),
    Rate(u64),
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

pub(super) struct FrameTiming {
    pub captured: Instant,
    pub started: Instant,
    pub refinement: bool,
}

pub(super) struct Link {
    pub id: u64,
    pub live: bool,
    pub hevc: bool,
    pub refresh: bool,
    last_repair: Option<Instant>,
    pub presented: Option<u32>,
    pub writable: bool,
    pub deadline: Instant,
    pub budget: u64,
    cadence: f64,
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
// Only cache probes for this process. A failed real encode still excludes
// that backend immediately on the current connection.
async fn hevc_supported(native: &HardwareEncoders, backend: EncoderBackend) -> bool {
    type Probes = tokio::sync::Mutex<Vec<(EncoderBackend, Instant, bool)>>;
    static CACHE: Probes = tokio::sync::Mutex::const_new(Vec::new());
    let mut cache = CACHE.lock().await;
    cache.retain(|(_, at, ok)| at.elapsed() < Duration::from_secs(if *ok { 60 } else { 8 }));
    if let Some((_, _, ok)) = cache.iter().find(|(b, _, _)| *b == backend) {
        return *ok;
    }
    let ok = native.probe_format(backend, true).await.is_ok();
    cache.push((backend, Instant::now(), ok));
    ok
}
impl Link {
    pub fn open(
        id: u64,
        offer: String,
        avc_only: bool,
        preference: BackendPreference,
        excluded: Vec<EncoderBackend>,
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
            if let Err(error) = session.run(offer, avc_only, preference, &excluded).await {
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
            budget: 4_000_000,
            cadence: 0.,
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
        self.recent_bits = None;
        self.refresh = true;
    }

    pub fn audio(&self, enabled: bool) {
        self.audio.send_replace(enabled);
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
                    && ((backend == EncoderBackend::Nvenc && cap >= 30)
                        || (backend == EncoderBackend::VideoToolbox && cap > 60)) =>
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
        EncoderRate {
            fps: cap,
            bitrate_bps: bitrate_bps.min(80_000_000),
        }
    }
    pub fn submit(
        &mut self,
        timing: FrameTiming,
        data: Vec<u8>,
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
        // Keep the encoder clock stable. Only pace admission of raw frames.
        // The writable grant is still the authoritative RTP backpressure.
        let weight = match strategy {
            SchedulingStrategy::QualityFirst => 0.080,
            SchedulingStrategy::RefreshFirst => 0.010,
            SchedulingStrategy::DataSaver => 0.025,
            SchedulingStrategy::Smooth => 0.018,
            SchedulingStrategy::LowLatency => 0.027,
            SchedulingStrategy::Auto => scene.bits_per_pixel(),
        };
        let pixels = f64::from(size.0) * f64::from(size.1);
        let nominal = (pixels * weight * if self.hevc { 0.74 } else { 1. }).max(15_000.);
        // A scrolling region can compress to much less than a full screen.
        // Ease the pixel-based admission limit only on sustained motion.
        // Never raise the encoder budget or bypass the sender's writable grant.
        let mut bits = nominal;
        if matches!(
            strategy,
            SchedulingStrategy::Auto | SchedulingStrategy::RefreshFirst
        ) && matches!(scene, scene::Scene::Motion | scene::Scene::Scroll)
            && !self.refresh
            && !data.is_empty()
            && at.saturating_duration_since(self.deadline) < Duration::from_millis(100)
        {
            let previous = self
                .recent_bits
                .filter(|(s, kind, _)| *s == size && *kind == scene)
                .map_or(nominal, |(_, _, estimate)| estimate);
            // Reserve room for headers and variation between frames. Fall
            // back to the conservative estimate faster than we ease it.
            let sample = (data.len() as f64 * 8.0 * 1.15).clamp(15_000., nominal);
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
        self.cost_ms = self.cost_ms * 0.85 + at.elapsed().as_secs_f64() * 150.;
        let ceiling = f64::from(fps.max(1));
        let target = network
            .min(950. / self.cost_ms.max(1.))
            .max(6.)
            .min(ceiling);
        if self.cadence == 0. || target < self.cadence * 0.65 {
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
        // Keep a stable cadence despite timer rounding. Never accumulate
        // missed deadlines during idle periods, stalls or encoder pressure.
        let drift = at.saturating_duration_since(self.deadline);
        let base = if drift < period / 4 {
            self.deadline.min(at)
        } else {
            at
        };
        self.deadline = base + period;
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
        preference: BackendPreference,
        excluded: &[EncoderBackend],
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
        let capabilities = cache.snapshot();
        let preferred = choose_h264_backend(preference, &capabilities, excluded);
        // VA-API emits Main (CABAC). Only send it to peers advertising Main.
        // Keep Baseline as a separate path for older receivers.
        let main = preferred.filter(|&b| b == EncoderBackend::Vaapi);
        if main.is_some() {
            paths.push(VideoPath {
                codec: Codec::H264Main,
                encoder: Encoder::Hardware,
                decoder: Decoder::Unknown,
            });
        }
        let mut baseline_exclusions = excluded.to_vec();
        baseline_exclusions.push(EncoderBackend::Vaapi);
        let avc = choose_h264_backend(preference, &capabilities, &baseline_exclusions);
        if let Some(backend) = avc {
            paths.push(VideoPath {
                codec: Codec::H264,
                encoder: if backend.is_hardware() {
                    Encoder::Hardware
                } else {
                    Encoder::Software
                },
                decoder: Decoder::Unknown,
            });
        }
        let mut hevc = None;
        if !avc_only && offer.to_ascii_lowercase().contains("h265/90000") {
            let native = HardwareEncoders::discover();
            let mut candidates = EncoderBackend::HARDWARE;
            candidates.sort_by_key(|&backend| Some(backend) != preference.requested_backend());
            for backend in candidates {
                if !backend.supported_platform()
                    || excluded.contains(&backend)
                    || backend == EncoderBackend::Amf && cfg!(target_os = "linux")
                {
                    continue;
                }
                if hevc_supported(&native, backend).await {
                    hevc = Some(backend);
                    paths.push(VideoPath {
                        codec: Codec::H265,
                        encoder: Encoder::Hardware,
                        decoder: Decoder::Unknown,
                    });
                    break;
                }
            }
        }
        let mut config = RtcConfig::new(SocketAddr::from((ip, port)), paths);
        config.connect_timeout = Duration::from_secs(5);
        config.initial_bps = 4_000_000;
        config.desired_bps = 24_000_000;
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
            Codec::H264Main => main,
            Codec::H264 => avc,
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
                        let idle = matches!(kind, lzc_rtc::KeyframeRequest::Pli)
                            && last_video
                                .is_some_and(|at| at.elapsed() >= Duration::from_millis(1500));
                        self.event(Event::Key(if idle {
                            rtc.last_video_timestamp()
                        } else {
                            None
                        }))
                        .await?;
                    }
                    Output::BandwidthEstimate(bps) => self.event(Event::Rate(bps)).await?,
                    Output::Stats(s) => {
                        #[cfg(windows)]
                        video_timer.release_if_idle();
                        self.signal(
                            json!({"type":"rtc_stats","rtt_ms":s.rtt.map(|d|d.as_millis()),
                        "loss":s.loss_fraction,"bps":s.send_bps,"packets":s.video_packets,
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
            let writable = connected && rtc.video_ready(Instant::now());
            if writable && !granted {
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
                    rtc.receive(Instant::now(),peer,&buf[..len])?;
                }
                _=tokio::time::sleep_until(next.into())=>rtc.handle_timeout(Instant::now())?,
                next=self.frames.recv(),if writable=>{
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
                        Ok(())=>{last_video=Some(at);},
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
                        let sampled = audio.as_ref().and_then(|a|a.captured_at()).unwrap_or(now).clamp(start,now);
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
