import { createRecovery } from "./recovery";
import type { ClientOptions } from "./types";

interface ConnectionHooks {
  opening: ClientOptions["opening"];
  url(): URL;
  ready(): boolean;
  destroyed(): boolean;
  reset(): void;
  controls(): void;
  status(value: string): void;
  message(value: string): void;
  state(value: string): void;
  label(): string;
  mark(stage: string, at?: number): void;
  discover(): void;
  json(data: string): void;
  binary(data: ArrayBuffer): void;
  warmRetry(started: number): void;
  offline(): void;
}

// The control socket owns readiness and release timeouts. Its identity is the
// guard for every callback. Media generations are handled by the renderer.
export function createDesktopConnection(hooks: ConnectionHooks) {
  let socket: WebSocket | null = null;
  let releasingSocket: WebSocket | null = null;
  let takeoverRequested = false;
  let switching = false;
  type Timeout = ReturnType<typeof setTimeout>;
  let readiness: Timeout | null = null;
  let closing: Timeout | null = null;

  const recovery = createRecovery({
    wanted: () => connection.wanted && !hooks.destroyed(),
    connected: () => socket !== null,
    connect, warmRetry: hooks.warmRetry, offline: hooks.offline,
    state: hooks.state, changed: hooks.controls,
    unavailable() {
      connection.wanted = false;
      hooks.message("Remote access is unavailable. Check your sign-in and device permissions.");
      hooks.reset();
    },
  });

  function clearReadiness() {
    if (readiness !== null) clearTimeout(readiness);
    readiness = null;
  }

  function clearTimers() {
    clearReadiness();
    if (closing !== null) clearTimeout(closing);
    closing = null;
  }

  function detach(current: WebSocket) {
    clearTimers();
    current.onopen = current.onmessage = current.onerror = current.onclose = null;
    socket = releasingSocket = null;
  }

  function waitForClose(current: WebSocket) {
    // A lost Close must not turn a desktop switch into a takeover. Only
    // ordinary transport failures are eligible for an automatic retry.
    if (!connection.wanted || current !== socket || closing !== null) return;
    closing = setTimeout(() => {
      closing = null;
      if (current !== socket) return;
      detach(current);
      current.close(4000, "Control release timeout");
      connection.connectedAt = null;
      const releaseTimedOut = switching;
      switching = false;
      if (releaseTimedOut) connection.wanted = false;
      connection.failure = releaseTimedOut
        ? "Previous connection did not close within 3 seconds. Reconnect or select another desktop."
        : "Connection close timed out; retrying.";
      hooks.reset();
      hooks.state("Disconnected");
      hooks.status(connection.failure);
      hooks.message(connection.failure);
      if (!releaseTimedOut) recovery.schedule();
    }, 3000);
  }

  // The peer can echo our close frame. Reserve 4001 for host-initiated takeover.
  function close(current: WebSocket, code: 1000 | 4000 | 4002 | 4003 = 1000, reason = "") {
    waitForClose(current);
    current.close(code, reason);
  }

  function completeRelease(current: WebSocket) {
    if (current !== socket || current !== releasingSocket || !switching) return;
    detach(current);
    switching = false;
    current.close(1000, "Switch desktop");
    hooks.controls();
    connect();
  }

  function switchDesktop(canRelease: boolean, select: () => void) {
    const pending = socket !== null && releasingSocket === socket;
    if (connection.failure) connection.wanted = true;
    connection.failure = "";
    switching = socket !== null;
    clearReadiness();
    recovery.clear();
    select();
    if (socket && canRelease) {
      releasingSocket = socket;
      waitForClose(socket);
      socket.send(JSON.stringify({ type: "disconnect" }));
    } else if (socket && !pending) close(socket, 1000, "Switch desktop");
    else connect();
  }

  function armReadinessTimeout(current: WebSocket, delay: number) {
    clearReadiness();
    readiness = setTimeout(() => {
      readiness = null;
      if (socket !== current || hooks.ready()) return;
      if (connection.initializing && !recovery.interruption) connection.wanted = false;
      connection.failure = connection.initializing
        ? "Desktop initialization timed out. Reconnect to try again."
        : "Desktop readiness timed out; reconnecting.";
      hooks.message(connection.failure);
      hooks.status(`${hooks.label()}连接超时，可切回虚拟桌面。`);
      close(current, 4000, "Readiness timeout");
      hooks.reset();
    }, delay);
  }

  function connect() {
    if (!connection.wanted || hooks.destroyed() || socket || recovery.pending) return;
    if (navigator.onLine === false) { hooks.state("Waiting for network"); return; }
    hooks.state("Connecting");
    const url = hooks.url();
    const takingOver = takeoverRequested;
    takeoverRequested = false; // A retry cannot evict another window without fresh consent.
    if (takingOver) url.searchParams.set("takeover", "true");
    let current: WebSocket;
    const { opening } = hooks;
    try {
      if (opening?.socket && opening.socket.url === url.href && opening.socket.readyState === WebSocket.CONNECTING) {
        current = opening.socket;
        opening.socket = undefined;
        hooks.mark("connect", opening.started);
      } else {
        hooks.mark("connect");
        current = new WebSocket(url);
      }
    } catch (error) {
      connection.failure = `Could not connect: ${error instanceof Error ? error.message : String(error)}`;
      hooks.message(connection.failure);
      recovery.schedule();
      return;
    }
    socket = current;
    armReadinessTimeout(current, takingOver ? 30000 : 15000);
    current.binaryType = "arraybuffer";
    const active = () => current === socket && connection.wanted && !hooks.destroyed();
    current.onopen = () => {
      if (!active()) { current.close(); return; }
      hooks.mark("open");
      hooks.state("Waiting for desktop");
      hooks.message("Connected; waiting for server readiness.");
    };
    current.onmessage = ({ data }) => {
      if (!active()) return;
      connection.lastActivity = performance.now();
      if (switching) {
        if (typeof data === "string") {
          try {
            const type = JSON.parse(data)?.type;
            if (type === "released") completeRelease(current);
            else if (type === "controller_busy" || type === "controller_replaced") hooks.json(data);
          } catch {}
        }
        return;
      }
      if (typeof data === "string") hooks.json(data);
      else if (data instanceof ArrayBuffer && data.byteLength > 1) hooks.binary(data);
    };
    current.onerror = () => {
      if (!active() || switching) return;
      hooks.status(`${hooks.label()}连接失败，请检查会话是否可用，或切回虚拟桌面。`);
      connection.failure ||= "Connection failed. Check browser authentication, server availability, or another active controller.";
      hooks.message(connection.failure);
      close(current);
    };
    current.onclose = (event) => {
      if (current !== socket) return;
      // A host may close before its controller_replaced message arrives.
      if (connection.wanted && event.code === 4001 &&
          (event.reason === "Controller replaced" || (!event.reason && closing === null))) {
        hooks.json('{"type":"controller_replaced"}');
      }
      detach(current);
      if (connection.connectedAt !== null && performance.now() - connection.connectedAt >= 10_000) recovery.stable();
      connection.connectedAt = null;
      if (connection.initializing && !hooks.ready() && !switching && !recovery.interruption) {
        connection.wanted = false;
        connection.failure ||= "Desktop initialization stopped. Reconnect to try again.";
        hooks.message(connection.failure);
        hooks.status(connection.failure);
      }
      hooks.reset();
      hooks.state("Disconnected");
      if (switching) {
        switching = false;
        hooks.controls();
        connect();
      } else if (connection.wanted) recovery.schedule();
      else hooks.discover();
    };
  }

  function stop() {
    connection.wanted = false;
    takeoverRequested = false;
    switching = false;
    releasingSocket = null;
    recovery.clear();
    clearTimers();
  }

  const connection = {
    wanted: false,
    failure: "",
    initializing: false,
    lastActivity: 0,
    connectedAt: null as number | null,
    get socket() { return socket; },
    get switching() { return switching; },
    connect, close, armReadinessTimeout, recovery, switchDesktop, stop,
    ready() {
      clearReadiness();
      connection.connectedAt = performance.now();
    },
    reconnect(takeover: boolean) {
      takeoverRequested = takeover;
      recovery.clear();
      connection.wanted = true;
      connection.failure = "";
      hooks.controls();
      if (socket) close(socket, 1000, "Reconnect");
      else connect();
    },
    dispose() {
      stop();
      if (socket) detach(socket);
    },
  };
  return connection;
}
