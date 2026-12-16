// Fields are optional even on browsers with getStats(). Never infer acceleration
// from the codec name or an advertised decoder.
type Sample = RTCInboundRtpStreamStats & {
  powerEfficientDecoder?: boolean; decoderImplementation?: string;
  freezeCount?: number; totalFreezesDuration?: number;
};
const show = (n?: number, digits=1) => n != null && Number.isFinite(n) ? n.toFixed(digits) : "—";
export class ReceiverStats {
  private last?: Sample;
  private running = false;
  private target?: number;
  private overloaded = 0;
  private capability = "";
  private hint = "";
  private revision = 0;
  details = "";
  private async inspect(pc: RTCPeerConnection, report: RTCStatsReport, video: Sample, fps: number) {
    const codec = report.get(video.codecId ?? "");
    if (!navigator.mediaCapabilities?.decodingInfo || !codec || !video.frameWidth || !video.frameHeight || fps < 1) return;
    const framerate = Math.ceil(fps/15)*15;
    const key = [codec.mimeType, codec.sdpFmtpLine,video.frameWidth,video.frameHeight,framerate].join("/");
    if (key === this.capability) return;
    this.capability = key;
    const revision = ++this.revision;
    this.hint = "";
    try {
      const info = await navigator.mediaCapabilities.decodingInfo({
        type:"webrtc", video:{contentType:codec.mimeType,width:video.frameWidth,height:video.frameHeight,
          bitrate:Math.max(1,Math.round(this.bps)),framerate,sdpFmtpLine:codec.sdpFmtpLine} as VideoConfiguration,
      } as MediaDecodingConfiguration);
      if (revision === this.revision && pc.connectionState !== "closed" && info.supported)
        this.hint = info.powerEfficient ? " · 预估节能" : " · 预估非节能";
    } catch { /* Optional WebRTC capability queries are not universal. */ }
  }
  bps = 0;
  jitterMs = 0;
  loss=0;
  async poll(pc: RTCPeerConnection, rtt: number, loss: number, overload: () => void) {
    this.loss=Number.isFinite(loss) && loss<1 ? loss : 0;
    if (this.running || document.hidden) return;
    this.running = true;
    try {
      const receiver = pc.getReceivers().find(r=>r.track.kind==="video");
      if (!receiver) return;
      const report = await receiver.getStats();
      if (pc.connectionState === "closed") return;
      let row: Sample|undefined;
      report.forEach(item=>{ if (item.type==="inbound-rtp" && (item.kind??item.mediaType)==="video" && (!row || item.bytesReceived>(row.bytesReceived??0))) row=item; });
      if (!row) return;
      const v = row, prev = this.last;
      this.last = v;
      if (!prev || v.ssrc !== prev.ssrc || v.timestamp <= prev.timestamp) return;
      const ms = v.timestamp-prev.timestamp;
      const frames = Number(v.framesDecoded)-Number(prev.framesDecoded);
      const fps = frames*1000/ms;
      const decode = frames>0 ? (Number(v.totalDecodeTime)-Number(prev.totalDecodeTime))*1000/frames : NaN;
      const count = Number(v.jitterBufferEmittedCount)-Number(prev.jitterBufferEmittedCount);
      const buffer = count>0 ? (Number(v.jitterBufferDelay)-Number(prev.jitterBufferDelay))*1000/count : NaN;
      const dropped = Number(v.framesDropped)-Number(prev.framesDropped);
      this.bps = (Number(v.bytesReceived)-Number(prev.bytesReceived))*8000/ms;
      this.jitterMs = Number(v.jitter)*1000;
      const power = v.powerEfficientDecoder === true ? "节能解码" : v.powerEfficientDecoder === false ? "非节能解码" : "加速未知";
      this.details = [
        [v.decoderImplementation || "解码器未知",power+this.hint].join(" · "),
        "解码 " + show(fps) + " FPS · " + show(decode) + " ms · 丢帧 " + show(dropped,0),
        "抖动 " + show(this.jitterMs) + " ms · 缓冲 " + show(buffer) + " ms",
        "浏览器冻结 " + show(v.freezeCount,0) + " 次 · " + show(v.totalFreezesDuration,2) + " s",
      ].join("\n");
      if (frames>=5 && ms<3000) {
        void this.inspect(pc,report,v,fps);
        const pressured = decode*fps>850 || dropped>Math.max(3,frames/5);
        if ("jitterBufferTarget" in receiver && Number.isFinite(this.jitterMs)) {
          const target = pressured ? 0 : Math.min(70,Math.round(this.jitterMs*1.5+Math.min(15,rtt/10)));
          if (this.target===undefined || Math.abs(target-this.target)>=8) {
            try { receiver.jitterBufferTarget = target; this.target=target; } catch { /* browser managed */ }
          }
        }
        this.overloaded = pressured && dropped>1 && loss<0.01 && this.jitterMs<12 ? this.overloaded+1 : 0;
        if (this.overloaded>=4) overload();
      } else this.overloaded=0;
    } catch { /* A stats failure must never stop the desktop. */ }
    finally { this.running=false; }
  }
}
