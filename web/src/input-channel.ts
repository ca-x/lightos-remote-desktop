type Command = Record<string, unknown>;
type Packet = {
  id: number;
  seq: number;
  motion: number;
  command: Command;
  position?: [number, number];
};

const reliable = new Set(["pen", "button", "key", "scroll", "chord", "release"]);
const barrier = new Set(["text", "lock_screen_text", "resize", "restore_display", "rtc_stop"]);

// Channel IDs are negotiated out of band. Only input travels on SCTP. The
// desktop WebSocket stays authoritative for confirmation, fallback and lease.
export class InputChannels {
  private control: RTCDataChannel;
  private pointer: RTCDataChannel;
  private ended = false;
  private started = false;
  private seq = 0;
  private motion = 0;
  private position?: [number, number];
  private pending = new Map<number, Packet>();
  private watchdog = 0;
  private settle = 0;

  constructor(pc: RTCPeerConnection, private id: number, private send: (command: Command) => boolean) {
    this.control = pc.createDataChannel("control", {negotiated: true, id: 0, ordered: true});
    this.pointer = pc.createDataChannel("motion", {negotiated: true, id: 2, ordered: false, maxRetransmits: 0});
    for (const path of [this.control, this.pointer]) {
      path.onclose = path.onerror = () => this.stop(true);
    }
  }

  get active() {
    return !this.ended && this.control.readyState === "open" && this.pointer.readyState === "open";
  }

  acknowledge(seq: number) {
    if (!Number.isSafeInteger(seq) || seq > this.seq || this.ended) return;
    const oldest = this.pending.keys().next().value;
    if (oldest === undefined || seq < oldest) return;
    for (const n of this.pending.keys()) if (n <= seq) this.pending.delete(n);
    clearTimeout(this.watchdog);
    if (this.pending.size) this.arm();
  }

  private arm() {
    this.watchdog = window.setTimeout(() => this.stop(true), 360);
  }

  private replay() {
    // Reuse the exact same sequence numbers. An ACK can be in flight when
    // keyboard focus changes or the data transport fails.
    for (const packet of this.pending.values()) {
      if (!this.send({type: "rtc_input", packet})) return false;
    }
    this.pending.clear();
    clearTimeout(this.watchdog);
    return true;
  }

  private finalPosition() {
    clearTimeout(this.settle);
    this.settle = 0;
    if (!this.position) return;
    const [x, y] = this.position;
    this.send({type: "rtc_input", packet: {id: this.id, seq: this.seq, motion: this.motion, command: {type: "move", x, y}}});
  }

  // Return undefined for commands which should use the original WebSocket.
  route(command: Command): boolean | undefined {
    if (this.ended) return;
    const type = String(command.type);
    if (!this.active) {
      if (this.started) this.stop(true);
      return;
    }
    if (type !== "move" && !reliable.has(type)) {
      if (this.started && (barrier.has(type) || type.startsWith("clipboard_"))) {
        if (!this.replay()) return false;
        if (this.settle) this.finalPosition();
      }
      return;
    }
    this.started = true;
    const move = type === "move";
    const path = move ? this.pointer : this.control;
    if (this.pending.size >= 48 || path.bufferedAmount > 16384) {
      this.stop(true);
      return;
    }
    clearTimeout(this.settle);
    this.settle = 0;
    if (move) {
      this.motion++;
      this.position = [Number(command.x), Number(command.y)];
    } else {
      this.seq++;
    }
    const packet: Packet = {id: this.id, seq: this.seq, motion: this.motion, command};
    if (!move) {
      packet.position = this.position;
      this.pending.set(this.seq, packet);
      if (this.pending.size === 1) this.arm();
    } else {
      // Repair a lost final position once the pointer stops, without waiting
      // for retransmission of any intermediate locations.
      this.settle = window.setTimeout(() => this.finalPosition(), 100);
    }
    try {
      path.send(JSON.stringify(packet));
    } catch {
      return this.stop(true);
    }
    // A blur/page hide may be the final event before JS is suspended.
    if (type === "release") {
      this.position = undefined;
      return this.replay();
    }
    return true;
  }

  stop(flush: boolean) {
    if (this.ended) return false;
    this.ended = true;
    clearTimeout(this.watchdog);
    clearTimeout(this.settle);
    for (const channel of [this.control, this.pointer]) channel.onclose = channel.onerror = null;
    if (!flush || !this.started) {
      this.pending.clear();
      return false;
    }
    if (!this.replay()) return false;
    if (this.settle) this.finalPosition();
    return this.send({type: "rtc_input_end", id: this.id});
  }
}
