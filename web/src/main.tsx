import "../../manager/web/ios-close-button.js";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import App from "./App";
import "./i18n";
import "./style.css";
import "./mobile-controls.css";
import "../../manager/web/switch.css";
import { desktopPreferences, loadLightOSPreferences, openingDesktopURL } from "./preferences";
import type { ClientOptions } from "./types";

if (location.pathname.startsWith("/remote-desktop/") && document.querySelector("[data-lightos-remote-desktop-title]")) {
  loadLightOSPreferences();
}
// Start the authorized handshake in the same JS task as the first render.
// A visible desktop navigation is the only entry point. Never connect while
// preloading the manager, waiting for a host launch, or prerendering a page.
function initialConnection(): ClientOptions["opening"] {
  if (document.visibilityState !== "visible" || navigator.onLine === false ||
      !/^\/desktop\/[a-f0-9]{32}\/(?:index\.html)?$/.test(location.pathname) ||
      !document.querySelector('meta[name="lightos-version"]') ||
      document.querySelector('meta[name="lazycat-managed-desktop"][content="launch"]')) return;
  const {source, standby} = desktopPreferences();
  const url = openingDesktopURL(source, standby);
  const started = performance.now();
  try {
    return { started, socket: new WebSocket(url) };
  } catch { return; } // The normal client handles connection errors and retry.
}

const root = createRoot(document.getElementById("root")!);
const opening = initialConnection();
if (opening) {
  try {
    // The committed client claims the socket in its layout microtask. No
    // WebSocket events can run before that microtask, so no frame queue or
    // replay of unverified pixels is needed.
    flushSync(() => root.render(<App opening={opening} />));
  } finally {
    queueMicrotask(() => {
      opening.socket?.close();
      opening.socket = undefined;
    });
  }
} else root.render(<App />);
