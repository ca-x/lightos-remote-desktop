import { pictureScrollDelta } from "./picture-geometry";

interface PointerHooks {
  canvas: HTMLCanvasElement;
  listen<Name extends keyof WindowEventMap>(target: EventTarget, name: Name, handler: (event: WindowEventMap[Name]) => void, config?: AddEventListenerOptions): void;
  ready(): boolean;
  pen?(): boolean;
  unorderedMotion(): boolean;
  paused(): boolean;
  adjustingDisplay(): boolean;
  screenTrackpadEnabled(): boolean;
  handlePointer(event: PointerEvent, action: "down" | "move" | "up" | "cancel"): boolean;
  lostPointer(id: number): void;
  focus(event: PointerEvent): void;
  point(x: number, y: number, rect: DOMRect): {x: number; y: number} | null | undefined;
  rotated(): boolean;
  send(command: Record<string, unknown>): boolean;
  release(): void;
  clearTrackpadMove(): void;
  flushTrackpadMove(): void;
}

// One animation frame may coalesce raw movement. A button or scroll is a
// barrier and must observe the final position even if that refresh is late.
export function createPointerInput(hooks: PointerHooks) {
  const { canvas, listen, send, release, adjustingDisplay, screenTrackpadEnabled, clearTrackpadMove } = hooks;
  const buttons = new Set<number>();
  let moveFrame: number | null = null;
  let lastMotion = -Infinity;
  let pendingMove: Pick<PointerEvent, "clientX" | "clientY"> | null = null;
  const capturedPointers = new Set<number>();
  let stylus: number | null = null;
  let eraser = false;

  function pen(event: PointerEvent, action: "down" | "move" | "up" | "leave") {
    if (event.pointerType !== "pen" || !hooks.pen?.()) return false;
    if (!hooks.ready() || hooks.paused() || (stylus !== null && stylus !== event.pointerId)) return true;
    event.preventDefault();
    const leave = action === "leave";
    if (leave && stylus === null) return true;
    if (action === "down") {
      cancelMove();
      clearTrackpadMove();
      hooks.focus(event);
      canvas.setPointerCapture(event.pointerId);
      capturedPointers.add(event.pointerId);
    }
    if (event.button === 5 || event.buttons & 32) eraser = true;
    else if (action === "down" || action === "move") eraser = false;
    stylus = leave ? null : event.pointerId;
    const point = leave ? null : hooks.point(event.clientX, event.clientY, canvas.getBoundingClientRect());
    const contact = !leave && action !== "up" && !!(event.buttons & 33);
    const [tx,ty] = hooks.rotated() ? [event.tiltY,-event.tiltX] : [event.tiltX,event.tiltY];
    if (point || leave || action === "up") {
      send({type:"pen",sample:{...(point ?? {x:0,y:0}), pressure:contact ? event.pressure : 0,
        tilt_x:Math.round(tx || 0), tilt_y:Math.round(ty || 0), contact, eraser,
        barrel:!!(event.buttons & 2), leave:leave || !point}});
    }
    if (action === "up" || leave) {
      capturedPointers.delete(event.pointerId);
      if (canvas.hasPointerCapture(event.pointerId)) canvas.releasePointerCapture(event.pointerId);
      if (leave) eraser = false;
    }
    return true;
  }

  function cancelMove() {
    if (moveFrame !== null) cancelAnimationFrame(moveFrame);
    moveFrame = null;
    pendingMove = null;
  }

  function releasePen() {
    const id = stylus;
    stylus = null;
    eraser = false;
    if (id === null) return;
    capturedPointers.delete(id);
    if (canvas.hasPointerCapture(id)) canvas.releasePointerCapture(id);
  }

  function reset() {
    cancelMove();
    releasePen();
    lastMotion = -Infinity;
    buttons.clear();
    const pointers = [...capturedPointers];
    capturedPointers.clear();
    for (const pointerId of pointers) {
      if (canvas.hasPointerCapture(pointerId)) canvas.releasePointerCapture(pointerId);
    }
  }

  function button(code: number, pressed: boolean) {
    if (pressed) {
      if (buttons.has(code)) return true;
      if (!send({ type: "button", button: code, pressed: true })) return false;
      buttons.add(code);
      return true;
    }
    return buttons.delete(code) && send({ type: "button", button: code, pressed: false });
  }

  function move(event: Pick<PointerEvent, "clientX" | "clientY">) {
    clearTrackpadMove();
    // Zoom and scroll can shift the canvas without a resize notification.
    // Paint and send the same clamped coordinates from one layout snapshot.
    const rect = canvas.getBoundingClientRect();
    const point = hooks.point(event.clientX, event.clientY, rect);
    if (point) send({ type: "move", ...point });
  }

  function flushMove() {
    const event = pendingMove;
    cancelMove();
    if (event) move(event);
  }

  listen(canvas, "pointerdown", (event) => {
    if (adjustingDisplay()) { event.preventDefault(); return; }
    if (pen(event, "down") || (event.pointerType === "touch" && screenTrackpadEnabled()) || hooks.handlePointer(event, "down")) return;
    if (!hooks.ready() || event.button < 0 || event.button > 2) return;
    event.preventDefault();
    hooks.focus(event);
    canvas.setPointerCapture(event.pointerId);
    capturedPointers.add(event.pointerId);
    pendingMove = event;
    flushMove();
    button(event.button, true);
  });
  listen(canvas, "pointermove", (event) => {
    if (adjustingDisplay()) return;
    if (pen(event, "move") || (event.pointerType === "touch" && screenTrackpadEnabled()) || hooks.handlePointer(event, "move")) return;
    if (!hooks.ready()) return;
    const last = event.getCoalescedEvents?.().at(-1) ?? event;
    pendingMove = { clientX: last.clientX, clientY: last.clientY };
    // A fresh motion burst can start immediately on the unordered RTC
    // channel. Coalesce subsequent positions, and keep the ordered socket
    // at one per paint so that old locations cannot queue ahead of a click.
    const now = performance.now();
    const leading = now - lastMotion >= 50;
    lastMotion = now;
    if (leading && hooks.unorderedMotion()) {
      flushMove();
      return;
    }
    if (moveFrame === null) moveFrame = requestAnimationFrame(flushMove);
  });
  listen(canvas, "pointerup", (event) => {
    if (pen(event, "up") || (event.pointerType === "touch" && screenTrackpadEnabled()) || hooks.handlePointer(event, "up")) return;
    if (buttons.has(event.button) && Number.isFinite(event.clientX) && Number.isFinite(event.clientY)) {
      pendingMove = { clientX: event.clientX, clientY: event.clientY };
    }
    flushMove();
    button(event.button, false);
    if (!buttons.size) {
      capturedPointers.delete(event.pointerId);
      if (canvas.hasPointerCapture(event.pointerId)) canvas.releasePointerCapture(event.pointerId);
    }
  });
  listen(canvas, "pointerleave", (event) => {
    if (stylus === event.pointerId && !capturedPointers.has(event.pointerId)) pen(event, "leave");
  });
  listen(canvas, "pointercancel", (event) => {
    if (pen(event, "leave")) return;
    if (event.pointerType === "touch" && screenTrackpadEnabled()) return;
    if (!hooks.handlePointer(event, "cancel")) release();
  });
  listen(canvas, "lostpointercapture", (event) => {
    if (event.pointerType === "touch") { hooks.lostPointer(event.pointerId); return; }
    if (capturedPointers.has(event.pointerId)) release();
  });
  listen(canvas, "contextmenu", (event) => event.preventDefault());
  listen(canvas, "wheel", (event) => {
    if (!hooks.ready() || event.ctrlKey || event.metaKey) return;
    event.preventDefault();
    if (hooks.paused() || adjustingDisplay()) return;
    // A wheel may overtake the pointer's animation frame. Commit its target
    // before a reliable scroll snapshots the last pointer position.
    if (pendingMove) flushMove();
    hooks.flushTrackpadMove();
    const scale = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? canvas.clientHeight : 1;
    const bounded = (value: number) => Number.isFinite(value) ? Math.max(-1000, Math.min(1000, value * scale)) : 0;
    const delta = pictureScrollDelta(event.deltaX, event.deltaY, hooks.rotated());
    const x = bounded(delta.x), y = bounded(delta.y);
    if (x || y) send({ type: "scroll", x, y });
  }, { passive: false });

  return { move, button, cancelMove, reset, releasePen, held: () => buttons.size > 0 };
}
