//! One authenticated controller. Readiness, input and the single socket writer
//! are scoped to the same future. A takeover drops them together even if a
//! display probe, resize, write or encoder submission has not finished.
use super::control::{error_message, handle_parsed_command, receive_commands};
use super::media::{FrameError, Media};
use super::*;
use media_codec::CodecCapability;
use tokio_util::sync::CancellationToken;

// A transient slow link must not tear down an otherwise live desktop. Input
// receive remains independently polled while a video write waits. A timed-out
// write still closes the transport: a partial WS frame cannot be retried.
const STREAM_WRITE_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) type Writer = SplitSink<WebSocket, Message>;
#[derive(Debug)]
pub(super) struct Closed;

pub(super) async fn write(writer: &mut Writer, msg: Message) -> Result<(), Closed> {
    match timeout(STREAM_WRITE_TIMEOUT, writer.send(msg)).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(Closed),
    }
}
pub(super) fn text(value: serde_json::Value) -> Message {
    Message::Text(value.to_string().into())
}

struct Ready {
    cursor_scope: crate::cursor::Scope,
    audio_source: Option<&'static str>,
    menu: tokio::task::JoinHandle<serde_json::Value>,
    menu_pending: bool,
    lock_screen_epoch: Option<u64>,
    codec_capabilities: Vec<CodecCapability>,
    capability_updates: watch::Receiver<u64>,
}

async fn announce(
    writer: &mut Writer,
    state: &AppState,
    connection_id: u64,
    connection_started: Instant,
    transport: VideoTransport,
    (width, height): (u32, u32),
) -> Option<Ready> {
    // Legacy control-socket audio may be enabled after an initial lock.
    // Check the live source and privacy epoch when capture is requested.
    let audio_source = state.config.audio.then_some("desktop");
    let audio_session = state.config.audio.then(|| {
        let backend = state.backend.clone();
        state.audio_hub.start(
            state.audio.clone(),
            Arc::new(move || {
                (!backend.audio_paused() && !backend.is_stopped()).then(|| backend.privacy_epoch())
            }),
        )
    });
    let setup_ms = connection_started.elapsed().as_millis() as u64;
    let mut menu = desktop::discover_options(state.clone());
    let display_capabilities = state.displays.capabilities().await;
    let display_ms = connection_started.elapsed().as_millis() as u64 - setup_ms;
    let cursor_scope = state.cursor_hub.start(state.backend.clone());
    let capability_updates = state.codec_capabilities.subscribe();
    let codec_capabilities = state
        .codec_capabilities
        .capabilities(HardwareEncoders::discover())
        .await;
    let video_codecs: Vec<_> = codec_capabilities
        .iter()
        .filter(|c| c.available)
        .map(|c| c.codec)
        .collect();
    let codec_ms = connection_started.elapsed().as_millis() as u64 - setup_ms - display_ms;
    // The selected desktop is already authorized and ready. Discovery of
    // *other* desktops can involve a slow portal or session bus. Deliver
    // those choices later without blocking pixels or granting access.
    let (desktop_options, menu_pending) = match timeout(Duration::from_millis(8), &mut menu).await {
        Ok(Ok(items)) => (items, false),
        Ok(Err(_)) => (json!([]), false),
        Err(_) => (json!([]), true),
    };
    let lock_screen_epoch = state.backend.lock_screen_epoch();
    let audio_available = state.config.audio && state.audio.available();
    #[cfg(windows)]
    let extras = !crate::platform::windows::consent_host_enabled();
    #[cfg(not(windows))]
    let extras = true;
    let clipboard = crate::clipboard::supported();
    let mut manifest = json!({
        "type":"ready",
        "rtc": transport != VideoTransport::WebSocket,
        "data_channel": transport != VideoTransport::WebSocket,
        "viewport": display_capabilities.resize && cfg!(any(windows,target_os="macos")),
        "lock_screen_epoch": lock_screen_epoch,
        "key_chords": true,
        "text_clipboard": clipboard,
        "clipboard_text_input": clipboard && state.backend.clipboard_text_input(),
        "image_clipboard": clipboard && state.backend.supports_image_clipboard(),
        "clipboard_sync": clipboard && state.backend.supports_clipboard_sync(),
        "upload": crate::files::supported(),
        "clipboard_binary": clipboard,
        "rich_clipboard": clipboard,
        "clipboard_session": clipboard.then(|| cursor_scope.token()),
        "backend_selection": true,
        "video_request_ids": true,
        "video_scaling": true,
        "control_release": true,
        "resize_scale": display_capabilities.resize_scale,
        "resize_scales": if display_capabilities.resize_scale { DisplayMode::SUPPORTED_SCALES.as_slice() } else { &[] },
        "cursor_session": if state.backend.kind() == BackendKind::Wayland || state.backend.cursor_frames().is_some() { Some(cursor_scope.token()) } else { None },
        "version": env!("CARGO_PKG_VERSION"),
        "width": width,
        "height": height,
        "cursor": if state.backend.cursor_embedded() { "embedded" } else { "default" },
        "audio": audio_available,
        "audio_session": audio_session,
        "audio_codecs": ["opus","pcm"],
        "frame_ack": true,
        "frame_ids": true,
        "video_flow_window": 12,
        "metrics": true,
        "video_codecs": video_codecs,
        "codec_capabilities": codec_capabilities,
        "desktop": state.desktop,
        "desktop_backend": state.backend.kind(),
        "desktops": desktop_options,
        "resize": display_capabilities.resize,
        "resize_reason": display_capabilities.reason,
        "outputs": state.outputs,
        "output": state.output
    });
    manifest["video_clock_hz"] = json!(state.config.fps);
    if let Some((outputs, active)) = state.backend.portal_monitors() {
        manifest["portal_monitors"] = json!(true);
        manifest["outputs"] = json!(outputs);
        manifest["output"] = json!(active);
    }
    manifest["hdr10"] = json!(
        extras
            && crate::hdr::ffmpeg().is_some()
            && state
                .backend
                .frames()
                .borrow()
                .as_ref()
                .is_some_and(|f| f.hdr.is_some())
    );
    if crate::files::supported() {
        manifest["file_session"] = cursor_scope.token().into();
    }
    manifest["pen_input"] = json!(extras && state.backend.pen_supported());
    manifest["focus_probe"] = json!(extras);
    manifest["video_transport"] = json!(transport);
    manifest["stream_strategies_v2"] = json!(true);
    manifest["video_profiles"] = json!(true);
    manifest["standby"] = state.standby.into();
    manifest["standby_supported"] = cfg!(any(windows, target_os = "macos")).into();
    #[cfg(windows)]
    {
        manifest["security_options"] = extras.into();
        manifest["windows_consent"] = state.backend.windows_consent().into();
        manifest["virtual_display_setup"] = crate::platform::windows_vdd::supported().into();
        manifest["preview_allowed"] = extras.into();
        if !extras {
            manifest["desktop_epoch"] = state.backend.privacy_epoch().into();
        }
    }
    if state.desktop == DesktopMode::Virtual && state.uses_viewport() {
        manifest["outputs"] = json!([]);
        if let Some(output) = state
            .outputs
            .iter()
            .find(|o| Some(&o.name) == state.output.as_ref())
        {
            manifest["output_scale"] = output.scale.into();
        }
    }
    manifest["desktops_pending"] = menu_pending.into();
    let ready = Message::Text(manifest.to_string().into());
    if !matches!(
        timeout(Duration::from_secs(3), writer.send(ready)).await,
        Ok(Ok(()))
    ) {
        return None;
    }
    tracing::info!(
        connection_id,
        elapsed_ms = connection_started.elapsed().as_millis() as u64,
        setup_ms,
        display_ms,
        codec_ms,
        menu_pending,
        "desktop ready sent"
    );

    Some(Ready {
        cursor_scope,
        audio_source,
        menu,
        menu_pending,
        lock_screen_epoch,
        codec_capabilities,
        capability_updates,
    })
}

pub(super) async fn stream_connection(
    writer: &mut Writer,
    reader: futures_util::stream::SplitStream<WebSocket>,
    state: AppState,
    connection_id: u64,
    connection_started: Instant,
    transport: VideoTransport,
) -> Option<bool> {
    let (frames, size) = match desktop::open(&state).await {
        Ok(desktop) => desktop?,
        Err(reason) => {
            let _ = write(writer, error_message(reason)).await;
            return None;
        }
    };
    let _restore = desktop::RestoreDisplay(state.displays.clone());
    let Ready {
        cursor_scope,
        audio_source,
        menu,
        menu_pending,
        lock_screen_epoch,
        codec_capabilities,
        capability_updates,
    } = announce(
        writer,
        &state,
        connection_id,
        connection_started,
        transport,
        size,
    )
    .await?;
    let (control_tx, controls) = mpsc::channel(16);
    let (pacing_tx, pacing) =
        watch::channel(FrameScheduler::new(state.config.fps).expect("validated frame rate"));
    pacing_tx.send_modify(|flow| flow.set_quality_scalable(state.config.quality > 20));
    let (rtc_input, ingress, input_ack) = input_channel::pair();
    let receive = receive_commands(
        reader,
        state.backend.input(),
        control_tx,
        pacing_tx.clone(),
        Some((
            ClipboardInput::new(state.backend.clone(), &cursor_scope),
            ingress,
        )),
    );
    let (feedback_tx, feedback) = mpsc::channel(16);
    let events = rtc::Events {
        media: feedback_tx,
        input: rtc_input,
    };
    let video = Media::new(
        &state,
        transport,
        pacing_tx,
        events,
        frames,
        lock_screen_epoch,
        codec_capabilities,
    );
    let stream = Stream {
        focus: crate::focus::service(&state),
        state: &state,
        connection_id,
        connection_started,
        video,
        controls,
        feedback,
        pacing,
        menu,
        menu_pending,
        capability_updates,
        input_ack,
        audio: None,
        audio_source,
        clipboard_upload: None,
        clipboard_cancellation: cursor_scope.cancellation(),
    };
    // Neither side may outlive its peer. Dropping Stream retires RTC and any
    // open encoder and audio stream before releasing input on the backend.
    let release_requested = tokio::select! {
        requested=receive=>requested,
        _=stream.transmit(writer)=>false
    };
    cursor_scope.cancel();
    // A transient native backend gets its final release directly from the
    // lease. Do not wait for space in the obsolete input queue first.
    if cfg!(target_os = "linux") || !state.transient_backend {
        let _ = timeout(
            Duration::from_secs(1),
            state.backend.input().send(InputCommand::Release),
        )
        .await;
    }
    Some(release_requested)
}

struct Stream<'a> {
    focus: (watch::Sender<u64>, watch::Receiver<crate::focus::Response>),
    state: &'a AppState,
    connection_id: u64,
    connection_started: Instant,
    video: Media<'a>,
    controls: mpsc::Receiver<axum::extract::ws::Utf8Bytes>,
    feedback: mpsc::Receiver<(u64, rtc::Event)>,
    pacing: watch::Receiver<FrameScheduler>,
    menu: tokio::task::JoinHandle<serde_json::Value>,
    menu_pending: bool,
    capability_updates: watch::Receiver<u64>,
    input_ack: watch::Receiver<(u64, u64)>,
    audio: Option<Box<dyn AudioCapture>>,
    audio_source: Option<&'static str>,
    clipboard_upload: Option<ImageUpload>,
    clipboard_cancellation: CancellationToken,
}

impl Stream<'_> {
    async fn command(
        &mut self,
        writer: &mut Writer,
        command: axum::extract::ws::Utf8Bytes,
    ) -> Result<Option<Message>, Closed> {
        let value: serde_json::Value = match serde_json::from_str(&command) {
            Ok(value) => value,
            Err(error) => return Ok(Some(error_message(&error.to_string()))),
        };
        let kind = value["type"].as_str();
        if let Some(id) = value["id"].as_u64() {
            match kind {
                Some("rtc_offer" | "rtc_stop" | "rtc_audio" | "rtc_refresh" | "rtc_presented") => {
                    self.video.signal(writer, id, &value).await?;
                    return Ok(None);
                }
                Some("focus_probe") => {
                    self.focus.0.send_replace(id);
                    return Ok(None);
                }
                Some("ping") => return Ok(Some(self.video.metrics(id, &value))),
                _ => {}
            }
        }
        match kind {
            Some("portal_monitor") => {
                let backend = &self.state.backend;
                let name = value["output"].as_str().unwrap_or_default();
                let valid = backend
                    .portal_monitors()
                    .is_some_and(|(choices, _)| choices.iter().any(|item| item.name == name));
                let first = if valid {
                    backend.switch_monitor(name).await.ok()
                } else {
                    None
                };
                let selected = first.is_some();
                let hdr10 =
                    first.is_some_and(|f| f.hdr.is_some()) && crate::hdr::ffmpeg().is_some();
                if selected {
                    self.video.monitor_changed();
                }
                let (outputs, active) = backend.portal_monitors().unwrap_or_default();
                Ok(Some(text(
                    json!({"type":"portal_monitor","selected":selected,"hdr10":hdr10,"output":active,"outputs":outputs}),
                )))
            }
            Some("virtual_display_setup") => Ok(Some(text(value))),
            Some("video_scale") => Ok(self
                .video
                .scale(&value)
                .err()
                .map(|error| error_message(&error.to_string()))),
            Some("video") => self.video.configure(writer, &value).await,
            _ => Ok(
                match handle_parsed_command(
                    self.state,
                    value,
                    &mut self.audio,
                    self.audio_source,
                    &mut self.clipboard_upload,
                    Some(&self.clipboard_cancellation),
                    self.video.active_bounds(),
                )
                .await
                {
                    Ok(response) => response,
                    Err(error) => Some(error_message(&error.to_string())),
                },
            ),
        }
    }

    async fn transmit(mut self, writer: &mut Writer) -> Result<(), Closed> {
        let mut audio_buffer = vec![0_u8; 3840];
        let mut heartbeat = tokio::time::interval(Duration::from_secs(15));
        let mut qos_ticks = tokio::time::interval(Duration::from_millis(250));
        qos_ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let removed = desktop::wait_for_output_removal(self.state);
        let replaced = desktop::wait_for_virtual_replacement(self.state);
        tokio::pin!(removed, replaced);
        let pen_failure = self.state.backend.pen_failure().unwrap_or_default();
        let mut pen_notified = false;
        loop {
            let gate = self.video.schedule(writer).await?;
            let outgoing = tokio::select! {
                _=pen_failure.cancelled(), if !pen_notified=>{
                    pen_notified=true;
                    Some(text(json!({"type":"pen_input","available":false})))
                }
                Ok(())=self.focus.1.changed()=>{
                    let (id,epoch,focus)=&*self.focus.1.borrow_and_update();
                    if *epoch!=self.state.backend.privacy_epoch() || !crate::focus::allowed(&*self.state.backend) { continue; }
                    let kind=match focus.kind {2=>"password",1=>"text",_=>"none"};
                    let rect=(focus.rect[2]>0 && focus.rect[3]>0).then_some(focus.rect);
                    Some(text(json!({"type":"text_focus","id":id,"kind":kind,"rect":rect})))
                }
                choices=&mut self.menu, if self.menu_pending=>{
                    self.menu_pending=false;
                    let Ok(items)=choices else{continue};
                    Some(text(json!({"type":"desktop_choices","desktops":items})))
                }
                outputs=&mut removed=>{
                    self.video.retire_peer();
                    return write(writer,text(json!({"type":"output_removed","outputs":outputs}))).await;
                }
                _=&mut replaced=>{
                    self.video.retire_peer();
                    return write(writer,text(json!({"type":"virtual_output_changed"}))).await;
                }
                changed=desktop::wait_for_capture(&mut self.video.frames,gate.refresh,gate.deadline,gate.refine_at,gate.next_picture), if gate.enabled=>{
                    let first=!self.video.first_sent;
                    match self.video.send_frame(writer,changed.map_err(|_|Closed)?,gate.refresh).await {
                        Ok(()) if first && self.video.first_sent=>tracing::info!(
                            connection_id=self.connection_id,
                            elapsed_ms=self.connection_started.elapsed().as_millis() as u64,
                            "first desktop frame sent"
                        ),
                        Ok(())|Err(FrameError::Discard)=>{},
                        Err(FrameError::Closed)=>return Err(Closed)
                    }
                    None
                }
                changed=self.capability_updates.changed()=>{
                    changed.map_err(|_|Closed)?;
                    Some(self.video.capabilities_changed())
                }
                Ok(())=self.input_ack.changed()=>{
                    let (id,seq)=*self.input_ack.borrow_and_update();
                    Some(text(json!({"type":"rtc_input_ack","id":id,"seq":seq})))
                }
                Some((id,event))=self.feedback.recv()=>self.video.feedback(writer,id,event).await?,
                _=qos_ticks.tick(), if !self.video.live()=>{
                    self.video.tick();
                    None
                }
                changed=self.pacing.changed()=>{changed.map_err(|_|Closed)?;None}
                packet=read_audio(&mut self.audio,&mut audio_buffer)=>{
                    match packet {
                        Ok(length) if length>0=>{
                            let mut bytes=Vec::with_capacity(length+1);
                            bytes.push(2);
                            bytes.extend_from_slice(&audio_buffer[..length]);
                            Some(Message::Binary(bytes.into()))
                        }
                        _=>{self.audio.take();Some(error_message("Audio stream stopped"))}
                    }
                }
                _=heartbeat.tick()=>Some(Message::Ping(bytes::Bytes::new())),
                incoming=self.controls.recv()=>self.command(writer,incoming.ok_or(Closed)?).await?
            };
            if let Some(message) = outgoing {
                if matches!(&message, Message::Binary(bytes) if matches!(bytes.first(),Some(2|4)))
                    && (self.state.backend.audio_paused()
                        || !frame_privacy_current(self.state.backend.as_ref(), gate.epoch))
                {
                    self.audio.take();
                    continue;
                }
                write(writer, message).await?;
            }
        }
    }
}
