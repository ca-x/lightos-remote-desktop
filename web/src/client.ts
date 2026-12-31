import { createDesktopConnection } from "./desktop-connection";
import { DesktopPeer } from "./rtc";
import { desktopPreferences, openingDesktopURL, pendingDesktopPreferences, savePreferences } from "./preferences";
import { createSessionPreview } from "./preview";
import { pictureScrollDelta } from "./picture-geometry";
import { createScreenRotation, mobileOrientationControl } from "./screen-rotation";
import { createLightBookInput, createMomentum, createTrackpadInput } from "./lightbook-input";
import { createPictureZoom } from "./picture-zoom";
import { readVideoTransport, saveVideoTransport, videoTransport, remoteInputKey, mobilePCRemoteInputKey, readMobilePCRemoteInput, saveMobilePCRemoteInput, macCursorKey, macCursorModes, encoderBackendKey, encoderBackends, readPreference, savePreference, videoCodecKey, videoCodecs, streamStrategyKey, streamStrategy, readStreamStrategy, saveStreamStrategy, type ScreenControlMode } from "./preferences";
import { supportedVideoConfig } from "./video-codec";
import { createDesktopDecoder, type DesktopDecoder } from "./video-decoder";
import { createNativeInput } from "./native-input";
import type { ClientOptions, DesktopChoice, DesktopOutput, Elements, SessionView } from "./types";
import { createMobileControls, mobileResolution } from "./mobile";
import { createCursorLayer, createLocalPointerVisibility } from "./cursor";
import { createUploads } from "./uploads";
import { createClipboard } from "./clipboard";
import { captureResolution, sharedDesktopResolution, unscaledResolution, encodingBounds, CAPTURE_SCALES, LEGACY_SCALES } from "./resolution";
import { createFrameRenderer, validDimensions } from "./frame-renderer";
import { androidDesktopWindow, defaultWindowMode, isAndroidPlatform, isMobilePlatform, trackpadClickFeedback } from "./platform";
import { createDesktopAudio } from "./desktop-audio";
import { createKeyboardInput, KEY_CODES, physicalCode } from "./keyboard-input";
import { createPointerInput } from "./pointer-input";

export { KEY_CODES };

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
  const hdrDisplay = window.matchMedia?.("(dynamic-range: high)");
  const hdrCanvas = canvas as HTMLCanvasElement & {configureHighDynamicRange?(options:{mode:"extended"}):void};
  const wideColor = hdrDisplay?.matches && typeof hdrCanvas.configureHighDynamicRange === "function";
  const drawing = canvas.getContext("2d", { alpha: false, desynchronized: !isAndroidPlatform(),
    ...(wideColor ? {colorSpace:"display-p3" as const, colorType:"float16"} : {}) });
  let hdrSurface = false;
  if (wideColor && drawing) {
    try {
      const attributes = drawing.getContextAttributes() as CanvasRenderingContext2DSettings & {colorType?:string};
      if (attributes.colorType === "float16" && attributes.colorSpace === "display-p3") {
        hdrCanvas.configureHighDynamicRange!({mode:"extended"});
        hdrSurface = true;
      }
    } catch { /* SDR presentation remains available */ }
  }
  let hostHDR = false, hdrRejected = false;
  const wantHDR = () => hostHDR && !hdrRejected && hdrSurface && hdrDisplay?.matches &&
    transportPreference !== "webrtc" && videoPreference === "auto" && backendPreference === "auto" &&
    lockScreenEpoch === null && !windowsConsent;

  const viewport = element("viewport");
  const textBox = document.getElementById("text") as HTMLTextAreaElement | null;
  const controls = ["apply-size", "keyboard-capture", "send-shortcut"] as const;
  const listeners = new AbortController();
  const keyboard = createKeyboardInput({
    send, release, active: () => !destroyed && !desktopPaused,
    ownsWaylandFocus: () => nativeInput.ownsWaylandFocus(),
    synthesizeRepeat: () => remoteMac || remoteWindows,
  });
  const { keys, deferredMeta, syncModifiers, pressKey, liftKey } = keyboard;
  let clipboardKeyEvent: number | null = null;
  const appleClipboard = /Mac|iPhone|iPad|iPod/.test(navigator.platform || navigator.userAgent);
  let ready = false;
  let desktopPaused = false;
  let penInput = false;
  let focusProbe = false, focusSequence = 0;
  let focusTimer: ReturnType<typeof setTimeout> | undefined;
  let focusRefresh: ReturnType<typeof setTimeout> | undefined;
  function setRemoteFocus(kind: "text" | "password" | "none", rect: unknown = null) {
    clearTimeout(focusTimer);
    clearTimeout(focusRefresh);
    ++focusSequence;
    if (kind === "none" && !keyboardInput.dataset?.remoteFocus) return;
    if (kind === "none") delete keyboardInput.dataset.remoteFocus;
    else keyboardInput.dataset.remoteFocus = kind;
    const bounds = Array.isArray(rect) && rect.length === 4 && rect.every(Number.isFinite) ? rect : null;
    canvas.dispatchEvent(new CustomEvent("remote-text-focus", {bubbles:true, detail:{kind, rect:bounds}}));
    if (kind !== "none") focusRefresh = setTimeout(probeRemoteFocus, 2000);
  }
  function probeRemoteFocus() {
    clearTimeout(focusRefresh);
    clearTimeout(focusTimer);
    if (document.hidden || !focusProbe) {setRemoteFocus("none");return;}
    const id = ++focusSequence;
    focusTimer = setTimeout(() => {
      if (id === focusSequence && ready && !desktopPaused && lockScreenEpoch === null) {
        send({type:"focus_probe", id});
        focusTimer = setTimeout(() => setRemoteFocus("none"), 2000);
      }
    }, 60);
  }
  let protectedDesktop = false;
  let portalDesktop = false;
  let windowsInputRestricted = false;
  let windowsConsent = false;
  let strictDesktopEpoch = false;
  let desktopEpoch: number | null = null;
  let previewAllowed = true;
  let lockScreenEpoch: number | null = null;
  let cursorSession: string | null = null;
  let cursorEmbedded = true;
  let localPointer: ReturnType<typeof createLocalPointerVisibility> | undefined;
  let authorizationPending = false;
  let destroyed = false;
  let generation = 0;
  let waitingForFrame = true;
  let openingMedia: "pending" | "requested" | "received" = "pending";
  let retainedFrame = false;
  let retainedFrameTimer: Timer | null = null;
  let firstFit: { width: number; height: number; timer: Timer } | null = null;
  // Local User Timing entries use the navigation clock. Keep a single
  // attempt, without connection identifiers, content or input data.
  const openingMarks = new Set<string>();
  function markOpening(stage: string, at = performance.now()) {
    if (openingMarks.has(stage) || typeof performance.mark !== "function") return;
    openingMarks.add(stage);
    try { performance.mark("desktop." + stage, { startTime: at }); } catch { /* Optional diagnostics. */ }
  }
  const connection = createDesktopConnection({
    opening: options.opening, url: desktopURL, ready: () => ready, destroyed: () => destroyed,
    reset: resetSession, controls: updateControls, status: desktopStatus, message,
    state: value => setText("state", value), label: desktopLabel, mark: markOpening,
    discover: () => { if (!desktopChoices.length) void refreshDesktops(); },
    json: receiveJSON, binary: receiveBinary, warmRetry, offline: expireInterruptedPicture,
  });
  // A codec handover may finish while createImageBitmap is decoding the
  // opening JPEG. Authorization and lock transitions still invalidate it.
  let openingEpoch = 0;
  const audio = createDesktopAudio({
    generation: () => generation, ready: () => ready, blocked: () => desktopPaused || lockScreenEpoch !== null,
    peer: () => peer, send, message, updateControls, button: () => element("audio"), errorMessage,
  });
  const { stopAudio, toggleAudio, resumeAudioOnGesture } = audio;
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
      if (openingVideo !== pending || session !== generation || destroyed || connection.switching || !ready) return;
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
    const resume = restoreAudio && old?.hasAudio;
    old?.close(ready && !desktopPaused && !connection.switching && !destroyed && rtcAvailable);
    if (resume) audio.fallback();
  }

  function failRtcOnly() {
    options.dismissMobilePanel?.();
    disconnect();
    connection.failure = "WebRTC video is unavailable. Retry or change the video transport in settings.";
    message(connection.failure);
  }

  function offerPeer(avcOnly = false) {
    if (wantHDR()) return;
    if (openingVideo !== null || !ready || desktopPaused || windowsConsent || connection.switching || viewportTimeout !== null ||
        transportPreference === "websocket" || videoPreference === "jpeg") return;
    if (!rtcAvailable || typeof RTCPeerConnection === "undefined" || !window.HTMLVideoElement?.prototype.requestVideoFrameCallback) {
      if (transportPreference === "webrtc") failRtcOnly();
      return;
    }
    releasePeer(true);
    try {
      const current: DesktopPeer = new DesktopPeer({
        send, translate,
        display: {width:sourceWidth, height:sourceHeight, clock:videoClock},
        controlActive: () => performance.now() - connection.lastActivity < 2400,
        // No preceding socket video request sets the encoder in RTC-only mode.
        backend: transportPreference === "webrtc" && backendSelection ? backendPreference : undefined,
        frame(video, codec, backend, width, height, embedded) {
          if (current !== peer || !ready || desktopPaused || destroyed || connection.switching) return;
          const videoWidth = "displayWidth" in video ? video.displayWidth : video.videoWidth;
          const videoHeight = "displayHeight" in video ? video.displayHeight : video.videoHeight;
          if (!validDimensions(videoWidth, videoHeight)) throw Error("Invalid RTC frame");
          if (!current.playing) {
            if(!avcOnly || codec==="H.265")rtcFailure="";
            closeVideo();
            renderer.discardJpeg();
            pendingFrameId = null;
            activeBackend = backend;
            waitingForBackend = false;
          }
          if (validDimensions(width, height)) frameSourceSizes.set(0, {width, height});
          const drawStart = renderer.draw(video, videoWidth, videoHeight, 0);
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
          if (current !== peer || !current.hasAudio) return;
          current.stopAudio();
          audio.fallback();
        }
      },++rtcSequence,avcOnly ? "h264" : videoPreference,audio.available,inputChannels && lockScreenEpoch === null);
      peer = current;
    } catch {
      if (transportPreference === "webrtc") failRtcOnly();
    }
  }

  let composing = false;
  let clipboardPending = false;
  let resumeWanted = false;
  let trackpadMoveFrame: number | null = null;
  let pendingTrackpadMove: { x: number; y: number } | null = null;
  let backendPreference = readPreference(encoderBackendKey, encoderBackends, "auto");
  let backendSelection = false;
  let videoRequestIds = false;
  let videoScaling = false;
  let videoClock = 0;
  let sourceWidth = canvas.width;
  let sourceHeight = canvas.height;
  let lastVideoBounds: string | null = null;
  let decoderLimited = false;
  let videoScaleTimer: Timer | null = null;
  const frameSourceSizes = new Map<number, { width: number; height: number }>();
  let videoRequestId = 0;
  const encoderNames: Record<string, string> = {
    vaapi: "VA-API", nvenc: "NVENC", qsv: "Intel QSV", amf: "AMF", videotoolbox: "VideoToolbox",
    openh264: "OpenH264", x264: "x264", turbojpeg: "TurboJPEG",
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
  let captureRetry: Timer | null = null;
  let captureRetries = 0;
  let desktopMode: DisplaySource = "virtual";
  let virtualDisplayRequest: AbortController | undefined;
  let virtualDisplayNotice = "";
  let lastVirtualReplacement = -Infinity;
  let virtualReplacementRetries = 0;
  let virtualDisplaySocketSetup = false;
  let virtualDisplayReply: ((result: "accepted" | "needs_access" | "failed") => void) | undefined;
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
  let portalMonitors = false, changingMonitor = false;
  let desktopChoices: DesktopChoice[] = [];
  let desktopOutputs: DesktopOutput[] = [];
  let nativeViewport = false;
  let initialDisplayScale = 1;
  let viewportRequest = 0;
  let viewportTimeout: Timer | null = null;
  let pendingSurface: { width: number; height: number; timer: Timer } | null = null;
  const adjustingDisplay = () => viewportTimeout !== null || pendingSurface !== null;
  let resizeAvailable = true;
  let controlRelease = false;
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
  let remoteClipboardUnavailable = false;
  let clipboardTextInput = false;
  let clipboardSession:string|null=null;
  let clipboardSync=false;
  const mobilePlatform = isMobilePlatform();
  let remoteInput = mobilePlatform ? readMobilePCRemoteInput() : readPreference(remoteInputKey, ["on", "off"] as const, "on") === "on";
  const usesRemoteInput = () => remoteInput && (!mobilePlatform || mobileLandscape);
  let localPasteShift = false;
  const keyboardInput = element("mobile-input");
  const tabletInput = document.getElementById("tablet-input") as HTMLTextAreaElement | null;
  const keyboardFocused = () => document.activeElement === canvas || document.activeElement === keyboardInput ||
    (tabletInput !== null && document.activeElement === tabletInput);
  function pasteAfterFocus(code: number, repeat: boolean, event?: KeyboardEvent) {
    if (code !== KEY_CODES.KeyV || !clipboard.needsLocalPaste()) return false;
    const ctrl = keys.has(KEY_CODES.ControlLeft) || keys.has(KEY_CODES.ControlRight);
    const meta = keys.has(KEY_CODES.MetaLeft) || keys.has(KEY_CODES.MetaRight);
    if (keys.has(KEY_CODES.AltLeft) || keys.has(KEY_CODES.AltRight) ||
        (remoteMac ? !meta || ctrl : !ctrl || meta)) return false;
    const shift = keys.has(KEY_CODES.ShiftLeft) || keys.has(KEY_CODES.ShiftRight);
    if (!clipboard.canReadLocal() && event && appleClipboard === remoteMac) {
      // A user-initiated paste event can carry the selection even when this
      // browser does not grant permission to read it in the background.
      localPasteShift = shift;
      release();
      return true;
    }
    event?.preventDefault();
    if (!repeat) void clipboard.read(false, shift);
    return true;
  }
  const nativeInput = createNativeInput((code, pressed) => {
    if (!remoteInput || !canCaptureKeyboard(nativeInput.ownsWaylandFocus())) return;
    if (pressed && pasteAfterFocus(code, keys.has(code))) return;
    if (pressed) pressKey(code, keys.has(code));
    else liftKey(code);
  }, (reason) => {
    keyboardCaptured = false;release();updateKeyboardCapture();
    if (reason === "escape") { remoteInput = false; keyboardCaptureWanted = false; updateKeyboardCapture();setToolsOpen(true);toolHandle.focus(); }
    else if (reason === "interrupted" && remoteInput && canCaptureKeyboard() && captureRetries < 3) {
      // A previous window's lease may still be closing, or the local runtime
      // may be restarting. Never retry a permission refusal or an explicit stop.
      cancelTimer(captureRetry);
      captureRetry = setTimeout(() => {
        captureRetry = null;
        void captureKeyboard(true);
      }, 250 * (1 << captureRetries++));
    }
  });
  function focusDesktopInput() {
    if (mobile?.isTouch()) return;
    if (remoteInput) {
      if (document.activeElement !== canvas) canvas.focus({ preventScroll: true });
    } else mobile?.focusDesktop();
  }
  let uploadAvailable=false;
  let fileSession: string | undefined;
  let richClipboard=false,binaryClipboard=false;
  function uploadToken() {
    return uploadAvailable && ready && !connection.switching && !desktopPaused && !destroyed && lockScreenEpoch===null
      ? fileSession ?? clipboardSession : null;
  }
  const uploads=createUploads({
    signal:listeners.signal, message,
    token:uploadToken, onStart:()=>setToolsOpen(false),
    pressure:()=>{
      const rtt=latestRtt??0;
      const floor=rttSamples.length ? Math.min(...rttSamples) : 0;
      const jitter=peer?.receiverStats.jitterMs||0;
      const loss=peer?.receiverStats.loss||0;
      const queued=connection.socket?.bufferedAmount??0;
      if (loss>=.04 || queued>65536 || rtt>Math.max(140,floor+70) || jitter>40 || (pendingPing && performance.now()-pendingPing.started>300))return 2;
      if (loss>=.015 || queued>8192 || rtt>Math.max(60,floor+25) || jitter>16 || (pipelineMetrics.encode?.p95_ms??0)>28)return 1;
      return 0;
    }
  });
  function notifyViewer(value: string) {
    message(value);
    options.onSecurityNotice?.(translate(value));
  }

  const clipboard = createClipboard({ send, downloadNotice: notifyViewer, onState: options.onClipboardState, ready: () => ready && !desktopPaused && !adjustingDisplay() && lockScreenEpoch === null && !destroyed, session: () => generation,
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
      option.disabled = desktop.available !== true && !desktop.setup;
      option.setAttribute("title", translate(desktop.available === true || desktop.setup ? desktop.label : desktop.reason || "桌面不可用"));
      select.appendChild(option);
    }
    select.value = desktopMode;
    const unavailable = desktopChoices.filter((desktop) => desktop.available !== true && !desktop.setup)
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
    if (lockScreenEpoch !== null) desktopStatus(windowsConsent ? "Windows administrator confirmation" : "Enter your password on the system lock screen to unlock.");
    else if (!ready && connection.failure) desktopStatus(connection.failure);
    else if (connected || reason) desktopStatus([connected, reason].filter(Boolean).join("；"));
    updateControls();
  }

  function cancelVirtualDisplayWait() {
    virtualDisplayRequest?.abort();
    virtualDisplayRequest = undefined;
    virtualDisplayNotice = "";
  }

  function startVirtualDisplayOverSocket(signal: AbortSignal) {
    return new Promise<"accepted" | "needs_access" | "failed">(resolve => {
      if (signal.aborted) { resolve("failed"); return; }
      const finish = (result: "accepted" | "needs_access" | "failed") => {
        clearTimeout(timer);
        signal.removeEventListener("abort", abort);
        if (virtualDisplayReply === finish) virtualDisplayReply = undefined;
        resolve(result);
      };
      const abort = () => finish("failed");
      const timer = setTimeout(abort, 8000);
      signal.addEventListener("abort", abort, {once:true});
      virtualDisplayReply = finish;
      if (!send({type:"prepare_virtual_display", epoch:desktopEpoch})) finish("failed");
    });
  }

  async function prepareVirtualDisplay(nextStandby: boolean) {
    if (virtualDisplayRequest) return;
    const request = new AbortController();
    virtualDisplayRequest = request;
    const signal = AbortSignal.any([request.signal, listeners.signal]);
    const url = new URL("./desktops", location.href);
    const report = (value: string) => {
      if (signal.aborted) return;
      virtualDisplayNotice = translate(value);
      updateControls();
    };
    report(strictDesktopEpoch ? "Preparing the virtual display…" : "Confirm the virtual display driver on the Windows computer if prompted.");
    try {
      if (virtualDisplaySocketSetup && ready) {
        const result = await startVirtualDisplayOverSocket(signal);
        if (result === "needs_access") return report("Request access from this computer's device menu first, then reopen the desktop.");
        if (result !== "accepted") throw new Error("Driver setup request failed");
      } else {
        const response = await fetch(url, {
          method: "POST", credentials: "same-origin", headers: {"X-LightOS-Virtual-Display": "prepare"},
          signal: AbortSignal.any([signal, AbortSignal.timeout(10000)]),
        });
        if (!response.ok) throw new Error("Driver setup request failed");
      }
      const deadline = Date.now() + 90000;
      while (!signal.aborted && Date.now() < deadline) {
        const status = await fetch(url, {
          credentials: "same-origin", cache: "no-store", signal: AbortSignal.any([signal, AbortSignal.timeout(10000)]),
        });
        if (!status.ok) throw new Error("Driver setup status unavailable");
        const value = await status.json();
        if (signal.aborted) return;
        const virtual = (value.desktops as DesktopChoice[] | undefined)?.find(choice => choice.mode === "virtual");
        if (virtual?.available === true) {
          populateDesktops(value);
          report("");
          pendingSelection = {source: nextStandby ? undefined : "virtual", standby: nextStandby};
          standby = nextStandby;
          reopenDesktop("virtual");
          return;
        }
        if (virtual?.setup === "declined") return report("Driver installation was cancelled. Select Virtual Desktop to try again.");
        if (virtual?.setup === "restart_required") return report("Restart the Windows computer to finish installing the virtual display driver.");
        if (virtual?.setup === "console_required") return report("Unlock the Windows computer locally, then select Virtual Desktop again.");
        if (virtual?.setup === "no_output") return report("Windows accepted the virtual display driver but did not provide a virtual monitor. Check the graphics driver on the Windows computer.");
        if (virtual?.setup !== "pending") throw new Error("Driver setup did not complete");
        await new Promise<void>(resolve => setTimeout(resolve, 1500));
      }
      report(strictDesktopEpoch ? "The virtual display is still being prepared. Try again in a moment." : "Still waiting for Windows. Select Virtual Desktop again after approving the request locally.");
    } catch {
      report("Could not enable the virtual display. Keep using the physical desktop, or try again.");
    } finally {
      if (virtualDisplayRequest === request) virtualDisplayRequest = undefined;
    }
  }

  function switchDesktop(mode: string, output: string | null = null, powerChange?: boolean) {
    if (mode !== "virtual" && mode !== "physical") return;
    if (mode === "physical" && (virtualDisplayRequest || virtualDisplayNotice)) {
      cancelVirtualDisplayWait();
      updateControls();
    }
    const nextStandby = powerChange ?? (standby && mode === "virtual");
    const choice = desktopChoices.find((desktop) => desktop.mode === mode);
    if (mode === "virtual" && choice?.setup && !choice.available) {
      element("desktop-source").value = desktopMode;
      void prepareVirtualDisplay(nextStandby);
      return;
    }
    if (!choice || choice.available !== true) {
      element("desktop-source").value = desktopMode;
      desktopStatus(choice?.reason || "桌面不可用");
      return;
    }
    if (ready && mode === desktopMode && output === selectedOutput && nextStandby === standby) return;
    if (ready && portalMonitors && mode === "physical" && output) {
      if (changingMonitor || !desktopOutputs.some(item => item.name === output)) return;
      release();
      setRemoteFocus("none");
      changingMonitor = send({type:"portal_monitor", output});
      updateControls();
      return;
    }
    pendingSelection = {source: powerChange === undefined ? mode : undefined, standby: nextStandby};
    standby = nextStandby;
    reopenDesktop(mode, output);
  }

  function reopenDesktop(mode?: "virtual" | "physical", output: string | null = null) {
    const canRelease = ready && controlRelease && connection.socket?.readyState === WebSocket.OPEN;
    release();
    stopAudio();
    connection.switchDesktop(canRelease, () => {
      if (mode) {
        desktopMode = mode;
        desktopConfirmed = true;
        selectedOutput = mode === "physical" ? output : null;
      }
      uploads.reset();
      retainedFrame = false;
      resetSession();
      discardPicture();
      // Select before connect() so a virtual primary can use initial_viewport.
      if (mode) selectWindowSource(mode);
      updateDisplayMode();
      desktopStatus(`${connection.wanted ? "正在连接" : "已选择"}${desktopLabel()}，${connection.wanted ? "尚未确认" : "尚未连接"}${selectedOutput ? ` · ${selectedOutput}` : ""}。`);
      setText("state", connection.wanted ? "Connecting" : "Disconnected");
    });
  }

  function toggleStandby() {
    if (connection.switching || (!ready && !standby)) return;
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
    cancelTimer(captureRetry);
    captureRetry = null;
    captureRetries = 0;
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

  function refreshDesktopCapture() {
    // A stationary pointer can already be over the picture when the first
    // frame becomes visible, or when focus returns after a window change.
    if (ready && !desktopPaused && !destroyed && appleClipboard && remoteInput && !mobile?.isTouch() &&
        keyboardCaptureWanted && document.hasFocus() && !document.hidden && !options.isToolsOpen?.() &&
        canvas.matches?.(":hover") && (document.activeElement === document.body || document.activeElement === canvas)) {
      pointerInsideDesktop = true;
      focusDesktopInput();
    }
    void captureKeyboard();
  }

  async function captureKeyboard(retryNative = false) {
    if (keyboardRequest || (keyboardCaptured && !retryNative) || nativeInput.active() || !canCaptureKeyboard()) return;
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
          if (keyboardCaptured) {
            captureRetries = 0;
            cancelTimer(captureRetry);
            captureRetry = null;
          }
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
  const mobilePointer = isMobilePlatform();
  const pointerSurface = mobilePointer ? viewport.parentElement : null;
  if (pointerSurface?.classList.contains("workspace-scroll-area")) {
    localPointer = createLocalPointerVisibility(pointerSurface, canvas, toolHandle, pictureBounds,
      () => ready && !desktopPaused && !destroyed, listeners.signal);
  }
  const cursor = createCursorLayer(canvas, element("remote-cursor"), () => latestRtt ?? 0, pictureBounds, () => pictureRotated, mobilePointer);
  function applyMacCursor(mode: typeof macCursor) {
    macCursor = mode;
    cursor.setAlwaysVisible(mode === "always");
    publishSessionView();
  }
  const screenTrackpadEnabled = () => (lightBookEnabled || !!mobile?.isTouch()) && screenControl === "trackpad";
  const pictureZoom = createPictureZoom({ canvas, viewport, bounds: pictureBounds,
    enabled: () => ready && !desktopPaused && (nativeViewport || desktopMode === "physical" || lightBookEnabled || mobile?.isTouch() === true),
    touching: () => !!(mobile?.touching() || screenTrackpad.touching() || lightBook?.touching()),
    changed: () => { cursor.layout(); localPointer?.refresh(); scheduleVideoScale(); } });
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
    // The native IME follows the device, not the CSS rotation. While it's
    // open, align the picture with the device without leaving PC controls.
    const rotated = mobileLandscape && !mobile?.keyboardActive() && !landscapeViewport();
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
  let lastDraw = 0;
  let drawPending = false;
  let refreshedFrames = 0;
  let decodedFrames = 0;
  let displayedFormat = "";

  const renderer = createFrameRenderer({
    canvas, drawing, generation: () => generation, videoToken: () => videoToken, openingEpoch: () => openingEpoch,
    opening: () => waitingForFrame && !peer?.playing, ready: () => ready,
    visible: () => ready && connection.wanted && !desktopPaused && !connection.switching && !destroyed,
    cursorFreeFrame, resizeCanvas, recordFrame, acknowledgeFrame, acknowledges: () => frameAcknowledgements,
    message,
    invalidUpdate() {
      if (connection.socket) connection.close(connection.socket, 4003, "Invalid desktop update");
      resetSession();
    },
    canDefer(id) {
      const source = typeof id === "number" ? frameSourceSizes.get(id) : undefined;
      return !waitingForFrame && !pendingSurface && !firstFit && displayedFormat.startsWith("H.264/") &&
        (!source || (source.width === sourceWidth && source.height === sourceHeight));
    },
    backlogged: () => videoFrameIds.size > 0 || pendingVideo.length > 0 || refreshFrame !== null,
    skipped(started, decoded) {
      decodedFrames++;
      if (started !== undefined) recordDuration(decodeSamples, decoded - started);
    },
    refresh() { if (refreshFrame === null) refreshFrame = requestAnimationFrame(onRefresh); },
  });
  const { discardSurface, paintSurface, presentSocketVideo, receiveDesktopUpdate } = renderer;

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
  function onRefresh(timestamp: number) {
    if (!ready || destroyed || document.hidden || canvas.hidden || desktopPaused || connection.switching) {
      discardSurface();
      drawPending = false;
      refreshFrame = null;
      return;
    }
    // Keep the handle until the last draw so recordFrame cannot schedule a
    // second callback for this refresh. A stream change cancels the old one.
    if (renderer.pending) {
      try { paintSurface(); }
      catch (error) { refreshFrame = null; fallbackVideo(errorMessage(error)); return; }
    }
    refreshFrame = null;
    if (!drawPending) return;
    drawPending = false;
    if (refreshedFrames === 0 && openingMarks.has("draw")) markOpening("refresh");
    refreshedFrames++;
    // The automatic resolution policy consumes only passive timing from
    // renders that were already scheduled. It must not depend on a UI toggle.
    if (adaptiveTiming && scheduledAt !== null) {
      const gap = timestamp - scheduledAt;
      if (gap >= 1 && gap < 35) {
        adaptiveIntervals.push(gap);
        if (adaptiveIntervals.length === 30) {
          const period = adaptiveIntervals.sort((a,b)=>a-b)[7];
          adaptiveHz = Math.round(1000 / period);
          adaptiveIntervals.length = 0;
          nextAdaptiveSample = performance.now() + 15000;
          adaptiveTiming = false;
        }
      }
    }
    scheduledAt = null;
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
      connection.recovery.clear();
      updateControls();
      refreshDesktopCapture();
    }
    if (previewAllowed && lockScreenEpoch === null) preview.frame();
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
      if (refreshFrame === null) {
        const previous = adaptiveTiming ? document.timeline?.currentTime : null;
        scheduledAt = typeof previous === "number" ? previous : null;
        refreshFrame = requestAnimationFrame(onRefresh);
      }
    }
    const socketVideo = !rtc && (codec === "H.264" || codec === "HEVC Main10");
    const range = codec === "HEVC Main10" ? "HDR10" : "SDR";
    // The initial socket stream may have used a different codec and backend.
    // Report the last decoded video, never a preference or an SDP offer.
    if (codec !== "PNG") {
      const backend = codec === "JPEG" ? "TurboJPEG" : activeBackend && (encoderNames[activeBackend] ?? activeBackend);
      setText("encoder-status", [codec, range, backend, rtc ? "" : socketFallback].filter(Boolean).join(" · "));
    }
    const parts = [rtc ? "WebRTC · " + codec : socketVideo ? "WebSocket · " + codec : codec, ...(codec === "JPEG" || codec === "PNG" ? [] : [range]), canvas.width + " × " + canvas.height];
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
  // the browser on an otherwise idle desktop. This estimate is informational.
  const adaptiveIntervals: number[] = [];
  let adaptiveTiming = false, nextAdaptiveSample = 0;
  let scheduledAt: number | null = null;
  let adaptiveHz: number | undefined;
  let viewerHz: number | undefined;
  let pictureFps: number | undefined;
  const detailsVisible = () => !document.hidden && !!options.meters?.details.size;
  const meterVisible = () => detailsVisible() || (!document.hidden && !!options.meters?.overlay.size);
  function updateMeters() {
    if (!meterVisible()) return;
    const reading = {
      fps: pictureFps, hz: viewerHz, rtt: latestRtt === null ? undefined : Math.round(latestRtt),
    };
    options.meters?.overlay.forEach(listener => listener(reading));
    options.meters?.details.forEach(listener => listener(reading));
  }
  let cadenceFrame: number | null = null;
  let lastCadence = -Infinity;
  function sampleDisplayCadence() {
    if (!meterVisible() || cadenceFrame !== null || !ready || destroyed) return;
    lastCadence = performance.now();
    let previous = 0, remaining = 30;
    const samples: number[] = [];
    const step = (time: number) => {
      cadenceFrame = null;
      if (destroyed || !ready || !meterVisible()) {
        lastCadence = -Infinity;
        return;
      }
      const gap = time - previous;
      if (previous > 0 && gap >= 1 && gap < 100) samples.push(gap);
      previous = time;
      if (--remaining) cadenceFrame = requestAnimationFrame(step);
      else if (samples.length >= 12) {
        // Ignore occasional missed paints during a high-load connection.
        const period = samples.sort((a,b)=>a-b)[Math.floor(samples.length/4)];
        viewerHz = Math.round(1000 / period);
      }
    };
    cadenceFrame = requestAnimationFrame(step);
  }

  function stopMetrics() {
    if (cadenceFrame !== null) cancelAnimationFrame(cadenceFrame);
    cadenceFrame = null;
    lastCadence = -Infinity;
    viewerHz = pictureFps = adaptiveHz = undefined;
    adaptiveTiming = false;
    scheduledAt = null;
    nextAdaptiveSample = 0;
    adaptiveIntervals.length = 0;
    options.meters?.overlay.forEach(listener => listener({}));
    options.meters?.details.forEach(listener => listener({}));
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
    const awaitingPicture = waitingForFrame && !desktopPaused && !authorizationPending && !connection.switching;
    const elapsedReady = connection.connectedAt === null ? 0 : now - connection.connectedAt;
    // A managed host can report ready, then never send its first picture.
    // Retry media once on the authorized socket. Let slow decoders and
    // first-time permission flows keep their own deadlines.
    const silent = connection.recovery.managedID && awaitingPicture && openingMedia !== "received" && !firstFit && transportPreference !== "webrtc";
    if (!document.hidden && connection.socket && (now - connection.lastActivity >= 30_000 ||
        (awaitingPicture && elapsedReady >= (silent ? 8_000 : 45_000)))) {
      connection.failure = "Connection stopped responding; reconnecting.";
      message(connection.failure);
      connection.close(connection.socket, 4000, "Liveness timeout");
      resetSession();
      return;
    }
    if (silent && !document.hidden && openingMedia === "pending" && elapsedReady >= 2_000) {
      openingMedia = "requested";
      requestPreferredVideo();
    }
    const elapsed = now - metricsStarted;
    const watchingDetails = detailsVisible();
    adaptiveTiming = !document.hidden && now >= nextAdaptiveSample &&
      (strategyPreference === "auto" || strategyPreference === "refresh_first");
    if (meterVisible()) {
      pictureFps = elapsed >= 250 ? Math.round(refreshedFrames * 1000 / elapsed) : undefined;
      if (now - lastCadence >= 15000) sampleDisplayCadence();
    } else {
      viewerHz = pictureFps = undefined;
      lastCadence = -Infinity;
    }
    const rate = (count: number) => elapsed >= 250 && !document.hidden ? (count * 1000 / elapsed).toFixed(1) : "--";
    const rendered = rate(renderedFrames);
    const decoded = rate(decodedFrames);
    const refreshed = rate(refreshedFrames);
    renderedFrames = refreshedFrames = decodedFrames = 0;
    metricsStarted = now;

    const playingRTC = displayedStream.startsWith("webrtc/") && peer?.playing;
    const reducePixels = !!(playingRTC && peer?.receiverStats.reducePixels);
    if (decoderLimited !== reducePixels) {
      decoderLimited = reducePixels;
      scheduleVideoScale();
    }
    const timedOut = !!pendingPing && now - pendingPing.started >= 5000;
    if (timedOut) {
      pendingPing = null;
      latestRtt = null;
      updateMeters();
    }
    if (watchingDetails || !options.meters) {
      const sorted = [...rttSamples].sort((first, second) => first - second);
      const p95 = sorted.length ? Math.round(sorted[Math.ceil(sorted.length * 0.95) - 1]) : "--";
      const rtt = latestRtt === null ? "--" : Math.round(latestRtt);
      const matches = displayedStream !== "" && sampledStream === displayedStream;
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
      const audioPlayback = audio.playback;
      if (audio.enabled) details.push(`${translate("Audio")} ${audio.codec}${audioPlayback ? ` · ${translate("Buffer")} ${Math.round(audioPlayback.bufferMs)} ms · ${translate("Underruns")} ${audioPlayback.underruns} · ${translate("Dropped samples")} ${audioPlayback.dropped}` : ""}`);
      connectionDetails = (matches && pipelineMetrics.encode) || playingRTC ? "\n"+details.filter(Boolean).join("\n") : "";
      const description=element("video-details").textContent?.split("\n")[0];
      if (description) setText("video-details",description+connectionDetails);
      element("performance").setAttribute("title", details.join("\n"));
      setText("performance", `RTT ${rtt} ms · P95 ${p95} ms`);
      if (timedOut) setText("performance", `RTT 超时 · P95 ${p95} ms`);
    } else {
      connectionDetails = "";
    }
    if (!pendingPing && !document.hidden) {
      const id = ++pingSequence;
      pendingPing = { id, started: now };
      if (!send({ type: "ping", id, ...(adaptiveHz ? { refresh_hz: adaptiveHz } : {}) })) pendingPing = null;
    }
    if (ready && !destroyed) metricsTimer = setTimeout(sampleMetrics, 1000);
  }

  function listen<Name extends keyof (WindowEventMap & DocumentEventMap)>(target: EventTarget, name: Name, handler: (event: (WindowEventMap & DocumentEventMap)[Name]) => void, config: AddEventListenerOptions = {}) {
    target.addEventListener(name, handler as EventListener, { ...config, signal: listeners.signal });
  }

  function message(value: string) { setText("message", value); }

  function prepareTools() { lightBook?.cancel(); release(); unlockKeyboard(); }

  function setToolsOpen(open: boolean, focus = false) {
    if (open) prepareTools();
    if (options.onToolsOpen) {
      options.onToolsOpen(open, focus);
      return;
    }
    element("tool-panel").hidden = !open;
    element("tools-toggle").setAttribute("aria-expanded", String(open));
    if (focus) (open ? toolHandle : canvas).focus({ preventScroll: true });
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
      keyboardCaptured, remoteInput: usesRemoteInput(), version: element("software-version").textContent ?? "", output: selectedOutput ?? "",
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
    localPointer?.refresh();
    viewport.classList.toggle("physical-desktop", nativeViewport || desktopMode === "physical");
    mobile?.update();
    updateCanvasDensity();
    const recovery = connection.wanted && connection.recovery.failures >= 4 && !authorizationPending
      ? {showAfter: connection.recovery.interruption + 8000, retryAt: connection.recovery.retryAt, retry: connection.recovery.retry} : undefined;
    const clipboardLocked = lockScreenEpoch !== null || desktopPaused || connection.switching;
    options.onControls?.({ ready: ready && !desktopPaused, clipboardLocked, remoteClipboardUnavailable,
      upload: uploads.target(), fileSession: ready && !clipboardLocked ? fileSession : undefined,
      reconnectPortal: portalDesktop && desktopPaused && ready ? () => {
        if (ready && desktopPaused && !connection.switching) reopenDesktop("physical", selectedOutput);
      } : undefined, authorizationPending, protectedDesktop, windowsInputRestricted, wanted: connection.wanted, waitingForFrame,
      standby, toggleStandby: standby || standbySupported || desktopChoices.some(d => d.standby_supported)
        ? toggleStandby : undefined,
      switchApp: lockScreenEpoch === null ? switchApp : undefined,
      sendCommandSpace: lockScreenEpoch === null && appleClipboard && !remoteWindows && !mobile?.isTouch() ? sendCommandSpace : undefined,
      sendInputSourceShortcut: lockScreenEpoch === null && (remoteWindows || remoteMac) ? sendInputSourceShortcut : undefined,
      inputSourceShortcut: remoteWindows ? "windows" : remoteMac ? "macos" : undefined,
      switchAppShortcut: remoteMac && mobile?.isTouch()
        ? (isAndroidPlatform() ? "Ctrl+Alt+Tab" : "Ctrl+Option+Tab") : undefined,
      requestSecurityOptions: ready && remoteWindows && lockScreenEpoch === null ? requestSecurityOptions : undefined,
      legacyWindowsAudio: ready && !clipboardLocked && remoteWindows && strictDesktopEpoch && !audio.available && !audio.hasSession,
      // Older Mac hosts latch a failed audio probe until the desktop reopens.
      // An explicit host opt-out has no audio session and must stay disabled.
      retryMacAudio: ready && !clipboardLocked && remoteMac && audio.hasSession && !audio.available
        ? () => reopenDesktop(desktopMode, selectedOutput) : undefined,
      retainedFrame: retainedFrame && waitingForFrame, recovery, audioAvailable: audio.available && lockScreenEpoch === null, audioEnabled: audio.playing, resizeAvailable: resizeAvailable && lockScreenEpoch === null, desktopMode,
      switchingDesktop: connection.switching || changingMonitor, refreshingDesktops, virtualDisplayNotice, choices: desktopChoices, outputs: desktopOutputs });
    for (const id of controls) element(id).disabled = !ready || desktopPaused;
    if (textBox) for (const id of ["send-text", "clipboard-get", "clipboard-set", "paste-local"] as const) {
      element(id).disabled = !ready || clipboardLocked ||
        (remoteClipboardUnavailable && (id === "clipboard-get" || id === "clipboard-set")) ||
        (id === "paste-local" && !navigator.clipboard?.read && !navigator.clipboard?.readText);
    }
    for (const id of ["width", "height", "apply-size"] as const) element(id).disabled = !ready || desktopPaused || lockScreenEpoch !== null || !resizeAvailable;
    element("resize").setAttribute("aria-disabled", String(!ready || !resizeAvailable));
    element("resize").setAttribute("title", translate(nativeViewport ? "临时调整本机桌面，断开后恢复" : resizeAvailable ? "调整虚拟桌面分辨率" : "物理桌面不支持更改显示器分辨率"));
    element("desktop-controls").hidden = desktopChoices.length === 0;
    element("desktop-source").disabled = desktopChoices.length === 0;
    element("desktop-source").value = desktopMode;
    element("monitor-controls").hidden = desktopMode !== "physical" || desktopChoices.length === 0;
    element("monitor-source").disabled = connection.switching || changingMonitor || desktopOutputs.length === 0;
    element("audio").disabled = !ready || desktopPaused || lockScreenEpoch !== null || !audio.available;
    const audioLabel = audio.canStop ? "关闭声音" : "开启声音";
    for (const attribute of ["aria-label", "title", "data-tip"]) element("audio").setAttribute(attribute, translate(audioLabel));
    element("audio").setAttribute("aria-pressed", String(audio.playing));
    for (const attribute of ["aria-label", "title", "data-tip"]) element("connection").setAttribute(attribute, translate(connection.wanted ? "断开连接" : "重新连接"));
  }

  function send(command: Record<string, unknown>) {
    if (!ready || !connection.socket || connection.socket.readyState !== WebSocket.OPEN) return false;
    // Keep the first frame visible while the host changes mode. Input in
    // the old coordinate space must never land on the new desktop, including
    // via SCTP, and must not be queued for replay. Releases still pass.
    if ((changingMonitor || desktopPaused || (waitingForFrame && canvas.inert) || adjustingDisplay()) &&
        ["move", "pen", "button", "key", "chord", "scroll", "text", "lock_screen_text", "clipboard_get", "clipboard_set", "clipboard_paste_text", "clipboard_image_start", "clipboard_image_chunk", "clipboard_image_paste", "resize"].includes(String(command.type))) return false;
    if (String(command.type).startsWith("clipboard_")) {
      if (lockScreenEpoch !== null || (strictDesktopEpoch && desktopEpoch === null)) return false;
      if (strictDesktopEpoch) command = {...command, epoch:desktopEpoch};
    }
    if (focusProbe && command.pressed === false && (command.type === "button" ||
        (command.type === "key" && [15, 28, 1].includes(Number(command.code))))) probeRemoteFocus();
    if (strictDesktopEpoch && ["move", "pen", "button", "key", "chord", "scroll", "text", "lock_screen_text"].includes(String(command.type))) {
      if (desktopEpoch === null || canvas.hidden) return false;
      if (command.type === "lock_screen_text") command = {type:"text", text:command.text};
      command = {type:"windows_desktop_input", epoch:desktopEpoch, command};
    }
    if (openingVideo && ["button", "key", "chord", "scroll", "text", "lock_screen_text"].includes(String(command.type))) openingVideo.input = true;
    if (connection.socket.bufferedAmount > 262144) {
      message("Connection is too slow; reconnecting to release input safely.");
      connection.close(connection.socket, 4002, "Input backpressure");
      resetSession();
      return false;
    }
    try {
      if (!strictDesktopEpoch && peer?.playing && lockScreenEpoch === null && !connection.switching) {
        const handled = peer.input?.route(command);
        if (handled !== undefined) return handled;
      }
      connection.socket.send(JSON.stringify(command));
      return true;
    } catch {
      connection.close(connection.socket);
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
    pointer.cancelMove();
    clearTrackpadMove();
    send({ type: "release" });
    keyboard.reset();
    pointer.reset();
  }

  let unlockDialog:HTMLDialogElement|null=null;
  function resetSession() {
    if (portalMonitors) selectedOutput = null;
    portalMonitors = changingMonitor = false;
    hostHDR = hdrRejected = false;
    penInput = false;
    focusProbe = false;
    setRemoteFocus("none");
    unlockDialog?.remove();unlockDialog=null;
    securityOptionsSupported = false;
    virtualDisplaySocketSetup = false;
    virtualDisplayReply?.("failed");
    options.onSecurityNotice?.("");
    pendingChoices = null;
    openingEpoch++;
    cancelFirstFit();
    // Bridge a brief transport retry once. Failed attempts must never
    // extend the visibility of a previously authorized desktop.
    if (!retainedFrame || !connection.wanted || connection.socket || connection.recovery.failures || connection.switching || lockScreenEpoch !== null ||
        desktopPaused || authorizationPending || document.hidden || navigator.onLine === false) {
      discardPicture();
    }
    desktopPaused = false;
    portalDesktop = false;
    protectedDesktop = false;
    windowsInputRestricted = false;
    windowsConsent = false;
    strictDesktopEpoch = false;
    desktopEpoch = null;
    cancelOpeningVideo();
    waitingForFrame = true;
    canvas.inert = retainedFrame;
    setText("encoder-status", "");
    socketFallback = "";
    rtcAvailable = false;
    releasePeer();
    connection.initializing = false;
    authorizationPending = false;
    pictureZoom.reset();
    cursorSession = null;
    cursor.reset(); frameCursorModes.clear(); frameSourceSizes.clear();
    videoScaling = false;
    lastVideoBounds = null;
    decoderLimited = false;
    cancelTimer(videoScaleTimer); videoScaleTimer = null;
    clipboard.reset();
    uploads.reset();uploadAvailable=false;fileSession=undefined;richClipboard=false;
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
    renderer.discardJpeg();
    clipboardPending = false;
    frameAcknowledgements = false;
    losslessAvailable = false;
    sequencedFrames = false;
    pendingFrameId = null;
    closeVideo();
    keyboard.reset();
    pointer.reset();
    release();
    audio.reset();
    updateControls();
  }

  function desktopURL() {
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
    if (desktopMode === "physical" && !portalMonitors && selectedOutput) url.searchParams.set("output", selectedOutput);
    if (desktopChoices.length) desktopStatus(`正在连接${desktopLabel()}，尚未确认${selectedOutput ? ` · ${selectedOutput}` : ""}。`);
    for (const stage of openingMarks) performance.clearMarks?.("desktop." + stage);
    openingMarks.clear();
    return url;
  }

  function receiveBinary(data: ArrayBuffer) {
    if (!ready || desktopPaused) return;
    const kind = new Uint8Array(data, 0, 1)[0];
    if (transportPreference === "webrtc" && !windowsConsent && kind !== 2) return;
    if (peer?.playing && (kind === 1 || kind === 3)) return;
    if (waitingForFrame && (kind === 1 || kind === 3 || kind === 4)) {
      openingMedia = "received";
      markOpening("socketVideo");
    }
    if (kind === 1 && data.byteLength <= 16777216) {
      renderer.jpeg(data.slice(1), pendingFrameId);
      pendingFrameId = null;
    } else if (kind === 2) {
      audio.receiveLegacy(data);
    } else if (kind === 3 && data.byteLength <= 16777216) {
      const id = pendingFrameId;
      pendingFrameId = null;
      receiveVideo(data, id);
    } else if (kind === 4) {
      const id = pendingFrameId; pendingFrameId = null;
      receiveDesktopUpdate(data, id);
    }
  }

  function warmRetry(interruption: number) {
    // The first backoff is at most 600 ms. Bound the rest of the warm
    // reconnect, including a stalled handshake, from the original loss.
    if (retainedFrame && waitingForFrame && retainedFrameTimer === null) {
      const remaining = interruption + 1500 - Date.now();
      if (remaining <= 0) discardPicture();
      else retainedFrameTimer = setTimeout(expireInterruptedPicture, Math.min(1500, remaining));
    }
  }

  function disconnect() {
    cancelVirtualDisplayWait();
    lastVirtualReplacement = -Infinity;
    virtualReplacementRetries = 0;
    connection.stop();
    connection.failure = "";
    release();
    stopAudio();
    resetSession();
    if (connection.socket) connection.socket.close(1000, "Client disconnected");
    setText("state", "Disconnected");
    updateControls();
  }

  function receiveJSON(raw: string) {
    let value;
    try { value = JSON.parse(raw); } catch { message("Invalid server JSON."); return; }
    if (!value || typeof value !== "object") return;
    if(value.type==="gnome_unlock" && !ready && connection.socket) {
      const socket=connection.socket;
      if(!window.isSecureContext || !socket.url.startsWith("wss:")){
        connection.stop();socket.close();
        message("Use HTTPS to unlock the GNOME desktop.");
        return;
      }
      connection.initializing=true;
      // The server bounds the whole unlock exchange to two minutes.
      connection.armReadinessTimeout(socket, 125000);
      authorizationPending=true;
      discardPicture();
      preview.invalidate(false);
      unlockDialog?.remove();
      const dialog=document.createElement("dialog");
      unlockDialog=dialog;
      dialog.className="gnome-unlock";
      const form=document.createElement("form");
      const title=document.createElement("strong");
      title.textContent=translate(value.retry?"Authentication failed. Check the account and password.":"Unlock GNOME desktop");
      const password=document.createElement("input");
      password.type="password";
      password.required=true;
      password.maxLength=512;
      password.autocomplete="off";
      password.placeholder=translate("Remote computer password");
      password.setAttribute("aria-label",password.placeholder);
      const actions=document.createElement("div");
      const cancel=document.createElement("button");
      cancel.type="button";cancel.textContent=translate("Cancel");
      const submit=document.createElement("button");
      submit.type="submit";submit.textContent=translate("Unlock");
      const abort=()=>{password.value="";dialog.remove();if(socket===connection.socket)disconnect();};
      cancel.onclick=abort;dialog.oncancel=abort;
      form.onsubmit=event=>{
        event.preventDefault();
        if(socket!==connection.socket||socket.readyState!==WebSocket.OPEN)return;
        const bytes=new TextEncoder().encode(password.value);
        password.value="";
        try{socket.send(bytes);}finally{bytes.fill(0);dialog.remove();unlockDialog=null;}
      };
      actions.append(cancel,submit);form.append(title,password,actions);dialog.append(form);
      document.body.append(dialog);dialog.showModal();password.focus();
      return;
    }
    if (value.type === "virtual_display_setup") {
      virtualDisplayReply?.(value.accepted === true ? "accepted" : value.needs_access === true ? "needs_access" : "failed");
      return;
    }
    if (typeof value.type === "string" && value.type.startsWith("rtc_")) {
      peer?.receive(value);
      return;
    }
    if (transportPreference === "webrtc" && !windowsConsent && (value.type === "frame_id" || value.type === "video_config")) return;
    if (value.type === "virtual_output_changed" && desktopMode === "virtual" && !connection.switching) {
      discardPicture();
      const now = performance.now();
      if (now - lastVirtualReplacement >= 10000) virtualReplacementRetries = 0;
      lastVirtualReplacement = now;
      if (virtualReplacementRetries >= 2) {
        disconnect();
        connection.failure = "The virtual display changed again. Reconnect when the display is stable.";
        message(connection.failure);
        desktopStatus(connection.failure);
      } else {
        virtualReplacementRetries++;
        reopenDesktop("virtual");
      }
      return;
    }
    if (value.type === "pen_input" && value.available === false && penInput) {
      penInput = false;
      pointer.releasePen();
      notifyViewer("Pen input stopped. Use the pen as a pointer.");
      return;
    }
    if (value.type === "portal_monitor" && portalMonitors && changingMonitor) {
      changingMonitor = false;
      selectedOutput = value.output;
      if (value.selected) {
        waitingForFrame = true;
        canvas.inert = true;
        preview.invalidate(false);
        if (typeof value.hdr10 === "boolean") hostHDR = value.hdr10;
        hdrRejected = false;
        rejectedBackends.clear();
        resetDecodeAttempt();
        rtcFailure = "";
        activeBackend = null;
        waitingForBackend = false;
        releasePeer(true);
        closeVideo();
        renderer.discardJpeg();
        pendingFrameId = null;
        frameCursorModes.clear();
        frameSourceSizes.clear();
        discardPicture();
        if (!desktopPaused) requestPreferredVideo();
      } else message("Monitor disconnected. Select an available display.");
      populateDesktops({desktops:desktopChoices,outputs:value.outputs,reason:discoveryReason});
      updateControls();
      return;
    }
    if (value.type === "output_removed" && desktopMode === "physical" && !connection.switching) {
      peer?.input?.stop(false);
      preview.invalidate(false);
      uploads.reset();
      disconnect();
      selectedOutput = null;
      connection.failure = "Monitor disconnected. Select an available display.";
      populateDesktops({desktops: desktopChoices, outputs: value.outputs});
      message(connection.failure);
      desktopStatus(connection.failure);
      return;
    }
    if (clipboard.receive(value)) return;
    if (value.type === "controller_busy" || value.type === "controller_replaced") {
      preview.invalidate(false);
      uploads.reset();
      const ownership = value.type === "controller_replaced" ? "replaced" : value.takeover_available === true ? "busy" : "unavailable";
      connection.stop();
      connection.failure = ownership === "replaced"
        ? "Remote desktop is connected in another window."
        : ownership === "busy" ? "Another window is using the remote desktop."
        : "Another controller is using the remote desktop. Disconnect it before reconnecting.";
      resetSession();
      setText("state", "Disconnected");
      message(connection.failure);
      desktopStatus(connection.failure);
      options.onOwnership?.(ownership);
      connection.socket?.close(1000, "Controller unavailable");
    } else if (value.type === "desktop_initializing" && !ready && connection.socket) {
      connection.initializing = true;
      authorizationPending = value.requires_consent === true;
      // Never automatically reissue a system permission prompt.
      if (value.requires_consent !== false) {
        discardPicture();
        connection.recovery.clear();
      }
      updateControls();
      // Portal consent and first-frame capture have a bounded server deadline.
      // A broken initialization must not automatically reopen consent.
      connection.armReadinessTimeout(connection.socket, 60000);
    } else if (value.type === "text_focus") {
      if (focusProbe && ready && value.id === focusSequence && lockScreenEpoch === null && !desktopPaused)
        setRemoteFocus(value.kind === "password" || value.kind === "text" ? value.kind : "none", value.rect);
    } else if (value.type === "ready") {
      portalMonitors = value.portal_monitors === true;
      hostHDR = value.hdr10 === true;
      hdrRejected = false;
      penInput = value.pen_input === true;
      focusProbe = value.focus_probe === true;
      // A proxy or an older host may have discarded a source request. Do not
      // display or control the physical screen under a virtual desktop label.
      if ((desktopMode === "virtual" && (pendingSelection?.source ?? preferredSource) === "virtual" && value.desktop !== "virtual") ||
          (standby && (value.standby !== true || value.desktop !== "virtual"))) {
        connection.wanted = false;
        connection.failure = standby ? "Monitor standby could not be verified." : "Virtual desktop was not activated.";
        discardPicture();
        message(connection.failure);
        desktopStatus(connection.failure);
        if (connection.socket) connection.close(connection.socket);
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
      videoClock = Number.isInteger(value.video_clock_hz) ? value.video_clock_hz : 0;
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
      connection.initializing = false;
      authorizationPending = false;
      desktopPaused = false;
      protectedDesktop = false;
      lockScreenEpoch = lockEpoch(value.lock_screen_epoch);
      windowsConsent = value.windows_consent === true && lockScreenEpoch !== null;
      desktopEpoch = lockEpoch(value.desktop_epoch);
      strictDesktopEpoch = desktopEpoch !== null;
      virtualDisplaySocketSetup = value.virtual_display_setup === true;
      previewAllowed = value.preview_allowed !== false;
      if (!previewAllowed) preview.invalidate(false);
      keyChords = value.key_chords === true;
      imageClipboard = value.image_clipboard === true;
      textClipboard = value.text_clipboard === true;
      remoteClipboardUnavailable = value.text_clipboard === false && !imageClipboard;
      clipboardTextInput = value.clipboard_text_input === true;
      uploadAvailable=value.upload===true;
      fileSession=typeof value.file_session==="string" && /^[0-9a-f]{32}$/.test(value.file_session) ? value.file_session : undefined;
      richClipboard=value.rich_clipboard===true;
      binaryClipboard=value.clipboard_binary===true;
      clipboardSession=typeof value.clipboard_session==="string"&&/^[0-9a-f]{32}$/.test(value.clipboard_session)?value.clipboard_session:null;
      clipboardSync=value.clipboard_sync===true;
      resizeScaleAvailable = value.resize_scale === true;
      resizeScales = Array.isArray(value.resize_scales) ? CAPTURE_SCALES.filter(scale => value.resize_scales.includes(scale)) : LEGACY_SCALES;
      lastAutoResolution = null;
      controlRelease = value.control_release === true;
      connection.failure = "";
      if (typeof value.version === "string" && value.version.length <= 64 && /^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.+-]+)?$/.test(value.version)) {
        setText("software-version", `v${value.version}`);
      }
      desktopMode = value.desktop === "physical" ? "physical" : "virtual";
      standby = value.standby === true;
      standbySupported = value.standby_supported === true;
      commitDesktopSelection(desktopMode);
      portalDesktop = value.desktop === "physical" && value.desktop_backend === "portal";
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
      desktopStatus(windowsConsent ? "Windows administrator confirmation" : `已连接${desktopLabel()}${selectedOutput ? ` · ${selectedOutput}` : ""}。`);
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
      connection.ready();
      audio.configure(value);
      setText("state", "Connected");
      message(audio.available ? `Desktop ready. Audio is ${audio.enabled ? "on" : "off until enabled"}.` : "Desktop ready. Server audio is unavailable.");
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
      if (focusProbe && lockScreenEpoch === null) probeRemoteFocus();
      if (lockScreenEpoch === null) clipboard.connect(clipboardSession,clipboardSync,desktopEpoch);
      else preview.invalidate(true);
      updateControls();
      if (document.activeElement === canvas) focusDesktopInput();
      scheduleAutoResize();
      refreshDesktopCapture();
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
      if (!ready) {
        if (value.available === false && value.reason === "windows_protected_desktop" && connection.socket) {
          desktopPaused = protectedDesktop = true;
          discardPicture();
          // The host waits up to three minutes without prompting or opening
          // capture; leave time for the first frame after Windows returns.
          connection.armReadinessTimeout(connection.socket, 195000);
          updateControls();
        }
        return;
      }
      const wasPaused = desktopPaused;
      desktopPaused = !value.available;
      protectedDesktop = desktopPaused && value.reason === "windows_protected_desktop";
      const nextLockScreen = value.available ? lockEpoch(value.lock_screen_epoch) : null;
      const wasConsent = windowsConsent;
      windowsConsent = value.windows_consent === true && nextLockScreen !== null;
      if (desktopPaused || nextLockScreen !== null) windowsInputRestricted = false;
      const lockChanged = lockScreenEpoch !== nextLockScreen;
      lockScreenEpoch = nextLockScreen;
      const nextDesktop = value.available ? lockEpoch(value.desktop_epoch) : null;
      const desktopChanged = strictDesktopEpoch && desktopEpoch !== nextDesktop;
      if (desktopChanged || lockChanged || desktopPaused) setRemoteFocus("none");
      if (desktopChanged) desktopEpoch = nextDesktop;
      if ((portalDesktop && desktopPaused) || desktopChanged || (lockChanged && (wasConsent || windowsConsent))) {
        discardPicture();
        waitingForFrame = true;
        canvas.inert = true;
      }
      if (nativeViewport && (lockChanged || (desktopPaused && pendingSurface))) {
        finishViewport();
        lastRequestedSize = lastAutoResolution = null;
      }
      if (wasPaused || lockChanged) {
        if (waitingForFrame) {
          connection.connectedAt = performance.now();
          openingMedia = "pending";
        }
        if (nativeViewport && !desktopPaused) scheduleAutoResize();
      }
      if (typeof value.audio === "boolean") {
        audio.setAvailable(value.audio);
      }
      if (desktopPaused || lockChanged || desktopChanged) {
        openingEpoch++;
        peer?.input?.stop(false);
        uploads.reset();
        if (previewAllowed) preview.invalidate(desktopPaused || lockScreenEpoch !== null);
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
        renderer.discardJpeg();
        pendingFrameId = null;
        drawing?.clearRect(0, 0, canvas.width, canvas.height);
        keyboard.reset();
        pointer.reset();
      }
      if (desktopPaused) desktopStatus(protectedDesktop
        ? "Windows switched to a protected screen. If there is an administrator prompt, respond on the controlled PC."
        : "Desktop locked or temporarily unavailable.");
      else {
        if (openingVideo && (wasPaused || lockChanged)) beginVideo();
        else if (!peer) offerPeer(videoPreference === "h264");
        if (cursorSession) cursor.connect(cursorSession, remoteMac && lockScreenEpoch === null);
        else cursor.present(cursorEmbedded);
        if (lockScreenEpoch === null) {
          clipboard.connect(clipboardSession,clipboardSync,desktopEpoch);
          desktopStatus(`已连接${desktopLabel()}${selectedOutput ? ` · ${selectedOutput}` : ""}。`);
        } else desktopStatus(windowsConsent ? "Windows administrator confirmation" : "Enter your password on the system lock screen to unlock.");
      }
      updateControls();
    } else if (value.type === "pong" && pendingPing && value.id === pendingPing.id) {
      latestRtt = Math.max(0, performance.now() - pendingPing.started);
      rttSamples.push(latestRtt);
      updateMeters();
      if (value.video_metrics && typeof value.video_metrics === "object") {
        pipelineMetrics = value.video_metrics;
        const m=value.video_metrics;
        sampledStream = (m.transport ?? "websocket") + "/" + (m.encoder_backend ?? "");
        hostMetrics=options.meters && !detailsVisible() ? "" : (m.sample_ms === undefined || m.sample_ms >= 250) && typeof m.encode_fps==="number" && typeof m.source_fps==="number" ?
          (typeof m.capture_fps==="number" && m.capture_fps > 0 ? translate("Captured")+" "+m.capture_fps.toFixed(1)+" FPS · " : "")+
          (m.encode_fps === 0 && m.source_fps === 0 ? translate("Video idle") :
            translate("Sampled")+" "+m.source_fps.toFixed(1)+" · "+translate("Encode")+" "+m.encode_fps.toFixed(1)+" FPS")+
          " · "+translate(m.hardware===true ? "Hardware encoder" : m.hardware===false ? "Software encoder" : "Encoder acceleration unknown")+
          (Number.isInteger(m.fps_limit)?" · "+translate("Limit")+" "+m.fps_limit+" FPS":"")+
          (Number.isInteger(m.encoder_edge_limit)?" · "+translate("Encoder load limit")+" "+m.encoder_edge_limit+" px":"")+
          (["desktop","detail","motion","scroll"].includes(m.scene)?" · "+translate("Scene "+m.scene):"")+(m.budget?" · "+translate("Estimate")+" "+Math.round((m.link_estimate ?? m.budget)/1000)+" kbps":"") : "";
      }
      if (rttSamples.length > 30) rttSamples.shift();
      pendingPing = null;
      const restricted = !desktopPaused && lockScreenEpoch === null && value.windows_input_restricted === true;
      if (windowsInputRestricted !== restricted) {
        windowsInputRestricted = restricted;
        updateControls();
      }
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
      if (!textBox || !clipboardPending) return;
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
        connection.failure = `Server: ${value.message.slice(0, 2048)}`;
        if (value.retryable === false) {
          unlockDialog?.remove();
          unlockDialog = null;
          authorizationPending = false;
          connection.stop();
          updateControls();
        }
      }
      message(`Server: ${value.message.slice(0, 2048)}`);
      desktopStatus(translate(value.message.slice(0, 2048)));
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
      ...(codec === "h264" && wantHDR() ? {hdr10:true} : {}),
      ...(backendSelection && codec === "h264" ? { backend: backendPreference } : {}),
      ...(rejected ? { rejected_backend: rejected, decoder_failure: failure } : {}),
      ...(videoRequestIds ? { request_id: videoRequestId } : {}),
    });
  }

  function requestPreferredVideo(initial = false) {
    cancelOpeningVideo();
    if (windowsConsent) return;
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
    if (connection.wanted && connection.socket && !connection.switching) reopenDesktop();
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
    } else if (key === (mobilePlatform ? mobilePCRemoteInputKey : remoteInputKey) && !!newValue && remoteInput !== (newValue === "on")) {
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

  hdrDisplay?.addEventListener?.("change", () => {
    if (ready && hostHDR && !desktopPaused && !destroyed) requestPreferredVideo();
  }, {signal:listeners.signal});

  function fallbackVideo(reason = "H264 decoding failed", invalidConfig = false) {
    if (activeBackend === "libx265" && !hdrRejected) {
      hdrRejected = true;
      requestPreferredVideo();
      return;
    }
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

  async function configureVideo(value: {hdr10?: boolean; codec: string; width: number; height: number; backend?: string; fallback_reason?: string; request_id?: number}) {
    if (videoRequestIds && value.request_id !== videoRequestId) return;
    closeVideo();
    if (!waitingForFrame) renderer.discardJpeg();
    waitingForBackend = false;
    const hdr = value.hdr10 === true && value.codec === "hev1.2.4.L153.B0";
    if (!hdr && wantHDR() && value.fallback_reason?.startsWith("HDR10")) hdrRejected = true;
    activeBackend = hdr ? "libx265" : typeof value.backend === "string" && ["openh264", "x264", "turbojpeg", ...encoderBackends].includes(value.backend) ? value.backend : null;
    socketFallback = typeof value.fallback_reason === "string" ? value.fallback_reason : "";
    if (value.codec === "jpeg") return;
    const key=[activeBackend,value.codec,value.width,value.height].join("/");
    if (key!==decodeAttempt.key || performance.now()>decodeAttempt.until) {
      resetDecodeAttempt();
      decodeAttempt.key=key;
    }
    if ((hdr ? !wantHDR() : !/^avc1\.[0-9a-f]{6}$/i.test(value.codec)) || !window.VideoDecoder || !validDimensions(value.width, value.height)) { fallbackVideo("Invalid H.264 configuration",true); return; }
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
          if (hdr && (String(frame.colorSpace?.transfer) !== "pq" || String(frame.colorSpace?.primaries) !== "bt2020" ||
              (frame.format && !frame.format.includes("P10")))) {
            frame.close();
            fallbackVideo("Decoder did not preserve HDR10");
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

  listen(toolHandle, "click", event => {
    if (!event.defaultPrevented && !options.onToolsOpen) setToolsOpen(Boolean(element("tool-panel").hidden), true);
  });
  listen(document, "keydown", (event) => {
    if (event.key === "Escape" && !options.onToolsOpen && !element("tool-panel").hidden && !event.ctrlKey && !event.altKey && !event.shiftKey) {
      event.preventDefault();
      setToolsOpen(false, true);
    }
  });

  const pointer = createPointerInput({
    canvas, listen, ready: () => ready, paused: () => desktopPaused,
    pen: () => penInput && lockScreenEpoch === null && !windowsInputRestricted,
    unorderedMotion: () => !!(peer?.playing && peer.input?.active && lockScreenEpoch === null && !connection.switching),
    adjustingDisplay, screenTrackpadEnabled, send, release, clearTrackpadMove,
    flushTrackpadMove: () => { if (pendingTrackpadMove) flushTrackpadMove(); },
    rotated: () => pictureRotated,
    handlePointer: (event, action) => mobile?.handlePointer(event, action) ?? false,
    lostPointer: id => mobile?.lostPointer(id),
    point: (x, y, rect) => cursor.move(x, y, mobile?.bounds() ? "touch" : "mouse", rect),
    focus(event) {
      pointerInsideDesktop = true;
      keyboardCaptureWanted = true;
      setToolsOpen(false);
      if (mobile?.isTouch() && !lightBookEnabled) canvas.focus({ preventScroll: true });
      else focusDesktopInput();
      void captureKeyboard();
      syncModifiers(event);
    },
  });
  const { move } = pointer;

  function hardwareKey(event: KeyboardEvent, editable = false) {
    if (!mobile?.isTouch() && !pointerInsideDesktop) return false;
    const name = physicalCode(event);
    // A Mac WebView can deliver Space before the native lease is ready,
    // and can omit Space-up when Command is held. Complete a single tap.
    if (appleClipboard && remoteInput && !mobile?.isTouch() && !nativeInput.active() &&
        name === "Space" && event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey &&
        !event.isComposing && event.keyCode !== 229 && lockScreenEpoch === null &&
        canCaptureKeyboard() && !connection.switching) {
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
    if (usesRemoteInput()) {
      if (mobilePlatform && (event.isComposing || event.keyCode === 229)) return false;
      const code = Object.hasOwn(KEY_CODES, name) ? KEY_CODES[name] : undefined;
      if (code === undefined) return false;
      syncModifiers(event);
      if (pasteAfterFocus(code, event.repeat, event)) return event.defaultPrevented;
      event.preventDefault();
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
      release(); keyboard.localMeta = event.metaKey;
      return false;
    }
    if(appleClipboard&&event.metaKey&&!event.ctrlKey&&!event.altKey&&!event.shiftKey
      &&(name==="KeyC"||name==="KeyX")) {
      if(event.repeat){event.preventDefault();return true;}
      if(clipboard.copyKey(KEY_CODES[name],undefined,true)) {
        event.preventDefault();release();keyboard.localMeta = true;clipboardKeyEvent=KEY_CODES[name];return true;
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
    if (!event.metaKey && (event.code==="MetaLeft"||event.code==="MetaRight")) keyboard.localMeta = false;
    if (deferredMeta.delete(code) && !event.metaKey && ready && !desktopPaused && keyboardFocused()) {
      event.preventDefault();
      send({type:"key",code,pressed:true});
      send({type:"key",code,pressed:false});
    }
    if (liftKey(code)) event.preventDefault();
    if (document.activeElement === keyboardInput && !mobile?.isTouch() && !keys.size) return;
    if (ready && keyboardFocused() && (mobile?.isTouch() || pointerInsideDesktop) && !(event.code === "KeyV" && (event.ctrlKey || event.metaKey))) syncModifiers(event, false);
  });
  listen(canvas, "compositionstart", (event) => { if (usesRemoteInput() || nativeInput.active() || nativeInput.acquiring()) { event.preventDefault();return; } composing = true; release(); });
  listen(canvas, "compositionend", (event) => { composing = false;if (!usesRemoteInput() && !nativeInput.active() && !nativeInput.acquiring()) commitInputText(event.data); });
  if (textBox) {
    listen(textBox, "compositionstart", () => { composing = true; });
    listen(textBox, "compositionend", () => { composing = false; });
    listen(textBox, "blur", () => { composing = false; });
  }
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
      release();keyboard.localMeta = appleClipboard;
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
  listen(window, "focus", () => { clipboard.localFocusEntered(); refreshDesktopCapture(); });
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
      refreshDesktopCapture();
      if (ready && !desktopPaused) requestPreferredVideo();
    }
  });
  function reconnect(takeover = false) {
    if (destroyed || ready) return;
    options.onOwnership?.(null);
    connection.reconnect(takeover);
  }
  listen(element("connection"), "click", () => {
    if (connection.wanted) {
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
    if (destroyed || document.hidden || refreshingDesktops || connection.switching) return;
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
  function restoreOriginalDisplay() {
    void displayMode(mobile?.isTouch() ? "actual" : "original", true);
  }
  listen(element("mode-fit"), "click", () => {
    if (followsWindow()) restoreOriginalDisplay();
    else void displayMode("fit");
  });
  listen(element("mode-actual"), "click", () => {
    if (!isMobilePlatform() && !followsWindow() && windowMode === "actual") void displayMode("original");
    else void displayMode("actual", true);
  });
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
  listen(element("restore-display"), "click", restoreOriginalDisplay);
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
    if (!fullscreen) {
      if (!mobileLandscape) screenRotation.reset();
      // Native capture is scoped to the focused desktop, independent of
      // browser fullscreen. Do not tear it down during a display transition.
      if (!canCaptureKeyboard(nativeInput.ownsWaylandFocus()) || (!nativeInput.active() && keyboardRequest !== "native")) {
        release();
        unlockKeyboard();
      }
      if (remoteInput && !mobile?.isTouch()) refreshDesktopCapture();
    }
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
    if (!desktopPaused && lockScreenEpoch === null && !connection.switching && !adjustingDisplay()) {
      release();
      if (send({ type: "security_options" })) return;
    }
    options.onSecurityNotice?.(translate("Ctrl+Alt+Del needs an active, unlocked desktop."));
  }
  function sendSystemSpace(modifier: number) {
    if (!ready || destroyed || desktopPaused || lockScreenEpoch !== null || connection.switching || adjustingDisplay()) return;
    sendChord([modifier, KEY_CODES.Space]);
  }
  function sendCommandSpace() {
    sendSystemSpace(KEY_CODES.MetaLeft);
  }
  function sendInputSourceShortcut() {
    if (remoteWindows) sendSystemSpace(KEY_CODES.MetaLeft);
    else if (remoteMac) sendSystemSpace(KEY_CODES.ControlLeft);
  }
  function switchApp(reverse = false) {
    if (!ready || destroyed || desktopPaused || lockScreenEpoch !== null || connection.switching) return;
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
  if (textBox) {
    listen(element("send-text"), "click", () => { if (!composing) typeText(textBox.value); });
    listen(element("clipboard-get"), "click", () => {
      clipboardPending = send({ type: "clipboard_get" });
    });
    listen(element("clipboard-set"), "click", () => {
      if (validText(textBox.value) && send({ type: "clipboard_set", text: textBox.value })) message("Remote clipboard update requested.");
    });
    listen(element("paste-local"), "click", () => { localPasteShift = false; void clipboard.read(true, false, () => setToolsOpen(false, true)); });
  }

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
    listeners.abort();
    connection.dispose();
  }

  listen(window, "offline", expireInterruptedPicture);
  listen(window, "online", () => {
    if (!connection.wanted || destroyed || connection.socket) return;
    void connection.recovery.retry();
  });
  listen(document, "visibilitychange", () => {
    if (document.hidden) {
      expireInterruptedPicture();
    } else {
      connection.lastActivity = performance.now();
      if (waitingForFrame && connection.connectedAt !== null) connection.connectedAt = connection.lastActivity;
    }
  });

  listen(window, "pagehide", (event) => {
    preview.flush();
    resumeWanted = connection.wanted;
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
    connection.wanted = true; updateControls(); connection.connect();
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
    buttonHeld: pointer.held,
    ready: () => ready && !desktopPaused && !adjustingDisplay(),
    button(button: number, pressed: boolean) {
      if (!ready || desktopPaused) return false;
      flushTrackpadMove();
      return pointer.button(button, pressed);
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
    toggleAudio: () => { void toggleAudio(); }, audioAvailable: () => audio.available && lockScreenEpoch === null, rotated: () => pictureRotated,
    ready: () => ready && !desktopPaused && !adjustingDisplay(), lightBook: () => lightBookEnabled, zoom: pictureZoom, send, text: commitInputText, move, tools: (open) => setToolsOpen(open), translate,
    landscape: () => mobileLandscape, localHardwareInput: () => mobileLandscape && !remoteInput, directTouch: () => !screenTrackpadEnabled(),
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
    layout: () => {
      if (mobileLandscape) syncLandscape();
      updateCanvasDensity(); pictureZoom.layout(); scheduleAutoResize(); scheduleVideoScale();
    },
  });
  // Place the dock before the first paint and the initial resolution request.
  if (lightBookEnabled) mobile.refreshLayout();
  connection.wanted = true;
  setToolsOpen(false);
  updateDisplayMode();
  updateControls();
  function startDesktop() {
    if (destroyed || !connection.wanted) return;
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
    if (connection.recovery.managedID) void connection.recovery.retry();
    else connection.connect();
  }
  const loading = pendingDesktopPreferences();
  if (!drawing) { disconnect(); message("Canvas rendering is unavailable in this browser."); }
  else if (loading) void loading.then(startDesktop);
  else startDesktop();
  return {
    destroy, disconnect, setLightBook, toggleLandscape, refreshDesktops,
    setMacCursor(mode: typeof macCursor) {
      if (!remoteMac || mode === macCursor) return;
      savePreference(macCursorKey, mode);
      applyMacCursor(mode);
    },
    setClipboardSync(enabled: boolean) { clipboard.setSharing(enabled); },
    setRemoteInput(enabled: boolean) {
      if ((mobilePlatform && !mobileLandscape) || enabled === remoteInput) return;
      release();
      remoteInput = enabled;
      if (mobilePlatform) saveMobilePCRemoteInput(enabled);
      else savePreference(remoteInputKey, enabled ? "on" : "off");
      unlockKeyboard();
      if (mobilePlatform) return;
      keyboardCaptureWanted = true;
      setToolsOpen(false, true);
      focusDesktopInput();
      void captureKeyboard();
    },
    switchLightBookPanel() { release(); mobile?.reset(); },
    showSystemKeyboard(visible=true) {
      if ((!lightBookEnabled && !mobileLandscape) || !mobile?.isTouch()) return;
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
      updateControls(); updateDisplayMode();
    },
    prepareTools,
  };
}
