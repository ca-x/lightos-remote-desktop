// Only one retry timer and one managed-host launch may be active. A manual
// switch or stop aborts the launch so its response cannot reopen an old host.
interface RecoveryHooks {
  wanted(): boolean;
  connected(): boolean;
  connect(): void;
  warmRetry(started: number): void;
  offline(): void;
  unavailable(): void;
  state(value: string): void;
  changed(): void;
}

export function managedDesktopID() {
  return document.querySelector?.('meta[name="lazycat-managed-desktop"]')
    && location.pathname.match(/^\/desktop\/([a-f0-9]{32})\//)?.[1];
}

export function createRecovery(hooks: RecoveryHooks) {
  let retryTimer: ReturnType<typeof setTimeout> | null = null;
  let retries = 0;
  let interruption = 0;
  let failures = 0;
  let retryAt = 0;
  let relaunch: AbortController | null = null;
  const managedID = managedDesktopID();

  function cancelRetry() {
    if (retryTimer !== null) clearTimeout(retryTimer);
    retryTimer = null;
    retryAt = 0;
  }

  function clear() {
    cancelRetry();
    relaunch?.abort();
    relaunch = null;
    retries = failures = interruption = 0;
  }

  async function retry() {
    if (!hooks.wanted() || hooks.connected() || relaunch) return;
    cancelRetry();
    hooks.warmRetry(interruption);
    hooks.changed();
    // A managed host may have rebooted and registered its agent without
    // starting the desktop service. Try the warm socket once before launch.
    const startHost = !failures && document.querySelector?.('meta[name="lazycat-managed-desktop"]')?.getAttribute("content") === "launch";
    if (managedID && (failures >= 2 || startHost) && navigator.onLine !== false) {
      const request = new AbortController();
      relaunch = request;
      const deadline = setTimeout(() => request.abort(), 15000);
      try {
        const response = await fetch("/api/hosts/"+managedID+"/connect", {
          method: "POST", headers: {"Content-Type":"application/json"}, body:"{}", signal:request.signal,
        });
        if (request !== relaunch) return;
        if (response.redirected || response.status === 401 || response.status === 403) {
          hooks.unavailable();
          return;
        }
        if (!response.ok) { schedule(); return; }
      } catch {
        if (request === relaunch) schedule();
        return;
      } finally {
        clearTimeout(deadline);
        if (request === relaunch) relaunch = null;
      }
    }
    hooks.connect();
  }

  function schedule() {
    if (!hooks.wanted() || retryTimer !== null) return;
    if (navigator.onLine === false) {
      hooks.offline();
      hooks.state("Waiting for network");
      return;
    }
    interruption ||= Date.now();
    failures++;
    // During a short host restart a missed attempt must not add a full
    // 30 seconds after the device is back online. Keep prolonged outages
    // and standalone connections on the usual exponential backoff.
    const cap = managedID && Date.now() - interruption < 120_000 ? 4000 : 30_000;
    const base = Math.min(cap, 500 * 2 ** Math.min(retries++, 6));
    const delay = Math.round(Math.min(cap, base * (0.8 + Math.random() * 0.4)));
    hooks.state(`Reconnecting in ${delay / 1000}s`);
    retryAt = Date.now() + delay;
    retryTimer = setTimeout(retry, delay);
    hooks.changed();
  }

  return {
    managedID, retry, schedule, clear,
    get pending() { return retryTimer !== null; },
    get interruption() { return interruption; },
    get failures() { return failures; },
    get retryAt() { return retryAt; },
    stable() { retries = 0; },
  };
}
