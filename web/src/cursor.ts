import { pictureClientPoint, pictureNormalizedPoint, pictureClip } from "./picture-geometry";
import { isDesktopClient } from "./platform";

interface CursorState {
  type: "cursor"; visible: boolean; id: string; x: number; y: number;
  width: number; height: number; display_width: number; display_height: number;
  hotspot_x: number; hotspot_y: number; units_width: number; units_height: number;
  png?: string;
}
type PictureBounds = { left: number; top: number; right: number; bottom: number };

// The local system pointer is separate from the remote cursor image. In the
// tablet viewer, a control or transparent scrollbar can receive a pointer
// event over the picture, so the canvas cannot own this cursor style alone.
export function createLocalPointerVisibility(surface: HTMLElement, canvas: HTMLCanvasElement, toolHandle: HTMLElement,
    clipBounds: () => PictureBounds, active: () => boolean, signal: AbortSignal) {
  let point: { x: number; y: number } | null = null, frame: number | null = null;
  const setHidden = (hidden: boolean) => surface.toggleAttribute("data-hide-local-pointer", hidden);
  function update() {
    frame = null;
    if (!point || !active() || document.hidden) { setHidden(false); return; }
    const {x, y} = point;
    const picture = canvas.getBoundingClientRect(), clip = clipBounds();
    const inside = x >= Math.max(picture.left, clip.left) && x < Math.min(picture.right, clip.right)
      && y >= Math.max(picture.top, clip.top) && y < Math.min(picture.bottom, clip.bottom);
    // Hit-test the real button; a hidden control or its surrounding toolbar
    // box must not reveal the local pointer over the remote picture.
    setHidden(inside && !toolHandle.contains(document.elementFromPoint(x, y)));
  }
  function refresh() {
    if (!point || !active()) { setHidden(false); return; }
    if (frame === null) frame = requestAnimationFrame(update);
  }
  function clear() {
    if (frame !== null) cancelAnimationFrame(frame);
    frame = null;
    point = null;
    setHidden(false);
  }
  function pointer(event: PointerEvent) {
    if (event.pointerType === "touch") return;
    point = { x: event.clientX, y: event.clientY };
    refresh();
  }
  const capture = { capture: true, passive: true, signal };
  document.addEventListener("pointermove", pointer, capture);
  document.addEventListener("pointerover", pointer, capture);
  document.addEventListener("pointerout", event => {
    if (event.pointerType !== "touch" && !event.relatedTarget) clear();
  }, capture);
  document.addEventListener("lostpointercapture", refresh, capture);
  document.addEventListener("scroll", refresh, capture);
  document.addEventListener("fullscreenchange", refresh, { signal });
  document.addEventListener("visibilitychange", () => { if (document.hidden) clear(); }, { signal });
  window.addEventListener("blur", clear, { signal });
  window.addEventListener("resize", refresh, { signal });
  window.visualViewport?.addEventListener("resize", refresh, { signal });
  window.visualViewport?.addEventListener("scroll", refresh, { signal });
  signal.addEventListener("abort", clear, { once: true });
  return { refresh };
}

export function createCursorLayer(canvas: HTMLCanvasElement, overlay: HTMLImageElement, rtt: () => number = () => 0,
    clipBounds?: () => PictureBounds, rotated: () => boolean = () => false, overlayOnly = false) {
  let socket: WebSocket | null = null, generation = 0, imageRevision = 0;
  let reconnect: ReturnType<typeof setTimeout> | null = null;
  let shape: CursorState | null = null, latest: CursorState | null = null;
  let url: string | null = null, inside = false, touch = false, corrected = false, predicting = false;
  let macDesktop = false, alwaysVisible = true;
  let cursorStyle: { requested: string; applied: string } | null = null;
  let cursorCheck: { value: string; supported: boolean } | null = null;
  function supportsCursor(value: string) {
    if (cursorCheck?.value !== value) {
      cursorCheck = { value, supported: !!window.CSS?.supports("cursor", value) };
    }
    return cursorCheck.supported;
  }
  let point: { x: number; y: number } | null = null, localAt = -Infinity;
  let bounds = canvas.getBoundingClientRect();
  const listeners = new AbortController();
  function setCursor(value: string) {
    if (cursorStyle?.requested !== value || cursorStyle.applied !== canvas.style.cursor) {
      canvas.style.setProperty("cursor", value);
      cursorStyle = { requested: value, applied: canvas.style.cursor };
    }
  }
  function position() {
    // Painting and the next relative stroke must use the same position. An old
    // echo must not become authoritative merely because a video frame arrives
    // or the user lifts their finger for longer than one network round trip.
    return point && (touch ? predicting : inside && !corrected) ? point : latest ?? point;
  }
  function render() {
    // Visibility is a viewer preference. Never revive an off-display
    // cursor, or carry a desktop pointer into a lock-screen session.
    const held = macDesktop && alwaysVisible && latest && latest.x >= 0 && latest.x <= 1 && latest.y >= 0 && latest.y <= 1;
    if (!latest || (!latest.visible && !held) || !shape || !url || !bounds.width || !bounds.height) {
      overlay.hidden = true;
      setCursor(latest?.visible === false ? "none" : "default"); return;
    }
    const rotation = rotated();
    const sx = (rotation ? bounds.height : bounds.width) / shape.units_width, sy = (rotation ? bounds.width : bounds.height) / shape.units_height;
    // The Mac I-beam has a very thin stem. When a Retina display is fitted
    // into a small viewport it can disappear between CSS pixels. Enlarge
    // the bitmap and hotspot together, never the pointer coordinates.
    const extent = Math.max(shape.display_width * sx, shape.display_height * sy);
    const scale = macDesktop && extent > 0 && extent < 20 ? 20 / extent : 1;
    const width = shape.display_width * sx * scale, height = shape.display_height * sy * scale;
    const hx = shape.hotspot_x * sx * scale, hy = shape.hotspot_y * sy * scale;
    const density = shape.width / width;
    const cursor = `image-set(url("${url}") ${density.toFixed(5)}x) ${hx.toFixed(2)} ${hy.toFixed(2)}, default`;
    // Browsers can hide a CSS cursor independently when a key is pressed.
    // Keep Mac pointers on the same layer across input and IME transitions.
    const native = !overlayOnly && !macDesktop && !isDesktopClient() && !rotation && !touch && !corrected && width > 0 && height > 0 && width <= 128 && height <= 128
      && shape.width <= 128 && shape.height <= 128 && hx >= 0 && hy >= 0 && hx < width && hy < height
      && Math.abs(density - shape.height / height) < 0.01 && supportsCursor(cursor);
    // Read layout before writing any cursor styles. The clipping callback can
    // measure the viewport, including the visible area above a touch keyboard.
    const clip = native && inside ? undefined : clipBounds?.();
    setCursor(native ? cursor : "none");
    if (native && inside) { if (!overlay.hidden) overlay.hidden = true; return; }
    if (overlay.src !== url) overlay.src = url;
    if (overlay.style.width !== `${width}px`) overlay.style.width = `${width}px`;
    if (overlay.style.height !== `${height}px`) overlay.style.height = `${height}px`;
    const client = pictureClientPoint(bounds, position() ?? latest, rotation);
    const left = client.x + (rotation ? hy-height : -hx), top = client.y - (rotation ? hx : hy);
    const transform = rotation ? `translate3d(${client.x+hy}px, ${top}px, 0) rotate(90deg)` : `translate3d(${left}px, ${top}px, 0)`;
    if (overlay.style.transform !== transform) overlay.style.transform = transform;
    const clipPath = clip ? pictureClip(clip.top-top, left+(rotation ? height : width)-clip.right, top+(rotation ? width : height)-clip.bottom, clip.left-left, rotation) : "";
    if (overlay.style.clipPath !== clipPath) overlay.style.clipPath = clipPath;
    if (overlay.hidden) overlay.hidden = false;
  }
  function layout() { bounds = canvas.getBoundingClientRect(); render(); }
  function move(x: number, y: number, pointerType = "mouse", rect = bounds) {
    bounds = rect;
    if (!bounds.width || !bounds.height || !Number.isFinite(x) || !Number.isFinite(y)) return;
    localAt = performance.now(); touch = pointerType === "touch"; corrected = false; predicting = true;
    inside = x >= bounds.left && y >= bounds.top && x <= bounds.right && y <= bounds.bottom;
    const normalized = pictureNormalizedPoint(bounds, { x, y }, rotated());
    point = { x: Math.max(0, Math.min(1, normalized.x)), y: Math.max(0, Math.min(1, normalized.y)) };
    render();
    return point;
  }
  function valid(value: CursorState) {
    return typeof value.id === "string" && value.id.length <= 32 && typeof value.visible === "boolean"
      && [value.x,value.y,value.display_width,value.display_height,value.hotspot_x,value.hotspot_y,value.units_width,value.units_height].every(Number.isFinite)
      && value.units_width > 0 && value.units_height > 0 && value.units_width <= 100000 && value.units_height <= 100000
      && Math.abs(value.x) <= 100 && Math.abs(value.y) <= 100 && Math.abs(value.hotspot_x) <= 4096 && Math.abs(value.hotspot_y) <= 4096
      && value.display_width >= 0 && value.display_height >= 0 && value.display_width <= 4096 && value.display_height <= 4096
      && Number.isInteger(value.width) && Number.isInteger(value.height) && value.width >= 0 && value.height >= 0 && value.width <= 512 && value.height <= 512;
  }
  async function receive(value: CursorState, session: number) {
    if (session !== generation || !valid(value)) return;
    latest = value;
    if (point) {
      // Coordinates can be rounded by the compositor's absolute input device.
      const acknowledged = Math.abs(value.x-point.x)*value.units_width <= .75
        && Math.abs(value.y-point.y)*value.units_height <= .75;
      const expired = performance.now()-localAt >= Math.max(1000, Math.min(3000, rtt()*3));
      if (acknowledged || !predicting || expired) {
        predicting = false;
        corrected = !acknowledged && (Math.abs((value.x-point.x)*(rotated()?bounds.height:bounds.width)) > 3
          || Math.abs((value.y-point.y)*(rotated()?bounds.width:bounds.height)) > 3);
      }
    }
    if (value.png !== undefined) {
      if (typeof value.png !== "string" || value.png.length > 1500000 || !/^[A-Za-z0-9+/]*={0,2}$/.test(value.png) || !value.width || !value.height) return;
      const revision = ++imageRevision;
      let candidate: string | null = null;
      try {
        const bytes = Uint8Array.from(atob(value.png), character => character.charCodeAt(0));
        if (bytes[0] !== 137 || bytes[1] !== 80 || bytes[2] !== 78 || bytes[3] !== 71) return;
        candidate = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
        const image = new Image(); image.src = candidate;
        await image.decode();
        if (session !== generation || revision !== imageRevision || image.naturalWidth !== value.width || image.naturalHeight !== value.height) return;
        const previous = url;
        url = candidate; candidate = null;
        shape = latest?.id === value.id ? latest : value;
        if (previous) URL.revokeObjectURL(previous);
      } finally { if (candidate) URL.revokeObjectURL(candidate); }
    } else if (shape?.id === value.id) shape = value;
    render();
  }
  function reset() {
    generation++; imageRevision++;
    if (reconnect !== null) clearTimeout(reconnect); reconnect = null;
    if (socket) { socket.onmessage = socket.onclose = socket.onerror = null; socket.close(); socket = null; }
    if (url) URL.revokeObjectURL(url);
    url = null; shape = latest = null; inside = false; touch = false; corrected = predicting = false; point = null;
    cursorCheck = cursorStyle = null; macDesktop = false;
    overlay.style.filter = "";
    overlay.hidden = true; overlay.removeAttribute("src"); setCursor("default");
  }
  function connect(token: string, remoteMac = false) {
    reset();
    macDesktop = remoteMac;
    // Give the I-beam contrast on both light and dark editor backgrounds.
    if (macDesktop) overlay.style.filter = "drop-shadow(0 0 1px white) drop-shadow(0 1px 1px #0009)";
    const session = generation;
    const endpoint = new URL("./cursor", location.href); endpoint.protocol = location.protocol === "https:" ? "wss:" : "ws:"; endpoint.searchParams.set("session", token);
    let retryDelay = 250;
    function open() {
      if (session !== generation) return;
      const current = new WebSocket(endpoint); socket = current;
      current.onmessage = event => {
        if (session !== generation || socket !== current || typeof event.data !== "string" || event.data.length > 1600000) return;
        try {
          const value = JSON.parse(event.data);
          if (value.type === "cursor" && valid(value)) {
            retryDelay = 250;
            void receive(value, session).catch(() => { if (socket === current) current.close(); });
          }
        } catch {}
      };
      current.onerror = () => { if (socket === current) current.close(); };
      current.onclose = () => {
        if (session !== generation || socket !== current) return;
        socket = null; imageRevision++;
        // Retain the independent shape while reconnecting. Cursor loss never
        // enables a video-embedded pointer or reconnects the desktop.
        reconnect = setTimeout(() => { reconnect = null; open(); }, retryDelay);
        retryDelay = Math.min(5000, retryDelay * 2);
      };
    }
    open();
  }
  canvas.addEventListener("pointerenter", event => {
    if (event.pointerType === "touch") layout();
    else move(event.clientX, event.clientY, event.pointerType, canvas.getBoundingClientRect());
  }, { signal: listeners.signal });
  canvas.addEventListener("pointerleave", () => { inside = false; render(); }, { signal: listeners.signal });
  window.addEventListener("resize", layout, { signal: listeners.signal });
  window.visualViewport?.addEventListener("resize", layout, { signal: listeners.signal });
  window.visualViewport?.addEventListener("scroll", layout, { signal: listeners.signal });
  const observer = window.ResizeObserver ? new window.ResizeObserver(layout) : null; observer?.observe(canvas);
  return {
    connect, reset, layout, move,
    setAlwaysVisible(value: boolean) {
      if (value === alwaysVisible) return;
      alwaysVisible = value;
      render();
    },
    position: () => {
      const current = position();
      return { x: Math.max(0, Math.min(1, current?.x ?? .5)), y: Math.max(0, Math.min(1, current?.y ?? .5)) };
    },
    moveNormalized: (x: number, y: number) => { const client = pictureClientPoint(bounds, { x, y }, rotated()); move(client.x, client.y, "touch"); },
    present: (_value: boolean) => { if (!touch) inside = canvas.matches?.(":hover") ?? inside; render(); },
    dispose: () => { reset(); listeners.abort(); observer?.disconnect(); },
  };
}
