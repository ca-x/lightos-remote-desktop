// The manager and viewer can share one document. Keep a single owner of
// the host button so a delayed update cannot undo navigation.
(() => {
  const handler = () => window.webkit?.messageHandlers?.SetCloseBtnShowStatus;
  if (window.syncRemoteCloseButton || (!navigator.userAgent.includes("Lazycat_103") && !handler())) return;
  const manager = document.currentScript?.hasAttribute("data-manager");
  let timer;
  const apply = () => {
    if (document.hidden) return;
    const managerPage = manager === true && !location.pathname.startsWith("/desktop/");
    const visible = managerPage && !document.querySelector("dialog[open]");
    const button = handler();
    if (!button?.postMessage) return;
    // Keep the list's layout steady underneath a modal as in LightOS.
    document.documentElement.classList.toggle("native-close-host", managerPage);
    try {
      Promise.resolve(button.postMessage({ params: [visible] })).catch(() => {});
    } catch { /* The native view may already have been dismissed. */ }
  };
  const sync = () => {
    clearTimeout(timer);
    if (document.hidden) return;
    apply();
    // The iOS host can reset its controls after navigation or foregrounding.
    timer = setTimeout(apply, 250);
  };
  window.syncRemoteCloseButton = sync;
  window.addEventListener("pageshow", sync);
  window.addEventListener("focus", sync);
  window.addEventListener("popstate", sync);
  window.addEventListener("pagehide", () => clearTimeout(timer));
  document.addEventListener("visibilitychange", sync);
  const observeDialogs = () => {
    if (manager) {
      const observer = new MutationObserver(sync);
      for (const dialog of document.querySelectorAll("dialog")) {
        observer.observe(dialog, { attributes: true, attributeFilter: ["open"] });
      }
    }
    sync();
  };
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", observeDialogs, { once: true });
    sync();
  } else observeDialogs();
})();
