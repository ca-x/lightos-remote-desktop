export function isAndroidPlatform() {
  const browser = navigator as Navigator & { userAgentData?: { platform?: string } };
  return /\bAndroid\b/i.test(browser.userAgentData?.platform ?? browser.platform)
    || /\bAndroid\b/i.test(browser.userAgent);
}

function browserPlatform() {
  const browser = navigator as Navigator & { userAgentData?: { platform?: string } };
  return browser.userAgentData?.platform || browser.platform || "";
}

export function isIPadPlatform() {
  const platform = browserPlatform();
  return /\biPad\b/i.test(platform) || /\biPad\b/i.test(navigator.userAgent)
    || (/\bMac/i.test(platform) && (navigator.maxTouchPoints ?? 0) > 1);
}

// Match WebShell's OS classification. Touch capability also exists on desktop
// Windows/Linux machines and does not select the mobile interface.
export function isMobilePlatform() {
  return isAndroidPlatform() || isIPadPlatform()
    || /\b(iPhone|iPod)\b/i.test(browserPlatform()) || /\b(iPhone|iPod)\b/i.test(navigator.userAgent);
}

// Mobile starts at the host's existing resolution, even on a virtual desktop.
// On a PC the virtual display can follow the window from the first frame.
export function defaultWindowMode(source?: "physical" | "virtual"): "fit" | "original" {
  return source === "virtual" && !isMobilePlatform() ? "fit" : "original";
}

export function isDesktopClient() {
  return /\b(?:LazyCatClientDesktop|lzc-client-desktop)\//i.test(navigator.userAgent || "");
}

interface AndroidWindow {
  SetFullScreen?: () => void;
  CancelFullScreen?: () => void;
}

// The Lazycat WebView exposes the same window controls to both entry pages.
// Its native Back callback runs before WebView.goBack(), outside the DOM.
export function androidDesktopWindow(back: () => boolean) {
  const host = window as Window & {
    android?: AndroidWindow;
    android_window?: AndroidWindow;
    onBackPress?: () => boolean;
  };
  const bridge = isAndroidPlatform() && (host.android_window ?? host.android);
  if (!bridge) return;
  const previous = host.onBackPress;
  const handleBack = () => back() || previous?.call(host) === true;
  host.onBackPress = handleBack;
  let active = false;
  const exit = () => {
    if (!active) return;
    active = false;
    try { bridge.CancelFullScreen?.(); } catch { /* Window already gone. */ }
  };
  return {
    enter() {
      if (!bridge.SetFullScreen || !bridge.CancelFullScreen) return false;
      try {
        if (!active) bridge.SetFullScreen();
        active = true;
        return true;
      } catch { return false; }
    },
    exit,
    dispose() {
      exit();
      if (host.onBackPress !== handleBack) return;
      if (previous) host.onBackPress = previous;
      else delete host.onBackPress;
    },
  };
}

export type TouchFeedback = "selection" | "tap" | "secondary" | "grab" | "release";

export function trackpadClickFeedback(kind: TouchFeedback = "tap") {
  const milliseconds = { selection: 4, tap: 9, secondary: 15, grab: 24, release: 6 }[kind];
  const level = { selection: 0, tap: 1, secondary: 2, grab: 3, release: 0 }[kind];
  const host = window as Window & {
    lzc_vibrate?: { Vibrate?: (level: number) => void };
    webkit?: { messageHandlers?: { VibrateDevice?: { postMessage: (message: { duration: number }) => unknown } } };
  };
  try {
    if (host.lzc_vibrate?.Vibrate) {
      // Prefer a short pulse over the host's sustained vibration presets.
      if (navigator.vibrate?.(milliseconds)) return;
      host.lzc_vibrate.Vibrate(level >= 2 ? 1 : 0);
      return;
    }
    const ios = host.webkit?.messageHandlers?.VibrateDevice;
    if (ios) {
      void Promise.resolve(ios.postMessage({ duration: level })).catch(() => {});
      return;
    }
  } catch {}
  try { navigator.vibrate?.(milliseconds); } catch {}
}
