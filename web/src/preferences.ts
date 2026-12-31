// The overlay belongs to the viewing device, including gateway sessions.
export const connectionOverlayKey = "lightos-desktop-connection-overlay";
export function readConnectionOverlay() {
  try { return localStorage.getItem(connectionOverlayKey) === "on"; }
  catch { return false; }
}
export function saveConnectionOverlay(enabled: boolean) {
  useLocalPreferences(connectionOverlayKey, enabled ? "on" : "off");
}

export const shortcutKey = "lightos-desktop-shortcuts";
export const shortcutBarKey = "lightos-desktop-shortcut-bar";
export const macCursorKey = "lightos-desktop-mac-cursor";
export const macCursorModes = ["always", "system"] as const;
export const remoteInputKey = "lightos-desktop-remote-input";
export const mobilePCRemoteInputKey = "lightos-desktop-mobile-pc-remote-input";

export function readMobilePCRemoteInput() {
  try { return localStorage.getItem(mobilePCRemoteInputKey) !== "off"; }
  catch { return true; }
}

export function saveMobilePCRemoteInput(enabled: boolean) {
  useLocalPreferences(mobilePCRemoteInputKey, enabled ? "on" : "off");
}
export type LanguagePreference = "system" | "zh" | "en";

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

export const languageKey = "lightos-desktop-language";
export const languages = ["system", "zh", "en"] as const;

const videoTransportKey = "lightos-desktop-video-transport";
export const videoTransports = ["auto", "webrtc", "websocket"] as const;
export type VideoTransport = typeof videoTransports[number];

export function videoTransport(value: unknown): VideoTransport {
  return videoTransports.find(option => option === value) ?? "auto";
}

export function readVideoTransport(): VideoTransport {
  try { return videoTransport(localStorage.getItem(videoTransportKey)); }
  catch { return "auto"; }
}

export function saveVideoTransport(choice: VideoTransport) {
  useLocalPreferences(videoTransportKey, choice);
}

export const videoCodecKey = "lightos-desktop-video-codec";
export const streamStrategyKey = "lightos-desktop-stream-strategy";
export const videoCodecs = ["auto", "h265", "h264", "jpeg"] as const;
export const streamStrategies = ["auto", "quality_first", "refresh_first", "data_saver"] as const;
export type StreamStrategy = typeof streamStrategies[number];

export function streamStrategy(value: unknown): StreamStrategy {
  if (value === "smooth") return "refresh_first";
  return streamStrategies.includes(value as StreamStrategy) ? value as StreamStrategy : "auto";
}

// A phone on cellular and a desktop on LAN can use the same account. Keep
// this choice local, including while a slow gateway preference load completes.
let localStrategy: StreamStrategy | undefined;
export function saveStreamStrategy(value: StreamStrategy) {
  localStrategy = value;
  useLocalPreferences(streamStrategyKey, value);
}

export function readStreamStrategy(): StreamStrategy {
  if (localStrategy !== undefined) return localStrategy;
  try {
    const stored = localStorage.getItem(streamStrategyKey);
    const choice = streamStrategy(stored);
    if (stored != null && stored !== choice) saveStreamStrategy(choice);
    return choice;
  } catch { return "auto"; }
}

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
let initialLoad: Promise<Record<string, unknown> | null | undefined> | undefined;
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
    if (key === streamStrategyKey) {
      // Import a legacy account choice once on devices without a local value.
      if (localStrategy !== undefined) continue;
      try { if (localStorage.getItem(key) != null) continue; } catch { continue; }
      const choice = streamStrategy(value);
      saveStreamStrategy(choice);
      if (notify) window.dispatchEvent(new StorageEvent("storage", {key, newValue:choice}));
      continue;
    }
    const next = typeof value === "string" ? value : JSON.stringify(value);
    if (pending.has(key) || current.get(key) === next) continue;
    current.set(key,next);
    if (notify) window.dispatchEvent(new StorageEvent("storage",{key,newValue:next}));
  }
}
if (meta) accept(JSON.parse(meta.content),false);

// Use the same key for a LightOS instance opened directly or through the
// manager. Host IDs are stable across desktop restarts and device renames.
export function desktopPreferences() {
  // Never reuse a previous account's display routing from browser storage.
  if (!account && !initialLoad) return {};
  const path = location.pathname ?? "";
  const instance = path.match(/^\/remote-desktop\/([\w-]{1,256})\//)?.[1];
  const target = document.querySelector?.<HTMLMetaElement>('meta[name="lazycat-desktop-target"]')?.content
    ?? (instance ? "instance-" + instance : path.match(/^\/desktop\/([a-f0-9]{32})\//)?.[1]);
  if (!target) return {};
  const sourceKey = prefix + "desktop-source-" + target;
  const standbyKey = prefix + "display-standby-" + target;
  const source = preferenceValue(sourceKey);
  return {
    sourceKey, standbyKey,
    source: source === "physical" || source === "virtual" ? source : undefined,
    standby: preferenceValue(standbyKey) === "on",
  } as const;
}

export function openingDesktopURL(source?: string, standby = false, transport = readVideoTransport()) {
  const url = new URL("./ws", location.href);
  url.protocol = location.protocol === "https:" ? "wss:" : "ws:";
  // Apply this to the speculative opening socket as well as every reconnect.
  if (transport !== "auto") url.searchParams.set("video_transport", transport);
  if (standby) {
    url.searchParams.set("desktop", "virtual");
    url.searchParams.set("standby", "true");
  } else if (source) url.searchParams.set("desktop", source);
  return url;
}

// A direct link from LightOS uses its own authenticated gateway instead of
// the remote manager's decorated HTML. An independent viewer stays local.
export function loadLightOSPreferences() {
  if (account || initialLoad) return;
  // Resolve the device preference before opening capture on a direct link.
  initialLoad = fetch(endpoint, {cache:"no-store",signal:AbortSignal.timeout(4000)})
    .then(async response => {
      if (response.status === 404) return null;
      if (!response.ok || !response.headers.get("content-type")?.includes("application/json")) return;
      const values = await response.json();
      if (values && typeof values === "object" && !Array.isArray(values)) return values;
    })
    .catch(() => undefined);
}

export function pendingDesktopPreferences() {
  return initialLoad?.then(values => accept(values ?? null, true));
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
  savePreferences([[key, value]]);
}

export function savePreferences(entries: [string, string][]) {
  for (const [key, value] of entries) {
    if (!account && !initialLoad) { useLocalPreferences(key, value); continue; }
    if (current.get(key) === value) continue;
    revision++;
    current.set(key,value);
    pending.set(key,value);
  }
  if (!pending.size) return;
  clearTimeout(timer);
  if (entries.length === 1 && entries[0][0].endsWith("-touch")) timer = setTimeout(flush,140);
  else void flush();
}

export function watchControlPreferences() {
  if (!account && !initialLoad) return;
  let disposed = false;
  if (initialLoad) void initialLoad.then(values => {
    if (disposed) return;
    initialLoad = undefined;
    if (values !== null) {
      // Keep retrying temporary gateway failures instead of silently
      // switching to device-local storage for the rest of the session.
      account = true;
      if (values) accept(values,true);
      else failure(true);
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
      if (start === revision) { accept(values,true); failure(false); }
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
