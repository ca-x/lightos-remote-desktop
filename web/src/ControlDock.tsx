import { memo, type CSSProperties, type MouseEventHandler, type ReactNode } from "react";
import { House, Keyboard, KeyboardMusic, PanelsTopLeft, Settings2, Touchpad } from "lucide-react";
import { useTranslation } from "react-i18next";
import { LightBook } from "./LightBook";
import { type MobileShortcut } from "./mobile";
import { trackpadClickFeedback } from "./platform";

const panels = [
  { name: "trackpad", label: "lightbookTrackpad", Icon: Touchpad },
  { name: "keyboard", label: "keyboardTab", Icon: Keyboard },
  { name: "settings", label: "settings", Icon: Settings2 },
] as const;
export type Panel = typeof panels[number]["name"];
export const initialPanel = panels[0].name;

const Shortcut = memo(function Shortcut({ item, ready }: { item: MobileShortcut; ready: boolean }) {
  const { t } = useTranslation();
  const names: Record<string, string> = { ArrowUp: t("arrowUp"), ArrowDown: t("arrowDown"), ArrowLeft: t("arrowLeft"), ArrowRight: t("arrowRight"), Backspace: t("backspace") };
  const label = item.modifier ? t("stickyKey", { key: item.label }) : names[item.key ?? ""] ?? item.label;
  return <button type="button" className="mobile-key" disabled={!ready}
    data-mobile-key={item.key} data-mobile-modifiers={item.modifiers?.join(" ")} data-mobile-text={item.text}
    aria-label={label} title={label} aria-pressed={item.modifier ? false : undefined}>{item.label}</button>;
});

interface DockProps {
  active: boolean;
  ready: boolean;
  panel: Panel;
  systemKeyboard: boolean;
  windowsTrackpad: boolean;
  shortcuts: MobileShortcut[];
  keys: boolean;
  setKeys: (value:boolean)=>void;
  editor: ReactNode;
  select: (panel: Panel) => void;
  haptics: boolean;
  landscapeShortcuts: boolean;
  homeHref: string;
  homeLabel: string;
  leaveForHome: MouseEventHandler<HTMLAnchorElement>;
  children: ReactNode;
}

export function ControlDock({ active, ready, panel, systemKeyboard, windowsTrackpad, shortcuts, keys, setKeys, editor, select, haptics, landscapeShortcuts, homeHref, homeLabel, leaveForHome, children }: DockProps) {
  const { t } = useTranslation();
  const expanded = active ? keys : landscapeShortcuts;
  const index = panels.findIndex(item => item.name === panel);
  const toggleLabel = keys ? t("showTabs") : t("showKeys");
  const feedback = () => { if (haptics) trackpadClickFeedback("selection"); };
  return <nav id="mobile-shortcuts" className="mobile-shortcuts" aria-label={t("controlsHome")} data-panels={active || landscapeShortcuts}
    data-deck={active} data-system={systemKeyboard} data-panel={panel} data-keys={expanded}>
    <div className="dock-strip" onPointerDown={event => event.preventDefault()} onMouseDown={event => event.preventDefault()}>
      <button className="dock-edge dock-toggle" type="button" hidden={!active} aria-label={toggleLabel} title={toggleLabel}
        aria-pressed={keys} onClick={() => { setKeys(!keys); feedback(); }}>
        <KeyboardMusic aria-hidden="true"/><PanelsTopLeft aria-hidden="true"/>
      </button>
      <div className="dock-center">
        <div className="dock-tabs" role="tablist" aria-label={t("controlsHome")} inert={expanded}
          style={{"--tab-index":index} as CSSProperties}>
          {panels.map(({name, label, Icon}, i) => (
            <button key={name} id={"tab-"+name} type="button" role="tab" aria-selected={panel===name}
              tabIndex={panel===name ? 0 : -1} onKeyDown={event => {
                const count = panels.length;
                const to = event.key==="ArrowLeft" ? (i+count-1)%count : event.key==="ArrowRight" ? (i+1)%count :
                  event.key==="Home" ? 0 : event.key==="End" ? count-1 : -1;
                if (to < 0) return;
                event.preventDefault();
                document.getElementById("tab-"+panels[to].name)?.focus({preventScroll:true});
                select(panels[to].name);
              }}
              aria-controls={"panel-"+name} onClick={() => { if (panel!==name) feedback(); select(name); }}>
              <Icon aria-hidden="true"/><span>{t(label)}</span>
            </button>
          ))}
        </div>
        <div className="dock-shortcuts" inert={!expanded} role="toolbar" aria-label={t("mobileShortcuts")}>
          {shortcuts.map(item => <Shortcut key={item.label} item={item} ready={ready}/>)}
        </div>
      </div>
      <a className="dock-edge" href={homeHref} onClick={leaveForHome} aria-label={homeLabel} title={homeLabel}><House aria-hidden="true"/></a>
    </div>
    <div className="dock-content" hidden={!active}>
      <div className="dock-panel" id="panel-trackpad" role="tabpanel" aria-labelledby="tab-trackpad" data-win={windowsTrackpad} inert={panel!=="trackpad"}>
        <div id="trackpad-buttons" hidden={!windowsTrackpad}>
          <button type="button" data-mouse-button="0" disabled={!ready} aria-label={t("leftButton")} title={t("leftButton")}/>
          <button type="button" data-mouse-button="1" disabled={!ready} aria-label={t("wheelButton")} title={t("wheelButton")}/>
          <button type="button" data-mouse-button="2" disabled={!ready} aria-label={t("rightButton")} title={t("rightButton")}/>
        </div>
        <div id="lightbook-trackpad" className="lightbook-trackpad" role="application" aria-label={t("lightbookTrackpad")}
          aria-disabled={!ready} title={t("lightbookTrackpadHelp")} tabIndex={active && panel==="trackpad" ? 0 : -1}>
          <Touchpad size={32} strokeWidth={1.35} aria-hidden="true"/>
        </div>
      </div>
      <div className="dock-panel" id="panel-keyboard" role="tabpanel" aria-labelledby="tab-keyboard" inert={panel!=="keyboard"}>
        <button type="button" className="ime-prompt" hidden={!systemKeyboard || !ready} onPointerDown={event=>event.preventDefault()}
          onClick={()=>select("keyboard")}><Keyboard size={27} strokeWidth={1.5}/>{t("activateIME")}</button>
        <div className="full-keyboard" hidden={systemKeyboard}><LightBook active={active && !systemKeyboard && panel==="keyboard"} ready={ready}/></div>
      </div>
      <div className="dock-panel dock-settings" id="panel-settings" role="tabpanel" aria-labelledby="tab-settings" inert={panel!=="settings" || !!editor} data-covered={!!editor}>
        {children}
      </div>
      {editor && <div className="dock-panel dock-editor" inert={panel!=="settings"}>{editor}</div>}
    </div>
  </nav>;
}
