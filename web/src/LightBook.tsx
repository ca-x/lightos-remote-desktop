import {
  Ampersand, Asterisk, AtSign, Camera, ChevronDown, ChevronLeft, ChevronRight, ChevronUp, Command, Delete,
  DollarSign, Equal, Hash, LayoutDashboard, Mic, Minus, MoonStar, Option, Percent, Play,
  Plus, Search, SkipBack, SkipForward, Sun, SunDim, Volume1, Volume2, VolumeX,
} from "lucide-react";
import { memo, useLayoutEffect, useRef, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import { createLightBookLegendLayout } from "./lightbook-legend-layout";

type Key = { code: string; label: string; units: number; upper?: string; icon?: typeof Sun };
const key = (code: string, label: string, units = 1, upper?: string): Key => ({ code, label, units, upper });
const letters = (text: string) => Array.from(text, label => key(`Key${label}`, label));
// Punctuation has very different font baselines (comma, quote, caret, etc.).
// Give every mark an optically centered drawing inside the same legend slot.
const glyphs = { "^": ChevronUp, "*": Asterisk, "_": Minus, "−": Minus, "+": Plus, "=": Equal, "@": AtSign, "#": Hash, "$": DollarSign, "%": Percent, "&": Ampersand, "↑": ChevronUp, "←": ChevronLeft, "↓": ChevronDown, "→": ChevronRight };
const marks: Record<string, { path?: string; dots?: [number, number][] }> = {
  ",": { path: "M9 6.5c0 2-1 3.5-2.5 4", dots: [[9, 6.5]] },
  ".": { dots: [[8, 8]] },
  ":": { dots: [[8, 5], [8, 11]] },
  ";": { path: "M9 9c0 2-1 3-2.5 3.5", dots: [[9, 4.5], [9, 9]] },
  "'": { path: "M8 5v6" },
  '"': { path: "M5.5 5v6M10.5 5v6" },
  "`": { path: "m6 5 4 6" },
  "~": { path: "M2 8c2-4 4-4 6 0s4 4 6 0" },
  "<": { path: "m11 3-6 5 6 5" },
  ">": { path: "m5 3 6 5-6 5" },
  "/": { path: "m4 13 8-10" },
  "\\": { path: "m4 3 8 10" },
  "|": { path: "M8 2.5v11" },
  "[": { path: "M11 3H5v10h6" },
  "]": { path: "M5 3h6v10H5" },
  "{": { path: "M11 2H9Q7 2 7 4v2q0 2-2 2 2 0 2 2v2q0 2 2 2h2" },
  "}": { path: "M5 2h2q2 0 2 2v2q0 2 2 2-2 0-2 2v2q0 2-2 2H5" },
  "(": { path: "M10 2C4 5 4 11 10 14" },
  ")": { path: "M6 2c6 3 6 9 0 12" },
  "!": { path: "M8 2.5v7", dots: [[8, 12.5]] },
  "?": { path: "M4.5 5a3.5 3.5 0 0 1 7 0c0 2-3.5 2-3.5 5", dots: [[8, 13.5]] },
};
function legend(value: string) {
  const mark = marks[value];
  if (mark) return <svg className="lightbook-key-glyph" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={1.4} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    {mark.path && <path d={mark.path}/>}{mark.dots?.map(([cx, cy], i) => <circle key={i} cx={cx} cy={cy} r={1} fill="currentColor" stroke="none"/>)}
  </svg>;
  const Glyph = glyphs[value as keyof typeof glyphs];
  return Glyph ? <Glyph className="lightbook-key-glyph" viewBox={"^*_−+=↑←↓→".includes(value) ? "4 4 16 16" : "0 0 24 24"} strokeWidth={1.8} aria-hidden="true" />
    : <span className="lightbook-legend-text">{value}<i className="lightbook-baseline" aria-hidden="true"/></span>;
}
// Six rows of 16 units, with quarter-unit offsets for the staggered rows.
const functionIcons = [SunDim, Sun, LayoutDashboard, Search, Mic, MoonStar, SkipBack, Play, SkipForward, VolumeX, Volume1, Volume2];
const rows: Key[][] = [
  [key("Escape", "Esc"), ...functionIcons.map((icon, i) => ({ ...key("F"+(i+1), "F"+(i+1)), icon })),
    key("PrintScreen", "PrtSc"), key("Insert", "Ins"), key("Delete", "Del")],
  [key("Backquote", "`", 1, "~"), ...Array.from("1234567890", (n,i) => key("Digit"+n, n, 1, "!@#$%^&*()"[i])),
    key("Minus", "−", 1, "_"), key("Equal", "=", 1, "+"), key("Backspace", "Backspace", 2), key("Home", "Home")],
  [key("Tab", "Tab", 1.5), ...letters("QWERTYUIOP"), key("BracketLeft", "[", 1, "{"),
    key("BracketRight", "]", 1, "}"), key("Backslash", "\\", 1.5, "|"), key("End", "End")],
  [key("CapsLock", "Caps", 1.75), ...letters("ASDFGHJKL"), key("Semicolon", ";", 1, ":"),
    key("Quote", "'", 1, '"'), key("Enter", "Enter", 2.25), key("PageUp", "PgUp")],
  [key("ShiftLeft", "Shift", 2.25), ...letters("ZXCVBNM"), key("Comma", ",", 1, "<"), key("Period", ".", 1, ">"),
    key("Slash", "/", 1, "?"), key("ShiftRight", "Shift", 1.75), key("ArrowUp", "↑"), key("PageDown", "PgDn")],
  [key("ControlLeft", "Ctrl", 1.25), key("AltLeft", "Opt", 1.25), key("MetaLeft", "Cmd", 1.25), key("Space", " ", 6.25),
    key("MetaRight", "Cmd"), key("Fn", "Fn"), key("ControlRight", "Ctrl"),
    key("ArrowLeft", "←"), key("ArrowDown", "↓"), key("ArrowRight", "→")],
];

const compactSymbols: Record<string, typeof Command> = {
  Backspace: Delete, PrintScreen: Camera, MetaLeft: Command, MetaRight: Command, AltLeft: Option,
};
const spokenNames: Record<string, string> = {
  MetaLeft: "Command", MetaRight: "Command", AltLeft: "Option", CapsLock: "Caps Lock",
  PrintScreen: "Print Screen", Insert: "Insert", Delete: "Delete", PageUp: "Page Up", PageDown: "Page Down",
};

export const LightBook = memo(function LightBook({ active, ready }: { active: boolean; ready: boolean }) {
  const { t } = useTranslation();
  const deck = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    if (active && deck.current) return createLightBookLegendLayout(deck.current);
  }, [active]);

  function renderKey({ code, label, units, upper, icon: Icon }: Key) {
    const Symbol = compactSymbols[code];
    const name = code === "Space" ? t("lightbookSpace") : spokenNames[code] ?? label;
    const style = {
      gridColumn: "span "+units*4, "--lightbook-key-units": units,
      "--lightbook-label-limit": Math.max(1, label.length * .72),
    } as CSSProperties;
    return <button key={code} type="button" className="lightbook-key" style={style} data-lightbook-key={code}
      disabled={!ready} aria-label={name}
      aria-pressed={/^(Control|Alt|Meta|Shift|Fn|CapsLock)/.test(code) ? false : undefined}>
      <span className="lightbook-legend">
        {Icon && <Icon className="lightbook-key-glyph" strokeWidth={2.25} aria-hidden="true"/>}
        {upper && <small aria-hidden="true">{legend(upper)}</small>}
        {Symbol && <Symbol className="lightbook-key-glyph lightbook-compact" strokeWidth={1.9} aria-hidden="true"/>}
        <span>{legend(label)}</span>
      </span>
      {code === "CapsLock" && <i className="lightbook-caps-led" aria-hidden="true"/>}
    </button>;
  }
  return <section ref={deck} className="lightbook-deck" aria-label={t("lightbookKeyboard")}>
    <div id="lightbook-keys" className="lightbook-keys" role="group" aria-label={t("lightbookKeyboard")}>
      {active && rows.map(row => <div className="lightbook-key-row" key={row[0].code}>{row.map(renderKey)}</div>)}
    </div>
  </section>;
});
