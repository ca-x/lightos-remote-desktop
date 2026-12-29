// Fields are optional even on browsers with getStats(). Never infer acceleration
// from the codec name or an advertised decoder.
type Sample = RTCInboundRtpStreamStats & {
  powerEfficientDecoder?: boolean; decoderImplementation?: string;
  freezeCount?: number; totalFreezesDuration?: number;
  estimatedPlayoutTimestamp?: number;
};
const show = (n?: number, digits=1) => n != null && Number.isFinite(n) ? n.toFixed(digits) : "—";
// The WebRTC implementation string is optional and browser-specific.
// Treat wrappers, codec names, energy hints and mixed fallbacks as unknown.
function decoderState(name: string) {
  const implementation = /^ExternalDecoder \(([^()]+)\)$/.exec(name)?.[1] ?? name;
  switch (implementation) {
    case "D3D11VideoDecoder": case "D3D12VideoDecoder":
    case "VaapiVideoDecoder": case "V4L2VideoDecoder":
      return "Hardware decoder";
    case "OpenH264": case "OpenH264Decoder": case "libvpx": case "libaom": case "dav1d":
      return "Software decoder";
    default:
      return "Acceleration unknown";
  }
}
export class ReceiverStats {
  constructor(private translate: (text:string) => string) {}
  private last?: Sample;
  private lastAudio?: Sample;
  private running = false;
  private targets = new WeakMap<RTCRtpReceiver, number>();
  private overloaded = 0;
  private stableSamples = 0;
  reducePixels = false;
  private capability = "";
  private hint = "";
  private revision = 0;
  private clearStream() {
    this.revision++;
    this.last = this.lastAudio = undefined;
    this.capability = this.hint = this.details = "";
    this.overloaded = this.stableSamples = this.bps = this.jitterMs = 0;
    this.reducePixels = false;
  }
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
        this.hint = " · " + this.translate(info.powerEfficient ? "Likely power efficient" : "Unlikely power efficient");
    } catch { /* Optional WebRTC capability queries are not universal. */ }
  }
  bps = 0;
  jitterMs = 0;
  loss=0;
  async poll(pc: RTCPeerConnection, reportedRtt: number | undefined, loss: number, audioEnabled: boolean, overload: () => void, repair?: () => void) {
    this.loss=Number.isFinite(loss) && loss<1 ? loss : 0;
    if (this.running || document.hidden) return;
    this.running = true;
    try {
      const receiver = pc.getReceivers().find(r=>r.track.kind==="video");
      if (!receiver) return this.clearStream();
      const report = await pc.getStats();
      if (pc.connectionState === "closed") return this.clearStream();
      let row: Sample|undefined, audio: Sample|undefined;
      report.forEach(item=>{
        if (item.type !== "inbound-rtp") return;
        const kind = item.kind ?? item.mediaType;
        // Old SSRCs may remain in the report with a larger lifetime byte count.
        if (kind === "video" && (!item.trackIdentifier || item.trackIdentifier === receiver.track.id)) {
          const recent = item.lastPacketReceivedTimestamp ?? 0;
          const prior = row?.lastPacketReceivedTimestamp ?? 0;
          if (!row || recent > prior || (recent === prior && item.bytesReceived > (row.bytesReceived ?? 0))) row = item;
        }
        if (kind === "audio" && (!audio || item.bytesReceived > (audio.bytesReceived ?? 0))) audio = item;
      });
      if (!row) return this.clearStream();
      if (this.last && (this.last.ssrc !== row.ssrc || this.last.codecId !== row.codecId ||
          row.timestamp < this.last.timestamp || Number(row.bytesReceived) < Number(this.last.bytesReceived))) this.clearStream();
      const v = row, prev = this.last, prevAudio = this.lastAudio;
      this.lastAudio = audioEnabled ? audio : undefined;
      this.last = v;
      if (!prev || v.ssrc !== prev.ssrc || v.timestamp <= prev.timestamp) return;
      const ms = v.timestamp-prev.timestamp;
      const frames = Number(v.framesDecoded)-Number(prev.framesDecoded);
      // Distinguish a missing reference from an idle screen. Let native PLI
      // and FIR take precedence if the browser already requested a keyframe.
      if (frames === 0 && ms >= 600 && ms < 2400 &&
          Number(v.packetsReceived) - Number(prev.packetsReceived) >= 4 &&
          (Number(v.nackCount) > Number(prev.nackCount) || Number(v.packetsLost) > Number(prev.packetsLost)) &&
          v.pliCount === prev.pliCount && v.firCount === prev.firCount) repair?.();
      const fps = frames*1000/ms;
      const decode = frames>0 ? (Number(v.totalDecodeTime)-Number(prev.totalDecodeTime))*1000/frames : NaN;
      const count = Number(v.jitterBufferEmittedCount)-Number(prev.jitterBufferEmittedCount);
      const buffer = count>0 ? (Number(v.jitterBufferDelay)-Number(prev.jitterBufferDelay))*1000/count : NaN;
      const dropped = Number(v.framesDropped)-Number(prev.framesDropped);
      this.bps = (Number(v.bytesReceived)-Number(prev.bytesReceived))*8000/ms;
      this.jitterMs = Number(v.jitter)*1000;
      const t = this.translate;
      const decoder = v.decoderImplementation?.trim() ?? "";
      const power = v.powerEfficientDecoder === true ? t("Power efficient") :
        v.powerEfficientDecoder === false ? t("Not power efficient") : "";
      // getStats retains the last inbound audio record while the audio track is muted.
      const skew = audioEnabled && audio && prevAudio && audio.ssrc === prevAudio.ssrc &&
        Number(audio.packetsReceived) > Number(prevAudio.packetsReceived) &&
        typeof v.estimatedPlayoutTimestamp === "number" && typeof audio.estimatedPlayoutTimestamp === "number"
        ? v.estimatedPlayoutTimestamp - audio.estimatedPlayoutTimestamp : NaN;
      this.details = [
        [decoder || t("Decoder unknown"), t(decoderState(decoder)), power].filter(Boolean).join(" · ") + (power ? "" : this.hint),
        (frames === 0 ? t("No decoded frames this interval") : t("Decoded")+" " + show(fps) + " FPS · " + show(decode) + " ms") + " · "+t("Dropped frames")+" " + show(dropped,0),
        t("Jitter")+" " + show(this.jitterMs) + " ms · "+t("Buffer")+" " + show(buffer) + " ms",
        t("Browser freezes")+" " + show(v.freezeCount,0) + " · " + show(v.totalFreezesDuration,2) + " s",
        ...(frames > 0 && Number.isFinite(skew) ? [t("A/V offset")+" " + show(skew) + " ms"] : []),
      ].join("\n");
      // A saturated decoder may only produce one or two pictures while
      // many complete frames arrive. An idle screen or a missing reference
      // with no decoded pictures is not a reason to resize.
      const received = Number(v.framesReceived)-Number(prev.framesReceived);
      const severe = frames>0 && frames<5 && received>=5 && dropped>=4;
      if ((frames>=5 || severe) && ms<3000) {
        if (frames>=5) void this.inspect(pc,report,v,fps);
        const pressured = decode*fps>850 || dropped>Math.max(3,frames/5);
        if (Number.isFinite(this.jitterMs)) {
          const rtt = reportedRtt ?? 0;
          const stable = rtt < 35 && this.loss < 0.01 && this.jitterMs < 8;
          const adaptive = pressured || stable ? 0 : Math.min(70,Math.round(this.jitterMs*1.5+Math.min(15,rtt/10)));
          // Encoder and packet pacing variation also shows up as RTP jitter.
          // On a short, lossless video-only path avoid adding it a second
          // time to the browser's own playout delay. Leave A/V sync alone.
          const interactive = !audioEnabled && reportedRtt !== undefined && rtt < 25 && loss === 0 && this.jitterMs < 30 &&
            dropped === 0 && Number.isFinite(v.packetsLost) && v.packetsLost === prev.packetsLost &&
            Number.isFinite(v.nackCount) && v.nackCount === prev.nackCount &&
            v.pliCount === prev.pliCount && v.firCount === prev.firCount;
          for (const track of pc.getReceivers()) {
            // Video jitter must not override the audio receiver's native
            // playout policy, especially while large keyframes arrive.
            if (track !== receiver || track.track.kind !== "video" || !("jitterBufferTarget" in track)) continue;
            const target = interactive ? 0 : adaptive;
            const previous = this.targets.get(track);
            if (previous !== undefined && (target === previous || (target > 0 && Math.abs(target - previous) < 8))) continue;
            try { track.jitterBufferTarget = target; this.targets.set(track,target); } catch { /* browser managed */ }
          }
        }
        const recovering = Number(v.packetsLost)>Number(prev.packetsLost) ||
          Number(v.nackCount)>Number(prev.nackCount) || Number(v.pliCount)>Number(prev.pliCount) ||
          Number(v.firCount)>Number(prev.firCount);
        this.overloaded = pressured && dropped>1 && !recovering && loss<0.01 && this.jitterMs<12 ? this.overloaded+1 : 0;
        // Don't resize on a single decode spike or while recovering packet loss.
        // Require sustained healthy playback before restoring the full viewport.
        if (this.overloaded >= 4) {
          this.reducePixels = true;
          this.stableSamples = 0;
          overload();
        } else if (this.reducePixels) {
          this.stableSamples = pressured || recovering || loss>=0.01 ? 0 : this.stableSamples + 1;
          if (this.stableSamples >= 15) this.reducePixels = false;
        }
      } else this.overloaded = this.stableSamples = 0;
    } catch { this.clearStream(); /* A stats failure must never stop the desktop. */ }
    finally { this.running=false; }
  }
}
