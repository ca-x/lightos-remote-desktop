// The manager authenticates each connection. Only share plain text or PNG,
// never clipboard HTML, files, key events or an account identifier.
export type SharedSelection = string | Blob;
export type ClipboardState = {
  enabled: boolean;
  available: boolean;
  connection?: "clipboardUnsupported" | "clipboardReconnecting" | "clipboardRelayRetry";
  access?: import("./clipboard-access").ClipboardAccessStatus;
  requestAccess?: () => void;
};

export function clipboardRelay(
  state: (enabled: boolean, available: boolean) => void,
  receive: (value: SharedSelection) => void,
) {
  const managed = !!document.querySelector?.('meta[name="lazycat-controls"],meta[name="lightos-clipboard-sync"]');
  // Only independent viewers use a local choice. Account sessions wait for
  // the relay so an explicit opt-out never starts sharing during connection.
  const localKey = "lightos-desktop-clipboard-sync";
  let standaloneEnabled = true;
  if (!managed) {
    try { standaloneEnabled = localStorage.getItem(localKey) !== "off"; } catch { /* Keep the page default. */ }
  }
  let link: WebSocket | null = null;
  let retry: ReturnType<typeof setTimeout> | undefined;
  let handshake: ReturnType<typeof setTimeout> | undefined;
  let enabled = false;
  let delay = 500;
  function update(on: boolean, available: boolean) {
    enabled = on;
    state(on, available);
  }
  function open() {
    if (!managed) { update(standaloneEnabled, true); return; }
    const url = new URL("/api/clipboard-sync", location.href);
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    const ws = link = new WebSocket(url);
    ws.binaryType = "arraybuffer";
    handshake = setTimeout(() => { if (ws === link) ws.close(); }, 10000);
    ws.onmessage = event => {
      if (ws !== link) return;
      delay = 500;
      if (event.data === "on" || event.data === "off") {
        clearTimeout(handshake);
        update(event.data === "on", true);
        return;
      }
      if (!enabled || !(event.data instanceof ArrayBuffer)) return;
      const bytes = new Uint8Array(event.data);
      if (bytes[0] === 1) receive(new TextDecoder().decode(bytes.subarray(1)));
      if (bytes[0] === 2) receive(new Blob([bytes.subarray(1)], {type:"image/png"}));
    };
    ws.onclose = () => {
      if (ws !== link) return;
      clearTimeout(handshake);
      link = null;
      update(false, false);
      retry = setTimeout(open, delay);
      delay = Math.min(10000, delay * 2);
    };
  }
  function close() {
    clearTimeout(retry);
    clearTimeout(handshake);
    const current = link;
    link = null;
    current?.close();
    update(false, false);
  }
  return {
    open, close,
    set(on: boolean) {
      if (!managed) {
        standaloneEnabled = on;
        try { localStorage.setItem(localKey, on ? "on" : "off"); } catch { /* Keep the choice on reconnect. */ }
        update(on, true);
        return;
      }
      if (link?.readyState !== WebSocket.OPEN) return;
      if (!on) update(false, true);
      link.send(on ? "on" : "off");
    },
    publish(value: SharedSelection) {
      if (!enabled || link?.readyState !== WebSocket.OPEN) return;
      const text = typeof value === "string";
      const data = new Blob([new Uint8Array([text ? 1 : 2]), value]);
      if (data.size <= 1 || data.size > (text ? 65536 : 8388608) + 1 || link.bufferedAmount > 8388608) return;
      link.send(data);
    },
  };
}
