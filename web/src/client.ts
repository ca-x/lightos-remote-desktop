import { DesktopPeer } from "./rtc";
import { desktopPreferences, openingDesktopURL, pendingDesktopPreferences, savePreferences } from "./preferences";
import { createSessionPreview } from "./preview";
import { pictureScrollDelta } from "./picture-geometry";
import { createScreenRotation, mobileOrientationControl } from "./screen-rotation";
import { createLightBookInput, createMomentum, createTrackpadInput } from "./lightbook-input";
import { createPictureZoom } from "./picture-zoom";
import { readVideoTransport, saveVideoTransport, videoTransport, preferenceValue, remoteInputKey, macCursorKey, macCursorModes, encoderBackendKey, encoderBackends, readPreference, savePreference, videoCodecKey, videoCodecs, streamStrategyKey, streamStrategy, readStreamStrategy, saveStreamStrategy, type ScreenControlMode } from "./preferences";
import { supportedVideoConfig } from "./video-codec";
import { createDesktopDecoder, type DesktopDecoder } from "./video-decoder";
import { createNativeInput } from "./native-input";
import type { ClientOptions, DesktopChoice, DesktopOutput, Elements, SessionView, ToolbarEdge } from "./types";
import { createMobileControls, mobileResolution } from "./mobile";
import { createCursorLayer } from "./cursor";
import { createUploads } from "./uploads";
import { createClipboard } from "./clipboard";
import { captureResolution, sharedDesktopResolution, unscaledResolution, encodingBounds, CAPTURE_SCALES, LEGACY_SCALES } from "./resolution";
import { decodeDesktopTiles, parseDesktopUpdate } from "./desktop-updates";
import { androidDesktopWindow, defaultWindowMode, isAndroidPlatform, isMobilePlatform, trackpadClickFeedback } from "./platform";
import audioWorkerUrl from "./audio-worker.js?url";
import audioWorkletUrl from "./audio-worklet.js?url";

export const KEY_CODES: Readonly<Record<string, number>> = Object.freeze({
  Escape: 1, Digit1: 2, Digit2: 3, Digit3: 4, Digit4: 5, Digit5: 6,
  Digit6: 7, Digit7: 8, Digit8: 9, Digit9: 10, Digit0: 11, Minus: 12,
  Equal: 13, Backspace: 14, Tab: 15, KeyQ: 16, KeyW: 17, KeyE: 18,
  KeyR: 19, KeyT: 20, KeyY: 21, KeyU: 22, KeyI: 23, KeyO: 24,
  KeyP: 25, BracketLeft: 26, BracketRight: 27, Enter: 28, ControlLeft: 29,
  KeyA: 30, KeyS: 31, KeyD: 32, KeyF: 33, KeyG: 34, KeyH: 35,
  KeyJ: 36, KeyK: 37, KeyL: 38, Semicolon: 39, Quote: 40, Backquote: 41,
  ShiftLeft: 42, Backslash: 43, KeyZ: 44, KeyX: 45, KeyC: 46, KeyV: 47,
  KeyB: 48, KeyN: 49, KeyM: 50, Comma: 51, Period: 52, Slash: 53,
  ShiftRight: 54, NumpadMultiply: 55, AltLeft: 56, Space: 57, CapsLock: 58,
  F1: 59, F2: 60, F3: 61, F4: 62, F5: 63, F6: 64, F7: 65, F8: 66,
  F9: 67, F10: 68, NumLock: 69, ScrollLock: 70, Numpad7: 71, Numpad8: 72,
  Numpad9: 73, NumpadSubtract: 74, Numpad4: 75, Numpad5: 76, Numpad6: 77,
  NumpadAdd: 78, Numpad1: 79, Numpad2: 80, Numpad3: 81, Numpad0: 82,
  NumpadDecimal: 83, IntlBackslash: 86, F11: 87, F12: 88, IntlRo: 89,
  Convert: 92, KanaMode: 93, NonConvert: 94, NumpadEnter: 96,
  ControlRight: 97, NumpadDivide: 98, PrintScreen: 99, AltRight: 100,
  Home: 102, ArrowUp: 103, PageUp: 104, ArrowLeft: 105, ArrowRight: 106,
  End: 107, ArrowDown: 108, PageDown: 109, Insert: 110, Delete: 111,
  AudioVolumeMute: 113, AudioVolumeDown: 114, AudioVolumeUp: 115,
  NumpadEqual: 117, Pause: 119, NumpadComma: 121, IntlYen: 124,
  MetaLeft: 125, MetaRight: 126, ContextMenu: 127,
  F13: 183, F14: 184, F15: 185, F16: 186, F17: 187, F18: 188,
  F19: 189, F20: 190, F21: 191, F22: 192, F23: 193, F24: 194,
});

const repeatableKeys = new Set([
  ...Object.keys(KEY_CODES).filter(name => /^(Key[A-Z]|Digit\d|Numpad.+|Arrow.+)$/.test(name)),
  "PageUp", "PageDown", "Home", "End", "Backspace", "Delete", "Space", "Enter", "Tab",
  "Minus", "Equal", "BracketLeft", "BracketRight", "Semicolon", "Quote", "Backquote",
  "Backslash", "Comma", "Period", "Slash", "IntlBackslash", "IntlRo", "IntlYen",
].map(name => KEY_CODES[name]));

export function createClient(options: ClientOptions = {}) {
  const element = <Name extends keyof Elements>(id: Name): Elements[Name] => {
    const node = document.getElementById(id);
    if (!node) throw new Error(`Missing client element: ${id}`);
    return node as unknown as Elements[Name];
  };
  const texts = new Map<keyof Elements, string>();
  const translate = (value: string) => options.translate?.(value) ?? value;
  const setText = (id: keyof Elements, value: string) => {
    if (texts.get(id) === value) return;
    texts.set(id, value);
    element(id).textContent = translate(value);
    if (id === "state" || id === "performance" || id === "video-details" || id === "message" || id === "desktop-status") options.onStatus?.(id, translate(value));
  };
  const errorMessage = (error: unknown) => error instanceof Error ? error.message : String(error);
  type Timer = ReturnType<typeof setTimeout>;
  const cancelTimer = (timer: Timer | null) => { if (timer !== null) clearTimeout(timer); };
  const canvas = element("desktop");
  canvas.setAttribute("inputmode", "none");
  const preview = createSessionPreview(canvas);
  // Android's low-latency canvas path can fail to present the desktop layer.
  const drawing = canvas.getContext("2d", { alpha: false, desynchronized: !isAndroidPlatform() });
  const viewport = element("viewport");
  const textBox = element("text");
  const controls = ["apply-size", "send-text", "clipboard-get", "clipboard-set", "paste-local", "keyboard-capture", "send-shortcut"] as const;
  const listeners = new AbortController();
  const keys = new Set<number>();
  const deferredMeta = new Set<number>();
  let localMeta = false;
  let clipboardKeyEvent: number | null = null;
  const appleClipboard = /Mac|iPhone|iPad|iPod/.test(navigator.platform || navigator.userAgent);
  const buttons = new Set<number>();
  const sources = new Set<AudioBufferSourceNode>();
  let socket: WebSocket | null = null;
  let wanted = false;
  let takeoverRequested = false;
  let ready = false;
  let desktopPaused = false;
  let lockScreenEpoch: number | null = null;
  let cursorSession: string | null = null;
  let cursorEmbedded = true;
  let desktopInitializing = false;
  let authorizationPending = false;
  let destroyed = false;
  let generation = 0;
  let retryTimer: Timer | null = null;
  let connectionTimer: Timer | null = null;
  let closeTimer: Timer | null = null;
  let retries = 0;
  let waitingForFrame = true;
  let openingMedia: "pending" | "requested" | "received" = "pending";
  let retainedFrame = false;
  let retainedFrameTimer: Timer | null = null;
  let firstFit: { width: number; height: number; timer: Timer } | null = null;
  let interruption = 0;
  let failures = 0;
  let retryAt = 0;
  let relaunch: AbortController | null = null;
  const managedID = document.querySelector?.('meta[name="lazycat-managed-desktop"]')
    && location.pathname.match(/^\/desktop\/([a-f0-9]{32})\//)?.[1];
  let lastServerActivity = 0;
  let connectedAt: number | null = null;
  // Local User Timing entries use the navigation clock. Keep a single
  // attempt, without connection identifiers, content or input data.
  const openingMarks = new Set<string>();
  function markOpening(stage: string, at = performance.now()) {
    if (openingMarks.has(stage) || typeof performance.mark !== "function") return;
    openingMarks.add(stage);
    try { performance.mark("desktop." + stage, { startTime: at }); } catch { /* Optional diagnostics. */ }
  }
  let connectionFailure = "";
  // A codec handover may finish while createImageBitmap is decoding the
  // opening JPEG. Authorization and lock transitions still invalidate it.
  let openingEpoch = 0;
  let pendingFrame: { data: ArrayBuffer; generation: number; videoToken: number; openingEpoch: number; id: number | null } | null = null;
  let decoding = false;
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
  let peer: DesktopPeer | null = null;
  let rtcAvailable = false;
  let inputChannels = false;
  let rtcSequence = 0;

  let openingVideo: { timer: Timer; input: boolean } | null = null;
  function cancelOpeningVideo() {
    if (openingVideo) cancelTimer(openingVideo.timer);
    openingVideo = null;
  }

  function beginVideo() {
    cancelOpeningVideo();
    if (transportPreference === "webrtc" || videoPreference === "jpeg" || (!remoteWindows && !/^Win/.test(navigator.platform))) {
      requestPreferredVideo(true);
      return;
    }
    // Cold Edge can block the UI for ~300 ms while starting RTC. The first
    // NVENC open can also stall the socket. Let JPEG paint first and, if
    // already interacting, allow one reply before starting both codecs.
    const session = generation;
    const start = () => {
      if (openingVideo !== pending || session !== generation || destroyed || switchingDesktop || !ready) return;
      // A paused surface must not initiate media. Resume on its own state event.
      if (!desktopPaused) requestPreferredVideo(true);
    };
    const pending = { input: false, timer: setTimeout(() => {
      if (pending.input || waitingForFrame) pending.timer = setTimeout(start, 240);
      else start();
    }, 110) };
    openingVideo = pending;
  }

  function releasePeer(restoreAudio = false) {
    const old = peer;
    peer = null;
    const resume = restoreAudio && old?.hasAudio && audioContext && audioEnabled;
    old?.close(ready && !desktopPaused && !switchingDesktop && !destroyed && rtcAvailable);
    if (resume) void useSocketAudio(audioContext!, generation);
  }

  function failRtcOnly() {
    options.dismissMobilePanel?.();
    disconnect();
    connectionFailure = "WebRTC video is unavailable. Retry or change the video transport in settings.";
    message(connectionFailure);
  }

  function offerPeer(avcOnly = false) {
    if (openingVideo !== null || !ready || desktopPaused || switchingDesktop || viewportTimeout !== null ||
        transportPreference === "websocket" || videoPreference === "jpeg") return;
    if (!rtcAvailable || typeof RTCPeerConnection === "undefined" || !window.HTMLVideoElement?.prototype.requestVideoFrameCallback) {
      if (transportPreference === "webrtc") failRtcOnly();
      return;
    }
    releasePeer(true);
    try {
      const current: DesktopPeer = new DesktopPeer({
        send, translate,
        // No preceding socket video request sets the encoder in RTC-only mode.
        backend: transportPreference === "webrtc" && backendSelection ? backendPreference : undefined,
        frame(video, codec, backend, width, height, embedded) {
          if (current !== peer || !ready || desktopPaused || destroyed || switchingDesktop) return;
          const videoWidth = "displayWidth" in video ? video.displayWidth : video.videoWidth;
          const videoHeight = "displayHeight" in video ? video.displayHeight : video.videoHeight;
          if (!validDimensions(videoWidth, videoHeight)) throw Error("Invalid RTC frame");
          if (!current.playing) {
            if(!avcOnly || codec==="H.265")rtcFailure="";
            closeVideo();
            pendingFrame = null;
            pendingFrameId = null;
            activeBackend = backend;
            waitingForBackend = false;
          }
          if (validDimensions(width, height)) frameSourceSizes.set(0, {width, height});
          resizeCanvas(videoWidth,videoHeight,0);
          const drawStart = performance.now();
          drawing?.drawImage(video,0,0,canvas.width,canvas.height);
          cursor.present(embedded);
          recordFrame(codec, drawStart, undefined, true);
        },
        failed(retryAVC) {
          if (current !== peer) return;
          releasePeer(true);
          if (retryAVC && !desktopPaused) {
            rtcFailure = "H.265 解码或连接失败，重试 H.264";
            offerPeer(true);
          } else if (transportPreference === "webrtc") failRtcOnly();
          else rtcFailure = "WebRTC 不可用，回退 WebSocket";
        },
        audioFailed() {
          if (current !== peer || !audioContext || !current.hasAudio) return;
          current.stopAudio();
          void useSocketAudio(audioContext,generation);
        }
      },++rtcSequence,avcOnly ? "h264" : videoPreference,audioAvailable,inputChannels && lockScreenEpoch === null);
      peer = current;
    } catch {
      if (transportPreference === "webrtc") failRtcOnly();
    }
  }

  let audioPlayback: { bufferMs: number; underruns: number; dropped: number } | null = null;
  let pendingAudioPackets = 0;
  let nextAudioTime = 0;
  let composing = false;
  let clipboardPending = false;
  let resumeWanted = false;
  let moveFrame: number | null = null;
  let pendingMove: Pick<PointerEvent, "clientX" | "clientY"> | null = null;
  let trackpadMoveFrame: number | null = null;
  let pendingTrackpadMove: { x: number; y: number } | null = null;
  let backendPreference = readPreference(encoderBackendKey, encoderBackends, "auto");
  let backendSelection = false;
  let videoRequestIds = false;
  let videoScaling = false;
  let sourceWidth = canvas.width;
  let sourceHeight = canvas.height;
  let lastVideoBounds: string | null = null;
  let decoderLimited = false;
  let videoScaleTimer: Timer | null = null;
  const frameSourceSizes = new Map<number, { width: number; height: number }>();
  let videoRequestId = 0;
  const encoderNames: Record<string, string> = {
    vaapi: "VA-API", nvenc: "NVENC", qsv: "Intel QSV", amf: "AMF", videotoolbox: "VideoToolbox",
    openh264: "OpenH264", turbojpeg: "TurboJPEG",
  };
  let activeBackend: string | null = null;
  let socketFallback = "";
  let decodePreference: HardwareAcceleration = "no-preference";
  let waitingForBackend = false;
  const rejectedBackends = new Set<string>();
  // A decoder failure is specific to one viewer, codec profile and frame size.
  // Never disable acceleration for the lifetime of a remote encoder.
  let decodeAttempt = { key:"", failures:0, until:0, reason:"" };
  function resetDecodeAttempt(){decodeAttempt={key:"",failures:0,until:0,reason:""};}
  element("encoder-backend").value = backendPreference;
  let transportPreference = readVideoTransport();
  element("video-transport").value = transportPreference;
  let savedCodec = readPreference(videoCodecKey, videoCodecs, "auto");
  function compatibleCodec() {
    // Preserve a conflicting codec preference for when the transport changes back.
    return (transportPreference === "webrtc" && savedCodec === "jpeg") ||
      (transportPreference === "websocket" && savedCodec === "h265") ? "auto" : savedCodec;
  }
  let videoPreference = compatibleCodec();
  let strategyPreference = readStreamStrategy();
  let strategyV2 = false;
  let serverVideoCodecs: string[] = [];
  element("video-codec").value = videoPreference;
  element("stream-strategy").value = strategyPreference;
  let frameAcknowledgements = false;
  let losslessAvailable = false;
  let losslessChain = Promise.resolve();
  // Only fit follows the window. Original and manual show the whole source
  // at its current aspect ratio without changing the host on window resize.
  let windowMode: SessionView["mode"] = defaultWindowMode();
  // desktopMode starts with a placeholder. Only a deliberate switch or a
  // confirmed source may change the display defaults for this connection.
  type DisplaySource = "physical" | "virtual";
  let windowSource: DisplaySource | undefined;
  const windowModes: Partial<Record<DisplaySource, SessionView["mode"]>> = {};
  function selectWindowSource(source: unknown) {
    if ((source !== "physical" && source !== "virtual") || source === windowSource) return;
    if (windowSource) windowModes[windowSource] = windowMode;
    windowSource = source;
    windowMode = windowModes[source] ?? defaultWindowMode(source);
  }
  let fullscreenFit = false;
  // Reserve the scrollable 1:1 canvas for an explicit PC "Actual size".
  const containCanvas = () => windowMode !== "actual" || !!mobile?.isTouch();
  const followsWindow = () => windowMode === "fit" || (fullscreenFit && !nativeViewport && windowMode !== "original");
  let desktopFullscreen = false;
  let fullscreenFallback = false;
  let pictureRotated = false;
  let mobileLandscape = false;
  let screenControl = options.screenControl ?? "trackpad";
  let videoDecoder: DesktopDecoder | null = null;
  let videoWindow = 3;
  let videoToken = 0;
  let configuringVideo = false;
  const pendingVideo: { data: ArrayBuffer; id: number | null }[] = [];
  let videoTimer: Timer | null = null;
  let sequencedFrames = false;
  let pendingFrameId: number | null = null;
  const videoFrameIds = new Map<number, number | null>();
  const videoDecodeStarted = new Map<number, number>();
  let autoResizeTimer: Timer | null = null;
  let pendingAutoSize = "";
  let editingSize = false;
  function reflectSize(width:number, height:number) {
    if (editingSize) return;
    element("width").value = String(width);
    element("height").value = String(height);
  }
  let resizeScaleAvailable = false;
  let resizeScales: readonly number[] = LEGACY_SCALES;
  let lastAutoResolution: string | null = null;
  let lastRequestedSize: string | null = null;
  let keyboardCaptured = false;
  let pointerInsideDesktop = false;
  let keyboardCaptureWanted = true;
  let keyboardRequest: "native" | "browser" | null = null;
  let keyboardToken = 0;
  let desktopMode: DisplaySource = "virtual";
  let remoteMac = false;
  let macCursor = readPreference(macCursorKey, macCursorModes, "always");
  let remoteWindows = false;
  let securityOptionsSupported = false;
  let desktopConfirmed = false;
  let preferredSource: DisplaySource | undefined;
  let standby = false;
  let standbySupported = false;
  let pendingSelection: {source?: DisplaySource; standby: boolean} | undefined;
  let selectedOutput: string | null = null;
  let desktopChoices: DesktopChoice[] = [];
  let desktopOutputs: DesktopOutput[] = [];
  let nativeViewport = false;
  let initialDisplayScale = 1;
  let viewportRequest = 0;
  let viewportTimeout: Timer | null = null;
  let pendingSurface: { width: number; height: number; timer: Timer } | null = null;
  const adjustingDisplay = () => viewportTimeout !== null || pendingSurface !== null;
  let resizeAvailable = true;
  let switchingDesktop = false;
  let controlRelease = false;
  let releasingSocket: WebSocket | null = null;
  let discoveryRequest = 0;
  let pendingChoices: number | null = null;
  let refreshingDesktops = false;
  let discoveryController: AbortController | null = null;
  let mobile: ReturnType<typeof createMobileControls> | null = null;
  let lightBook: ReturnType<typeof createLightBookInput> = null;
  let lightBookEnabled = options.lightBook === true;
  viewport.classList.toggle("lightbook-mode",lightBookEnabled);
  let discoveryReason = "";
  let publishedView: SessionView | undefined;
  let keyChords = false;
  let imageClipboard = false;
  let textClipboard = false;
  let clipboardTextInput = false;
  let clipboardSession:string|null=null;
  let clipboardSync=false;
  let remoteInput = !isMobilePlatform() && readPreference(remoteInputKey,["on","off"] as const,"on") === "on";
  let localPasteShift = false;
  const keyboardInput = element("mobile-input");
  const tabletInput = document.getElementById("tablet-input") as HTMLTextAreaElement | null;
  const keyboardFocused = () => document.activeElement === canvas || document.activeElement === keyboardInput ||
    (tabletInput !== null && document.activeElement === tabletInput);
  const nativeInput = createNativeInput((code, pressed) => {
    if (!remoteInput || !canCaptureKeyboard(nativeInput.ownsWaylandFocus())) return;
    if (pressed) pressKey(code, keys.has(code));
    else liftKey(code);
  }, (reason) => {
    keyboardCaptured = false;release();updateKeyboardCapture();
    if (reason === "escape") { remoteInput = false; keyboardCaptureWanted = false; updateKeyboardCapture();setToolsOpen(true);toolHandle.focus(); }
  });
  function focusDesktopInput() {
    if (mobile?.isTouch()) return;
    if (remoteInput) {
      if (document.activeElement !== canvas) canvas.focus({ preventScroll: true });
    } else mobile?.focusDesktop();
  }
  let uploadAvailable=false;
  let richClipboard=false,binaryClipboard=false;
  const uploads=createUploads({
    signal:listeners.signal, message,
    token:()=>uploadAvailable && ready && !switchingDesktop && !desktopPaused && !destroyed && lockScreenEpoch===null ? clipboardSession : null,
    pressure:()=>{
      const rtt=latestRtt??0;
      const floor=rttSamples.length ? Math.min(...rttSamples) : 0;
      const jitter=peer?.receiverStats.jitterMs||0;
      const loss=peer?.receiverStats.loss||0;
      const queued=socket?.bufferedAmount??0;
      if (loss>=.04 || queued>65536 || rtt>Math.max(140,floor+70) || jitter>40 || (pendingPing && performance.now()-pendingPing.started>300))return 2;
      if (loss>=.015 || queued>8192 || rtt>Math.max(60,floor+25) || jitter>16 || (pipelineMetrics.encode?.p95_ms??0)>28)return 1;
      return 0;
    }
  });
  const clipboard = createClipboard({ send, ready: () => ready && !desktopPaused && !adjustingDisplay() && lockScreenEpoch === null && !destroyed, session: () => generation,
    images: () => imageClipboard, rich:()=>richClipboard, binary:()=>binaryClipboard, release, text: pasteText, message, signal: listeners.signal, shift: () => localPasteShift });

  function desktopLabel() {
    return desktopMode === "physical" ? "物理桌面" : "虚拟桌面";
  }

  function desktopStatus(text: string) {
    setText("desktop-status", text);
    element("desktop-status").setAttribute("title", translate(text));
  }

  function lockEpoch(value: unknown) {
    return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : null;
  }

  function outputSummary(output: DesktopOutput) {
    return `${output.name} · ${output.width} × ${output.height} · 缩放 ${output.scale ?? 1}×`;
  }

  function outputTitle(output: DesktopOutput) {
    return `${output.description ? `${output.description} · ` : ""}${outputSummary(output)} · 位置 (${output.x ?? "?"}, ${output.y ?? "?"})`;
  }

  function populateDesktops(value: {current?: string; desktops?: DesktopChoice[]; outputs?: DesktopOutput[]; reason?: string}) {
    if (!desktopConfirmed && (value.current === "physical" || value.current === "virtual")) desktopMode = value.current;
    discoveryReason = value.reason ?? "";
    desktopChoices = Array.isArray(value.desktops) ? value.desktops.filter((desktop) =>
      desktop && ["virtual", "physical"].includes(desktop.mode) && typeof desktop.label === "string") : [];
    const select = element("desktop-source");
    select.replaceChildren();
    for (const desktop of desktopChoices) {
      const option = document.createElement("option");
      option.value = desktop.mode;
      option.textContent = translate(desktop.label);
      option.disabled = desktop.available !== true;
      option.setAttribute("title", translate(desktop.available === true ? desktop.label : desktop.reason || "桌面不可用"));
      select.appendChild(option);
    }
    select.value = desktopMode;
    const unavailable = desktopChoices.filter((desktop) => desktop.available !== true)
      .map((desktop) => `${desktop.label}：${desktop.reason || "不可用"}`);
    select.setAttribute("title", translate(["切换桌面来源", ...unavailable].join("；")));
    desktopOutputs = Array.isArray(value.outputs) ? value.outputs.filter((output) =>
      output && typeof output.name === "string" && output.name && validDimensions(output.width, output.height)) : [];
    const monitors = element("monitor-source");
    monitors.replaceChildren();
    for (const output of desktopOutputs) {
      const option = document.createElement("option");
      option.value = output.name;
      option.textContent = `${output.name} · ${output.width} × ${output.height}`;
      option.setAttribute("title", translate(outputTitle(output)));
      monitors.appendChild(option);
    }
    monitors.value = selectedOutput || "";
    const selected = desktopOutputs.find((output) => output.name === selectedOutput);
    monitors.setAttribute("title", translate(selected ? outputTitle(selected) : "选择一块物理显示器"));
    const connected = ready ? `已连接${desktopLabel()}${selected ? ` · ${outputSummary(selected)}` : selectedOutput ? ` · ${selectedOutput}` : ""}。` : "";
    const reason = value.reason || unavailable.join("；");
    if (lockScreenEpoch !== null) desktopStatus("Enter your password on the system lock screen to unlock.");
    else if (connected || reason) desktopStatus([connected, reason].filter(Boolean).join("；"));
    updateControls();
    layoutTools();
  }

  function switchDesktop(mode: string, output: string | null = null, powerChange?: boolean) {
    if (mode !== "virtual" && mode !== "physical") return;
    const nextStandby = powerChange ?? (standby && mode === "virtual");
    const choice = desktopChoices.find((desktop) => desktop.mode === mode);
    if (!choice || choice.available !== true) {
      element("desktop-source").value = desktopMode;
      desktopStatus(choice?.reason || "桌面不可用");
      return;
    }
    if (ready && mode === desktopMode && output === selectedOutput && nextStandby === standby) return;
    pendingSelection = {source: powerChange === undefined ? mode : undefined, standby: nextStandby};
    standby = nextStandby;
    reopenDesktop(mode, output);
  }

  function reopenDesktop(mode?: "virtual" | "physical", output: string | null = null) {
    const canRelease = ready && controlRelease && socket?.readyState === WebSocket.OPEN;
    const releasePending = socket !== null && releasingSocket === socket;
    release();
    stopAudio();
    if (connectionFailure) wanted = true;
    connectionFailure = "";
    if (mode) {
      desktopMode = mode;
      desktopConfirmed = true;
      selectedOutput = mode === "physical" ? output : null;
    }
    uploads.reset();
    switchingDesktop = socket !== null;
    cancelTimer(retryTimer);
    retryTimer = null;
    cancelTimer(connectionTimer);
    connectionTimer = null;
    clearInterruption();
    retainedFrame = false;
    resetSession();
    discardPicture();
    // Select before connect() so a virtual primary can use initial_viewport.
    if (mode) selectWindowSource(mode);
    updateDisplayMode();
    desktopStatus(`${wanted ? "正在连接" : "已选择"}${desktopLabel()}，${wanted ? "尚未确认" : "尚未连接"}${selectedOutput ? ` · ${selectedOutput}` : ""}。`);
    setText("state", wanted ? "Connecting" : "Disconnected");
    if (socket && canRelease) {
      releasingSocket = socket;
      waitForClose(socket);
      socket.send(JSON.stringify({ type: "disconnect" }));
    } else if (socket && !releasePending) closeSocket(socket, 1000, "Switch desktop");
    else connect();
  }

  function toggleStandby() {
    if (switchingDesktop || (!ready && !standby)) return;
    // This is a temporary override. Turning it off restores the user's
    // original source, even when the temporary desktop has been reconnected.
    const restore = preferredSource ?? "physical";
    const available = (mode: string) => desktopChoices.some(d => d.mode === mode && d.available);
    const fallback = available(restore) ? restore : available("virtual") ? "virtual" : "physical";
    switchDesktop(standby ? fallback : "virtual", null, !standby);
  }

  function commitDesktopSelection(actual: DisplaySource) {
    const pending = pendingSelection;
    pendingSelection = undefined;
    if (!pending) return;
    const {sourceKey, standbyKey} = desktopPreferences();
    const patch: [string, string][] = [];
    // Never remember an automatic headless fallback as a manual choice.
    if (pending.source && pending.source === actual) {
      preferredSource = actual;
      if (sourceKey) patch.push([sourceKey, actual]);
    }
    if (standbyKey) patch.push([standbyKey, pending.standby ? "on" : "off"]);
    savePreferences(patch);
  }

  function updateKeyboardCapture() {
    publishSessionView();
    element("keyboard-capture").setAttribute("aria-pressed", String(keyboardCaptured));
    setText("keyboard-capture", keyboardCaptured ? "释放键盘捕获" : "全屏捕获键盘");
  }

  // Some Android keyboards deliver both a DOM Escape and the host Back
  // callback. Consume the latter before WebView navigates to the manager.
  let lastMobileEscape = -Infinity;
  let mobileEscapeDown = false;
  let tabletSwitchActive = false;
  let alternateSwitchHeld = false;
  let androidFullscreenExit = -Infinity;
  let enteringFullscreen = false;
  function sendEscapeTap() {
    const code = KEY_CODES.Escape;
    if (send({type: "key", code, pressed: true})) send({type: "key", code, pressed: false});
  }
  const androidWindow = androidDesktopWindow(() => {
    if (destroyed || document.hidden || !mobile?.isTouch()) return false;
    if (keys.has(KEY_CODES.Escape) || performance.now() - lastMobileEscape < 250) return true;
    if (options.dismissMobilePanel?.()) return true;
    if (options.isToolsOpen?.()) { setToolsOpen(false, true); return true; }
    if (!ready || desktopPaused) return false;
    if (!composing && !mobile.composing()) sendEscapeTap();
    return true;
  });

  function nativeDesktopFullscreen() {
    const fullscreen = document.fullscreenElement;
    return fullscreen === viewport || fullscreen === canvas || fullscreen?.contains(canvas) === true;
  }
  function isDesktopFullscreen() { return fullscreenFallback || nativeDesktopFullscreen(); }

  function unlockKeyboard() {
    keyboardToken += 1;
    if (keyboardRequest === "native") keyboardRequest = null;
    nativeInput.stop();
    try { navigator.keyboard?.unlock(); } catch {}
    keyboardCaptured = false;
    setText("keyboard-state", "未捕获键盘。全屏可尝试捕获；系统拦截的按键可通过通用组合键发送器发送。");
    updateKeyboardCapture();
  }

  function canCaptureKeyboard(waylandFocus = false): boolean {
    return ready && !desktopPaused && !destroyed && keyboardCaptureWanted && !document.hidden &&
      (pointerInsideDesktop || !!(mobile?.isTouch() && nativeDesktopFullscreen())) &&
      (waylandFocus || (document.hasFocus() && keyboardFocused())) &&
      !(options.isToolsOpen?.() ?? !element("tool-panel").hidden);
  }

  async function captureKeyboard() {
    if (keyboardRequest || keyboardCaptured || !canCaptureKeyboard()) return;
    const token = keyboardToken;
    if (remoteInput && !mobile?.isTouch() && typeof fetch === "function") {
      // Focus, pointer entry and fullscreen share one probe. Do not let
      // browser keyboard.lock win while the native shortcut lease is pending.
      keyboardRequest = "native";
      try {
        const available = await nativeInput.refresh();
        if (token !== keyboardToken || !remoteInput || !canCaptureKeyboard()) return;
        if (available) {
          composing = false;
          const result = await nativeInput.start();
          if (token !== keyboardToken) return;
          if (!remoteInput || !canCaptureKeyboard(nativeInput.ownsWaylandFocus())) { release();unlockKeyboard();return; }
          keyboardCaptured = result.ok && nativeInput.active();
          updateKeyboardCapture();
          setText("keyboard-state", keyboardCaptured ? "Remote keyboard active. Shortcuts and input methods are handled by the remote computer. Ctrl+Alt+Shift+Esc releases capture." : result.reason || "Native keyboard capture unavailable.");
          if (keyboardCaptured || !isDesktopFullscreen()) return;
        }
      } finally {
        if (token === keyboardToken) keyboardRequest = null;
      }
    }
    if (!isDesktopFullscreen()) { setText("keyboard-state", remoteInput ? nativeInput.reason : "使用本地输入法");return; }
    if (mobile?.isTouch() && !nativeDesktopFullscreen()) return;
    if (!navigator.keyboard?.lock) {
      setText("keyboard-state", "浏览器不支持键盘捕获。系统截走的组合键可用下方通用发送器发送。");
      return;
    }
    keyboardRequest = "browser";
    try {
      // A fullscreen shortcut lock must leave input-source switching to the viewer.
      if (mobile?.isTouch()) await navigator.keyboard.lock(["Escape", "Tab", "MetaLeft", "MetaRight"]);
      else if (remoteInput) await navigator.keyboard.lock();
      else await navigator.keyboard.lock(["Escape", "Tab", "F1", "F3", "F5", "F11", "F12"]);
      if (token !== keyboardToken || !isDesktopFullscreen() || !canCaptureKeyboard()) {
        navigator.keyboard.unlock();
        return;
      }
      keyboardCaptured = true;
      updateKeyboardCapture();
      setText("keyboard-state", remoteInput ? "已请求捕获所有可用按键。Ctrl+Alt+Shift+Esc 释放捕获并打开工具栏。" : "使用本地输入法，已请求捕获全屏快捷键。");
    } catch (error) {
      if (token === keyboardToken) {
        setText("keyboard-state", "键盘捕获被拒绝，请检查浏览器权限或使用下方通用发送器。");
        message(`Keyboard capture unavailable: ${errorMessage(error)}`);
      }
    } finally {
      keyboardRequest = null;
      if (token !== keyboardToken) void captureKeyboard();
    }
  }
  const toolHandle = element("tools-toggle");
  const tools = element("tools");
  const toolPositionKey = "lightos-desktop-toolbar-position";
  let toolPosition = { edge: "right", ratio: 0.5 };
  let toolDrag: { id: number; startX: number; startY: number; offsetX: number; offsetY: number; x: number; y: number; moved: boolean } | null = null;
  let suppressToolClick = false;
  function restoreToolPosition() {
    try {
      const saved = JSON.parse(preferenceValue(toolPositionKey) ?? "null");
      if (["left", "right", "top", "bottom"].includes(saved?.edge) && Number.isFinite(saved.ratio)) {
        toolPosition = { edge: saved.edge, ratio: Math.max(0, Math.min(1, saved.ratio)) };
      }
    } catch {}
  }
  restoreToolPosition();

  function nearestToolEdge(centerX: number, centerY: number, width: number, height: number): ToolbarEdge {
    const distances = { left: centerX, right: width - centerX, top: centerY, bottom: height - centerY };
    return (Object.keys(distances) as ToolbarEdge[]).reduce((nearest, candidate) => distances[candidate] < distances[nearest] ? candidate : nearest);
  }

  function layoutTools(point: {x: number; y: number} | null = toolDrag?.moved ? toolDrag : null) {
    const bounds = mobile?.toolbarBounds();
    const width = bounds?.width || window.innerWidth || 1280;
    const height = bounds ? bounds.height - bounds.bar : window.innerHeight || 720;
    const originX = bounds?.left ?? 0;
    const originY = bounds?.top ?? 0;
    const handleWidth = toolHandle.offsetWidth || 40;
    const handleHeight = toolHandle.offsetHeight || 40;
    const maxX = Math.max(12, width - handleWidth - 12);
    const maxY = Math.max(12, height - handleHeight - 12);
    const horizontal = toolPosition.edge === "top" || toolPosition.edge === "bottom";
    const left = point ? Math.max(12, Math.min(maxX, point.x - originX)) :
      horizontal ? 12 + toolPosition.ratio * (maxX - 12) : toolPosition.edge === "left" ? 12 : maxX;
    const top = point ? Math.max(12, Math.min(maxY, point.y - originY)) :
      horizontal ? toolPosition.edge === "top" ? 12 : maxY : 12 + toolPosition.ratio * (maxY - 12);
    tools.style.setProperty("--tool-x", `${left + originX}px`);
    tools.style.setProperty("--tool-y", `${top + originY}px`);
    const leftSpace = Math.max(0, left - 12);
    const rightSpace = Math.max(0, width - 12 - left - handleWidth);
    const directionEdge = point ? nearestToolEdge(left + handleWidth / 2, top + handleHeight / 2, width, height) : toolPosition.edge;
    tools.setAttribute("data-edge", directionEdge);
    options.onToolbarDock?.(directionEdge as ToolbarEdge);
    const expandLeft = directionEdge === "right" || (directionEdge === "top" || directionEdge === "bottom") && leftSpace > rightSpace;
    tools.style.setProperty("--panel-max-width", `${Math.max(40, expandLeft ? leftSpace : rightSpace)}px`);
    tools.setAttribute("data-expand", expandLeft ? "left" : "right");
    // Keep the horizontal expansion direction separate from the dock edge:
    // top/bottom show vertical arrows until the toolbar opens.
    options.onToolbarDirection?.(expandLeft ? "left" : "right");
    // After first open only the clip changes during expansion, so
    // closing and rapid reversals never remeasure an intermediate animation.
    const panel = element("tool-panel");
    const panelWidth = panel.offsetWidth || panel.getBoundingClientRect().width;
    const panelHeight = panel.offsetHeight || panel.getBoundingClientRect().height;
    const panelX = expandLeft ? -panelWidth : handleWidth;
    const desiredY = (handleHeight - panelHeight) / 2;
    const panelY = Math.max(12 - top, Math.min(height - 12 - top - panelHeight, desiredY));
    const shellX = Math.min(0, panelX), shellY = Math.min(0, panelY);
    const shellWidth = Math.max(handleWidth, panelX + panelWidth) - shellX;
    const shellHeight = Math.max(handleHeight, panelY + panelHeight) - shellY;
    for (const [name, value] of Object.entries({
      "shell-x": shellX, "shell-y": shellY, "shell-width": shellWidth, "shell-height": shellHeight,
      "panel-x": panelX - shellX, "panel-y": panelY - shellY,
      "clip-top": -shellY, "clip-right": shellWidth + shellX - handleWidth,
      "clip-bottom": shellHeight + shellY - handleHeight, "clip-left": -shellX,
    })) tools.style.setProperty(`--${name}`, `${value}px`);
  }

  function saveToolPosition() {
    savePreference(toolPositionKey, JSON.stringify(toolPosition));
    layoutTools();
  }
  let metricsTimer: Timer | null = null;
  let metricsStarted = 0;
  let renderedFrames = 0;
  let pingSequence = 0;
  let pendingPing: {id: number; started: number} | null = null;
  let latestRtt: number | null = null;
  function pictureBounds() {
    const mobileBounds = mobile?.bounds();
    if (mobileBounds) return { left: mobileBounds.left, top: mobileBounds.top,
      right: mobileBounds.left + mobileBounds.width, bottom: mobileBounds.top + Math.max(0, mobileBounds.height - mobileBounds.bar) };
    const rect = viewport.getBoundingClientRect();
    return { left: rect.left, top: rect.top, right: rect.left + (viewport.clientWidth || rect.width), bottom: rect.top + (viewport.clientHeight || rect.height) };
  }
  const cursor = createCursorLayer(canvas, element("remote-cursor"), () => latestRtt ?? 0, pictureBounds, () => pictureRotated);
  function applyMacCursor(mode: typeof macCursor) {
    macCursor = mode;
    cursor.setAlwaysVisible(mode === "always");
    publishSessionView();
  }
  const screenTrackpadEnabled = () => (lightBookEnabled || !!mobile?.isTouch()) && screenControl === "trackpad";
  const pictureZoom = createPictureZoom({ canvas, viewport, bounds: pictureBounds,
    enabled: () => ready && !desktopPaused && (nativeViewport || desktopMode === "physical" || lightBookEnabled || mobile?.isTouch() === true),
    touching: () => !!(mobile?.touching() || screenTrackpad.touching() || lightBook?.touching()), changed: () => { cursor.layout(); scheduleVideoScale(); } });
  const landscapeViewport = () => {
    const orientation = window.screen?.orientation?.type;
    if (orientation && mobile?.keyboardActive()) return orientation.startsWith("landscape");
    return window.innerWidth > window.innerHeight;
  };
  // Fullscreen and an OS rotation often complete on different frames.
  // Re-read the visual viewport even when the rotation flag did not change.
  let modeLayoutFrame: number | null = null;
  function settleModeLayout() {
    if (destroyed || modeLayoutFrame !== null || !mobile?.isTouch()) return;
    modeLayoutFrame = requestAnimationFrame(() => {
      modeLayoutFrame = null;
      if (destroyed) return;
      syncLandscape();
      mobile?.refreshLayout();
      publishSessionView();
    });
  }
  function syncLandscape() {
    const rotated = mobileLandscape && !landscapeViewport();
    if (pictureRotated === rotated) return;
    if (rotated) mobile?.hideKeyboard();
    release();
    mobile?.cancelTouches();
    pictureRotated = rotated;
    pictureZoom.setRotated(rotated);
    lastAutoResolution = null;
    mobile?.refreshLayout();
  }
  const screenRotation = createScreenRotation({
    active: () => !!mobile?.isTouch() && !destroyed,
    landscape: landscapeViewport,
    orientation: () => mobileOrientationControl(window),
    pending: value => { if (!value) settleModeLayout(); },
    release,
    rotated: syncLandscape,
  });
  function toggleLandscape() {
    if (!mobile?.isTouch() || destroyed) return;
    release();
    mobile.reset();
    mobileLandscape = !mobileLandscape;
    lastAutoResolution = lastRequestedSize = null;
    setLightBook(!mobileLandscape);
    mobile.landscapeChanged();
    if (!mobileLandscape) screenRotation.reset();
    syncLandscape();

    viewport.classList.toggle("fit", mobileLandscape || isDesktopFullscreen() || containCanvas());
    setToolsOpen(false);
    options.onLandscape?.(mobileLandscape);
    if (mobileLandscape) {
      const entered = isDesktopFullscreen() ? Promise.resolve() : displayMode("fullscreen");
      void entered.then(() => {
        if (mobileLandscape && !landscapeViewport()) screenRotation.toggle();
        settleModeLayout();
      });
    }
    if (!mobileLandscape && isDesktopFullscreen()) void displayMode(windowMode);
    mobile.refreshLayout();
    settleModeLayout();
  }
  listen(window, "resize", settleModeLayout);
  listen(window, "orientationchange", settleModeLayout);
  if (window.screen?.orientation) listen(window.screen.orientation, "change", settleModeLayout);
  if (window.visualViewport) listen(window.visualViewport,"resize",settleModeLayout);
  const frameCursorModes = new Map<number, boolean>();
  const rttSamples: number[] = [];
  const renderSamples: number[] = [];
  const decodeSamples: number[] = [];
  const refreshSamples: number[] = [];
  let refreshFrame: number | null = null;
  let pendingSurfaceFrame: {
    frame: VideoFrame;
    id: number | null | undefined;
    started?: number;
    decoded: number;
  } | null = null;
  let lastDraw = 0;
  let drawPending = false;
  let refreshedFrames = 0;
  let decodedFrames = 0;
  let displayedFormat = "";

  function resetDisplaySamples() {
    discardSurface();
    drawPending = false;
    if (refreshFrame !== null) cancelAnimationFrame(refreshFrame);
    refreshFrame = null;
    renderSamples.length = decodeSamples.length = refreshSamples.length = 0;
    renderedFrames = refreshedFrames = decodedFrames = 0;
    metricsStarted = performance.now();
  }

  function recordDuration(samples: number[], elapsed: number) {
    samples.push(Math.max(0, elapsed));
    if (samples.length > 120) samples.shift();
  }

  function p95ms(samples: number[]) {
    if (!samples.length) return "--";
    return [...samples].sort((a, b) => a - b)[Math.ceil(samples.length * .95) - 1].toFixed(1);
  }

  // Count only the newest draw per visible browser refresh opportunity.
  // rAF measures scheduling, not GPU completion or physical scan-out.
  function onRefresh() {
    if (!ready || destroyed || document.hidden || canvas.hidden || desktopPaused || switchingDesktop) {
      discardSurface();
      drawPending = false;
      refreshFrame = null;
      return;
    }
    // Keep the handle until the last draw so recordFrame cannot schedule a
    // second callback for this refresh. A stream change cancels the old one.
    if (pendingSurfaceFrame) {
      try { paintSurface(); }
      catch (error) { refreshFrame = null; fallbackVideo(errorMessage(error)); return; }
    }
    refreshFrame = null;
    if (!drawPending) return;
    drawPending = false;
    if (refreshedFrames === 0 && openingMarks.has("draw")) markOpening("refresh");
    refreshedFrames++;
    recordDuration(refreshSamples, performance.now() - lastDraw);
  }
  let hostMetrics = "", sampledStream = "", displayedStream = "";
  let connectionDetails = "";
  let rtcFailure = "";
  let pipelineMetrics: Record<string, { count: number; p50_ms: number | null; p95_ms: number | null }> = {};
  function cursorFreeFrame(id?:number|null) {
    const embedded=typeof id==="number"?(frameCursorModes.get(id)??cursorEmbedded):cursorEmbedded;
    if(!embedded)return true;
    if(typeof id==="number") {frameCursorModes.delete(id);frameSourceSizes.delete(id);}
    return false;
  }

  function cancelFirstFit() {
    if (firstFit) cancelTimer(firstFit.timer);
    firstFit = null;
  }

  function finishFirstFit() {
    const fit = firstFit;
    if (!fit) return;
    cancelFirstFit();
    if (!nativeViewport) {
      // Let the socket decoder acknowledge the frame before changing codecs.
      const session = generation;
      queueMicrotask(() => {
        if (session === generation && ready && !desktopPaused && !destroyed) requestPreferredVideo(true);
      });
    }
  }

  function discardPicture() {
    cancelTimer(retainedFrameTimer);
    retainedFrameTimer = null;
    retainedFrame = false;
    canvas.hidden = true;
    // Hiding the element alone leaves the previous desktop readable.
    drawing?.clearRect(0, 0, canvas.width, canvas.height);
  }

  function expireInterruptedPicture() {
    if (!waitingForFrame || !retainedFrame) return;
    discardPicture();
    updateControls();
  }

  function presentFrame() {
    canvas.hidden = false;
    retainedFrame = lockScreenEpoch === null;
    if (waitingForFrame) {
      cancelTimer(retainedFrameTimer);
      retainedFrameTimer = null;
      waitingForFrame = false;
      canvas.inert = false;
      clearInterruption();
      updateControls();
    }
    if (lockScreenEpoch === null) preview.frame();
  }

  function recordFrame(codec: string, drawStart: number, id?: number | null, rtc = false, decodeStart?: number, decoded = drawStart) {
    const drawn = performance.now();
    if (waitingForFrame) {
      if (decodeStart !== undefined) markOpening("decodeStart", decodeStart);
      markOpening("decoded", decoded);
      markOpening("draw", drawn);
    }
    // Show this session's first image even while its mode is changing.
    presentFrame();
    if (pendingSurface && sourceWidth === pendingSurface.width && sourceHeight === pendingSurface.height) {
      finishViewport();
      // A newer size can arrive while the previous surface is still being
      // painted. Resize commands are gated like input until this point.
      scheduleAutoResize();
    }
    if (firstFit && (sourceWidth !== firstFit.width || sourceHeight !== firstFit.height)) finishFirstFit();
    if (typeof id === "number") {
      const embedded = frameCursorModes.get(id);
      if (typeof embedded === "boolean") cursor.present(embedded);
      for (const key of frameCursorModes.keys()) if (key <= id) frameCursorModes.delete(key);
      for (const key of frameSourceSizes.keys()) if (key <= id) frameSourceSizes.delete(key);
    }
    // A ready connection may still be showing the last socket frame. Switch
    // the telemetry together with the pixels, never on negotiation alone.
    const stream = (rtc ? "webrtc/" : "websocket/") +
      (codec === "JPEG" || codec === "PNG" ? "turbojpeg" : activeBackend ?? "");
    const format = codec + "/" + canvas.width + "x" + canvas.height;
    if (displayedStream !== stream || displayedFormat !== format) {
      if (displayedStream) resetDisplaySamples();
      displayedStream = stream;
      displayedFormat = format;
      connectionDetails = "";
    }
    if (!document.hidden) {
      renderedFrames++;
      if (!rtc) decodedFrames++;
      if (decodeStart !== undefined) recordDuration(decodeSamples, decoded - decodeStart);
      recordDuration(renderSamples, drawn - drawStart);
      drawPending = true;
      lastDraw = drawn;
      if (refreshFrame === null) refreshFrame = requestAnimationFrame(onRefresh);
    }
    const socketVideo = !rtc && codec === "H.264";
    // The initial socket stream may have used a different codec and backend.
    // Report the last decoded video, never a preference or an SDP offer.
    if (codec !== "PNG") {
      const backend = codec === "JPEG" ? "TurboJPEG" : activeBackend && (encoderNames[activeBackend] ?? activeBackend);
      setText("encoder-status", [codec, backend, rtc ? "" : socketFallback].filter(Boolean).join(" · "));
    }
    const parts = [rtc ? "WebRTC · " + codec : socketVideo ? "WebSocket · H.264" : codec, canvas.width + " × " + canvas.height];
    if ((socketVideo || rtc) && activeBackend) {
      parts.push(encoderNames[activeBackend] ?? activeBackend);
      // WebCodecs reports the selected preference, not the running decoder.
      if (socketVideo) {
        parts.push(translate(decodePreference === "prefer-hardware" ? "Hardware decode preferred" :
          decodePreference === "prefer-software" ? "Software decode fallback" : "Browser decoder selection"));
        parts.push(translate("Actual decoder unknown"));
        if(decodeAttempt.reason) parts.push(decodeAttempt.reason);
      }
    }
    setText("video-details", parts.join(" · ") + connectionDetails);
  }

  // Sample short foreground bursts. A permanent animation loop would wake
  // the browser on an otherwise idle desktop. Never raise the host's limit.
  let viewerHz: number | undefined;
  let cadenceFrame: number | null = null;
  let lastCadence = -Infinity;
  function sampleDisplayCadence() {
    if (document.hidden || cadenceFrame !== null || !ready || destroyed) return;
    lastCadence = performance.now();
    let previous = 0, remaining = 30;
    const samples: number[] = [];
    const step = (time: number) => {
      cadenceFrame = null;
      if (destroyed || !ready || document.hidden) return;
      const gap = time - previous;
      if (previous > 0 && gap >= 3 && gap < 40) samples.push(gap);
      previous = time;
      if (--remaining) cadenceFrame = requestAnimationFrame(step);
      else if (samples.length >= 12) {
        // Ignore occasional missed paints during a high-load connection.
        const period = samples.sort((a,b)=>a-b)[Math.floor(samples.length/4)];
        viewerHz = period < 9.6 ? 120 : period < 13.7 ? 90 : 60;
      }
    };
    cadenceFrame = requestAnimationFrame(step);
  }

  function stopMetrics() {
    if (cadenceFrame !== null) cancelAnimationFrame(cadenceFrame);
    cadenceFrame = null;
    lastCadence = -Infinity;
    viewerHz = undefined;
    cancelTimer(metricsTimer);
    metricsTimer = null;
    pendingPing = null;
    latestRtt = null;
    rttSamples.length = 0;
    resetDisplaySamples();
    pipelineMetrics = {};
    displayedStream = displayedFormat = sampledStream = hostMetrics = connectionDetails = rtcFailure = "";
    setText("performance", "RTT -- ms");
    setText("video-details", "等待画面");
  }

  function sampleMetrics() {
    metricsTimer = null;
    if (!ready || destroyed) return;
    const now = performance.now();
    const awaitingPicture = waitingForFrame && !desktopPaused && !authorizationPending && !switchingDesktop;
    const elapsedReady = connectedAt === null ? 0 : now - connectedAt;
    // A managed host can report ready, then never send its first picture.
    // Retry media once on the authorized socket. Let slow decoders and
    // first-time permission flows keep their own deadlines.
    const silent = managedID && awaitingPicture && openingMedia !== "received" && !firstFit && transportPreference !== "webrtc";
    if (!document.hidden && socket && (now - lastServerActivity >= 30_000 ||
        (awaitingPicture && elapsedReady >= (silent ? 8_000 : 45_000)))) {
      connectionFailure = "Connection stopped responding; reconnecting.";
      message(connectionFailure);
      closeSocket(socket, 4000, "Liveness timeout");
      resetSession();
      return;
    }
    if (silent && !document.hidden && openingMedia === "pending" && elapsedReady >= 2_000) {
      openingMedia = "requested";
      requestPreferredVideo();
    }
    const elapsed = now - metricsStarted;
    const fps = elapsed >= 250 ? renderedFrames * 1000 / elapsed : 0;
    const rate = (count: number) => elapsed >= 250 && !document.hidden ? (count * 1000 / elapsed).toFixed(1) : "--";
    const rendered = rate(renderedFrames);
    const decoded = rate(decodedFrames);
    const refreshed = rate(refreshedFrames);
    if (now - lastCadence >= 15000 && (fps >= 5 || lastCadence === -Infinity)) sampleDisplayCadence();
    renderedFrames = refreshedFrames = decodedFrames = 0;
    metricsStarted = now;
    const sorted = [...rttSamples].sort((first, second) => first - second);
    const p95 = sorted.length ? Math.round(sorted[Math.ceil(sorted.length * 0.95) - 1]) : "--";
    const rtt = latestRtt === null ? "--" : Math.round(latestRtt);
    const matches = displayedStream !== "" && sampledStream === displayedStream;
    const playingRTC = displayedStream.startsWith("webrtc/") && peer?.playing;
    const reducePixels = !!(playingRTC && peer?.receiverStats.reducePixels);
    if (decoderLimited !== reducePixels) {
      decoderLimited = reducePixels;
      scheduleVideoScale();
    }
    const serverP95 = (stage: string) => {
      if (!matches) return "--";
      const value = pipelineMetrics[stage]?.p95_ms;
      return typeof value === "number" && Number.isFinite(value) ? value.toFixed(1) : "--";
    };
    const view = viewerSize();
    const pixelTarget = encodingBounds(view.width, view.height, window.devicePixelRatio);
    const rect = canvas.getBoundingClientRect();
    const width = Math.round(pictureRotated ? rect.height : rect.width);
    const height = Math.round(pictureRotated ? rect.width : rect.height);
    const margins = followsWindow() && (width + 2 < view.width || height + 2 < view.height);
    const limited = pixelTarget && (sourceWidth + 2 < pixelTarget.width || sourceHeight + 2 < pixelTarget.height);
    const scaled = canvas.width + 2 < sourceWidth || canvas.height + 2 < sourceHeight;
    const details = [
      matches ? hostMetrics : "",
      translate("Desktop pixels") + " " + sourceWidth + " × " + sourceHeight + " · " +
        translate("Display area") + " " + width + " × " + height + " · DPR " + (window.devicePixelRatio || 1).toFixed(2),
      rendered === "0.0" && refreshed === "0.0" ? translate("No new video frames this interval") :
        (playingRTC ? "" : translate("Decoded") + " " + decoded + " · ") +
        translate("Drawn") + " " + rendered + " · " + translate("Visible refresh") + " " + refreshed + " FPS",
      margins ? translate("Display aspect mismatch, showing the full desktop") : "",
      limited ? translate("Source below display pixel density") : "",
      scaled ? translate("Video smaller than source") : "",
      translate("Capture work") + " P95 " + serverP95("capture") + " ms · " +
        translate("Queue") + " P95 " + serverP95("queue") + " ms · " + translate("Encode") + " P95 " + serverP95("encode") + " ms",
      playingRTC ? "" : translate("Socket send") + " P95 " + serverP95("send") + " ms · ACK P95 " + serverP95("ack") +
        " ms · " + translate("Decode wait") + " P95 " + p95ms(decodeSamples) + " ms",
      translate("Drawn") + " P95 " + p95ms(renderSamples) + " ms · " + translate("Next refresh") + " P95 " + p95ms(refreshSamples) + " ms",
    ];
    if (playingRTC && peer?.metrics) {
      details.push(peer.metrics, peer.receiverStats.details, translate("Input transport")+" · " + (peer.input?.active ? "DataChannel" : "WebSocket"));
    }
    if (rtcFailure || (!playingRTC && socketFallback)) details.push(rtcFailure || socketFallback);
    if (audioEnabled) details.push(`${translate("Audio")} ${audioCodec}${audioPlayback ? ` · ${translate("Buffer")} ${Math.round(audioPlayback.bufferMs)} ms · ${translate("Underruns")} ${audioPlayback.underruns} · ${translate("Dropped samples")} ${audioPlayback.dropped}` : ""}`);
    connectionDetails = (matches && pipelineMetrics.encode) || playingRTC ? "\n"+details.filter(Boolean).join("\n") : "";
    const description=element("video-details").textContent?.split("\n")[0];
    if (description) setText("video-details",description+connectionDetails);
    element("performance").setAttribute("title", details.join("\n"));
    setText("performance", `RTT ${rtt} ms · P95 ${p95} ms`);
    if (pendingPing && now - pendingPing.started >= 5000) {
      pendingPing = null;
      latestRtt = null;
      setText("performance", `RTT 超时 · P95 ${p95} ms`);
    }
    if (!pendingPing && !document.hidden) {
      const id = ++pingSequence;
      pendingPing = { id, started: now };
      if (!send({ type: "ping", id, ...(viewerHz ? { refresh_hz: viewerHz } : {}) })) pendingPing = null;
    }
    if (ready && !destroyed) metricsTimer = setTimeout(sampleMetrics, 1000);
  }

  function listen<Name extends keyof (WindowEventMap & DocumentEventMap)>(target: EventTarget, name: Name, handler: (event: (WindowEventMap & DocumentEventMap)[Name]) => void, config: AddEventListenerOptions = {}) {
    target.addEventListener(name, handler as EventListener, { ...config, signal: listeners.signal });
  }

  function message(value: string) { setText("message", value); }

  function setToolsOpen(open: boolean, focus = false) {
    if (open) { lightBook?.cancel(); release(); unlockKeyboard(); }
    if (options.onToolsOpen) {
      options.onToolsOpen(open, focus);
      requestAnimationFrame(() => { if (!destroyed) layoutTools(); });
      return;
    }
    element("tool-panel").hidden = !open;
    tools.classList.toggle("is-open", open);
    element("tools-toggle").setAttribute("aria-expanded", String(open));
    element("tools-toggle").setAttribute("aria-label", open ? "收起桌面工具栏" : "打开桌面工具栏");
    layoutTools();
    if (focus) (open ? toolHandle : canvas).focus({ preventScroll: true });
  }

  function validDimensions(width: number, height: number) {
    return Number.isInteger(width) && Number.isInteger(height) && width >= 1 && height >= 1 &&
      width <= 8192 && height <= 8192 && width * height <= 33554432;
  }

  function resizeCanvas(width: number, height: number, id?: number | null) {
    const source = typeof id === "number" ? frameSourceSizes.get(id) : undefined;
    const nextWidth = source?.width ?? (videoScaling ? sourceWidth : width);
    const nextHeight = source?.height ?? (videoScaling ? sourceHeight : height);
    const sourceChanged = sourceWidth !== nextWidth || sourceHeight !== nextHeight;
    const changed = canvas.width !== width || canvas.height !== height || sourceChanged;
    sourceWidth = nextWidth;
    sourceHeight = nextHeight;
    if (lastRequestedSize === `${sourceWidth}x${sourceHeight}`) lastRequestedSize = null;
    if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height;
    if (changed) {
      canvas.style.setProperty("--desktop-aspect", String(sourceWidth / sourceHeight));
      updateCanvasDensity();
    }
    // A native restore does not send a viewport acknowledgement. Use the
    // captured source dimensions, never the scaled video or a requested mode.
    if (sourceChanged && nativeViewport && ready && !adjustingDisplay() && lockScreenEpoch === null) {
      reflectSize(sourceWidth, sourceHeight);
      if (selectedOutput) {
        desktopOutputs = desktopOutputs.map(output => output.name === selectedOutput
          ? { ...output, width: sourceWidth, height: sourceHeight } : output);
        updateControls();
      }
    }
    if (sourceChanged) pictureZoom.reset();
    if (changed) pictureZoom.layout();
    if (changed) publishSessionView();
  }

  function publishSessionView() {
    if (!options.onSessionView) return;
    const next: SessionView = {
      mode: followsWindow() ? "fit" : windowMode,
      fullscreen: isDesktopFullscreen(),
      strategy: strategyPreference, transport: transportPreference, width: sourceWidth, height: sourceHeight,
      macCursor: remoteMac && lockScreenEpoch === null ? macCursor : undefined,
      keyboardCaptured, remoteInput, version: element("software-version").textContent ?? "", output: selectedOutput ?? "",
    };
    if (publishedView && (Object.keys(next) as (keyof SessionView)[]).every((key) => publishedView![key] === next[key])) return;
    publishedView = next;
    options.onSessionView(next);
  }

  function viewerSize() {
    const bounds = mobile?.bounds();
    const width = bounds?.width ?? viewport.clientWidth;
    const height = bounds ? bounds.height - bounds.bar : viewport.clientHeight;
    return pictureRotated ? { width: height, height: width, bounds } : { width, height, bounds };
  }

  function updateCanvasDensity() {
    const ratio = Number.isFinite(window.devicePixelRatio) && window.devicePixelRatio > 0 ? window.devicePixelRatio : 1;
    canvas.style.setProperty("--desktop-native-width", `${sourceWidth / ratio}px`);
    const matchedDensity = followsWindow() && lastAutoResolution === `${sourceWidth}x${sourceHeight}@${ratio}`;
    const view = viewerSize();
    // Geometry is determined by the actual captured mode. A driver that
    // rejects the requested ratio must not stretch or crop the desktop.
    viewport.classList.toggle("native-pixel-fit", !view.bounds && !nativeViewport && desktopMode !== "physical" && matchedDensity);
  }

  function updateControls() {
    publishSessionView();
    viewport.classList.toggle("physical-desktop", nativeViewport || desktopMode === "physical");
    mobile?.update();
    updateCanvasDensity();
    const recovery = wanted && failures >= 4 && !authorizationPending
      ? {showAfter: interruption + 8000, retryAt, retry: retryConnection} : undefined;
    options.onControls?.({ ready: ready && !desktopPaused, authorizationPending, wanted, waitingForFrame,
      standby, toggleStandby: standby || standbySupported || desktopChoices.some(d => d.standby_supported)
        ? toggleStandby : undefined,
      switchApp: lockScreenEpoch === null ? switchApp : undefined,
      sendCommandSpace: lockScreenEpoch === null && appleClipboard && !mobile?.isTouch() ? sendCommandSpace : undefined,
      switchAppShortcut: remoteMac && mobile?.isTouch()
        ? (isAndroidPlatform() ? "Ctrl+Alt+Tab" : "Ctrl+Option+Tab") : undefined,
      requestSecurityOptions: ready && remoteWindows && lockScreenEpoch === null ? requestSecurityOptions : undefined,
      retainedFrame: retainedFrame && waitingForFrame, recovery, audioAvailable: audioAvailable && lockScreenEpoch === null, audioEnabled: audioEnabled && audioContext?.state === "running", resizeAvailable: resizeAvailable && lockScreenEpoch === null, desktopMode,
      switchingDesktop, refreshingDesktops, choices: desktopChoices, outputs: desktopOutputs });
    for (const id of controls) element(id).disabled = !ready || desktopPaused;
    for (const id of ["width", "height", "apply-size"] as const) element(id).disabled = !ready || desktopPaused || lockScreenEpoch !== null || !resizeAvailable;
    element("resize").setAttribute("aria-disabled", String(!ready || !resizeAvailable));
    element("resize").setAttribute("title", translate(nativeViewport ? "临时调整本机桌面，断开后恢复" : resizeAvailable ? "调整虚拟桌面分辨率" : "物理桌面不支持更改显示器分辨率"));
    element("desktop-controls").hidden = desktopChoices.length === 0;
    element("desktop-source").disabled = desktopChoices.length === 0;
    element("desktop-source").value = desktopMode;
    element("monitor-controls").hidden = desktopMode !== "physical" || desktopChoices.length === 0;
    element("monitor-source").disabled = switchingDesktop || desktopOutputs.length === 0;
    element("audio").disabled = !ready || desktopPaused || lockScreenEpoch !== null || !audioAvailable;
    const audioLabel = audioContext && (!audioEnabled || audioContext.state === "running") ? "关闭声音" : "开启声音";
    for (const attribute of ["aria-label", "title", "data-tip"]) element("audio").setAttribute(attribute, translate(audioLabel));
    element("audio").setAttribute("aria-pressed", String(audioEnabled && audioContext?.state === "running"));
    for (const attribute of ["aria-label", "title", "data-tip"]) element("connection").setAttribute(attribute, translate(wanted ? "断开连接" : "重新连接"));
  }

  function send(command: Record<string, unknown>) {
    if (!ready || !socket || socket.readyState !== WebSocket.OPEN) return false;
    // Keep the first frame visible while the host changes mode. Input in
    // the old coordinate space must never land on the new desktop, including
    // via SCTP, and must not be queued for replay. Releases still pass.
    if ((desktopPaused || (waitingForFrame && canvas.inert) || adjustingDisplay()) &&
        ["move", "button", "key", "chord", "scroll", "text", "lock_screen_text", "clipboard_get", "clipboard_set", "clipboard_paste_text", "clipboard_image_start", "clipboard_image_chunk", "clipboard_image_paste", "resize"].includes(String(command.type))) return false;
    if (lockScreenEpoch !== null && String(command.type).startsWith("clipboard_")) return false;
    if (openingVideo && ["button", "key", "chord", "scroll", "text", "lock_screen_text"].includes(String(command.type))) openingVideo.input = true;
    if (socket.bufferedAmount > 262144) {
      message("Connection is too slow; reconnecting to release input safely.");
      closeSocket(socket, 4001, "Input backpressure");
      resetSession();
      return false;
    }
    try {
      if (peer?.playing && lockScreenEpoch === null && !switchingDesktop) {
        const handled = peer.input?.route(command);
        if (handled !== undefined) return handled;
      }
      socket.send(JSON.stringify(command));
      return true;
    } catch {
      closeSocket(socket);
      resetSession();
      return false;
    }
  }

  function release() {
    clipboardKeyEvent = null;
    tabletSwitchActive = alternateSwitchHeld = false;
    mobile?.endModifiedAction();
    lightBook?.reset();
    screenTrackpad?.reset();
    if (moveFrame !== null) cancelAnimationFrame(moveFrame);
    moveFrame = null;
    pendingMove = null;
    clearTrackpadMove();
    send({ type: "release" });
    stopRepeating(); keys.clear(); deferredMeta.clear(); localMeta=false;
    buttons.clear();
    const pointers = [...capturedPointers];
    capturedPointers.clear();
    for (const pointerId of pointers) {
      if (canvas.hasPointerCapture(pointerId)) canvas.releasePointerCapture(pointerId);
    }
  }

  function stopAudio(notify = true) {
    peer?.stopAudio();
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

  function resetSession() {
    securityOptionsSupported = false;
    options.onSecurityNotice?.("");
    pendingChoices = null;
    openingEpoch++;
    cancelFirstFit();
    // Bridge a brief transport retry once. Failed attempts must never
    // extend the visibility of a previously authorized desktop.
    if (!retainedFrame || !wanted || socket || failures || switchingDesktop || lockScreenEpoch !== null ||
        desktopPaused || authorizationPending || document.hidden || navigator.onLine === false) {
      discardPicture();
    }
    cancelOpeningVideo();
    waitingForFrame = true;
    canvas.inert = retainedFrame;
    setText("encoder-status", "");
    socketFallback = "";
    rtcAvailable = false;
    releasePeer();
    desktopInitializing = false;
    authorizationPending = false;
    pictureZoom.reset();
    cursorSession = null;
    cursor.reset(); frameCursorModes.clear(); frameSourceSizes.clear();
    videoScaling = false;
    lastVideoBounds = null;
    decoderLimited = false;
    cancelTimer(videoScaleTimer); videoScaleTimer = null;
    clipboard.reset();
    uploads.reset();uploadAvailable=false;richClipboard=false;
    clipboardSession=null;clipboardSync=false;
    keyChords = false;
    imageClipboard = false; textClipboard = false; clipboardTextInput = false;
    lockScreenEpoch = null;
    resizeScaleAvailable = false;
    resizeScales = LEGACY_SCALES;
    lastAutoResolution = null;
    mobile?.endModifiedAction();
    lightBook?.reset();
    screenTrackpad?.reset();
    clearTrackpadMove();
    mobile?.reset(retainedFrame);
    discoveryRequest += 1;
    discoveryController?.abort(); discoveryController = null;
    refreshingDesktops = false;
    canvas.style.setProperty("cursor", "default");
    unlockKeyboard();
    stopMetrics();
    cancelTimer(autoResizeTimer);
    autoResizeTimer = null;
    finishViewport();
    lastRequestedSize = null;
    ready = false;
    controlRelease = false;
    generation += 1;
    pendingFrame = null;
    clipboardPending = false;
    audioAvailable = false;
    audioSession = null;
    frameAcknowledgements = false;
    losslessAvailable = false;
    sequencedFrames = false;
    pendingFrameId = null;
    closeVideo();
    stopRepeating(); keys.clear(); deferredMeta.clear(); localMeta=false;
    buttons.clear();
    release();
    stopAudio(false);
    updateControls();
  }

  function waitForClose(current: WebSocket) {
    // A Close frame can be lost by a proxy. Desktop switches still require
    // explicit control release. A failed transport may retry: the server's
    // exclusive-controller gate rejects it until the old connection expires.
    if (wanted && current === socket && closeTimer === null) {
      closeTimer = setTimeout(() => {
        closeTimer = null;
        if (current !== socket) return;
        cancelTimer(connectionTimer);
        connectionTimer = null;
        current.onopen = current.onmessage = current.onerror = current.onclose = null;
        current.close(4000, "Control release timeout");
        socket = null;
        releasingSocket = null;
        connectedAt = null;
        const releaseTimedOut = switchingDesktop;
        switchingDesktop = false;
        if (releaseTimedOut) wanted = false;
        connectionFailure = releaseTimedOut
          ? "Previous connection did not close within 3 seconds. Reconnect or select another desktop."
          : "Connection close timed out; retrying.";
        resetSession();
        setText("state", "Disconnected");
        desktopStatus(connectionFailure);
        message(connectionFailure);
        if (!releaseTimedOut) scheduleRetry();
      }, 3000);
    }
  }

  function closeSocket(current: WebSocket, code = 1000, reason = "") {
    waitForClose(current);
    current.close(code, reason);
  }

  function completeRelease(current: WebSocket) {
    if (current !== socket || current !== releasingSocket || !switchingDesktop) return;
    cancelTimer(closeTimer);
    closeTimer = null;
    cancelTimer(connectionTimer);
    connectionTimer = null;
    current.onopen = current.onmessage = current.onerror = current.onclose = null;
    releasingSocket = null;
    socket = null;
    switchingDesktop = false;
    current.close(1000, "Switch desktop");
    updateControls();
    connect();
  }

  function armReadinessTimeout(current: WebSocket, delay: number) {
    cancelTimer(connectionTimer);
    connectionTimer = setTimeout(() => {
      connectionTimer = null;
      if (socket !== current || ready) return;
      if (desktopInitializing && !interruption) wanted = false;
      connectionFailure = desktopInitializing
        ? "Desktop initialization timed out. Reconnect to try again."
        : "Desktop readiness timed out; reconnecting.";
      message(connectionFailure);
      desktopStatus(`${desktopLabel()}连接超时，可切回虚拟桌面。`);
      closeSocket(current, 4000, "Readiness timeout");
      resetSession();
    }, delay);
  }

  function connect() {
    if (!wanted || destroyed || socket || retryTimer !== null) return;
    if (navigator.onLine === false) { setText("state", "Waiting for network"); return; }
    setText("state", "Connecting");
    const url = openingDesktopURL(desktopConfirmed ? desktopMode : undefined, standby, transportPreference);
    // Only a previously identified native host can use a virtual primary.
    // Leave the first connection, physical output and manual layouts alone.
    if (desktopConfirmed && desktopMode === "virtual" && (remoteMac || remoteWindows) &&
        followsWindow() && !document.hidden && lockScreenEpoch === null) {
      const view = viewerSize();
      if (view.width > 0 && view.height > 0) {
        const {width, height, scale} = sharedDesktopResolution(view.width, view.height,
          window.devicePixelRatio || 1, remoteMac, initialDisplayScale);
        url.searchParams.set("initial_viewport", `${width}x${height}@${scale}`);
      }
    }
    if (desktopMode === "physical" && selectedOutput) url.searchParams.set("output", selectedOutput);
    const takingOver = takeoverRequested;
    takeoverRequested = false; // A retry must never evict another window without fresh consent.
    if (takingOver) url.searchParams.set("takeover", "true");
    if (desktopChoices.length) desktopStatus(`正在连接${desktopLabel()}，尚未确认${selectedOutput ? ` · ${selectedOutput}` : ""}。`);
    let current;
    for (const stage of openingMarks) performance.clearMarks?.("desktop." + stage);
    openingMarks.clear();
    const opening = options.opening;
    try {
      if (opening?.socket && opening.socket.url === url.href && opening.socket.readyState === WebSocket.CONNECTING) {
        current = opening.socket;
        opening.socket = undefined;
        markOpening("connect", opening.started);
      } else {
        markOpening("connect");
        current = new WebSocket(url);
      }
    } catch (error) {
      connectionFailure = `Could not connect: ${errorMessage(error)}`;
      message(connectionFailure);
      scheduleRetry();
      return;
    }
    socket = current;
    armReadinessTimeout(current, takingOver ? 30000 : 15000);
    current.binaryType = "arraybuffer";
    current.onopen = () => {
      if (current !== socket || !wanted || destroyed) { current.close(); return; }
      markOpening("open");
      setText("state", "Waiting for desktop");
      message("Connected; waiting for server readiness.");
    };
    current.onmessage = (event) => {
      if (current !== socket || !wanted || destroyed) return;
      lastServerActivity = performance.now();
      if (switchingDesktop) {
        if (typeof event.data === "string") {
          try {
            const type = JSON.parse(event.data)?.type;
            if (type === "released") completeRelease(current);
            else if (type === "controller_busy" || type === "controller_replaced") receiveJSON(event.data);
          } catch {}
        }
        return;
      }
      if (typeof event.data === "string") {
        receiveJSON(event.data);
      } else if (ready && !desktopPaused && event.data instanceof ArrayBuffer && event.data.byteLength > 1) {
        const kind = new Uint8Array(event.data, 0, 1)[0];
        if (transportPreference === "webrtc" && kind !== 2) return;
        if (peer?.playing && (kind === 1 || kind === 3)) return;
        if (waitingForFrame && (kind === 1 || kind === 3 || kind === 4)) {
          openingMedia = "received";
          markOpening("socketVideo");
        }
        if (kind === 1 && event.data.byteLength <= 16777216) {
          pendingFrame = { data: event.data.slice(1), generation, videoToken, openingEpoch, id: pendingFrameId };
          pendingFrameId = null;
          void decodeFrames();
        } else if (kind === 2) {
          if (audioSession === null) receiveAudio(event.data);
        } else if (kind === 3 && event.data.byteLength <= 16777216) {
          const id = pendingFrameId;
          pendingFrameId = null;
          receiveVideo(event.data, id);
        } else if (kind === 4) {
          const id = pendingFrameId; pendingFrameId = null;
          receiveDesktopUpdate(event.data, id);
        }
      }
    };
    current.onerror = () => {
      if (current !== socket || switchingDesktop || !wanted) return;
      desktopStatus(`${desktopLabel()}连接失败，请检查会话是否可用，或切回虚拟桌面。`);
      connectionFailure ||= "Connection failed. Check browser authentication, server availability, or another active controller.";
      message(connectionFailure);
      closeSocket(current);
    };
    current.onclose = (event) => {
      if (current !== socket) return;
      if (event.code === 4001 && wanted) receiveJSON('{"type":"controller_replaced"}');
      cancelTimer(connectionTimer);
      connectionTimer = null;
      cancelTimer(closeTimer);
      closeTimer = null;
      socket = null;
      releasingSocket = null;
      if (connectedAt !== null && performance.now() - connectedAt >= 10_000) retries = 0;
      connectedAt = null;
      if (desktopInitializing && !ready && !switchingDesktop && !interruption) {
        wanted = false;
        connectionFailure ||= "Desktop initialization stopped. Reconnect to try again.";
        message(connectionFailure);
        desktopStatus(connectionFailure);
      }
      resetSession();
      setText("state", "Disconnected");
      if (switchingDesktop) {
        switchingDesktop = false;
        updateControls();
        connect();
      } else if (wanted) {
        scheduleRetry();
      } else if (!desktopChoices.length) {
        // Connection teardown can cancel the first desktop discovery.
        void refreshDesktops();
      }
    };
  }

  function clearInterruption() {
    relaunch?.abort();
    relaunch = null;
    retries = failures = interruption = retryAt = 0;
  }

  async function retryConnection() {
    if (!wanted || destroyed || socket || relaunch) return;
    cancelTimer(retryTimer);
    retryTimer = null;
    retryAt = 0;
    // The first backoff is at most 600 ms. Bound the rest of the warm
    // reconnect, including a stalled handshake, from the original loss.
    if (retainedFrame && waitingForFrame && retainedFrameTimer === null) {
      const remaining = interruption + 1500 - Date.now();
      if (remaining <= 0) discardPicture();
      else retainedFrameTimer = setTimeout(expireInterruptedPicture, Math.min(1500, remaining));
    }
    updateControls();
    // A managed host may have rebooted and registered its agent without
    // starting the desktop service. Try the warm socket once before launch.
    const startHost = !failures && document.querySelector?.('meta[name="lazycat-managed-desktop"]')?.getAttribute("content") === "launch";
    if (managedID && (failures >= 2 || startHost) && navigator.onLine !== false) {
      const request = new AbortController();
      relaunch = request;
      const deadline = setTimeout(() => request.abort(), 15000);
      try {
        const response = await fetch("/api/hosts/"+managedID+"/connect", {
          method: "POST", headers: {"Content-Type":"application/json"}, body:"{}", signal:request.signal,
        });
        if (request !== relaunch) return;
        if (response.redirected || response.status === 401 || response.status === 403) {
          wanted = false;
          message("Remote access is unavailable. Check your sign-in and device permissions.");
          resetSession();
          return;
        }
        if (!response.ok) { scheduleRetry(); return; }
      } catch {
        if (request === relaunch) scheduleRetry();
        return;
      } finally {
        cancelTimer(deadline);
        if (request === relaunch) relaunch = null;
      }
    }
    connect();
  }

  function scheduleRetry() {
    if (!wanted || destroyed || retryTimer !== null) return;
    if (navigator.onLine === false) {
      expireInterruptedPicture();
      setText("state", "Waiting for network");
      return;
    }
    interruption ||= Date.now();
    failures++;
    // During a short host restart a missed attempt must not add a full
    // 30 seconds after the device is back online. Keep prolonged outages
    // and standalone connections on the usual exponential backoff.
    const cap = managedID && Date.now() - interruption < 120_000 ? 4000 : 30_000;
    const base = Math.min(cap, 500 * 2 ** Math.min(retries++, 6));
    const delay = Math.round(Math.min(cap, base * (0.8 + Math.random() * 0.4)));
    setText("state", `Reconnecting in ${delay / 1000}s`);
    retryAt = Date.now() + delay;
    retryTimer = setTimeout(retryConnection, delay);
    updateControls();
  }

  function disconnect() {
    clearInterruption();
    wanted = false;
    takeoverRequested = false;
    switchingDesktop = false;
    releasingSocket = null;
    connectionFailure = "";
    cancelTimer(closeTimer);
    closeTimer = null;
    cancelTimer(retryTimer);
    retryTimer = null;
    cancelTimer(connectionTimer);
    connectionTimer = null;
    release();
    stopAudio();
    resetSession();
    if (socket) socket.close(1000, "Client disconnected");
    setText("state", "Disconnected");
    updateControls();
  }

  function receiveJSON(raw: string) {
    let value;
    try { value = JSON.parse(raw); } catch { message("Invalid server JSON."); return; }
    if (!value || typeof value !== "object") return;
    if (typeof value.type === "string" && value.type.startsWith("rtc_")) {
      peer?.receive(value);
      return;
    }
    if (transportPreference === "webrtc" && (value.type === "frame_id" || value.type === "video_config")) return;
    if (value.type === "output_removed" && desktopMode === "physical" && !switchingDesktop) {
      peer?.input?.stop(false);
      preview.invalidate(false);
      uploads.reset();
      disconnect();
      selectedOutput = null;
      connectionFailure = "Monitor disconnected. Select an available display.";
      populateDesktops({desktops: desktopChoices, outputs: value.outputs});
      message(connectionFailure);
      desktopStatus(connectionFailure);
      return;
    }
    if (clipboard.receive(value)) return;
    if (value.type === "controller_busy" || value.type === "controller_replaced") {
      preview.invalidate(false);
      uploads.reset();
      const ownership = value.type === "controller_replaced" ? "replaced" : value.takeover_available === true ? "busy" : "unavailable";
      wanted = false;
      takeoverRequested = false;
      cancelTimer(retryTimer); retryTimer = null;
      cancelTimer(connectionTimer); connectionTimer = null;
      cancelTimer(closeTimer); closeTimer = null;
      switchingDesktop = false;
      releasingSocket = null;
      connectionFailure = ownership === "replaced"
        ? "Remote desktop is connected in another window."
        : ownership === "busy" ? "Another window is using the remote desktop."
        : "Another controller is using the remote desktop. Disconnect it before reconnecting.";
      resetSession();
      setText("state", "Disconnected");
      message(connectionFailure);
      desktopStatus(connectionFailure);
      options.onOwnership?.(ownership);
      socket?.close(1000, "Controller unavailable");
    } else if (value.type === "desktop_initializing" && !ready && socket) {
      desktopInitializing = true;
      authorizationPending = value.requires_consent === true;
      // Never automatically reissue a system permission prompt.
      if (value.requires_consent !== false) {
        discardPicture();
        clearInterruption();
      }
      updateControls();
      // Portal consent and first-frame capture have a bounded server deadline.
      // A broken initialization must not automatically reopen consent.
      armReadinessTimeout(socket, 60000);
    } else if (value.type === "ready") {
      // A proxy or an older host may have discarded a source request. Do not
      // display or control the physical screen under a virtual desktop label.
      if ((desktopMode === "virtual" && (pendingSelection?.source ?? preferredSource) === "virtual" && value.desktop !== "virtual") ||
          (standby && (value.standby !== true || value.desktop !== "virtual"))) {
        wanted = false;
        connectionFailure = standby ? "Monitor standby could not be verified." : "Virtual desktop was not activated.";
        discardPicture();
        message(connectionFailure);
        desktopStatus(connectionFailure);
        if (socket) closeSocket(socket);
        void refreshDesktops();
        return;
      }
      const { width, height } = value;
      if (!validDimensions(width, height)) {
        message("Server supplied an invalid desktop size.");
        return;
      }
      markOpening("ready");
      openingMedia = "pending";
      sourceWidth = width; sourceHeight = height;
      if (lockEpoch(value.lock_screen_epoch) !== null) {
        discardPicture();
      }
      // Preparing the new backing store normally blanks the old picture.
      // Preserve it also when the desktop comes back at a different size.
      if (retainedFrame && (canvas.width !== width || canvas.height !== height)) {
        const snapshot = document.createElement("canvas");
        snapshot.width = canvas.width;
        snapshot.height = canvas.height;
        const context = snapshot.getContext?.("2d");
        context?.drawImage(canvas, 0, 0);
        resizeCanvas(width, height);
        if (context) drawing?.drawImage(snapshot, 0, 0, width, height);
      } else resizeCanvas(width, height);
      cursorEmbedded = value.cursor === "embedded";
      cursor.present(cursorEmbedded);
      if (document.activeElement !== element("width") && document.activeElement !== element("height")) {
        reflectSize(width, height);
      }
      ready = true;
      desktopInitializing = false;
      authorizationPending = false;
      desktopPaused = false;
      lockScreenEpoch = lockEpoch(value.lock_screen_epoch);
      keyChords = value.key_chords === true;
      imageClipboard = value.image_clipboard === true;
      textClipboard = value.text_clipboard === true;
      clipboardTextInput = value.clipboard_text_input === true;
      uploadAvailable=value.upload===true;
      richClipboard=value.rich_clipboard===true;
      binaryClipboard=value.clipboard_binary===true;
      clipboardSession=typeof value.clipboard_session==="string"&&/^[0-9a-f]{32}$/.test(value.clipboard_session)?value.clipboard_session:null;
      clipboardSync=value.clipboard_sync===true;
      resizeScaleAvailable = value.resize_scale === true;
      resizeScales = Array.isArray(value.resize_scales) ? CAPTURE_SCALES.filter(scale => value.resize_scales.includes(scale)) : LEGACY_SCALES;
      lastAutoResolution = null;
      controlRelease = value.control_release === true;
      connectionFailure = "";
      if (typeof value.version === "string" && value.version.length <= 64 && /^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.+-]+)?$/.test(value.version)) {
        setText("software-version", `v${value.version}`);
      }
      desktopMode = value.desktop === "physical" ? "physical" : "virtual";
      standby = value.standby === true;
      standbySupported = value.standby_supported === true;
      commitDesktopSelection(desktopMode);
      remoteMac = value.desktop_backend === "macos";
      remoteWindows = value.desktop_backend === "windows";
      securityOptionsSupported = remoteWindows && value.security_options === true;
      desktopConfirmed = true;
      // Headless fallback can return a different source than requested.
      selectWindowSource(value.desktop);
      nativeViewport = value.viewport === true && (desktopMode === "physical" || remoteMac || remoteWindows);
      finishViewport();
      updateCanvasDensity();
      selectedOutput = desktopMode === "physical" && typeof value.output === "string" ? value.output : null;
      resizeAvailable = (nativeViewport || desktopMode !== "physical") && value.resize !== false;
      desktopStatus(`已连接${desktopLabel()}${selectedOutput ? ` · ${selectedOutput}` : ""}。`);
      pendingChoices = value.desktops_pending === true ? discoveryRequest : null;
      populateDesktops(value);
      initialDisplayScale = desktopOutputs.find(output => output.name === selectedOutput)?.scale ??
        (desktopMode === "virtual" && Number.isFinite(value.output_scale) && value.output_scale > 0 ? value.output_scale : 1);
      if (value.metrics === true) {
        stopMetrics();
        metricsStarted = performance.now();
        sampleMetrics();
      }
      frameAcknowledgements = value.frame_ack === true;
      strategyV2 = value.stream_strategies_v2 === true;
      sequencedFrames = value.frame_ids === true;
      videoWindow = sequencedFrames && Number.isInteger(value.video_flow_window) ? Math.max(3, Math.min(12, value.video_flow_window)) : 3;
      losslessAvailable = transportPreference !== "webrtc" && value.lossless_updates === true && frameAcknowledgements && sequencedFrames;
      serverVideoCodecs = Array.isArray(value.video_codecs) ? value.video_codecs.filter((codec: unknown) => typeof codec === "string") : [];
      backendSelection = value.backend_selection === true;
      updateEncoderCapabilities(value.codec_capabilities);
      videoRequestIds = value.video_request_ids === true;
      videoScaling = value.video_scaling === true && frameAcknowledgements && sequencedFrames && !losslessAvailable;
      lastVideoBounds = null;
      videoRequestId = 0;
      activeBackend = null; waitingForBackend = false; rejectedBackends.clear(); resetDecodeAttempt();
      configureStreamStrategy();
      cancelTimer(connectionTimer);
      connectionTimer = null;
      connectedAt = performance.now();
      audioAvailable = value.audio === true;
      audioSession = Number.isSafeInteger(value.audio_session) && value.audio_session > 0 ? value.audio_session : null;
      opusAvailable = Array.isArray(value.audio_codecs) && value.audio_codecs.includes("opus");
      if (!audioAvailable) stopAudio(false);
      setText("state", "Connected");
      message(audioAvailable ? `Desktop ready. Audio is ${audioEnabled ? "on" : "off until enabled"}.` : "Desktop ready. Server audio is unavailable.");
      // Send the initial geometry before codec negotiation. A native resize
      // would otherwise tear down the first RTC connection immediately.
      if (nativeViewport || value.resize === true) applyAutoResize(true);
      // Negotiate bounds before starting H.264: a Retina source can exceed the
      // encoder's native dimensions even when the visible stream fits easily.
      updateDisplayMode();
      inputChannels = value.data_channel === true;
      rtcAvailable = value.rtc === true && transportPreference !== "websocket" &&
        (transportPreference === "webrtc" || !new URLSearchParams(location.search).has("no_rtc"));
      beginVideo();
      if (!ready) return;
      if (losslessAvailable) send({ type: "lossless_updates", enabled: true });
      if (sequencedFrames && frameAcknowledgements && typeof value.cursor_session === "string" && /^[0-9a-f]{32}$/.test(value.cursor_session)) {
        cursorSession = value.cursor_session;
        cursor.setAlwaysVisible(macCursor === "always");
        cursor.connect(value.cursor_session, remoteMac && lockScreenEpoch === null);
      }
      if (lockScreenEpoch === null) clipboard.connect(clipboardSession,clipboardSync);
      else preview.invalidate(true);
      updateControls();
      // The desktop can become ready underneath a stationary pointer.
      if (appleClipboard && remoteInput && !mobile?.isTouch() && keyboardCaptureWanted &&
          document.hasFocus() && !document.hidden && !options.isToolsOpen?.() && canvas.matches?.(":hover") &&
          (document.activeElement === document.body || document.activeElement === canvas)) {
        pointerInsideDesktop = true;
        focusDesktopInput();
      } else if (document.activeElement === canvas) focusDesktopInput();
      scheduleAutoResize();
      void captureKeyboard();
    } else if (value.type === "desktop_choices" && ready) {
      // Never let late discovery replace the output geometry or the user's
      // more recent manual refresh.
      if (pendingChoices === discoveryRequest && !refreshingDesktops && Array.isArray(value.desktops)) {
        populateDesktops({desktops:value.desktops,outputs:desktopOutputs,reason:discoveryReason});
        updateControls();
      }
      pendingChoices = null;
    } else if (value.type === "codec_capabilities") {
      const hadH264 = serverVideoCodecs.includes("h264");
      const backendChanged = updateEncoderCapabilities(value.codec_capabilities);
      serverVideoCodecs = Array.isArray(value.video_codecs) ? value.video_codecs.filter((codec: unknown) => typeof codec === "string") : [];
      // A background probe may enable H.264 after ready. Honor the saved codec
      // and backend choices through the normal negotiation path.
      if (ready && transportPreference !== "webrtc" && (backendChanged || !hadH264) && serverVideoCodecs.includes("h264") && videoPreference !== "jpeg") requestPreferredVideo();
    } else if (value.type === "viewport" && nativeViewport && viewportTimeout !== null && value.id === viewportRequest) {
      finishViewport();
      if (typeof value.error === "string" || !validDimensions(value.width, value.height)) {
        viewportFailed(value.error);
      } else {
        // The acknowledgment describes a captured frame, not necessarily the
        // one already drawn. Video may be smaller than the desktop, so use
        // source geometry, not the encoded canvas size, to close this gap.
        if (sourceWidth !== value.width || sourceHeight !== value.height) {
          canvas.setAttribute("aria-busy", "true");
          pendingSurface = { width: value.width, height: value.height,
            timer: setTimeout(() => viewportFailed(), 5000) };
        }
        reflectSize(value.width, value.height);
        desktopOutputs = desktopOutputs.map(output => output.name === selectedOutput
          ? { ...output, width: value.width, height: value.height, scale: value.scale ?? output.scale } : output);
        message(translate("当前桌面") + " · " + value.width + " × " + value.height);
        // If the matching pixels have not arrived yet, recordFrame will
        // remeasure the latest viewport after it releases the input gate.
        if (!pendingSurface) scheduleAutoResize();
      }
      updateControls(); publishSessionView();
      if (!peer && !desktopPaused) offerPeer(videoPreference === "h264");
    } else if (value.type === "desktop_state" && typeof value.available === "boolean") {
      const wasPaused = desktopPaused;
      desktopPaused = !value.available;
      const nextLockScreen = value.available ? lockEpoch(value.lock_screen_epoch) : null;
      const lockChanged = lockScreenEpoch !== nextLockScreen;
      lockScreenEpoch = nextLockScreen;
      if (nativeViewport && (lockChanged || (desktopPaused && pendingSurface))) {
        finishViewport();
        lastRequestedSize = lastAutoResolution = null;
      }
      if (wasPaused || lockChanged) {
        if (waitingForFrame) {
          connectedAt = performance.now();
          openingMedia = "pending";
        }
        if (nativeViewport && !desktopPaused) scheduleAutoResize();
      }
      if (typeof value.audio === "boolean") {
        audioAvailable = value.audio;
        if (!audioAvailable) stopAudio(false);
      }
      if (desktopPaused || lockChanged) {
        openingEpoch++;
        peer?.input?.stop(false);
        uploads.reset();
        preview.invalidate(desktopPaused || lockScreenEpoch!==null);
        // Pending animation callbacks and pointer captures belong to the
        // previous desktop, just like the frames in its decoder queue.
        release();
        cancelFirstFit();
        retainedFrame = false;
        releasePeer();
        stopAudio(false);
        lightBook?.reset();
        screenTrackpad.reset();
        clearTrackpadMove();
        cursor.reset(); frameCursorModes.clear(); frameSourceSizes.clear();
        clipboard.reset();
        closeVideo();
        pendingFrame = null;
        pendingFrameId = null;
        drawing?.clearRect(0, 0, canvas.width, canvas.height);
        stopRepeating(); keys.clear(); deferredMeta.clear(); localMeta=false; buttons.clear();
      }
      if (desktopPaused) desktopStatus("Desktop locked or temporarily unavailable.");
      else {
        if (openingVideo && (wasPaused || lockChanged)) beginVideo();
        else if (!peer) offerPeer(videoPreference === "h264");
        if (cursorSession) cursor.connect(cursorSession, remoteMac && lockScreenEpoch === null);
        else cursor.present(cursorEmbedded);
        if (lockScreenEpoch === null) {
          clipboard.connect(clipboardSession,clipboardSync);
          desktopStatus(`已连接${desktopLabel()}${selectedOutput ? ` · ${selectedOutput}` : ""}。`);
        } else desktopStatus("Enter your password on the system lock screen to unlock.");
      }
      updateControls();
    } else if (value.type === "pong" && pendingPing && value.id === pendingPing.id) {
      latestRtt = Math.max(0, performance.now() - pendingPing.started);
      rttSamples.push(latestRtt);
      if (value.video_metrics && typeof value.video_metrics === "object") {
        pipelineMetrics = value.video_metrics;
        const m=value.video_metrics;
        sampledStream = (m.transport ?? "websocket") + "/" + (m.encoder_backend ?? "");
        hostMetrics=(m.sample_ms === undefined || m.sample_ms >= 250) && typeof m.encode_fps==="number" && typeof m.source_fps==="number" ?
          (typeof m.capture_fps==="number" && m.capture_fps > 0 ? translate("Captured")+" "+m.capture_fps.toFixed(1)+" FPS · " : "")+
          (m.encode_fps === 0 && m.source_fps === 0 ? translate("Video idle") :
            translate("Sampled")+" "+m.source_fps.toFixed(1)+" · "+translate("Encode")+" "+m.encode_fps.toFixed(1)+" FPS")+
          " · "+translate(m.hardware===true ? "Hardware encoder" : m.hardware===false ? "Software encoder" : "Encoder acceleration unknown")+
          (Number.isInteger(m.fps_limit)?" · "+translate("Limit")+" "+m.fps_limit+" FPS":"")+
          (["desktop","detail","motion","scroll"].includes(m.scene)?" · "+translate("Scene "+m.scene):"")+(m.budget?" · "+translate("Estimate")+" "+Math.round(m.budget/1000)+" kbps":"") : "";
      }
      if (rttSamples.length > 30) rttSamples.shift();
      pendingPing = null;
    } else if (value.type === "frame_id" && Number.isSafeInteger(value.id) && value.id > 0) {
      pendingFrameId = value.id;
      if (typeof value.cursor_embedded === "boolean") frameCursorModes.set(value.id, value.cursor_embedded);
      if (videoScaling && validDimensions(value.source_width, value.source_height)) {
        frameSourceSizes.set(value.id, { width: value.source_width, height: value.source_height });
        // Bound metadata retained while an asynchronous decode is pending.
        while (frameSourceSizes.size > 120) frameSourceSizes.delete(frameSourceSizes.keys().next().value!);
      }
    } else if (value.type === "video_config" && typeof value.codec === "string") {
      if (!peer?.playing) void configureVideo(value);
    } else if (value.type === "clipboard" && typeof value.text === "string") {
      if (!clipboardPending) return;
      clipboardPending = false;
      if (validText(value.text)) {
        textBox.value = value.text;
        message("Remote clipboard loaded into the text box.");
      }
    } else if (value.type === "security_options" && securityOptionsSupported && ready) {
      const notice = value.status === "policy" ? "Windows policy does not allow remote Ctrl+Alt+Del." :
        value.status === "service" ? "Enable or update lock screen access on this PC first." :
        value.status === "requested" ? "Security options requested. Confirm any UAC prompt on the PC." :
        value.status === "busy" ? "Wait a moment before sending Ctrl+Alt+Del again." :
        value.status === "inactive" ? "Ctrl+Alt+Del needs an active, unlocked desktop." :
        "Windows did not grant access to the security options service.";
      options.onSecurityNotice?.(translate(notice));
    } else if (value.type === "error" && typeof value.message === "string") {
      if (!ready) {
        connectionFailure = `Server: ${value.message.slice(0, 2048)}`;
        if (value.retryable === false) {
          wanted = false;
          cancelTimer(connectionTimer); connectionTimer = null;
          cancelTimer(retryTimer); retryTimer = null;
          updateControls();
        }
      }
      message(`Server: ${value.message.slice(0, 2048)}`);
      desktopStatus(`${desktopLabel()}：${value.message.slice(0, 2048)}`);
    }
  }

  async function decodeFrames() {
    if (decoding) return;
    decoding = true;
    try {
      while (pendingFrame) {
        const frame = pendingFrame;
        pendingFrame = null;
        let bitmap;
        const started = performance.now();
        try {
          bitmap = await createImageBitmap(new Blob([frame.data], { type: "image/jpeg" }));
          const decoded = performance.now();
          const opening = waitingForFrame && frame.openingEpoch === openingEpoch && !peer?.playing;
          if (frame.generation === generation && (frame.videoToken === videoToken || opening) &&
              ready && wanted && !desktopPaused && !switchingDesktop && !destroyed) {
            if(!cursorFreeFrame(frame.id))continue;
            if (!validDimensions(bitmap.width, bitmap.height)) {
              message("Server supplied invalid JPEG dimensions.");
              continue;
            }
            resizeCanvas(bitmap.width, bitmap.height, frame.id);
            drawing?.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
            recordFrame("JPEG", decoded, frame.id, false, started);
          }
        } catch {
          if (frame.generation === generation && ready) message("Could not decode a desktop JPEG frame.");
        } finally {
          if (bitmap) bitmap.close();
          if (frame.generation === generation && frame.videoToken === videoToken && ready && frameAcknowledgements) acknowledgeFrame(frame.id);
        }
      }
    } finally { decoding = false; }
  }

  function receiveDesktopUpdate(data: ArrayBuffer, id: number | null) {
    const token = videoToken, session = generation;
    const active = () => token === videoToken && session === generation && ready && !destroyed;
    losslessChain = losslessChain.catch(() => {}).then(async () => {
      if (!active()) return;
      if(!cursorFreeFrame(id))return;
      const started = performance.now();
      const update = parseDesktopUpdate(data);
      if (update.width !== canvas.width || update.height !== canvas.height) throw Error("Desktop update does not match the canvas");
      const tiles = await decodeDesktopTiles(update.tiles);
      const decoded = performance.now();
      try {
        if (!active()) return;
        for (const tile of tiles) drawing?.drawImage(tile.image, tile.x, tile.y);
        recordFrame("PNG", decoded, id, false, started);
      } finally { for (const tile of tiles) tile.image.close(); }
    }).catch(() => {
      if (!active()) return;
      message("Could not decode a lossless desktop update.");
      if (socket) closeSocket(socket, 4001, "Invalid desktop update");
      resetSession();
    }).finally(() => { if (session === generation && ready) acknowledgeFrame(id); });
  }

  function discardSurface() {
    pendingSurfaceFrame?.frame.close();
    pendingSurfaceFrame = null;
  }

  function paintSurface() {
    if (!pendingSurfaceFrame) return;
    const { frame, id, started, decoded } = pendingSurfaceFrame;
    pendingSurfaceFrame = null;
    try {
      const drawStart = performance.now();
      resizeCanvas(frame.displayWidth, frame.displayHeight, id);
      drawing?.drawImage(frame, 0, 0, canvas.width, canvas.height);
      recordFrame("H.264", drawStart, id, false, started, decoded);
    } finally { frame.close(); }
  }

  function presentSocketVideo(frame: VideoFrame, id: number | null | undefined, started: number | undefined, decoded: number) {
    // Preserve the first image, isolated input and geometry changes. If the
    // decoder has a backlog, wait at most one refresh for a newer surface.
    const source = typeof id === "number" ? frameSourceSizes.get(id) : undefined;
    const changed = (source && (source.width !== sourceWidth || source.height !== sourceHeight)) ||
      frame.displayWidth !== canvas.width || frame.displayHeight !== canvas.height;
    const backlog = pendingSurfaceFrame || videoFrameIds.size || pendingVideo.length ||
      (refreshFrame !== null && decoded - lastDraw < 1000 / (viewerHz ?? 60));
    if (pendingSurfaceFrame) {
      const old = pendingSurfaceFrame;
      if (!document.hidden) {
        decodedFrames++;
        if (old.started !== undefined) recordDuration(decodeSamples, old.decoded - old.started);
      }
      discardSurface();
    }
    pendingSurfaceFrame = { frame, id, started, decoded };
    if (!backlog || waitingForFrame || pendingSurface || firstFit || changed || !displayedFormat.startsWith("H.264/")) {
      paintSurface();
    } else if (refreshFrame === null) {
      refreshFrame = requestAnimationFrame(onRefresh);
    }
  }

  function closeVideo() {
    discardSurface();
    cancelTimer(videoTimer);
    videoTimer = null;
    videoToken += 1;
    configuringVideo = false;
    pendingVideo.length = 0;
    videoFrameIds.clear();
    videoDecodeStarted.clear();
    const previous = videoDecoder;
    videoDecoder = null;
    if (previous && previous.state !== "closed") previous.close();
  }

  function acknowledgeFrame(id: number | null | undefined) {
    if (sequencedFrames) {
      if (typeof id === "number" && Number.isSafeInteger(id) && id > 0) send({ type: "frame_ack", id });
    } else send({ type: "frame_ack" });
  }

  function configureStreamStrategy() {
    if (!ready || !frameAcknowledgements) return;
    // Preserve the local choice when an older host only knows legacy values.
    let strategy: string = strategyPreference;
    if (!strategyV2) {
      if (strategy === "refresh_first") strategy = "smooth";
      if (strategy === "data_saver") strategy = "auto";
    }
    send({ type: "video_flow", enabled: true, sequenced: sequencedFrames, strategy, max_in_flight: videoWindow });
  }

  function configureVideoScale() {
    if (!ready || !videoScaling || document.hidden || destroyed) return;
    const bounds = mobile?.bounds();
    const originalPixels = windowMode === "actual" || (nativeViewport && windowMode === "original");
    const native = strategyPreference === "quality_first" || pictureZoom.active() || (!isDesktopFullscreen() && originalPixels);
    if (!native && mobile?.keyboardActive()) return;
    let width = bounds?.width ?? viewport.clientWidth;
    let height = bounds ? bounds.height - bounds.bar : viewport.clientHeight;
    if (pictureRotated) [width, height] = [height, width];
    let maxSize = native ? null : encodingBounds(width, height, window.devicePixelRatio);
    if (decoderLimited && !native && maxSize &&
        (strategyPreference === "auto" || strategyPreference === "refresh_first")) {
      const scale = strategyPreference === "refresh_first" ? 0.5 : 0.75;
      maxSize = {
        width: Math.max(1, Math.floor(Math.min(maxSize.width, sourceWidth) * scale)),
        height: Math.max(1, Math.floor(Math.min(maxSize.height, sourceHeight) * scale)),
      };
    }
    if (!strategyV2 && strategyPreference === "data_saver") {
      // Legacy hosts can still reduce pixels via their existing scale contract.
      const [w,h] = sourceWidth >= sourceHeight ? [960,540] : [540,960];
      maxSize = {width: Math.min(w, maxSize?.width ?? w), height: Math.min(h, maxSize?.height ?? h)};
    }
    const key = JSON.stringify(maxSize);
    if (key !== lastVideoBounds && send({ type: "video_scale", max_size: maxSize })) lastVideoBounds = key;
  }

  function scheduleVideoScale() {
    if (!ready || !videoScaling) return;
    cancelTimer(videoScaleTimer);
    videoScaleTimer = setTimeout(() => {
      videoScaleTimer = null;
      // The resize timer sends the settled desktop geometry first. Reversing
      // these messages briefly fits the old desktop into a new orientation.
      if (autoResizeTimer === null) configureVideoScale();
    }, 90);
  }

  function updateEncoderCapabilities(raw: unknown): boolean {
    const capabilities = Array.isArray(raw) ? raw : [];
    const select = element("encoder-backend");
    const known = capabilities.some(capability => capability?.hardware === true);
    for (const option of Array.from(select.options)) {
      if (option.value === "auto") continue;
      const capability = capabilities.find(item => item?.backend === option.value);
      option.disabled = capability?.available !== true;
      option.title = capability?.available === true ? "" : String(capability?.reason || (known ? "Hardware encoder unavailable" : "Detecting hardware encoders..."));
    }
    if (known && backendPreference !== "auto" && !capabilities.some(capability => capability?.backend === backendPreference && capability.available === true)) {
      backendPreference = "auto";
      select.value = "auto";
      // An unavailable encoder on this particular host must not reset the account preference.
      return true;
    }
    return false;
  }

  function requestVideo(codec: string, rejected?: string, failure?: string) {
    if (transportPreference === "webrtc") return;
    releasePeer(true);
    closeVideo();
    activeBackend = null;
    waitingForBackend = true;
    videoRequestId += 1;
    send({ type: "video", codec,
      ...(backendSelection && codec === "h264" ? { backend: backendPreference } : {}),
      ...(rejected ? { rejected_backend: rejected, decoder_failure: failure } : {}),
      ...(videoRequestIds ? { request_id: videoRequestId } : {}),
    });
  }

  function requestPreferredVideo(initial = false) {
    cancelOpeningVideo();
    if (transportPreference === "webrtc") {
      if (!initial || !peer) offerPeer(videoPreference === "h264");
      return;
    }
    // A virtual desktop starts with JPEG. Let it deliver the resized image
    // instead of switching streams twice while the old size is still queued.
    if (firstFit && !nativeViewport) return;
    const available = frameAcknowledgements && sequencedFrames && serverVideoCodecs.includes("h264") && window.VideoDecoder && window.EncodedVideoChunk;
    if (videoPreference !== "jpeg" && available) {
      requestVideo("h264");
    } else {
      if (!initial || videoPreference !== "auto") requestVideo("jpeg");
      if (videoPreference === "h264" && !rtcAvailable) message("H.264 is unavailable; using compatible JPEG video.");
    }
    // video_codecs describes the socket stream. HEVC is negotiated via
    // WebRTC and may work even while the AVC capability probe is pending.
    if (serverVideoCodecs.includes("h264") || (rtcAvailable && videoPreference !== "h264")) {
      offerPeer(videoPreference === "h264");
    }
  }

  // Reconnect only this desktop. Other open sessions keep their current
  // transport until the viewer is opened again.
  listen(element("video-transport"), "change", () => {
    const choice = videoTransport(element("video-transport").value);
    if (choice === transportPreference) return;
    transportPreference = choice;
    saveVideoTransport(choice);
    videoPreference = compatibleCodec();
    element("video-codec").value = videoPreference;
    publishSessionView();
    if (wanted && socket && !switchingDesktop) reopenDesktop();
  });
  listen(element("video-codec"), "change", () => {
    savedCodec = videoCodecs.find(codec => codec === element("video-codec").value) ?? "auto";
    savePreference(videoCodecKey, savedCodec);
    videoPreference = compatibleCodec();
    element("video-codec").value = videoPreference;
    if (ready) { closeVideo(); requestPreferredVideo(); }
  });
  listen(element("encoder-backend"), "change", () => {
    backendPreference = encoderBackends.includes(element("encoder-backend").value as typeof backendPreference) ? element("encoder-backend").value as typeof backendPreference : "auto";
    savePreference(encoderBackendKey, backendPreference);
    rejectedBackends.clear();
    resetDecodeAttempt();
    if (ready) { closeVideo(); requestPreferredVideo(); }
  });
  listen(element("stream-strategy"), "change", () => {
    strategyPreference = streamStrategy(element("stream-strategy").value);
    saveStreamStrategy(strategyPreference);
    configureStreamStrategy();
    configureVideoScale();
    publishSessionView();
  });

  listen(window,"storage",({key,newValue}) => {
    if (key === macCursorKey || key === null) {
      applyMacCursor(readPreference(macCursorKey, macCursorModes, "always"));
    } else if (key === toolPositionKey && !toolDrag) {
      restoreToolPosition();
      layoutTools();
    } else if (key === remoteInputKey && !mobile?.isTouch() && !!newValue && remoteInput !== (newValue === "on")) {
      release();
      remoteInput = newValue === "on";
      unlockKeyboard();
      updateKeyboardCapture();
    }
    const field = key === videoCodecKey ? "video-codec" : key === encoderBackendKey ? "encoder-backend" :
      key === streamStrategyKey ? "stream-strategy" : null;
    if (!field || !newValue) return;
    const select = element(field);
    if (select.value !== newValue && Array.from(select.options).some(o => !o.disabled && o.value === newValue)) {
      select.value = newValue;
      select.dispatchEvent(new Event("change", { bubbles: true }));
    }
  });

  function fallbackVideo(reason = "H264 decoding failed", invalidConfig = false) {
    if (transportPreference === "webrtc") return;
    closeVideo();
    if (document.hidden) { waitingForBackend = true; return; }
    if (backendSelection && activeBackend && decodeAttempt.failures < (invalidConfig ? 1 : 3)) {
      // Try a fresh IDR with hardware first. One delayed or damaged frame is
      // not a reason to force a software decoder, especially during resize.
      decodeAttempt.failures++;
      if (decodeAttempt.failures===2 && decodePreference==="no-preference") decodeAttempt.failures++;
      decodeAttempt.reason=reason.slice(0,120);
      decodeAttempt.until=performance.now()+30000;
      requestVideo("h264");
      return;
    }
    if (backendSelection && activeBackend && !rejectedBackends.has(activeBackend)) {
      rejectedBackends.add(activeBackend);
      requestVideo("h264", activeBackend, reason);
      return;
    }
    requestVideo("jpeg");
    message("H.264 is unavailable; using compatible JPEG video.");
  }

  async function configureVideo(value: {codec: string; width: number; height: number; backend?: string; fallback_reason?: string; request_id?: number}) {
    if (videoRequestIds && value.request_id !== videoRequestId) return;
    closeVideo();
    if (!waitingForFrame) pendingFrame = null;
    waitingForBackend = false;
    activeBackend = typeof value.backend === "string" && ["openh264", "turbojpeg", ...encoderBackends].includes(value.backend) ? value.backend : null;
    socketFallback = typeof value.fallback_reason === "string" ? value.fallback_reason : "";
    if (value.codec === "jpeg") return;
    const key=[activeBackend,value.codec,value.width,value.height].join("/");
    if (key!==decodeAttempt.key || performance.now()>decodeAttempt.until) {
      resetDecodeAttempt();
      decodeAttempt.key=key;
    }
    if (!/^avc1\.[0-9a-f]{6}$/i.test(value.codec) || !window.VideoDecoder || !validDimensions(value.width, value.height)) { fallbackVideo("Invalid H.264 configuration",true); return; }
    const token = videoToken;
    const session = generation;
    configuringVideo = true;
    videoTimer = setTimeout(() => {
      if (token === videoToken && session === generation && configuringVideo && ready) fallbackVideo("Decoder configuration timed out");
    }, 2000);
    try {
      const config = await supportedVideoConfig(window.VideoDecoder, value.codec, value.width, value.height, decodeAttempt.failures>=3?"software":decodeAttempt.failures===2?"auto":"hardware");
      if (token !== videoToken || session !== generation || !ready || desktopPaused || destroyed) return;
      if (!config) { fallbackVideo(`Unsupported H264 profile ${value.codec} at ${value.width}×${value.height}`); return; }
      const decoder = await createDesktopDecoder(config, {
        output(frame) {
          if (token !== videoToken || session !== generation || !ready || desktopPaused || destroyed) {
            frame.close();
            return;
          }
          if (!validDimensions(frame.displayWidth, frame.displayHeight)) {
            frame.close();
            fallbackVideo();
            return;
          }
          const decoded = performance.now();
          const id = videoFrameIds.get(frame.timestamp);
          const started = videoDecodeStarted.get(frame.timestamp);
          videoDecodeStarted.delete(frame.timestamp);
          videoFrameIds.delete(frame.timestamp);
          updateVideoWatchdog();
          if (cursorFreeFrame(id)) {
            try { presentSocketVideo(frame, id, started, decoded); }
            catch (error) { fallbackVideo(errorMessage(error)); return; }
          } else frame.close();
          // Credit means the decoder consumed this packet. Presentation has
          // its own counters and never withholds credit for a replaced frame.
          if (frameAcknowledgements) acknowledgeFrame(id);
        },
        error(error) { if (token === videoToken && session === generation && ready) fallbackVideo(error.message); },
      });
      if (token !== videoToken || session !== generation || !ready || desktopPaused || destroyed) { decoder.close(); return; }
      decodePreference = config.hardwareAcceleration ?? "no-preference";
      if(decodePreference==="prefer-hardware" && decodeAttempt.failures===1) decodeAttempt.reason="";
      videoDecoder = decoder;
      cancelTimer(videoTimer);
      videoTimer = null;
      videoDecoder.addEventListener("dequeue", () => {
        if (token === videoToken && session === generation && ready) drainVideo();
      });
      configuringVideo = false;
      drainVideo();
    } catch (error) { if (token === videoToken && session === generation && ready) fallbackVideo(error instanceof Error ? error.message : "Decoder configuration failed"); }
  }

  function updateVideoWatchdog() {
    cancelTimer(videoTimer);
    videoTimer = null;
    if (videoFrameIds.size === 0) return;
    const token = videoToken;
    const session = generation;
    videoTimer = setTimeout(() => {
      videoTimer = null;
      if (token === videoToken && session === generation && ready && !destroyed) fallbackVideo("No decoded frame within two seconds");
    }, 2000);
  }

  function receiveVideo(data: ArrayBuffer, id: number | null) {
    if (waitingForBackend) return;
    if (data.byteLength <= 10) { fallbackVideo(); return; }
    // Retain every predictive frame in the negotiated window. Raw frames are
    // dropped before encoding by the host; dropping a delta here breaks its chain.
    if (pendingVideo.length >= videoWindow) { requestVideo("h264"); return; }
    pendingVideo.push({ data, id });
    drainVideo();
  }

  function drainVideo() {
    if (configuringVideo || !videoDecoder || videoDecoder.state !== "configured") return;
    while (pendingVideo.length && videoDecoder.decodeQueueSize < 3) {
      const { data, id } = pendingVideo.shift()!;
      const view = new DataView(data);
      const timestamp = view.getUint32(2, true) + view.getUint32(6, true) * 4294967296;
      try {
        videoFrameIds.set(timestamp, id);
        videoDecodeStarted.set(timestamp, performance.now());
        updateVideoWatchdog();
        videoDecoder.decode(data, timestamp, view.getUint8(1) === 1);
      } catch (error) {
        fallbackVideo(error instanceof Error ? error.message : "Decoder rejected frame");
        return;
      }
    }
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
      const active = () => session === generation && audioContext === context && ready && !document.hidden;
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
    if (desktopPaused || lockScreenEpoch !== null) return;
    if (audioContext) {
      if (audioEnabled && audioContext.state !== "running") resumeInterruptedAudio();
      else stopAudio();
      return;
    }
    if (!ready || !audioAvailable) return;
    const session = generation;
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
      if (session === generation && audioContext === context && ready && !document.hidden && peer?.useAudio(context)) {
        audioCodec = "opus";
        audioEnabled = true;
        updateControls();
        return;
      }
      await useSocketAudio(context,session);
    } catch (error) {
      if (audioContext === context || (!context && session === generation)) {
        stopAudio(false);
        message("Audio unavailable: " + errorMessage(error));
      }
    }
  }
  async function useSocketAudio(context: AudioContext, session: number) {
    try {
      if (session === generation && audioContext === context && ready && !document.hidden) {
        audioCodec = await prepareAudio(context, session);
      }
      if (session !== generation || audioContext !== context || !ready || document.hidden) {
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
        const active = () => current === audioSocket && session === generation && audioContext === context && ready;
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
      if (audioContext === context || (!context && session === generation)) {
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
    if (event.target === element("audio") || element("audio").contains?.(event.target as Node) || (event.target as Element)?.closest?.('[data-mobile-action="audio"]')) return;
    resumeInterruptedAudio();
  }
  listen(document, "pointerdown", resumeAudioOnGesture, { capture: true, passive: true });
  listen(document, "keydown", resumeAudioOnGesture, { capture: true });

  function validText(text: string, limit = 65536) {
    if (new TextEncoder().encode(text).byteLength <= limit) return true;
    message(`Text is too large (maximum ${limit / 1024} KiB UTF-8).`);
    return false;
  }

  function typeText(text: string) {
    if (!ready || lockScreenEpoch !== null || !text || !validText(text, 16384)) return;
    release();
    const sent = clipboardTextInput
      ? clipboard.send({type:"clipboard_paste_text",text,shift:false})
      : send({ type: "text", text });
    if (sent) message("Text sent.");
  }

  function commitInputText(text: string) {
    if (!mobile?.isTouch() && (!pointerInsideDesktop || remoteInput)) return;
    if (lockScreenEpoch === null) typeText(text);
    else if (!desktopPaused && text && validText(text, 16384)) {
      release();
      send({ type: "lock_screen_text", epoch: lockScreenEpoch, text });
    }
  }

  function pasteText(text: string, shift=localPasteShift,html?:string) {
    if (!textClipboard && !imageClipboard) { typeText(text); return; }
    if (!ready || !text || !validText(text)) return;
    release();
    clipboard.send({ type: "clipboard_paste_text", text, shift, ...(html?{html}:{}) });
  }

  const capturedPointers = new Set<number>();
  function syncModifiers(event: KeyboardEvent | PointerEvent, flushMeta = true) {
    if (flushMeta) localMeta=false;
    for (const [flag, left, right] of [
      ["ctrlKey", "ControlLeft", "ControlRight"], ["shiftKey", "ShiftLeft", "ShiftRight"],
      ["altKey", "AltLeft", "AltRight"], ["metaKey", "MetaLeft", "MetaRight"],
    ] as const) {
      if (flag === "metaKey" && localMeta && !flushMeta) continue;
      if (flag === "metaKey" && deferredMeta.size) {
        if (!event.metaKey) deferredMeta.clear();
        else if (!flushMeta) continue;
        else {
          for (const code of deferredMeta) if (send({type:"key",code,pressed:true})) keys.add(code);
          deferredMeta.clear();
        }
      }
      if (event[flag]) {
        if (!("code" in event && (event.code === left || event.code === right)) && !keys.has(KEY_CODES[left]) && !keys.has(KEY_CODES[right])) {
          if (send({ type: "key", code: KEY_CODES[left], pressed: true })) keys.add(KEY_CODES[left]);
        }
      } else {
        for (const code of [KEY_CODES[left], KEY_CODES[right]]) {
          if (keys.delete(code)) send({ type: "key", code, pressed: false });
        }
      }
    }
  }

  function move(event: Pick<PointerEvent, "clientX" | "clientY">) {
    clearTrackpadMove();
    // Zoom and scroll can shift the canvas without a resize notification.
    // Paint and send the same clamped coordinates from one layout snapshot.
    const rect = canvas.getBoundingClientRect();
    const point = cursor.move(event.clientX, event.clientY, mobile?.bounds() ? "touch" : "mouse", rect);
    if (point) send({ type: "move", ...point });
  }

  function flushMove() {
    if (moveFrame !== null) cancelAnimationFrame(moveFrame);
    moveFrame = null;
    const event = pendingMove;
    pendingMove = null;
    if (event) move(event);
  }

  listen(toolHandle, "click", (event) => {
    if (suppressToolClick && event.detail !== 0) {
      suppressToolClick = false; event.preventDefault(); event.stopImmediatePropagation(); return;
    }
    if (!options.onToolsOpen) setToolsOpen(Boolean(element("tool-panel").hidden), true);
  }, { capture: true });
  listen(toolHandle, "pointerdown", (event) => {
    if (event.button !== 0 || toolDrag) return;
    suppressToolClick = false;
    const bounds = toolHandle.getBoundingClientRect();
    const start = mobile?.toolbarPoint(event.clientX, event.clientY) ?? { x: event.clientX, y: event.clientY };
    const topLeft = pictureRotated ? mobile!.toolbarPoint(bounds.right, bounds.top) : { x: bounds.left, y: bounds.top };
    toolDrag = { id: event.pointerId, startX: start.x, startY: start.y,
      offsetX: start.x - topLeft.x, offsetY: start.y - topLeft.y,
      x: topLeft.x, y: topLeft.y, moved: false };
    toolHandle.setPointerCapture(event.pointerId);
  });
  listen(toolHandle, "pointermove", (event) => {
    if (!toolDrag || toolDrag.id !== event.pointerId) return;
    if (event.buttons === 0) { finishToolDrag(event); return; }
    const point = mobile?.toolbarPoint(event.clientX, event.clientY) ?? { x: event.clientX, y: event.clientY };
    if (!toolDrag.moved && Math.hypot(point.x - toolDrag.startX, point.y - toolDrag.startY) < 6) return;
    toolDrag.x = point.x - toolDrag.offsetX;
    toolDrag.y = point.y - toolDrag.offsetY;
    if (!toolDrag.moved) {
      toolDrag.moved = true;
      tools.setAttribute("data-dragging", "true");
      setToolsOpen(false);
    }
    layoutTools();
  });
  function finishToolDrag(event: PointerEvent) {
    if (!toolDrag || toolDrag.id !== event.pointerId) return;
    const drag = toolDrag;
    toolDrag = null;
    tools.removeAttribute("data-dragging");
    suppressToolClick = drag.moved;
    if (drag.moved && event.type !== "pointercancel") {
      const bounds = mobile?.toolbarBounds();
      const width = bounds?.width || window.innerWidth || 1280;
      const height = bounds ? bounds.height - bounds.bar : window.innerHeight || 720;
      const handleWidth = toolHandle.offsetWidth || 40, handleHeight = toolHandle.offsetHeight || 40;
      const maxX = Math.max(12, width - handleWidth - 12), maxY = Math.max(12, height - handleHeight - 12);
      // Capture-loss events can omit coordinates. Snap from the last visible
      // drag position instead of reverting to the previous dock or using 0,0.
      const left = Math.max(12, Math.min(maxX, drag.x - (bounds?.left ?? 0)));
      const top = Math.max(12, Math.min(maxY, drag.y - (bounds?.top ?? 0)));
      const edge = nearestToolEdge(left + handleWidth / 2, top + handleHeight / 2, width, height);
      const horizontal = edge === "top" || edge === "bottom";
      const ratio = horizontal ? (left - 12) / Math.max(1, maxX - 12) : (top - 12) / Math.max(1, maxY - 12);
      toolPosition = { edge, ratio: Math.max(0, Math.min(1, ratio)) };
      saveToolPosition();
    } else layoutTools();
    if (toolHandle.hasPointerCapture(event.pointerId)) toolHandle.releasePointerCapture(event.pointerId);
  }
  for (const name of ["pointerup", "pointercancel", "lostpointercapture"] as const) listen(toolHandle, name, finishToolDrag);
  listen(window, "pointerup", finishToolDrag, { capture: true });
  listen(toolHandle, "keydown", (event) => {
    const edges: Record<string, string> = { ArrowLeft: "left", ArrowRight: "right", ArrowUp: "top", ArrowDown: "bottom" };
    if (!event.altKey || !edges[event.code]) return;
    event.preventDefault();
    toolPosition = { edge: edges[event.code], ratio: 0.5 };
    saveToolPosition();
  });
  listen(window, "resize", () => layoutTools());
  listen(document, "fullscreenchange", () => layoutTools());
  const toolObserver = window.ResizeObserver ? new window.ResizeObserver(() => layoutTools()) : null;
  toolObserver?.observe(element("tool-panel"));
  toolObserver?.observe(toolHandle);
  listen(document, "keydown", (event) => {
    if (event.key === "Escape" && !options.onToolsOpen && !element("tool-panel").hidden && !event.ctrlKey && !event.altKey && !event.shiftKey) {
      event.preventDefault();
      setToolsOpen(false, true);
    }
  });

  listen(canvas, "pointerdown", (event) => {
    if (adjustingDisplay()) { event.preventDefault(); return; }
    if ((event.pointerType === "touch" && screenTrackpadEnabled()) || mobile?.handlePointer(event, "down")) return;
    if (!ready || event.button < 0 || event.button > 2) return;
    pointerInsideDesktop = true;
    keyboardCaptureWanted = true;
    event.preventDefault();
    setToolsOpen(false);
    if (mobile?.isTouch() && !lightBookEnabled) canvas.focus({ preventScroll: true });
    else focusDesktopInput();
    void captureKeyboard();
    syncModifiers(event);
    canvas.setPointerCapture(event.pointerId);
    capturedPointers.add(event.pointerId);
    pendingMove = event;
    flushMove();
    if (!buttons.has(event.button) && send({ type: "button", button: event.button, pressed: true })) buttons.add(event.button);
  });
  listen(canvas, "pointermove", (event) => {
    if (adjustingDisplay()) return;
    if ((event.pointerType === "touch" && screenTrackpadEnabled()) || mobile?.handlePointer(event, "move")) return;
    if (!ready) return;
    const last=event.getCoalescedEvents?.().at(-1)??event;
    pendingMove = { clientX: last.clientX, clientY: last.clientY };
    if (moveFrame === null) moveFrame = requestAnimationFrame(flushMove);
  });
  listen(canvas, "pointerup", (event) => {
    if ((event.pointerType === "touch" && screenTrackpadEnabled()) || mobile?.handlePointer(event, "up")) return;
    if (buttons.has(event.button) && Number.isFinite(event.clientX) && Number.isFinite(event.clientY)) {
      pendingMove={clientX:event.clientX,clientY:event.clientY};
    }
    flushMove();
    if (buttons.delete(event.button)) send({ type: "button", button: event.button, pressed: false });
    if (!buttons.size) {
      capturedPointers.delete(event.pointerId);
      if (canvas.hasPointerCapture(event.pointerId)) canvas.releasePointerCapture(event.pointerId);
    }
  });
  listen(canvas, "pointercancel", (event) => {
    if (event.pointerType === "touch" && screenTrackpadEnabled()) return;
    if (!mobile?.handlePointer(event, "cancel")) release();
  });
  listen(canvas, "lostpointercapture", (event) => {
    if (event.pointerType === "touch") { mobile?.lostPointer(event.pointerId); return; }
    if (capturedPointers.has(event.pointerId)) release();
  });
  listen(canvas, "contextmenu", (event) => event.preventDefault());
  listen(canvas, "wheel", (event) => {
    if (!ready || event.ctrlKey || event.metaKey) return;
    event.preventDefault();
    if (desktopPaused || adjustingDisplay()) return;
    // A wheel may overtake the pointer's animation frame. Commit its target
    // before a reliable scroll snapshots the last pointer position.
    if (pendingMove) flushMove();
    if (pendingTrackpadMove) flushTrackpadMove();
    const scale = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? canvas.clientHeight : 1;
    const bounded = (value: number) => Number.isFinite(value) ? Math.max(-1000, Math.min(1000, value * scale)) : 0;
    const delta = pictureScrollDelta(event.deltaX, event.deltaY, pictureRotated);
    send({ type: "scroll", x: bounded(delta.x), y: bounded(delta.y) });
  }, { passive: false });
  // Android keyboards can omit the physical code, including on keyup.
  // Never guess a printable key while a local IME is composing.
  function physicalCode(event: KeyboardEvent) {
    if (event.code && event.code !== "Unidentified") return event.code;
    if (event.isComposing || event.keyCode === 229) return "";
    if (event.keyCode === 9) return "Tab";
    if (event.key === "Meta") return event.location === 2 ? "MetaRight" : "MetaLeft";
    if (event.keyCode >= 65 && event.keyCode <= 90) return "Key" + String.fromCharCode(event.keyCode);
    if (event.keyCode >= 48 && event.keyCode <= 57) return "Digit" + String.fromCharCode(event.keyCode);
    if (/^[a-z]$/i.test(event.key)) return "Key" + event.key.toUpperCase();
    if (/^[0-9]$/.test(event.key)) return "Digit" + event.key;
    return event.key === " " ? "Space" : event.key;
  }

  // Linux compositors and X11 repeat a held key themselves. Synthesized
  // input on macOS and Windows needs subsequent downs and just one final up.
  let repeating: { code: number; timer: Timer | null; synthetic: boolean } | null = null;
  function stopRepeating(code?: number) {
    if (!repeating || (code !== undefined && code !== repeating.code)) return;
    cancelTimer(repeating.timer);
    repeating = null;
  }
  function shortcutHeld() {
    return keys.has(KEY_CODES.ControlLeft) || keys.has(KEY_CODES.ControlRight) ||
      keys.has(KEY_CODES.AltLeft) || keys.has(KEY_CODES.AltRight) ||
      keys.has(KEY_CODES.MetaLeft) || keys.has(KEY_CODES.MetaRight);
  }
  function repeatKey(code: number) {
    if (document.hidden || (!document.hasFocus() && !nativeInput.ownsWaylandFocus())) {
      release();
      return false;
    }
    if (!keys.has(code) || destroyed || desktopPaused || shortcutHeld() ||
        !send({type: "key", code, pressed: true})) {
      stopRepeating(code);
      return false;
    }
    return true;
  }
  function pressKey(code: number, repeat = false) {
    if (repeat) {
      // Prefer the keyboard's repeat cadence if supplied. Once a touch or
      // capture-only hold has started its own timer, never run both sources.
      if (repeating?.code === code && !repeating.synthetic) {
        cancelTimer(repeating.timer);
        repeating.timer = null;
        repeatKey(code);
      }
      return keys.has(code);
    }
    if (keys.has(code)) return true;
    if (!send({ type: "key", code, pressed: true })) return false;
    keys.add(code);
    if ((!remoteMac && !remoteWindows) || code === KEY_CODES.ShiftLeft || code === KEY_CODES.ShiftRight) return true;
    stopRepeating();
    if (shortcutHeld() || !repeatableKeys.has(code)) return true;
    const hold = {code, timer: null as Timer | null, synthetic: false};
    repeating = hold;
    const tick = () => {
      if (repeating !== hold || !repeatKey(code)) return;
      hold.synthetic = true;
      hold.timer = setTimeout(tick, 40);
    };
    hold.timer = setTimeout(tick, 450);
    return true;
  }
  function liftKey(code: number) {
    stopRepeating(code);
    return keys.delete(code) && send({type: "key", code, pressed: false});
  }

  function hardwareKey(event: KeyboardEvent, editable = false) {
    if (!mobile?.isTouch() && !pointerInsideDesktop) return false;
    const name = physicalCode(event);
    // A Mac WebView can deliver Space before the native lease is ready,
    // and can omit Space-up when Command is held. Complete a single tap.
    if (appleClipboard && remoteInput && !mobile?.isTouch() && !nativeInput.active() &&
        name === "Space" && event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey &&
        !event.isComposing && event.keyCode !== 229 && lockScreenEpoch === null &&
        canCaptureKeyboard() && !switchingDesktop) {
      event.preventDefault();
      if (!event.repeat && !adjustingDisplay()) {
        if (nativeInput.acquiring()) sendCommandSpace();
        else {
          syncModifiers(event);
          pressKey(KEY_CODES.Space, false);
          liftKey(KEY_CODES.Space);
        }
      }
      return true;
    }
    if (nativeInput.active() || nativeInput.acquiring()) { event.preventDefault();return true; }
    clipboardKeyEvent = null;
    if (!ready || desktopPaused) return false;
    if ((name === "Escape" || mobileEscape(event)) && event.ctrlKey && event.altKey && event.shiftKey) {
      event.preventDefault();
      release();
      remoteInput = false;
      keyboardCaptureWanted = false;
      setToolsOpen(true);
      toolHandle.focus();
      return false;
    }
    if (adjustingDisplay()) { event.preventDefault(); return true; }
    if ((remoteInput && !mobile?.isTouch()) || (mobileLandscape && !editable && !event.isComposing && event.keyCode !== 229)) {
      const code = Object.hasOwn(KEY_CODES, name) ? KEY_CODES[name] : undefined;
      if (code === undefined) return false;
      event.preventDefault();syncModifiers(event);
      pressKey(code, event.repeat);
      return true;
    }
    if (event.isComposing || composing || event.keyCode === 229) return false;
    // A local Command+V must not become a bare Super tap in the remote
    // compositor. Defer Meta until a remote chord/click or a deliberate tap.
    if ((name === "MetaLeft" || name === "MetaRight") && !keys.has(KEY_CODES[name])) {
      event.preventDefault();
      deferredMeta.add(KEY_CODES[name]);
      syncModifiers(event, false);
      return true;
    }
    // The first printable key may start composition after keydown. Only the
    // editable field's committed text is authoritative, even for plain ASCII.
    if (editable && /^(Shift|Control|Alt)(Left|Right)$/.test(name)) return false;
    if (event.key === "Dead" || event.key === "Process" || event.getModifierState?.("AltGraph")
      || (name === "Space" && (event.ctrlKey || event.metaKey))) {
      release();
      return false;
    }
    if (editable && event.key?.length === 1 && !event.ctrlKey && !event.metaKey
      && (!event.altKey || appleClipboard)) return false;
    // Browser/Electron paste events carry local text and images even in fullscreen.
    if ((name === "KeyV" && (event.ctrlKey || event.metaKey))
      || (name === "Insert" && event.shiftKey && !event.ctrlKey && !event.altKey && !event.metaKey)) {
      localPasteShift = name === "KeyV" && event.shiftKey;
      release(); localMeta=event.metaKey;
      return false;
    }
    if(appleClipboard&&event.metaKey&&!event.ctrlKey&&!event.altKey&&!event.shiftKey
      &&(name==="KeyC"||name==="KeyX")) {
      if(event.repeat){event.preventDefault();return true;}
      if(clipboard.copyKey(KEY_CODES[name],undefined,true)) {
        event.preventDefault();release();localMeta=true;clipboardKeyEvent=KEY_CODES[name];return true;
      }
    }
    syncModifiers(event);
    const code = Object.hasOwn(KEY_CODES, name) ? KEY_CODES[name] : undefined;
    if (code === undefined) return false;
    if(!event.repeat&&!keys.has(code)&&(event.ctrlKey||event.metaKey)&&["KeyC","KeyX"].includes(name)&&clipboard.copyKey(code)) {
      event.preventDefault();keys.add(code);clipboardKeyEvent=code;return true;
    }
    event.preventDefault();
    pressKey(code, event.repeat);
    return true;
  }
  // A tablet's focused element can still be the mode switch or the page
  // body. Route bare Escape once, independently of the canvas focus.
  function mobileEscape(event: KeyboardEvent) {
    return mobile?.isTouch() && (event.code === "Escape" || event.key === "Escape" ||
      event.key === "Esc" || event.keyCode === 27 || (isAndroidPlatform() && event.key === "BrowserBack"));
  }
  function remoteKeyAllowed(event: KeyboardEvent) {
    return ready && !desktopPaused && !event.defaultPrevented && !event.isComposing && event.keyCode !== 229 &&
      !composing && !mobile?.composing() && !options.isToolsOpen?.() &&
      !document.querySelector('.settings-shell.is-open,[role="menu"][data-state="open"],[role="listbox"]') &&
      (keyboardFocused() || !document.activeElement?.matches("input,textarea,select,[contenteditable=true]"));
  }
  function remoteEscapeAllowed(event: KeyboardEvent) {
    return !event.ctrlKey && !event.altKey && !event.shiftKey && !event.metaKey && remoteKeyAllowed(event);
  }

  // Like Escape, a physical Tab can target a dock button left focused after
  // changing modes. Handle the chord before the browser moves focus.
  listen(window, "keydown", event => {
    if (!mobile?.isTouch() || physicalCode(event) !== "Tab") return;
    const command = event.metaKey && !event.altKey && !event.ctrlKey;
    // iPadOS and Android may handle Meta+Tab before the page receives Tab.
    // Option reports altKey on iPad. Keep Ctrl+Alt+Tab native on other hosts.
    const alternative = remoteMac && event.ctrlKey && event.altKey && !event.metaKey;
    if ((!command && !alternative) || !remoteKeyAllowed(event) || document.hidden || !document.hasFocus() ||
        lockScreenEpoch !== null || element("mobile-shortcuts").dataset?.panel === "settings") return;
    event.preventDefault();
    event.stopImmediatePropagation();
    if (event.repeat || adjustingDisplay()) return;
    if (alternative) {
      switchApp(event.shiftKey);
      alternateSwitchHeld = true;
      return;
    }
    // Leave Command held so repeated Tab presses cycle across several apps.
    if (tabletSwitchActive && keys.has(KEY_CODES.Tab)) liftKey(KEY_CODES.Tab);
    hardwareKey(event);
    tabletSwitchActive = keys.has(KEY_CODES.Tab);
  }, { capture: true });
  listen(window, "keydown", event => {
    if (!mobileEscape(event)) return;
    mobileEscapeDown = true;
    lastMobileEscape = performance.now();
    if (!remoteEscapeAllowed(event)) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    if (event.repeat || options.dismissMobilePanel?.()) return;
    const code = KEY_CODES.Escape;
    if (!keys.has(code) && send({ type: "key", code, pressed: true })) keys.add(code);
  }, { capture: true });
  listen(canvas, "keydown", (event) => { hardwareKey(event); });
  listen(window, "keydown", (event) => {
    if (mobile?.isTouch() && !event.defaultPrevented && event.target === document.body &&
        !options.isToolsOpen?.() && !document.querySelector(".settings-shell.is-open") &&
        (!lightBookEnabled || element("mobile-shortcuts").dataset.panel === "trackpad")) {
      hardwareKey(event);
    }
  });
  listen(window, "keyup", (event) => {
    if (nativeInput.active() || nativeInput.acquiring()) { event.preventDefault();return; }
    const escape = mobileEscape(event);
    const code = escape ? KEY_CODES.Escape : KEY_CODES[physicalCode(event)];
    if (alternateSwitchHeld) {
      // sendChord already released the physical modifiers. Don't re-press
      // them from the modifier flags on the trailing keyup events.
      if (!event.ctrlKey && !event.altKey) alternateSwitchHeld = false;
      if (!keys.has(code) && (code === KEY_CODES.Tab || ["Control", "Alt", "Shift"].includes(event.key) ||
          /^(Control|Alt|Shift)(Left|Right)$/.test(event.code))) {
        event.preventDefault();
        return;
      }
    }
    if (tabletSwitchActive && !event.metaKey) {
      // A WebView can omit Tab up, or report only the final right Command
      // up after we inferred a left Command from the Tab modifier flags.
      tabletSwitchActive = false;
      if (liftKey(KEY_CODES.Tab)) event.preventDefault();
      for (const meta of [KEY_CODES.MetaLeft, KEY_CODES.MetaRight]) {
        if (liftKey(meta)) event.preventDefault();
      }
    }
    if (escape) {
      // Chrome on Android can consume keydown to exit HTML fullscreen even
      // after keyboard.lock succeeds. Only repair that specific orphaned up.
      const now = performance.now();
      const missingDown = !mobileEscapeDown && !keys.has(code);
      mobileEscapeDown = false;
      lastMobileEscape = now;
      if (missingDown && isAndroidPlatform() && (nativeDesktopFullscreen() || (desktopFullscreen && !fullscreenFallback) || now - androidFullscreenExit < 500)
          && remoteEscapeAllowed(event)) {
        event.preventDefault();
        if (!options.dismissMobilePanel?.()) sendEscapeTap();
        return;
      }
    }
    if (!event.metaKey && (event.code==="MetaLeft"||event.code==="MetaRight")) localMeta=false;
    if (deferredMeta.delete(code) && !event.metaKey && ready && !desktopPaused && keyboardFocused()) {
      event.preventDefault();
      send({type:"key",code,pressed:true});
      send({type:"key",code,pressed:false});
    }
    if (liftKey(code)) event.preventDefault();
    if (document.activeElement === keyboardInput && !mobile?.isTouch() && !keys.size) return;
    if (ready && keyboardFocused() && (mobile?.isTouch() || pointerInsideDesktop) && !(event.code === "KeyV" && (event.ctrlKey || event.metaKey))) syncModifiers(event, false);
  });
  listen(canvas, "compositionstart", (event) => { if (remoteInput || nativeInput.active() || nativeInput.acquiring()) { event.preventDefault();return; } composing = true; release(); });
  listen(canvas, "compositionend", (event) => { composing = false;if (!remoteInput && !nativeInput.active() && !nativeInput.acquiring()) commitInputText(event.data); });
  listen(textBox, "compositionstart", () => { composing = true; });
  listen(textBox, "compositionend", () => { composing = false; });
  listen(textBox, "blur", () => { composing = false; });
  listen(document,"pointerdown",()=>{clipboardKeyEvent=null;},{capture:true});
  // Native browser/Electron menu accelerators can invoke Copy/Cut without
  // delivering the matching keydown. Never copy the hidden IME sentinel.
  for (const target of [canvas,keyboardInput,tabletInput]) {
    if (!target) continue;
    for (const type of ["copy","cut"] as const) listen(target,type,(event)=>{
      event.preventDefault();
      if(!ready||desktopPaused)return;
      const code=type==="copy"?KEY_CODES.KeyC:KEY_CODES.KeyX;
      const paired=clipboardKeyEvent===code&&clipboard.copying();
      clipboardKeyEvent=null;
      const accepted=paired||clipboard.copyKey(code,undefined,true);
      release();localMeta=appleClipboard;
      if(!accepted)message("Remote clipboard synchronization is unavailable for this desktop.");
    });
  }
  listen(canvas, "paste", (event) => { void clipboard.paste(event); });
  listen(canvas, "focus", () => { focusDesktopInput(); void captureKeyboard(); });
  listen(keyboardInput, "focus", () => { void captureKeyboard(); });
  listen(keyboardInput, "blur", () => { release(); unlockKeyboard(); });
  if (tabletInput) listen(tabletInput, "blur", release);
  for (const type of ["copy","cut"] as const) listen(document,type,(event)=>{
    if(event.target!==canvas&&event.target!==keyboardInput&&event.target!==tabletInput&&!event.defaultPrevented)clipboard.localChanged();
  });
  listen(window, "focus", () => { clipboard.localFocusEntered(); void captureKeyboard(); });
  listen(canvas, "blur", (event) => { if (!event.relatedTarget && nativeInput.ownsWaylandFocus()) return; if (event.relatedTarget !== keyboardInput) { release(); unlockKeyboard(); } });
  listen(window, "blur", () => { if (nativeInput.ownsWaylandFocus()) return; composing = false; clipboard.localFocusLeft(); release(); unlockKeyboard(); });
  listen(document, "pointermove", (event) => {
    if (event.pointerType === "touch") return;
    const bounds = canvas.getBoundingClientRect();
    const inside = event.clientX >= bounds.left && event.clientX < bounds.right && event.clientY >= bounds.top && event.clientY < bounds.bottom;
    if (inside === pointerInsideDesktop) return;
    pointerInsideDesktop = inside;
    if (!inside) { if (!mobile?.isTouch() && document.activeElement === keyboardInput) keyboardInput.blur?.(); release();unlockKeyboard(); }
    else if (ready && document.hasFocus() && !options.isToolsOpen?.()) { focusDesktopInput();void captureKeyboard(); }
  }, { capture: true });
  listen(document, "pointerout", (event) => {
    if (!event.relatedTarget && event.pointerType !== "touch") { pointerInsideDesktop = false;release();unlockKeyboard(); }
  });
  listen(document, "visibilitychange", () => {
    resetDisplaySamples();
    if (document.hidden) {
      composing = false; clipboard.localFocusLeft(); release(); stopAudio(); unlockKeyboard();
      closeVideo(); waitingForBackend = true;
    } else {
      clipboard.localFocusEntered(); scheduleAutoResize(); scheduleVideoScale();
      if (ready && !desktopPaused) requestPreferredVideo();
    }
  });
  function reconnect(takeover = false) {
    if (destroyed || ready) return;
    options.onOwnership?.(null);
    takeoverRequested = takeover;
    clearInterruption();
    wanted = true; connectionFailure = "";
    cancelTimer(retryTimer); retryTimer = null;
    updateControls();
    if (socket) closeSocket(socket, 1000, "Reconnect");
    else connect();
  }
  listen(element("connection"), "click", () => {
    if (wanted) {
      disconnect();
      // A previous success message is not a reason for disconnecting.
      message("");
    } else reconnect();
  });
  listen(element("takeover-connection"), "click", () => reconnect(true));
  listen(element("audio"), "click", () => { void toggleAudio(); });
  listen(element("desktop-source"), "change", () => {
    switchDesktop(element("desktop-source").value);
  });
  listen(element("monitor-source"), "change", () => {
    const output = element("monitor-source").value;
    if (desktopMode !== "physical") return;
    if (desktopOutputs.some((monitor) => monitor.name === output)) switchDesktop("physical", output);
  });
  async function refreshDesktops() {
    if (destroyed || document.hidden || refreshingDesktops || switchingDesktop) return;
    const request = ++discoveryRequest;
    const controller = new AbortController();
    discoveryController = controller;
    refreshingDesktops = true;
    try {
      const response = await fetch(new URL("./desktops", location.href), {
        credentials: "same-origin", cache: "no-store", signal: AbortSignal.any([controller.signal, AbortSignal.timeout(10000)]),
      });
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      const value = await response.json();
      if (request !== discoveryRequest || destroyed) return;
      if (!value || !Array.isArray(value.desktops)) throw new Error("无效的桌面列表");
      populateDesktops(value);
    } catch (error) {
      if (request === discoveryRequest && !destroyed && !controller.signal.aborted) desktopStatus(`刷新失败：${errorMessage(error)}。仍可切回虚拟桌面。`);
    } finally {
      if (request === discoveryRequest) { discoveryController = null; refreshingDesktops = false; updateControls(); }
    }
  }
  async function displayMode(mode: SessionView["mode"] | "fullscreen", restore = false) {
    pictureZoom.reset();
    try {
      if (mode === "fullscreen") {
        // Include portalled menus and dialogs in the browser fullscreen tree.
        enteringFullscreen = true;
        mobile?.hideKeyboard();
        try {
          // WebView's HTML fullscreen consumes Escape before keydown.
          if (androidWindow?.enter()) fullscreenFallback = true;
          else await (document.documentElement ?? viewport).requestFullscreen();
        } catch (error) {
          if (!mobile?.isTouch()) throw error;
          fullscreenFallback = true;
        } finally {
          enteringFullscreen = false;
        }
        viewport.classList.toggle("fit", true);
        synchronizeFullscreen();
      } else {
        if (mode !== windowMode) lastAutoResolution = lastRequestedSize = null;
        windowMode = mode;
        androidWindow?.exit();
        fullscreenFallback = false;
        mobile?.setFullscreen(false);
        if (document.fullscreenElement) await document.exitFullscreen();
        synchronizeFullscreen();
        if (restore) restoreDisplay();
      }
      if (!lightBookEnabled || mobileLandscape) canvas.focus({ preventScroll: true });
      if (mode === "fullscreen") await captureKeyboard();
      updateDisplayMode();
    } catch (error) {
      updateDisplayMode();
      message(`Fullscreen unavailable: ${errorMessage(error)}`);
    }
  }
  function updateDisplayMode() {
    viewport.classList.toggle("fit", mobileLandscape || isDesktopFullscreen() || containCanvas());
    configureVideoScale();
    publishSessionView();
    updateCanvasDensity();
    const mode = isDesktopFullscreen() ? "fullscreen" : windowMode;
    element("mode-fit").setAttribute("aria-pressed", String(mode === "fit"));
    element("mode-actual").setAttribute("aria-pressed", String(mode === "actual"));
    element("fullscreen").setAttribute("aria-pressed", String(mode === "fullscreen"));
    setText("display-mode", mode === "actual" && !containCanvas() ? "原始大小 · 按设定分辨率 1:1 显示" : mode === "fullscreen" ? "全屏 · Ctrl+Alt+Shift+Esc 释放键盘" : mode !== "fit" ? translate("当前桌面") + " · " + sourceWidth + " × " + sourceHeight : "适应窗口");
    for (const attribute of ["aria-label", "title", "data-tip"]) element("fullscreen").setAttribute(attribute, translate(mode === "fullscreen" ? "退出全屏" : "全屏"));
  }
  function selectWindowMode(mode: "fit" | "actual") {
    // On PC either option can be unchecked. With both off, contain the
    // entire desktop locally without requesting a new host resolution.
    const selected = followsWindow() ? "fit" : windowMode;
    if (!isMobilePlatform() && selected === mode) {
      void displayMode("original", mode === "fit");
    } else {
      void displayMode(mode, mode === "actual");
    }
  }
  listen(element("mode-fit"), "click", () => selectWindowMode("fit"));
  listen(element("mode-actual"), "click", () => selectWindowMode("actual"));
  function finishViewport() {
    cancelTimer(viewportTimeout);
    viewportTimeout = null;
    if (pendingSurface) {
      cancelTimer(pendingSurface.timer);
      pendingSurface = null;
    }
    canvas.setAttribute("aria-busy", "false");
  }
  function requestSize(width: number, height: number, scale?: number) {
    if (nativeViewport && (lockScreenEpoch !== null || viewportTimeout !== null)) return false;
    const sent = send({type:"resize", width, height, ...(scale ? {scale} : {}),
      ...(nativeViewport ? {viewport:true, id: ++viewportRequest} : {})});
    if (sent && nativeViewport) {
      if (pendingSurface) finishViewport();
      canvas.setAttribute("aria-busy", "true");
      viewportTimeout = setTimeout(() => {
        viewportFailed();
        if (ready && !peer && !desktopPaused) offerPeer(videoPreference === "h264");
      }, 12000);
      // A native resize pauses capture and invalidates its privacy epoch.
      // The viewport reply can precede rtc_stopped for that old peer. Retire
      // it now so the reply can start a fresh offer in either message order.
      if (peer) {
        peer.input?.stop(false); // Never replay old coordinates after resize.
        releasePeer(true);
        release();
      }
    }
    return sent;
  }
  function viewportFailed(reason?: string) {
    const touch = mobile?.isTouch();
    if ((touch || remoteWindows) && lastAutoResolution && followsWindow()) {
      // Keep the current desktop usable. Retry only for a new size, not on
      // every layout notification from the same unsupported orientation.
      finishViewport();
      ++viewportRequest;
      lastRequestedSize = null;
      send({ type: "restore_display" });
      reflectSize(sourceWidth, sourceHeight);
      updateCanvasDensity();
      scheduleAutoResize();
      const fallback = "系统未接受目标尺寸，已等比显示完整桌面，边缘可能留空";
      message([reason, translate(fallback)].filter(Boolean).join(" · "));
    } else {
      if (windowMode === "fit") windowMode = "manual";
      restoreDisplay();
      updateDisplayMode();
      message(reason || translate("无法调整桌面，已请求恢复原分辨率"));
    }
  }
  function restoreDisplay() {
    if (!nativeViewport) return;
    lastAutoResolution = lastRequestedSize = null;
    editingSize = false;
    finishViewport();
    ++viewportRequest;
    release();
    send({type:"restore_display"});
    updateCanvasDensity();
    publishSessionView();
  }
  listen(element("restore-display"), "click", () => { void displayMode(mobile?.isTouch() ? "actual" : "original", true); });
  function canAutoResize() {
    return ready && resizeAvailable && !desktopPaused && !enteringFullscreen && lockScreenEpoch === null &&
      !adjustingDisplay() && !mobile?.keyboardActive() && followsWindow() &&
      !document.hidden && viewport.clientWidth > 0 && viewport.clientHeight > 0;
  }
  function scheduleAutoResize() {
    if (!canAutoResize()) {
      cancelTimer(autoResizeTimer);
      autoResizeTimer = null;
      return;
    }
    // ResizeObserver, the visual viewport and panel layout often report the
    // same frame. Only an actual size change should restart the quiet period.
    const view = viewerSize();
    const key = `${view.width}x${view.height}@${window.devicePixelRatio}`;
    if (autoResizeTimer !== null && pendingAutoSize === key) return;
    cancelTimer(autoResizeTimer);
    pendingAutoSize = key;
    // Android Chrome reports the full display, then subtracts its navigation
    // strip. Avoid applying both modes while the system bars animate.
    const chromeTransition = !lastAutoResolution && mobileLandscape && isAndroidPlatform() && nativeDesktopFullscreen();
    autoResizeTimer = setTimeout(() => {
      autoResizeTimer = null;
      applyAutoResize();
      configureVideoScale();
    }, chromeTransition ? 140 : lastAutoResolution ? 90 : 32);
  }
  function applyAutoResize(initial = false) {
    if (!canAutoResize()) return;
    const {width: viewWidth, height: viewHeight, bounds} = viewerSize();
    if (viewWidth <= 0 || viewHeight <= 0) return;
    // The mobile layout has already debounced the measured keyboard inset.
    // Include its settled height in the same deduplication as any window.
    const scaled = resizeScaleAvailable;
    const target = nativeViewport
      ? sharedDesktopResolution(viewWidth, viewHeight, window.devicePixelRatio || 1, remoteMac, initialDisplayScale)
      : scaled ? (bounds
      ? mobileResolution(viewWidth, viewHeight, window.devicePixelRatio || 1)
      : captureResolution(viewWidth, viewHeight, window.devicePixelRatio || 1, resizeScales))
      : unscaledResolution(viewWidth, viewHeight, window.devicePixelRatio || 1);
    const { width, height, scale } = target;
    const size = `${width}x${height}`;
    const resolution = `${size}@${scale}`;
    if ((nativeViewport || scaled) ? lastAutoResolution === resolution : lastRequestedSize === size || (sourceWidth === width && sourceHeight === height)) return;
    // On reconnect the display can already match the requested backing
    // pixels. Creating a mirror would still blank and restart native capture.
    if (initial && nativeViewport && sourceWidth === width && sourceHeight === height &&
        (!remoteMac || scale === initialDisplayScale)) {
      lastAutoResolution = resolution;
      updateCanvasDensity();
      return;
    }
    if (!initial) release();
    if (requestSize(width, height, scaled ? scale : undefined)) {
      if (initial && bounds && waitingForFrame && !retainedFrame &&
          Math.abs(sourceWidth * height / (sourceHeight * width) - 1) > 0.1) {
        firstFit = { width: sourceWidth, height: sourceHeight, timer: setTimeout(finishFirstFit, 250) };
      }
      lastAutoResolution = resolution;
      lastRequestedSize = size;
      configureVideoScale();
      updateCanvasDensity();
      reflectSize(width, height);
      message(`适应窗口：${width} × ${height}`);
    }
  }
  listen(window, "resize", () => { updateCanvasDensity(); scheduleAutoResize(); scheduleVideoScale(); publishSessionView(); });
  function watchPixelRatio() {
    const query = window.matchMedia?.(`(resolution: ${window.devicePixelRatio || 1}dppx)`);
    if (query) listen(query, "change", () => { updateCanvasDensity(); scheduleAutoResize(); scheduleVideoScale(); watchPixelRatio(); }, { once: true });
  }
  watchPixelRatio();
  const viewportObserver = window.ResizeObserver ? new window.ResizeObserver(() => {
    scheduleAutoResize(); scheduleVideoScale();
  }) : null;
  viewportObserver?.observe(viewport);
  listen(element("fullscreen"), "click", async () => {
    await displayMode(isDesktopFullscreen() ? windowMode : "fullscreen");
  });
  function synchronizeFullscreen() {
    const fullscreen = isDesktopFullscreen();
    const entering = fullscreen && !desktopFullscreen;
    desktopFullscreen = fullscreen;
    if (entering && mobile?.isTouch()) release();
    mobile?.setFullscreen(fullscreen);
    settleModeLayout();
    // Virtual desktops may temporarily follow fullscreen. The default PC
    // mode keeps the host resolution even when the browser is fullscreen.
    if (entering || !fullscreen) fullscreenFit = fullscreen && !nativeViewport;
    if (!fullscreen) { if (!mobileLandscape) screenRotation.reset(); release(); unlockKeyboard(); }
    updateDisplayMode();
    scheduleAutoResize();
    if (entering) {
      keyboardCaptureWanted = true;
      setToolsOpen(false, true);
      canvas.focus({ preventScroll: true });
      void captureKeyboard();
    }
  }
  listen(document, "fullscreenchange", () => {
    // Some mobile browsers leave native fullscreen when the IME is focused.
    // Keep the same viewport layout while that requested keyboard is open.
    if (!nativeDesktopFullscreen() && desktopFullscreen && mobile?.isFullscreen()) {
      if (isAndroidPlatform()) androidFullscreenExit = performance.now();
      if (mobile.keyboardActive()) fullscreenFallback = true;
    }
    synchronizeFullscreen();
  });
  listen(element("keyboard-capture"), "click", async () => {
    if (keyboardCaptured) {
      keyboardCaptureWanted = false;
      release();
      unlockKeyboard();
      return;
    }
    keyboardCaptureWanted = true;
    setToolsOpen(false);
    if (!isDesktopFullscreen()) await displayMode("fullscreen");
    else { canvas.focus({ preventScroll: true }); await captureKeyboard(); }
  });
  element("shortcut-key").replaceChildren();
  for (const code of Object.keys(KEY_CODES)) {
    const option = document.createElement("option");
    option.value = code;
    option.textContent = code;
    element("shortcut-key").appendChild(option);
  }
  element("shortcut-key").value = "Enter";
  listen(element("send-shortcut"), "click", () => {
    if (!ready) return;
    const mainKey = element("shortcut-key").value;
    if (!Object.hasOwn(KEY_CODES, mainKey)) return;
    const chord: number[] = [];
    for (const [id, code] of [["shortcut-ctrl", "ControlLeft"], ["shortcut-alt", "AltLeft"], ["shortcut-shift", "ShiftLeft"], ["shortcut-super", "MetaLeft"]] as const) {
      if (element(id).checked) chord.push(KEY_CODES[code]);
    }
    if (!chord.includes(KEY_CODES[mainKey])) chord.push(KEY_CODES[mainKey]);
    if (isSecurityChord(chord)) {
      requestSecurityOptions();
      setToolsOpen(false, true);
      return;
    }
    sendChord(chord);
    message("组合键已发送到远程桌面。");
    setToolsOpen(false, true);
  });
  function isSecurityChord(chord: number[]) {
    return remoteWindows && chord.length === 3 && chord.includes(KEY_CODES.Delete)
      && (chord.includes(KEY_CODES.ControlLeft) || chord.includes(KEY_CODES.ControlRight))
      && (chord.includes(KEY_CODES.AltLeft) || chord.includes(KEY_CODES.AltRight));
  }
  function requestSecurityOptions() {
    if (!remoteWindows || !ready || destroyed) return;
    if (!securityOptionsSupported) {
      options.onSecurityNotice?.(translate("Update the remote desktop host to request Ctrl+Alt+Del."));
      return;
    }
    if (!desktopPaused && lockScreenEpoch === null && !switchingDesktop && !adjustingDisplay()) {
      release();
      if (send({ type: "security_options" })) return;
    }
    options.onSecurityNotice?.(translate("Ctrl+Alt+Del needs an active, unlocked desktop."));
  }
  function sendCommandSpace() {
    if (!ready || destroyed || desktopPaused || lockScreenEpoch !== null || switchingDesktop || adjustingDisplay()) return;
    sendChord([KEY_CODES.MetaLeft, KEY_CODES.Space]);
  }
  function switchApp(reverse = false) {
    if (!ready || destroyed || desktopPaused || lockScreenEpoch !== null || switchingDesktop) return;
    const modifier = remoteMac ? KEY_CODES.MetaLeft : KEY_CODES.AltLeft;
    sendChord(reverse ? [modifier, KEY_CODES.ShiftLeft, KEY_CODES.Tab] : [modifier, KEY_CODES.Tab]);
  }
  function sendChord(chord: number[]) {
    if (isSecurityChord(chord)) return requestSecurityOptions();
    release();
    if(chord.length===2&&chord.includes(KEY_CODES.Insert)&&chord.some(code=>code===KEY_CODES.ShiftLeft||code===KEY_CODES.ShiftRight)) {
      localPasteShift=false;void clipboard.read();return;
    }
    if(chord.includes(KEY_CODES.KeyV)&&chord.some(code=>code===KEY_CODES.ControlLeft||code===KEY_CODES.ControlRight)
      &&chord.every(code=>[KEY_CODES.ControlLeft,KEY_CODES.ControlRight,KEY_CODES.ShiftLeft,KEY_CODES.ShiftRight,KEY_CODES.KeyV].includes(code))) {
      localPasteShift=chord.some(code=>code===KEY_CODES.ShiftLeft||code===KEY_CODES.ShiftRight);
      void clipboard.read();return;
    }
    const copyCode=chord.find(code=>code===KEY_CODES.KeyC||code===KEY_CODES.KeyX);
    if(copyCode!==undefined&&chord.some(code=>[KEY_CODES.ControlLeft,KEY_CODES.ControlRight,KEY_CODES.MetaLeft,KEY_CODES.MetaRight].includes(code))&&clipboard.copyKey(copyCode,chord))return;
    if (keyChords) { send({ type: "chord", codes: chord }); return; }
    for (const code of chord) {
      if (!send({ type: "key", code, pressed: true })) return;
      keys.add(code);
    }
    for (const code of [...chord].reverse()) {
      if (!send({ type: "key", code, pressed: false })) return;
      keys.delete(code);
    }
  }
  listen(element("resize"), "input", () => { editingSize = true; });
  listen(element("resize"), "submit", (event) => {
    event.preventDefault();
    lastAutoResolution = null;
    if (!ready || !resizeAvailable) return;
    const width = Number(element("width").value);
    const height = Number(element("height").value);
    if (!Number.isInteger(width) || !Number.isInteger(height) || width < 320 || width > 3840 || height < 200 || height > 2160) {
      message("Resolution must be 320–3840 × 200–2160 whole pixels.");
      return;
    }
    editingSize = false;
    release();
    if (windowMode === "fit" || windowMode === "original") windowMode = "manual";
    fullscreenFit = false;
    updateDisplayMode();
    cancelTimer(autoResizeTimer);
    autoResizeTimer = null;
    lastRequestedSize = null;
    if (requestSize(width, height)) message("Resize requested; waiting for the server.");
    publishSessionView();
  });
  listen(element("send-text"), "click", () => { if (!composing) typeText(textBox.value); });
  listen(element("clipboard-get"), "click", () => {
    clipboardPending = send({ type: "clipboard_get" });
  });
  listen(element("clipboard-set"), "click", () => {
    if (validText(textBox.value) && send({ type: "clipboard_set", text: textBox.value })) message("Remote clipboard update requested.");
  });
  listen(element("paste-local"), "click", () => { localPasteShift = false; setToolsOpen(false, true); void clipboard.read(true); });

  function destroy() {
    preview.destroy();
    if (destroyed) return;
    androidWindow?.dispose();
    mobileLandscape = false;
    viewportObserver?.disconnect();
    screenRotation.dispose();
    disconnect();
    destroyed = true;
    discoveryController?.abort();
    lightBook?.dispose();
    screenTrackpad.dispose();
    if (modeLayoutFrame !== null) cancelAnimationFrame(modeLayoutFrame);
    mobile?.dispose();
    pictureZoom.dispose();
    cursor.dispose(); nativeInput.destroy();
    toolObserver?.disconnect();
    listeners.abort();
    if (socket) {
      socket.onopen = socket.onmessage = socket.onerror = socket.onclose = null;
      socket = null;
    }
  }

  listen(window, "offline", expireInterruptedPicture);
  listen(window, "online", () => {
    if (!wanted || destroyed || socket) return;
    void retryConnection();
  });
  listen(document, "visibilitychange", () => {
    if (document.hidden) {
      expireInterruptedPicture();
    } else {
      lastServerActivity = performance.now();
      if (waitingForFrame && connectedAt !== null) connectedAt = lastServerActivity;
    }
  });

  listen(window, "pagehide", (event) => {
    preview.flush();
    resumeWanted = wanted;
    if (event.persisted) {
      androidWindow?.exit();
      screenRotation.reset();
      disconnect();
    } else destroy();
  });
  listen(window, "pageshow", (event) => {
    if (!event.persisted || !resumeWanted) return;
    if (fullscreenFallback) androidWindow?.enter();
    if (mobileLandscape && !landscapeViewport()) screenRotation.toggle();
    wanted = true; updateControls(); connect();
  });
  function setLightBook(enabled: boolean) {
    const next = enabled;
    if (next === lightBookEnabled) return;
    release(); mobile?.reset(); pictureZoom.reset();
    lightBookEnabled = next;
    viewport.classList.toggle("lightbook-mode", next);
    mobile?.update();
    mobile?.refreshLayout();
  }
  function clearTrackpadMove() {
    if (trackpadMoveFrame !== null) cancelAnimationFrame(trackpadMoveFrame);
    trackpadMoveFrame = null;
    pendingTrackpadMove = null;
  }
  function flushTrackpadMove() {
    const point = pendingTrackpadMove;
    clearTrackpadMove();
    if (point) send({ type: "move", ...point });
  }

  function withTemporaryKeys(codes: number[], action: () => void) {
    const pressed: number[] = [];
    try {
      for (const code of codes) {
        if (keys.has(code)) continue;
        if (!send({ type: "key", code, pressed: true })) return;
        keys.add(code);
        pressed.push(code);
      }
      action();
    } finally {
      for (const code of pressed.reverse()) {
        if (keys.delete(code)) send({ type: "key", code, pressed: false });
      }
    }
  }

  function zoomRemoteContent(steps: number) {
    flushTrackpadMove();
    if (remoteMac) {
      const zoomingIn = steps > 0;
      const modifiers = [keys.has(KEY_CODES.MetaRight) ? KEY_CODES.MetaRight : KEY_CODES.MetaLeft];
      if (zoomingIn) modifiers.push(keys.has(KEY_CODES.ShiftRight) ? KEY_CODES.ShiftRight : KEY_CODES.ShiftLeft);
      const code = zoomingIn ? KEY_CODES.Equal : KEY_CODES.Minus;
      if (keys.has(code)) return;
      withTemporaryKeys(modifiers, () => {
        for (let count = Math.abs(steps); count > 0; count--) {
          if (!send({ type: "key", code, pressed: true }) || !send({ type: "key", code, pressed: false })) break;
        }
      });
      return;
    }
    const control = keys.has(KEY_CODES.ControlRight) ? KEY_CODES.ControlRight : KEY_CODES.ControlLeft;
    withTemporaryKeys([control], () => { send({ type: "scroll", x: 0, y: -steps * 100 }); });
  }

  const trackpadOptions = {
    buttonHeld: () => buttons.size > 0,
    ready: () => ready && !desktopPaused && !adjustingDisplay(),
    button(button: number, pressed: boolean) {
      if (!ready || desktopPaused) return false;
      flushTrackpadMove();
      if (pressed) { if (buttons.has(button)) return true; if (send({type:"button",button,pressed:true})) { buttons.add(button); return true; } }
      else if (buttons.delete(button)) return send({type:"button",button,pressed:false});
      return false;
    },
    engage: () => setToolsOpen(false),
    needsHardwareFocus: () => mobile?.needsHardwareFocus() ?? false,
    rotated: () => pictureRotated,
    position: () => cursor.position(), dimensions: () => canvas.getBoundingClientRect(),
    move(point: { x: number; y: number }) {
      pictureZoom.reveal(point);
      cursor.moveNormalized(point.x, point.y);
      pendingTrackpadMove = point;
      if (trackpadMoveFrame === null) trackpadMoveFrame = requestAnimationFrame(flushTrackpadMove);
    },
    scroll(x: number, y: number) {
      flushTrackpadMove();
      const delta = pictureScrollDelta(x, y, pictureRotated);
      send({ type: "scroll", x: Math.max(-1000, Math.min(1000, delta.x)), y: Math.max(-1000, Math.min(1000, delta.y)) });
    },
    momentum: createMomentum(),
    preferences: options.touch,
    clickFeedback: trackpadClickFeedback,
    actionStarted: () => mobile?.beginModifiedAction(),
    actionEnded: () => mobile?.endModifiedAction(),
    modified: () => [KEY_CODES.ControlLeft, KEY_CODES.ControlRight, KEY_CODES.AltLeft, KEY_CODES.AltRight,
      KEY_CODES.MetaLeft, KEY_CODES.MetaRight, KEY_CODES.ShiftLeft, KEY_CODES.ShiftRight].some(code => keys.has(code)),
  };
  lightBook = createLightBookInput({
    ...trackpadOptions, root: element("mobile-shortcuts"), active: () => lightBookEnabled, zoom: zoomRemoteContent, release,
    key(code, pressed) {
      if (!Object.hasOwn(KEY_CODES, code) || !ready || desktopPaused) return false;
      const value = KEY_CODES[code];
      const modifier=[KEY_CODES.ControlLeft,KEY_CODES.ControlRight,KEY_CODES.MetaLeft,KEY_CODES.MetaRight].some(key=>keys.has(key));
      if(pressed&&(keys.has(KEY_CODES.ControlLeft)||keys.has(KEY_CODES.ControlRight))&&code==="KeyV"){
        localPasteShift=keys.has(KEY_CODES.ShiftLeft)||keys.has(KEY_CODES.ShiftRight);
        release();void clipboard.read();return true;
      }
      if(pressed&&modifier&&(code==="KeyC"||code==="KeyX")&&clipboard.copyKey(value)){keys.add(value);return true;}
      return pressed ? pressKey(value) : liftKey(value);
    },
  });
  const screenTrackpad = createTrackpadInput(canvas, {
    ...trackpadOptions, active: screenTrackpadEnabled, touchOnly: true, picture: pictureZoom,
    actionStarted: () => { mobile?.beginModifiedAction(); if (lightBookEnabled) lightBook?.usedModifiers(); },
    actionEnded: () => { if (lightBookEnabled) lightBook?.consumeLatches(); else mobile?.endModifiedAction(); },
  });
  mobile = createMobileControls({
    canvas, viewport, input: keyboardInput, tabletInput, bar: element("mobile-shortcuts"), toggle: element("landscape-keyboard"),
    fullscreenExit: element("mobile-fullscreen-exit"), exitFullscreen: () => { void displayMode(windowMode); },
    fullscreenRotate: element("mobile-fullscreen-rotate"), rotateScreen: toggleLandscape,
    toggleFullscreen: () => { void displayMode(isDesktopFullscreen() ? windowMode : "fullscreen"); },
    toggleAudio: () => { void toggleAudio(); }, audioAvailable: () => audioAvailable && lockScreenEpoch === null, rotated: () => pictureRotated,
    ready: () => ready && !desktopPaused && !adjustingDisplay(), lightBook: () => lightBookEnabled, zoom: pictureZoom, send, text: commitInputText, move, tools: (open) => setToolsOpen(open), translate,
    landscape: () => mobileLandscape, directTouch: () => !screenTrackpadEnabled(),
    isToolsOpen: () => options.isToolsOpen?.() ?? !element("tool-panel").hidden,
    hardwareKey: (event) => hardwareKey(event, true), composition: release,
    paste: (event) => { void clipboard.paste(event); },
    modifier(name, pressed) {
      const code = KEY_CODES[name];
      if (pressed === keys.has(code) || !send({type:"key",code,pressed})) return false;
      if (pressed) keys.add(code); else keys.delete(code);
      return true;
    },
    chord: (codes) => {
      if(!ready||!codes.every(code=>Object.hasOwn(KEY_CODES,code)))return;
      if(codes.includes("KeyV")&&codes.some(code=>code==="ControlLeft"||code==="ControlRight")) {
        localPasteShift=codes.some(code=>code==="ShiftLeft"||code==="ShiftRight");release();void clipboard.read();return;
      }
      sendChord(codes.map(code=>KEY_CODES[code]));
    },
    layout: () => { updateCanvasDensity(); pictureZoom.layout(); layoutTools(); scheduleAutoResize(); scheduleVideoScale(); },
  });
  // Place the dock before the first paint and the initial resolution request.
  if (lightBookEnabled) mobile.refreshLayout();
  wanted = true;
  setToolsOpen(false);
  updateDisplayMode();
  updateControls();
  function startDesktop() {
    if (destroyed || !wanted) return;
    const settings = desktopPreferences();
    preferredSource = settings.source;
    standby = settings.standby === true;
    const source = standby ? "virtual" : preferredSource;
    if (source) {
      desktopConfirmed = true;
      desktopMode = source;
      selectWindowSource(source);
      updateDisplayMode();
      updateControls();
    }
    if (managedID) void retryConnection();
    else connect();
  }
  const loading = pendingDesktopPreferences();
  if (!drawing) { disconnect(); message("Canvas rendering is unavailable in this browser."); }
  else if (loading) void loading.then(startDesktop);
  else startDesktop();
  return {
    destroy, setLightBook, toggleLandscape, refreshDesktops,
    setMacCursor(mode: typeof macCursor) {
      if (!remoteMac || mode === macCursor) return;
      savePreference(macCursorKey, mode);
      applyMacCursor(mode);
    },
    setRemoteInput(enabled: boolean) {
      if (mobile?.isTouch() || enabled === remoteInput) return;
      release();
      remoteInput = enabled;
      savePreference(remoteInputKey,enabled ? "on" : "off");
      unlockKeyboard();
      keyboardCaptureWanted = true;
      setToolsOpen(false, true);
      focusDesktopInput();
      void captureKeyboard();
    },
    switchLightBookPanel() { release(); mobile?.reset(); },
    showSystemKeyboard(visible=true) {
      if (!lightBookEnabled || !mobile?.isTouch()) return;
      if (visible) mobile.showKeyboard(); else mobile.hideKeyboard();
    },
    setScreenControl(value: ScreenControlMode) {
      if (screenControl === value) return;
      release();
      mobile?.cancelTouches();
      screenControl = value;
    },
    layoutMobile() { mobile?.update(); mobile?.refreshLayout(); },
    refreshLanguage() {
      for (const [id, text] of texts) {
        element(id).textContent = translate(text);
        if (id === "state" || id === "performance" || id === "video-details" || id === "message" || id === "desktop-status") options.onStatus?.(id, translate(text));
      }
      if (desktopChoices.length) populateDesktops({ desktops: desktopChoices, outputs: desktopOutputs, reason: discoveryReason });
      updateControls(); updateDisplayMode(); layoutTools();
    },
    layoutTools,
  };
}
