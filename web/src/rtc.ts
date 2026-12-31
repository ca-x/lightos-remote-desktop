// The desktop socket authenticates signaling. No external STUN, TURN or media service.
import { InputChannels } from "./input-channel";
import { ReceiverStats } from "./rtc-stats";
type Send = (command: Record<string, unknown>) => boolean;
interface Hooks {
  backend?: string;
  display?: {width:number; height:number; clock:number};
  send: Send;
  controlActive(): boolean;
  translate: (text: string) => string;
  frame(video: HTMLVideoElement | VideoFrame, codec: string, backend: string, width: number, height: number, embedded: boolean): void;
  failed(retryAVC: boolean): void;
  audioFailed(): void;
}

// Probe the actual AVC receive path instead of assuming that a browser's
// conservative default SDP level describes its hardware. A rejected change
// must leave the unmodified browser offer available for older peers.
async function receiveOffer(offer: RTCSessionDescriptionInit, display: Hooks["display"]) {
  if (!display || !offer.sdp || !navigator.mediaCapabilities?.decodingInfo) return offer;
  const {width, height, clock} = display;
  if (clock < 1 || clock > 1000 || width < 320 || height < 200) return offer;
  const profiles = [...new Set(Array.from(offer.sdp.matchAll(/profile-level-id=((?:42e0|42c0|4d00)[a-f0-9]{2})\b/gi), m=>m[1]))];
  const verified = new Map<string,string>();
  await Promise.all(profiles.map(async id=>{
    const level = parseInt(id.slice(4), 16);
    if (level >= 52) return;
    const high = id.slice(0,4)+"34";
    const video = {contentType:"video/H264;packetization-mode=1;profile-level-id="+high,
      width, height, framerate:clock, bitrate:Math.min(50000000,Math.round(width*height*clock*0.12))};
    // Probe a valid level 5.2 picture if the source exceeds its MB/s budget.
    const blocks = (w:number,h:number)=>Math.ceil(w/16)*Math.ceil(h/16);
    const limit = Math.min(36864, Math.floor(2073600/clock));
    if (blocks(width,height) > limit) {
      let low=0, upper=Math.floor(width/2);
      while(low < upper) {
        const mid=Math.ceil((low+upper)/2);
        if (blocks(2*mid,2*Math.floor(mid*height/width))<=limit) low=mid;
        else upper=mid-1;
      }
      video.width=2*low;
      video.height=2*Math.floor(low*height/width);
    }
    const info = await navigator.mediaCapabilities.decodingInfo({type:"webrtc",video}).catch(()=>null);
    if (info?.supported && info.smooth) verified.set(id,high);
  }));
  if (!verified.size) return offer;
  const sdp = offer.sdp.replace(/profile-level-id=([a-f0-9]{6})\b/gi,
    (entry,id)=>verified.has(id) ? "profile-level-id="+verified.get(id) : entry);
  return {...offer,sdp};
}

export class DesktopPeer {
  private pc: RTCPeerConnection;
  private video = document.createElement("video");
  private sink = document.createElement("audio");
  private source?: MediaStreamAudioSourceNode;
  private closed = false;
  private codec = "";
  private backend = "";
  private width = 0;
  private height = 0;
  private embedded = false;
  private timeout = 0;
  private stalled = 0;
  private disconnectedAt = 0;
  private packets = 0;
  private canRefresh = false;
  private idleFeedback = false;
  private reportedFrame = 0;
  private lastFrame = 0;
  private lossCheck?: number;
  private missingRtp = 0;
  private repairAt = -Infinity;
  private repairedFrame = -1;
  private repairDelay = 320;
  private opus = false;
  playing = false;
  mediaRtt?: number;
  metrics = "";
  private previousRtx = 0;
  readonly receiverStats: ReceiverStats;
  readonly input?: InputChannels;

  constructor(private hooks: Hooks, private id: number, private preference: "auto" | "h265" | "h264", audio: boolean, channels = false) {
    this.receiverStats = new ReceiverStats(hooks.translate);
    this.pc = new RTCPeerConnection({iceServers: [], bundlePolicy: "max-bundle"});
    if (channels && typeof this.pc.createDataChannel === "function") {
      try { this.input = new InputChannels(this.pc, this.id, hooks.send); }
      catch { /* Leave the authenticated WebSocket in control. */ }
    }
    this.video.muted = this.sink.muted = true;
    this.video.playsInline = true;
    this.pc.onconnectionstatechange = () => {
      if (this.closed) return;
      const state = this.pc.connectionState;
      clearTimeout(this.stalled);
      if (state === "failed" || state === "closed") this.fail();
      else if (state === "disconnected") {
        this.disconnectedAt ||= performance.now();
        this.stalled = window.setTimeout(this.checkDisconnect, 2400);
      } else if (state === "connected" && this.disconnectedAt) {
        const missed = this.lastFrame <= this.disconnectedAt;
        this.disconnectedAt = 0;
        this.noPictureSince = 0;
        if (missed && this.playing && this.canRefresh && !document.hidden) {
          this.hooks.send({type:"rtc_refresh",id:this.id});
        }
      }
    };
    this.pc.ontrack = ({track}) => {
      if (this.closed) return;
      if (track.kind === "audio") {
        this.sink.srcObject = new MediaStream([track]);
        return;
      }
      track.onended = () => this.fail();
      if (!this.readFrames(track)) this.playVideo(track);
    };
    this.timeout = window.setTimeout(() => this.fail(), 6500);
    void this.offer(audio).catch(() => this.fail());
  }
  private checkDisconnect = () => {
    if (this.closed || this.pc.connectionState !== "disconnected") return;
    // If both paths went silent, a TCP fallback is also waiting for recovery.
    // Give established ICE a bounded chance to resume without losing the peer.
    // Keep the normal failover deadline for an isolated UDP outage.
    if (this.playing && !this.hooks.controlActive() && performance.now() - this.disconnectedAt < 12_000) {
      this.stalled = window.setTimeout(this.checkDisconnect, 500);
      return;
    }
    this.fail();
  };
  private async offer(audio: boolean) {
    const transceiver = this.pc.addTransceiver("video", {direction:"recvonly"});
    if (this.preference === "h264") {
      // Also constrain the SDP for hosts that predate video_codec.
      const formats = RTCRtpReceiver.getCapabilities("video")?.codecs.filter(c => c.mimeType.toLowerCase() !== "video/h265");
      if (!formats?.length || !transceiver.setCodecPreferences) throw Error("Cannot restrict the retry to AVC");
      transceiver.setCodecPreferences(formats);
    }
    if (audio) this.pc.addTransceiver("audio", {direction:"recvonly"});
    const offer = await this.pc.createOffer();
    if (this.closed) return;
    const upgraded = await receiveOffer(offer,this.hooks.display).catch(()=>offer);
    if (this.closed) return;
    try { await this.pc.setLocalDescription(upgraded); }
    catch (error) {
      if (upgraded === offer || this.closed) throw error;
      await this.pc.setLocalDescription(offer);
    }
    if (!this.closed && !this.hooks.send({type:"rtc_offer",id:this.id,sdp:this.pc.localDescription?.sdp,
      video_codec:this.preference,backend:this.hooks.backend})) this.fail();
  }
  private reader?: ReadableStreamDefaultReader<VideoFrame>;
  private pending?: VideoFrame;
  private paint?: number;
  private show(frame: HTMLVideoElement | VideoFrame) {
    this.hooks.frame(frame, this.codec, this.backend, this.width, this.height, this.embedded);
    this.lastFrame = performance.now();
    this.playing = true;
    clearTimeout(this.timeout);
  }
  private playVideo(track: MediaStreamTrack) {
    if (this.closed) return;
    this.video.srcObject = new MediaStream([track]);
    this.video.requestVideoFrameCallback(this.draw);
    void this.video.play().catch(() => this.fail());
  }
  private stopReader() {
    if (this.paint !== undefined) cancelAnimationFrame(this.paint);
    this.paint = undefined;
    this.pending?.close();
    this.pending = undefined;
    void this.reader?.cancel().catch(()=>{});
    this.reader = undefined;
  }
  private readFrames(track: MediaStreamTrack) {
    // Some browsers expose the track processor only in workers. Keep their
    // native video callback path, also used if a surface cannot be drawn.
    const Processor = (window as unknown as {MediaStreamTrackProcessor?: new (
      opts: {track: MediaStreamTrack; maxBufferSize: number}
    ) => {readable: ReadableStream<VideoFrame>}}).MediaStreamTrackProcessor;
    if (!Processor) return false;
    let reader: ReadableStreamDefaultReader<VideoFrame>;
    try { reader = new Processor({track,maxBufferSize:1}).readable.getReader(); }
    catch { return false; }
    this.reader = reader;
    const fallback = () => {
      if (this.reader !== reader || this.closed) return;
      this.stopReader();
      this.playVideo(track);
    };
    const render = () => {
      this.paint = undefined;
      const frame = this.pending;
      this.pending = undefined;
      if (!frame) return;
      try {
        if (this.closed || this.reader !== reader) return;
        this.show(frame);
        if (this.closed || this.reader !== reader) return;
        // Coalesce only surfaces decoded before the next browser paint.
        // Each animation callback can present a fresh frame, even above 120 Hz.
        this.paint = requestAnimationFrame(() => {
          this.paint = undefined;
          if (this.pending) render();
        });
      } catch { fallback(); }
      finally { frame.close(); }
    };
    void (async () => {
      try {
        while (!this.closed && this.reader === reader) {
          const {done,value} = await reader.read();
          if (done) break;
          if (this.closed || this.reader !== reader) { value.close(); break; }
          // Only coalesce decoded surfaces, never predictive input packets.
          this.pending?.close();
          this.pending = value;
          if (this.paint === undefined) {
            if (!this.playing || !document.hidden) render();
            else this.paint = requestAnimationFrame(render);
          }
        }
      } catch { /* playVideo retries the same authorized track */ }
      finally { fallback(); reader.releaseLock(); }
    })();
    return true;
  }
  private draw = () => {
    if (this.closed) return;
    try {
      this.show(this.video);
      this.video.requestVideoFrameCallback(this.draw);
    } catch { this.fail(); }
  };
  private receivedTimestamp(): number | undefined {
    try {
      const rx = this.pc.getReceivers().find(r => r.track.kind === "video");
      const sources = rx?.getSynchronizationSources?.();
      if (sources?.length === 1 && Number.isInteger(sources[0].rtpTimestamp)) return sources[0].rtpTimestamp;
    } catch { /* Optional browser statistic. Keep native RTCP recovery. */ }
  }
  private requestRepair() {
    const now = performance.now();
    if (!this.closed && this.playing && this.canRefresh && !document.hidden &&
        this.pc.connectionState === "connected" && !this.pending && now - this.repairAt >= 950 &&
        this.hooks.send({type:"rtc_refresh",id:this.id})) {
      this.repairAt = now;
      this.repairedFrame = this.lastFrame;
    }
  }
  // A completely missing terminal frame may have no NACK at all. Compare
  // timestamps after normal retransmissions have had a chance to arrive.
  private checkProgress(rtp: unknown, idle: boolean) {
    if (!this.playing || !this.canRefresh || document.hidden || typeof rtp !== "number" ||
        !Number.isInteger(rtp) || rtp < 0 || rtp > 0xffffffff) return;
    this.missingRtp = rtp;
    if (this.lossCheck !== undefined) return;
    const delay = this.repairDelay;
    // The host already observed a quiet interval. Allow late presentation
    // but do not make a stalled viewer wait for a whole second interval.
    const wait = idle ? Math.max(50,delay - (performance.now() - this.lastFrame)) : delay;
    this.lossCheck = window.setTimeout(() => {
      this.lossCheck = undefined;
      if (this.closed || document.hidden || performance.now() - this.lastFrame < delay - 5 ||
          (idle && this.repairedFrame === this.lastFrame)) return;
      const received = this.receivedTimestamp();
      if (received === undefined) return;
      const behind = (this.missingRtp - received) >>> 0;
      if (behind > 0 && behind < 0x80000000) this.requestRepair();
    }, wait);
  }
  // Piggyback on the stats cadence without per-frame acknowledgements.
  private reportIdleFrame() {
    if (!this.idleFeedback || !this.playing || document.hidden || this.pending ||
        this.pc.connectionState !== "connected" || this.reportedFrame === this.lastFrame ||
        performance.now() - this.lastFrame < 400) return;
    const rtp = this.receivedTimestamp();
    if (rtp !== undefined && this.hooks.send({type:"rtc_presented", id:this.id, rtp})) {
      this.reportedFrame = this.lastFrame;
    }
  }
  receive(value: Record<string, unknown>) {
    if (this.closed || value.id !== this.id) return;
    switch(value.type) {
      case "rtc_input_ack":
        this.input?.acknowledge(Number(value.seq));
        break;
      case "rtc_answer":
        this.canRefresh = value.picture_refresh === true;
        this.idleFeedback = value.idle_feedback === true;
        this.codec = value.codec === "h265" ? "H.265" : "H.264";
        this.backend = String(value.backend);
        this.opus = value.opus === true;
        void this.pc.setRemoteDescription({type:"answer", sdp:String(value.sdp)}).catch(() => this.fail());
        break;
      case "rtc_frame":
        this.width = Number(value.source_width);
        this.height = Number(value.source_height);
        this.embedded = value.cursor_embedded === true;
        break;
      case "rtc_checkpoint": this.checkProgress(value.rtp,value.idle === true); break;
      case "rtc_stats": {
        this.reportIdleFrame();
        const kbps = Math.round(Number(value.bps) / 1000);
        const loss = typeof value.loss === "number" ? (value.loss * 100).toFixed(1)+"%" : "--";
        const retransmits = Number(value.retransmits);
        const count = Number(value.packets)-this.packets;
        const ratio = count>0 ? ((retransmits-this.previousRtx)*100/count).toFixed(1)+"%" : "—";
        this.previousRtx = retransmits;
        const rtt = typeof value.rtt_ms === "number" && value.rtt_ms >= 0 ? value.rtt_ms : undefined;
        this.mediaRtt = rtt;
        this.repairDelay = Math.max(320,Math.min(900,2*(rtt ?? 0)+100));
        void this.receiverStats.poll(this.pc,rtt,Number(value.loss??1),this.hasAudio,()=>{
          if (!this.closed && this.preference==="auto" && this.codec==="H.265") this.fail();
        }, () => {
          if (performance.now() - this.lastFrame > 700) this.requestRepair();
        });
        this.metrics = "WebRTC · " + this.codec + " · " + kbps + " kbps · RTT " + (value.rtt_ms??"—") + " ms\n" + this.hooks.translate("Loss") + " " + loss + " · " + this.hooks.translate("Retransmissions") + " " + ratio;
        // A static desktop has no packets. Only time out if media keeps arriving without a decoded frame.
        const packets = Number(value.packets);
        if (this.playing && !document.hidden && packets > this.packets && performance.now()-this.lastFrame > 4500 && this.packets > 0) {
          if (this.noPictureSince && performance.now() - this.noPictureSince > 2300) this.fail();
          else this.noPictureSince ||= performance.now();
        } else this.noPictureSince = 0;
        this.packets = packets;
        break;
      }
      case "rtc_audio_failed": this.hooks.audioFailed(); break;
      case "rtc_stopped": this.fail(); break;
    }
  }
  private noPictureSince = 0;
  useAudio(context: AudioContext) {
    if (!this.playing || !this.opus || !(this.sink.srcObject instanceof MediaStream)) return false;
    try {
      this.source = context.createMediaStreamSource(this.sink.srcObject);
      this.source.connect(context.destination);
      void this.sink.play().catch(() => { if (this.source) this.hooks.audioFailed(); });
      return this.hooks.send({type:"rtc_audio",id:this.id,enabled:true});
    } catch { this.stopAudio(); return false; }
  }
  get hasAudio() { return !!this.source; }
  stopAudio() {
    if (!this.source) return;
    this.source.disconnect();
    this.source = undefined;
    this.sink.pause();
    this.hooks.send({type:"rtc_audio",id:this.id,enabled:false});
  }
  private fail() {
    // A rejected HEVC answer can fail before ICE connects. Retry AVC once
    // on WebRTC without changing the saved choice.
    if (!this.closed) this.hooks.failed(this.preference !== "h264" && this.codec === "H.265");
  }
  close(flush = true) {
    if (this.closed) return;
    this.closed = true;
    this.stopReader();
    this.stopAudio();
    clearTimeout(this.timeout);
    clearTimeout(this.stalled);
    clearTimeout(this.lossCheck);
    this.input?.stop(flush);
    this.pc.close();
    this.video.srcObject = this.sink.srcObject = null;
    this.hooks.send({type:"rtc_stop",id:this.id});
  }
}
