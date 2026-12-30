import { useLayoutEffect, useRef, useState, type MouseEventHandler, type ReactNode } from "react";
import { Dialog, DialogBackdrop, DialogPanel, Tab, TabGroup, TabList, TabPanel, TabPanels } from "@headlessui/react";
import { ChevronRight, Download, Expand, FileUp, Folder, Keyboard, Monitor, Shrink, SlidersHorizontal, X } from "lucide-react";
import { UploadPicker } from "./UploadPicker";
import { FileBrowser } from "./FileBrowser";
import { DesktopDrawerHandle } from "./DesktopDrawerHandle";
import { ModePicker } from "./ControlSettings";
import { useTranslation } from "react-i18next";
import { translateClient } from "./i18n";
import { PerformanceMeter } from "./PerformanceMeter";
import { Scrollbars } from "./ScrollArea";
import { Select } from "./Select";
import type { ControlState, SessionView } from "./types";
import "./desktop-toolbar.css";

const tabs = [
  { id: "display", label: "displayMenu", icon: Monitor },
  { id: "files", label: "files", icon: Folder },
  { id: "general", label: "general", icon: SlidersHorizontal },
] as const;
export type DesktopToolTab = (typeof tabs)[number]["id"];

export function DrawerGroup({ title, id, className = "", children }: { title: string; id?: string; className?: string; children: ReactNode }) {
  return <section id={id} className={`desktop-drawer-group ${className}`} aria-label={title}>
    <h3>{title}</h3><div className="desktop-drawer-rows">{children}</div>
  </section>;
}

function Row({ label, children }: { label: ReactNode; children: ReactNode }) {
  return <div className="desktop-drawer-row"><span className="desktop-drawer-label">{label}</span>{children}</div>;
}

function Action({ id, label, onClick, disabled, trailing, opens }: {
  id?: string; label: string; onClick: () => void; disabled?: boolean; trailing?: ReactNode; opens?: boolean;
}) {
  return <button id={id} type="button" className="desktop-drawer-row desktop-drawer-action" disabled={disabled} onClick={onClick}>
    <span className="desktop-drawer-label">{label}</span>
    {trailing && <span className="desktop-drawer-value">{trailing}</span>}
    {opens && <ChevronRight className="desktop-drawer-chevron" size={15} aria-hidden="true" />}
  </button>;
}

export function Toggle({ label, checked, disabled, onClick }: { label: string; checked: boolean; disabled?: boolean; onClick: () => void }) {
  return <button type="button" className="desktop-drawer-row desktop-drawer-action" role="switch" aria-checked={checked} disabled={disabled} onClick={onClick}>
    <span className="desktop-drawer-label">{label}</span><span className="desktop-drawer-switch" aria-hidden="true" />
  </button>;
}

function DrawerPage({ label, children }: { label: string; children: ReactNode }) {
  const scroll = useRef<HTMLDivElement>(null);
  return <TabPanel unmount={false} className="desktop-drawer-scroll-area scroll-area">
    <div ref={scroll} className="desktop-drawer-scroll scroll-viewport" tabIndex={0} aria-label={label}>{children}</div>
    <Scrollbars target={scroll} axis="y" />
  </TabPanel>;
}

interface DesktopToolbarProps {
  enabled: boolean;
  open: boolean;
  onOpen: () => void;
  onClose: () => void;
  tab: DesktopToolTab;
  onTabChange: (tab: DesktopToolTab) => void;
  controls: ControlState;
  view: SessionView;
  status: Record<string, string>;
  invoke: (id: string) => void;
  choose: (id: string, value: string) => void;
  setRemoteInput: (enabled: boolean) => void;
  mobileControls?: { showKeyboard: () => void; shortcuts: boolean; toggleShortcuts: () => void;
    shortcutEditor: ReactNode; editShortcuts: () => void;
    changeLayout: (mobile: boolean) => void; homeHref: string; homeLabel: string; leaveForHome: MouseEventHandler<HTMLAnchorElement> };
  displaySettings: ReactNode;
  fileSetup?: ReactNode;
  audioSetup?: {label: string; run: () => void};
  audioNotice?: string;
  clipboardSettings: ReactNode;
  appearanceSettings: ReactNode;
  about: ReactNode;
}

export function DesktopToolbar({ enabled, open, onOpen, onClose, tab, onTabChange, controls, view, status, invoke, choose, setRemoteInput, mobileControls,
    displaySettings, fileSetup, audioSetup, audioNotice, clipboardSettings, appearanceSettings, about }: DesktopToolbarProps) {
  const { t } = useTranslation();
  const [detailsOpen, setDetailsOpen] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const [picking, setPicking] = useState(false);
  useLayoutEffect(() => {
    if (!open || tab !== "files" || !controls.upload) setPicking(false);
  }, [open, tab, controls.upload?.session]);
  useLayoutEffect(() => {
    if (!open || tab !== "files" || !controls.fileSession) setBrowsing(false);
  }, [open, tab, controls.fileSession]);
  const shortcutHost = useRef<HTMLDivElement>(null);
  const shortcutEditor = mobileControls?.shortcutEditor;
  const editing = !!shortcutEditor;
  const wasEditing = useRef(false);
  useLayoutEffect(() => {
    if (open && tab === "general" && editing !== wasEditing.current) {
      const focus = editing ? shortcutHost.current?.querySelector<HTMLButtonElement>("header button")
        : document.getElementById("drawer-edit-shortcuts");
      focus?.focus();
    }
    wasEditing.current = editing;
  }, [editing, open, tab]);
  const currentSource = controls.choices.find(choice => choice.mode === controls.desktopMode);
  const unavailable = controls.choices.find(choice => choice.mode === "virtual" && !choice.available && !choice.setup);
  const sourceHint = translateClient(unavailable?.reason ?? "");
  const connectionState = controls.protectedDesktop ? t("protectedDesktopPaused") : controls.ready ? translateClient("Connected")
    : controls.authorizationPending ? t("authorizationWaiting") : controls.recovery ? t("connectionLost")
    : t(controls.wanted ? "connectingDesktop" : "desktopNotConnected");
  const displayActive = open && tab === "display";

  return <>
    <DesktopDrawerHandle enabled={enabled} open={open} onOpen={onOpen} />
    <Dialog static open={open} onClose={onClose} className={`desktop-drawer-shell${open ? " is-open" : ""}`}
      inert={!open} aria-hidden={!open} aria-label={t("settings")}>
      <DialogBackdrop className="desktop-drawer-backdrop" />
      <DialogPanel id="tool-panel" className="desktop-drawer-panel">
        <header className="desktop-drawer-header">
          <div className="desktop-drawer-status" role="status">
            <span className={`connection-dot${controls.ready ? " online" : ""}`} aria-hidden="true" />{connectionState}
          </div>
          <button type="button" className="icon-button desktop-drawer-close" data-autofocus aria-label={t("close")} onClick={onClose}><X size={18} aria-hidden="true" /></button>
        </header>
        <TabGroup className="desktop-drawer-body" selectedIndex={tabs.findIndex(item => item.id === tab)} onChange={index => onTabChange(tabs[index].id)}>
          <nav className="desktop-drawer-navigation" aria-label={t("settings")}>
            <TabList className="desktop-drawer-tabs" aria-label={t("settings")}>
              {tabs.map(({ id, label, icon: Icon }) => <Tab type="button" key={id}><Icon size={16} strokeWidth={1.9} aria-hidden="true" /><span>{t(label)}</span></Tab>)}
            </TabList>
          </nav>
          <TabPanels className="desktop-drawer-pages">
            <DrawerPage label={t("displayMenu")}>
              {mobileControls && <section className="desktop-drawer-group desktop-drawer-mobile-controls" aria-label={t("controlLayout")}>
                <div className="desktop-drawer-rows">
                  <ModePicker mobile={false} change={mobileControls.changeLayout} />
                  <Action label={t("openSystemKeyboard")} trailing={<Keyboard size={16} aria-hidden="true" />}
                    onClick={mobileControls.showKeyboard} disabled={!controls.ready} />
                </div>
              </section>}
              <DrawerGroup title={t("picture")}>
                <Toggle label={t("adaptPicture")} checked={view.mode === "fit"} onClick={() => invoke("mode-fit")} />
                <Action label={t(view.fullscreen ? "exitFullscreen" : "fullscreen")} onClick={() => invoke("fullscreen")}
                  trailing={view.fullscreen ? <Shrink size={16} aria-hidden="true" /> : <Expand size={16} aria-hidden="true" />} />
                {audioSetup
                  ? <Action label={t("remoteAudio")} trailing={audioSetup.label} onClick={audioSetup.run} opens />
                  : <Toggle label={t("remoteAudio")} checked={controls.audioEnabled} disabled={!controls.ready || !controls.audioAvailable} onClick={() => invoke("audio")} />}
                {audioNotice && <p className="desktop-drawer-note" role="status">{audioNotice}</p>}
                {controls.choices.length > 0 && <Row label={<label htmlFor="drawer-source-trigger">{t("source")}</label>}>
                  <Select id="drawer-source" active={displayActive} value={currentSource?.mode ?? ""} disabled={controls.switchingDesktop} aria-label={t("source")}
                    onChange={event => choose("desktop-source", event.target.value)}>
                    {!currentSource && <option value="" disabled hidden>—</option>}
                    {controls.choices.map(choice => <option key={choice.mode} value={choice.mode} title={translateClient(choice.reason ?? "")}
                      disabled={!choice.available && !choice.setup}>{translateClient(choice.label)}</option>)}
                  </Select>
                </Row>}
                {controls.desktopMode === "physical" && controls.outputs.length > 0 && <Row label={<label htmlFor="drawer-monitor-trigger">{t("monitor")}</label>}>
                  <Select id="drawer-monitor" active={displayActive} value={view.output} disabled={controls.switchingDesktop} aria-label={t("monitor")}
                    onChange={event => choose("monitor-source", event.target.value)}>
                    {controls.outputs.map(output => <option key={output.name} value={output.name}>{output.name} · {output.width} × {output.height}</option>)}
                  </Select>
                </Row>}
                {sourceHint && <p className="desktop-drawer-note">{sourceHint}</p>}
              </DrawerGroup>
              {mobileControls && <DrawerGroup title={t("session")}>
                <Toggle label={t("mobileShortcuts")} checked={mobileControls.shortcuts} onClick={mobileControls.toggleShortcuts} />
                <a className="desktop-drawer-row desktop-drawer-action desktop-drawer-link" href={mobileControls.homeHref} onClick={mobileControls.leaveForHome}>
                  <span className="desktop-drawer-label">{mobileControls.homeLabel}</span><ChevronRight className="desktop-drawer-chevron" size={15} aria-hidden="true" />
                </a>
              </DrawerGroup>}
              {displaySettings}
            </DrawerPage>
            <DrawerPage label={t("files")}>
              {fileSetup}
              {(!fileSetup || controls.upload) && <DrawerGroup title={t("toRemote")}>
                <Action label={t("uploadFiles")} trailing={<FileUp size={17} />} disabled={!controls.upload} onClick={() => setPicking(true)} />
              </DrawerGroup>}
              {!fileSetup && <DrawerGroup title={t("fromRemote")}>
                <Action label={t("browseFiles")} trailing={<Download size={17} />} disabled={!controls.fileSession} onClick={() => setBrowsing(true)} />
              </DrawerGroup>}
              {controls.clipboardLocked && controls.ready && <p className="desktop-drawer-hint" role="status">{t("filesLocked")}</p>}
              {picking && open && tab === "files" && controls.upload &&
                <UploadPicker key={controls.upload.session} target={controls.upload} close={() => setPicking(false)} />}
              {browsing && open && tab === "files" && controls.fileSession &&
                <FileBrowser key={controls.fileSession} session={controls.fileSession} close={() => setBrowsing(false)} />}
            </DrawerPage>
            <DrawerPage label={t("general")}>
              <DrawerGroup title={t("inputAndClipboard")} id="drawer-input">
                <Toggle label={t("remoteInput")} checked={view.remoteInput ?? true} disabled={!controls.ready} onClick={() => setRemoteInput(!(view.remoteInput ?? true))} />
                {clipboardSettings}
                {mobileControls && !editing && <Action id="drawer-edit-shortcuts" label={t("shortcutToolbarSettings")} opens onClick={mobileControls.editShortcuts} />}
              </DrawerGroup>
              {editing && <div ref={shortcutHost} className="desktop-drawer-shortcuts">{shortcutEditor}</div>}
              {appearanceSettings}
              <DrawerGroup title={t("session")}>
                <details className="desktop-drawer-disclosure" onToggle={event => setDetailsOpen(event.currentTarget.open)}>
                  <summary className="desktop-drawer-row desktop-drawer-action"><span className="desktop-drawer-label">{t("connectionInfo")}</span><ChevronRight className="desktop-drawer-chevron" size={15} aria-hidden="true" /></summary>
                  {open && tab === "general" && detailsOpen && <div className="desktop-drawer-details">
                    {controls.ready && <><PerformanceMeter /><p>{status.performance}</p><p>{status["video-details"]}</p></>}
                    {controls.wanted && <p role="status">{status["desktop-status"] || connectionState}</p>}
                    {status.message !== status["desktop-status"] && <p role="status">{status.message}</p>}
                  </div>}
                </details>
              </DrawerGroup>
              {about}
            </DrawerPage>
          </TabPanels>
        </TabGroup>
      </DialogPanel>
    </Dialog>
  </>;
}
