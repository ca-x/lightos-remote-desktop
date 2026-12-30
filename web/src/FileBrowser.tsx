import { useEffect, useRef, useState } from "react";
import { Dialog, DialogBackdrop, DialogPanel, DialogTitle } from "@headlessui/react";
import { ArrowUp, ChevronLeft, ChevronRight, Download, File, Folder, HardDrive, House, RefreshCw, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { appendDownload, saveDownload, type Transfer } from "./downloads";
import { Scrollbars } from "./ScrollArea";
import "./file-browser.css";

type Item = { name: string; folder: boolean; size: number };
type Listing = {
  listing: number; path: string | null; up: boolean; page: number; pages: number;
  start: number; items: Item[]; maxSize: number;
};
type Downloading = Transfer & { item: Item; offer?: number };
type Notice = "folderError" | "fileError" | "fileSaved" | "fileDisconnected";

export function fileSize(bytes: number) {
  const unit = Math.min(4, Math.floor(Math.log2(Math.max(bytes, 1)) / 10));
  return (bytes / 1024 ** unit).toFixed(unit ? 1 : 0) + " " + ["B", "KiB", "MiB", "GiB", "TiB"][unit];
}

export function FileBrowser({session, close}: {session: string; close: () => void}) {
  const { t } = useTranslation();
  const [listing, setListing] = useState<Listing>();
  const [selected, select] = useState<number>();
  const [loading, setLoading] = useState(true);
  const [progress, setProgress] = useState<number>();
  const [notice, setNotice] = useState<Notice>();
  const [attempt, setAttempt] = useState(0);
  const viewport = useRef<HTMLDivElement>(null);
  const transfer = useRef<Downloading | undefined>(undefined);
  const connection = useRef<WebSocket | undefined>(undefined);

  useEffect(() => {
    const url = new URL("./files", location.href);
    url.protocol = location.protocol === "https:" ? "wss:" : "ws:";
    url.searchParams.set("session", session);
    const socket = new WebSocket(url);
    socket.binaryType = "arraybuffer";
    connection.current = socket;
    let timer = window.setTimeout(() => socket.close(), 20000);
    function resetTimeout() {
      clearTimeout(timer);
      timer = window.setTimeout(() => socket.close(), 20000);
    }
    function finish(result?: Notice) {
      clearTimeout(timer);
      transfer.current = undefined;
      setLoading(false);
      setProgress(undefined);
      setNotice(result);
    }
    socket.onopen = () => socket.send(JSON.stringify({type: "home"}));
    socket.onclose = () => {
      setListing(undefined);
      select(undefined);
      finish("fileDisconnected");
    };
    socket.onmessage = event => {
      const current = transfer.current;
      if (event.data instanceof ArrayBuffer) {
        if (!current) return; // A final packet may race a cancellation.
        if (current.offer === undefined || !appendDownload(current, current.offer, current.item.size, event.data)) {
          finish("fileError");
          return;
        }
        if (current.received === current.item.size) {
          saveDownload(current.item.name, current.parts);
          finish("fileSaved");
          return;
        }
        setProgress(current.received / current.item.size);
      } else {
        const data = JSON.parse(event.data);
        if (data.type === "listing") {
          setListing(data);
          select(undefined);
          viewport.current?.scrollTo(0, 0);
          finish();
          return;
        }
        if (data.type === "cancelled") { finish(); return; }
        if (data.type === "error") { finish(current ? "fileError" : "folderError"); return; }
        if (data.type !== "download" || !current || !Number.isSafeInteger(data.offer)) return;
        current.offer = data.offer;
      }
      resetTimeout();
      socket.send(JSON.stringify({type: "read", offer: current.offer, offset: current.received}));
    };
    return () => {
      clearTimeout(timer);
      connection.current = undefined;
      transfer.current = undefined;
      socket.onclose = socket.onopen = socket.onmessage = null;
      socket.close();
    };
  }, [session, attempt]);

  function request(type: string, values: Record<string, number> = {}) {
    const socket = connection.current;
    if (socket?.readyState !== WebSocket.OPEN) return;
    setNotice(undefined);
    if (type !== "download") setLoading(true);
    socket.send(JSON.stringify({type, listing: listing?.listing, ...values}));
  }
  const item = selected === undefined ? undefined : listing?.items[selected];
  const tooBig = !!item && item.size > listing!.maxSize;
  const busy = loading || progress !== undefined;
  const disconnected = notice === "fileDisconnected";
  const path = listing?.path ?? (listing ? t("fileDrives") : "");
  const canDownload = !busy && !!item && !tooBig;
  function download() {
    if (!canDownload || !listing || selected === undefined || !item || transfer.current) return;
    transfer.current = {item, index: 0, parts: [], received: 0};
    setProgress(0);
    request("download", {index: listing.start + selected});
  }
  function cancel() {
    transfer.current = undefined;
    setProgress(undefined);
    request("cancel");
  }

  return <Dialog open onClose={close} className="settings-shell is-open file-window">
    <DialogBackdrop className="settings-backdrop" />
    <div className="settings-positioner"><DialogPanel className="settings-dialog file-picker">
      <header>
        <DialogTitle>{t("browseFiles")}</DialogTitle>
        <button type="button" className="icon-button" aria-label={t("closeSettings")} onClick={close}><X size={18} /></button>
      </header>
      <nav aria-label={t("fileLocation")}>
        <button type="button" className="icon-button" title={t("fileHome")} aria-label={t("fileHome")} disabled={busy || disconnected} onClick={() => request("home")}><House size={17} /></button>
        <button type="button" className="icon-button" title={t("fileDrives")} aria-label={t("fileDrives")} disabled={busy || disconnected} onClick={() => request("roots")}><HardDrive size={17} /></button>
        <button type="button" className="icon-button" title={t("fileUp")} aria-label={t("fileUp")} disabled={busy || !listing?.up} onClick={() => request("up")}><ArrowUp size={17} /></button>
        <span className="file-location" title={path}><bdi>{path}</bdi></span>
        <button type="button" className="icon-button" title={t("fileRefresh")} aria-label={t("fileRefresh")} disabled={busy}
          onClick={() => {
            if (disconnected) {setLoading(true); setNotice(undefined); setAttempt(a => a+1);}
            else request(listing ? "refresh" : "home");
          }}><RefreshCw size={16} /></button>
      </nav>
      <div className="file-columns"><span>{t("fileName")}</span><span>{t("fileSize")}</span></div>
      <div className="scroll-area file-list">
        <div className="scroll-viewport" ref={viewport} aria-busy={loading}>
          {listing?.items.map((entry, index) => {
            const Icon = entry.folder ? listing.path ? Folder : HardDrive : File;
            return <button type="button" key={entry.name} className="file-row" disabled={busy}
              aria-pressed={entry.folder ? undefined : index === selected} title={entry.name} onClick={() => {
                if (entry.folder) request("open", {index: listing.start + index});
                else {select(index); setNotice(undefined);}
              }}>
              <Icon size={17} className={entry.folder ? "file-folder" : ""} />
              <bdi>{entry.name}</bdi>
              {entry.folder ? <ChevronRight size={14} /> : <span>{fileSize(entry.size)}</span>}
            </button>;
          })}
          {(!listing || !listing.items.length) && <p>{loading ? t("fileLoading") : listing ? t("folderEmpty") : ""}</p>}
        </div>
        <Scrollbars target={viewport} axis="y" />
      </div>
      {listing && listing.pages > 1 && <div className="file-pages">
        <button type="button" className="icon-button" disabled={busy || !listing.page} aria-label={t("filePrevious")} onClick={() => request("page",{page:listing.page-1})}><ChevronLeft size={16} /></button>
        {listing.page+1} / {listing.pages}
        <button type="button" className="icon-button" disabled={busy || listing.page+1 >= listing.pages} aria-label={t("fileNext")} onClick={() => request("page",{page:listing.page+1})}><ChevronRight size={16} /></button>
      </div>}
      <footer>
        <div role="status">{progress !== undefined ? <>
          <span>{Math.floor(progress*100)}% · {item?.name}</span><progress value={progress} max={1} />
        </> : notice ? t(notice) : tooBig ? t("fileTooBig", {size:fileSize(listing!.maxSize)}) :
          item ? <bdi>{item.name}</bdi> : t("fileSelect")}</div>
        {progress !== undefined ? <button type="button" onClick={cancel}>{t("cancelDownload")}</button>
          : <button type="button" className="file-save" disabled={!canDownload} onClick={download}><Download size={15}/>{t("download")}</button>}
      </footer>
    </DialogPanel></div>
  </Dialog>;
}
