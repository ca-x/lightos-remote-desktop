export const shortcutKey = "lightos-desktop-shortcuts";
export const shortcutBarKey = "lightos-desktop-shortcut-bar";
export const macCursorKey = "lightos-desktop-mac-cursor";
export const macCursorModes = ["always", "system"] as const;
export const remoteInputKey = "lightos-desktop-remote-input";
export type LanguagePreference = "system" | "zh" | "en";
export type ThemePreference = "system" | "light" | "dark";

export function readPreference<Value extends string>(key: string, choices: readonly Value[], fallback: Value): Value {
  try {
    const value = preferenceValue(key);
    return choices.includes(value as Value) ? value as Value : fallback;
  } catch { return fallback; }
}


export function resolveLanguage(preference: LanguagePreference, languages: readonly string[]): "zh" | "en" {
  if (preference !== "system") return preference;
  for (const language of languages) {
    if (/^zh(?:-|$)/i.test(language)) return "zh";
    if (/^en(?:-|$)/i.test(language)) return "en";
  }
  return "en";
}

export function resolveTheme(preference: ThemePreference, dark: boolean): "light" | "dark" {
  return preference === "system" ? dark ? "dark" : "light" : preference;
}

export const languageKey = "lightos-desktop-language";
export const themeKey = "lightos-desktop-theme";
export const languages = ["system", "zh", "en"] as const;
export const themes = ["system", "light", "dark"] as const;

export const videoCodecKey = "lightos-desktop-video-codec";
export const streamStrategyKey = "lightos-desktop-stream-strategy";
export const videoCodecs = ["auto", "h265", "h264", "jpeg"] as const;
export const streamStrategies = ["auto", "low_latency", "smooth", "quality_first"] as const;

export const encoderBackendKey = "lightos-desktop-encoder-backend";
export const encoderBackends = ["auto", "vaapi", "nvenc", "qsv", "amf", "videotoolbox"] as const;

export const lightBookKey = "lightos-desktop-lightbook";
export const lightBookModes = ["off", "on"] as const;

export const trackpadTypeKey = "lightos-desktop-trackpad-type";
export const trackpadTypes = ["mac", "win"] as const;

export const screenControlKey = "lightos-desktop-screen-control";
export const screenControlModes = ["trackpad", "touchscreen"] as const;
export type ScreenControlMode = typeof screenControlModes[number];

export interface TouchPreferences {
  pointer: number;
  scroll: number;
  natural: boolean;
  inertia: boolean;
  tap: boolean;
  haptics: boolean;
}
export const touchKey = "lightos-desktop-touch";
export function readTouchPreferences(): TouchPreferences {
  const defaults = { pointer: 1, scroll: 1, natural: true, inertia: true, tap: true, haptics: true };
  try {
    const raw = JSON.parse(preferenceValue(touchKey) ?? "{}");
    for (const key of ["pointer", "scroll"] as const) {
      if (Number.isFinite(raw[key])) defaults[key] = Math.max(.4, Math.min(2, raw[key]));
    }
    for (const key of ["natural", "inertia", "tap", "haptics"] as const) {
      if (typeof raw[key] === "boolean") defaults[key] = raw[key];
    }
  } catch { /* storage can be unavailable in private sessions */ }
  return defaults;
}
// Only gateway-served sessions have an account. Standalone viewers retain
// their local preferences without sending anything to the controlled host.
const meta = typeof document === "undefined" ? null : document.querySelector?.<HTMLMetaElement>('meta[name="lazycat-controls"]');
const prefix = "lightos-desktop-";
const endpoint = "/api/control-preferences";
const pending = new Map<string,string>();
const current = new Map<string,string>();
let writing = false;
let reading = false;
let revision = 0;
let timer: ReturnType<typeof setTimeout> | undefined;
let failed = false;
let account = !!meta;
let initialLoad: Promise<Record<string, unknown> | null> | undefined;
const initialKeys = new Set<string>();

export function preferenceValue(key: string) {
  if (initialLoad) initialKeys.add(key);
  if (account || initialLoad) return current.get(key) ?? null;
  try { return localStorage.getItem(key); } catch { return null; }
}

function accept(values: Record<string,unknown> | null, notify: boolean) {
  if (!values) return;
  for (const [name, value] of Object.entries(values)) {
    const key = prefix + name;
    const next = typeof value === "string" ? value : JSON.stringify(value);
    if (pending.has(key) || current.get(key) === next) continue;
    current.set(key,next);
    if (notify) window.dispatchEvent(new StorageEvent("storage",{key,newValue:next}));
  }
}
if (meta) accept(JSON.parse(meta.content),false);

// A direct link from LightOS uses its own authenticated gateway instead of
// the remote manager's decorated HTML. An independent viewer stays local.
export function loadLightOSPreferences() {
  if (account || initialLoad) return;
  // Fetch concurrently with the first connection. Apply after the viewer's
  // listeners mount, preserving edits made while the gateway was starting.
  initialLoad = fetch(endpoint, {cache:"no-store",signal:AbortSignal.timeout(1800)})
    .then(response => response.ok && response.headers.get("content-type")?.includes("application/json")
      ? response.json() : null)
    .catch(() => null);
}

function useLocalPreferences(key: string, value: string) {
  try { localStorage.setItem(key,value); } catch { /* storage unavailable */ }
}

function failure(value: boolean) {
  if (failed === value) return;
  failed = value;
  window.dispatchEvent(new CustomEvent("control-sync",{detail:value}));
}

async function flush() {
  if (!account || writing || !pending.size) return;
  clearTimeout(timer);
  writing = true;
  const sent = new Map(pending);
  const body = Object.fromEntries([...sent].map(([key,v]) => [
    key.slice(prefix.length), v.startsWith("[") || v.startsWith("{") ? JSON.parse(v) : v,
  ]));
  try {
    const response = await fetch(endpoint,{
      method:"PATCH", credentials:"same-origin", headers:{"Content-Type":"application/json"},
      body:JSON.stringify(body), keepalive:true, signal:AbortSignal.timeout(8000),
    });
    if (!response.ok) throw Error();
    const values = await response.json();
    for (const [key,value] of sent) if (value === pending.get(key)) pending.delete(key);
    accept(values,true);
    failure(false);
  } catch { failure(true); }
  finally {
    writing = false;
    if (pending.size) timer = setTimeout(flush,failed ? 3500 : 0);
  }
}

export function savePreference(key: string,value: string) {
  if (!account && !initialLoad) return useLocalPreferences(key,value);
  if (current.get(key) === value) return;
  revision++;
  current.set(key,value);
  pending.set(key,value);
  clearTimeout(timer);
  if (key.endsWith("-touch")) timer = setTimeout(flush,140);
  else void flush();
}

export function watchControlPreferences() {
  if (!account && !initialLoad) return;
  let disposed = false;
  if (initialLoad) void initialLoad.then(values => {
    if (disposed) return;
    initialLoad = undefined;
    if (values && typeof values === "object" && !Array.isArray(values)) {
      account = true;
      accept(values,true);
      void flush();
    } else {
      for (const [key,value] of pending) useLocalPreferences(key,value);
      pending.clear();
      // The optional account service isn't installed. Read local choices.
      for (const key of initialKeys) {
        const newValue = preferenceValue(key);
        if (newValue !== null) window.dispatchEvent(new StorageEvent("storage",{key,newValue}));
      }
    }
    initialKeys.clear();
  });
  const poll = async () => {
    if (!account) return;
    if (pending.size) { void flush(); return; }
    if (document.hidden || reading || writing) return;
    reading = true;
    const start = revision;
    try {
      const response = await fetch(endpoint,{cache:"no-store",signal:AbortSignal.timeout(6000)});
      if (!response.ok) return;
      const values = await response.json();
      if (start === revision) accept(values,true);
    } catch { /* Keep the last confirmed values when offline. */ }
    finally { reading = false; }
  };
  const interval = setInterval(poll,5000);
  window.addEventListener("online",poll);
  window.addEventListener("focus",poll);
  window.addEventListener("pagehide",flush);
  document.addEventListener("visibilitychange",poll);
  return () => {
    disposed = true;
    clearInterval(interval);
    window.removeEventListener("online",poll);
    window.removeEventListener("focus",poll);
    window.removeEventListener("pagehide",flush);
    document.removeEventListener("visibilitychange",poll);
  };
}
