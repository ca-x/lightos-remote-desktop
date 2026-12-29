import { decodeDesktopTiles, parseDesktopUpdate } from "./desktop-updates";

export function validDimensions(width: number, height: number) {
  return Number.isInteger(width) && Number.isInteger(height) && width >= 1 && height >= 1 &&
    width <= 8192 && height <= 8192 && width * height <= 33554432;
}

type FrameID = number | null | undefined;
interface RendererHooks {
  canvas: HTMLCanvasElement;
  drawing: CanvasRenderingContext2D | null;
  generation(): number;
  videoToken(): number;
  openingEpoch(): number;
  opening(): boolean;
  ready(): boolean;
  visible(): boolean;
  cursorFreeFrame(id: FrameID): boolean;
  resizeCanvas(width: number, height: number, id: FrameID): void;
  recordFrame(codec: string, drawStart: number, id?: FrameID, rtc?: boolean, decodeStart?: number, decoded?: number): void;
  acknowledgeFrame(id: FrameID): void;
  acknowledges(): boolean;
  message(text: string): void;
  invalidUpdate(): void;
  canDefer(id: FrameID): boolean;
  backlogged(decoded: number): boolean;
  skipped(started: number | undefined, decoded: number): void;
  refresh(): void;
}

// JPEG is latest-only. Lossless updates must commit in order. A decoded
// surface transfers ownership to this renderer until draw, replacement or
// reset. The RTC peer instead lends its frame for a single synchronous draw.
export function createFrameRenderer(hooks: RendererHooks) {
  const { canvas, drawing, cursorFreeFrame, resizeCanvas, recordFrame, message, acknowledgeFrame } = hooks;
  let pendingFrame: { data: ArrayBuffer; generation: number; videoToken: number; openingEpoch: number; id: number | null } | null = null;
  let decoding = false;
  let losslessChain = Promise.resolve();
  let pendingSurfaceFrame: {
    frame: VideoFrame;
    id: number | null | undefined;
    started?: number;
    decoded: number;
  } | null = null;

  function draw(source: CanvasImageSource, width: number, height: number, id: FrameID) {
    resizeCanvas(width, height, id);
    const start = performance.now();
    drawing?.drawImage(source, 0, 0, canvas.width, canvas.height);
    return start;
  }

  function jpeg(data: ArrayBuffer, id: number | null) {
    pendingFrame = { data, id, generation: hooks.generation(), videoToken: hooks.videoToken(), openingEpoch: hooks.openingEpoch() };
    void decodeFrames();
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
          const opening = hooks.opening() && frame.openingEpoch === hooks.openingEpoch();
          if (frame.generation === hooks.generation() && (frame.videoToken === hooks.videoToken() || opening) &&
              hooks.visible()) {
            if (!cursorFreeFrame(frame.id)) continue;
            if (!validDimensions(bitmap.width, bitmap.height)) {
              message("Server supplied invalid JPEG dimensions.");
              continue;
            }
            draw(bitmap, bitmap.width, bitmap.height, frame.id);
            recordFrame("JPEG", decoded, frame.id, false, started);
          }
        } catch {
          if (frame.generation === hooks.generation() && hooks.ready()) message("Could not decode a desktop JPEG frame.");
        } finally {
          bitmap?.close();
          if (frame.generation === hooks.generation() && frame.videoToken === hooks.videoToken() &&
              hooks.ready() && hooks.acknowledges()) acknowledgeFrame(frame.id);
        }
      }
    } finally { decoding = false; }
  }

  function receiveDesktopUpdate(data: ArrayBuffer, id: number | null) {
    const token = hooks.videoToken(), session = hooks.generation();
    const active = () => token === hooks.videoToken() && session === hooks.generation() && hooks.visible();
    losslessChain = losslessChain.catch(() => {}).then(async () => {
      if (!active()) return;
      if (!cursorFreeFrame(id)) return;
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
      hooks.invalidUpdate();
    }).finally(() => { if (session === hooks.generation() && hooks.ready()) acknowledgeFrame(id); });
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
      const drawStart = draw(frame, frame.displayWidth, frame.displayHeight, id);
      recordFrame(String(frame.colorSpace?.transfer) === "pq" && String(frame.colorSpace?.primaries) === "bt2020" ? "HEVC Main10" : "H.264", drawStart, id, false, started, decoded);
    } finally { frame.close(); }
  }

  function presentSocketVideo(frame: VideoFrame, id: number | null | undefined, started: number | undefined, decoded: number) {
    // Preserve the first image, isolated input and geometry changes. If the
    // decoder has a backlog, wait at most one refresh for a newer surface.
    const changed = frame.displayWidth !== canvas.width || frame.displayHeight !== canvas.height;
    const backlog = pendingSurfaceFrame || hooks.backlogged(decoded);
    if (pendingSurfaceFrame) {
      const old = pendingSurfaceFrame;
      if (!document.hidden) hooks.skipped(old.started, old.decoded);
      discardSurface();
    }
    pendingSurfaceFrame = { frame, id, started, decoded };
    if (!backlog || changed || !hooks.canDefer(id)) paintSurface();
    else hooks.refresh();
  }

  return {
    draw, jpeg, receiveDesktopUpdate, discardSurface, paintSurface, presentSocketVideo,
    discardJpeg() { pendingFrame = null; },
    get pending() { return pendingSurfaceFrame !== null; },
  };
}
