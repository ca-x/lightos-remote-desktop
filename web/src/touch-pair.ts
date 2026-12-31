export interface TouchPairSample { x: number; y: number; distance: number; angle?: number }

// Long landscape spans need a bounded threshold. Allow a deliberate pinch
// to take over an initial parallel drift, but tolerate jitter during a scroll.
export function picturePinch(origin: TouchPairSample, next: TouchPairSample, scrolling: boolean) {
  const threshold = Math.min(10, Math.max(5, origin.distance * .025));
  const travel = Math.hypot(next.x - origin.x, next.y - origin.y);
  return Math.abs(next.distance - origin.distance) > (scrolling ? Math.max(threshold * 1.5, travel * .4) : threshold);
}

/** Atomic two-finger samples, including when a browser cancels Pointer Events
 * after handing a multi-touch gesture to its native recognizer. */
export function createTouchPair(target: HTMLElement, options: {
  enabled: () => boolean;
  accepts?: (target: EventTarget | null) => boolean;
  start: (sample: TouchPairSample | null, first: boolean) => void;
  move: (sample: TouchPairSample) => void;
  end: (cancelled: boolean) => void;
}) {
  const lifecycle = new AbortController();
  let active = false, count = 0;
  let frame: number | null = null, pending: TouchPairSample | null = null;
  // targetTouches splits a pinch when one finger lands on the picture and
  // the other on a margin. Never include contacts on a control or the dock.
  const { accepts } = options;
  const touches = (event: TouchEvent) => {
    if (!accepts || event.targetTouches.length === event.touches.length) return event.targetTouches;
    return Array.from(event.touches).filter(touch => accepts(touch.target));
  };
  const sample = (touches: ArrayLike<Touch>): TouchPairSample | null => {
    if (touches.length !== 2) return null;
    const a = touches[0], b = touches[1];
    return { x: (a.clientX+b.clientX)/2, y: (a.clientY+b.clientY)/2, distance: Math.hypot(a.clientX-b.clientX, a.clientY-b.clientY), angle: Math.atan2(b.clientY-a.clientY, b.clientX-a.clientX) };
  };
  function flush() {
    if (frame !== null) cancelAnimationFrame(frame);
    frame = null;
    const value = pending; pending = null;
    if (value && active && options.enabled()) options.move(value);
  }
  function reset() {
    if (frame !== null) cancelAnimationFrame(frame);
    frame = null; pending = null; active = false; count = 0;
  }
  function finish(cancelled: boolean) {
    if (!active) return;
    if (!cancelled) flush();
    reset(); options.end(cancelled);
  }
  const listen = (name: string, handler: (event: TouchEvent) => void) => target.addEventListener(name, event => {
    if (!accepts || accepts(event.target)) handler(event as TouchEvent);
  }, { signal: lifecycle.signal, passive: false });
  listen("touchstart", event => {
    if (!options.enabled()) { finish(true); return; }
    const current = touches(event);
    if (current.length < 2 && !active) return;
    event.preventDefault(); flush();
    const first = !active; active = true; count = current.length;
    options.start(sample(current), first);
  });
  listen("touchmove", event => {
    if (!active) return;
    event.preventDefault();
    if (!options.enabled()) { finish(true); return; }
    const value = sample(touches(event));
    if (value && count === 2) {
      pending = value;
      if (frame === null) frame = requestAnimationFrame(flush);
    }
  });
  listen("touchend", event => {
    if (!active) return;
    event.preventDefault(); flush();
    const current = touches(event);
    const previous = count; count = current.length;
    if (!count) finish(false);
    else if (count === 2 && previous !== 2) options.start(sample(current), false);
  });
  listen("touchcancel", () => finish(true));
  return { active: () => active, reset, dispose() { reset(); lifecycle.abort(); } };
}
