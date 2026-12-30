import { useEffect, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { managedDesktopID } from "./recovery";
import type { ControlState } from "./types";
import type { DesktopToolTab } from "./DesktopToolbar";

interface Device {
  id: string;
  managed: boolean;
  online: boolean;
  access_enabled: boolean;
  windows_consent?: boolean;
  ordinary_desktop?: boolean;
  windows_maintenance?: string;
  can_install: boolean;
  update_available: boolean;
  available_version: string;
  deployment?: { stage?: string; progress?: number };
}

async function device(id: string, signal: AbortSignal): Promise<Device> {
  const response = await fetch("/api/targets?kind=device", {
    cache: "no-store", redirect: "error", signal: AbortSignal.any([signal, AbortSignal.timeout(8000)]),
  });
  if (!response.ok) throw Error();
  const { targets } = await response.json();
  const host = targets.find((item: Device) => item.id === id);
  if (!host?.managed || !host.online || !host.access_enabled) throw Error();
  return host;
}

async function control(id: string, action: "update-confirmed" | "connect-ordinary" | "connect", signal: AbortSignal) {
  const deadline = Date.now() + 4000;
  for (;;) {
    const response = await fetch("/api/hosts/" + id + "/" + action, {
      method: "POST", headers: { "Content-Type": "application/json" }, body: "{}",
      redirect: "error", signal: AbortSignal.any([signal, AbortSignal.timeout(16000)]),
    });
    const reply = await response.json();
    if (response.ok && reply.accepted) return;
    // The relay can still be finishing the previous socket's close handshake.
    if (action !== "connect-ordinary" || reply.error !== "desktop_control_busy" || Date.now() >= deadline) throw Error();
    await new Promise(resolve => setTimeout(resolve, 250));
  }
}

// Keep the operation alive across drawer closes. Suspend ordinary recovery
// during installation so a retry cannot reopen the old relay mid-switch.
export function useDesktopSetup(tab: DesktopToolTab | null, controls: ControlState,
  client: RefObject<{ disconnect(): void } | null>, resume: () => void) {
  const { t } = useTranslation();
  const id = managedDesktopID();
  const files = tab === "files" && controls.ready && !controls.clipboardLocked && !controls.fileSession;
  // A missing device on a capable host still has an audio session. Offer
  // the switch only for managed Windows relays that lack the channel.
  const windowsAudio = tab === "display" && controls.legacyWindowsAudio && !!id;
  const macAudio = tab === "display" && !!controls.retryMacAudio;
  const [target, setTarget] = useState<Device>();
  const [attempt, retry] = useState(0);
  const [failure, setFailure] = useState<DesktopToolTab | null>(null);
  const failed = failure !== null && failure === tab;
  const [progress, setProgress] = useState("");
  const operation = useRef<AbortController | null>(null);
  const check = (files || windowsAudio || (macAudio && !!id)) && !progress;

  useEffect(() => {
    if (!check || !id) return;
    const request = new AbortController();
    setTarget(undefined);
    device(id, request.signal).then(host => {
      if (!request.signal.aborted) setTarget(host);
    }).catch(() => { if (!request.signal.aborted) setFailure(tab); });
    return () => request.abort();
  }, [check, id, attempt, tab]);
  useEffect(() => () => operation.current?.abort(), []);
  useEffect(() => {
    if ((failure === "files" && controls.fileSession) || (failure === "display" && controls.audioAvailable)) setFailure(null);
  }, [controls.fileSession, controls.audioAvailable, failure]);

  // An older service says nothing about the PC runtime's file support.
  // Try the installed desktop first, then trust its own ready message.
  const relay = target?.windows_consent;
  const update = (files || macAudio) && !relay && target?.update_available;
  async function enable() {
    const current = client.current;
    if (!current || !target || !id || (!files && !windowsAudio && !macAudio) || operation.current) return;
    if (macAudio && (!update || !target.can_install)) return;
    if (windowsAudio && (!relay || !target.ordinary_desktop || !window.confirm(t("audioReconnectConfirm")))) return;
    if (update && !window.confirm(t("filesConfirmUpdate", { version: target.available_version }))) return;
    const request = new AbortController();
    operation.current = request;
    const signal = AbortSignal.any([request.signal, AbortSignal.timeout(180000)]);
    setFailure(null);
    current.disconnect();
    try {
      if (update) {
        setProgress(t("filesUpdating"));
        await control(id, "update-confirmed", signal);
        for (;;) {
          await new Promise(resolve => setTimeout(resolve, 1000));
          const host = await device(id, signal);
          const stage = host.deployment?.stage;
          if (stage === "failed") throw Error();
          if (!host.update_available && (!stage || stage === "idle" || stage === "completed")) break;
          setProgress(t("filesUpdating") + " " + (host.deployment?.progress ?? 0) + "%");
        }
      }
      setProgress(t("retrying"));
      await control(id, relay ? "connect-ordinary" : "connect", signal);
    } catch {
      if (!request.signal.aborted) setFailure(tab);
    } finally {
      operation.current = null;
      if (!request.signal.aborted && current === client.current) {
        setProgress("");
        resume();
      }
    }
  }

  let panel = null;
  if (progress) {
    panel = <p className="desktop-drawer-hint" role="status">{progress}</p>;
  } else if (files) {
    const blocked = relay && !target.ordinary_desktop;
    const hint = !id ? "filesStandalone" : !target ? "fileLoading" : blocked ? "filesUnlock"
      : update && !target.can_install ? "filesPCUpdate" : relay ? "filesSwitchHint"
      : update ? "filesRuntimeHint" : "filesSettingsHint";
    panel = <section className="file-setup desktop-drawer-rows">
      {failed && <p role="alert">{t("filesSetupFailed")}</p>}
      {(!failed || target) && <p role="status">{t(hint)}</p>}
      {!blocked && (relay || update && target?.can_install) &&
        <button type="button" className="recovery-primary" onClick={enable}>{t(update ? "filesUpdate" : "filesSwitch")}</button>}
      {(failed && !target || blocked) && <button type="button" onClick={() => { setFailure(null); retry(n => n + 1); }}>{t("retryNow")}</button>}
      {id && <>
        {target?.windows_maintenance === "refresh" && <p>{t("filesServiceHint")}</p>}
        <a href={"/#settings-" + id} target="_blank" rel="noopener">{t("filesSettings")}</a>
      </>}
      {!id && <button type="button" onClick={() => location.reload()}>{t("reconnectDesktop")}</button>}
    </section>;
  }
  const audioAction = windowsAudio && relay && target.ordinary_desktop
    ? {label: t("audioReconnect"), run: enable}
    : macAudio && update && target.can_install
      ? {label: t("audioUpdate"), run: enable}
      : macAudio ? {label: t("audioRetry"), run: () => {
        if (window.confirm(t("macAudioConfirm"))) controls.retryMacAudio?.();
      }} : undefined;
  const audioNotice = progress || ((windowsAudio || macAudio) && failed ? t("audioReconnectFailed")
    : windowsAudio && relay && !target.ordinary_desktop ? t("audioDesktopUnavailable") : "");
  return { panel, progress, audioAction, audioNotice };
}
