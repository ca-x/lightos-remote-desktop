import { PerformanceMeter } from "./PerformanceMeter";
import { useCallback, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { ChevronRight, Monitor, Smartphone } from "lucide-react";
import type { ControlState, SessionView } from "./types";
import { isMobilePlatform } from "./platform";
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

export function ModePicker({mobile, change}: {mobile: boolean; change: (mobile: boolean) => void}) {
  const {t} = useTranslation();
  return <Picker label={t("controlLayout")} first={mobile} change={change} options={[
    <><Smartphone size={15}/>{t("mobileLayout")}</>, <><Monitor size={15}/>{t("pcLayout")}</>
  ]}/>;
}

export function Switch({label, checked, disabled, onChange}: {label:string; checked:boolean; disabled?:boolean; onChange:()=>void}) {
  return <label className="touch-option"><span>{label}</span><input type="checkbox" role="switch"
    className="switch-track" checked={checked} disabled={disabled} onChange={onChange}/></label>;
}

export function TouchOptions({value, change, children}: {value:TouchPreferences; change:(value:TouchPreferences)=>void; children:ReactNode}) {
  const {t} = useTranslation();
  const labels = {pointer:t("pointerSpeed"), scroll:t("scrollSpeed"), natural:t("naturalScroll"),
    inertia:t("momentum"), tap:t("tapClick"), haptics:t("haptics")};
  return <section className="settings-section touch-options"><h3>{t("trackpadSettings")}</h3>
    {children}
    {(["pointer","scroll"] as const).map(key => <label key={key} className="touch-option">{labels[key]}
      <input type="range" min=".4" max="2" step=".1" value={value[key]}
        onChange={event => change({...value,[key]:event.target.valueAsNumber})}/>
    </label>)}
    {(["natural","inertia","tap","haptics"] as const).map(key =>
      <Switch key={key} label={labels[key]} checked={value[key]} onChange={()=>change({...value,[key]:!value[key]})}/>)}
  </section>;
}

export const sizes = ["1280×720", "1600×900", "1920×1080", "2560×1440"];
type DockSettingsProps = {
  meterVisible: boolean;
  connectionToggle?: ReactNode;
  controls: ControlState;
  view: SessionView;
  status: Record<string,string>;
  mode: ReactNode;
  editShortcuts:()=>void;
  syncFailed:boolean;
  inputPickers: ReactNode;
  strategy: ReactNode;
  display: ReactNode;
  preferences: ReactNode;
  about: ReactNode;
  setRemoteInput?: (value:boolean)=>void;
  utility: (type:"keyboard"|"clipboard")=>void;
  choose: (name:string,value:string)=>void;
  invoke: (name:string)=>void;
};

export function DockSettings({meterVisible,connectionToggle,controls,view,status,mode,inputPickers,editShortcuts,syncFailed,strategy,display,preferences,about,utility,choose,invoke,setRemoteInput}:DockSettingsProps) {
  const { t } = useTranslation();
  const unavailable = controls.choices.find(choice => choice.mode === "virtual" && !choice.available && !choice.setup);
  return <>
    <section className="settings-section dock-choices">{strategy}{mode}{inputPickers}
      <button className="dock-action" type="button" onClick={editShortcuts}>{t("shortcutToolbarSettings")}<ChevronRight size={16}/></button>
      {syncFailed && <p role="status">{t("syncRetry")}</p>}
    </section>
    <section className="settings-section"><h3>{t("deviceAndAudio")}</h3>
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
      <Picker label={t("pictureSize")} allowReselect={!isMobilePlatform()}
        first={view.mode==="fit" ? true : view.mode==="actual" ? false : null} options={[t("fit"),t("actual")]}
        change={fit=>invoke(fit?"mode-fit":"mode-actual")}/>
    </section>
    {display}
    <section className="settings-section"><h3>{t("inputSettings")}</h3>
      {setRemoteInput && <Switch label={t("remoteInput")} checked={!!view.remoteInput} disabled={!controls.ready}
        onChange={()=>setRemoteInput(!view.remoteInput)}/>}
      {controls.switchApp && <button type="button" className="dock-action" disabled={!controls.ready || controls.switchingDesktop}
        onClick={() => controls.switchApp?.()}>{t("switchApp")}{controls.switchAppShortcut && <span>{controls.switchAppShortcut}</span>}</button>}
      <button type="button" className="dock-action" disabled={!controls.ready} onClick={()=>utility("keyboard")}>{t("sendChord")}<ChevronRight size={16}/></button>
      <button type="button" className="dock-action" onClick={()=>utility("clipboard")}>{t("clipboard")}<ChevronRight size={16}/></button>
    </section>
    {preferences}
    <section className="settings-section">{connectionToggle}<h3>{t("connectionInfo")}</h3>
      <p>{status.state}</p>
      {controls.ready && <>
        {meterVisible && <PerformanceMeter />}
        <p>{status.performance}</p>
        <p style={{whiteSpace:"pre-line",overflowWrap:"anywhere"}}>{status["video-details"]}</p>
      </>}
      {controls.wanted && (status["desktop-status"] || status.message) && <details>
        <summary>{t("sessionDetails")}</summary>
        <p>{status["desktop-status"]}</p>
        {status.message !== status["desktop-status"] && <p>{status.message}</p>}
      </details>}
    </section>
    {about}
    {controls.wanted && <section className="settings-section session-action">
      <button type="button" className="dock-action" onClick={()=>invoke("connection")}>{t("disconnectSession")}</button>
    </section>}
  </>;
}
