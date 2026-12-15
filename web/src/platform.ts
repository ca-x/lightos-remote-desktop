export function isAndroidPlatform() {
  const browser = navigator as Navigator & { userAgentData?: { platform?: string } };
  return /\bAndroid\b/i.test(browser.userAgentData?.platform ?? browser.platform)
    || /\bAndroid\b/i.test(browser.userAgent);
}

// Match WebShell's OS classification. Touch capability also exists on desktop
// Windows/Linux machines and does not select the mobile interface.
export function isMobilePlatform() {
  const browser = navigator as Navigator & { userAgentData?: { platform?: string } };
  const platform = browser.userAgentData?.platform || browser.platform || "";
  const userAgent = browser.userAgent || "";
  return isAndroidPlatform()
    || /\b(iPhone|iPad|iPod)\b/i.test(platform) || /\b(iPhone|iPad|iPod)\b/i.test(userAgent)
    || (/\bMac/i.test(platform) && (browser.maxTouchPoints ?? 0) > 1);
}

export function isDesktopClient() {
  return /\b(?:LazyCatClientDesktop|lzc-client-desktop)\//i.test(navigator.userAgent || "");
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
