import { Select } from "./Select";
import { PerformanceMeter } from "./PerformanceMeter";
import { useCallback, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { ChevronRight } from "lucide-react";
import type { ControlState, SessionView } from "./types";
import { translateClient } from "./i18n";
import type { TouchPreferences } from "./preferences";

// The session client binds directly to the native controls. Keep their DOM
// identity and unsubmitted edits as the form moves between the dialog and dock.
export function useSettingsSection(docked: boolean) {
  const [host] = useState(() => document.createElement("div"));
  const mount = useCallback((slot: HTMLDivElement | null) => {
    if (slot && host.parentElement !== slot) slot.append(host);
  }, [host]);
  return {
    dock: <div ref={docked ? mount : undefined}/>,
    dialog: <div ref={docked ? undefined : mount}/>,
    render: (children: ReactNode) => createPortal(children, host),
  };
}

export function SettingsGroup({ mobile, title, id, className = "", hidden, children }: {
  mobile: boolean; title?: string; id?: string; className?: string; hidden?: boolean; children: ReactNode;
}) {
  return <section id={id} hidden={hidden} className={`${mobile ? "settings-section" : "desktop-drawer-group"} ${className}`} aria-label={title}>
    {title && <h3>{title}</h3>}
    <div className={mobile ? "mobile-settings-rows" : "desktop-drawer-rows"}>{children}</div>
  </section>;
}

interface PickerProps {
  label: string;
  options: [ReactNode, ReactNode];
  first: boolean | null;
  allowReselect?: boolean;
  change: (first: boolean) => void;
}
export function Picker({label, options, first, allowReselect, change}: PickerProps) {
  return <div className="choice-row">
    <span>{label}</span>
    <div className="choice-control" role="group" aria-label={label} data-first={first ?? "none"}>
      {options.map((item,i) => <button key={i} type="button" aria-pressed={first===(i===0)}
        onClick={() => { if (allowReselect || first !== (i===0)) change(i===0); }}>{item}</button>)}
    </div>
  </div>;
}

export function Switch({label, checked, disabled, onChange}: {label:string; checked:boolean; disabled?:boolean; onChange:()=>void}) {
  return <label className="touch-option"><span>{label}</span><input type="checkbox" role="switch"
    className="switch-track" checked={checked} disabled={disabled} onChange={onChange}/></label>;
}

export function TouchOptions({mobile, value, change, children}: {mobile:boolean; value:TouchPreferences; change:(value:TouchPreferences)=>void; children:ReactNode}) {
  const {t} = useTranslation();
  const labels = {pointer:t("pointerSpeed"), scroll:t("scrollSpeed"), natural:t("naturalScroll"),
    inertia:t("momentum"), tap:t("tapClick"), haptics:t("haptics")};
  return <SettingsGroup mobile={mobile} className="touch-options" title={t("trackpadSettings")}>
    {children}
    {(["pointer","scroll"] as const).map(key => <label key={key} className="touch-option">{labels[key]}
      <input type="range" min=".4" max="2" step=".1" value={value[key]}
        onChange={event => change({...value,[key]:event.target.valueAsNumber})}/>
    </label>)}
    {(["natural","inertia","tap","haptics"] as const).map(key =>
      <Switch key={key} label={labels[key]} checked={value[key]} onChange={()=>change({...value,[key]:!value[key]})}/>)}
  </SettingsGroup>;
}

const sizes = ["1280×720", "1600×900", "1920×1080", "2560×1440", "3840×2160", "1080×1920"];

type PictureScaleProps = {
  controls: ControlState;
  view: SessionView;
  mobile: boolean;
  active: boolean;
  invoke: (name: string) => void;
  applyPreset: (size: string) => void;
  selectCustom: () => void;
};

export function PictureScale({ controls, view, mobile, active, invoke, applyPreset, selectCustom }: PictureScaleProps) {
  const { t } = useTranslation();
  const activeScale = view.mode;
  const currentSize = `${view.width}×${view.height}`;
  const noResize = !controls.ready || controls.switchingDesktop || !controls.resizeAvailable;
  const label = t("mobilePresets");
  const value = sizes.includes(currentSize) ? currentSize : "";
  const options = <>
    <option value="" disabled hidden>{t("chooseResolution")}</option>
    {sizes.map(size => <option key={size} value={size}>
      {size.replace("×", " × ")}{size === "1080×1920" ? " · " + t("portrait") : ""}
    </option>)}
  </>;
  return <>
    <div className="choice-row picture-scale">
      <span>{t("screenSize")}</span>
      <div className="choice-control" role="group" aria-label={t("screenSize")} data-scale={activeScale}>
        <button type="button" aria-pressed={activeScale === "fit"}
          onClick={() => { if (activeScale !== "fit") invoke("mode-fit"); }}>{t("fit")}</button>
        <button type="button" aria-pressed={activeScale === "original"}
          onClick={() => invoke("mode-actual")}>{t("actual")}</button>
        <button type="button" aria-pressed={activeScale === "manual"} aria-expanded={activeScale === "manual"}
          aria-controls="custom-resolution" onClick={() => { if (activeScale !== "manual") selectCustom(); }}>{t("custom")}</button>
      </div>
    </div>
    {activeScale === "manual" && <div id="custom-resolution">
      {!controls.resizeAvailable ? <p>{t("physicalResize")}</p> : <>
        {mobile ? <label className="touch-option">{label}
          <select aria-label={label} disabled={noResize} value={value}
            onChange={event => applyPreset(event.target.value)}>{options}</select>
        </label> : <div className="preference-field">
          <label htmlFor="drawer-resolution-trigger">{label}</label>
          <Select id="drawer-resolution" active={active} aria-label={label} disabled={noResize} value={value}
            onChange={event => applyPreset(event.target.value)}>{options}</Select>
        </div>}
        {view.presetFallback
          ? <p role="status">{t("presetFallback",{size:view.presetFallback})}</p>
          : controls.desktopMode === "physical" && <p>{t("resolutionHint")}</p>}
      </>}
    </div>}
  </>;
}

type DockSettingsProps = {
  meterVisible: boolean;
  connectionToggle?: ReactNode;
  controls: ControlState;
  view: SessionView;
  status: Record<string,string>;
  editShortcuts:()=>void;
  syncFailed:boolean;
  inputPickers: ReactNode;
  streamOptions: ReactNode;
  display: ReactNode;
  preferences: ReactNode;
  about: ReactNode;
  pictureScale: ReactNode;
  clipboard: ReactNode;
  choose: (name:string,value:string)=>void;
  invoke: (name:string)=>void;
};

export function DockSettings({meterVisible,connectionToggle,controls,view,status,inputPickers,editShortcuts,syncFailed,streamOptions,display,preferences,about,clipboard,pictureScale,choose,invoke}:DockSettingsProps) {
  const { t } = useTranslation();
  const [expanded, setExpanded] = useState(false);
  const unavailable = controls.choices.find(choice => choice.mode === "virtual" && !choice.available && !choice.setup);
  return <>
    <SettingsGroup mobile title={t("general")}>
      {streamOptions}{inputPickers}
      <button className="dock-action" type="button" onClick={editShortcuts}>{t("shortcutToolbarSettings")}<ChevronRight size={16}/></button>
      {syncFailed && <p role="status">{t("syncRetry")}</p>}
    </SettingsGroup>
    <SettingsGroup mobile title={t("deviceAndAudio")}>
      {!!controls.choices.length && <label className="touch-option">{t("source")}
        <select value={controls.desktopMode} disabled={controls.switchingDesktop} onChange={e=>choose("desktop-source",e.target.value)}>
          {controls.choices.map(c=><option key={c.mode} value={c.mode} disabled={!c.available && !c.setup}>{translateClient(c.label)}</option>)}
        </select></label>}
      {unavailable?.reason && <p role="status">{translateClient(unavailable.reason)}</p>}
      {controls.desktopMode==="physical" && controls.outputs.length>0 && <label className="touch-option">{t("monitor")}
        <select value={view.output} disabled={controls.switchingDesktop} onChange={e=>choose("monitor-source",e.target.value)}>
          {controls.outputs.map(o=><option key={o.name} value={o.name}>{o.name} · {o.width} × {o.height}</option>)}
        </select></label>}
      <Switch label={t("sound")} disabled={!controls.ready || !controls.audioAvailable}
        checked={controls.audioEnabled} onChange={()=>invoke("audio")}/>
      {pictureScale}
    </SettingsGroup>
    {display}
    {preferences}
    <SettingsGroup mobile title={t("session")} className="dock-connection">
      {clipboard}
      {connectionToggle}
      <details onToggle={event => setExpanded(event.currentTarget.open)}>
        <summary>{t("connectionInfo")}<ChevronRight size={16} aria-hidden="true" /></summary>
        {expanded && meterVisible && <div className="dock-connection-info">
          <p>{status.state}</p>
          {controls.ready && <>
            <PerformanceMeter />
            <p>{status.performance}</p>
            <p>{status["video-details"]}</p>
          </>}
          {controls.wanted && <>
            {status["desktop-status"] && <p>{status["desktop-status"]}</p>}
            {status.message && status.message !== status["desktop-status"] && <p>{status.message}</p>}
          </>}
        </div>}
      </details>
    </SettingsGroup>
    {about}
    {controls.wanted && <SettingsGroup mobile className="session-action">
      <button type="button" className="dock-action" onClick={()=>invoke("connection")}>{t("disconnectSession")}</button>
    </SettingsGroup>}
  </>;
}
