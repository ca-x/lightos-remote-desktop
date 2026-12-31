//! Raw captures are borrowed from a latest-only watch, then held by Arc only
//! while scaling/encoding. An encoded access unit must be submitted intact or
//! invalidate its reference chain. The socket owns its packet until write ends.
//! No raw frame or encoded buffer lives in a timer, metric, or retry queue.
use super::*;

pub(super) struct Pixels {
    pub raw: Arc<backend::Frame>,
    pub native: bool,
    scaled: Option<Arc<[u8]>>,
}
impl Pixels {
    pub fn rgba(&self) -> anyhow::Result<Arc<[u8]>> {
        match &self.scaled {
            Some(rgba) => Ok(rgba.clone()),
            None => self.raw.rgba_pixels(),
        }
    }
}

pub(super) struct Picture {
    pub epoch: u64,
    pub source: (u32, u32),
    pub size: (u32, u32),
    pub cursor_embedded: bool,
    pub timing: FrameTiming,
    pub policy: policy::Policy,
    pub idle_ms: Option<u32>,
    pub refresh: bool,
}

impl Media<'_> {
    fn bootstrap(&mut self) -> FrameResult<bool> {
        // A cold hardware probe may take seconds. Send one privacy-checked
        // JPEG, but wait for validation before opening any video encoder.
        match self.state.codec_capabilities.initialized_snapshot() {
            Some(current) => {
                self.pipeline
                    .update_capabilities(current, self.live(), &self.flow);
                Ok(false)
            }
            None if !self.first_sent && !self.live() => Ok(true),
            None => Err(FrameError::Discard),
        }
    }

    async fn capture(&mut self, writer: &mut Writer) -> FrameResult<Arc<backend::Frame>> {
        let epoch = self.state.backend.privacy_epoch();
        if epoch != self.observed_epoch {
            self.stop_rtc(writer).await?;
            self.invalidate();
            self.observed_epoch = epoch;
        }
        let frame = self.frames.borrow_and_update().clone();
        let Some(frame) = frame else {
            if self.state.backend.is_stopped() {
                return Err(FrameError::Closed);
            }
            let protected = self.state.backend.windows_protected_desktop();
            if !self.capture_paused {
                self.pause(writer, protected).await?;
                self.stop_rtc(writer).await?;
                self.invalidate();
            } else if protected != self.protected_desktop {
                self.pause(writer, protected).await?;
            }
            return Err(FrameError::Discard);
        };
        self.guard(epoch)?;
        let current = self.state.backend.lock_screen_epoch();
        let desktop_epoch = self.desktop_epoch_to_announce(epoch);
        if self.capture_paused || current != self.lock_screen_epoch || desktop_epoch.is_some() {
            self.capture_paused = false;
            self.lock_screen_epoch = current;
            let mut notice = json!({"type":"desktop_state","available":true,
                "lock_screen_epoch":current,"windows_consent":self.state.backend.windows_consent(),
                "audio":self.state.config.audio&&self.state.audio.available()});
            if let Some(epoch) = desktop_epoch {
                notice["desktop_epoch"] = epoch.into();
            }
            write(writer, text(notice)).await?;
            self.guard(epoch)?;
        }
        // Observe resume while ICE is pending without bootstrapping a socket
        // picture or a fallback encoder in WebRTC-only mode.
        if !self.live() && !self.socket_video() {
            return Err(FrameError::Discard);
        }
        Ok(frame)
    }

    fn dimensions(&mut self, source: (u32, u32), video: bool, budget: Option<u64>) -> (u32, u32) {
        let flow = self.flow.borrow();
        let limit = if flow.sequenced() {
            let viewport = self.bounds.for_frame(source);
            // The explicit tiers control bitrate. A low startup bandwidth
            // estimate must not downscale a phone's native-size request.
            let requested = if self.profile.is_some() {
                viewport
            } else {
                self.link_scale.bounds(
                    self.strategy,
                    source,
                    viewport,
                    budget,
                    flow.viewer_hz().min(self.nominal_fps()),
                )
            };
            self.metrics.viewport_bound = viewport;
            self.metrics.policy_bound = requested;
            self.encode_load.bounds(source, requested)
        } else {
            self.metrics.viewport_bound = None;
            self.metrics.policy_bound = None;
            None
        };
        // Fit once to the video worker's 4K limits, even in quality mode.
        let limit = if video && source.0 >= 320 && source.1 >= 200 {
            let (w, h) = limit.unwrap_or(source);
            Some((
                w.min(source.0).min(3840) & !1,
                h.min(source.1).min(2160) & !1,
            ))
        } else {
            limit
        };
        let size = fit_dimensions(source, limit);
        if let Some(link) = self.live_link().filter(|link| !link.hevc) {
            return policy::avc_picture(size, self.nominal_fps(), link.receive_level);
        }
        size
    }

    fn plan(&mut self, frame: &backend::Frame, changed: bool, refresh: bool) -> Picture {
        let source = (frame.width, frame.height);
        let live = self.live();
        let video = self.pipeline.socket_h264 || live;
        let budget = self.live_link().map(|link| link.budget);
        if !changed && !refresh && self.detail.restore_due() {
            // Drop only the encoder ceiling. Receiver, link and viewport
            // limits still apply to this last, full-detail picture.
            self.encode_load = Default::default();
        }
        let size = self.dimensions(source, video, budget);
        #[cfg(windows)]
        let size = self.staged_size(frame, size, changed && !refresh);
        if !live {
            self.flow.send_modify(|flow| flow.begin_frame(size));
        }
        let policy = policy::Policy {
            strategy: self.strategy,
            backend: self.pipeline.selected,
            budget,
            fps: self.pipeline.codec_clock(
                self.nominal_fps(),
                size,
                self.live_link().is_some_and(|link| link.hevc),
            ),
            target: self.flow.borrow().target(),
        };
        let started = Instant::now();
        // Retain the fractional cadence across timer jitter. When capture or
        // the writer stalls, resume from now without a burst of stale frames.
        self.next_picture = self.profile.map(|profile| {
            let step = profile.interval();
            let slot = self.next_picture.unwrap_or(started);
            if started.saturating_duration_since(slot) >= step {
                started + step
            } else {
                slot + step
            }
        });
        let refinement = !changed && !refresh;
        let idle_ms = if refinement {
            self.detail.idle_ms()
        } else {
            None
        };
        if self.detail.needs_sample(changed) {
            self.metrics.captured(frame, started);
            self.detail.sample(frame, started, &policy, video);
        } else if refinement {
            self.detail.advance(started, &policy);
        }
        if !live {
            self.flow.send_modify(|flow| flow.frame_started(started));
        }
        Picture {
            epoch: self.observed_epoch,
            source,
            size,
            cursor_embedded: frame.cursor_embedded,
            timing: FrameTiming {
                captured: frame.captured_at,
                started,
                refinement,
            },
            policy,
            idle_ms,
            refresh,
        }
    }

    async fn pixels(
        &mut self,
        raw: Arc<backend::Frame>,
        picture: &Picture,
        video: bool,
    ) -> FrameResult<Pixels> {
        let native = self.pipeline.direct(&raw, video, picture.size);
        // System x264 consumes full-size RGBA and converts directly into
        // its final I420 planes. Do not run an extra RGBA scaler first.
        let fused = cfg!(target_os = "linux")
            && video
            && self.pipeline.selected == Some(EncoderBackend::X264);
        let scaled = if !native && !fused && picture.size != picture.source {
            let mut scaler = self.pipeline.scaler.take().unwrap_or_default();
            let frame = raw.clone();
            let (source, size) = (picture.source, picture.size);
            let result = tokio::task::spawn_blocking(move || {
                let rgba = frame.rgba_pixels()?;
                let pixels = scaler.resize(rgba, source, size)?;
                anyhow::Ok((scaler, pixels))
            })
            .await;
            self.guard(picture.epoch)?;
            match result {
                Ok(Ok((scaler, pixels))) => {
                    self.pipeline.scaler = Some(scaler);
                    Some(pixels)
                }
                Ok(Err(error)) => {
                    tracing::warn!(%error,"video scaling failed");
                    return Err(FrameError::Closed);
                }
                Err(error) => {
                    tracing::warn!(%error,"video scaling worker failed");
                    return Err(FrameError::Closed);
                }
            }
        } else {
            self.pipeline.scaler = None;
            None
        };
        Ok(Pixels {
            raw,
            native,
            scaled,
        })
    }

    async fn encode(&mut self, pixels: &Pixels, picture: &Picture) -> anyhow::Result<EncodedFrame> {
        let (width, height) = picture.size;
        let policy = &picture.policy;
        let settings = EncoderSettings {
            width,
            height,
            fps: policy.fps,
            quality: self.state.config.quality,
        };
        let (rate, hevc) = match self.live_link() {
            Some(link) => (
                link.rate(
                    width,
                    height,
                    policy.fps,
                    policy.backend.zip(picture.idle_ms),
                    policy.strategy,
                ),
                link.hevc,
            ),
            None => (
                policy.socket_rate(picture.size, picture.timing.refinement),
                false,
            ),
        };
        let rate = if let Some(profile) = self.profile {
            // Set a real encoder target on both transports. Queue credit
            // and the RTC pacer still govern admission under congestion.
            media_codec::EncoderRate {
                fps: policy.fps,
                bitrate_bps: profile.bitrate_bps,
            }
        } else if policy.backend == Some(EncoderBackend::X264)
            && matches!(
                policy.strategy,
                SchedulingStrategy::Auto | SchedulingStrategy::QualityFirst
            )
            && policy.budget.is_some_and(|bps| bps >= 8_000_000)
        {
            self.detail.software_rate(rate, picture.timing.refinement)
        } else {
            rate
        };
        let codec_start = Instant::now();
        let (encoded, native) = self
            .pipeline
            .encode(pixels, settings, rate, self.live(), hevc)
            .await?;
        self.metrics.encoded(
            picture,
            codec_start,
            encoded.data.len(),
            encoded.key,
            native,
        );
        if !encoded.key && !encoded.data.is_empty() {
            self.encode_load
                .observe(picture, self.flow.borrow().viewer_hz(), codec_start);
        }
        if !picture.timing.refinement
            && self.strategy == SchedulingStrategy::Auto
            && self.encode_load.limit().is_some()
        {
            self.detail.restore_when_idle(picture.timing.started);
        }
        Ok(encoded)
    }

    async fn jpeg(&mut self, pixels: Pixels, picture: &Picture) -> FrameResult<Vec<u8>> {
        let codec_start = Instant::now();
        // JPEG is a per-picture fallback without a video bitrate controller.
        let quality = match self.profile.map(|profile| profile.bitrate_bps) {
            Some(8_000_000) => 78,
            Some(14_000_000) => 88,
            Some(30_000_000) => 95,
            _ => picture
                .policy
                .jpeg_quality(self.state.config.quality, picture.timing.refinement),
        };
        self.pipeline.applied_jpeg_quality = Some(quality);
        self.pipeline.applied_rate = None;
        let (width, height) = picture.size;
        #[cfg(test)]
        let encode_pause = self.state.encode_pause.clone();
        let result = tokio::task::spawn_blocking(move || {
            #[cfg(test)]
            if let Some(pause) = encode_pause {
                let release = pause.release.lock().unwrap().take();
                if let Some(release) = release {
                    pause.entered.notify_one();
                    release
                        .recv_timeout(Duration::from_secs(3))
                        .expect("resume JPEG encode");
                }
            }

            match pixels.scaled {
                Some(rgba) => media_codec::encode_jpeg(width, height, &rgba, quality),
                None if (width, height) != (pixels.raw.width, pixels.raw.height) => {
                    // A rejected GPU resize still owes the viewer a JPEG
                    // matching the dimensions advertised for this frame.
                    let rgba = RgbaScaler::default().resize(
                        pixels.rgba()?,
                        (pixels.raw.width, pixels.raw.height),
                        (width, height),
                    )?;
                    media_codec::encode_jpeg(width, height, &rgba, quality)
                }
                None => pixels.raw.jpeg(quality),
            }
        })
        .await;
        self.guard(picture.epoch)?;
        let jpeg = match result {
            Ok(Ok(jpeg)) => jpeg,
            result => {
                tracing::warn!(?result, "JPEG encoding failed");
                return Err(FrameError::Closed);
            }
        };
        self.metrics
            .encoded(picture, codec_start, jpeg.len(), true, false);
        self.encode_load
            .observe(picture, self.flow.borrow().viewer_hz(), codec_start);
        let mut packet = Vec::with_capacity(jpeg.len() + 1);
        packet.push(1);
        packet.extend_from_slice(&jpeg);
        Ok(packet)
    }

    async fn failed(
        &mut self,
        writer: &mut Writer,
        picture: &Picture,
        error: anyhow::Error,
    ) -> FrameResult<()> {
        if let Some(link) = self.live_link() {
            tracing::warn!(%error,transport=?self.transport,"RTC encoder failed");
            self.pipeline.reject(format!("{error:#}"), link.hevc);
            self.stop_rtc(writer).await?;
            return Err(FrameError::Discard);
        }
        tracing::warn!(%error,backend=?self.pipeline.selected,"H264 backend failed; selecting fallback");
        self.pipeline
            .fallback(format!("{error:#}"), &self.flow, self.state.config.quality);
        if self.pipeline.socket_h264 {
            return Err(FrameError::Discard);
        }
        self.guard(picture.epoch)?;
        write(writer, self.pipeline.jpeg_config()).await?;
        self.guard(picture.epoch)
    }

    pub async fn send_frame(
        &mut self,
        writer: &mut Writer,
        changed: bool,
        refresh: bool,
    ) -> FrameResult<()> {
        let bootstrap = self.bootstrap()?;
        let frame = self.capture(writer).await?;
        let mut picture = self.plan(&frame, changed, refresh);
        let video = !bootstrap
            && !self.state.backend.windows_consent()
            && (self.pipeline.socket_h264 || self.live());
        if video && !self.live() && self.want_hdr {
            let result = crate::hdr::Encoder::encode(
                &mut self.hdr,
                &frame,
                picture.size,
                picture.policy.fps,
                self.profile.map(|profile| profile.bitrate_bps),
            )
            .await;
            self.guard(picture.epoch)?;
            match result {
                Ok(encoded) => {
                    self.pipeline.encoder.take();
                    let packet = self.socket_packet(writer, &picture, encoded).await?;
                    return self.send_socket(writer, picture, packet).await;
                }
                Err(error) => {
                    self.hdr.take();
                    self.want_hdr = false;
                    self.pipeline.codec = None;
                    self.pipeline.fallback_reason = Some(format!("HDR10 unavailable: {error}"));
                }
            }
        }
        let pixels = self.pixels(frame, &picture, video).await?;
        if bootstrap && self.pipeline.socket_h264 {
            // A static desktop still needs a keyframe once probes complete.
            self.flow.send_modify(FrameScheduler::frame_skipped);
        }
        if video {
            let opening = self
                .pipeline
                .encoder
                .as_ref()
                .is_none_or(|encoder| encoder.dimensions() != picture.size);
            let mut result = self.encode(&pixels, &picture).await;
            self.guard(picture.epoch)?;
            if opening
                && let Err(error) = &result
                && let Some(fps) = self.pipeline.retry_avc(
                    picture.size,
                    picture.policy.fps,
                    self.live_link().is_some_and(|link| link.hevc),
                )
            {
                tracing::warn!(%error, ?picture.size, fps, "retrying rejected VA-API H.264 stream at level 5.2");
                picture.policy.fps = fps;
                result = self.encode(&pixels, &picture).await;
                self.guard(picture.epoch)?;
            }
            match result {
                Ok(encoded) => {
                    if encoded.key && !picture.timing.refinement && !encoded.data.is_empty() {
                        self.detail
                            .keyframe(picture.timing.started, &picture.policy);
                    }
                    if pixels.raw.sample_pixels().is_empty() && changed && !encoded.key {
                        let hevc = self.live_link().is_some_and(|link| link.hevc);
                        self.detail
                            .activity
                            .observe_inter(picture.size, encoded.data.len(), hevc);
                    }
                    drop(pixels);
                    if self.live() {
                        return self.submit_rtc(writer, picture, encoded).await;
                    }
                    let packet = self.socket_packet(writer, &picture, encoded).await?;
                    return self.send_socket(writer, picture, packet).await;
                }
                Err(error) => self.failed(writer, &picture, error).await?,
            }
        }
        let packet = self.jpeg(pixels, &picture).await?;
        self.send_socket(writer, picture, packet).await
    }
}
