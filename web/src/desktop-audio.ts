import audioWorkerUrl from "./audio-worker.js?url";
import audioWorkletUrl from "./audio-worklet.js?url";
import type { DesktopPeer } from "./rtc";

interface AudioHooks {
  generation(): number;
  ready(): boolean;
  blocked(): boolean;
  peer(): DesktopPeer | null;
  send(command: Record<string, unknown>): boolean;
  message(value: string): void;
  updateControls(): void;
  button(): HTMLElement;
  errorMessage(error: unknown): string;
}

// Audio can migrate from RTC to a dedicated socket without rebuilding the
// browser's trusted playback context. Stop cancels every outstanding prepare,
// resume and connection before a new session can receive samples.
export function createDesktopAudio(hooks: AudioHooks) {
  const { send, message, errorMessage, updateControls } = hooks;
  type Timer = ReturnType<typeof setTimeout>;
  const cancelTimer = (timer: Timer | null) => { if (timer !== null) clearTimeout(timer); };
  const sources = new Set<AudioBufferSourceNode>();
  let audioAvailable = false;
  let audioContext: AudioContext | null = null;
  let releaseAudioSession: (() => void) | null = null;
  let cancelAudioResume: (() => void) | null = null;
  let audioEnabled = false;
  let audioSession: number | null = null;
  let audioSocket: WebSocket | null = null;
  let audioConnectionTimer: Timer | null = null;
  let audioWorker: Worker | null = null;
  let audioNode: AudioWorkletNode | null = null;
  let cancelAudioPreparation: (() => void) | null = null;
  let opusAvailable = false;
  let audioCodec = "pcm";
  let audioPlayback: { bufferMs: number; underruns: number; dropped: number } | null = null;
  let pendingAudioPackets = 0;
  let nextAudioTime = 0;

  function stopAudio(notify = true) {
    hooks.peer()?.stopAudio();
    if (notify && audioEnabled && audioSession === null) send({ type: "audio", enabled: false });
    cancelTimer(audioConnectionTimer);
    audioConnectionTimer = null;
    const previousSocket = audioSocket;
    audioSocket = null;
    if (previousSocket) previousSocket.close(1000, "Audio stopped");
    audioEnabled = false;
    cancelAudioResume?.();
    cancelAudioPreparation?.();
    cancelAudioPreparation = null;
    audioWorker?.terminate();
    audioWorker = null;
    if (audioNode) {
      audioNode.onprocessorerror = null;
      audioNode.port.onmessage = null;
      audioNode.port.close();
      audioNode.disconnect();
      audioNode = null;
    }
    audioPlayback = null;
    pendingAudioPackets = 0;
    audioCodec = "pcm";
    for (const source of sources) {
      source.onended = null;
      try { source.stop(); } catch {}
      source.disconnect();
    }
    sources.clear();
    const previous = audioContext;
    audioContext = null;
    nextAudioTime = 0;
    if (previous) { previous.onstatechange = null; previous.close().catch(() => {}); }
    releaseAudioSession?.();
    releaseAudioSession = null;
    updateControls();
  }

  function receiveAudio(data: ArrayBuffer) {
    if (!audioEnabled || !audioContext || audioContext.state !== "running" || document.hidden) return;
    if (audioWorker) {
      if (pendingAudioPackets >= 6) return;
      pendingAudioPackets += 1;
      audioWorker.postMessage({ type: "packet", buffer: data }, [data]);
      return;
    }
    if (sources.size >= 64) return;
    const bytes = data.byteLength - 1;
    if (bytes % 8 !== 0 || bytes === 0 || bytes > 96000) return;
    const frames = bytes / 8;
    const start = Math.max(audioContext.currentTime + 0.015, nextAudioTime);
    if (start + frames / 48000 > audioContext.currentTime + 0.3) return;
    const buffer = audioContext.createBuffer(2, frames, 48000);
    const view = new DataView(data);
    for (let channel = 0; channel < 2; channel += 1) {
      const samples = buffer.getChannelData(channel);
      for (let index = 0; index < frames; index += 1) {
        const sample = view.getFloat32(1 + (index * 2 + channel) * 4, true);
        samples[index] = Number.isFinite(sample) ? Math.max(-1, Math.min(1, sample)) : 0;
      }
    }
    const source = audioContext.createBufferSource();
    source.buffer = buffer;
    source.connect(audioContext.destination);
    source.onended = () => { sources.delete(source); source.disconnect(); };
    sources.add(source);
    source.start(start);
    nextAudioTime = start + buffer.duration;
  }

  function prepareAudio(context: AudioContext, session: number): Promise<string> {
    if (!context.audioWorklet || typeof Worker === "undefined" || typeof AudioWorkletNode === "undefined") return Promise.resolve("pcm");
    return new Promise((resolve, reject) => {
      let initialized = false;
      const active = () => session === hooks.generation() && audioContext === context && hooks.ready() && !document.hidden;
      const finish = (error?: Error, codec = "pcm") => {
        cancelTimer(audioConnectionTimer);
        audioConnectionTimer = null;
        cancelAudioPreparation = null;
        if (error) reject(error);
        else { initialized = true; resolve(codec); }
      };
      cancelAudioPreparation = () => finish(new Error("Audio initialization cancelled"));
      const failed = () => {
        if (!active()) return;
        if (!initialized) finish(new Error("Audio playback initialization failed"));
        else {
          stopAudio();
          message("Audio unavailable: Audio connection stopped; click to retry.");
        }
      };
      audioConnectionTimer = setTimeout(failed, 5000);
      void context.audioWorklet.addModule(new URL(audioWorkletUrl, location.href).href).then(() => {
        if (!active() || !cancelAudioPreparation) return;
        const node = new AudioWorkletNode(context, "remote-audio", { numberOfInputs: 0, numberOfOutputs: 1, outputChannelCount: [2] });
        audioNode = node;
        node.connect(context.destination);
        node.onprocessorerror = failed;
        node.port.onmessage = ({ data }) => {
          if (active() && audioNode === node && Number.isFinite(data?.bufferMs)) audioPlayback = data;
        };
        const worker = new Worker(new URL(audioWorkerUrl, location.href), { type: "module" });
        audioWorker = worker;
        const channel = new MessageChannel();
        node.port.postMessage({ port: channel.port1 }, [channel.port1]);
        worker.onmessage = ({ data }) => {
          if (!active() || audioWorker !== worker) return;
          if (data?.type === "ready" && !initialized) finish(undefined, data.codec === "opus" ? "opus" : "pcm");
          else if (data?.type === "consumed") pendingAudioPackets = Math.max(0, pendingAudioPackets - 1);
          else if (data?.type === "error") failed();
        };
        worker.onerror = failed;
        worker.postMessage({ type: "init", port: channel.port2, allowOpus: opusAvailable && audioSession !== null }, [channel.port2]);
      }).catch(failed);
    });
  }

  async function toggleAudio() {
    if (hooks.blocked()) return;
    if (audioContext) {
      if (audioEnabled && audioContext.state !== "running") resumeInterruptedAudio();
      else stopAudio();
      return;
    }
    if (!hooks.ready() || !audioAvailable) return;
    const session = hooks.generation();
    let context: AudioContext | undefined;
    try {
      const Audio = window.AudioContext || window.webkitAudioContext;
      // Web Audio defaults to ambient on iOS. Remote media is explicit playback,
      // so it should use the media volume/category rather than the ringer switch.
      try {
        const session = navigator.audioSession;
        if (session) {
          const previous = session.type;
          session.type = "playback";
          releaseAudioSession = () => { try { if (session.type === "playback") session.type = previous; } catch {} };
        }
      } catch { /* Optional API; other browsers retain normal Web Audio playback. */ }
      context = new Audio({ sampleRate: 48000 });
      audioContext = context;
      context.onstatechange = () => {
        if (!context || audioContext !== context) return;
        if (context.state !== "running") {
          audioNode?.port.postMessage({ type: "reset" });
          for (const source of sources) { try { source.stop(); } catch {} source.disconnect(); }
          sources.clear(); nextAudioTime = 0;
        }
        updateControls();
      };
      updateControls();
      await resumeAudioContext(context);
      if (session === hooks.generation() && audioContext === context && hooks.ready() && !document.hidden && hooks.peer()?.useAudio(context)) {
        audioCodec = "opus";
        audioEnabled = true;
        updateControls();
        return;
      }
      await useSocketAudio(context,session);
    } catch (error) {
      if (audioContext === context || (!context && session === hooks.generation())) {
        stopAudio(false);
        message("Audio unavailable: " + errorMessage(error));
      }
    }
  }
  async function useSocketAudio(context: AudioContext, session: number) {
    try {
      if (session === hooks.generation() && audioContext === context && hooks.ready() && !document.hidden) {
        audioCodec = await prepareAudio(context, session);
      }
      if (session !== hooks.generation() || audioContext !== context || !hooks.ready() || document.hidden) {
        if (audioContext === context) stopAudio();
        return;
      }
      if (audioSession === null) {
        audioEnabled = send({ type: "audio", enabled: true });
        if (!audioEnabled) stopAudio(false);
      } else {
        const url = new URL("./audio", location.href);
        url.protocol = location.protocol === "https:" ? "wss:" : "ws:";
        url.searchParams.set("session", String(audioSession));
        if (audioCodec === "opus") url.searchParams.set("codec", "opus");
        const current = new WebSocket(url);
        audioSocket = current;
        current.binaryType = "arraybuffer";
        const active = () => current === audioSocket && session === hooks.generation() && audioContext === context && hooks.ready();
        const failed = () => {
          if (!active()) return;
          stopAudio(false);
          message("Audio unavailable: Audio connection stopped; click to retry.");
        };
        audioConnectionTimer = setTimeout(failed, 5000);
        current.onmessage = (event) => {
          if (!active()) return;
          if (typeof event.data === "string") {
            let value;
            try { value = JSON.parse(event.data); } catch { failed(); return; }
            if (value.type === "audio_ready") {
              if (value.codec && value.codec !== audioCodec) { failed(); return; }
              cancelTimer(audioConnectionTimer);
              audioConnectionTimer = null;
              audioEnabled = true;
              updateControls();
            } else if (value.type === "error") failed();
          } else if (event.data instanceof ArrayBuffer && [2, 4].includes(new Uint8Array(event.data)[0])) {
            receiveAudio(event.data);
          }
        };
        current.onerror = failed;
        current.onclose = failed;
      }
      updateControls();
    } catch (error) {
      if (audioContext === context || (!context && session === hooks.generation())) {
        stopAudio(false);
        message(`Audio unavailable: ${errorMessage(error)}`);
      }
    }
  }

  function resumeAudioContext(context: AudioContext): Promise<void> {
    return new Promise((resolve, reject) => {
      const finish = (error?: unknown) => {
        if (cancelAudioResume !== cancel) return;
        clearTimeout(timer); cancelAudioResume = null;
        if (error) reject(error); else resolve();
      };
      const cancel = () => finish(new Error("Audio initialization cancelled"));
      const timer = setTimeout(() => finish(new Error("Audio playback did not start; tap audio to retry.")), 5000);
      cancelAudioResume = cancel;
      // Invoke synchronously inside the trusted gesture, before any await.
      try {
        void context.resume().then(() => finish(context.state === "running" ? undefined : new Error("Audio playback is paused; tap audio to retry.")), finish);
      } catch (error) { finish(error); }
    });
  }

  function resumeInterruptedAudio() {
    const context = audioContext;
    if (!context || !audioEnabled || context.state === "running" || cancelAudioResume || document.hidden) return;
    void resumeAudioContext(context).then(() => {
      if (audioContext === context) updateControls();
    }).catch((error) => {
      if (audioContext !== context) return;
      stopAudio(); message(`Audio unavailable: ${errorMessage(error)}`);
    });
  }
  function resumeAudioOnGesture(event: Event) {
    if (event.target === hooks.button() || hooks.button().contains?.(event.target as Node) || (event.target as Element)?.closest?.('[data-mobile-action="audio"]')) return;
    resumeInterruptedAudio();
  }

  function configure(value: { audio?: boolean; audio_session?: number; audio_codecs?: string[] }) {
    audioAvailable = value.audio === true;
    const id = value.audio_session;
    audioSession = typeof id === "number" && Number.isSafeInteger(id) && id > 0 ? id : null;
    opusAvailable = Array.isArray(value.audio_codecs) && value.audio_codecs.includes("opus");
    if (!audioAvailable) stopAudio(false);
  }

  return {
    stopAudio, toggleAudio, resumeAudioOnGesture, configure,
    get available() { return audioAvailable; },
    get hasSession() { return audioSession !== null; },
    get enabled() { return audioEnabled; },
    get playing() { return audioEnabled && audioContext?.state === "running"; },
    get canStop() { return audioContext && (!audioEnabled || audioContext.state === "running"); },
    get codec() { return audioCodec; },
    get playback() { return audioPlayback; },
    receiveLegacy(data: ArrayBuffer) { if (audioSession === null) receiveAudio(data); },
    setAvailable(available: boolean) {
      audioAvailable = available;
      if (!audioAvailable) stopAudio(false);
    },
    fallback() {
      if (audioContext && audioEnabled) void useSocketAudio(audioContext, hooks.generation());
    },
    reset() {
      audioAvailable = false;
      audioSession = null;
      opusAvailable = false;
      stopAudio(false);
    },
  };
}
