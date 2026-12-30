import { useEffect, useRef, useState, type ChangeEvent, type DragEvent } from "react";
import { Dialog, DialogBackdrop, DialogPanel, DialogTitle } from "@headlessui/react";
import { ArrowUp, ChevronRight, File, FilePlus, Folder, FolderPlus, Upload, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { fileSize } from "./FileBrowser";
import { Scrollbars } from "./ScrollArea";
import { readDrop, type UploadItem, type UploadTarget } from "./uploads";

type Choice = UploadItem & { checked: boolean };
type Row = { name: string; path: string; folder: boolean; children: boolean; count: number; checked: number; bytes: number };

// A folder picked twice must remain two roots, even when only some children
// are selected. Keep the same relative names inside each root.
function append(previous: Choice[], items: UploadItem[]) {
  const used = new Set(previous.map(item => item.path.split("/", 1)[0]));
  const folders = new Map<string, string>();
  const result = [...previous];
  for (const [i, item] of items.entries()) {
    const [root] = item.path.split("/", 1);
    const folder = !item.file || root !== item.path;
    let name = item.path !== root ? folders.get(root) : undefined;
    if (!name) {
      const dot = folder ? -1 : root.lastIndexOf(".");
      const ext = dot > 0 ? root.slice(dot) : "";
      const stem = dot > 0 ? root.slice(0, dot) : root;
      name = root;
      for (let n = 1; used.has(name); n++) name = stem + " (" + n + ")" + ext;
      used.add(name);
      if (folder) folders.set(root, name);
    }
    // Dropped directories arrive before their contents. The receiver creates
    // parents, so only empty directories need an explicit upload entry.
    if (!item.file && items[i+1]?.path.startsWith(item.path + "/")) continue;
    result.push({path: name + item.path.slice(root.length), file: item.file, checked: true});
  }
  return result;
}

export function UploadPicker({target, close}: {target: UploadTarget; close: () => void}) {
  const { t } = useTranslation();
  const files = useRef<HTMLInputElement>(null);
  const directory = useRef<HTMLInputElement>(null);
  const viewport = useRef<HTMLDivElement>(null);
  const pending = useRef<AbortController | null>(null);
  const [choices, setChoices] = useState<Choice[]>([]);
  const [prefix, setPrefix] = useState("");
  const [reading, setReading] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => () => pending.current?.abort(), []);
  useEffect(() => { viewport.current?.scrollTo(0, 0); }, [prefix]);

  function add(items: UploadItem[]) {
    if (!items.length) return setError(t("uploadReadError"));
    if (items.length + choices.length > 10000 || items.some(item => item.path.split("/").length > 48))
      return setError(t("uploadLimit"));
    setError("");
    setChoices(prev => append(prev, items));
    setPrefix("");
  }
  function pick(event: ChangeEvent<HTMLInputElement>) {
    const input = event.currentTarget;
    add(Array.from(input.files ?? [], file => ({file, path: file.webkitRelativePath || file.name})));
    input.value = "";
  }
  async function drop(event: DragEvent) {
    event.preventDefault();
    if (pending.current || !event.dataTransfer.types.includes("Files")) return;
    const controller = pending.current = new AbortController();
    setReading(true);
    try {
      const items = await readDrop(event.dataTransfer, controller.signal);
      if (!controller.signal.aborted) add(items);
    } catch {
      if (!controller.signal.aborted) setError(t("uploadReadError"));
    } finally {
      pending.current = null;
      setReading(false);
    }
  }
  function check(path: string, checked: boolean) {
    setChoices(prev => prev.map(item => !path || item.path === path || item.path.startsWith(path + "/")
      ? {...item, checked} : item));
  }

  const rows = new Map<string, Row>();
  for (const item of choices) {
    if (!item.path.startsWith(prefix)) continue;
    const [name] = item.path.slice(prefix.length).split("/", 1);
    const path = prefix + name;
    const children = path !== item.path;
    const row = rows.get(name) ?? {name, path, folder: children || !item.file, children, checked: 0, count: 0, bytes: 0};
    row.count++;
    if (item.checked) row.checked++;
    row.bytes += item.file?.size ?? 0;
    rows.set(name, row);
  }
  const selected = choices.filter(item => item.checked);
  const bytes = selected.reduce((total, item) => total + (item.file?.size ?? 0), 0);
  const current = prefix.slice(0, -1);
  const entries = Array.from(rows.values());
  const all = entries.length > 0 && entries.every(row => row.checked === row.count);

  return <Dialog open onClose={close} className="settings-shell is-open file-window"
      onDragOver={event => event.preventDefault()} onDrop={drop}>
    <DialogBackdrop className="settings-backdrop" />
    <div className="settings-positioner"><DialogPanel className="settings-dialog file-picker upload-picker">
      <header>
        <DialogTitle>{t("uploadTitle")}</DialogTitle>
        <button type="button" className="icon-button" aria-label={t("closeSettings")} onClick={close}><X size={18} /></button>
      </header>
      <nav aria-label={t("uploadFiles")}>
        <input type="file" multiple hidden ref={files} onChange={pick} />
        <input type="file" multiple hidden ref={node => { directory.current = node; if (node) node.webkitdirectory = true; }} onChange={pick} />
        <button type="button" disabled={reading} onClick={() => files.current?.click()}><FilePlus size={16} />{t("addFiles")}</button>
        <button type="button" disabled={reading} onClick={() => directory.current?.click()}><FolderPlus size={16} />{t("addFolder")}</button>
        {!!choices.length && <button type="button" disabled={reading} onClick={() => {setChoices([]); setPrefix(""); setError("");}}>{t("uploadClear")}</button>}
      </nav>
      {!!choices.length && <div className="file-columns">
        <label><input type="checkbox" checked={all} onChange={e => check(current, e.target.checked)}
          ref={node => { if (node) node.indeterminate = !all && entries.some(row => row.checked); }} />{t("uploadAll")}</label>
        {prefix && <button type="button" className="icon-button" aria-label={t("fileUp")}
          onClick={() => setPrefix(current.slice(0, current.lastIndexOf("/") + 1))}><ArrowUp size={16} /></button>}
        <bdi title={current}>{current || t("uploadSelection")}</bdi>
      </div>}
      <div className="scroll-area file-list">
        <div className="scroll-viewport" ref={viewport} aria-busy={reading}>
          {!choices.length && <div className="upload-empty"><Upload size={28} />{t("addDrop")}</div>}
          {entries.map(row => <div className="upload-entry" key={row.path}>
            <input type="checkbox" aria-label={row.name} checked={row.checked === row.count}
              ref={node => { if (node) node.indeterminate = row.checked > 0 && row.checked < row.count; }}
              onChange={e => check(row.path, e.target.checked)} />
            <button type="button" className="file-row" title={row.name}
              onClick={() => row.children ? setPrefix(row.path + "/") : check(row.path, !row.checked)}>
              {row.folder ? <Folder size={17} className="file-folder" /> : <File size={17} />}
              <bdi>{row.name}</bdi><span>{fileSize(row.bytes)}</span>
              {row.children && <ChevronRight size={14} />}
            </button>
          </div>)}
        </div>
        <Scrollbars target={viewport} axis="y" />
      </div>
      <footer>
        <div role="status">{reading ? t("fileLoading") : error || (choices.length
          ? t("uploadCount", {count: selected.length, size: fileSize(bytes)}) : t("toRemote"))}</div>
        <button type="button" className="file-save" disabled={reading || !selected.length}
          onClick={() => {target.send(selected); close();}}><Upload size={15} />{t("startUpload")}</button>
      </footer>
    </DialogPanel></div>
  </Dialog>;
}
