import "../../manager/web/ios-close-button.js";
import { createRoot } from "react-dom/client";
import App from "./App";
import "./i18n";
import "./style.css";
import { loadLightOSPreferences } from "./preferences";

if (location.pathname.startsWith("/remote-desktop/") && document.querySelector("[data-lightos-remote-desktop-title]")) {
  loadLightOSPreferences();
}
createRoot(document.getElementById("root")!).render(<App />);
