import "../../manager/web/ios-close-button.js";
import { createRoot } from "react-dom/client";
import App from "./App";
import "./i18n";
import "./style.css";
import { animateConnection } from "../../manager/web/connecting.js";
import { loadLightOSPreferences } from "./preferences";

function render() { createRoot(document.getElementById("root")!).render(<App />); }

if (location.pathname.startsWith("/remote-desktop/") && document.querySelector("[data-lightos-remote-desktop-title]")) {
  const loading = document.createElement("div");
  loading.className = "session-loading";
  const spinner = document.createElement("canvas");
  loading.append(spinner);
  document.getElementById("root")!.append(loading);
  const stop = animateConnection(spinner);
  void loadLightOSPreferences().then(() => { stop(); render(); });
} else render();
