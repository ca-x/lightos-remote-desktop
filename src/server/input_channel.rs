//! Sequence the two negotiated streams and any WebSocket retries in the
//! authenticated socket's existing input task. No other command is accepted.
use super::*;
use std::collections::VecDeque;

/// Keep validated input typed through the shared coalescing and clipboard
/// gates. Only signaling and other socket messages need a JSON tree.
pub(super) enum Incoming {
    Input(InputCommand),
    Socket(Message),
}

impl Incoming {
    pub fn socket(message: Message) -> Self {
        if let Message::Text(text) = &message
            && text.len() <= 96 * 1024
            && let Ok(command) = serde_json::from_str::<InputCommand>(text)
            && command.validate().is_ok()
        {
            return Self::Input(command);
        }
        Self::Socket(message)
    }
}

#[derive(Clone)]
pub(super) struct Sender {
    tx: mpsc::Sender<(u64, u16, Vec<u8>)>,
    active: Arc<AtomicU64>,
}

impl Sender {
    pub fn activate(&self, id: u64) {
        self.active.store(id, Ordering::Release);
    }
    pub fn deliver(&self, id: u64, stream: u16, bytes: Vec<u8>) {
        // Never stall the media loop. A missing control ACK triggers ordered
        // replay on the owning WebSocket. Motion can drop under congestion.
        let _ = self.tx.try_send((id, stream, bytes));
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Packet {
    id: u64,
    seq: u64,
    motion: u64,
    position: Option<[f64; 2]>,
    command: InputCommand,
}

pub(super) struct Receiver {
    rx: mpsc::Receiver<(u64, u16, Vec<u8>)>,
    active: Arc<AtomicU64>,
    ack: watch::Sender<(u64, u64)>,
    id: u64,
    epoch: u64,
    seq: u64,
    motion: u64,
    future: Option<Packet>,
    ordered: VecDeque<InputCommand>,
    acknowledge: bool,
}

pub(super) fn pair() -> (Sender, Receiver, watch::Receiver<(u64, u64)>) {
    let (tx, rx) = mpsc::channel(96);
    let (ack, status) = watch::channel((0, 0));
    let active = Arc::new(AtomicU64::new(0));
    (
        Sender {
            tx,
            active: active.clone(),
        },
        Receiver {
            rx,
            active,
            ack,
            id: 0,
            epoch: 0,
            seq: 0,
            motion: 0,
            future: None,
            ordered: VecDeque::new(),
            acknowledge: false,
        },
        status,
    )
}

impl Receiver {
    fn accept(&mut self, packet: Packet, stream: Option<u16>) {
        let movement = matches!(packet.command, InputCommand::Move { .. });
        if self.id == 0
            || packet.id != self.id
            || packet.command.validate().is_err()
            || stream.is_some_and(|s| s != if movement { 2 } else { 0 })
            || !matches!(
                packet.command,
                InputCommand::Move { .. }
                    | InputCommand::Pen { .. }
                    | InputCommand::Button { .. }
                    | InputCommand::Key { .. }
                    | InputCommand::Scroll { .. }
                    | InputCommand::Chord { .. }
                    | InputCommand::Release
            )
        {
            return;
        }
        if movement {
            if packet.seq < self.seq || packet.motion <= self.motion {
                return;
            }
            if packet.seq > self.seq {
                // An unordered drag can arrive ahead of its button-down.
                if self
                    .future
                    .as_ref()
                    .is_none_or(|m| m.motion < packet.motion)
                {
                    self.future = Some(packet);
                }
            } else {
                self.motion = packet.motion;
                self.ordered.push_back(packet.command);
            }
            return;
        }
        self.acknowledge = true;
        if self.seq.checked_add(1) != Some(packet.seq) {
            return;
        }
        if packet.motion > self.motion {
            let Some([x, y]) = packet.position else {
                return;
            };
            let position = InputCommand::Move { x, y };
            if position.validate().is_err() {
                return;
            }
            self.ordered.push_back(position);
            self.motion = packet.motion;
        }
        self.seq = packet.seq;
        self.ordered.push_back(packet.command);
        if self.future.as_ref().is_some_and(|m| m.seq <= self.seq) {
            let next = self.future.take().unwrap();
            self.accept(next, Some(2));
        }
    }

    // The WebSocket owns the lifetime and is the only source of offers,
    // barriers and fallback envelopes. Never treat SCTP payloads as signaling.
    pub async fn next(
        &mut self,
        reader: &mut (impl Stream<Item = Result<Message, axum::Error>> + Unpin),
        scope: &ClipboardInput,
    ) -> Option<Incoming> {
        loop {
            if scope.stop.is_cancelled() {
                return None;
            }
            if self.id != 0 && !frame_privacy_current(scope.backend.as_ref(), self.epoch) {
                self.reset(0, 0);
            }
            if let Some(command) = self.ordered.pop_front() {
                // accept() validated the command and any recovered position.
                return Some(Incoming::Input(command));
            }
            if std::mem::take(&mut self.acknowledge) {
                self.ack.send_replace((self.id, self.seq));
            }
            tokio::select! {
                _ = scope.stop.cancelled() => return None,
                Some((id,stream,bytes)) = self.rx.recv() => {
                    if id == self.id && id == self.active.load(Ordering::Acquire)
                        && let Ok(packet) = serde_json::from_slice(&bytes) {
                        self.accept(packet,Some(stream));
                    }
                }
                item = reader.next() => {
                    let message = Incoming::socket(item?.ok()?);
                    if let Incoming::Socket(Message::Text(text)) = &message && text.len() <= 96 * 1024
                        && let Ok(mut value) = serde_json::from_str::<serde_json::Value>(text)
                    {
                        let id = value["id"].as_u64().unwrap_or(0);
                        match value["type"].as_str() {
                            Some("rtc_offer") if id > self.id && id <= 9_007_199_254_740_991 => {
                                self.reset(id,scope.backend.privacy_epoch());
                            }
                            Some("rtc_input") => {
                                if text.len() <= 4608
                                    && let Some(packet) = value.get_mut("packet")
                                    && let Ok(packet) = serde_json::from_value(packet.take()) {
                                    self.accept(packet,None);
                                }
                                continue;
                            }
                            Some("rtc_input_end") => {
                                if self.id == id {self.reset(0,0)}
                                continue;
                            }
                            Some("rtc_stop") if self.id == id => self.reset(0,0),
                            _=>{}
                        }
                    }
                    return Some(message);
                }
            }
        }
    }
    fn reset(&mut self, id: u64, epoch: u64) {
        self.id = id;
        self.epoch = epoch;
        self.seq = 0;
        self.motion = 0;
        self.ordered.clear();
        self.future = None;
        self.acknowledge = false;
    }
}
