import { pictureScrollDelta } from "./picture-geometry";
import { createTouchPair, picturePinch, type TouchPairSample } from "./touch-pair";
import { captureResolution, LEGACY_SCALES } from "./resolution";
import { isIPadPlatform, isMobilePlatform } from "./platform";

export interface MobileShortcut {
  label: string;
  key?: string;
  modifiers?: string[];
  modifier?: boolean;
  text?: string;
  action?: "menu";
}

export const MOBILE_ROWS: readonly (readonly MobileShortcut[])[] = [
  [
    { label: "Esc", key: "Escape" },
    { label: "Ctrl", key: "ControlLeft", modifier: true },
    { label: "Alt", key: "AltLeft", modifier: true },
    { label: "Shift", key: "ShiftLeft", modifier: true },
    { label: "Super", key: "MetaLeft", modifier: true },
    { label: "Tab", key: "Tab" },
    { label: "←", key: "ArrowLeft" }, { label: "↑", key: "ArrowUp" },
    { label: "↓", key: "ArrowDown" }, { label: "→", key: "ArrowRight" },
    { label: "Enter", key: "Enter" },
  ],
  [
    { label: "Ctrl+C", key: "KeyC", modifiers: ["ControlLeft"] },
    { label: "Ctrl+V", key: "KeyV", modifiers: ["ControlLeft"] },
    { label: "Ctrl+A", key: "KeyA", modifiers: ["ControlLeft"] },
    { label: "Home", key: "Home" }, { label: "End", key: "End" },
    { label: "PgUp", key: "PageUp" }, { label: "PgDn", key: "PageDown" },
    { label: "⌫", key: "Backspace" }, { label: "Del", key: "Delete" },
    { label: "/", text: "/" }, { label: "-", text: "-" },
    { label: "~", text: "~" }, { label: "$", text: "$" },
  ],
];

// More capture pixels must be paired with compositor scale: increasing only
// the resolution makes desktop text smaller instead of making it sharper.
export function mobileResolution(cssWidth: number, cssHeight: number, pixelRatio: number) {
  return captureResolution(cssWidth, cssHeight, pixelRatio, LEGACY_SCALES);
}

interface MobileOptions {
  canvas: HTMLCanvasElement;
  viewport: HTMLElement;
  input: HTMLTextAreaElement;
  tabletInput?: HTMLTextAreaElement | null;
  bar: HTMLElement;
  toggle: HTMLButtonElement;
  fullscreenExit?: HTMLButtonElement;
  fullscreenRotate?: HTMLButtonElement;
  rotateScreen?: () => void;
  toggleFullscreen?: () => void;
  toggleAudio?: () => void;
  audioAvailable?: () => boolean;
  rotated?: () => boolean;
  landscape?: () => boolean;
  localHardwareInput?: () => boolean;
  directTouch?: () => boolean;
  exitFullscreen?: () => void;
  ready: () => boolean;
  lightBook?: () => boolean;
  send: (command: Record<string, unknown>) => boolean;
  chord: (codes: string[]) => void;
  modifier?: (code: string, pressed: boolean) => boolean;
  text: (text: string) => void;
  move: (point: { clientX: number; clientY: number }) => void;
  tools: (open: boolean) => void;
  isToolsOpen: () => boolean;
  layout: () => void;
  translate: (text: string) => string;
  zoom?: {
    active: () => boolean;
    gesture: (from: { x: number; y: number }, to: { x: number; y: number }, ratio: number) => void;
  };
  hardwareKey?: (event: KeyboardEvent) => boolean;
  composition?: () => void;
  paste?: (event: ClipboardEvent) => void;
}

const SENTINEL = "\u200b";
const MODIFIERS = new Set(["ControlLeft", "AltLeft", "ShiftLeft", "MetaLeft"]);
const REPEAT = new Set(["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Backspace", "Delete", "Enter"]);
const SYMBOL_KEYS: Record<string, [string, boolean]> = {};
for (const [code, plain, shifted] of [
  ["Backquote", "`", "~"], ["Minus", "-", "_"], ["Equal", "=", "+"],
  ["BracketLeft", "[", "{"], ["BracketRight", "]", "}"], ["Backslash", "\\", "|"],
  ["Semicolon", ";", ":"], ["Quote", "'", "\""], ["Comma", ",", "<"],
  ["Period", ".", ">"], ["Slash", "/", "?"], ["Space", " ", " "],
  ...Array.from("1234567890", (digit, index) => [`Digit${digit}`, digit, "!@#$%^&*()"[index]]),
]) {
  SYMBOL_KEYS[plain] = [code, false];
  SYMBOL_KEYS[shifted] = [code, plain !== shifted];
}

export function createMobileControls(options: MobileOptions) {
  const { canvas, viewport, input, tabletInput, bar, toggle } = options;
  const floating = viewport.querySelector?.<HTMLButtonElement>("#tools-toggle");
  const docked = () => !!options.lightBook?.();
  const rail = bar.querySelector?.<HTMLElement>(".mobile-rail");
  const deck = bar.querySelector?.<HTMLElement>("#input-deck");
  const inputOpen = () => docked() && !!rail && bar.dataset.panel !== "closed" && bar.dataset.panel !== "settings";
  let restingBounds: {top:number; left:number; width:number; height:number; bar:number} | undefined;
  let visibleBounds: {top:number; left:number; right:number; bottom:number} | undefined;
  const lifecycle = new AbortController();
  const coarse = window.matchMedia?.("(any-pointer: coarse)");
  let touch = isMobilePlatform();
  let disposed = false;
  let fullscreen = false;
  let fullscreenTimer: ReturnType<typeof setTimeout> | null = null;
  let composing = false;
  let committed = "";
  let physicalInput = false;
  let frame: number | null = null;
  let closingTimer: ReturnType<typeof setTimeout> | null = null;
  let keyboardReference = 0;
  let fullFrame = { width: window.innerWidth, height: window.innerHeight };
  // At most one measurement per orientation. Keep it in this session only:
  // system keyboards, suggestions and the browser accessory can all change.
  type InputHeight = { width: number; height: number; body: number; compact: boolean };
  const inputHeights = new Map<boolean, InputHeight>();
  let handoff: (InputHeight & { rotated: boolean; timer: ReturnType<typeof setTimeout> }) | undefined;
  let keyboardWasVisible = false;
  let restoredScroll = false;
  const systemPanel = () => docked() && bar.dataset?.system === "true" && bar.dataset.panel === "keyboard";
  const sticky = new Set<string>();
  const applied = new Set<string>();
  function beginModifiedAction() {
    const held = shortcutPointer?.button.dataset.mobileKey;
    if (shortcutPointer && !shortcutPointer.moved && held && MODIFIERS.has(held) && !sticky.has(held)) {
      sticky.add(held);
      shortcutPointer.repeated = true;
      update();
    }
    for (const code of sticky) {
      if (!applied.has(code) && options.modifier?.(code, true)) applied.add(code);
    }
  }
  function endModifiedAction() {
    if (!applied.size) return;
    const codes = [...applied];
    applied.clear();
    sticky.clear();
    for (const code of codes) options.modifier?.(code, false);
    update();
  }
  const activeTouches = new Map<number, { x: number; y: number; startX: number; startY: number }>();
  let holdTimer: ReturnType<typeof setTimeout> | null = null;
  let dragging = false;
  let rightClicked = false;
  let multiTouch = false;
  let centroid: { x: number; y: number; distance: number } | null = null;
  let gestureFrame: number | null = null;
  let gestureOrigin: { x: number; y: number; distance: number } | null = null;
  let gestureMode: "pending" | "scroll" | "zoom" | "pan" = "pending";
  let shortcutPointer: { id: number; button: HTMLButtonElement; x: number; y: number; moved: boolean; repeated: boolean } | null = null;
  let repeatTimer: ReturnType<typeof setTimeout> | null = null;
  let suppressClick: HTMLButtonElement | null = null;

  const listen = (target: EventTarget | null | undefined, name: string, handler: (event: any) => void, extra = {}) => {
    target?.addEventListener(name, handler, { signal: lifecycle.signal, ...extra });
  };
  const cancelHold = () => { if (holdTimer !== null) clearTimeout(holdTimer); holdTimer = null; };
  const cancelRepeat = () => { if (repeatTimer !== null) clearTimeout(repeatTimer); repeatTimer = null; };
  const focused = () => document.activeElement === input;
  const resetField = (field = input) => { field.value = SENTINEL; field.setSelectionRange?.(1, 1); };

  function hideFullscreenExit() {
    if (fullscreenTimer !== null) clearTimeout(fullscreenTimer);
    fullscreenTimer = null;
    if (options.fullscreenExit) options.fullscreenExit.hidden = true;
    if (options.fullscreenRotate) options.fullscreenRotate.hidden = true;
  }
  function revealFullscreenExit() {
    if (!touch || !fullscreen || docked() || options.landscape?.() || disposed || !options.fullscreenExit) return;
    hideFullscreenExit();
    options.fullscreenExit.hidden = false;
    if (options.fullscreenRotate) options.fullscreenRotate.hidden = false;
    fullscreenTimer = setTimeout(hideFullscreenExit, 2000);
  }
  function setFullscreen(value: boolean) {
    if (fullscreen === value) return;
    fullscreen = value;
    if (value && touch) {
      reset();
      if (closingTimer !== null) clearTimeout(closingTimer);
      closingTimer = null; keyboardWasVisible = false;
      revealFullscreenExit();
    } else hideFullscreenExit();
    update();
    if (frame !== null) cancelAnimationFrame(frame);
    frame = null; layout();
  }

  function update() {
    const landscape = touch && !!options.landscape?.();
    bar.hidden = !docked() && (!touch || (landscape ? bar.dataset?.panels !== "true" : fullscreen && !focused() && options.ready()));
    viewport.classList.toggle("mobile-landscape", landscape);
    viewport.classList.toggle("touch-desktop", touch || docked());
    viewport.classList.toggle("mobile-fullscreen", touch && fullscreen);
    viewport.classList.toggle("software-keyboard-open", touch && (focused() || closingTimer !== null));
    // Portrait uses the dock as the entry point for the floating tools.
    if (floating) {
      floating.tabIndex = touch && !landscape ? -1 : 0;
      floating.setAttribute("aria-hidden", String(touch && !landscape));
    }
    for (const button of Array.from(bar.querySelectorAll?.<HTMLButtonElement>("[data-mobile-key], [data-mobile-text], [data-mobile-action]") ?? [])) {
      const action = button.dataset.mobileAction;
      button.disabled = !["menu", "fullscreen"].includes(action ?? "") && (!options.ready() || (action === "audio" && !options.audioAvailable?.()));
    }
    input.disabled = !options.ready() && !(focused() && systemPanel());
    toggle.disabled = !options.ready();
    toggle.setAttribute("aria-pressed", String(focused()));
    for (const attribute of ["title", "aria-label"]) toggle.setAttribute(attribute, options.translate(focused() ? "Hide keyboard" : "Show keyboard"));
    for (const button of Array.from(bar.querySelectorAll?.<HTMLButtonElement>("[data-mobile-key]") ?? [])) {
      if (MODIFIERS.has(button.dataset.mobileKey!)) button.setAttribute("aria-pressed", String(sticky.has(button.dataset.mobileKey!)));
    }
  }

  function visualBounds() {
    const visual = window.visualViewport;
    return {
      width: visual?.width ?? window.innerWidth,
      height: visual?.height ?? window.innerHeight,
      top: visual?.offsetTop ?? 0,
      left: visual?.offsetLeft ?? 0,
    };
  }

  // Some embedded browsers resize innerHeight as well as the visual viewport
  // for an IME. Keep the last unobscured frame until the keyboard has closed.
  function geometry() {
    const bounds = visualBounds();
    if (!docked()) return bounds;
    const width = window.innerWidth;
    // Some hosts animate the resize in small steps. Keep the original height
    // from the first step, even before the keyboard visibility threshold.
    const obscured = (focused() || inputOpen() || closingTimer !== null || bar.contains?.(document.activeElement)) && fullFrame.width === width
      && window.innerHeight < fullFrame.height;
    if (!obscured) fullFrame = { width, height: window.innerHeight };
    return { ...fullFrame, left: 0, top: 0 };
  }

  function barHeight() {
    if (bar.hidden) return 0;
    const rect = bar.getBoundingClientRect();
    return options.landscape?.() && options.rotated?.() ? rect.width : rect.height;
  }

  // Keep the resting display rectangle independent of the software keyboard.
  // Only the rail and physical safe areas take space from the remote viewport.
  function layoutDock(bounds: ReturnType<typeof geometry>, top: number, inset: number) {
    if (!rail || !deck) return;
    const rotated = !!options.rotated?.();
    const wide = rotated ? bounds.height > bounds.width : bounds.width > bounds.height;
    bar.dataset.wide = String(wide);
    // Match the visible top of the system toolbar, including any accessory,
    // shortcut row and safe area. Never measure the shrinking IME on blur.
    const widthInLayout = rotated ? bounds.height : bounds.width;
    const saved = inputHeights.get(wide);
    const measured = saved?.width === widthInLayout ? saved : undefined;
    const native = systemPanel();
    if (handoff && (rotated !== handoff.rotated || bounds.width !== handoff.width || !focused() || inset >= handoff.body - 1)) endHandoff();
    const preset = native ? handoff : measured;
    const compact = preset?.compact ?? (native && bounds.height - inset < 132);
    bar.dataset.compactIme = String(inputOpen() && compact);
    if (preset) deck.style.setProperty("--input-height", preset.height+"px");
    else deck.style.removeProperty("--input-height");

    // Landscape Safari can leave just a few pixels between its tabs and
    // keyboard. Keep the entire strip available as soon as Done is tapped.
    const nativeIme = native && inset > 80;
    const nativeTop = nativeIme ? Math.round(deck.getBoundingClientRect().top - top) : 0;
    const obscured = nativeIme && nativeTop < 0;
    bar.dataset.imeObscured = String(obscured);
    if (nativeIme && focused() && !handoff) {
      const height = obscured ? inset : bounds.height - nativeTop;
      // The native IME stays in physical device axes even if the app has rotated.
      if (height > 0 && height <= bounds.height) {
        inputHeights.set(bounds.width > bounds.height, { width: bounds.width, height, body: inset, compact });
      }
    }
    const box = rail.getBoundingClientRect();
    const style = window.getComputedStyle(viewport);
    const insetLeft = parseFloat(style.paddingLeft) || 0;
    const insetRight = parseFloat(style.paddingRight) || 0;
    // iOS can report the same horizontal inset on both edges. When flipped,
    // move the middle buttons clear of the cutout within the rail itself.
    const angle = window.screen?.orientation?.angle || window.orientation || 0;
    const onRight = insetRight > insetLeft || (insetRight === insetLeft && (angle === 270 || angle === -90));
    if (!rotated && wide && (insetLeft || insetRight)) bar.dataset.cutoutSide = onRight ? "right" : "left";
    else delete bar.dataset.cutoutSide;
    const left = rotated && !wide ? box.width : insetLeft;
    const right = !rotated && wide ? box.width : insetRight;
    const railAtBottom = rotated ? wide : !wide;
    const bottom = railAtBottom ? box.height : parseFloat(style.paddingBottom) || 0;
    const start = parseFloat(style.paddingTop) || 0;
    const width = Math.max(0, bounds.width - left - right);
    const height = Math.max(0, bounds.height - start - bottom);
    restingBounds = {left, top: start + top, width, height, bar:0};
    viewport.style.setProperty("--picture-left", left+"px");
    viewport.style.setProperty("--picture-top", start+"px");
    viewport.style.setProperty("--picture-width", width+"px");
    viewport.style.setProperty("--picture-height", height+"px");

    const area = {left, top: start+top, right:left+width, bottom:start+top+height};
    let x = 0, y = 0;
    if (inputOpen()) {
      const edge = deck.getBoundingClientRect();
      const free = rotated && !systemPanel() ? bounds.width - edge.right : edge.top - top;
      // Keep only whole controls above the deck. Hiding the rail visually
      // must not change its measured width or height in the resting layout.
      bar.dataset.inputRail = wide && !(rotated && systemPanel()) && free >= 112 ? "pair" : "hidden";
      rail.style.setProperty("--rail-room", Math.max(0,free)+"px");
      // A system IME is always in device axes, even in a portrait-locked
      // browser where the PC keys and touchpad can rotate with the picture.
      if (rotated && !systemPanel()) {
        area.left = Math.max(left, edge.right);
        x = Math.max(0, area.left - (left + (width - canvas.offsetHeight) / 2));
      } else {
        area.bottom = Math.min(area.bottom, obscured ? top + bounds.height - inset : edge.top);
        const pictureHeight = rotated ? canvas.offsetWidth : canvas.offsetHeight;
        y = Math.min(0, area.bottom - (area.top + (height + pictureHeight) / 2));
      }
    } else {
      delete bar.dataset.inputRail;
      rail.style.removeProperty("--rail-room");
    }
    // Leave the zoom/rotation transform untouched. Positioning the real canvas
    // keeps hit testing, remote pointer coordinates and overlays in sync.
    viewport.style.setProperty("--picture-x", x+"px");
    viewport.style.setProperty("--picture-y", y+"px");
    visibleBounds = area;
  }

  function layout() {
    frame = null;
    if ((!touch && !docked()) || disposed) return;
    const bounds = geometry();
    if (focused() && !docked()) {
      if (bounds.height < keyboardReference - 80) keyboardWasVisible = true;
      else if (keyboardWasVisible && bounds.height >= keyboardReference - 40) {
        hideKeyboard(); // Android Back can dismiss the IME without blurring its input.
        return;
      }
    }
    const visual = visualBounds();
    // A WKWebView may pan the entire page up by the keyboard height. The
    // visible height still shrank by that amount. Use the pan only to anchor
    // fixed elements, never to cancel the keyboard measurement.
    const inset = docked()
      ? Math.max(0, bounds.height - Math.min(visual.height, window.innerHeight))
      : Math.max(0, window.innerHeight - visual.height - visual.top);
    // WKWebView can briefly report the previous list's scroll offset after
    // navigation. Only compensate for panning while an IME is involved.
    const keyboardPan = inset > 0 || focused() || closingTimer !== null;
    let top = docked() ? (keyboardPan ? Math.max(0, visual.top) : 0) : bounds.top;
    // Restore the non-scrolling desktop once per keyboard presentation. If
    // the host owns the pan, keep compensating for its remaining offset.
    // Otherwise WebKit animates the whole desktop back down on blur.
    if (systemPanel() && focused() && !restoredScroll && inset > 80 &&
        top > 0 && top <= inset + 1 && window.scrollY > 0) {
      restoredScroll = true;
      window.scrollTo(0, 0);
      top = Math.max(0, visualBounds().top);
    }
    viewport.classList.toggle("compact-mobile", bounds.height <= 500);
    const editing = docked() && inset > 80 && bar.contains?.(document.activeElement);
    viewport.classList.toggle("editing-settings", !!editing);
    viewport.style.setProperty("--mobile-height", `${bounds.height}px`);
    viewport.style.setProperty("--mobile-width", `${bounds.width}px`);
    viewport.style.setProperty("--mobile-top", `${top}px`);
    viewport.style.setProperty("--mobile-left", `${bounds.left}px`);
    viewport.style.setProperty("--dock-width", `${bounds.width}px`);
    viewport.style.setProperty("--dock-left", `${bounds.left}px`);
    viewport.style.setProperty("--dock-top", `${top}px`);
    viewport.style.setProperty("--visible-height", `${bounds.height}px`);
    viewport.style.setProperty("--keyboard-inset", `${inset}px`);
    viewport.classList.toggle("software-keyboard-open", touch && (focused() || closingTimer !== null));
    const keyboardVisible = docked() ? systemPanel() && inset > 80 :
      inset > 80 || ((focused() || closingTimer !== null) && bounds.height < keyboardReference - 80);
    viewport.classList.toggle("software-keyboard-visible", keyboardVisible);
    if (docked() && rail) {
      layoutDock(bounds, top, inset);
    } else {
      restingBounds = visibleBounds = undefined;
      viewport.style.setProperty("--mobile-bar-height", `${barHeight()}px`);
    }
    options.layout();
  }

  function contentBounds() {
    if (docked() && restingBounds) return restingBounds;
    const bounds = geometry();
    if (options.landscape?.() && options.rotated?.()) {
      const barWidth = barHeight();
      return { top: bounds.top, left: bounds.left + barWidth, width: Math.max(0, bounds.width - barWidth), height: bounds.height, bar: 0 };
    }
    const style = window.getComputedStyle(viewport);
    const top = fullscreen ? 0 : parseFloat(style.paddingTop) || 0;
    const left = fullscreen ? 0 : parseFloat(style.paddingLeft) || 0;
    const right = fullscreen ? 0 : parseFloat(style.paddingRight) || 0;
    return {
      top: bounds.top + top, left: bounds.left + left,
      width: Math.max(0, bounds.width - left - right), height: Math.max(0, bounds.height - top),
      bar: barHeight(),
    };
  }

  function requestLayout() {
    if ((touch || docked()) && frame === null && !disposed) frame = requestAnimationFrame(layout);
  }

  function refreshLayout() {
    if (frame !== null) cancelAnimationFrame(frame);
    layout();
  }

  function scroll() {
    if (systemPanel() && focused() && !restoredScroll && window.scrollY > 0) refreshLayout();
    else requestLayout();
  }

  function endHandoff() {
    if (handoff) clearTimeout(handoff.timer);
    handoff = undefined;
  }

  // WebKit can paint the selected tab before it reports the IME inset. Reserve
  // the outgoing deck until the keyboard replaces it, including partial resizes.
  function beginHandoff() {
    endHandoff();
    if (!deck || !docked() || !["trackpad", "pc"].includes(bar.dataset.panel ?? "")) return;
    const rotated = !!options.rotated?.();
    const size = rotated ? inputHeights.get(fullFrame.width > fullFrame.height) : {
      width: window.innerWidth, height: deck.offsetHeight, compact: bar.dataset.compactIme === "true",
      body: deck.querySelector<HTMLElement>(".dock-panel:not([hidden])")?.offsetHeight ?? 0,
    };
    if (!size?.body || size.width !== window.innerWidth) return;
    handoff = {
      ...size, rotated,
      // Hardware keyboards and smaller IMEs may never reach the old height.
      timer: setTimeout(() => { endHandoff(); requestLayout(); }, 650),
    };
  }

  function hideKeyboard() {
    endHandoff();
    if (focused()) input.blur?.();
    if (tabletInput && document.activeElement === tabletInput) tabletInput.blur();
    composing = false;
    committed = "";
    resetField();
    update();
    requestLayout();
  }

  // Use a separate editable responder for external keys and local IME composition.
  // Don't repurpose the software keyboard field or Android would open it on a picture tap.
  const needsHardwareFocus = () => !!tabletInput && (isIPadPlatform() || options.localHardwareInput?.()) &&
    options.ready() && !options.isToolsOpen() && !focused() && document.activeElement !== tabletInput &&
    (!docked() || bar.dataset.panel === "trackpad" || bar.dataset.panel === "closed");
  if (tabletInput) listen(window, "click", (event: MouseEvent) => {
    if (!needsHardwareFocus() || (event.target !== viewport && !(event.target as Element)?.closest?.("#desktop,#lightbook-trackpad,#tab-trackpad"))) return;
    resetField(tabletInput);
    tabletInput.focus({ preventScroll: true });
  });

  function showKeyboard() {
    if (!options.ready()) return;
    if (focused()) {
      if (composing || viewport.classList.contains("software-keyboard-visible")) return;
      // A user gesture on the selected tab can re-open a suppressed IME.
      input.blur();
    }
    touch = isMobilePlatform();
    update();
    options.tools(false);
    if (options.lightBook?.()) options.composition?.();
    resetField();
    beginHandoff();
    input.focus({ preventScroll: true });
    requestSoftwareKeyboard();
    update();
    requestLayout();
  }

  function requestSoftwareKeyboard() {
    const keyboard = (navigator as Navigator & {virtualKeyboard?: {show():void}}).virtualKeyboard;
    try { keyboard?.show(); } catch { /* Some browsers require a tap in this document. */ }
  }

  function toggleKeyboard() {
    if (focused()) hideKeyboard();
    else showKeyboard();
  }

  function key(code: string, modifiers: string[] = []) {
    if (!options.ready()) return;
    const chord = [...new Set([...sticky, ...modifiers, code])];
    sticky.clear();
    options.chord(chord);
    update();
  }

  function text(value: string) {
    if (!value || !options.ready()) return;
    const symbol = SYMBOL_KEYS[value];
    if (sticky.size && (/^[a-zA-Z]$/.test(value) || symbol)) {
      key(symbol?.[0] ?? `Key${value.toUpperCase()}`, (symbol ? symbol[1] : /[A-Z]/.test(value)) ? ["ShiftLeft"] : []);
    } else {
      sticky.clear();
      options.text(value);
      update();
    }
  }

  function action(button: HTMLButtonElement) {
    if (button.disabled) return;
    if (button.dataset.mobileAction === "menu") {
      hideKeyboard();
      options.tools(!options.isToolsOpen());
      return;
    }
    if (button.dataset.mobileAction === "fullscreen") { hideKeyboard(); options.toggleFullscreen?.(); return; }
    if (!options.ready()) return;
    if (button.dataset.mobileAction === "audio") { options.toggleAudio?.(); return; }
    if (button === toggle || button.dataset.mobileAction === "keyboard") { toggleKeyboard(); return; }
    const code = button.dataset.mobileKey;
    if (code && MODIFIERS.has(code)) {
      if (sticky.has(code)) sticky.delete(code); else sticky.add(code);
      update();
    } else if (code) {
      key(code, (button.dataset.mobileModifiers ?? "").split(" ").filter(Boolean));
    } else if (button.dataset.mobileText) {
      text(button.dataset.mobileText);
    }
  }

  // Reveal controls without consuming the click meant for the remote desktop.
  listen(document, "pointerdown", revealFullscreenExit, { capture: true, passive: true });
  listen(options.fullscreenExit, "pointerdown", (event: PointerEvent) => event.preventDefault());
  listen(options.fullscreenExit, "click", () => {
    options.exitFullscreen?.();
  });

  listen(options.fullscreenRotate, "pointerdown", (event: PointerEvent) => event.preventDefault());
  listen(options.fullscreenRotate, "click", () => { options.rotateScreen?.(); revealFullscreenExit(); });
  listen(toggle, "pointerdown", (event: PointerEvent) => event.preventDefault());
  listen(toggle, "click", toggleKeyboard);

  // A tap in the gutters must neither focus body nor cancel a pending IME
  // composition. Leave real controls, tab changes and swipe scrolling alone.
  const keepFocus = (event: Event) => {
    if (!systemPanel() || !focused() || !event.cancelable) return;
    const target = event.target as Element;
    if (target.closest?.("button,a,select,input,textarea,.dock-shortcuts,#desktop")) return;
    event.preventDefault();
  };
  listen(viewport, "touchstart", keepFocus, {passive:false});
  listen(viewport, "pointerdown", keepFocus);
  listen(viewport, "mousedown", keepFocus);
  listen(bar, "pointerdown", (event: PointerEvent) => {
    const button = (event.target as HTMLElement).closest<HTMLButtonElement>("button");
    if (!button || button.disabled || (button !== toggle && !button.matches("[data-mobile-key], [data-mobile-text], [data-mobile-action]"))) return;
    event.preventDefault(); // Keep the IME input focused while a key is pressed.
    suppressClick = null;
    shortcutPointer = { id: event.pointerId, button, x: event.clientX, y: event.clientY, moved: false, repeated: false };
    button.setPointerCapture?.(event.pointerId);
    if (REPEAT.has(button.dataset.mobileKey ?? "")) {
      const repeat = () => {
        if (!shortcutPointer || shortcutPointer.moved || !options.ready()) return;
        shortcutPointer.repeated = true;
        action(button);
        repeatTimer = setTimeout(repeat, 80);
      };
      repeatTimer = setTimeout(repeat, 320);
    }
  });
  listen(bar, "pointermove", (event: PointerEvent) => {
    if (shortcutPointer?.id === event.pointerId && Math.hypot(event.clientX - shortcutPointer.x, event.clientY - shortcutPointer.y) > 8) {
      shortcutPointer.moved = true;
      cancelRepeat();
    }
  });
  listen(bar, "pointerup", (event: PointerEvent) => {
    if (shortcutPointer?.id !== event.pointerId) return;
    const current = shortcutPointer;
    shortcutPointer = null;
    cancelRepeat();
    if (current.button.hasPointerCapture?.(current.id)) current.button.releasePointerCapture(current.id);
    // Toggle on click so one pointer gesture changes the toolbar state once.
    if (current.button.dataset.mobileAction === "menu") {
      suppressClick = null;
      return;
    }
    suppressClick = current.button;
    if (!current.moved && !current.repeated) action(current.button);
  });
  listen(bar, "pointercancel", () => { shortcutPointer = null; cancelRepeat(); });
  listen(bar, "lostpointercapture", (event: PointerEvent) => { if (shortcutPointer?.id === event.pointerId) { shortcutPointer = null; cancelRepeat(); } });
  listen(bar, "mousedown", (event: MouseEvent) => { if ((event.target as Element).closest(".dock-strip")) event.preventDefault(); });
  listen(bar, "click", (event: MouseEvent) => {
    const button = (event.target as HTMLElement).closest<HTMLButtonElement>("button");
    if (!button || button === toggle || !button.dataset.mobileKey && !button.dataset.mobileText && !button.dataset.mobileAction) return;
    if (suppressClick === button && event.detail !== 0) { suppressClick = null; return; }
    action(button);
  });

  listen(input, "focus", () => {
    restoredScroll = false;
    keyboardReference = Math.max(window.innerHeight, geometry().height);
    keyboardWasVisible = false;
    if (closingTimer !== null) clearTimeout(closingTimer);
    closingTimer = null; update(); requestLayout();
  });
  function waitForKeyboardClose() {
    if (closingTimer !== null) clearTimeout(closingTimer);
    // Only a fallback for hosts that never restore the old window size.
    closingTimer = setTimeout(() => { closingTimer = null; requestLayout(); }, docked() ? 1000 : 350);
  }

  function resize() {
    // iOS restores the keys and the form accessory in separate resizes.
    // Release on the actual return to full height, not the first resize.
    if (docked() && closingTimer !== null) {
      if (window.innerWidth !== fullFrame.width ||
          Math.min(window.innerHeight, visualBounds().height) >= fullFrame.height - 1) {
        clearTimeout(closingTimer);
        closingTimer = null;
      } else waitForKeyboardClose();
    }
    // A visual viewport resize is delivered before paint. Place the
    // toolbar and move the picture together in that same frame.
    if (systemPanel() && focused() && fullFrame.width === window.innerWidth &&
        fullFrame.height - Math.min(window.innerHeight, visualBounds().height) > 80) {
      refreshLayout();
    } else requestLayout();
  }

  listen(input, "blur", () => {
    endHandoff();
    composing = false;
    sticky.clear();
    waitForKeyboardClose();
    update(); requestLayout();
  });
  if (tabletInput) listen(tabletInput, "blur", () => {
    composing = physicalInput = false;
    committed = "";
    resetField(tabletInput);
  });
  function bindTextField(field: HTMLTextAreaElement) {
    listen(field, "compositionstart", () => {
      composing = true;
      committed = "";
      physicalInput = false;
      options.composition?.();
    });
    listen(field, "compositionend", (event: CompositionEvent) => {
      composing = false;
      committed = event.data;
      text(event.data);
      resetField(field);
    });
    listen(field, "beforeinput", (event: InputEvent) => {
      if (composing || event.isComposing || !event.cancelable) return;
      if (physicalInput) { event.preventDefault(); physicalInput = false; resetField(field); return; }
      const code = ({ deleteContentBackward: "Backspace", deleteContentForward: "Delete", insertLineBreak: "Enter", insertParagraph: "Enter" } as Record<string, string>)[event.inputType];
      if (code) { event.preventDefault(); key(code); resetField(field); }
    });
    listen(field, "input", (event: InputEvent) => {
      if (composing || event.isComposing) return;
      const value = field.value.startsWith(SENTINEL) ? field.value.slice(1) : field.value;
      const code = ({ deleteContentBackward: "Backspace", deleteContentForward: "Delete", insertLineBreak: "Enter", insertParagraph: "Enter" } as Record<string, string>)[event.inputType];
      if (physicalInput) physicalInput = false;
      else if (code) key(code);
      else if (value && (!committed || value !== committed)) text(value);
      committed = "";
      resetField(field);
    });
    listen(field, "keydown", (event: KeyboardEvent) => {
      if (event.isComposing || composing || event.keyCode === 229) { physicalInput = false; return; }
      committed = "";
      if ((!touch || field === tabletInput && options.landscape?.()) && options.hardwareKey) {
        physicalInput = options.hardwareKey(event);
        return;
      }
      const code = event.code || ({ Enter: "Enter", Backspace: "Backspace", Delete: "Delete", Tab: "Tab", Escape: "Escape" } as Record<string, string>)[event.key];
      if (!code || MODIFIERS.has(code)) return;
      if (code === "KeyV" && (event.ctrlKey || event.metaKey)) return;
      if (event.ctrlKey || event.altKey || event.metaKey || !event.key || event.key.length !== 1) {
        event.preventDefault();
        key(code, [event.ctrlKey ? "ControlLeft" : "", event.altKey ? "AltLeft" : "", event.shiftKey ? "ShiftLeft" : "", event.metaKey ? "MetaLeft" : ""].filter(Boolean));
      }
    });
    listen(field, "paste", (event: ClipboardEvent) => {
      if (options.paste) options.paste(event);
      else { event.preventDefault(); text(event.clipboardData?.getData("text/plain") ?? ""); }
      physicalInput = false; committed = ""; resetField(field);
    });
  }
  bindTextField(input);
  if (tabletInput) bindTextField(tabletInput);

  function cancelTouches() {
    nativePair.reset();
    if (gestureFrame !== null) cancelAnimationFrame(gestureFrame);
    gestureFrame = null;
    cancelHold();
    if (dragging) options.send({ type: "button", button: 0, pressed: false });
    dragging = false;
    rightClicked = false;
    multiTouch = false;
    gestureOrigin = null;
    gestureMode = "pending";
    centroid = null;
    const ids = [...activeTouches.keys()];
    activeTouches.clear();
    for (const id of ids) if (canvas.hasPointerCapture?.(id)) canvas.releasePointerCapture(id);
  }

  function applyGesture(snapshot?: TouchPairSample) {
    if (!options.ready() || !centroid || (!snapshot && activeTouches.size !== 2)) return;
    const [a, b] = [...activeTouches.values()];
    const next = snapshot ?? { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2, distance: Math.hypot(a.x - b.x, a.y - b.y) };
    const origin = gestureOrigin ?? centroid;
    let from = gestureMode === "pending" ? origin : centroid;
    if (gestureMode !== "zoom" && picturePinch(origin, next, gestureMode === "scroll")) {
      from = { ...from, distance: origin.distance };
      gestureMode = "zoom";
    } else if (gestureMode === "pending" && Math.hypot(next.x - origin.x, next.y - origin.y) > 8) gestureMode = "scroll";
    if (gestureMode === "zoom" || gestureMode === "pan") {
      options.zoom?.gesture(from, next, gestureMode === "zoom" && from.distance > 0 ? next.distance / from.distance : 1);
    } else if (gestureMode === "scroll") {
      const delta = pictureScrollDelta(from.x-next.x, from.y-next.y, options.rotated?.());
      options.send({ type: "scroll", x: Math.max(-1000, Math.min(1000, delta.x)), y: Math.max(-1000, Math.min(1000, delta.y)) });
    }
    centroid = next;
  }

  // A direct touch may pick up a second finger from the letterbox. Capture
  // that pointer on the same canvas as the first, also on pointer-only hosts.
  listen(viewport, "pointerdown", (event: PointerEvent) => {
    if (event.target === viewport && activeTouches.size) handlePointer(event, "down");
  });
  const nativePair = createTouchPair(viewport, {
    accepts: target => target === viewport || target === canvas,
    enabled: () => options.ready() && (options.directTouch?.() ?? true),
    start(sample) {
      cancelHold();
      if (gestureFrame !== null) cancelAnimationFrame(gestureFrame);
      gestureFrame = null;
      if (dragging) options.send({ type: "button", button: 0, pressed: false });
      dragging = false; multiTouch = true;
      centroid = gestureOrigin = sample;
      gestureMode = options.zoom?.active() ? "pan" : "pending";
    },
    move: applyGesture,
    end() { cancelTouches(); },
  });

  function handlePointer(event: PointerEvent, phase: "down" | "move" | "up" | "cancel") {
    if (event.pointerType !== "touch" || options.directTouch?.() === false) return false;
    event.preventDefault();
    if (!options.ready()) { cancelTouches(); return true; }
    touch = isMobilePlatform();
    update();
    if (phase === "cancel") {
      if (nativePair.active()) activeTouches.delete(event.pointerId);
      else cancelTouches();
      return true;
    }
    if (phase === "down") {
      options.tools(false);
      activeTouches.set(event.pointerId, { x: event.clientX, y: event.clientY, startX: event.clientX, startY: event.clientY });
      canvas.setPointerCapture?.(event.pointerId);
      if (nativePair.active()) return true;
      if (activeTouches.size === 1 && !multiTouch) {
        rightClicked = false;
        options.move(event);
        holdTimer = setTimeout(() => {
          holdTimer = null;
          if (activeTouches.size !== 1 || dragging || multiTouch || !options.ready()) return;
          rightClicked = true;
          options.send({ type: "button", button: 2, pressed: true });
          options.send({ type: "button", button: 2, pressed: false });
        }, 500);
      } else {
        cancelHold();
        if (dragging) options.send({ type: "button", button: 0, pressed: false });
        dragging = false;
        multiTouch = true;
        const [a, b] = [...activeTouches.values()];
        if (b && activeTouches.size === 2) {
          centroid = { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2, distance: Math.hypot(a.x - b.x, a.y - b.y) };
          gestureOrigin = centroid;
          gestureMode = options.zoom?.active() ? "pan" : "pending";
        } else { centroid = gestureOrigin = null; }
      }
      requestLayout();
      return true;
    }
    const current = activeTouches.get(event.pointerId);
    if (!current) return true;
    current.x = event.clientX;
    current.y = event.clientY;
    if (nativePair.active()) {
      if (phase === "up") {
        activeTouches.delete(event.pointerId);
        if (canvas.hasPointerCapture?.(event.pointerId)) canvas.releasePointerCapture(event.pointerId);
      }
      return true;
    }
    if (phase === "move") {
      if (multiTouch) {
        if (activeTouches.size !== 2 || !centroid) return true;
        // Both fingers arrive as separate pointer events. Sample them together
        // so a translation cannot transiently pinch against the zoom limit.
        if (gestureFrame === null) gestureFrame = requestAnimationFrame(() => { gestureFrame = null; applyGesture(); });
      } else if (!rightClicked && Math.hypot(current.x - current.startX, current.y - current.startY) > 8) {
        cancelHold();
        if (!dragging) {
          options.move({ clientX: current.startX, clientY: current.startY });
          dragging = options.send({ type: "button", button: 0, pressed: true });
        }
        options.move(event);
      }
    } else {
      if (gestureFrame !== null) {
        cancelAnimationFrame(gestureFrame); gestureFrame = null;
        applyGesture();
      }
      cancelHold();
      if (!multiTouch && !rightClicked) {
        options.move(event);
        if (!dragging) options.send({ type: "button", button: 0, pressed: true });
        options.send({ type: "button", button: 0, pressed: false });
      }
      dragging = false;
      activeTouches.delete(event.pointerId);
      if (canvas.hasPointerCapture?.(event.pointerId)) canvas.releasePointerCapture(event.pointerId);
      if (!activeTouches.size) { multiTouch = false; centroid = gestureOrigin = null; gestureMode = "pending"; }
    }
    return true;
  }

  function reset(keepKeyboard = false) {
    cancelTouches();
    cancelRepeat();
    if (shortcutPointer?.button.hasPointerCapture?.(shortcutPointer.id)) shortcutPointer.button.releasePointerCapture(shortcutPointer.id);
    shortcutPointer = null;
    endModifiedAction();
    sticky.clear();
    physicalInput = false;
    if (!keepKeyboard || !docked()) hideKeyboard();
  }

  listen(window.visualViewport, "resize", resize);
  listen(window.visualViewport, "scroll", scroll);
  listen(window, "scroll", scroll, { passive: true });
  listen(window, "resize", resize);
  listen(window, "orientationchange", requestLayout);
  listen(window, "blur", () => { cancelTouches(); cancelRepeat(); sticky.clear(); update(); });
  listen(document, "visibilitychange", () => { if (document.hidden) { reset(); hideFullscreenExit(); } });
  listen(coarse, "change", () => { touch = isMobilePlatform(); update(); requestLayout(); });
  const observer = window.ResizeObserver ? new window.ResizeObserver(requestLayout) : null;
  observer?.observe(bar);
  // Host-injected safe areas can change without a window resize. Observing
  // the content box also catches top/side padding and orientation changes.
  observer?.observe(viewport);
  if (rail) observer?.observe(rail);
  if (deck) observer?.observe(deck);
  observer?.observe(canvas);
  hideFullscreenExit();
  update();
  requestLayout();
  return {
    handlePointer, reset, update, setFullscreen, hideKeyboard, showKeyboard, beginModifiedAction, endModifiedAction, cancelTouches,
    landscapeChanged() {
      endHandoff();
      if (closingTimer !== null) clearTimeout(closingTimer);
      closingTimer = null;
      keyboardWasVisible = false;
      hideFullscreenExit(); update(); requestLayout();
    },
    isFullscreen: () => touch && fullscreen,
    isTouch: () => touch,
    needsHardwareFocus,
    composing: () => composing,
    refreshLayout,
    focusDesktop: () => {
      if (touch || !options.ready()) return false;
      if (!focused()) { resetField(); input.focus({ preventScroll: true }); }
      return true;
    },
    keyboardActive: () => inputOpen() || ((!docked() || !!rail) && touch && (focused() || closingTimer !== null)),
    visibleBounds: () => docked() ? visibleBounds : undefined,
    landscapeFrame: () => fullFrame.width > fullFrame.height,
    touching: () => activeTouches.size > 0 || nativePair.active(),
    lostPointer: (id: number) => { if (nativePair.active()) activeTouches.delete(id); else if (activeTouches.has(id)) cancelTouches(); },
    bounds: () => touch || docked() ? contentBounds() : null,
    dispose() {
      reset();
      nativePair.dispose();
      disposed = true;
      hideFullscreenExit();
      if (closingTimer !== null) clearTimeout(closingTimer);
      lifecycle.abort();
      observer?.disconnect();
      if (frame !== null) cancelAnimationFrame(frame);
      viewport.classList.toggle("touch-desktop", false);
      viewport.classList.toggle("compact-mobile", false);
      viewport.classList.toggle("mobile-fullscreen", false);
      viewport.classList.toggle("mobile-landscape", false);
      viewport.classList.toggle("software-keyboard-open", false);
      viewport.classList.toggle("software-keyboard-visible", false);
    },
  };
}
