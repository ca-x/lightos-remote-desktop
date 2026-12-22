// Keep one pressed-key set across keyboard capture, the DOM and touch input.
// A lost focus or a new controller cancels repeat before releasing the keys.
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

// Android keyboards can omit the physical code, including on keyup.
// Never guess a printable key while a local IME is composing.
export function physicalCode(event: KeyboardEvent) {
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


interface KeyboardHooks {
  send(command: Record<string, unknown>): boolean;
  release(): void;
  active(): boolean;
  ownsWaylandFocus(): boolean;
  synthesizeRepeat(): boolean;
}

export function createKeyboardInput(hooks: KeyboardHooks) {
  const { send, release } = hooks;
  type Timer = ReturnType<typeof setTimeout>;
  const cancelTimer = (timer: Timer | null) => { if (timer !== null) clearTimeout(timer); };
  const keys = new Set<number>();
  const deferredMeta = new Set<number>();
  let localMeta = false;

  function syncModifiers(event: KeyboardEvent | PointerEvent, flushMeta = true) {
    if (flushMeta) localMeta = false;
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
    if (document.hidden || (!document.hasFocus() && !hooks.ownsWaylandFocus())) {
      release();
      return false;
    }
    if (!keys.has(code) || !hooks.active() || shortcutHeld() ||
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
    if (!hooks.synthesizeRepeat() || code === KEY_CODES.ShiftLeft || code === KEY_CODES.ShiftRight) return true;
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

  return {
    keys, deferredMeta, syncModifiers, pressKey, liftKey,
    set localMeta(value: boolean) { localMeta = value; },
    reset() {
      stopRepeating();
      keys.clear();
      deferredMeta.clear();
      localMeta = false;
    },
  };
}
