import { DesktopToolbar, Toggle, type DesktopToolTab } from "./DesktopToolbar";
import { useDesktopSetup } from "./DesktopSetup";
import { flushSync } from "react-dom";
import { useEffect, useLayoutEffect, useRef, useState, type MouseEventHandler, type ReactNode } from "react";
import { Dialog, DialogBackdrop, DialogDescription, DialogPanel, DialogTitle } from "@headlessui/react";
import { Shrink, Smartphone, X } from "lucide-react";
import logo from "./assets/logo.webp?inline";
import { useTranslation } from "react-i18next";
import { MeterContext, ConnectionOverlay } from "./PerformanceMeter";
import { connectionOverlayKey, readConnectionOverlay, saveConnectionOverlay } from "./preferences";
import { createClient } from "./client";
import "../../manager/web/connection.css";
import { animateConnection } from "../../manager/web/connecting.js";
import { readShortcuts, ShortcutSettings } from "./ShortcutSettings";
import { ControlDock, initialPanel, type Panel } from "./ControlDock";
import { DockSettings, ModePicker, Picker, Switch, TouchOptions, sizes, useSettingsSection } from "./ControlSettings";
import { defaultWindowMode, isMobilePlatform } from "./platform";
import { useAutoRefresh } from "./use-auto-refresh";
import { Select } from "./Select";
import { Scrollbars, ScrollTextarea } from "./ScrollArea";
import type { ClipboardState } from "./clipboard-relay";
import type { ClientOptions, ControlState, MeterListeners, SessionView } from "./types";
import i18n, { translateClient } from "./i18n";
import { videoTransports, streamStrategies, type StreamStrategy, watchControlPreferences, shortcutKey, shortcutBarKey, readTouchPreferences, touchKey, lightBookKey, lightBookModes, trackpadTypeKey, trackpadTypes, languageKey, languages, readPreference, resolveLanguage, savePreference, screenControlKey, screenControlModes, type LanguagePreference, type ScreenControlMode } from "./preferences";

const strategyLabels = {
  auto: "automatic", quality_first: "qualityFirst", refresh_first: "refreshFirst", data_saver: "dataSaver",
} as const satisfies Record<StreamStrategy, string>;

const initialControls: ControlState = {
  ready: false, wanted: true, audioAvailable: false, audioEnabled: false,
  resizeAvailable: true, desktopMode: "virtual", switchingDesktop: false,
  refreshingDesktops: false, choices: [], outputs: [],
};

const initialView: SessionView = { mode: defaultWindowMode(), fullscreen: false, strategy: "auto", transport: "auto", width: 1280, height: 720, keyboardCaptured: false, version: "", output: "" };

function ReconnectPanel({ deadline, home, leave, retry }: { deadline:number; home:string; leave:MouseEventHandler<HTMLAnchorElement>; retry:()=>void }) {
  const { t } = useTranslation();
  const [now,setNow] = useState(Date.now);
  useEffect(() => {
    if (!deadline) return;
    setNow(Date.now());
    const id = window.setInterval(()=>setNow(Date.now()), 500);
    return ()=>window.clearInterval(id);
  }, [deadline]);
  const seconds = Math.max(0, Math.ceil((deadline-now)/1000));
  return <div className="session-interruption">
    <section className="reconnect-card" aria-labelledby="reconnect-title" role="dialog">
      <h1 id="reconnect-title">{t("connectionLost")}</h1>
      <p>{t("connectionLostHint")}</p>
      <div role="status" aria-live="off">{seconds ? t("nextRetry",{seconds}) : t("retrying")}</div>
      <nav><a href={home} onClick={leave}>{t("returnHome")}</a><button type="button" disabled={!seconds} onClick={retry}>{t("retryNow")}</button></nav>
    </section>
  </div>;
}

type AppProps = Pick<ClientOptions, "opening">;

function SettingsGroup({ mobile, title, id, className = "", hidden, children }: {
  mobile: boolean; title?: string; id?: string; className?: string; hidden?: boolean; children: ReactNode;
}) {
  // Switching the control layout must not replace any client-bound controls.
  return <section id={id} hidden={hidden} className={`${mobile ? "settings-section" : "desktop-drawer-group"} ${className}`} aria-label={title}>
    {title && <h3>{title}</h3>}
    <div className={mobile ? "mobile-settings-rows" : "desktop-drawer-rows"}>{children}</div>
  </section>;
}

function ClipboardNotice({controls, state}: {controls: ControlState; state: ClipboardState}) {
  const {t} = useTranslation();
  const blocked = controls.authorizationPending ? "clipboardAwaitAuthorization"
    : controls.protectedDesktop ? "clipboardProtected"
    : controls.switchingDesktop ? "clipboardSwitching"
    : controls.clipboardLocked ? "clipboardLocked"
    : !controls.wanted ? "clipboardDisconnected"
    : !controls.ready ? "clipboardConnecting"
    : undefined;
  const connection = blocked ?? (controls.remoteClipboardUnavailable ? "clipboardRemoteUnavailable"
    : state.connection ?? (!state.available ? "clipboardConnecting" : undefined));
  const access = blocked || (connection && state.access === "clipboardTextOnly") ? undefined : state.access;
  if (!connection && !access) return null;
  const request = access === "clipboardPermission" || access === "clipboardGesture";
  const retry = access === "clipboardBlocked" || access === "clipboardAccessFailed" || access === "clipboardWriteBlocked";
  return <div role="status" className="clipboard-notice">
    {connection && <span>{t(connection)}</span>}
    {access && <span>{t(access)}</span>}
    {(request || retry) && <button type="button" onClick={state.requestAccess}>
      {t(request ? "clipboardAllow" : "clipboardRetry")}
    </button>}
  </div>;
}

function Workspace({opening}: AppProps) {
  const viewport = useRef<HTMLElement>(null);
  const utilityScroll = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const [meters] = useState<MeterListeners>(() => ({ overlay: new Set(), details: new Set() }));
  const [showOverlay, setShowOverlay] = useState(readConnectionOverlay);
  function toggleOverlay() {
    saveConnectionOverlay(!showOverlay);
    setShowOverlay(!showOverlay);
  }
  const [desktopTab, setDesktopTab] = useState<DesktopToolTab>("display");
  const [utility, setUtility] = useState<"clipboard" | "keyboard" | null>(null);
  const [view, setView] = useState(initialView);
  const [status, setStatus] = useState<Record<string, string>>({});
  const close = (focusable?: HTMLElement) => { setOpen(false); setEditingShortcuts(false); focusable?.focus({ preventScroll: true }); };
  const { t } = useTranslation();
  const [controls, setControls] = useState(initialControls);
  const [clipboardState, setClipboardState] = useState<ClipboardState>({enabled:false, available:false});
  const clipboardLocked = !controls.ready || controls.clipboardLocked;
  const syncDisabled = clipboardLocked || !clipboardState.available;
  const pasteUnavailable = clipboardState.access === "clipboardInsecure" || clipboardState.access === "clipboardUnavailable";
  const toggleClipboard = () => lifecycle.current?.setClipboardSync(!clipboardState.enabled);
  const [leaving, setLeaving] = useState(false);
  const [showProtectedNotice, setShowProtectedNotice] = useState(false);
  const [ownership, setOwnership] = useState<"busy" | "replaced" | "unavailable" | null>(null);
  const [takeoverOpen, setTakeoverOpen] = useState(false);
  const [language, setLanguage] = useState<LanguagePreference>(() => readPreference(languageKey, languages, "system"));
  const mobile = isMobilePlatform();
  const [landscape, setLandscape] = useState(false);
  const showDeck = mobile && !landscape;
  const drawerMode = !showDeck;
  const [landscapeShortcuts, setLandscapeShortcuts] = useState(false);
  const [panel, setPanel] = useState<Panel>(initialPanel);
  const lastPanel = useRef<Panel>(panel);
  const [touch, setTouch] = useState(readTouchPreferences);
  const defaultKeyboard = "off";
  const [shortcuts,setShortcuts] = useState(readShortcuts);
  const [keys,setKeys] = useState(()=>readPreference(shortcutBarKey,["tabs","keys"] as const,"tabs")==="keys");
  const [editingShortcuts,setEditingShortcuts] = useState(false);
  const [syncFailed,setSyncFailed] = useState(false);
  const loader = useRef<HTMLCanvasElement>(null);
  const [securityNotice, setSecurityNotice] = useState<{text: string}>();
  useEffect(() => {
    if (!securityNotice) return;
    const timeout = setTimeout(() => setSecurityNotice(undefined), 4800);
    return () => clearTimeout(timeout);
  }, [securityNotice]);
  const showAfter = controls.recovery?.showAfter;
  const [elapsed,setElapsed] = useState<number>();
  useEffect(()=>{
    if (!showAfter) return;
    const id = setTimeout(()=>setElapsed(showAfter), Math.max(0,showAfter-Date.now()));
    return ()=>clearTimeout(id);
  },[showAfter]);
  const recovery = !leaving && elapsed === showAfter ? controls.recovery : undefined;
  const protectedScreen = !leaving && controls.wanted && controls.protectedDesktop === true;
  useEffect(() => {
    if (!protectedScreen) {
      setShowProtectedNotice(false);
      return;
    }
    // Windows can temporarily report a protected desktop on the way to the
    // lock screen. Delay only the explanatory overlay, never pixel or input privacy.
    const id = window.setTimeout(() => setShowProtectedNotice(true), 400);
    return () => window.clearTimeout(id);
  }, [protectedScreen]);
  useEffect(() => {
    const restore = (event: PageTransitionEvent) => { if (event.persisted) setLeaving(false); };
    window.addEventListener("pageshow", restore);
    return () => window.removeEventListener("pageshow", restore);
  }, []);
  const connecting = !leaving && (controls.waitingForFrame ?? !controls.ready) && controls.wanted && !controls.retainedFrame
    && !recovery && !controls.authorizationPending && !controls.protectedDesktop && !controls.reconnectPortal && !ownership;
  useEffect(()=>{
    if (connecting && loader.current) return animateConnection(loader.current);
  },[connecting]);
  useEffect(watchControlPreferences,[]);
  useEffect(()=>{
    const report = (event:Event) => setSyncFailed((event as CustomEvent).detail);
    window.addEventListener("control-sync",report);
    return ()=>window.removeEventListener("control-sync",report);
  },[]);
  const editor = editingShortcuts && <ShortcutSettings items={shortcuts} close={()=>setEditingShortcuts(false)} customPicker={drawerMode}
    syncFailed={syncFailed} change={items=>{
      setShortcuts(items);
      savePreference(shortcutKey,JSON.stringify(items));
    }}/>;
  const [lightBookPreference, setLightBookPreference] = useState(() => readPreference(lightBookKey, lightBookModes, defaultKeyboard));
  const [trackpadType, setTrackpadType] = useState(() => readPreference(trackpadTypeKey, trackpadTypes, "mac"));
  const [screenControl, setScreenControl] = useState(() => readPreference(screenControlKey, screenControlModes, "trackpad"));
  const systemKeyboard = mobile && lightBookPreference === "off";
  const inputState = useRef({ showDeck, screenControl, touch, trackpadType });
  const dismissMobilePanel = useRef<() => boolean>(() => false);
  dismissMobilePanel.current = () => {
    if (editingShortcuts) setEditingShortcuts(false);
    else if (utility) setUtility(null);
    else if (showDeck && panel === "settings") selectPanel("trackpad");
    else return false;
    return true;
  };
  const settingsVisible = showDeck && panel === "settings" && !editor;
  const displayVisible = drawerMode ? open && desktopTab === "display" : settingsVisible;
  const appearanceVisible = drawerMode ? open && desktopTab === "general" : settingsVisible;
  // These controls keep their DOM identity when the mobile dock moves them or
  // when PC tabs are selected. The session client binds to those same nodes.
  const keyboardFields = useSettingsSection(false);
  const clipboardFields = useSettingsSection(!drawerMode);
  const displayFields = useSettingsSection(showDeck);
  const strategyField = useSettingsSection(showDeck);
  const preferences = useSettingsSection(showDeck);
  const about = useSettingsSection(showDeck);
  const lifecycle = useRef<ReturnType<typeof createClient> | null>(null);
  const popover = useRef({ open, close, drawerMode });
  useAutoRefresh(true, () => lifecycle.current?.refreshDesktops() ?? Promise.resolve());
  const managedDesktop = !!document.querySelector('meta[name="lazycat-managed-desktop"]');
  const version = document.querySelector<HTMLMetaElement>('meta[name="lightos-version"]')?.content ?? "";
  useLayoutEffect(() => { popover.current = { open, close, drawerMode }; });

  useLayoutEffect(() => {
    let client: ReturnType<typeof createClient> | null = null;
    // Run once after React commits its persistent controls, before the
    // next paint. A discarded mount must never take the controller lease.
    let cancelled = false;
    queueMicrotask(() => {
      if (cancelled) return;
      client = createClient({
        meters,
        opening,
        translate: translateClient,
        lightBook: inputState.current.showDeck,
        screenControl: inputState.current.screenControl,
        touch: () => inputState.current.touch,
        onLandscape(active) {
          setLandscape(active);
          setLandscapeShortcuts(false);
          setOpen(false);
          setUtility(null);
          setEditingShortcuts(false);
        },
        onControls: setControls,
        onClipboardState: setClipboardState,
        onSecurityNotice: text => setSecurityNotice(text ? { text } : undefined),
        onOwnership(state) {
          setOwnership(state);
          setTakeoverOpen(state === "busy");
          if (state === "busy") { setOpen(false); setUtility(null); }
        },
        onSessionView: setView,
        onStatus: (id, text) => setStatus(current => current[id] === text ? current : { ...current, [id]: text }),
        isToolsOpen: () => popover.current.open,
        dismissMobilePanel: () => dismissMobilePanel.current(),
        onToolsOpen(wanted, focus) {
          const canvas = document.getElementById("desktop");
          if (wanted && !popover.current.drawerMode) return;
          if (wanted && !popover.current.open) setOpen(true);
          else if (!wanted && popover.current.open) popover.current.close(focus ? canvas ?? undefined : undefined);
          if (focus && !wanted) requestAnimationFrame(() => {
            if (lifecycle.current === client) canvas?.focus({ preventScroll: true });
          });
        },
      });
      lifecycle.current = client;
    });
    return () => { cancelled = true; lifecycle.current = null; client?.destroy(); };
  }, []);

  useLayoutEffect(() => {
    // A layout update from another device can hide a held mouse button.
    if (inputState.current.trackpadType !== trackpadType && showDeck && panel === "trackpad") {
      lifecycle.current?.switchLightBookPanel();
    }
    inputState.current = { showDeck, screenControl, touch, trackpadType };
    lifecycle.current?.setLightBook(showDeck);
    lifecycle.current?.setScreenControl(screenControl);
  }, [showDeck, screenControl, touch, trackpadType, panel]);
  useLayoutEffect(() => {
    lifecycle.current?.layoutMobile();
  }, [landscape, showDeck, landscapeShortcuts, systemKeyboard, shortcuts]);

  useEffect(() => {
    if (!showDeck || panel !== "keyboard" || !controls.ready) return;
    if (!systemKeyboard) { lifecycle.current?.showSystemKeyboard(false); return; }
    const resume = () => {
      if (!document.hidden && document.activeElement?.id !== "mobile-input") lifecycle.current?.showSystemKeyboard();
    };
    resume();
    // Restore focus once after a fullscreen exit or a modal focus trap finishes.
    const restore = requestAnimationFrame(resume);
    document.addEventListener("visibilitychange", resume);
    document.addEventListener("fullscreenchange", resume);
    return () => {
      cancelAnimationFrame(restore);
      document.removeEventListener("visibilitychange", resume);
      document.removeEventListener("fullscreenchange", resume);
    };
  }, [showDeck, panel, systemKeyboard, controls.ready]);

  useEffect(() => {
    const apply = () => {
      void i18n.changeLanguage(resolveLanguage(language, navigator.languages ?? [navigator.language]));
      document.documentElement.lang = i18n.language === "zh" ? "zh-CN" : "en";
      const desktopName = document.querySelector<HTMLMetaElement>('meta[name="lightos-desktop-name"]')?.content.trim();
      document.title = desktopName || `LightOS · ${i18n.t("title")}`;
      lifecycle.current?.refreshLanguage();
    };
    apply();
    window.addEventListener("languagechange", apply);
    return () => window.removeEventListener("languagechange", apply);
  }, [language]);

  useEffect(() => {
    const sync = (event: StorageEvent) => {
      if (event.key === connectionOverlayKey || event.key === null) setShowOverlay(readConnectionOverlay());
      if (event.key === languageKey || event.key === null) setLanguage(readPreference(languageKey, languages, "system"));
      if (event.key === shortcutKey || event.key === null) setShortcuts(readShortcuts());
      if (event.key === shortcutBarKey || event.key === null) setKeys(readPreference(shortcutBarKey,["tabs","keys"] as const,"tabs")==="keys");
      if (event.key === screenControlKey || event.key === null) setScreenControl(readPreference(screenControlKey, screenControlModes, "trackpad"));
      if (event.key === touchKey || event.key === null) setTouch(readTouchPreferences());
      if (event.key === trackpadTypeKey || event.key === null) setTrackpadType(readPreference(trackpadTypeKey, trackpadTypes, "mac"));
      if (event.key === lightBookKey || event.key === null) setLightBookPreference(readPreference(lightBookKey, lightBookModes, defaultKeyboard));
    };
    window.addEventListener("storage", sync);
    return () => window.removeEventListener("storage", sync);
  }, []);

  useEffect(() => { if (open) void lifecycle.current?.refreshDesktops(); }, [open]);
  const selectPanel = (next: Panel) => {
    if (next !== panel) {
      setEditingShortcuts(false);
      lifecycle.current?.switchLightBookPanel();
    }
    if (next === "keyboard" && systemKeyboard) lifecycle.current?.showSystemKeyboard();
    if (next === "settings") void lifecycle.current?.refreshDesktops();
    else lastPanel.current = next;
    setPanel(next);
  };
  const changeMode = (docked: boolean) => {
    setOpen(false); setDesktopTab("display"); setUtility(null);
    setEditingShortcuts(false);
    setPanel(lastPanel.current);
    const incoming = docked ? document.getElementById("mobile-shortcuts") : null;
    const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    if (incoming?.animate && !reduced) {
      incoming.getAnimations().forEach(animation => animation.cancel());
      incoming.animate([{ opacity: 0, translate: "0 12px" }, { opacity: 1, translate: "0 0" }],
        { duration: 260, easing: "cubic-bezier(.22,1,.36,1)" });
    }
    if (mobile && docked !== showDeck) lifecycle.current?.toggleLandscape();
  };
  const modePicker = <ModePicker mobile={showDeck} change={changeMode}/>;
  const keyboardPicker = <Picker label={t("keyboardType")} options={[t("systemKeys"),t("lightbookKeyboard")]}
    first={systemKeyboard} change={system => {
      const next = system ? "off" : "on";
      savePreference(lightBookKey,next);
      setLightBookPreference(next);
    }}/>;
  const trackpadPicker = <Picker label={t("trackpadType")} options={["Mac","Win"]}
    first={trackpadType === "mac"} change={mac => {
      const next = mac ? "mac" : "win";
      savePreference(trackpadTypeKey,next);
      setTrackpadType(next);
    }}/>;
  const invoke = (id: string) => document.getElementById(id)?.click();
  const setup = useDesktopSetup(open ? desktopTab : null, controls, lifecycle, () => invoke("connection"));
  const choose = (id: string, value: string) => {
    const node = document.getElementById(id) as HTMLSelectElement;
    node.value = value;
    node.dispatchEvent(new Event("change", { bubbles: true }));
  };
  const noResize = !controls.ready || !controls.resizeAvailable;
  const sharedPrimary = controls.choices.find(choice => choice.mode === "virtual" && choice.shared_session);
  const canReturn = !ownership && controls.desktopMode === "virtual"
    && controls.choices.some(choice => choice.mode === "physical" && choice.available);
  const canUseVirtual = !ownership && controls.desktopMode !== "virtual"
    && controls.choices.some((choice) => choice.mode === "virtual" && (choice.available || choice.setup));
  const entry = new URL(window.location.href);
  const managerEntry = /^\/desktop\/[a-f0-9]{32}\//.test(entry.pathname);
  const viaLightOS = managerEntry && entry.searchParams.get("from") === "lightos";
  const homeHref = viaLightOS ? "/return/lightos" : "/";
  const homeLabel = t(viaLightOS || entry.pathname.startsWith("/remote-desktop/")
    ? "mobileLightOSHome" : managerEntry ? "mobileRemoteHome" : "mobileHome");
  const leaveForHome: MouseEventHandler<HTMLAnchorElement> = event => {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const destination = event.currentTarget.href;
    event.preventDefault();
    // A deliberate exit is not a lost desktop, even if loading the home
    // page takes time. Suppress recovery UI before releasing the connection.
    setLeaving(true);
    lifecycle.current?.disconnect();
    window.location.assign(destination);
  };
  const applyPreset = (size: string) => {
    const [width, height] = size.split("×");
    (document.getElementById("width") as HTMLInputElement).value = width;
    (document.getElementById("height") as HTMLInputElement).value = height;
    invoke("apply-size");
  };
  const standbySettings = controls.toggleStandby && <SettingsGroup mobile={showDeck} title={drawerMode ? t("device") : undefined}>
    <Switch label={t("displayStandby")} checked={!!controls.standby}
      disabled={!controls.ready || controls.switchingDesktop || (!controls.standby && !canUseVirtual && controls.desktopMode !== "virtual")}
      onChange={controls.toggleStandby}/>
  </SettingsGroup>;
  const resolutionSettings = <SettingsGroup key="resolution" mobile={!drawerMode} id="settings-section" title={t(drawerMode ? "screenSize" : "resolution")}
    className={drawerMode ? "desktop-drawer-resolution" : undefined} hidden={drawerMode && view.mode === "fit"}>
    {!drawerMode && controls.desktopMode === "physical" && controls.resizeAvailable && <p>{t("fitHint")}</p>}
    {drawerMode && <div className="preference-field">
      <label htmlFor="drawer-resolution-trigger">{t("displayPresets")}</label>
      <Select id="drawer-resolution" active={displayVisible && view.mode !== "fit"} value={`${view.width}×${view.height}`} disabled={noResize} aria-label={t("displayPresets")}
        onChange={event => applyPreset(event.target.value)}>
        {[...new Set([...sizes, `${view.width}×${view.height}`])].map(size => <option key={size} value={size}>{size.replace("×", " × ")}</option>)}
      </Select>
    </div>}
    {!drawerMode && !controls.resizeAvailable && <p>{t("physicalResize")}</p>}
    {!drawerMode && showDeck && !noResize && <label className="touch-option">{t("displayPresets")}
      <select value="" onChange={e => applyPreset(e.target.value)}>
        <option value="" disabled>{view.width} × {view.height}</option>
        {sizes.map(size => <option key={size}>{size}</option>)}
      </select>
    </label>}
    <form hidden={(showDeck || drawerMode) && !controls.resizeAvailable} id="resize" className="resolution-grid" aria-label={t("resolution")}>
      <div><label htmlFor="width">{t("width")}</label><input id="width" type="number" min="320" max="3840" step="1" defaultValue="1280" required disabled={noResize} /></div>
      <div><label htmlFor="height">{t("height")}</label><input id="height" type="number" min="200" max="2160" step="1" defaultValue="720" required disabled={noResize} /></div>
      <button id="apply-size" type="submit" disabled={noResize}>{t("resize")}</button>
    </form>
    <div className={drawerMode ? "desktop-drawer-footer-action" : undefined} hidden={controls.desktopMode !== "physical" || !controls.resizeAvailable}>
      <button id="restore-display" type="button" disabled={noResize}>{t("restoreDisplay")}</button>
    </div>
    {drawerMode && !controls.resizeAvailable && <p className="desktop-drawer-note">{t("physicalResize")}</p>}
  </SettingsGroup>;
  const streamingSettings = <SettingsGroup key="streaming" mobile={!drawerMode} id="stream-section" title={t("streamSettings")}>
    {drawerMode && strategyField.dialog}
    <div className="preference-field"><label htmlFor="video-codec-trigger">{t("videoCodec")}</label>
      <Select active={displayVisible} id="video-codec" aria-label={t("videoCodec")} defaultValue="auto">
        <option value="auto">{view.transport === "websocket" ? t("automatic") : t("autoCodec")}</option>
        <option value="h265" disabled={view.transport === "websocket"}>H.265</option>
        <option value="h264">H.264</option>
        <option value="jpeg" disabled={view.transport === "webrtc"}>JPEG</option>
      </Select>
    </div>
    <div className="preference-field"><label htmlFor="encoder-backend-trigger">{t("encoderBackend")}</label><Select active={displayVisible} id="encoder-backend" aria-label={t("encoderBackend")} defaultValue="auto"><option value="auto">{t("automatic")}</option><option value="vaapi">VA-API</option><option value="nvenc">NVENC</option><option value="qsv">Intel QSV</option><option value="amf">AMF</option><option value="videotoolbox">VideoToolbox</option></Select></div>
    <div className="encoder-info"><span>{t("activeEncoder")}</span><span id="encoder-status" role="status" /></div>
  </SettingsGroup>;
  return <MeterContext.Provider value={meters}><div className="scroll-area workspace-scroll-area"><main ref={viewport} id="viewport" className="fit scroll-viewport" aria-label={t("viewport")} data-input="pointer"
    onPointerDownCapture={(event) => {
      event.currentTarget.dataset.input = "pointer"; document.documentElement.dataset.input = "pointer";
    }}
    onKeyDownCapture={(event) => { event.currentTarget.dataset.input = "keyboard"; document.documentElement.dataset.input = "keyboard"; }}>
    {!leaving && (controls.virtualDisplayNotice
      ? <span className="security-notice" role="status">{controls.virtualDisplayNotice}</span>
      : controls.ready && controls.windowsInputRestricted
        ? <span className="security-notice" role="status">{t("windowsElevatedInputHint")}</span>
        : securityNotice && <span className="security-notice" role="status">{securityNotice.text}</span>)}
    <div id="upload-stack" className="upload-stack" />
    <div id="upload-drop" className="upload-drop" hidden>{t("dropUpload")}</div>
    <canvas id="desktop" width="1280" height="720" tabIndex={0} aria-label={t("canvas")} />
    <span className="viewport-progress" role="status">{t("adjustingDisplay")}</span>
    <img id="remote-cursor" className="remote-cursor" alt="" aria-hidden="true" hidden />
    {connecting && <div className="session-loading" role="status" aria-label={t("connectingDesktop")}>
      <canvas ref={loader} width={84} height={84} aria-hidden="true"/>
    </div>}
    {!leaving && controls.wanted && controls.reconnectPortal && <div className="desktop-recovery" role="status">
      <strong>{t("portalPaused")}</strong>
      <p className="desktop-recovery-message">{t("portalResumeHint")}</p>
      <div className="desktop-recovery-actions">
        <button type="button" className="recovery-primary" disabled={controls.switchingDesktop} onClick={controls.reconnectPortal}>{t("reconnectDesktop")}</button>
      </div>
    </div>}
    {protectedScreen && showProtectedNotice && <div className="desktop-recovery desktop-authorization" role="status" aria-live="polite">
      <strong>{t("protectedDesktopPaused")}</strong><p>{t("protectedDesktopHint")}</p>
    </div>}
    {recovery && <ReconnectPanel deadline={recovery.retryAt} home={homeHref} leave={leaveForHome} retry={recovery.retry}/>}
    {!leaving && setup.progress && !open && <div className="desktop-recovery" role="status">{setup.progress}</div>}
    <div id="desktop-recovery" className="desktop-recovery" hidden={leaving || controls.ready || controls.wanted || !!setup.progress}>
      <div role="status">
        <strong>{t(ownership === "replaced" ? "desktopReplaced" : ownership ? "desktopOccupied" : "desktopNotConnected")}</strong>
        {(ownership || status.message) && <p className="desktop-recovery-message">
          {ownership ? t(ownership === "unavailable" ? "desktopControllerHint" : "desktopOccupiedHint") : status.message}
        </p>}
      </div>
      {canUseVirtual && !sharedPrimary && <p className="desktop-recovery-hint">{t("virtualDesktopHint")}</p>}
      <div className="desktop-recovery-actions">
        {ownership && ownership !== "unavailable" && <button type="button" className="recovery-primary" onClick={() => setTakeoverOpen(true)}>{t("takeoverDesktop")}</button>}
        {(!ownership || ownership === "unavailable") && <button type="button" className={canUseVirtual ? undefined : "recovery-primary"} onClick={() => managedDesktop ? location.reload() : invoke("connection")}>{t("reconnectDesktop")}</button>}
        {!ownership && view.transport !== "auto" && <button type="button" onClick={() => { choose("video-transport","auto"); invoke("connection"); }}>{t("useAutoTransport")}</button>}
        {!ownership && controls.standby && controls.toggleStandby && controls.choices.some(choice => choice.available)
          ? <button type="button" disabled={controls.switchingDesktop} onClick={controls.toggleStandby}>{t("retryWithoutStandby")}</button>
          : canReturn && <button type="button" disabled={controls.switchingDesktop} onClick={() => choose("desktop-source", "physical")}>{t("usePhysicalDesktop")}</button>}
        {canUseVirtual && <button type="button" className="recovery-primary" disabled={controls.switchingDesktop} onClick={() => choose("desktop-source", "virtual")}>{t("useVirtualDesktop")}</button>}
      </div>
    </div>
    <div id="desktop-authorization" className="desktop-recovery desktop-authorization" role="status" aria-live="polite" hidden={leaving || !controls.authorizationPending || controls.ready || !controls.wanted}>
      <strong>{t("authorizationWaiting")}</strong><p>{t("authorizationWaitingHint")}</p>
    </div>
    <div className="mobile-chrome">
    {showOverlay && controls.ready && !connecting && !leaving && !protectedScreen && !controls.switchingDesktop && <ConnectionOverlay />}
    <textarea id="mobile-input" className="mobile-input" tabIndex={-1} aria-label={t("mobileInput")}
      autoCapitalize="off" autoCorrect="off" autoComplete="off" spellCheck={false} inputMode="text" enterKeyHint="enter" />
    {mobile && <textarea id="tablet-input" className="mobile-input" tabIndex={-1} aria-label={t("mobileInput")}
      autoCapitalize="off" autoCorrect="off" autoComplete="off" spellCheck={false} inputMode="none" />}
    <button id="mobile-fullscreen-exit" className="mobile-fullscreen-exit" type="button" hidden aria-label={t("exitFullscreen")} title={t("exitFullscreen")}><Shrink size={22} aria-hidden="true"/></button>
    <button id="mobile-fullscreen-rotate" className="mobile-fullscreen-exit mobile-fullscreen-rotate" type="button" hidden aria-label={t("enterLandscape")} title={t("enterLandscape")}><Smartphone className="landscape-icon" size={22} aria-hidden="true"/></button>
    <ControlDock active={showDeck} ready={controls.ready} panel={panel} select={selectPanel}
      shortcuts={shortcuts} systemKeyboard={systemKeyboard} windowsTrackpad={trackpadType === "win"} editor={showDeck && editor} keys={keys}
      setKeys={value=>{setKeys(value);savePreference(shortcutBarKey,value?"keys":"tabs");}}
      haptics={touch.haptics} landscapeShortcuts={landscapeShortcuts} homeHref={homeHref} homeLabel={homeLabel} leaveForHome={leaveForHome}>
      {showDeck && <DockSettings meterVisible={settingsVisible}
        connectionToggle={<Switch label={t("showConnectionOverlay")} checked={showOverlay} onChange={toggleOverlay} />} controls={controls} view={view} status={status} mode={modePicker}
        inputPickers={mobile && <>{keyboardPicker}{trackpadPicker}</>}
        editShortcuts={()=>setEditingShortcuts(true)} syncFailed={syncFailed}
        strategy={strategyField.dock} display={displayFields.dock} preferences={preferences.dock} about={about.dock}
        utility={setUtility} choose={choose} invoke={invoke}/>}
    </ControlDock>
    </div>
    <DesktopToolbar enabled={drawerMode} open={open} onOpen={() => { lifecycle.current?.prepareTools(); setOpen(true); }} onClose={() => close()}
      tab={desktopTab} onTabChange={setDesktopTab} controls={controls} view={view} status={status} invoke={invoke} choose={choose}
      fileSetup={setup.panel} audioSetup={setup.audioAction} audioNotice={setup.audioNotice}
      displaySettings={displayFields.dialog}
      clipboardSettings={<>
        <Toggle label={t("automaticClipboard")} checked={clipboardState.enabled} disabled={syncDisabled} onClick={toggleClipboard} />
        <ClipboardNotice controls={controls} state={clipboardState} />
      </>}
      connectionToggle={<Toggle label={t("showConnectionOverlay")} checked={showOverlay} onClick={toggleOverlay} />}
      appearanceSettings={preferences.dialog} about={about.dialog} setRemoteInput={value => lifecycle.current?.setRemoteInput(value)}
      mobileControls={mobile && landscape ? { showKeyboard: () => { flushSync(() => close()); lifecycle.current?.showSystemKeyboard(); },
        shortcuts: landscapeShortcuts, toggleShortcuts: () => { setLandscapeShortcuts(!landscapeShortcuts); close(); },
        shortcutEditor: editor, editShortcuts: () => setEditingShortcuts(true),
        changeLayout: changeMode, homeHref, homeLabel, leaveForHome } : undefined} />
    <div hidden aria-hidden="true">
      <button type="button" id="audio" /><button type="button" id="fullscreen" /><button type="button" id="landscape-keyboard" />
      <button type="button" id="mode-fit" /><button type="button" id="mode-actual" />
      <p id="state" /><p id="performance" /><p id="video-details" /><p id="message" />
      <p id="display-mode" />
      <button type="button" id="connection" /><button type="button" id="takeover-connection" />
      <section id="desktop-controls"><select id="desktop-source" /><div id="monitor-controls"><select id="monitor-source" /></div><p id="desktop-status" /></section>
    </div>
    <Dialog open={takeoverOpen} onClose={() => setTakeoverOpen(false)} className="settings-shell is-open">
      <DialogBackdrop className="settings-backdrop" />
      <div className="settings-positioner"><DialogPanel className="settings-dialog takeover-dialog">
        <header className="settings-heading"><DialogTitle>{t("desktopOccupied")}</DialogTitle></header>
        <DialogDescription className="takeover-description">{t("takeoverConfirmation")}</DialogDescription>
        <div className="takeover-actions">
          <button type="button" data-autofocus onClick={() => setTakeoverOpen(false)}>{t("cancelTakeover")}</button>
          <button type="button" onClick={() => { setTakeoverOpen(false); invoke("takeover-connection"); }}>{t("confirmTakeover")}</button>
        </div>
      </DialogPanel></div>
    </Dialog>
    {!drawerMode ? <Dialog static open={utility !== null} onClose={() => setUtility(null)} className={`settings-shell ${utility ? "is-open" : ""}`} inert={utility === null} aria-hidden={utility === null}>
      <DialogBackdrop className="settings-backdrop" /><div className="settings-positioner"><DialogPanel className="settings-dialog utility-dialog">
        <header className="settings-heading"><DialogTitle>{t(utility === "keyboard" ? "keyboard" : "clipboard")}</DialogTitle><button type="button" className="icon-button" aria-label={t("closeSettings")} onClick={() => setUtility(null)}><X size={20} aria-hidden="true" /></button></header>
        <div className="scroll-area settings-scroll-area"><div ref={utilityScroll} className="settings-content scroll-viewport" tabIndex={0}>
          {keyboardFields.dialog}{clipboardFields.dock}
        </div><Scrollbars target={utilityScroll} axis="y" /></div>
      </DialogPanel></div>
    </Dialog> : <div hidden>{keyboardFields.dialog}{mobile && clipboardFields.dialog}</div>}
    {keyboardFields.render(
      <section id="keyboard-section" hidden={utility !== "keyboard"} className="settings-section">
        <button id="keyboard-capture" hidden type="button" aria-pressed="false" disabled={!controls.ready} />
        <p id="keyboard-state" hidden />
        <fieldset id="shortcut-modifiers"><legend>{t("chord")}</legend><label><input id="shortcut-ctrl" type="checkbox" /> Ctrl</label><label><input id="shortcut-alt" type="checkbox" /> Alt</label><label><input id="shortcut-shift" type="checkbox" /> Shift</label><label><input id="shortcut-super" type="checkbox" /> Super</label></fieldset>
        <div><label htmlFor="shortcut-key-trigger">{t("mainKey")}</label><Select active={mobile && utility === "keyboard"} id="shortcut-key" aria-label={t("mainKey")} /></div>
        <button id="send-shortcut" type="button" disabled={!controls.ready}>{t("sendChord")}</button>
      </section>
    )}
    {mobile && clipboardFields.render(
      <SettingsGroup mobile id="clipboard-section" hidden={drawerMode || utility !== "clipboard"}>
        <Switch label={t("automaticClipboard")} checked={clipboardState.enabled} disabled={syncDisabled} onChange={toggleClipboard} />
        <ClipboardNotice controls={controls} state={clipboardState} />
        <div className="text-controls"><label htmlFor="text">{t("input")}</label><ScrollTextarea id="text" rows={5} spellCheck={false} autoComplete="off" />
          <div className="clipboard-actions">
            <button id="send-text" type="button" disabled={clipboardLocked}>{t("sendText")}</button>
            <button id="clipboard-get" type="button" disabled={clipboardLocked || controls.remoteClipboardUnavailable}>{t("getClipboard")}</button>
            <button id="clipboard-set" type="button" disabled={clipboardLocked || controls.remoteClipboardUnavailable}>{t("setClipboard")}</button>
            <button id="paste-local" type="button" disabled={clipboardLocked || pasteUnavailable}>{t("pasteLocal")}</button>
          </div>
        </div>
      </SettingsGroup>
    )}
    {strategyField.render(<div className="stream-fields">
      <div className="preference-field">
        <label htmlFor="stream-strategy-trigger">{t("streamStrategy")}</label>
        <Select active={displayVisible} id="stream-strategy" aria-label={t("streamStrategy")} defaultValue="auto">
          {streamStrategies.map(value => <option key={value} value={value}>{t(strategyLabels[value])}</option>)}
        </Select>
      </div>
      <div className="preference-field">
        <label htmlFor="video-transport-trigger">{t("videoTransport")}</label>
        <Select active={displayVisible} id="video-transport" disabled={controls.switchingDesktop || controls.authorizationPending} aria-label={t("videoTransport")} defaultValue="auto">
          {videoTransports.map(value => <option key={value} value={value}>{value === "auto" ? t("automatic") : value === "webrtc" ? "WebRTC" : "WebSocket"}</option>)}
        </Select>
      </div>
    </div>)}
    {displayFields.render(<>
        {showDeck && standbySettings}
        {drawerMode ? [streamingSettings, resolutionSettings] : [resolutionSettings, streamingSettings]}
    </>)}
    {preferences.render(<>
        {drawerMode && standbySettings}
        <SettingsGroup mobile={!drawerMode} id="preferences-section" title={drawerMode || showDeck ? t("preferences") : undefined}>
          <div className="preference-field"><label htmlFor="language-trigger">{t("language")}</label><Select active={appearanceVisible} id="language" aria-label={t("language")} value={language} onChange={(event) => { const value = event.target.value as LanguagePreference; savePreference(languageKey, value); setLanguage(value); }}><option value="system">{t("browser")}</option><option value="zh">简体中文</option><option value="en">English</option></Select></div>
          {view.macCursor && <div className="preference-field">
            <label htmlFor="mac-cursor-trigger">{t("macCursor")}</label>
            <Select active={appearanceVisible} id="mac-cursor" aria-label={t("macCursor")} value={view.macCursor}
              onChange={event => lifecycle.current?.setMacCursor(event.target.value === "always" ? "always" : "system")}>
              <option value="always">{t("cursorAlways")}</option>
              <option value="system">{t("system")}</option>
            </Select>
          </div>}
        </SettingsGroup>
        {(mobile || showDeck) && <TouchOptions value={touch} change={next => {
          savePreference(touchKey, JSON.stringify(next));
          setTouch(next);
        }}>
          <div className="preference-field">
            <label htmlFor="screen-control-trigger">{t("screenControlMode")}</label>
            <Select active={appearanceVisible} id="screen-control" aria-label={t("screenControlMode")} value={screenControl} onChange={(event) => {
              const value = event.target.value as ScreenControlMode;
              savePreference(screenControlKey, value);
              setScreenControl(value);
            }}>
              <option value="trackpad">{t("trackpadMode")}</option>
              <option value="touchscreen">{t("touchscreenMode")}</option>
            </Select>
          </div>
        </TouchOptions>}
    </>)}
    {about.render(
      <SettingsGroup mobile={!drawerMode} className="about-section" title={drawerMode ? t("about") : undefined}>
        <div className="about-brand">
          <img src={logo} width="48" height="48" alt="" />
          <div>
            <h3>{t("productName")}</h3>
            <p id="software-version" aria-label={t("version")}>
              {view.version || (version && version !== "__LIGHTOS_VERSION__" ? `v${version}` : t("developmentBuild"))}
            </p>
          </div>
        </div>
        <div className="about-links">
          <a href="https://github.com/ca-x/lightos-remote-desktop" target="_blank" rel="noreferrer">{t("projectRepository")}</a>
          <a href="https://github.com/ponzS/lightos-remote-desktop/releases" target="_blank" rel="noreferrer">{t("releaseNotes")}</a>
          <a href="https://github.com/ponzS/lightos-remote-desktop/issues" target="_blank" rel="noreferrer">{t("reportIssue")}</a>
        </div>
        <a className="about-license" href="https://github.com/ponzS/lightos-remote-desktop/blob/main/LICENSE"
          target="_blank" rel="noreferrer">PolyForm Noncommercial License 1.0.0</a>
      </SettingsGroup>
    )}
  </main><Scrollbars target={viewport} /></div></MeterContext.Provider>;
}

export default function App(props: AppProps) {
  return <Workspace {...props} />;
}
