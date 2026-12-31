import { memo, useRef, type MouseEventHandler, type PointerEvent, type ReactNode } from "react";
import { ChevronDown, House, Touchpad, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { LightBook } from "./LightBook";
import { type MobileShortcut } from "./mobile";
import { trackpadClickFeedback } from "./platform";

const railSymbols = {
  rotate: <>
    <rect x="2.5" y="2.5" width="10.75" height="19" rx="2.7"/>
    <path d="M6.5 18.5h2.75M16.8 5a8.4 8.4 0 0 1 .6 13.65m.15-4.35-.35 4.6 4.45.35"/>
  </>,
  sound: <path d="M3.25 8.3H6l4.8-4.05c.7-.6 1.7-.15 1.7.8v13.9c0 .95-1 1.4-1.7.8L6 15.7H3.25c-.85 0-1.5-.65-1.5-1.5V9.8c0-.85.65-1.5 1.5-1.5ZM16.1 8.6a5.3 5.3 0 0 1 0 6.8m3.1-9.95a9.7 9.7 0 0 1 0 13.1"/>,
  muted: <path d="M4 3l16.5 18M9.4 6.3l2.7-2.2c.7-.55 1.65-.05 1.65.8v6.2m0 5.35V19c0 .95-1 1.4-1.7.8L7 15.7H4c-.85 0-1.5-.65-1.5-1.5V9.8c0-.85.65-1.5 1.5-1.5h2.7M17.35 8.6a5.3 5.3 0 0 1 .35 6.35"/>,
  keyboard: <>
    <rect x="1.25" y="4.5" width="21.5" height="15" rx="3.1"/>
    <path d="M5 8.6h.1m3.4 0h.1m3.4 0h.1m3.4 0h.1m3.4 0h.1M6.75 12h.1m3.4 0h.1m3.4 0h.1m3.4 0h.1M8 15.6h8"/>
  </>,
  actions: <>
    <circle cx="12" cy="12" r="9.65"/>
    <path d="M7.6 12h.01M12 12h.01M16.4 12h.01" strokeWidth="2.55"/>
  </>,
};

function RailIcon({ name }: { name: keyof typeof railSymbols }) {
  return <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.65"
    strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">{railSymbols[name]}</svg>;
}

const tabs = [
  { name: "keyboard", label: "systemKeys" },
  { name: "trackpad", label: "lightbookTrackpad" },
  { name: "pc", label: "pcKeyboard" },
] as const;
export type Panel = typeof tabs[number]["name"] | "closed" | "settings";
export const initialPanel: Panel = "closed";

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
  audio: boolean;
  audioAvailable: boolean;
  toggleAudio: () => void;
  rotate: () => void;
  windowsTrackpad: boolean;
  shortcuts: MobileShortcut[];
  keys: boolean;
  editor: ReactNode;
  select: (panel: Panel) => void;
  haptics: boolean;
  landscapeShortcuts: boolean;
  homeHref: string;
  leaveForHome: MouseEventHandler<HTMLAnchorElement>;
  children: ReactNode;
}

export function ControlDock({ active, ready, panel, audio, audioAvailable, rotate, toggleAudio,
  windowsTrackpad, shortcuts, keys, editor, select, haptics, landscapeShortcuts, homeHref, leaveForHome, children }: DockProps) {
  const { t } = useTranslation();
  const actions = active && panel === "settings";
  const input = active && panel !== "closed" && !actions;
  const press = (action: () => void) => {
    if (haptics) trackpadClickFeedback("selection");
    action();
  };
  const choose = (next: Panel) => press(() => select(next));
  const drag = useRef<{ id: number; start: number; time: number; axis: "x" | "y"; sign: number } | null>(null);
  function startDrag(event: PointerEvent<HTMLElement>) {
    if (!event.isPrimary || event.button !== 0 || (event.target as Element).closest("a,button")) return;
    const header = event.currentTarget;
    const rotated = !!header.closest(".picture-rotated");
    const wide = !!header.closest("[data-wide=true]");
    // Map the sheet's outward edge to physical pointer coordinates, including
    // the 90-degree rotation used when the browser can't lock orientation.
    const axis = wide !== rotated ? "x" : "y";
    drag.current = { id: event.pointerId, axis, sign: rotated && !wide ? -1 : 1,
      start: axis === "x" ? event.clientX : event.clientY, time: event.timeStamp };
    header.setPointerCapture(event.pointerId);
  }
  function moveDrag(event: PointerEvent<HTMLElement>) {
    const gesture = drag.current;
    if (!gesture || event.pointerId !== gesture.id) return;
    const sheet = event.currentTarget.parentElement!;
    const point = gesture.axis === "x" ? event.clientX : event.clientY;
    const distance = Math.max(0, (point - gesture.start) * gesture.sign);
    if (event.type === "pointermove") {
      sheet.dataset.dragging = "true";
      sheet.style.setProperty("--pull", distance+"px");
      return;
    }
    drag.current = null;
    delete sheet.dataset.dragging;
    sheet.style.removeProperty("--pull");
    if (event.type === "pointerup" && (distance > 45 || (distance > 16 && distance > (event.timeStamp - gesture.time) * .45))) {
      select("closed");
    }
  }
  const shortcutsRow = <div className="dock-shortcuts" role="toolbar" aria-label={t("mobileShortcuts")}>
    {shortcuts.map(item => <Shortcut key={item.label} item={item} ready={ready}/>)}
  </div>;

  return <nav id="mobile-shortcuts" className="mobile-shortcuts" aria-label={t("controlsHome")}
    data-panels={active || landscapeShortcuts} data-deck={active} data-system={panel === "keyboard"}
    data-panel={panel} data-keys={active ? keys : landscapeShortcuts}>
    {!active && landscapeShortcuts && shortcutsRow}
    <div className="mobile-rail" hidden={!active} inert={!!editor} role="toolbar" aria-label={t("controlsHome")}>
      <button type="button" onClick={() => press(rotate)}>
        <RailIcon name="rotate"/>{t("rotateScreen")}
      </button>
      <button type="button" aria-pressed={audio} disabled={!ready || !audioAvailable} onClick={() => press(toggleAudio)}>
        <RailIcon name={audio ? "sound" : "muted"}/>{t("sound")}
      </button>
      <button type="button" id="open-keyboard" aria-controls="input-deck" aria-expanded={input}
        disabled={!ready} onPointerDown={e => e.preventDefault()} onClick={() => choose(input ? "closed" : "keyboard")}>
        <RailIcon name="keyboard"/>{t("keyboardTab")}
      </button>
      <button type="button" id="tab-settings" aria-controls="panel-settings" aria-expanded={actions}
        onClick={() => choose(actions ? "closed" : "settings")}>
        <RailIcon name="actions"/>{t("mobileActions")}
      </button>
    </div>
    <div id="input-deck" hidden={!input} className="input-deck">
      <div className="dock-strip" onPointerDown={event => event.preventDefault()}>
        <div className="dock-tabs" role="tablist" aria-label={t("keyboardTab")}>
          {tabs.map(({name, label}, index) => (
            <button key={name} id={"tab-"+name} type="button" role="tab" aria-selected={panel===name}
              tabIndex={panel===name ? 0 : -1} onKeyDown={event => {
                const count = tabs.length;
                const to = event.key==="ArrowLeft" ? (index+count-1)%count : event.key==="ArrowRight" ? (index+1)%count :
                  event.key==="Home" ? 0 : event.key==="End" ? count-1 : -1;
                if (to < 0) return;
                event.preventDefault();
                document.getElementById("tab-"+tabs[to].name)?.focus({preventScroll:true});
                select(tabs[to].name);
              }}
              aria-controls={"panel-"+name} onClick={() => choose(name)}>
              <span>{t(label)}</span>
            </button>
          ))}
        </div>
        <button className="collapse-input" type="button" aria-label={t("collapseInput")} onClick={() => choose("closed")}>
          <ChevronDown size={22} strokeWidth={2.2} aria-hidden="true"/>
        </button>
      </div>
      {active && keys && shortcutsRow}
      <div className="dock-panel" id="panel-trackpad" role="tabpanel" aria-labelledby="tab-trackpad" data-win={windowsTrackpad} hidden={panel!=="trackpad"}>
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
      <div id="panel-keyboard" role="tabpanel" aria-labelledby="tab-keyboard" hidden={panel!=="keyboard"}/>
      <div className="dock-panel" id="panel-pc" role="tabpanel" aria-labelledby="tab-pc" hidden={panel!=="pc"}>
        <div className="full-keyboard"><LightBook active={active && panel==="pc"} ready={ready}/></div>
      </div>
    </div>
    <div className="sheet-backdrop" hidden={!active} aria-hidden="true" onClick={()=>select("closed")}/>
    <section className="actions-sheet" aria-label={t("mobileActions")} hidden={!active} inert={!actions} aria-hidden={!actions} onKeyDown={event => {
      if (event.key === "Escape" && !event.defaultPrevented && !editor) { event.preventDefault(); select("closed"); }
    }}>
      <header className="sheet-heading" hidden={!!editor} onPointerDown={startDrag} onPointerMove={moveDrag}
        onPointerUp={moveDrag} onLostPointerCapture={moveDrag} onPointerCancel={moveDrag}>
        <a href={homeHref} onClick={leaveForHome}><House size={18} aria-hidden="true"/>{t("mobileHome")}</a>
        <button type="button" aria-label={t("closeSettings")} onClick={()=>choose("closed")}><X size={19}/></button>
      </header>
      <div className="dock-settings" id="panel-settings" hidden={!!editor}>
        {children}
      </div>
      {editor && <div className="dock-editor">{editor}</div>}
    </section>
  </nav>;
}
