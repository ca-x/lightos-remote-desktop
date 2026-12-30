import { useEffect, useState } from "react";
import { ArrowDown, ArrowUp, ChevronLeft, Plus, Trash2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { KEY_CODES } from "./client";
import { MOBILE_ROWS, type MobileShortcut } from "./mobile";
import { preferenceValue, shortcutKey } from "./preferences";
import { Select } from "./Select";

const modifiers = { ControlLeft:"Ctrl", AltLeft:"Alt", ShiftLeft:"Shift", MetaLeft:"Super" };
const names: Record<string,string> = {
  Escape:"Esc", ArrowUp:"↑", ArrowDown:"↓", ArrowLeft:"←", ArrowRight:"→",
  Backspace:"⌫", Delete:"Del", PageUp:"PgUp", PageDown:"PgDn", ...modifiers,
};
const keyName = (code:string) => names[code] ?? code.replace(/^(Key|Digit)/,"");
function combination(item:MobileShortcut) {
  return item.text || [...item.modifiers ?? [],item.key!].map(keyName).join("+");
}

const defaults:MobileShortcut[] = [
  ...MOBILE_ROWS.flat(),
  {label:"Ctrl+Space",key:"Space",modifiers:["ControlLeft"]},
  {label:"Super+Space",key:"Space",modifiers:["MetaLeft"]},
  ...Array.from({length:12},(_,i)=>({label:"F"+(i+1),key:"F"+(i+1)})),
];
export function readShortcuts():MobileShortcut[] {
  try {
    const items = JSON.parse(preferenceValue(shortcutKey) ?? "null");
    if (Array.isArray(items) && items.length && items.length <= 64 && items.every((item:MobileShortcut) =>
      typeof item?.label === "string" && (item.text || Object.hasOwn(KEY_CODES,item.key!)) &&
      (!item.modifiers || (Array.isArray(item.modifiers) && item.modifiers.every(code=>Object.hasOwn(modifiers,code)))))) return items;
  } catch { /* An invalid local cache must not prevent entering a desktop. */ }
  return defaults;
}

interface Props {
  items:MobileShortcut[];
  change:(items:MobileShortcut[])=>void;
  close:()=>void;
  syncFailed:boolean;
  customPicker?:boolean;
}

export function ShortcutSettings({items,change,close,syncFailed,customPicker=false}:Props) {
  const {t} = useTranslation();
  const [editing,setEditing] = useState<{index:number; item:MobileShortcut} | null>(null);
  const [reset,setReset] = useState(false);
  const [label,setLabel] = useState("");
  const KeyPicker = customPicker ? Select : "select";
  const draft = editing?.item;
  const index = editing?.index ?? -1;
  const editingExisting = index >= 0;
  const key = draft?.key ?? "";
  const sticky = Object.hasOwn(modifiers,key);
  const name = draft ? combination(draft) : "";
  const duplicate = items.some((item,i) => i!==index && (combination(item)===name || item.label===(label.trim()||name)));
  const back = () => { if (editing) setEditing(null); else close(); };
  const edit = (i:number) => {
    const item:MobileShortcut = items[i] ?? {key:"KeyS",label:"",modifiers:["ControlLeft"]};
    setLabel(item.label===combination(item)?"":item.label);
    setEditing({index:i,item});
    setReset(false);
  };
  const move = (i:number,direction:number) => {
    const order = [...items];
    [order[i],order[i+direction]] = [order[i+direction],order[i]];
    change(order);
  };
  // A server update must never turn an edit into an overwrite of another row.
  useEffect(()=>{setEditing(null);setReset(false);},[items]);
  return <div className="shortcut-editor">
    <header>
      <button type="button" onClick={back} aria-label={t("back")}><ChevronLeft size={20}/></button>
      <strong>{t(!draft?"shortcutToolbarSettings":editingExisting?"editShortcut":"addShortcut")}</strong>
      {draft ? <button key="save" type="submit" form="shortcut-edit" disabled={duplicate}>{t("save")}</button> :
        <button key="add" type="button" disabled={items.length>=64} onClick={()=>edit(-1)} aria-label={t("addShortcut")}><Plus size={20}/></button>}
    </header>
    {syncFailed && <p role="status">{t("syncRetry")}</p>}
    {draft && <form id="shortcut-edit" onSubmit={event=>{
      event.preventDefault();
      if (duplicate) return;
      const next:MobileShortcut = { ...draft,label:label.trim() || name };
      const list = [...items];
      if (editingExisting) list[index] = next; else list.unshift(next);
      change(list);
    }}>
      <section className="settings-section">
        <label className="touch-option">{t("mainKey")}
          <KeyPicker id="shortcut-edit-key" aria-label={t("mainKey")} value={draft.text ? "text:"+draft.text : key} onChange={event=>{
            const code=event.target.value;
            const item:MobileShortcut = code.startsWith("text:") ? {label:"",text:code.slice(5)}
              : Object.hasOwn(modifiers,code) ? {label:"",key:code,modifier:true}
              : {label:"",key:code,modifiers:draft.modifiers ?? []};
            setEditing({index,item});
          }}>
            {Object.keys(KEY_CODES).filter(code=>! /^(Shift|Alt|Meta|Control)Right$/.test(code)).map(code=>
              <option key={code} value={code}>{keyName(code)}</option>)}
            {["/","-","~","$"].map(text=><option key={text} value={"text:"+text}>{text}</option>)}
          </KeyPicker>
        </label>
        {!sticky && !draft.text && <div className="shortcut-modifiers" role="group" aria-label={t("modifiers")}>
          {Object.entries(modifiers).map(([code,title])=>{
            const selected = draft.modifiers?.includes(code) ?? false;
            return <button key={code} type="button" aria-pressed={selected} onClick={()=>{
              const codes=Object.keys(modifiers).filter(item=>item===code ? !selected : draft.modifiers?.includes(item));
              setEditing({index,item:{...draft,modifiers:codes}});
            }}>{title}</button>;
          })}
        </div>}
        <label className="touch-option">{t("keyLabel")}<input maxLength={16} autoComplete="off" placeholder={name} value={label} onChange={event=>setLabel(event.target.value)}/></label>
        {duplicate && <p role="alert">{t("duplicateShortcut")}</p>}
      </section>
      {editingExisting && <button type="button" disabled={items.length<2} className="shortcut-remove"
        onClick={()=>change(items.filter((_,i)=>i!==index))}><Trash2 size={16}/>{t("deleteShortcut")}</button>}
    </form>}
    <div className="shortcut-list" hidden={!!editing}>
      {items.map((item,i)=><div className="shortcut-row" key={combination(item)}>
        <button type="button" onClick={()=>edit(i)}>{item.label}{item.label!==combination(item) && <small>{combination(item)}</small>}</button>
        <button type="button" disabled={!i} aria-label={t("moveUp",{name:item.label})} onClick={()=>move(i,-1)}><ArrowUp size={16}/></button>
        <button type="button" disabled={i===items.length-1} aria-label={t("moveDown",{name:item.label})} onClick={()=>move(i,1)}><ArrowDown size={16}/></button>
      </div>)}
      <footer>{reset && <button type="button" onClick={()=>setReset(false)}>{t("cancelTakeover")}</button>}
        <button type="button" onClick={()=>reset ? change([...defaults]) : setReset(true)}>{t(reset?"confirmReset":"resetShortcuts")}</button></footer>
    </div>
  </div>;
}
