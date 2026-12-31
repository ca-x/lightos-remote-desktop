//! The input reader is independent of the media writer. Only ordered commands
//! that need a response or change session state cross the bounded control queue.
use super::*;
pub(super) struct ClipboardInput {
    pub(super) backend: Arc<dyn DesktopBackend>,
    requests: mpsc::Sender<crate::clipboard::CopyRequest>,
    pub(super) stop: tokio_util::sync::CancellationToken,
    gate: Arc<crate::clipboard::Gate>,
}

#[cfg(windows)]
fn clipboard_current(backend: &dyn DesktopBackend, value: &serde_json::Value) -> bool {
    crate::clipboard::supported()
        && backend.lock_screen_epoch().is_none()
        && value["epoch"]
            .as_u64()
            .is_some_and(|epoch| frame_privacy_current(backend, epoch))
}

fn clipboard_guard(
    cancellation: tokio_util::sync::CancellationToken,
    ttl: Duration,
    _value: &serde_json::Value,
) -> crate::backend::InputGuard {
    crate::backend::InputGuard {
        #[cfg(windows)]
        desktop_epoch: _value["epoch"].as_u64(),
        ..crate::backend::InputGuard::new(cancellation, Instant::now() + ttl)
    }
}

impl ClipboardInput {
    pub(super) fn new(backend: Arc<dyn DesktopBackend>, scope: &crate::cursor::Scope) -> Self {
        Self {
            backend,
            requests: scope.clipboard_sender(),
            stop: scope.cancellation(),
            gate: scope.clipboard_gate(),
        }
    }
    async fn paste_text(&self, value: &serde_json::Value) -> anyhow::Result<()> {
        let text = value["text"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("missing clipboard text"))?;
        anyhow::ensure!(text.len() <= 64 * 1024, "clipboard text too large");
        let _gate = self.gate.lock.lock().await;
        let operation = self.stop.child_token();
        let result = async {
            // Flush preceding key events before changing the selection. In
            // particular, an earlier Backspace must not erase newly pasted text.
            let backend = self.backend.clone();
            anyhow::ensure!(
                tokio::task::spawn_blocking(move || backend.release_input()).await?,
                "preceding input did not complete"
            );
            let hash = crate::clipboard::fingerprint(crate::clipboard::text_data(text, value))
                .await?
                .1;
            #[cfg(windows)]
            if crate::platform::windows::consent_host_enabled() {
                anyhow::ensure!(
                    clipboard_current(&*self.backend, value),
                    "clipboard desktop changed"
                );
            }
            *self
                .gate
                .last_selection
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(hash);
            crate::clipboard::write_text(self.backend.as_ref(), text, value).await?;
            let revision = self.backend.clipboard_revision().await?;
            *self
                .gate
                .local_revision
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(revision);
            let codes = self
                .backend
                .text_paste_keycodes(value["shift"] == true)
                .await;
            let guard = clipboard_guard(operation.clone(), Duration::from_secs(2), value);
            self.backend
                .input()
                .send(InputCommand::Guarded {
                    command: Box::new(InputCommand::Chord { codes }),
                    guard,
                })
                .await?;
            let backend = self.backend.clone();
            anyhow::ensure!(
                tokio::task::spawn_blocking(move || backend.release_input()).await?,
                "text paste did not complete"
            );
            anyhow::Ok(())
        };
        let result = tokio::select! {
            _ = self.stop.cancelled() => Err(anyhow::anyhow!("text input cancelled")),
            result = timeout(Duration::from_secs(3), result) => result.map_err(anyhow::Error::from).and_then(|r| r),
        };
        operation.cancel();
        result
    }
}

pub(super) async fn receive_commands(
    mut reader: impl Stream<Item = Result<Message, axum::Error>> + Unpin,
    input: mpsc::Sender<InputCommand>,
    controls: mpsc::Sender<axum::extract::ws::Utf8Bytes>,
    pacing: watch::Sender<FrameScheduler>,
    session: Option<(ClipboardInput, input_channel::Receiver)>,
) -> bool {
    use input_channel::Incoming;
    let (clipboard, mut ingress) = session.unzip();
    // Sending Ctrl+V completes before GTK/Qt asynchronously request the
    // Wayland selection. Don't replace it with the following IME commit
    // until the recipient has had time to fetch it. The first commit and
    // all non-clipboard input (including native Mac/Windows text) stay immediate.
    let mut next_selection = Instant::now();
    #[cfg(windows)]
    let mut next_security_options = Instant::now();
    let mut pending_move: Option<PendingPointerMove> = None;
    loop {
        let next = async {
            if let (Some(scope), Some(data)) = (&clipboard, &mut ingress) {
                data.next(&mut reader, scope).await
            } else {
                reader.next().await?.ok().map(Incoming::socket)
            }
        };
        let Ok(Some(message)) = timeout(Duration::from_secs(60), next).await else {
            break;
        };
        match message {
            Incoming::Input(command) => {
                if matches!(command, InputCommand::Pen { .. })
                    && !clipboard.as_ref().is_some_and(|scope| {
                        scope.backend.pen_supported() && crate::focus::allowed(&*scope.backend)
                    })
                {
                    continue;
                }
                let command = if let InputCommand::Move { x, y } = command {
                    // One queued position per uninterrupted run of moves.
                    // The backend takes it closest to actual input injection.
                    if pending_move
                        .as_ref()
                        .is_some_and(|position| position.replace(x, y))
                    {
                        continue;
                    }
                    let position = PendingPointerMove::new(x, y);
                    pending_move = Some(position.clone());
                    InputCommand::PendingMove { position }
                } else {
                    // A discrete input must see the cursor at the position
                    // that preceded it, even if more movement arrives.
                    pending_move = None;
                    command
                };
                let _gate = if !matches!(
                    command,
                    InputCommand::Release
                        | InputCommand::ReleaseSync { .. }
                        | InputCommand::PendingMove { .. }
                        | InputCommand::Scroll { .. }
                        | InputCommand::Key { pressed: false, .. }
                ) {
                    if let Some(scope) = &clipboard {
                        Some(scope.gate.lock.lock().await)
                    } else {
                        None
                    }
                } else {
                    None
                };
                #[cfg(windows)]
                let command = if let Some(scope) = &clipboard
                    && !matches!(
                        command,
                        InputCommand::Release | InputCommand::ReleaseSync { .. }
                    ) {
                    // Ordinary Windows control also needs a live controller
                    // lease before it can recover by opening the standard shell.
                    // Allow queued key/button releases to finish the gesture.
                    let ttl = if matches!(
                        command,
                        InputCommand::Key { pressed: false, .. }
                            | InputCommand::Button { pressed: false, .. }
                    ) {
                        Duration::from_secs(3)
                    } else {
                        Duration::from_millis(600)
                    };
                    InputCommand::Guarded {
                        command: Box::new(command),
                        guard: crate::backend::InputGuard::new(
                            scope.stop.clone(),
                            Instant::now() + ttl,
                        ),
                    }
                } else {
                    command
                };
                if !matches!(
                    timeout(Duration::from_millis(500), input.send(command)).await,
                    Ok(Ok(()))
                ) {
                    break;
                }
            }
            Incoming::Socket(Message::Text(text)) => {
                if text.len() > 96 * 1024 {
                    break;
                }
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                    #[cfg(windows)]
                    if crate::platform::windows::consent_host_enabled() {
                        let kind = value["type"].as_str().unwrap_or_default();
                        // Image chunks only belong to the epoch-bound bulk channel.
                        if kind == "security_options"
                            || (kind.starts_with("clipboard_")
                                && (!matches!(
                                    kind,
                                    "clipboard_copy_key"
                                        | "clipboard_paste_text"
                                        | "clipboard_set"
                                        | "clipboard_get"
                                ) || !clipboard.as_ref().is_some_and(|scope| {
                                    clipboard_current(&*scope.backend, &value)
                                })))
                        {
                            continue;
                        }
                    }
                    if value["type"] == "clipboard_paste_text"
                        && let Some(scope) = &clipboard
                    {
                        pending_move = None;
                        if let Some(order) = value["order"].as_u64() {
                            scope
                                .gate
                                .latest
                                .fetch_max(order, std::sync::atomic::Ordering::AcqRel);
                        }
                        if next_selection > Instant::now() {
                            tokio::select! {
                                _ = scope.stop.cancelled() => break,
                                _ = tokio::time::sleep_until(next_selection.into()) => {}
                            }
                        }
                        if let Err(error) = scope.paste_text(&value).await {
                            let _ = controls
                                .send(
                                    json!({"type":"input_error","message":error.to_string()})
                                        .to_string()
                                        .into(),
                                )
                                .await;
                        }
                        if scope.backend.clipboard_text_input() {
                            next_selection = Instant::now() + Duration::from_millis(100);
                        }
                        continue;
                    }
                    if value["type"] == "clipboard_copy_key"
                        && let (Some(id), Some(code)) =
                            (value["id"].as_u64(), value["code"].as_u64())
                        && (1..=9007199254740991).contains(&id)
                        && matches!(code, 45 | 46)
                    {
                        pending_move = None;
                        let _gate = if let Some(scope) = &clipboard {
                            scope
                                .gate
                                .latest
                                .fetch_max(id, std::sync::atomic::Ordering::AcqRel);
                            Some(scope.gate.lock.lock().await)
                        } else {
                            None
                        };
                        let before = if let Some(scope) = &clipboard {
                            timeout(
                                Duration::from_millis(500),
                                scope.backend.clipboard_revision(),
                            )
                            .await
                            .ok()
                            .and_then(Result::ok)
                        } else {
                            None
                        };
                        let epoch = clipboard
                            .as_ref()
                            .map(|scope| scope.backend.privacy_epoch());
                        #[cfg(windows)]
                        if crate::platform::windows::consent_host_enabled()
                            && (epoch != value["epoch"].as_u64() || before.is_none())
                        {
                            continue;
                        }
                        let command = if value["semantic"] == true {
                            let Some(scope) = &clipboard else {
                                continue;
                            };
                            let mut codes = scope.backend.text_paste_keycodes(false).await;
                            if let Some(last) = codes.last_mut() {
                                *last = code as u32;
                            }
                            InputCommand::Chord { codes }
                        } else if let Some(codes) = value.get("chord") {
                            match serde_json::from_value::<Vec<u32>>(codes.clone()) {
                                Ok(codes) => {
                                    let command = InputCommand::Chord { codes };
                                    if command.validate().is_err() {
                                        continue;
                                    }
                                    command
                                }
                                Err(_) => continue,
                            }
                        } else {
                            InputCommand::Key {
                                code: code as u32,
                                pressed: true,
                            }
                        };
                        let command = if let Some(scope) = &clipboard {
                            InputCommand::Guarded {
                                command: Box::new(command),
                                guard: clipboard_guard(
                                    scope.stop.clone(),
                                    Duration::from_secs(1),
                                    &value,
                                ),
                            }
                        } else {
                            command
                        };
                        if !matches!(
                            timeout(Duration::from_millis(500), input.send(command)).await,
                            Ok(Ok(()))
                        ) {
                            break;
                        }
                        if let (Some(scope), Some(epoch)) = (&clipboard, epoch) {
                            let _ = scope.requests.try_send(crate::clipboard::CopyRequest {
                                id,
                                before,
                                epoch,
                            });
                        }
                        continue;
                    }
                    match value.get("type").and_then(|kind| kind.as_str()) {
                        Some("disconnect") => return true,
                        // Server-generated response; do not echo one supplied by the viewer.
                        Some("virtual_display_setup") => continue,
                        #[cfg(windows)]
                        Some("prepare_virtual_display") => {
                            let Some(scope) = &clipboard else { continue };
                            let backend = scope.backend.as_ref();
                            let epoch = backend.privacy_epoch();
                            let scoped = !crate::platform::windows::consent_host_enabled()
                                || value["epoch"].as_u64() == Some(epoch);
                            let permitted = scoped
                                && !scope.stop.is_cancelled()
                                && backend.kind() == BackendKind::Windows
                                && backend.lock_screen_epoch().is_none()
                                && frame_privacy_current(backend, epoch)
                                && crate::platform::windows_vdd::supported();
                            let needs_access = permitted
                                && crate::platform::windows::consent_host_enabled()
                                && !crate::platform::windows_vdd::relay_can_install();
                            let accepted = permitted
                                && !needs_access
                                && crate::platform::windows_vdd::request(Some(scope.stop.clone()));
                            let response = json!({"type":"virtual_display_setup", "accepted": accepted, "needs_access": needs_access});
                            if controls.send(response.to_string().into()).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        #[cfg(windows)]
                        Some("security_options") => {
                            let Some(scope) = &clipboard else { continue };
                            pending_move = None;
                            let now = Instant::now();
                            let status = if now < next_security_options {
                                "busy"
                            } else {
                                next_security_options = now + Duration::from_secs(2);
                                let backend = scope.backend.clone();
                                let stop = scope.stop.clone();
                                let epoch = backend.privacy_epoch();
                                tokio::task::spawn_blocking(move || {
                                    crate::platform::windows::request_security_options(|| {
                                        !stop.is_cancelled()
                                            && now.elapsed() < Duration::from_secs(1)
                                            && backend.kind() == BackendKind::Windows
                                            && backend.lock_screen_epoch().is_none()
                                            && backend.capture_healthy(Duration::from_secs(5))
                                            && frame_privacy_current(backend.as_ref(), epoch)
                                    })
                                })
                                .await
                                .unwrap_or("denied")
                            };
                            let result = json!({"type":"security_options","status":status});
                            if controls.send(result.to_string().into()).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        #[cfg(windows)]
                        Some("windows_desktop_input")
                            if crate::platform::windows::consent_host_enabled() =>
                        {
                            let (Some(scope), Some(epoch)) = (&clipboard, value["epoch"].as_u64())
                            else {
                                continue;
                            };
                            if !frame_privacy_current(scope.backend.as_ref(), epoch) {
                                continue;
                            }
                            let sensitive = scope.backend.lock_screen_epoch() == Some(epoch);
                            if sensitive && !scope.backend.frame_is_fresh(Duration::from_secs(3)) {
                                continue;
                            }
                            let Ok(command) =
                                serde_json::from_value::<InputCommand>(value["command"].clone())
                            else {
                                continue;
                            };
                            let supported = match &command {
                                InputCommand::Move { .. }
                                | InputCommand::Button { .. }
                                | InputCommand::Key { .. }
                                | InputCommand::Scroll { .. } => true,
                                InputCommand::Chord { .. } => !scope.backend.windows_consent(),
                                InputCommand::Text { text } => {
                                    sensitive && !text.chars().any(char::is_control)
                                }
                                _ => false,
                            };
                            if !supported || command.validate().is_err() {
                                continue;
                            }
                            let moving = matches!(command, InputCommand::Move { .. });
                            let mut guard = crate::backend::InputGuard::new(
                                scope.stop.clone(),
                                Instant::now() + Duration::from_millis(600),
                            );
                            guard.desktop_epoch = Some(epoch);
                            guard.lock_screen_epoch = sensitive.then_some(epoch);
                            let command = InputCommand::Guarded {
                                command: Box::new(command),
                                guard,
                            };
                            if moving {
                                let _ = input.try_send(command);
                            } else if !matches!(
                                timeout(Duration::from_millis(200), input.send(command)).await,
                                Ok(Ok(()))
                            ) {
                                break;
                            }
                            continue;
                        }
                        Some("lock_screen_text") => {
                            let Some(scope) = &clipboard else {
                                continue;
                            };
                            let (Some(epoch), Some(text)) =
                                (value["epoch"].as_u64(), value["text"].as_str())
                            else {
                                continue;
                            };
                            if scope.backend.lock_screen_epoch() != Some(epoch)
                                || !scope.backend.frame_is_fresh(Duration::from_secs(5))
                                || text.is_empty()
                                || text.chars().any(char::is_control)
                            {
                                continue;
                            }
                            let command = InputCommand::Text {
                                text: text.to_owned(),
                            };
                            if command.validate().is_err() {
                                continue;
                            }
                            pending_move = None;
                            let mut guard = crate::backend::InputGuard::new(
                                scope.stop.clone(),
                                Instant::now() + Duration::from_secs(1),
                            );
                            guard.lock_screen_epoch = Some(epoch);
                            if !matches!(
                                timeout(
                                    Duration::from_millis(500),
                                    input.send(InputCommand::Guarded {
                                        command: Box::new(command),
                                        guard,
                                    })
                                )
                                .await,
                                Ok(Ok(()))
                            ) {
                                break;
                            }
                            continue;
                        }
                        Some("video_flow") => {
                            let strategy = match value.get("strategy") {
                                Some(value) => match serde_json::from_value::<SchedulingStrategy>(
                                    value.clone(),
                                ) {
                                    Ok(strategy) => strategy,
                                    Err(_) => {
                                        let _ = controls.send(text).await;
                                        continue;
                                    }
                                },
                                None => SchedulingStrategy::Auto,
                            };
                            let profile = match (value.get("fps"), value.get("target_mbps")) {
                                (None, None) => None,
                                (Some(fps), Some(mbps)) => {
                                    let Some(profile) = StreamProfile::from_wire(
                                        fps.as_u64().unwrap_or_default(),
                                        mbps.as_u64().unwrap_or_default(),
                                    ) else {
                                        continue;
                                    };
                                    Some(profile)
                                }
                                _ => continue,
                            };
                            pacing.send_modify(|flow| {
                                flow.configure_profile(
                                    value.get("enabled").and_then(|v| v.as_bool()) == Some(true),
                                    value.get("sequenced").and_then(|v| v.as_bool()) == Some(true),
                                    strategy,
                                    profile,
                                );
                                flow.negotiate_window(
                                    value
                                        .get("max_in_flight")
                                        .and_then(|n| n.as_u64())
                                        .map(|n| n.min(12) as usize),
                                );
                            });
                            continue;
                        }
                        Some("frame_ack") => {
                            pacing.send_modify(|flow| {
                                flow.acknowledge(
                                    value.get("id").and_then(|id| id.as_u64()),
                                    Instant::now(),
                                );
                            });
                            continue;
                        }
                        _ => {}
                    }
                }
                // Keep queued control traffic bounded by the wire limit.
                // Transfer the text allocation instead of retaining parsed trees.
                pending_move = None;
                if controls.try_send(text).is_err() {
                    break;
                }
            }
            Incoming::Socket(Message::Ping(_) | Message::Pong(_)) => {}
            _ => break,
        }
    }
    false
}

pub(super) async fn read_audio(
    audio: &mut Option<Box<dyn AudioCapture>>,
    buffer: &mut [u8],
) -> std::io::Result<usize> {
    match audio {
        Some(stream) => stream.read(buffer).await,
        None => std::future::pending().await,
    }
}

async fn send_clipboard_paste(
    state: &AppState,
    value: &serde_json::Value,
    cancellation: Option<&tokio_util::sync::CancellationToken>,
) -> anyhow::Result<()> {
    let shift = value.get("shift").and_then(|v| v.as_bool()) == Some(true);
    let codes = if value["type"] == "clipboard_paste_text" {
        state.backend.text_paste_keycodes(shift).await
    } else {
        state.backend.paste_keycodes(shift)
    };
    let command = InputCommand::Chord { codes };
    let command = if let Some(cancellation) = cancellation {
        InputCommand::Guarded {
            command: Box::new(command),
            guard: clipboard_guard(cancellation.clone(), Duration::from_secs(1), value),
        }
    } else {
        command
    };
    timeout(
        Duration::from_millis(500),
        state.backend.input().send(command),
    )
    .await??;
    Ok(())
}

pub(crate) async fn handle_parsed_command(
    state: &AppState,
    value: serde_json::Value,
    audio: &mut Option<Box<dyn AudioCapture>>,
    source: Option<&str>,
    clipboard_upload: &mut Option<ImageUpload>,
    cancellation: Option<&tokio_util::sync::CancellationToken>,
    video: Option<&mut VideoBounds>,
) -> anyhow::Result<Option<Message>> {
    let kind = value
        .get("type")
        .and_then(|kind| kind.as_str())
        .unwrap_or_default();
    #[cfg(windows)]
    if crate::platform::windows::consent_host_enabled()
        && kind.starts_with("clipboard_")
        && !clipboard_current(&*state.backend, &value)
    {
        return Ok(None);
    }
    match kind {
        #[cfg(windows)]
        "security_options" => {
            let status = value["status"].as_str().unwrap_or("denied");
            return Ok(Some(Message::Text(
                json!({"type":"security_options", "status":status})
                    .to_string()
                    .into(),
            )));
        }
        "input_error" => {
            return Ok(Some(error_message(
                value["message"].as_str().unwrap_or("Text input failed"),
            )));
        }
        "clipboard_paste_text" => {
            let content = value
                .get("text")
                .and_then(|value| value.as_str())
                .ok_or_else(|| anyhow::anyhow!("missing clipboard text"))?;
            anyhow::ensure!(content.len() <= 64 * 1024, "clipboard text too large");
            crate::clipboard::write_text(state.backend.as_ref(), content, &value).await?;
            send_clipboard_paste(state, &value, cancellation).await?;
        }
        "clipboard_image_start"
        | "clipboard_image_chunk"
        | "clipboard_image_paste"
        | "clipboard_image_set" => {
            let id = value
                .get("id")
                .and_then(|value| value.as_u64())
                .unwrap_or(0);
            let step = value
                .get("step")
                .and_then(|value| value.as_u64())
                .unwrap_or(u64::MAX);
            let result = async {
                match kind {
                    "clipboard_image_start" => {
                        anyhow::ensure!(step == 0, "invalid clipboard start");
                        *clipboard_upload = None;
                        *clipboard_upload = Some(ImageUpload::start(
                            id,
                            value
                                .get("size")
                                .and_then(|value| value.as_u64())
                                .unwrap_or(0),
                        )?);
                    }
                    "clipboard_image_chunk" => {
                        clipboard_upload
                            .as_mut()
                            .ok_or_else(|| anyhow::anyhow!("no clipboard image transfer"))?
                            .append(
                                id,
                                step,
                                value
                                    .get("data")
                                    .and_then(|value| value.as_str())
                                    .unwrap_or(""),
                            )?;
                    }
                    _ => {
                        let image = clipboard_upload
                            .take()
                            .ok_or_else(|| anyhow::anyhow!("no clipboard image transfer"))?
                            .finish(id, step)?;
                        state.backend.clipboard_write_png(&image).await?;
                        if kind == "clipboard_image_paste" {
                            send_clipboard_paste(state, &value, cancellation).await?;
                        }
                    }
                }
                anyhow::Ok(())
            }
            .await;
            let mut ack = json!({"type":"clipboard_ack", "id":id, "step":step});
            if let Err(error) = result {
                *clipboard_upload = None;
                ack["error"] = error.to_string().into();
            }
            return Ok(Some(Message::Text(ack.to_string().into())));
        }
        "ping" => {
            let id = value.get("id").and_then(|id| id.as_u64());
            anyhow::ensure!(id.is_some(), "invalid ping id");
            return Ok(Some(Message::Text(
                json!({"type":"pong","id":id}).to_string().into(),
            )));
        }
        "clipboard_cancel" => {
            *clipboard_upload = None;
        }
        "clipboard_get" => {
            let content = state.backend.clipboard_read().await?;
            return Ok(Some(Message::Text(
                json!({"type":"clipboard","text":content})
                    .to_string()
                    .into(),
            )));
        }
        "clipboard_set" => {
            let content = value
                .get("text")
                .and_then(|text| text.as_str())
                .unwrap_or_default();
            anyhow::ensure!(
                content.len() <= backend::MAX_CLIPBOARD_BYTES,
                "clipboard too large"
            );
            let result =
                crate::clipboard::write_text(state.backend.as_ref(), content, &value).await;
            if let Some(id) = value["id"].as_u64() {
                let mut ack = json!({"type":"clipboard_ack","id":id,"step":value["step"]});
                if let Err(error) = result {
                    ack["error"] = error.to_string().into();
                }
                return Ok(Some(Message::Text(ack.to_string().into())));
            }
            result?;
        }
        "restore_display" if state.uses_viewport() => {
            state.displays.restore();
        }
        "resize" => {
            if state.uses_viewport()
                && (value["viewport"] != true
                    || state.backend.paused()
                    || state.backend.lock_screen_epoch().is_some())
            {
                let status = json!({"type":"viewport","id":value["id"],"error":"请先解锁桌面并选择适应窗口"});
                return Ok(Some(Message::Text(status.to_string().into())));
            }
            let width = value.get("width").and_then(|v| v.as_u64()).unwrap_or(0);
            let height = value.get("height").and_then(|v| v.as_u64()).unwrap_or(0);
            let resolution = DisplayMode {
                width: u32::try_from(width).map_err(|_| anyhow::anyhow!("invalid dimensions"))?,
                height: u32::try_from(height).map_err(|_| anyhow::anyhow!("invalid dimensions"))?,
                scale: match value.get("scale") {
                    None => 1.0,
                    Some(value) => value
                        .as_f64()
                        .ok_or_else(|| anyhow::anyhow!("invalid desktop scale"))?,
                },
            };
            let result = state
                .displays
                .resize(state.output.as_deref(), resolution, state.config.fps)
                .await;
            if let (Some(video), Ok(actual)) = (video, &result) {
                video.resizing((actual.width, actual.height));
            }
            if state.uses_viewport() {
                let mut status = json!({"type":"viewport","id":value["id"]});
                match result {
                    Ok(actual) => {
                        status["width"] = actual.width.into();
                        status["height"] = actual.height.into();
                        status["scale"] = actual.scale.into();
                    }
                    Err(error) => status["error"] = error.to_string().into(),
                }
                return Ok(Some(Message::Text(status.to_string().into())));
            }
            result?;
        }
        "video_flow" => anyhow::bail!("unsupported scheduling strategy"),
        "audio" => {
            audio.take();
            if value.get("enabled").and_then(|value| value.as_bool()) == Some(true) {
                anyhow::ensure!(state.config.audio, "audio disabled");
                anyhow::ensure!(
                    source.is_some()
                        && state.audio.available()
                        && !state.backend.audio_paused()
                        && !state.backend.is_stopped(),
                    "audio unavailable"
                );
                *audio = Some(state.audio.start(AudioFormat::Pcm)?);
            }
        }
        _ => {
            let input: InputCommand = serde_json::from_value(value)?;
            input.validate()?;
            timeout(
                Duration::from_millis(500),
                state.backend.input().send(input),
            )
            .await??;
        }
    }
    Ok(None)
}

pub(super) fn error_message(message: &str) -> Message {
    Message::Text(json!({"type":"error","message":message}).to_string().into())
}
