import { PerformanceMeter } from "./PerformanceMeter";
import { useEffect, useLayoutEffect, useRef, useState, type MouseEventHandler } from "react";
import { Dialog, DialogBackdrop, DialogDescription, DialogPanel, DialogTitle, Tab, TabGroup, TabList, TabPanel, TabPanels } from "@headlessui/react";
import { Activity, Check, ChevronRight, Clipboard, Command, Expand, Home, Info, Keyboard, List, Monitor, Palette, Settings2, Shrink, SlidersHorizontal, Volume2, VolumeX, Smartphone, X } from "lucide-react";
import logo from "./assets/logo.webp?inline";
import * as Menubar from "@radix-ui/react-menubar";
import { useTranslation } from "react-i18next";
import { createClient } from "./client";
import "../../manager/web/connection.css";
import { animateConnection } from "../../manager/web/connecting.js";
import { readShortcuts, ShortcutSettings } from "./ShortcutSettings";
import { ControlDock, initialPanel, type Panel } from "./ControlDock";
import { DockSettings, ModePicker, Picker, Switch, TouchOptions, sizes, useSettingsSection } from "./ControlSettings";
import { defaultWindowMode, isIPadPlatform, isMobilePlatform } from "./platform";
import { useAutoRefresh } from "./use-auto-refresh";
import { Select } from "./Select";
import { ScrollArea, Scrollbars, ScrollTextarea } from "./ScrollArea";
import type { ClientOptions, ControlState, SessionView, ToolbarDirection, ToolbarEdge } from "./types";
import i18n, { translateClient } from "./i18n";
import { videoTransports, streamStrategies, type StreamStrategy, watchControlPreferences, shortcutKey, shortcutBarKey, readTouchPreferences, touchKey, lightBookKey, lightBookModes, trackpadTypeKey, trackpadTypes, languageKey, languages, readPreference, resolveLanguage, resolveTheme, savePreference, screenControlKey, screenControlModes, themeKey, themes, type LanguagePreference, type ScreenControlMode, type ThemePreference } from "./preferences";

const strategyLabels = {
  auto: "automatic", quality_first: "qualityFirst", refresh_first: "refreshFirst", data_saver: "dataSaver",
} as const satisfies Record<StreamStrategy, string>;

const initialControls: ControlState = {
  ready: false, wanted: true, audioAvailable: false, audioEnabled: false,
  resizeAvailable: true, desktopMode: "virtual", switchingDesktop: false,
  refreshingDesktops: false, choices: [], outputs: [],
};

type ToolMenuProps = { id: string; label: string; icon: React.ReactNode; edge: ToolbarEdge; children: React.ReactNode };

function ToolMenu({ id, label, icon, edge, children }: ToolMenuProps) {
  const side = edge === "right" ? "left" : edge === "left" ? "right" : edge === "bottom" ? "top" : "bottom";
  return <Menubar.Menu value={id}>
    <Menubar.Trigger id={id} className="toolbar-action menu-trigger" title={label} aria-label={label}>
      {icon}
    </Menubar.Trigger>
    <Menubar.Portal>
      <Menubar.Content side={side} align="start" sideOffset={5} collisionPadding={12}
        className="session-menu" aria-label={label}
        onCloseAutoFocus={(event) => { if (document.activeElement?.id === "desktop") event.preventDefault(); }}>
        <ScrollArea className="menu-scroll-area" contentClassName="menu-scroll-content">{children}</ScrollArea>
      </Menubar.Content>
    </Menubar.Portal>
  </Menubar.Menu>;
}

function Choice({ children, value }: { children: React.ReactNode; value: string }) {
  return <Menubar.RadioItem className="session-menu-item" value={value}><span className="menu-indicator"><Menubar.ItemIndicator><Check size={15} aria-hidden="true" /></Menubar.ItemIndicator></span>{children}</Menubar.RadioItem>;
}

function Submenu({ label, children, disabled = false }: { label: string; children: React.ReactNode; disabled?: boolean }) {
  const [open, setOpen] = useState(false);
  const panel = useRef<HTMLDivElement>(null);
  return <Menubar.Sub open={open} onOpenChange={setOpen}>
    <Menubar.SubTrigger className="session-menu-item" disabled={disabled} onPointerLeave={event => {
      // A flipped submenu can be entered in a single mouse event. Returning
      // focus to the parent menu here would unmount the item under the pointer.
      if (event.relatedTarget instanceof Node && panel.current?.contains(event.relatedTarget)) {
        event.preventDefault();
      }
    }}>{label}<ChevronRight className="menu-trailing" size={15} aria-hidden="true" /></Menubar.SubTrigger>
    <Menubar.Portal><Menubar.SubContent ref={panel} className="session-menu" sideOffset={3} collisionPadding={12}><ScrollArea className="menu-scroll-area" contentClassName="menu-scroll-content">{children}</ScrollArea></Menubar.SubContent></Menubar.Portal>
  </Menubar.Sub>;
}

const initialView: SessionView = { mode: defaultWindowMode(), fullscreen: false, strategy: "auto", transport: "auto", width: 1280, height: 720, keyboardCaptured: false, version: "", output: "" };

function ToolbarChevron({ edge, direction, expanded }: { edge: ToolbarEdge; direction: ToolbarDirection; expanded: boolean }) {
  const pointsRight = (direction === "right") !== expanded;
  const target = !expanded && edge === "top" ? 90 : !expanded && edge === "bottom" ? -90 : pointsRight ? 0 : 180;
  const [angle, setAngle] = useState(target);
  useLayoutEffect(() => {
    setAngle((current) => {
      const delta = ((target - current) % 360 + 540) % 360 - 180;
      return current + (delta === -180 && target > current ? 180 : delta);
    });
  }, [target]);
  return <span className="tool-chevron" style={{ transform: `rotate(${angle}deg)` }}><ChevronRight size={20} strokeWidth={2} aria-hidden="true" /></span>;
}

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

function Workspace({opening}: AppProps) {
  const viewport = useRef<HTMLElement>(null);
  const settingsScroll = useRef<HTMLDivElement>(null);
  const utilityScroll = useRef<HTMLDivElement>(null);
  const toolbarScroll = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const [menu, setMenu] = useState("");
  // Mount the menu tree on first use. Keep it through later closes so
  // the toolbar can reverse its animation without losing its layout.
  const [menusMounted, setMenusMounted] = useState(false);
  const [utility, setUtility] = useState<"clipboard" | "keyboard" | null>(null);
  const [view, setView] = useState(initialView);
  const [status, setStatus] = useState<Record<string, string>>({});
  const close = (focusable?: HTMLElement) => { setOpen(false); setMenu(""); focusable?.focus({ preventScroll: true }); };
  const { t } = useTranslation();
  const [edge, setEdge] = useState<ToolbarEdge>("right");
  const [toolDirection, setToolDirection] = useState<ToolbarDirection>("left");
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsTab, setSettingsTab] = useState(0);
  const [controls, setControls] = useState(initialControls);
  const [leaving, setLeaving] = useState(false);
  const [showProtectedNotice, setShowProtectedNotice] = useState(false);
  const [ownership, setOwnership] = useState<"busy" | "replaced" | "unavailable" | null>(null);
  const [takeoverOpen, setTakeoverOpen] = useState(false);
  const [language, setLanguage] = useState<LanguagePreference>(() => readPreference(languageKey, languages, "system"));
  const [theme, setTheme] = useState<ThemePreference>(() => readPreference(themeKey, themes, "system"));
  const mobile = isMobilePlatform();
  const [showDeck, setShowDeck] = useState(mobile);
  const [landscape, setLandscape] = useState(false);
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
    && !recovery && !controls.authorizationPending && !controls.protectedDesktop && !ownership;
  useEffect(()=>{
    if (connecting && loader.current) return animateConnection(loader.current);
  },[connecting]);
  useEffect(watchControlPreferences,[]);
  useEffect(()=>{
    const report = (event:Event) => setSyncFailed((event as CustomEvent).detail);
    window.addEventListener("control-sync",report);
    return ()=>window.removeEventListener("control-sync",report);
  },[]);
  const editor = editingShortcuts && <ShortcutSettings items={shortcuts} close={()=>setEditingShortcuts(false)}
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
    else if (settingsOpen) setSettingsOpen(false);
    else if (showDeck && panel === "settings") selectPanel("trackpad");
    else return false;
    return true;
  };
  const settingsVisible = settingsOpen || (showDeck && panel === "settings" && !editor);
  // Keep native controls bound to the session from startup. Mount the
  // dialog shells with the toolbar and retain them for subsequent transitions.
  const utilityFields = useSettingsSection(false);
  const displayFields = useSettingsSection(showDeck);
  const strategyField = useSettingsSection(showDeck);
  const preferences = useSettingsSection(showDeck);
  const about = useSettingsSection(showDeck);
  const lifecycle = useRef<ReturnType<typeof createClient> | null>(null);
  const popover = useRef({ open, close });
  useAutoRefresh(true, () => lifecycle.current?.refreshDesktops() ?? Promise.resolve());
  const managedDesktop = !!document.querySelector('meta[name="lazycat-managed-desktop"]');
  const version = document.querySelector<HTMLMetaElement>('meta[name="lightos-version"]')?.content ?? "";
  useLayoutEffect(() => { popover.current = { open, close }; });

  useLayoutEffect(() => {
    let client: ReturnType<typeof createClient> | null = null;
    // Run once after React commits its persistent controls, before the
    // next paint. A discarded mount must never take the controller lease.
    let cancelled = false;
    queueMicrotask(() => {
      if (cancelled) return;
      client = createClient({
        opening,
        translate: translateClient,
        lightBook: inputState.current.showDeck,
        screenControl: inputState.current.screenControl,
        touch: () => inputState.current.touch,
        onLandscape(active) {
          setLandscape(active);
          setLandscapeShortcuts(false);
          setShowDeck(!active);
          setMenu("");
        },
        onControls: setControls,
        onSecurityNotice: text => setSecurityNotice(text ? { text } : undefined),
        onOwnership(state) {
          setOwnership(state);
          setTakeoverOpen(state === "busy");
          if (state === "busy") { setSettingsOpen(false); setUtility(null); setMenu(""); }
        },
        onSessionView: setView,
        onStatus: (id, text) => setStatus(current => current[id] === text ? current : { ...current, [id]: text }),
        onToolbarDock: setEdge,
        onToolbarDirection: setToolDirection,
        isToolsOpen: () => popover.current.open,
        dismissMobilePanel: () => dismissMobilePanel.current(),
        onToolsOpen(wanted, focus) {
          const trigger = document.getElementById("tools-toggle");
          const canvas = document.getElementById("desktop");
          if (wanted && !popover.current.open) trigger?.click();
          else if (!wanted && popover.current.open) popover.current.close(focus ? canvas ?? undefined : undefined);
          if (focus) requestAnimationFrame(() => {
            if (lifecycle.current !== client) return;
            (wanted ? trigger : canvas)?.focus({ preventScroll: true });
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
    lifecycle.current?.layoutTools();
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

  useLayoutEffect(() => {
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    const apply = () => { document.documentElement.dataset.theme = resolveTheme(theme, media.matches); };
    apply();
    media.addEventListener("change", apply);
    return () => media.removeEventListener("change", apply);
  }, [theme]);

  useEffect(() => {
    const sync = (event: StorageEvent) => {
      if (event.key === languageKey || event.key === null) setLanguage(readPreference(languageKey, languages, "system"));
      if (event.key === shortcutKey || event.key === null) setShortcuts(readShortcuts());
      if (event.key === shortcutBarKey || event.key === null) setKeys(readPreference(shortcutBarKey,["tabs","keys"] as const,"tabs")==="keys");
      if (event.key === themeKey || event.key === null) setTheme(readPreference(themeKey, themes, "system"));
      if (event.key === screenControlKey || event.key === null) setScreenControl(readPreference(screenControlKey, screenControlModes, "trackpad"));
      if (event.key === touchKey || event.key === null) setTouch(readTouchPreferences());
      if (event.key === trackpadTypeKey || event.key === null) setTrackpadType(readPreference(trackpadTypeKey, trackpadTypes, "mac"));
      if (event.key === lightBookKey || event.key === null) setLightBookPreference(readPreference(lightBookKey, lightBookModes, defaultKeyboard));
    };
    window.addEventListener("storage", sync);
    return () => window.removeEventListener("storage", sync);
  }, []);

  useLayoutEffect(() => { lifecycle.current?.layoutTools(); }, [open, controls, language]);
  useEffect(() => { if (!open) setMenu(""); }, [open]);
  useEffect(() => { if (open) void lifecycle.current?.refreshDesktops(); }, [open, menu]);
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
    setMenu(""); setOpen(false); setSettingsOpen(false); setUtility(null);
    setEditingShortcuts(false);
    setPanel(lastPanel.current);
    const incoming = document.getElementById(docked ? "mobile-shortcuts" : "tools");
    const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    if (incoming?.animate && !reduced) {
      incoming.getAnimations().forEach(animation => animation.cancel());
      incoming.animate([{ opacity: 0, translate: docked ? "0 12px" : "6px 0" }, { opacity: 1, translate: "0 0" }],
        { duration: 260, easing: "cubic-bezier(.22,1,.36,1)" });
    }
    if (mobile) lifecycle.current?.toggleLandscape();
    else setShowDeck(docked);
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
  const choose = (id: string, value: string) => {
    const node = document.getElementById(id) as HTMLSelectElement;
    node.value = value;
    node.dispatchEvent(new Event("change", { bubbles: true }));
  };
  const showSettings = (tab = settingsTab) => { setEditingShortcuts(false); setMenu(""); setSettingsTab(tab); setSettingsOpen(true); };
  const showUtility = (mode: "clipboard" | "keyboard") => { setMenu(""); setUtility(mode); };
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
  return <div className="scroll-area workspace-scroll-area"><main ref={viewport} id="viewport" className="fit scroll-viewport" aria-label={t("viewport")} data-input="pointer"
    onPointerDownCapture={(event) => {
      event.currentTarget.dataset.input = "pointer"; document.documentElement.dataset.input = "pointer";
      if (menu && event.target === document.getElementById("desktop")) {
        event.preventDefault(); event.stopPropagation(); setMenu("");
        document.getElementById("desktop")?.focus({ preventScroll: true });
      }
    }}
    onKeyDownCapture={(event) => { event.currentTarget.dataset.input = "keyboard"; document.documentElement.dataset.input = "keyboard"; }}>
    {!leaving && (controls.virtualDisplayNotice
      ? <span className="security-notice" role="status">{controls.virtualDisplayNotice}</span>
      : controls.ready && controls.windowsInputRestricted
        ? <span className="security-notice" role="status">{t("windowsElevatedInputHint")}</span>
        : securityNotice && <span className="security-notice" role="status">{securityNotice.text}</span>)}
    <div id="upload-stack" className="upload-stack" />
    <div id="upload-drop" className="upload-drop" hidden>{t("dropUpload")}</div>
    <input type="file" id="upload-files" multiple hidden /><input type="file" id="upload-directory" multiple hidden />
    <canvas id="desktop" width="1280" height="720" tabIndex={0} aria-label={t("canvas")} />
    <span className="viewport-progress" role="status">{t("adjustingDisplay")}</span>
    <img id="remote-cursor" className="remote-cursor" alt="" aria-hidden="true" hidden />
    {connecting && <div className="session-loading" role="status" aria-label={t("connectingDesktop")}>
      <canvas ref={loader} width={84} height={84} aria-hidden="true"/>
    </div>}
    {protectedScreen && showProtectedNotice && <div className="desktop-recovery desktop-authorization" role="status" aria-live="polite">
      <strong>{t("protectedDesktopPaused")}</strong><p>{t("protectedDesktopHint")}</p>
    </div>}
    {recovery && <ReconnectPanel deadline={recovery.retryAt} home={homeHref} leave={leaveForHome} retry={recovery.retry}/>}
    <div id="desktop-recovery" className="desktop-recovery" hidden={leaving || controls.ready || controls.wanted}>
      <div role="status">
        <strong>{t(ownership === "replaced" ? "desktopReplaced" : ownership ? "desktopOccupied" : "desktopNotConnected")}</strong>
        {(ownership || status.message) && <p className="desktop-recovery-message">
          {ownership ? t(ownership === "unavailable" ? "desktopControllerHint" : "desktopOccupiedHint") : status.message}
        </p>}
      </div>
      {canUseVirtual && <p className="desktop-recovery-hint">{t(sharedPrimary ? "sharedDesktopHint" : "virtualDesktopHint")}</p>}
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
    <textarea id="mobile-input" className="mobile-input" tabIndex={-1} aria-label={t("mobileInput")}
      autoCapitalize="off" autoCorrect="off" autoComplete="off" spellCheck={false} inputMode="text" enterKeyHint="enter" />
    {isIPadPlatform() && <textarea id="tablet-input" className="mobile-input" tabIndex={-1} aria-label={t("mobileInput")}
      autoCapitalize="off" autoCorrect="off" autoComplete="off" spellCheck={false} inputMode="none" />}
    <button id="mobile-fullscreen-exit" className="mobile-fullscreen-exit" type="button" hidden aria-label={t("exitFullscreen")} title={t("exitFullscreen")}><Shrink size={22} aria-hidden="true"/></button>
    <button id="mobile-fullscreen-rotate" className="mobile-fullscreen-exit mobile-fullscreen-rotate" type="button" hidden aria-label={t("enterLandscape")} title={t("enterLandscape")}><Smartphone className="landscape-icon" size={22} aria-hidden="true"/></button>
    <p id="mobile-rotation-hint" className="mobile-rotation-hint" role="status" hidden>{t("rotateForSystemKeyboard")}</p>
    <ControlDock active={showDeck} ready={controls.ready} panel={panel} select={selectPanel}
      shortcuts={shortcuts} systemKeyboard={systemKeyboard} windowsTrackpad={trackpadType === "win"} editor={showDeck && editor} keys={keys}
      setKeys={value=>{setKeys(value);savePreference(shortcutBarKey,value?"keys":"tabs");}}
      haptics={touch.haptics} landscapeShortcuts={landscapeShortcuts} homeHref={homeHref} homeLabel={homeLabel} leaveForHome={leaveForHome}>
      {showDeck && <DockSettings meterVisible={settingsVisible} controls={controls} view={view} status={status} mode={modePicker}
        inputPickers={mobile && <>{keyboardPicker}{trackpadPicker}</>}
        editShortcuts={()=>setEditingShortcuts(true)} syncFailed={syncFailed}
        strategy={strategyField.dock} display={displayFields.dock} preferences={preferences.dock} about={about.dock}
        setRemoteInput={mobile ? undefined : enabled => lifecycle.current?.setRemoteInput(enabled)}
        utility={showUtility} choose={choose} invoke={invoke}/>}
    </ControlDock>
    <aside id="tools" className={open ? "is-open" : ""} data-edge={edge} aria-label={t("title")}>
      <div className="tool-shell">
      <button type="button" id="tools-toggle" className="tool-handle" title={t("drag")} aria-label={t(open ? "close" : "open")} aria-expanded={open} aria-controls="tool-panel" onClick={() => { setMenusMounted(true); setOpen(!open); setMenu(""); }}>
        <ToolbarChevron edge={edge} direction={toolDirection} expanded={open} />
      </button>
      <div className="scroll-area toolbar-scroll-area" inert={!open} aria-hidden={!open}>
      <div ref={toolbarScroll} id="tool-panel" className="remote-toolbar scroll-viewport" aria-label={t("toolbar")}>
        <span className={`toolbar-status connection-dot${controls.ready ? " online" : ""}`} role="img" aria-label={status.state || t("connecting")} />
        <div className="toolbar-actions" role="toolbar" aria-label={t("toolbar")} aria-orientation="horizontal" onKeyDownCapture={(event) => {
          if (!(event.target instanceof Element) || event.target.closest('[role="menubar"]') || !event.target.closest(".toolbar-action") || event.altKey || event.ctrlKey || event.metaKey) return;
          const buttons = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>(".toolbar-action:not(:disabled):not([hidden])"));
          const current = buttons.indexOf(event.target.closest<HTMLButtonElement>(".toolbar-action")!);
          const delta = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
          if (!delta && event.key !== "Home" && event.key !== "End") return;
          event.preventDefault();
          event.stopPropagation();
          buttons[event.key === "Home" ? 0 : event.key === "End" ? buttons.length - 1 : (current + delta + buttons.length) % buttons.length]?.focus();
        }}>
          {menusMounted && <Menubar.Root value={open ? menu : ""} onValueChange={setMenu} className="session-menubar" aria-label={t("toolbar")}>
            <ToolMenu edge={edge} id="display-menu" label={t("displayMenu")} icon={<Monitor size={18} aria-hidden="true" />}>
              <Menubar.Label className="session-menu-label">{t("pictureSize")}</Menubar.Label>
              {mobile ? <Menubar.RadioGroup value={view.mode} onValueChange={(value) => invoke("mode-" + value)}>
                <Choice value="fit">{t("fit")}</Choice><Choice value="actual">{t("actual")}</Choice>
              </Menubar.RadioGroup> : (["fit", "actual"] as const).map(mode =>
                <Menubar.CheckboxItem key={mode} className="session-menu-item" checked={view.mode === mode}
                  onCheckedChange={() => invoke("mode-" + mode)}>
                  <span className="menu-indicator"><Menubar.ItemIndicator><Check size={15} aria-hidden="true" /></Menubar.ItemIndicator></span>{t(mode)}
                </Menubar.CheckboxItem>)}
              <Submenu label={`${t("resolution")} · ${view.width} × ${view.height}`} disabled={noResize}>
                {controls.desktopMode === "physical" && <Menubar.Item className="session-menu-item" onSelect={() => invoke("restore-display")}>{t("restoreDisplay")}</Menubar.Item>}
                {controls.desktopMode === "physical" && <Menubar.Separator className="session-menu-separator" />}
                {sizes.map(size => <Menubar.Item className="session-menu-item" key={size} onSelect={() => applyPreset(size)}>{size}</Menubar.Item>)}
                <Menubar.Separator className="session-menu-separator" />
                <Menubar.Item className="session-menu-item" onSelect={() => showSettings(0)}>{t("customResolution")}</Menubar.Item>
              </Submenu>
              <Menubar.Separator className="session-menu-separator" />
              <Menubar.Label className="session-menu-label">{t("streamStrategy")}</Menubar.Label>
              <Menubar.RadioGroup value={view.strategy} onValueChange={(value) => choose("stream-strategy", value)}>
                {streamStrategies.map(value => <Choice key={value} value={value}>{t(strategyLabels[value])}</Choice>)}
              </Menubar.RadioGroup>
              {controls.choices.length > 0 && <><Menubar.Separator className="session-menu-separator" /><Submenu label={t("source")} disabled={controls.switchingDesktop}>
                <Menubar.RadioGroup value={controls.desktopMode} onValueChange={(value) => choose("desktop-source", value)}>
                  {controls.choices.map((choice) => <Menubar.RadioItem className="session-menu-item" key={choice.mode} value={choice.mode} disabled={!choice.available && !choice.setup} title={translateClient(choice.reason ?? "")}><span className="menu-indicator"><Menubar.ItemIndicator><Check size={15} aria-hidden="true" /></Menubar.ItemIndicator></span>{translateClient(choice.label)}</Menubar.RadioItem>)}
                </Menubar.RadioGroup>
                {sharedPrimary && (sharedPrimary.available || sharedPrimary.setup || sharedPrimary.reason) && <Menubar.Label className="session-menu-label primary-display-hint">{sharedPrimary.available || sharedPrimary.setup
                  ? t("sharedDesktopHint") : translateClient(sharedPrimary.reason ?? "")}</Menubar.Label>}
              </Submenu></>}
              {controls.desktopMode === "physical" && controls.outputs.length > 0 && <Submenu label={t("monitor")} disabled={controls.switchingDesktop}>
                <Menubar.RadioGroup value={view.output} onValueChange={(value) => choose("monitor-source", value)}>{controls.outputs.map((output) => <Choice key={output.name} value={output.name}>{output.name} · {output.width} × {output.height}</Choice>)}</Menubar.RadioGroup>
              </Submenu>}
              <Menubar.Separator className="session-menu-separator" /><Menubar.Item className="session-menu-item" onSelect={() => showSettings(0)}>{t("moreDisplaySettings")}<SlidersHorizontal className="menu-trailing" size={15} aria-hidden="true" /></Menubar.Item>
            </ToolMenu>
            <ToolMenu edge={edge} id="keyboard-toggle" label={t("keyboardMenu")} icon={mobile ? <Command size={18} aria-hidden="true" /> : <Keyboard size={18} aria-hidden="true" />}>
              {!mobile && <Menubar.CheckboxItem className="session-menu-item" disabled={!controls.ready} checked={!!view.remoteInput} onCheckedChange={value => lifecycle.current?.setRemoteInput(value === true)}>
                <span className="menu-indicator"><Menubar.ItemIndicator><Check size={15} aria-hidden="true" /></Menubar.ItemIndicator></span>{t("remoteInput")}
              </Menubar.CheckboxItem>}
              {!mobile && <Menubar.Item className="session-menu-item" disabled={!controls.ready} onSelect={() => invoke("keyboard-capture")}>{t(view.keyboardCaptured ? "releaseCapture" : "capture")}</Menubar.Item>}
              <Menubar.Separator className="session-menu-separator" />
              {controls.switchApp && <Menubar.Item className="session-menu-item" disabled={!controls.ready || controls.switchingDesktop}
                onSelect={() => controls.switchApp?.()}>{t("switchApp")}{controls.switchAppShortcut && <span className="menu-trailing">{controls.switchAppShortcut}</span>}</Menubar.Item>}
              {!mobile && controls.sendCommandSpace && <Menubar.Item className="session-menu-item" disabled={!controls.ready || controls.switchingDesktop}
                onSelect={() => controls.sendCommandSpace?.()}>{t("sendCommandSpace")}</Menubar.Item>}
              {controls.sendInputSourceShortcut && <Menubar.Item className="session-menu-item" disabled={!controls.ready || controls.switchingDesktop}
                onSelect={() => controls.sendInputSourceShortcut?.()}>{t(controls.inputSourceShortcut === "windows" ? "sendWindowsSpace" : "sendControlSpace")}</Menubar.Item>}
              {controls.requestSecurityOptions && <Menubar.Item className="session-menu-item" disabled={!controls.ready}
                onSelect={() => controls.requestSecurityOptions?.()}>Ctrl+Alt+Del</Menubar.Item>}
              <Menubar.Item className="session-menu-item" disabled={!controls.ready} onSelect={() => showUtility("keyboard")}>{t("sendChord")}<span className="menu-trailing">…</span></Menubar.Item>
              <Menubar.Item className="session-menu-item" onSelect={() => {showSettings(1);setEditingShortcuts(true);}}>{t("shortcutSettings")}</Menubar.Item>
              {!mobile && <Menubar.Item className="session-menu-item" onSelect={() => showUtility("keyboard")}>{t("keyboardHelpTitle")}</Menubar.Item>}
            </ToolMenu>
            <ToolMenu edge={edge} id="clipboard-toggle" label={t("clipboardMenu")} icon={<Clipboard size={18} aria-hidden="true" />}>
              <Menubar.Item className="session-menu-item" disabled={!controls.ready} onSelect={() => invoke("upload-files")}>{t("uploadFiles")}</Menubar.Item>
              <Menubar.Item className="session-menu-item" disabled={!controls.ready} onSelect={() => invoke("upload-directory")}>{t("uploadDirectory")}</Menubar.Item>
              <Menubar.Item className="session-menu-item" disabled={!controls.ready} onSelect={() => invoke("paste-local")}>{t("pasteLocal")}</Menubar.Item>
              <Menubar.Item className="session-menu-item" disabled={!controls.ready} onSelect={() => { invoke("clipboard-get"); showUtility("clipboard"); }}>{t("getClipboard")}</Menubar.Item>
              <Menubar.Separator className="session-menu-separator" />
              <Menubar.Item className="session-menu-item" onSelect={() => showUtility("clipboard")}>{t("input")}<span className="menu-trailing">…</span></Menubar.Item>
            </ToolMenu>
            <ToolMenu edge={edge} id="info-menu" label={t("connectionInfo")} icon={<Activity size={18} aria-hidden="true" />}>
              <Menubar.Label className="session-menu-label connection-state"><span className={controls.ready ? "connection-dot online" : "connection-dot"} aria-hidden="true" /><span aria-live="polite">{status.state}</span></Menubar.Label>
              <div className="session-menu-status">
                {controls.ready && <><PerformanceMeter /><p>{status.performance}</p><p style={{whiteSpace:"pre-line",overflowWrap:"anywhere"}}>{status["video-details"]}</p></>}
                {controls.wanted && <p role="status">{status["desktop-status"]}</p>}
                <p role="status" aria-live="polite">{status.message}</p>
              </div>
              <Menubar.Separator className="session-menu-separator" /><Menubar.Item className="session-menu-item" onSelect={() => showSettings(2)}>{t("about")}</Menubar.Item>
            </ToolMenu>
          </Menubar.Root>}
          <button type="button" id="audio" className="icon-button toolbar-action" title={t(controls.audioEnabled ? "audioOff" : "audioOn")} aria-label={t(controls.audioEnabled ? "audioOff" : "audioOn")} aria-pressed={controls.audioEnabled} disabled={!controls.ready || !controls.audioAvailable}>{controls.audioEnabled ? <Volume2 size={19} aria-hidden="true" /> : <VolumeX size={19} aria-hidden="true" />}</button>
          <button type="button" id="landscape-keyboard" className="icon-button toolbar-action" hidden={!landscape} title={t("showKeyboard")} aria-label={t("showKeyboard")} aria-pressed={false} disabled={!controls.ready}><Keyboard size={19} aria-hidden="true"/></button>
          {landscape && <button type="button" className="icon-button toolbar-action" title={t("mobileShortcuts")} aria-label={t("mobileShortcuts")} aria-pressed={landscapeShortcuts} onClick={() => setLandscapeShortcuts(!landscapeShortcuts)}><List size={19} aria-hidden="true"/></button>}
          <div className="toolbar-end">
            <button type="button" id="settings-toggle" className="icon-button toolbar-action" title={t("settings")} aria-label={t("settings")} onClick={() => showSettings()}><Settings2 size={19} aria-hidden="true" /></button>
            <button type="button" id="fullscreen" hidden={landscape && view.fullscreen} className="icon-button toolbar-action" title={t(view.fullscreen ? "exitFullscreen" : "fullscreen")} aria-label={t(view.fullscreen ? "exitFullscreen" : "fullscreen")} aria-pressed={view.fullscreen}>{view.fullscreen ? <Shrink size={19} aria-hidden="true" /> : <Expand size={19} aria-hidden="true" />}</button>
            {landscape && <a className="icon-button toolbar-action" href={homeHref} onClick={leaveForHome} title={homeLabel} aria-label={homeLabel}><Home size={19} aria-hidden="true"/></a>}
            {landscape && <button type="button" className="icon-button toolbar-action" title={t("restorePortrait")} aria-label={t("restorePortrait")} onClick={() => changeMode(true)}><Smartphone size={19} aria-hidden="true"/></button>}
          </div>
        </div>
      </div>
      <Scrollbars target={toolbarScroll} axis="x" />
      </div>
      </div>
    </aside>
    </div>
    <div hidden aria-hidden="true">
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
    {menusMounted || utility !== null ? <Dialog static open={utility !== null} onClose={() => setUtility(null)} className={`settings-shell ${utility ? "is-open" : ""}`} inert={utility === null} aria-hidden={utility === null}>
      <DialogBackdrop className="settings-backdrop" /><div className="settings-positioner"><DialogPanel className="settings-dialog utility-dialog">
        <header className="settings-heading"><DialogTitle>{t(utility === "keyboard" ? "keyboard" : "clipboard")}</DialogTitle><button type="button" className="icon-button" aria-label={t("closeSettings")} onClick={() => setUtility(null)}><X size={20} aria-hidden="true" /></button></header>
        <div className="scroll-area settings-scroll-area"><div ref={utilityScroll} className="settings-content scroll-viewport" tabIndex={0}>
          {utilityFields.dialog}
        </div><Scrollbars target={utilityScroll} axis="y" /></div>
      </DialogPanel></div>
    </Dialog> : <div hidden>{utilityFields.dialog}</div>}
    {utilityFields.render(<>
      <section id="keyboard-section" hidden={utility !== "keyboard"} className="settings-section">
        <button id="keyboard-capture" hidden={mobile} onClick={() => setUtility(null)} type="button" aria-pressed="false" disabled={!controls.ready} />
        <p id="keyboard-state" hidden={mobile} />{!mobile && <p>{t("keyboardHelp")}</p>}
        <fieldset id="shortcut-modifiers"><legend>{t("chord")}</legend><label><input id="shortcut-ctrl" type="checkbox" /> Ctrl</label><label><input id="shortcut-alt" type="checkbox" /> Alt</label><label><input id="shortcut-shift" type="checkbox" /> Shift</label><label><input id="shortcut-super" type="checkbox" /> Super</label></fieldset>
        <div><label htmlFor="shortcut-key-trigger">{t("mainKey")}</label><Select active={utility === "keyboard"} id="shortcut-key" aria-label={t("mainKey")} /></div>
        <button id="send-shortcut" type="button" disabled={!controls.ready}>{t("sendChord")}</button>
      </section>
      <section id="clipboard-section" hidden={utility !== "clipboard"} className="settings-section">
        <div className="text-controls"><label htmlFor="text">{t("input")}</label><ScrollTextarea id="text" rows={5} spellCheck={false} autoComplete="off" />
          <div className="clipboard-actions"><button id="send-text" type="button" disabled={!controls.ready}>{t("sendText")}</button><button id="clipboard-get" type="button" disabled={!controls.ready}>{t("getClipboard")}</button><button id="clipboard-set" type="button" disabled={!controls.ready}>{t("setClipboard")}</button><button id="paste-local" type="button" disabled={!controls.ready}>{t("pasteLocal")}</button></div>
        </div>
      </section>
    </>)}
    {menusMounted || settingsOpen ? <Dialog static open={settingsOpen} onClose={() => {setSettingsOpen(false);setEditingShortcuts(false);}} className={`settings-shell ${settingsOpen ? "is-open" : ""}`} inert={!settingsOpen} aria-hidden={!settingsOpen}>
      <DialogBackdrop className="settings-backdrop" />
      <div className="settings-positioner">
        <DialogPanel className="settings-dialog">
          <header className="settings-heading settings-heading-compact"><DialogTitle>{t("settings")}</DialogTitle><button type="button" className="icon-button" aria-label={t("closeSettings")} onClick={() => {setSettingsOpen(false);setEditingShortcuts(false);}} data-autofocus><X size={20} aria-hidden="true" /></button></header>
          {!showDeck && editor}
          <TabGroup hidden={editingShortcuts && !showDeck} className="settings-body" selectedIndex={settingsTab} onChange={setSettingsTab}>
            <TabList className="settings-tabs"><Tab><SlidersHorizontal size={16} aria-hidden="true" />{t("displayMenu")}</Tab><Tab><Palette size={16} aria-hidden="true" />{t("preferences")}</Tab><Tab><Info size={16} aria-hidden="true" />{t("about")}</Tab></TabList>
            <div className="scroll-area settings-scroll-area"><TabPanels ref={settingsScroll} className="settings-content scroll-viewport" tabIndex={0}>
              <TabPanel unmount={false}>{displayFields.dialog}</TabPanel>
              <TabPanel unmount={false}>{preferences.dialog}</TabPanel>
              <TabPanel unmount={false}>{about.dialog}</TabPanel>
            </TabPanels><Scrollbars target={settingsScroll} axis="y" /></div>
          </TabGroup>
        </DialogPanel>
      </div>
    </Dialog> : <div hidden>{displayFields.dialog}{preferences.dialog}{about.dialog}</div>}
    {strategyField.render(<>
    <div className="preference-field">
      <label htmlFor="stream-strategy-trigger">{t("streamStrategy")}</label>
      <Select active={settingsVisible} id="stream-strategy" aria-label={t("streamStrategy")} defaultValue="auto">
        {streamStrategies.map(value => <option key={value} value={value}>{t(strategyLabels[value])}</option>)}
      </Select>
    </div>
    <div className="preference-field">
      <label htmlFor="video-transport-trigger">{t("videoTransport")}</label>
      <Select active={settingsVisible} id="video-transport" disabled={controls.switchingDesktop || controls.authorizationPending} aria-label={t("videoTransport")} defaultValue="auto">
        {videoTransports.map(value => <option key={value} value={value}>{value === "auto" ? t("automatic") : value === "webrtc" ? "WebRTC" : "WebSocket"}</option>)}
      </Select>
    </div>
    </>)}
    {displayFields.render(<>
        {controls.toggleStandby && <section className="settings-section">
          <Switch label={t("displayStandby")} checked={!!controls.standby}
            disabled={!controls.ready || controls.switchingDesktop || (!controls.standby && !canUseVirtual && controls.desktopMode !== "virtual")}
            onChange={controls.toggleStandby}/>
        </section>}
        <section id="settings-section" className="settings-section"><h3>{t("resolution")}</h3>
          {controls.desktopMode === "physical" && controls.resizeAvailable && <p>{t("fitHint")}</p>}
          <div hidden={controls.desktopMode !== "physical" || !controls.resizeAvailable}><button id="restore-display" type="button" disabled={noResize}>{t("restoreDisplay")}</button></div>
          {!controls.resizeAvailable && <p>{t("physicalResize")}</p>}
          {showDeck && !noResize && <label className="touch-option">{t("displayPresets")}
            <select value="" onChange={e => applyPreset(e.target.value)}>
              <option value="" disabled>{view.width} × {view.height}</option>
              {sizes.map(size => <option key={size}>{size}</option>)}
            </select>
          </label>}
          <form hidden={showDeck && !controls.resizeAvailable} id="resize" className="resolution-grid" aria-label={t("resolution")}>
            <div><label htmlFor="width">{t("width")}</label><input id="width" type="number" min="320" max="3840" step="1" defaultValue="1280" required disabled={noResize} /></div>
            <div><label htmlFor="height">{t("height")}</label><input id="height" type="number" min="200" max="2160" step="1" defaultValue="720" required disabled={noResize} /></div>
            <button id="apply-size" type="submit" disabled={noResize}>{t("resize")}</button>
          </form>
        </section>
        <section id="stream-section" className="settings-section"><h3>{t("streamSettings")}</h3>
          <div className="preference-field"><label htmlFor="video-codec-trigger">{t("videoCodec")}</label>
            <Select active={settingsVisible} id="video-codec" aria-label={t("videoCodec")} defaultValue="auto">
              <option value="auto">{view.transport === "websocket" ? t("automatic") : t("autoCodec")}</option>
              <option value="h265" disabled={view.transport === "websocket"}>H.265</option>
              <option value="h264">H.264</option>
              <option value="jpeg" disabled={view.transport === "webrtc"}>JPEG</option>
            </Select>
          </div>
          <div className="preference-field"><label htmlFor="encoder-backend-trigger">{t("encoderBackend")}</label><Select active={settingsVisible} id="encoder-backend" aria-label={t("encoderBackend")} defaultValue="auto"><option value="auto">{t("automatic")}</option><option value="vaapi">VA-API</option><option value="nvenc">NVENC</option><option value="qsv">Intel QSV</option><option value="amf">AMF</option><option value="videotoolbox">VideoToolbox</option></Select></div>
          <div className="encoder-info"><span>{t("activeEncoder")}</span><span id="encoder-status" role="status" /></div>
          {strategyField.dialog}
          <p>{t("transportHelp")}</p>
          {!showDeck && view.transport === "auto" && <p>{t("streamHelp")}</p>}
        </section>
    </>)}
    {preferences.render(<>
        <section id="preferences-section" className="settings-section">{showDeck && <h3>{t("preferences")}</h3>}
          <div className="preference-field"><label htmlFor="language-trigger">{t("language")}</label><Select active={settingsVisible} id="language" aria-label={t("language")} value={language} onChange={(event) => { const value = event.target.value as LanguagePreference; savePreference(languageKey, value); setLanguage(value); }}><option value="system">{t("browser")}</option><option value="zh">简体中文</option><option value="en">English</option></Select></div>
          <div className="preference-field"><label htmlFor="theme-trigger">{t("theme")}</label><Select active={settingsVisible} id="theme" aria-label={t("theme")} value={theme} onChange={(event) => { const value = event.target.value as ThemePreference; savePreference(themeKey, value); setTheme(value); }}><option value="system">{t("system")}</option><option value="light">{t("light")}</option><option value="dark">{t("dark")}</option></Select></div>
          {view.macCursor && <div className="preference-field">
            <label htmlFor="mac-cursor-trigger">{t("macCursor")}</label>
            <Select active={settingsVisible} id="mac-cursor" aria-label={t("macCursor")} value={view.macCursor}
              onChange={event => lifecycle.current?.setMacCursor(event.target.value === "always" ? "always" : "system")}>
              <option value="always">{t("cursorAlways")}</option>
              <option value="system">{t("system")}</option>
            </Select>
          </div>}
          {!showDeck && <button className="dock-action configure-shortcuts" type="button" onClick={()=>setEditingShortcuts(true)}>{t("shortcutSettings")}<ChevronRight size={16}/></button>}
          {!showDeck && syncFailed && <p role="status">{t("syncRetry")}</p>}
        </section>
        {(mobile || showDeck) && <TouchOptions value={touch} change={next => {
          savePreference(touchKey, JSON.stringify(next));
          setTouch(next);
        }}>
          <div className="preference-field">
            <label htmlFor="screen-control-trigger">{t("screenControlMode")}</label>
            <Select active={settingsVisible} id="screen-control" aria-label={t("screenControlMode")} value={screenControl} onChange={(event) => {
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
      <section className="settings-section about-section" aria-label={t("about")}>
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
          <a href="https://github.com/ponzS/lightos-remote-desktop" target="_blank" rel="noreferrer">{t("projectRepository")}</a>
          <a href="https://github.com/ponzS/lightos-remote-desktop/releases" target="_blank" rel="noreferrer">{t("releaseNotes")}</a>
          <a href="https://github.com/ponzS/lightos-remote-desktop/issues" target="_blank" rel="noreferrer">{t("reportIssue")}</a>
        </div>
        <a className="about-license" href="https://github.com/ponzS/lightos-remote-desktop/blob/main/LICENSE"
          target="_blank" rel="noreferrer">PolyForm Noncommercial License 1.0.0</a>
      </section>
    )}
  </main><Scrollbars target={viewport} /></div>;
}

export default function App(props: AppProps) {
  return <Workspace {...props} />;
}
