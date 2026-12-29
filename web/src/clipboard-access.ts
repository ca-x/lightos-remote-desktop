// Clipboard permissions belong to this browser, independent of the account
// preference. A successful remote write says nothing about local read access.
export type ClipboardAccessStatus = AccessIssue | "clipboardInsecure" | "clipboardUnavailable" | "clipboardNoWrite" | "clipboardTextOnly" | "clipboardLimited";
type AccessIssue = "clipboardPermission" | "clipboardBlocked" | "clipboardGesture" |
  "clipboardWriteBlocked" | "clipboardAccessFailed" | "clipboardRequesting";

export function clipboardAccess(changed: (resetBaseline: boolean) => void, signal?: AbortSignal) {
  let read: PermissionStatus | null = null;
  let write: PermissionStatus | null = null;
  let readIssue: AccessIssue | undefined;
  let writeIssue: AccessIssue | undefined;
  let requesting = false;
  let gestureGranted = false;
  let checked = false;

  const readable = () => !!(navigator.clipboard?.read || navigator.clipboard?.readText);
  const canRead = () => readable() && !requesting && !readIssue &&
    (read ? read.state === "granted" : gestureGranted);
  const granted = () => readable() && !requesting && read?.state === "granted";
  const canPoll = () => granted() && !readIssue;
  function status(enabled: boolean, images: boolean): ClipboardAccessStatus | undefined {
    if (globalThis.isSecureContext === false) return "clipboardInsecure";
    if (!readable()) return "clipboardUnavailable";
    if (requesting) return "clipboardRequesting";
    if (readIssue) return readIssue;
    if (read?.state === "denied") return "clipboardBlocked";
    if (enabled && checked && !canRead()) return "clipboardPermission";
    if (!navigator.clipboard?.writeText && (!navigator.clipboard?.write || typeof ClipboardItem === "undefined")) return "clipboardNoWrite";
    if (writeIssue || (enabled && write?.state === "denied")) return writeIssue ?? "clipboardWriteBlocked";
    if (enabled && !read && gestureGranted) return "clipboardLimited";
    if (!images || !navigator.clipboard.read || !navigator.clipboard.write || typeof ClipboardItem === "undefined" ||
        ClipboardItem.supports?.("image/png") === false) return "clipboardTextOnly";
  }

  async function query(name: string) {
    try { return await navigator.permissions?.query({name: name as PermissionName}) ?? null; }
    catch { return null; } // WebKit and some embedded views require a gesture.
  }
  async function observe() {
    if (!readable()) return;
    [read, write] = await Promise.all([query("clipboard-read"), query("clipboard-write")]);
    if (signal?.aborted) return;
    checked = true;
    read?.addEventListener?.("change", () => {
      gestureGranted = false;
      readIssue = undefined;
      changed(true);
    }, {signal});
    write?.addEventListener?.("change", () => {
      writeIssue = undefined;
      changed(false);
    }, {signal});
    changed(true);
  }
  function failed(direction: "read" | "write", error: unknown) {
    const blocked = error instanceof Error && ["NotAllowedError", "SecurityError"].includes(error.name);
    if (direction === "write") {
      writeIssue = blocked || write?.state === "denied" ? "clipboardWriteBlocked" : "clipboardAccessFailed";
    } else {
      readIssue = !blocked ? "clipboardAccessFailed" :
        read?.state === "denied" ? "clipboardBlocked" : "clipboardGesture";
      gestureGranted = false;
    }
    // A focused-document check can fail while the permission itself is still
    // granted. Keep the old comparison key until a real permission transition.
    changed(direction === "read" && !granted());
  }
  function succeeded(direction: "read" | "write") {
    if (direction === "write" && writeIssue) { writeIssue = undefined; changed(false); }
    if (direction === "read" && (readIssue || (!read && !gestureGranted))) {
      readIssue = undefined;
      gestureGranted = true;
      changed(!granted());
    }
  }
  async function request(baseline: () => Promise<void>) {
    if (requesting || !readable() || signal?.aborted) return;
    const canReadBeforeRequest = canRead();
    requesting = true;
    changed(false);
    try {
      // Stay in the click gesture. Never write test data or send the existing
      // selection when asking for permission.
      if ((writeIssue || write?.state === "denied") && canReadBeforeRequest) {
        // A write probe would overwrite the user's clipboard. Re-check the
        // site permission and let the next real copy do the write.
        if ((await query("clipboard-write"))?.state !== "denied") writeIssue = undefined;
        return;
      }
      await baseline();
      gestureGranted = true;
      readIssue = undefined;
      if (write?.state === "granted") writeIssue = undefined;
    } catch (error) {
      if (!signal?.aborted) failed("read", error);
    } finally {
      requesting = false;
      if (!signal?.aborted) changed(false);
    }
  }
  return {observe, status, canRead, canPoll, granted, request, failed, succeeded};
}
