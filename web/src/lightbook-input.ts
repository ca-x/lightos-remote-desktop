import { createTouchPair, picturePinch, type TouchPairSample } from "./touch-pair";
import type { TouchPreferences } from "./preferences";
import type { TouchFeedback } from "./platform";
import { isMobilePlatform } from "./platform";

export function supportsLightBook() {
  if ((navigator.maxTouchPoints ?? 0) < 1) return false;
  return isMobilePlatform();
}

type Point = { x: number; y: number };
interface TrackpadOptions {
  active: () => boolean;
  ready: () => boolean;
  touchOnly?: boolean;
  accepts?: (target: EventTarget | null) => boolean;
  needsHardwareFocus?: () => boolean;
  rotated?: () => boolean;
  buttonHeld?: () => boolean;
  actionStarted?: () => void;
  actionEnded?: () => void;
  button: (button: number, pressed: boolean) => boolean;
  move: (point: Point) => void;
  position: () => Point;
  dimensions: () => { width: number; height: number };
  scroll: (x: number, y: number) => void;
  zoom?: (steps: number) => void;
  picture?: { active: () => boolean; gesture: (from: Point, to: Point, ratio: number) => void };
  clickFeedback?: (kind: TouchFeedback) => void;
  preferences?: () => TouchPreferences;
  modified?: () => boolean;
  momentum?: ReturnType<typeof createMomentum>;
  engage?: () => void;
}
interface Options extends TrackpadOptions {
  root: HTMLElement;
  key: (code: string, pressed: boolean) => boolean;
  release?: () => void;
}
const zoomStep = Math.log(1.12);
const isModifier = (code: string) => code === "Fn" || /^(Control|Alt|Meta|Shift)(Left|Right)$/.test(code);

// Fn is local to the compact keyboard. The host receives the resulting key.
const fnKeys: Readonly<Record<string, string>> = {
  ArrowLeft: "Home", ArrowRight: "End", ArrowUp: "PageUp", ArrowDown: "PageDown",
  Backspace: "Delete", AltLeft: "AltRight",
  F10: "AudioVolumeMute", F11: "AudioVolumeDown", F12: "AudioVolumeUp",
};

export function createLightBookInput(options: Options) {
  const keyboard = options.root.querySelector?.<HTMLElement>("#lightbook-keys");
  const pad = options.root.querySelector?.<HTMLElement>("#lightbook-trackpad");
  if (!keyboard || !pad) return null;
  const lifecycle = new AbortController();
  // Keep the delegated listener stable while inactive keyboard rows are unmounted.
  const keyButtons = () => keyboard.querySelectorAll<HTMLButtonElement>("button");
  const keyTouches = new Map<number, { button: HTMLButtonElement; code: string; modifier: boolean; used: boolean; latched: boolean }>();
  // Keep the actual key-down mapping when Fn is released before its partner.
  const down = new Map<string, string>(), latched = new Set<string>();
  let caps = false;
  const live = () => options.active() && options.ready();
  const listen = (target: EventTarget, name: string, callback: (event: any) => void) => target.addEventListener(name, callback, {signal:lifecycle.signal,passive:false});
  const trackpad = createTrackpadInput(pad, {
    ...options,
    actionStarted() { usedModifiers(); options.actionStarted?.(); },
    actionEnded: consumeLatches,
  }, options.root.querySelector?.<HTMLElement>("#trackpad-buttons"));
  const held = (code:string) => [...keyTouches.values()].some(key=>key.code===code);
  function visual() {
    for (const button of keyButtons()) {
      const code = button.dataset.lightbookKey;
      const pressed = code === "CapsLock" ? caps : !!code && down.has(code);
      button.classList.toggle("is-pressed", pressed);
      if (button.hasAttribute("aria-pressed")) button.setAttribute("aria-pressed",String(pressed));
    }
  }
  function press(code: string) {
    if (down.has(code)) return;
    const output = down.has("Fn") ? fnKeys[code] ?? code : code;
    if (output === "Fn" || [...down.values()].includes(output) || options.key(output, true)) {
      down.set(code, output);
      if (code === "CapsLock") caps = !caps;
    }
  }
  function releaseKey(code: string) {
    const output = down.get(code);
    if (!output || held(code) || latched.has(code)) return;
    down.delete(code);
    if (output !== "Fn" && ![...down.values()].includes(output)) options.key(output, false);
  }
  function usedModifiers() { for(const key of keyTouches.values()) if(key.modifier) key.used=true; }
  function consumeLatches() {
    if ([...keyTouches.values()].some(key=>!key.modifier)) return;
    options.actionEnded?.();
    const old=[...latched]; latched.clear();
    for(const code of old) releaseKey(code);
    visual();
  }
  function finishKey(id:number) {
    const key=keyTouches.get(id); if(!key)return;
    keyTouches.delete(id);
    if(key.modifier) {
      if(!key.used && !key.latched)latched.add(key.code);
      else if(!key.used)latched.delete(key.code);
      releaseKey(key.code);
    } else { releaseKey(key.code);consumeLatches(); }
    if(key.button.hasPointerCapture?.(id))key.button.releasePointerCapture(id);
    visual();
  }
  // Touch targeting can round a fractional gutter to the wrong key. Only
  // resolve an ambiguous hit once, before capture, never while dragging.
  function closestKey(hit: HTMLButtonElement, x: number, y: number) {
    const distance = (key: HTMLButtonElement) => {
      const r = key.getBoundingClientRect();
      return Math.hypot(Math.max(r.left - x, 0, x - r.right), Math.max(r.top - y, 0, y - r.bottom));
    };
    let best = distance(hit);
    if (!best) return hit;
    for (const key of keyButtons()) {
      const d = distance(key);
      if (d < best) { hit = key; best = d; }
    }
    return hit;
  }
  listen(keyboard,"pointerdown",(event:PointerEvent)=>{
    const hit=(event.target as HTMLElement).closest<HTMLButtonElement>("[data-lightbook-key]");
    if(!hit)return;event.preventDefault();event.stopPropagation();
    if(!live()||hit.disabled||event.button!==0||keyTouches.has(event.pointerId))return;
    const button=event.pointerType === "touch" ? closestKey(hit, event.clientX, event.clientY) : hit;
    if(button.disabled)return;
    options.engage?.();
    const code=button.dataset.lightbookKey!;
    const modifier=isModifier(code);
    if(!modifier){usedModifiers();options.actionStarted?.();}
    keyTouches.set(event.pointerId,{button,code,modifier,used:false,latched:latched.has(code)});
    press(code);
    button.setPointerCapture?.(event.pointerId);visual();
  });
  listen(keyboard,"pointerup",(event:PointerEvent)=>{event.preventDefault();event.stopPropagation();finishKey(event.pointerId);});
  listen(keyboard,"pointercancel",()=>cancel());
  listen(keyboard,"lostpointercapture",(event:PointerEvent)=>{if(keyTouches.has(event.pointerId))cancel();});
  listen(keyboard,"click",(event:MouseEvent)=>{
    event.preventDefault();event.stopPropagation();
    if(event.detail || !live())return;
    const button=(event.target as HTMLElement).closest<HTMLButtonElement>("[data-lightbook-key]");
    if(!button||button.disabled)return;
    const code=button.dataset.lightbookKey!;
    if(isModifier(code)){if(latched.delete(code))releaseKey(code);else{latched.add(code);press(code);}}
    else{usedModifiers();options.actionStarted?.();press(code);releaseKey(code);consumeLatches();}
    visual();
  });
  function reset(){
    trackpad.reset();
    if(!keyTouches.size&&!down.size&&!latched.size&&!caps)return;
    const oldKeys=[...keyTouches];
    keyTouches.clear();down.clear();latched.clear();caps=false;
    for(const[id,key]of oldKeys)if(key.button.hasPointerCapture?.(id))key.button.releasePointerCapture(id);
    visual();
  }
  function cancel() {
    const codes = new Set(down.values()), locked = caps;
    trackpad.cancel();
    reset();
    for (const code of codes) if (code !== "Fn") options.key(code, false);
    if (locked) options.release?.();
  }
  listen(window,"blur",cancel);
  listen(document,"visibilitychange",()=>{if(document.hidden)cancel();});
  return {reset,cancel,usedModifiers,consumeLatches,touching:trackpad.touching,dispose(){cancel();trackpad.dispose();lifecycle.abort();}};
}

// Both touch surfaces control the same remote pointer. A new contact on
// either surface must brake the previous fling before recognizing a tap.
export function createMomentum() {
  let frame: number | null = null;
  let current: Point | null = null;
  function stop() {
    const residual = current;
    if (frame !== null) cancelAnimationFrame(frame);
    frame = null;
    current = null;
    return residual;
  }
  function coast(velocity: Point, live: () => boolean, scroll: TrackpadOptions["scroll"]) {
    stop();
    const speed = Math.hypot(velocity.x, velocity.y);
    if (speed < .16) return;
    let last = performance.now(), gain = Math.min(1, 3.2 / speed);
    const decay = 190;
    current = { x: velocity.x * gain, y: velocity.y * gain };
    function tick() {
      current = null;
      frame = null;
      const now = performance.now(), elapsed = now - last;
      if (!live() || elapsed > 100) return;
      last = now;
      const next = gain * Math.exp(-elapsed / decay);
      const distance = (gain - next) * decay;
      if (distance > 0) scroll(velocity.x * distance, velocity.y * distance);
      gain = next;
      if (speed * gain > .035 && live()) {
        current = { x: velocity.x * gain, y: velocity.y * gain };
        frame = requestAnimationFrame(tick);
      }
    }
    frame = requestAnimationFrame(tick);
  }
  return { stop, coast };
}

// Each key owns its pointer. A second finger on the pad can lift and land
// repeatedly during a drag without releasing the remote mouse button.
function bindTrackpadButtons(row: HTMLElement, options: TrackpadOptions, signal: AbortSignal,
  prepare: () => void, feedback: (kind: TouchFeedback) => void) {
  type Press = { key: HTMLButtonElement; id: number; button: number; x: number; y: number; began: number; scrolled: boolean; ticks: number };
  let press: Press | null = null;
  const enabled = () => !row.hidden && options.active() && options.ready();
  function reset() {
    if (!press) return;
    const { key, id } = press;
    press = null;
    key.classList.remove("is-pressed");
    key.style.removeProperty("--wheel-offset");
    if (key.hasPointerCapture?.(id)) key.releasePointerCapture(id);
  }
  function finish(cancelled: boolean) {
    if (!press) return;
    const { button, began, scrolled } = press;
    reset();
    if (button !== 1) {
      options.button(button, false);
      if (!cancelled && performance.now() - began >= 200) feedback("release");
    } else if (!cancelled && !scrolled && enabled() && options.button(1, true)) {
      options.button(1, false);
      feedback("tap");
    }
    options.actionEnded?.();
  }
  function start(key: HTMLButtonElement, event?: PointerEvent) {
    if (press || key.disabled || !enabled() || options.buttonHeld?.()) return false;
    prepare();
    options.engage?.();
    options.actionStarted?.();
    const button = Number(key.dataset.mouseButton);
    if (button !== 1 && !options.button(button, true)) {
      options.actionEnded?.();
      return false;
    }
    press = { key, id: event?.pointerId ?? -1, button, x: event?.clientX ?? 0, y: event?.clientY ?? 0,
      began: performance.now(), scrolled: false, ticks: 0 };
    key.classList.add("is-pressed");
    if (button !== 1) feedback(button === 2 ? "secondary" : "tap");
    return true;
  }
  function roll(event: PointerEvent) {
    if (!press || press.button !== 1 || !enabled()) return;
    const dy = event.clientY - press.y;
    if (!press.scrolled && Math.hypot(event.clientX - press.x, dy) < 5) return;
    press.scrolled = true;
    // A wheel turns in the physical direction of the swipe. Each notch is
    // one browser wheel tick, regardless of pointer event frequency.
    const turns = dy * (options.preferences?.().scroll ?? 1) / 18;
    press.key.style.setProperty("--wheel-offset", (dy % 5) + "px");
    const delta = turns - press.ticks;
    // Leave enough travel when reversing to prevent jitter around a notch.
    if (Math.abs(delta) < 0.65) return;
    const steps = Math.round(delta);
    press.ticks += steps;
    options.scroll(0, steps * 100);
    feedback("selection");
  }

  for (const name of ["touchstart", "touchmove", "contextmenu", "selectstart"]) {
    row.addEventListener(name, event => event.preventDefault(), { signal, passive: false });
  }
  for (const key of row.querySelectorAll<HTMLButtonElement>("[data-mouse-button]")) {
    key.addEventListener("pointerdown", event => {
      if (event.button !== 0) return;
      event.preventDefault();
      event.stopPropagation();
      if (start(key, event)) key.setPointerCapture(event.pointerId);
    }, { signal });
    key.addEventListener("pointermove", event => {
      if (event.pointerId === press?.id) roll(event);
    }, { signal });
    key.addEventListener("pointerup", event => {
      if (event.pointerId !== press?.id) return;
      roll(event);
      finish(false);
    }, { signal });
    for (const name of ["pointercancel", "lostpointercapture"] as const) {
      key.addEventListener(name, event => {
        if (event.pointerId === press?.id) finish(true);
      }, { signal });
    }
    key.addEventListener("click", event => {
      // Keyboard and assistive technology activation has no pointer sequence.
      if (event.detail === 0 && start(key)) finish(false);
    }, { signal });
  }
  return { reset, cancel: () => finish(true), touching: () => !!press };
}

export function createTrackpadInput(pad: HTMLElement, options: TrackpadOptions, buttonRow?: HTMLElement | null) {
  const lifecycle = new AbortController();
  const contacts = new Map<number, Point & { start: Point }>();
  let position = {x:.5,y:.5}, last: TouchPairSample | null = null;
  let origin: TouchPairSample | null = null;
  let zoomRemainder = 0;
  const momentum = options.momentum ?? createMomentum();
  let velocity = {x:0,y:0}, sampleTime = 0, pointerTime = 0, pointerSpeed = 0;
  let braked = false, secondTap = false;
  let residual: Point | null = null;
  const feedback = (kind: TouchFeedback) => {
    if (options.preferences?.().haptics !== false) options.clickFeedback?.(kind);
  };
  let gesture: "single" | "pending" | "scroll" | "pan" | "pinch" | "ignore" = "single";
  let pairFrame: number | null = null;
  let moved = false, dragging = false, began = 0, lastTap = -Infinity;
  let hold: ReturnType<typeof setTimeout> | null = null;
  const live = () => options.active() && options.ready();
  const listen = (target: EventTarget, name: string, callback: (event: any) => void) => target.addEventListener(name, event => {
    if (!options.accepts || options.accepts(event.target)) callback(event);
  }, { signal: lifecycle.signal, passive: false });
  // iOS can still show its native loupe on tap-and-hold despite user-select:none
  // and cancelled pointerdown. Claim the trackpad touch stream itself, without
  // suppressing the header buttons' clicks or the real text input's gestures.
  for (const name of ["touchstart", "touchmove", "selectstart"]) {
    listen(pad, name, (event: Event) => {
      if (!options.active() || !event.cancelable) return;
      // Cancelling the first touchstart also suppresses the trusted click
      // that allows iPadOS to activate hardware keyboard input.
      if (name === "touchstart" && options.needsHardwareFocus?.() && (event as TouchEvent).touches.length === 1) return;
      event.preventDefault();
    });
  }
  const cancelHold=()=>{if(hold!==null)clearTimeout(hold);hold=null;};
  const mouse = buttonRow && bindTrackpadButtons(buttonRow, options, lifecycle.signal, () => {
    momentum.stop();
    cancelHold();
    lastTap = -Infinity;
    secondTap = false;
    if (contacts.size) moved = true;
  }, feedback);
  const centroid = (): TouchPairSample | null => {
    const [a, b] = [...contacts.values()];
    return b ? { x: (a.x+b.x)/2, y: (a.y+b.y)/2, distance: Math.hypot(a.x-b.x, a.y-b.y), angle: Math.atan2(b.y-a.y,b.x-a.x) } : null;
  };
  const visual = () => pad.classList.toggle("is-dragging", dragging);
  function pressButton(button: number) {
    options.actionStarted?.();
    return options.button(button, true);
  }
  function tapButton(button: number) {
    if (braked || options.buttonHeld?.() || options.preferences?.().tap === false) return;
    if (pressButton(button)) {
      options.button(button, false);
      feedback(button === 2 ? "secondary" : "tap");
    }
  }
  function startDrag() {
    if (braked || dragging || options.buttonHeld?.() || !pressButton(0)) return;
    dragging = true;
    feedback("grab");
    visual();
  }
  function stopDrag() {
    if (dragging) {
      dragging = false;
      options.button(0,false);
      feedback("release");
      moved = true;
      options.actionEnded?.();
    }
    visual();
  }
  function scrollBy(x: number, y: number) {
    const settings = options.preferences?.();
    const gain = (settings?.scroll ?? 1) * (settings?.natural === false ? -1 : 1);
    if (Math.abs(x) < Math.abs(y) * .23) x = 0;
    if (Math.abs(y) < Math.abs(x) * .23) y = 0;
    if (!x && !y) return;
    x *= gain; y *= gain;
    const now = performance.now(), elapsed = Math.max(8, now - sampleTime);
    sampleTime = now;
    const weight = elapsed > 75 || velocity.x*x + velocity.y*y <= 0 ? 1 : 1 - Math.exp(-elapsed / 22);
    velocity.x += (x / elapsed - velocity.x) * weight;
    velocity.y += (y / elapsed - velocity.y) * weight;
    options.scroll(x, y);
  }
  function movePointer(dx:number,dy:number){
    const size=options.dimensions();if(size.width<=0||size.height<=0)return;
    const now = performance.now(), elapsed = now - pointerTime;
    pointerTime = now;
    // Smooth arrival-time jitter during long sweeps. Slow down immediately
    // when the finger settles for a precise click or drag.
    const measured = Math.hypot(dx, dy) / Math.max(5, elapsed);
    const speed = pointerSpeed = !pointerSpeed || elapsed>75 || measured < pointerSpeed
      ? measured : pointerSpeed+(measured-pointerSpeed)*(1-Math.exp(-elapsed/14));
    const gain = (options.preferences?.().pointer ?? 1) *
      (elapsed <= 0 || elapsed > 100 ? 1 : .65 + 1.65 * speed * speed / (speed * speed + 1.2));
    dx *= gain; dy *= gain;
    const rotated = options.rotated?.();
    const x = rotated ? dy / size.height : dx / size.width;
    const y = rotated ? -dx / size.width : dy / size.height;
    const next = { x: Math.max(0, Math.min(1, position.x + x)), y: Math.max(0, Math.min(1, position.y + y)) };
    if (next.x === position.x && next.y === position.y) return;
    position = next;
    options.move(position);
  }
  function applyPair(next: TouchPairSample) {
    if (!live() || gesture === "ignore" || !last || !origin) return;
    let from = gesture === "pending" ? origin : last;
    const separation = Math.abs(next.distance - origin.distance);
    // A tentative pinch should never turn into a secondary click on lift.
    if (separation > 5) moved = true;
    const distanceChanged = options.picture ? picturePinch(origin, next, gesture === "scroll")
      : separation > Math.max(8, origin.distance * .06);
    if (gesture !== "pinch" && distanceChanged && (gesture !== "scroll" || options.picture)) {
      if (gesture === "scroll") options.actionEnded?.();
      from = { ...from, distance: origin.distance };
      gesture = "pinch";
    }
    if (gesture === "pending") {
      const travel = Math.hypot(next.x - origin.x, next.y - origin.y);
      // Ignore a little initial drift while the fingers start separating.
      // It still disqualifies a two-finger tap, even if both lift immediately.
      if (travel > 4) {
        moved = true;
        if (options.picture?.active()) gesture = "pan";
        else if (!options.picture || travel > 8) gesture = "scroll";
      }
    }
    if (gesture === "pinch" && from.distance > 0 && next.distance > 0) {
      moved = true;
      const ratio = next.distance / from.distance;
      if (options.picture) {
        const enlarged = options.picture.active();
        options.picture.gesture(from, next, ratio);
        if (enlarged && !options.picture.active()) feedback("selection");
      } else {
        zoomRemainder += Math.log(ratio);
        const steps = Math.trunc(zoomRemainder / zoomStep);
        if (steps) {
          zoomRemainder -= steps * zoomStep;
          options.actionStarted?.();
          options.zoom?.(Math.max(-6, Math.min(6, steps)));
        }
      }
    } else if (gesture === "pan") {
      moved = true;
      options.picture?.gesture(from, next, 1);
    } else if (gesture === "scroll") {
      moved = true;
      options.actionStarted?.();
      scrollBy(from.x - next.x, from.y - next.y);
    } else if (next.angle !== undefined && origin.angle !== undefined) {
      // Rotation moves the fingers even if the centroid and distance stay put.
      if (Math.abs(Math.sin((next.angle - origin.angle) / 2)) * origin.distance > 4) moved = true;
    }
    last = next;
  }

  function beginPair(sample: TouchPairSample | null) {
    gesture = sample ? "pending" : "ignore";
    last = origin = sample;
    zoomRemainder = 0;
    velocity = {x:0,y:0};
    sampleTime = performance.now();
    if (!sample) moved = true;
  }
  function flushPair() {
    if(pairFrame!==null)cancelAnimationFrame(pairFrame);
    pairFrame=null;
    const sample=contacts.size===2?centroid():null;
    if(sample)applyPair(sample);
  }
  function finishPair() {
    if (gesture === "scroll" && sampleTime - began >= 16 && !options.modified?.() && performance.now() - sampleTime < 65 &&
        options.preferences?.().inertia !== false) {
      // Carry part of an interrupted fling into a quick, aligned second
      // flick. A reversal or a deliberate slow adjustment starts fresh.
      if (residual && performance.now()-began < 240 && Math.hypot(velocity.x,velocity.y) > .3 &&
          residual.x * velocity.x + residual.y * velocity.y > 0) {
        if (residual.x * velocity.x > 0) velocity.x += residual.x * .45;
        if (residual.y * velocity.y > 0) velocity.y += residual.y * .45;
      }
      momentum.coast(velocity, live, options.scroll);
    }
    if (gesture === "pending" && !moved && performance.now()-began < 350) tapButton(2);
    if (gesture !== "pan" && (gesture !== "pinch" || !options.picture)) options.actionEnded?.();
    gesture="single";last=origin=null;moved=false;
  }
  const nativePair=createTouchPair(pad,{
    enabled:live, accepts:options.accepts,
    start(sample,first){
      cancelHold();stopDrag();lastTap=-Infinity;
      if(pairFrame!==null)cancelAnimationFrame(pairFrame);pairFrame=null;
      if(first&&!contacts.size){began=performance.now();moved=false;}
      beginPair(sample);
    },
    move:applyPair,
    end(cancelled){
      if(cancelled){cancel();return;}
      finishPair();
      const ids=[...contacts.keys()];contacts.clear();
      for(const id of ids)if(pad.hasPointerCapture?.(id))pad.releasePointerCapture(id);
      visual();
    },
  });
  listen(pad,"pointerdown",(event:PointerEvent)=>{
    if (!options.active() || (options.touchOnly && event.pointerType !== "touch")) return;
    event.preventDefault();event.stopPropagation();if(!live()||event.button!==0)return;
    options.engage?.();
    contacts.set(event.pointerId,{x:event.clientX,y:event.clientY,start:{x:event.clientX,y:event.clientY}});
    pad.setPointerCapture?.(event.pointerId);
    if(nativePair.active())return;
    if(contacts.size===1){
      residual = momentum.stop();
      braked = residual !== null;
      pointerSpeed=0;
      pointerTime = began = performance.now();
      moved=!!options.buttonHeld?.(); gesture="single"; position=options.position();
      secondTap = !moved && !braked && began - lastTap < 300;
      lastTap = -Infinity;
      if (!moved && !braked) hold = setTimeout(() => {
        hold = null;
        if (live() && contacts.size === 1 && !moved) startDrag();
      }, 350);
    } else {
      cancelHold();stopDrag();lastTap=-Infinity;
      beginPair(contacts.size === 2 ? centroid() : null);
    }
    visual();
  });
  listen(pad,"pointermove",(event:PointerEvent)=>{
    const point=contacts.get(event.pointerId);if(!point||!live())return;
    event.preventDefault();event.stopPropagation();
    const dx=event.clientX-point.x,dy=event.clientY-point.y;point.x=event.clientX;point.y=event.clientY;
    if(nativePair.active())return;
    if(gesture==="single"){
      if (!moved) {
        const x = point.x-point.start.x, y = point.y-point.start.y;
        if (Math.hypot(x,y) <= 3) return;
        moved = true;
        cancelHold();
        if (secondTap) startDrag();
        movePointer(x,y);
      } else movePointer(dx,dy);
    } else if(contacts.size===2 && gesture!=="ignore" && last && origin){
      if(pairFrame===null)pairFrame=requestAnimationFrame(flushPair);
    }
  });
  listen(pad,"pointerup",(event:PointerEvent)=>{
    if(!contacts.has(event.pointerId))return;
    event.preventDefault();event.stopPropagation();cancelHold();
    if(nativePair.active()){
      contacts.delete(event.pointerId);
      if(pad.hasPointerCapture?.(event.pointerId))pad.releasePointerCapture(event.pointerId);
      return;
    }
    if(pairFrame!==null)flushPair();
    contacts.delete(event.pointerId);
    if(gesture==="single"){
      if(dragging){stopDrag();lastTap=-Infinity;}
      else if (!moved && performance.now()-began < 350) {
        tapButton(0);
        if (!braked && options.preferences?.().tap !== false) lastTap = performance.now();
        options.actionEnded?.();
      }
    } else if(!contacts.size){
      finishPair();
    }
    if(pad.hasPointerCapture?.(event.pointerId))pad.releasePointerCapture(event.pointerId);
    if(!contacts.size){gesture="single";last=origin=null;moved=false;}
  });
  listen(pad,"contextmenu",(event:Event)=>{if(options.active())event.preventDefault();});
  listen(pad,"pointercancel",(event:PointerEvent)=>{
    if (!contacts.has(event.pointerId)) return;
    if(nativePair.active())contacts.delete(event.pointerId);else cancel();
  });
  listen(pad,"lostpointercapture",(event:PointerEvent)=>{if(nativePair.active())contacts.delete(event.pointerId);else if(contacts.has(event.pointerId))cancel();});
  listen(pad,"wheel",(event:WheelEvent)=>{if(options.touchOnly||!live())return;event.preventDefault();momentum.stop();if(!event.ctrlKey&&!event.metaKey)options.scroll(event.deltaX,event.deltaY);});
  function reset(){
    mouse?.reset();
    nativePair.reset();
    momentum.stop();
    residual = null;
    braked = secondTap = false;
    if(pairFrame!==null)cancelAnimationFrame(pairFrame);pairFrame=null;
    cancelHold();
    const ids=[...contacts.keys()];contacts.clear();
    dragging=false;gesture="single";last=origin=null;lastTap=-Infinity;
    for(const id of ids)if(pad.hasPointerCapture?.(id))pad.releasePointerCapture(id);
    visual();
  }
  function cancel() {
    mouse?.cancel();
    const button = dragging;
    const remoteGesture = gesture === "scroll" || (gesture === "pinch" && !options.picture);
    reset();
    if (button) options.button(0, false);
    if (button || remoteGesture) options.actionEnded?.();
  }
  listen(window,"blur",cancel);
  listen(document,"visibilitychange",()=>{if(document.hidden)cancel();});
  return {reset,cancel,touching:()=>contacts.size>0||nativePair.active()||!!mouse?.touching(),dispose(){cancel();nativePair.dispose();lifecycle.abort();}};
}
