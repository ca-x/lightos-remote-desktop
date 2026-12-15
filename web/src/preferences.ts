export type LanguagePreference = "system" | "zh" | "en";
export type ThemePreference = "system" | "light" | "dark";

export function readPreference<Value extends string>(key: string, choices: readonly Value[], fallback: Value): Value {
  try {
    const value = localStorage.getItem(key);
    return choices.includes(value as Value) ? value as Value : fallback;
  } catch { return fallback; }
}

export function savePreference(key: string, value: string) {
  try { localStorage.setItem(key, value); } catch {}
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
export const videoCodecs = ["auto", "h264", "jpeg"] as const;
export const streamStrategies = ["auto", "low_latency", "smooth", "quality_first"] as const;

export const encoderBackendKey = "lightos-desktop-encoder-backend";
export const encoderBackends = ["auto", "vaapi", "nvenc", "qsv", "amf", "videotoolbox"] as const;

export const lightBookKey = "lightos-desktop-lightbook";
export const lightBookModes = ["off", "on"] as const;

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
    const raw = JSON.parse(localStorage.getItem(touchKey) ?? "{}");
    for (const key of ["pointer", "scroll"] as const) {
      if (Number.isFinite(raw[key])) defaults[key] = Math.max(.4, Math.min(2, raw[key]));
    }
    for (const key of ["natural", "inertia", "tap", "haptics"] as const) {
      if (typeof raw[key] === "boolean") defaults[key] = raw[key];
    }
  } catch { /* storage can be unavailable in private sessions */ }
  return defaults;
}
