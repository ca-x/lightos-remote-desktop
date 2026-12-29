//! Peer events, requests and browser rejections are serialized with encoding.
//! Ignore late signaling and input from previous offers.
use super::*;

impl Media<'_> {
    pub fn retire_peer(&mut self) {
        self.events.input.activate(0);
        self.rtc.take();
    }

    pub(super) async fn stop_rtc(&mut self, writer: &mut Writer) -> Result<(), Closed> {
        let Some(old) = self.rtc.take() else {
            return Ok(());
        };
        let id = old.id;
        self.events.input.activate(0);
        let was_live = old.live;
        drop(old);
        // A failed probe cannot reset the socket GOP or its ACK window.
        if was_live {
            self.invalidate();
            self.pipeline.restore_socket_backend(&self.flow);
        }
        // A display change can retire a peer before the capture notification.
        // Report the pause before rtc_stopped, even on a very fast unlock.
        if !self.capture_paused
            && (self.state.backend.windows_consent()
                || (!self.socket_video()
                    && !frame_privacy_current(self.state.backend.as_ref(), self.observed_epoch)))
        {
            self.pause(writer, self.state.backend.windows_protected_desktop())
                .await?;
            self.frames.mark_changed();
        }
        write(writer, text(json!({"type":"rtc_stopped","id":id}))).await
    }

    pub async fn signal(
        &mut self,
        writer: &mut Writer,
        id: u64,
        value: &serde_json::Value,
    ) -> Result<(), Closed> {
        match value["type"].as_str() {
            Some("rtc_offer") => {
                if self.transport == VideoTransport::WebSocket
                    || self.state.backend.windows_consent()
                    || id <= self.last_offer
                    || id > 9_007_199_254_740_991
                {
                    return Ok(());
                }
                self.last_offer = id;
                self.stop_rtc(writer).await?;
                let Some(sdp) = value["sdp"].as_str().filter(|s| s.len() <= 65536) else {
                    return Ok(());
                };
                if !self.socket_video() {
                    self.pipeline.preference_from(value);
                }
                self.events.input.activate(id);
                self.rtc = Some(rtc::Link::open(
                    id,
                    sdp.to_owned(),
                    value["video_codec"] == "h264",
                    self.pipeline.selection.clone(),
                    self.state,
                    self.events.clone(),
                ));
            }
            Some("rtc_stop") if self.rtc.as_ref().is_some_and(|link| link.id == id) => {
                self.stop_rtc(writer).await?;
            }
            Some("rtc_presented") if !self.state.backend.paused() => {
                if let Some(link) = self.rtc.as_mut().filter(|link| link.id == id && link.live) {
                    link.presented = value["rtp"].as_u64().and_then(|n| u32::try_from(n).ok());
                }
            }
            Some("rtc_refresh") if !self.state.backend.paused() => {
                if let Some(link) = self.rtc.as_mut().filter(|link| link.id == id)
                    && link.request_repair(false)
                {
                    self.pipeline.request_keyframe();
                }
            }
            Some("rtc_audio") => {
                if let Some(link) = self.rtc.as_ref().filter(|link| link.id == id) {
                    link.audio(value["enabled"] == true);
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub async fn feedback(
        &mut self,
        writer: &mut Writer,
        id: u64,
        event: rtc::Event,
    ) -> Result<Option<Message>, Closed> {
        let Some(link) = self.rtc.as_mut().filter(|link| link.id == id) else {
            return Ok(None);
        };
        match event {
            rtc::Event::Signal(body) => return Ok(Some(text(body))),
            rtc::Event::Ready(backend, h265) => {
                let current =
                    frame_privacy_current(self.state.backend.as_ref(), self.observed_epoch);
                self.pipeline.handoff(backend, h265, !link.live && current);
                link.live = true;
                link.hevc = h265;
                link.refresh = true;
                self.reset_delivery();
                tracing::info!(?backend, h265, "RTC media connected");
            }
            rtc::Event::Writable => link.writable = true,
            #[cfg(windows)]
            rtc::Event::ResizeReady => {
                if link.live && self.resize.as_ref().is_some_and(resize::Pending::ready) {
                    link.refresh = true;
                }
            }
            rtc::Event::Resumed => {
                if link.request_repair(false) {
                    link.deadline = Instant::now();
                    self.pipeline.request_keyframe();
                }
            }
            rtc::Event::Key(idle) => {
                // Defer a PLI only for the exact frame already presented.
                let deferred = idle.is_some() && idle == link.presented;
                if deferred || link.request_repair(true) {
                    self.pipeline.request_keyframe();
                }
            }
            rtc::Event::Rate(estimate, budget) => {
                link.estimate = estimate;
                link.budget = budget;
            }
            rtc::Event::Stop => self.stop_rtc(writer).await?,
        }
        Ok(None)
    }

    pub async fn configure(
        &mut self,
        writer: &mut Writer,
        value: &serde_json::Value,
    ) -> Result<Option<Message>, Closed> {
        if !self.socket_video() {
            return Ok(None);
        }
        self.stop_rtc(writer).await?;
        self.hdr.take();
        self.want_hdr = value["hdr10"] == true && crate::hdr::ffmpeg().is_some();
        self.pipeline
            .configure(value, &self.flow, self.state.config.quality);
        Ok((!self.pipeline.socket_h264).then(|| self.pipeline.jpeg_config()))
    }

    pub fn capabilities_changed(&mut self) -> Message {
        self.pipeline.update_capabilities(
            self.state
                .codec_capabilities
                .initialized_snapshot()
                .unwrap_or_else(|| self.state.codec_capabilities.snapshot().into()),
            self.live(),
            &self.flow,
        );
        let caps = self.pipeline.capabilities.as_ref();
        let codecs: Vec<_> = caps
            .iter()
            .filter(|cap| cap.available)
            .map(|cap| cap.codec)
            .collect();
        text(json!({"type":"codec_capabilities","video_codecs":codecs,"codec_capabilities":caps}))
    }
}

use super::frame::Picture;

impl Media<'_> {
    pub(super) async fn submit_rtc(
        &mut self,
        writer: &mut Writer,
        picture: Picture,
        encoded: EncodedFrame,
    ) -> FrameResult<()> {
        let meta = (picture.source.0, picture.source.1, picture.cursor_embedded);
        if let Some(link) = self.rtc.as_mut()
            && link.metadata != Some(meta)
        {
            link.metadata = Some(meta);
            let message = text(
                json!({"type":"rtc_frame","id":link.id,"source_width":meta.0,"source_height":meta.1,"cursor_embedded":meta.2}),
            );
            write(writer, message).await?;
        }
        self.guard(picture.epoch)?;
        let link = self.rtc.as_mut().ok_or(FrameError::Discard)?;
        let populated = !encoded.data.is_empty();
        let limit = self
            .strategy
            .fps_limit(picture.policy.fps.min(self.flow.borrow().viewer_hz()));
        let repair = picture.refresh && encoded.key && link.repair_pending();
        let started = picture.timing.started;
        if link
            .submit(
                picture.timing,
                encoded,
                limit,
                picture.size,
                self.strategy,
                self.detail.activity.scene,
            )
            .is_err()
        {
            // Losing an encoded reference requires a fresh chain. Never send
            // dependent pictures after dropping an access unit.
            self.pipeline.encoder.take();
        } else if populated {
            self.metrics.submitted();
            self.detail
                .settle(started, &picture.policy, picture.idle_ms, repair);
        }
        Ok(())
    }

    pub(super) async fn socket_packet(
        &mut self,
        writer: &mut Writer,
        picture: &Picture,
        encoded: EncodedFrame,
    ) -> FrameResult<Vec<u8>> {
        if encoded.data.is_empty() {
            // OpenH264 skipped raw input to honor its bitrate. Retry the
            // latest capture after pacing even if the desktop is static.
            self.flow.send_modify(FrameScheduler::frame_skipped);
            return Err(FrameError::Discard);
        }
        if let Some(codec) = encoded.codec
            && self.pipeline.codec.as_ref() != Some(&codec)
        {
            self.guard(picture.epoch)?;
            let hdr = codec == crate::hdr::CODEC;
            let backend = if hdr {
                Some("libx265")
            } else {
                self.pipeline.selected.map(EncoderBackend::id)
            };
            let message = text(
                json!({"type":"video_config","request_id":self.pipeline.request_id,
                "codec":codec,"width":picture.size.0,"height":picture.size.1,
                "hdr10":hdr,"backend":backend,"fallback_reason":self.pipeline.fallback_reason}),
            );
            write(writer, message).await?;
            self.guard(picture.epoch)?;
            self.pipeline.codec = Some(codec);
        }
        let mut bytes = Vec::with_capacity(encoded.data.len() + 10);
        bytes.extend_from_slice(&[3, u8::from(encoded.key)]);
        bytes.extend_from_slice(&(self.video_started.elapsed().as_micros() as u64).to_le_bytes());
        bytes.extend_from_slice(&encoded.data);
        Ok(bytes)
    }

    pub(super) async fn send_socket(
        &mut self,
        writer: &mut Writer,
        picture: Picture,
        packet: Vec<u8>,
    ) -> FrameResult<()> {
        self.guard(picture.epoch)?;
        if !self.socket_video() {
            return Err(FrameError::Discard);
        }
        self.frame_id += 1;
        self.flow
            .send_modify(|flow| flow.sent(self.frame_id, Instant::now()));
        if self.flow.borrow().sequenced() {
            self.guard(picture.epoch)?;
            let cursor = self.state.backend.kind() == BackendKind::Wayland
                || self.state.backend.cursor_frames().is_some();
            let metadata = text(
                json!({"type":"frame_id","id":self.frame_id,"source_width":picture.source.0,
                "source_height":picture.source.1,"cursor_embedded":cursor.then_some(picture.cursor_embedded)}),
            );
            write(writer, metadata).await?;
        }
        self.guard(picture.epoch)?;
        #[cfg(windows)]
        self.socket_timer.on_frame(packet.len() >= 8192);
        let started = Instant::now();
        write(writer, Message::Binary(packet.into())).await?;
        self.metrics.submitted();
        self.metrics.send.record(started.elapsed());
        self.first_sent = true;
        Ok(())
    }
}
