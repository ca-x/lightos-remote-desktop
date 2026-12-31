//! Encoder ownership, capability selection and failure history are per
//! controller. A rejected backend stays excluded for this session only.
use super::*;

pub(super) struct Pipeline {
    pub(super) hardware: HardwareEncoders,
    pub capabilities: Arc<[CodecCapability]>,
    pub selection: EncoderSelection,
    failures: Vec<(EncoderBackend, String)>,
    pub selected: Option<EncoderBackend>,
    pub fallback_reason: Option<String>,
    pub socket_h264: bool,
    pub request_id: Option<u64>,
    pub encoder: Option<Box<dyn VideoEncoder>>,
    pub scaler: Option<RgbaScaler>,
    pub codec: Option<String>,
    pub applied_rate: Option<EncoderRate>,
    pub applied_jpeg_quality: Option<u8>,
    // A small hardware probe can succeed even when the driver rejects
    // the negotiated H.264 macroblock rate on the first real picture.
    avc_retry: Option<((u32, u32), u32)>,
}

impl Pipeline {
    pub fn new(capabilities: Vec<CodecCapability>) -> Self {
        Self {
            hardware: HardwareEncoders::discover(),
            capabilities: capabilities.into(),
            selection: EncoderSelection::default(),
            failures: Vec::new(),
            selected: None,
            fallback_reason: None,
            socket_h264: false,
            request_id: None,
            encoder: None,
            scaler: None,
            codec: None,
            applied_rate: None,
            applied_jpeg_quality: None,
            avc_retry: None,
        }
    }

    pub fn clear_failures(&mut self) {
        self.avc_retry = None;
        let preference = self.selection.preference;
        self.selection = EncoderSelection::default();
        self.selection.preference = preference;
        self.failures.clear();
        self.fallback_reason = None;
    }

    pub fn clear_rates(&mut self) {
        self.applied_rate = None;
        self.applied_jpeg_quality = None;
    }
    pub fn reset_delivery(&mut self) {
        self.scaler = None;
        self.codec = None;
        self.clear_rates();
    }

    pub fn request_keyframe(&mut self) {
        if self
            .encoder
            .as_mut()
            .is_some_and(|current| !current.request_keyframe())
        {
            self.encoder.take();
        }
    }
    pub fn handoff(&mut self, backend: EncoderBackend, hevc: bool, can_reuse: bool) {
        // Reopening the same VA display on another worker can race its
        // teardown. Reuse only an identical stream with a fresh keyframe.
        let reuse = can_reuse
            && self.socket_h264
            && !hevc
            && backend == EncoderBackend::Vaapi
            && self.selected == Some(backend)
            && self
                .encoder
                .as_mut()
                .is_some_and(|current| current.request_keyframe());
        if !reuse {
            self.encoder.take();
        }
        self.selected = Some(backend);
    }

    /// Driver metadata only. No clock value participates in live admission.
    pub fn codec_clock(&self, configured: u32, size: (u32, u32), hevc: bool) -> u32 {
        if !hevc
            && self.selected == Some(EncoderBackend::Vaapi)
            && let Some((failed_size, fps)) = self.avc_retry
            && failed_size == size
        {
            configured.min(fps)
        } else {
            configured
        }
    }

    /// Retry a rejected high-rate AVC session at level 5.2 without
    /// changing the source, the viewer's preference or other sessions.
    /// Never restrict hardware that accepted the original configuration.
    pub fn retry_avc(&mut self, size: (u32, u32), fps: u32, hevc: bool) -> Option<u32> {
        if hevc || self.selected != Some(EncoderBackend::Vaapi) {
            return None;
        }
        let blocks = size.0.div_ceil(16) * size.1.div_ceil(16);
        let compatible = 2_073_600_u32.checked_div(blocks)?;
        if blocks > 36_864 || compatible >= fps {
            return None;
        }
        self.encoder.take();
        self.codec = None;
        self.clear_rates();
        self.avc_retry = Some((size, compatible));
        Some(compatible)
    }

    fn choose(&self) -> Option<EncoderBackend> {
        self.selection.h264(&self.capabilities)
    }
    fn dynamic_rate(&self) -> bool {
        self.selected.is_some_and(|backend| {
            self.capabilities
                .iter()
                .any(|cap| cap.backend == backend.id() && cap.available && cap.dynamic_bitrate)
        })
    }
    pub fn preference_from(&mut self, value: &serde_json::Value) {
        if let Some(pref) = value
            .get("backend")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
        {
            self.selection.preference = pref;
        }
    }

    pub fn update_capabilities(
        &mut self,
        capabilities: Arc<[CodecCapability]>,
        live: bool,
        flow: &watch::Sender<FrameScheduler>,
    ) {
        // A frame can observe a finished probe before its watch notification.
        // Apply that generation once, without waking pacing on every frame.
        if Arc::ptr_eq(&self.capabilities, &capabilities) {
            return;
        }
        self.capabilities = capabilities;
        if !live && self.socket_h264 {
            self.restore_socket_backend(flow);
        }
    }

    pub fn restore_socket_backend(&mut self, flow: &watch::Sender<FrameScheduler>) {
        if !self.socket_h264 {
            self.selected = None;
            return;
        }
        let next = self.choose();
        if next != self.selected {
            self.selected = next;
            self.encoder.take();
            self.codec = None;
            self.clear_rates();
            flow.send_modify(FrameScheduler::reset);
        }
        let scalable = self.dynamic_rate();
        flow.send_modify(|flow| flow.set_quality_scalable(scalable));
        if self
            .selection
            .preference
            .requested_backend()
            .is_some_and(|backend| Some(backend) == self.selected)
        {
            self.fallback_reason = None;
        }
    }

    pub fn reject(&mut self, reason: String, hevc: bool) {
        if let Some(active) = self.selected.take() {
            self.selection.reject(active, hevc);
            if !hevc {
                self.failures.push((active, reason.clone()));
            }
        }
        self.fallback_reason = Some(reason);
    }
    fn set_socket_backend(
        &mut self,
        backend: Option<EncoderBackend>,
        flow: &watch::Sender<FrameScheduler>,
        quality: u8,
    ) {
        self.selected = backend;
        self.socket_h264 = backend.is_some();
        self.encoder.take();
        self.codec = None;
        self.clear_rates();
        let scalable = if self.socket_h264 {
            self.dynamic_rate()
        } else {
            quality > 20
        };
        flow.send_modify(|flow| {
            flow.reset();
            flow.set_quality_scalable(scalable);
        });
    }

    pub fn fallback(&mut self, reason: String, flow: &watch::Sender<FrameScheduler>, quality: u8) {
        self.reject(reason, false);
        self.set_socket_backend(self.choose(), flow, quality);
    }

    pub fn configure(
        &mut self,
        value: &serde_json::Value,
        flow: &watch::Sender<FrameScheduler>,
        quality: u8,
    ) {
        self.request_id = value["request_id"]
            .as_u64()
            .filter(|id| (1..=9_007_199_254_740_991).contains(id));
        self.fallback_reason = None;
        self.preference_from(value);
        if let Some(rejected) = value["rejected_backend"].as_str()
            && self.selected.is_some_and(|b| b.id() == rejected)
        {
            let reason = value["decoder_failure"]
                .as_str()
                .map(|s| {
                    format!(
                        "Browser decoder: {}",
                        s.chars().take(240).collect::<String>()
                    )
                })
                .unwrap_or_else(|| format!("Browser rejected {rejected} H264 profile"));
            self.reject(reason, false);
        }
        let next = self.choose();
        if let Some(requested) = self.selection.preference.requested_backend()
            && next != Some(requested)
        {
            let prior = self
                .failures
                .iter()
                .rev()
                .find(|(backend, _)| *backend == requested)
                .map(|(_, reason)| reason.clone());
            let unavailable = || {
                self.capabilities
                    .iter()
                    .find(|cap| cap.backend == requested.id())
                    .and_then(|cap| cap.reason.clone())
            };
            self.fallback_reason =
                Some(prior.or_else(unavailable).unwrap_or_else(|| {
                    format!("{} unavailable for this connection", requested.id())
                }));
        }
        let h264 = value["codec"] == "h264" && flow.borrow().sequenced();
        self.set_socket_backend(next.filter(|_| h264), flow, quality);
    }

    pub fn jpeg_config(&self) -> Message {
        text(
            json!({"type":"video_config","request_id":self.request_id,"codec":"jpeg","backend":"turbojpeg","fallback_reason":self.fallback_reason}),
        )
    }

    pub fn direct(&self, frame: &backend::Frame, video: bool, size: (u32, u32)) -> bool {
        // Linux accepts DMA-BUF and packed RGBA at the original capture
        // size. Windows NVENC can downscale a shared D3D11 texture.
        let direct = video
            && match self.selected {
                Some(EncoderBackend::Nvenc) if cfg!(windows) => true,
                Some(EncoderBackend::Nvenc | EncoderBackend::Vaapi)
                    if cfg!(target_os = "linux") =>
                {
                    true
                }
                Some(EncoderBackend::Nvenc | EncoderBackend::Vaapi) => {
                    size == (frame.width, frame.height)
                }
                _ => false,
            }
            // The Windows NVENC worker opens lazily inside encode(). Let
            // it try the first GPU frame before allocating any RGBA image.
            && self.encoder.as_ref().map_or_else(
                || cfg!(windows) && self.selected == Some(EncoderBackend::Nvenc),
                |encoder| encoder.accepts_native(),
            );
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(demand) = &frame.texture_demand {
            demand.store(
                direct
                    && (!cfg!(target_os = "linux") || self.selected == Some(EncoderBackend::Vaapi)),
                Ordering::Relaxed,
            );
        }
        if cfg!(target_os = "linux") && direct && size != (frame.width, frame.height) {
            return true;
        }
        video
            && frame.has_native_pixels()
            && (self.selected == Some(EncoderBackend::VideoToolbox) || direct)
    }

    fn ensure_encoder(
        &mut self,
        settings: EncoderSettings,
        hevc: bool,
    ) -> anyhow::Result<&mut Box<dyn VideoEncoder>> {
        if self
            .encoder
            .as_ref()
            .is_none_or(|encoder| encoder.dimensions() != (settings.width, settings.height))
        {
            let backend = self
                .selected
                .ok_or_else(|| anyhow::anyhow!("no validated H264 backend"))?;
            self.encoder = Some(if backend.is_hardware() {
                self.hardware.create_format(backend, settings, hevc)?
            } else {
                SoftwareEncoders.h264(backend, settings)?
            });
            self.codec = None;
        }
        self.encoder
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("encoder missing"))
    }

    pub async fn encode(
        &mut self,
        pixels: &frame::Pixels,
        settings: EncoderSettings,
        rate: EncoderRate,
        live: bool,
        hevc: bool,
    ) -> anyhow::Result<(EncodedFrame, bool)> {
        let adjustable = live || self.dynamic_rate();
        #[cfg(target_os = "linux")]
        let software = self.selected == Some(EncoderBackend::X264);
        #[cfg(target_os = "linux")]
        let software_resize =
            software && (settings.width, settings.height) != (pixels.raw.width, pixels.raw.height);
        let encoder = self.ensure_encoder(settings, hevc)?;
        if adjustable {
            encoder.set_rate(rate)?;
        }
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        let encoded = if pixels.native && encoder.accepts_native() {
            if let Some(surface) = pixels.raw.native.clone() {
                encoder.encode_native(surface).await?
            } else {
                #[cfg(target_os = "linux")]
                {
                    encoder
                        .encode_source(pixels.rgba()?, (pixels.raw.width, pixels.raw.height))
                        .await?
                }
                #[cfg(not(target_os = "linux"))]
                {
                    anyhow::bail!("missing native surface")
                }
            }
        } else {
            #[cfg(target_os = "linux")]
            if software && let Some(shm) = pixels.raw.shm.clone() {
                encoder
                    .encode_shm(shm, (pixels.raw.width, pixels.raw.height))
                    .await?
            } else if software_resize {
                encoder
                    .encode_source(pixels.rgba()?, (pixels.raw.width, pixels.raw.height))
                    .await?
            } else {
                encoder.encode(pixels.rgba()?).await?
            }
            #[cfg(not(target_os = "linux"))]
            encoder.encode(pixels.rgba()?).await?
        };
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        let encoded = encoder.encode(pixels.rgba()?).await?;
        // A failed import may have retried the same picture as RGBA.
        let native = pixels.native && encoder.accepts_native() && !encoded.data.is_empty();
        self.applied_rate = adjustable.then_some(rate);
        self.applied_jpeg_quality = None;
        Ok((encoded, native))
    }
}
