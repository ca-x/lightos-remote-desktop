import {createDownloads} from "./downloads";
import {clipboardRelay, type ClipboardState, type SharedSelection} from "./clipboard-relay";
import {clipboardAccess} from "./clipboard-access";
import {formatting} from "./clipboard-html";
type Rich={text:string; html:string};
type Selection=Blob|string|Rich|null;
function isRich(value:Selection):value is Rich {
  return value!==null && typeof value==="object" && "html" in value;
}
const MAX_IMAGE = 8 * 1024 * 1024;
const CHUNK = 48 * 1024;

interface ClipboardOptions {
  send: (command: Record<string, unknown>) => boolean;
  ready: () => boolean;
  session: () => number;
  images: () => boolean;
  rich?:()=>boolean;
  binary?:()=>boolean;
  release: () => void;
  text: (value: string, shift?: boolean, html?:string) => void;
  message: (value: string) => void;
  downloadNotice?: (value: string) => void;
  shift?: () => boolean;
  signal?: AbortSignal;
  onState?: (state: ClipboardState) => void;
}

export function createClipboard(options: ClipboardOptions) {
  let sequence = 0;
  let busy = false;
  let operation = 0;
  let pending: { id: number; step: number; resolve: () => void; reject: (error: Error) => void; timer: ReturnType<typeof setTimeout> } | null = null;
  let socket: WebSocket | null = null, socketEpoch = 0, retry: ReturnType<typeof setTimeout> | null = null;
  let token: string | null = null, synchronize = false;
  let copyError:Error|null=null;
  let localActive=true;
  let focusTimer: ReturnType<typeof setTimeout> | undefined;
  let focusPending = false;
  const focused = () => localActive && !document.hidden && document.hasFocus();
  let supportsCopy=false, available=false;
  let connection: ClipboardState["connection"];
  const access = clipboardAccess(resetBaseline => {
    if (resetBaseline) {
      readEpoch++;
      mirroredKey = null;
      if (synchronize && access.canPoll()) void mirrorLocal();
    }
    notifyState();
  }, options.signal);
  let checkTimer:ReturnType<typeof setInterval>|undefined;
  let deferred:SharedSelection|null=null;
  let sharingEpoch=0, readEpoch=0;
  let writing=false, checkAfterTransfer=false;
  const relay=clipboardRelay(sharingChanged, receiveShared);
  let mirrorEpoch=0, mirrorId:number|null=null, mirrorBusy=false;
  let mirroredKey:string|null=null;
  let outbox:Record<string,unknown>[]=[];
  type Copy = { id:number; session:number; kind:"text"|"image"; copied:boolean; resolve:(blob:Blob)=>void; reject:(error:Error)=>void;
    outcome:Promise<boolean>; complete:(copied:boolean)=>void; localReady:Promise<void>; localComplete:()=>void;localFailure:(error:Error)=>void;
    write:Promise<void>|null; bytes:Uint8Array<ArrayBuffer>|null; received:number; timer:ReturnType<typeof setTimeout> };
  let copy:Copy|null=null;

  function send(command:Record<string,unknown>) {
    if(token&&command.mirror!==true&&["clipboard_paste_text","clipboard_set"].includes(String(command.type))) {
      cancelMirror();
      if(command.order===undefined)command={...command,order:++sequence};
    }
    // Committed text and ordinary text paste must retain their position among
    // key events. The bulk socket can overtake a preceding Backspace/selection.
    if (!token || command.type === "clipboard_paste_text") return options.send(command);
    if(!options.ready())return false;
    if(!socket||socket.readyState!==WebSocket.OPEN){if(outbox.length>=16)return false;outbox.push(command);return true;}
    if (socket.bufferedAmount>262144) {socket.close(4001,"Clipboard backpressure");return false;}
    try {socket.send(JSON.stringify(command));return true;}catch{return false;}
  }
  const downloads=createDownloads(send,options.downloadNotice ?? options.message);
  options.signal?.addEventListener("abort",()=>downloads.clear(),{once:true});
  function cancelMirror(notify=true) {
    mirrorEpoch++;
    if(!mirrorBusy)return;
    mirrorBusy=false;busy=false;operation++;
    const id=mirrorId;mirrorId=null;
    if(pending&&pending.id===id){const old=pending;pending=null;clearTimeout(old.timer);old.reject(new Error("Clipboard synchronization superseded."));}
    if(notify&&id!==null)send({type:"clipboard_cancel",id});
  }
  async function readLocal():Promise<Selection> {
    if(navigator.clipboard?.read) {
      let items: ClipboardItems;
      try { items = await navigator.clipboard.read(); }
      catch (error) {
        if (error instanceof Error && error.name === "NotSupportedError" && navigator.clipboard.readText)
          return navigator.clipboard.readText();
        throw error;
      }
      for(const item of items){const type=["image/png","image/jpeg","image/webp"].find(type=>item.types.includes(type));if(type)return item.getType(type);}
      for(const item of items)if(item.types.includes("text/plain")){
        const text=await (await item.getType("text/plain")).text();
        if(options.rich?.() && item.types.includes("text/html")){
          try{
            const html=formatting(await (await item.getType("text/html")).text(),text);
            if(html)return {text,html};
          }catch{ /* Plain text is still usable. */ }
        }
        return text;
      }
      return null;
    }
    return navigator.clipboard.readText();
  }
  async function localKey(value:Selection) {
    if(isRich(value))value=value.text;
    if(typeof value==="string"||value===null)return "text:"+(value??"").replaceAll("\r\n","\n");
    if(value.size>MAX_IMAGE)throw new Error("Clipboard image exceeds 8 MiB.");
    const hash=await crypto.subtle.digest("SHA-256",await value.arrayBuffer());
    return value.type+":"+Array.from(new Uint8Array(hash),byte=>byte.toString(16).padStart(2,"0")).join("");
  }
  async function writtenKey(value:SharedSelection) {
    // The browser can re-encode PNGs on write. Compare the bytes we will
    // actually read back, otherwise a clipboardchange echoes the same picture.
    if(typeof value!=="string" && synchronize && localActive && navigator.permissions?.query) {
      try {
        const permission=await navigator.permissions.query({name:"clipboard-read" as PermissionName});
        if(permission.state==="granted" && synchronize && localActive) {
          const stored=await readLocal();
          if(stored instanceof Blob)return localKey(stored);
        }
      } catch { /* Clipboard write permission does not imply read permission. */ }
    }
    return localKey(value);
  }
  void access.observe();
  function requestAccess() {
    const epoch = socketEpoch;
    void access.request(async () => {
      const value = await readLocal();
      if (epoch !== socketEpoch || !synchronize || writing || copy) return;
      const current = ++readEpoch;
      // Start with a comparison key, without publishing anything. Avoid a
      // second permission prompt on browsers with one-shot paste access.
      const key = await localKey(value).catch(() => null);
      if (current === readEpoch && epoch === socketEpoch && synchronize) mirroredKey = key;
    });
  }
  function notifyState() {
    options.onState?.({
      enabled: synchronize, available, connection,
      access: access.status(synchronize, options.images()),
      requestAccess,
    });
  }
  function sharingChanged(enabled:boolean, connected:boolean) {
    available=connected;
    if (connected) connection=undefined;
    else if (socket?.readyState===WebSocket.OPEN && supportsCopy) connection="clipboardRelayRetry";
    if(synchronize!==enabled) {
      synchronize=enabled;
      sharingEpoch++;readEpoch++;
      clearInterval(checkTimer);
      clearTimeout(focusTimer);
      focusPending=false;
      cancelMirror();mirroredKey=null;deferred=null;checkAfterTransfer=false;
      if(copy && copy.id>=4_000_000_000_000_000)cancelCopy();
      if(socket?.readyState===WebSocket.OPEN)socket.send(JSON.stringify({type:"clipboard_watch",enabled}));
      if(enabled) {
        void mirrorLocal();
        // Some embedded browsers only report focus, without clipboardchange.
        if(navigator.clipboard && !("onclipboardchange" in navigator.clipboard))
          checkTimer=setInterval(()=>{if (access.canPoll()) void mirrorLocal();},1200);
      }
    }
    notifyState();
  }
  function setSharing(enabled:boolean) {
    if(!available)return;
    if(enabled && !access.canRead()) requestAccess();
    if(enabled!==synchronize)relay.set(enabled);
  }
  function canWriteImage() {
    return typeof ClipboardItem !== "undefined" && !!navigator.clipboard?.write && ClipboardItem.supports?.("image/png") !== false;
  }
  async function writeLocal(value:SharedSelection) {
    if(typeof value==="string") {
      if (navigator.clipboard?.writeText) await navigator.clipboard.writeText(value);
      else await navigator.clipboard.write([new ClipboardItem({"text/plain":new Blob([value], {type:"text/plain"})})]);
    }
    else await navigator.clipboard.write([new ClipboardItem({"image/png":value})]);
  }
  async function applyShared(value:SharedSelection) {
    if(!synchronize||!options.ready())return;
    if(!localActive || document.hidden){deferred=value;return;}
    if (typeof value !== "string" && !canWriteImage()) return;
    const epoch=sharingEpoch;
    const current=++readEpoch;
    writing=true;
    try {
      await writeLocal(value);
      const key=await writtenKey(value);
      if(epoch!==sharingEpoch||current!==readEpoch)return;
      mirroredKey=key;
      copyError=null;
      access.succeeded("write");
    } catch (error) {
      if(epoch===sharingEpoch && localActive)access.failed("write", error);
    } finally {
      if(epoch===sharingEpoch)notifyState();
      writing=false;
    }
  }
  function receiveShared(value:SharedSelection) {
    if(!synchronize||!options.ready()||copy)return;
    cancelMirror();
    void applyShared(value);
    void mirrorToDesktop(value);
  }
  function localFocusLeft() {
    localActive = false;
    readEpoch++;
    clearTimeout(focusTimer);
    if (!synchronize) cancelMirror();
    if (copy && copy.id < 4_000_000_000_000_000) cancelCopy();
    copyError = null;
  }
  function localFocusEntered() {
    if (document.hidden || !document.hasFocus()) return;
    localActive = true;
    clearTimeout(focusTimer);
    if (!synchronize || !token) return;
    focusPending = true;
    // Visibility and window focus arrive in either order. Some WebViews
    // also need a moment before the focused document can read the clipboard.
    const delays = [120, 350, 900, 1800];
    const check = async (attempt: number) => {
      const current = sharingEpoch;
      if (focused()) await mirrorLocal(true);
      if (current !== sharingEpoch || !localActive || !focusPending ||
          attempt >= delays.length || !access.granted() || options.signal?.aborted) return;
      clearTimeout(focusTimer);
      focusTimer = setTimeout(() => void check(attempt + 1), delays[attempt]);
    };
    void check(0);
  }
  async function mirrorLocal(recheck = false) {
    if(!synchronize||!token||!focused()||!options.ready()||copy||writing)return;
    if(busy){checkAfterTransfer=mirrorBusy;return;}
    if (!access.canRead() && !(recheck && access.granted())) {
      // Write access can still work without local read permission.
      const previous=deferred;deferred=null;
      if (previous!==null) await applyShared(previous);
      return;
    }
    const epoch=++readEpoch;
    let value: Selection;
    try {
      value = await readLocal();
    } catch (error) {
      if (epoch===readEpoch && focused()) access.failed("read", error);
      return;
    }
    try {
      const key=await localKey(value);
      if(epoch!==readEpoch||!synchronize||!focused()||!options.ready()||copy||busy||writing)return;
      access.succeeded("read");
      const changed=mirroredKey!==null && key!==mirroredKey;
      const previous=deferred;deferred=null;
      if(!changed || !value) {
        mirroredKey = key;
        focusPending = false;
        if(!changed && previous!==null)await applyShared(previous);
        return;
      }
      copyError=null;
      const selection=isRich(value)?value.text:typeof value==="string"?value:await png(value);
      if(epoch!==readEpoch||!synchronize||!focused()||!options.ready()||copy||busy)return;
      if(typeof selection==="string" && (selection.includes("\0") || new TextEncoder().encode(selection).length>65536)) {
        options.message("Clipboard text is invalid or exceeds 64 KiB.");
        return;
      }
      relay.publish(selection);
      await mirrorToDesktop(selection, key);
    } catch(error) {
      if(epoch!==readEpoch)return;
      options.message("Clipboard: " + (error instanceof Error ? error.message : String(error)));
    }
  }
  async function mirrorToDesktop(value:SharedSelection, localKey?:string) {
    if(!synchronize||!options.ready()||copy||busy||socket?.readyState!==WebSocket.OPEN)return;
    if (typeof value !== "string" && !options.images()) return;
    const epoch=++mirrorEpoch,session=options.session(),current=++operation,id=++sequence;
    busy=mirrorBusy=true;mirrorId=id;
    try {
      if(typeof value==="string"){
        // Leave room for the protocol envelope in the 96 KiB host frame.
        if(new TextEncoder().encode(JSON.stringify(value)).length>95*1024)throw Error("Clipboard text too large.");
      }
      await request({type:"clipboard_mirror_start",mirror:true},id,0);
      if(epoch!==mirrorEpoch||current!==operation||session!==options.session()||!options.ready())return;
      if(typeof value==="string")await request({type:"clipboard_set",text:value,mirror:true},id,1);
      else await transfer(value,session,false,current,id);
      // Reading local data is not proof that the host accepted it.
      if (localKey !== undefined && epoch === mirrorEpoch && current === operation &&
          session === options.session() && options.ready()) {
        mirroredKey = localKey;
        focusPending = false;
      }
    } catch(error) {
      if(epoch===mirrorEpoch&&session===options.session()&&options.ready())options.message(`Clipboard synchronization: ${error instanceof Error?error.message:String(error)}`);
    } finally {
      if(current===operation){
        busy=mirrorBusy=false;mirrorId=null;
        if(checkAfterTransfer){checkAfterTransfer=false;void mirrorLocal();}
      }
    }
  }
  navigator.clipboard?.addEventListener?.("clipboardchange",()=>{void mirrorLocal(true);},{signal:options.signal});
  options.signal?.addEventListener("abort",()=>{clearTimeout(focusTimer);relay.close();},{once:true});

  function cancelCopy(error?:Error) {
    if(!copy)return;
    if(error)copyError=error;
    const old=copy;copy=null;clearTimeout(old.timer);old.reject(new Error("Copy cancelled."));old.complete(false);old.localFailure(new Error("Copy cancelled."));
  }
  function connect(next:string|null, supported=false, desktopEpoch:number|null=null) {
    downloads.clear();
    socketEpoch++;const epoch=socketEpoch;
    if(retry!==null)clearTimeout(retry);retry=null;
    if(socket){socket.onmessage=socket.onclose=socket.onerror=null;socket.close();socket=null;}
    token=next;supportsCopy=supported;
    connection = !next || !supported ? "clipboardUnsupported" : undefined;
    relay.close();
    outbox=[];
    if(!next)return;
    const endpoint=new URL("./clipboard",location.href);endpoint.protocol=location.protocol==="https:"?"wss:":"ws:";endpoint.searchParams.set("session",next);
    if (desktopEpoch !== null) endpoint.searchParams.set("epoch",String(desktopEpoch));
    let delay=250;
    function open() {
      if(epoch!==socketEpoch||options.signal?.aborted)return;
      // A native resize can still be waiting for its first frame when
      // the desktop becomes ready or the clipboard socket reconnects.
      if(!options.ready()){
        retry=setTimeout(open,250);
        return;
      }
      const current=new WebSocket(endpoint);current.binaryType="arraybuffer";socket=current;
      const timeout = setTimeout(() => { if (socket===current) current.close(); }, 10000);
      current.onopen=()=>{
        clearTimeout(timeout);
        if(socket!==current)return;
        const queued=outbox;outbox=[];
        for(const command of queued)if(!send(command))break;
        if(supported)relay.open();
      };
      current.onmessage=event=>{
        if(epoch!==socketEpoch||socket!==current)return;
        delay=250;
        if(typeof event.data==="string") {try{const value=JSON.parse(event.data);if(!downloads.receive(value)&&!receive(value)&&value.type==="error")options.message(`Clipboard: ${String(value.message)}`);}catch{}}
        else if(event.data instanceof ArrayBuffer && !downloads.binary(event.data))receiveBinary(event.data);
      };
      current.onerror=()=>{if(socket===current)current.close();};
      current.onclose=()=>{
        clearTimeout(timeout);
        if(epoch!==socketEpoch||socket!==current)return;
        if (supported) connection="clipboardReconnecting";
        downloads.clear();socket=null;outbox=[];relay.close();cancelMirror(false);cancelCopy(new Error("Clipboard connection lost during copy."));
        if(pending){const old=pending;pending=null;clearTimeout(old.timer);old.reject(new Error("Clipboard connection lost."));}
        retry=setTimeout(()=>{retry=null;open();},delay);delay=Math.min(5000,delay*2);
      };
    }
    open();
  }

  function beginCopy(id:number,gesture:boolean) {
    if(gesture)cancelMirror();
    cancelCopy();copyError=null;
    let resolve!:(blob:Blob)=>void,reject!:(error:Error)=>void,complete!:(value:boolean)=>void;
    const content=new Promise<Blob>((a,b)=>{resolve=a;reject=b;});
    // A rejected image/text alternative must never become an unhandled rejection.
    void content.catch(()=>{});
    const outcome=new Promise<boolean>(done=>{complete=done;});
    let localComplete!:()=>void,localFailure!:(error:Error)=>void;
    const localReady=new Promise<void>((a,b)=>{localComplete=a;localFailure=b;});void localReady.catch(()=>{});
    const current:Copy={id,session:options.session(),kind:"text",copied:false,resolve,reject,complete,outcome,localReady,localComplete,localFailure,write:null,bytes:null,received:0,
      timer:setTimeout(()=>{if(copy===current)cancelCopy(new Error("Clipboard copy timed out."));},15000)};
    copy=current;
    if(gesture&&typeof ClipboardItem!=="undefined"&&navigator.clipboard?.write) {
      // Start the write during the copy gesture; Safari requires the gesture
      // even when the remotely supplied text arrives asynchronously.
      try { current.write=navigator.clipboard.write([new ClipboardItem({"text/plain":content})]); }
      catch(error) { current.write=Promise.reject(error); }
      void current.write.catch(()=>{});
    }
    return current;
  }
  function copyKey(code:number,chord?:number[],semantic=false) {
    if(!supportsCopy||!token||!options.ready())return false;
    const current=beginCopy(++sequence,true);
    // The key travels on the input connection, in order with its modifiers and
    // key-up. Clipboard data comes back on the independent bulk connection.
    if(!options.send({type:"clipboard_copy_key",id:current.id,code,...(chord?{chord}: {}),...(semantic?{semantic:true}:{})})){cancelCopy();return false;}
    return true;
  }
  async function finishCopy(current:Copy,blob:Blob,rich?:string) {
    if(copy!==current||current.session!==options.session()||!options.ready())return;
    cancelMirror();readEpoch++;
    if(synchronize) {
      const selection=current.kind==="text"?await blob.text():blob;
      if(copy!==current||!options.ready()||current.session!==options.session())return;
      if(synchronize)relay.publish(selection);
      if(!localActive || document.hidden) {
        deferred=selection;
        clearTimeout(current.timer);current.complete(true);current.localComplete();copy=null;
        return;
      }
    }
    clearTimeout(current.timer);current.copied=true;current.complete(true);
    try {
      if(current.kind==="text") {
        current.resolve(blob);
        if(current.write)await current.write;
        else if(!rich) await writeLocal(await blob.text());
        if(rich && copy===current && options.ready()){
          const html=formatting(rich,await blob.text());
          try{
            if(!html || !navigator.clipboard?.write)throw Error();
            await navigator.clipboard.write([new ClipboardItem({"text/plain":blob,"text/html":new Blob([html],{type:"text/html"})})]);
          }catch{if(!current.write && copy===current)await writeLocal(await blob.text());}
        }
      } else {
        current.reject(new Error("Image copy."));
        if(!canWriteImage())throw new Error("Image clipboard write is unavailable.");
        await navigator.clipboard.write([new ClipboardItem({"image/png":blob})]);
      }
      const key=await writtenKey(current.kind==="text"?await blob.text():blob);
      if(copy!==current||current.session!==options.session())return;
      mirroredKey=key;
      access.succeeded("write");
      current.localComplete();
      if(copy===current){copy=null;options.message("Remote clipboard copied to this device.");}
    } catch(error) {
      const failure=error instanceof Error?error:new Error(String(error));current.localFailure(failure);
      if(copy===current){
        if (current.kind==="text" || canWriteImage()) access.failed("write",error);
        copyError=failure;copy=null;options.message(`Clipboard synchronization failed: ${failure.message}`);
      }
    }
  }
  function receiveBinary(buffer:ArrayBuffer) {
    const data=new Uint8Array(buffer);if(data[0]!==5||data.length<13)return;
    const view=new DataView(buffer);const id=Number(view.getBigUint64(1,true)),offset=view.getUint32(9,true);
    if(!copy||copy.id!==id||!copy.bytes||offset!==copy.received||copy.received+data.length-13>copy.bytes.length)return;
    copy.bytes.set(data.subarray(13),offset);copy.received+=data.length-13;
    clearTimeout(copy.timer);const current=copy;current.timer=setTimeout(()=>{if(copy===current)cancelCopy(new Error("Clipboard copy timed out."));},15000);
  }

  function reset() {
    cancelMirror(false);mirroredKey=null;
    cancelCopy();copyError=null;connect(null);
    operation++;
    busy = false;
    if (pending) {
      clearTimeout(pending.timer);
      pending.reject(new Error("Clipboard transfer interrupted."));
      pending = null;
    }
  }

  function receive(value: Record<string, unknown>) {
    if(value.type==="clipboard_copy_started") {
      if(copy&&copy.id<4_000_000_000_000_000)return true;
      if(synchronize&&options.ready()&&Number.isSafeInteger(value.id)&&Number(value.id)>=4_000_000_000_000_000)beginCopy(Number(value.id),false);
      return true;
    }
    if(value.type==="clipboard_copy"||value.type==="clipboard_copy_begin"||value.type==="clipboard_copy_end") {
      const current=copy;if(!current||value.id!==current.id)return true;
      if(value.type==="clipboard_copy_begin") {
        if(value.mime!=="image/png"||!Number.isSafeInteger(value.size)||Number(value.size)<1||Number(value.size)>MAX_IMAGE){cancelCopy(new Error("Invalid clipboard image."));return true;}
        current.kind="image";current.bytes=new Uint8Array(Number(value.size));current.copied=true;current.complete(true);current.reject(new Error("Image copy."));
      } else if(value.type==="clipboard_copy_end") {
        if(current.bytes&&current.received===current.bytes.length)void finishCopy(current,new Blob([current.bytes],{type:"image/png"}));else cancelCopy(new Error("Incomplete clipboard image."));
      } else if(value.copied===true&&typeof value.text==="string")void finishCopy(current,new Blob([value.text],{type:"text/plain"}),typeof value.html==="string"?value.html:undefined);
      else {
        current.copied=value.copied===true;current.complete(current.copied);current.reject(new Error(typeof value.error==="string"?value.error:"No copied selection."));
        if(current.copied||value.error){copyError=new Error(String(value.error??"Clipboard synchronization failed."));current.localFailure(copyError);}else current.localComplete();
        clearTimeout(current.timer);copy=null;if(value.error)options.message(`Clipboard: ${String(value.error)}`);
        else void mirrorLocal();
      }
      return true;
    }
    if (value.type !== "clipboard_ack") return false;
    if (pending && value.id === pending.id && value.step === pending.step) {
      const request = pending;
      pending = null;
      clearTimeout(request.timer);
      if (typeof value.error === "string") request.reject(new Error(value.error));
      else request.resolve();
    }
    return true;
  }

  function request(command: Record<string, unknown>, id: number, step: number) {
    return new Promise<void>((resolve, reject) => {
      const timer = setTimeout(() => { pending = null; reject(new Error("Clipboard transfer timed out.")); }, 10000);
      pending = { id, step, resolve, reject, timer };
      if (!send({ ...command, id, step })) {
        // A failed transfer must not discard the session's reconnect timer.
        clearTimeout(timer);
        pending = null;
        reject(new Error("Clipboard transfer interrupted."));
      }
    });
  }

  async function png(blob: Blob) {
    if (blob.size > MAX_IMAGE) throw new Error("Clipboard image exceeds 8 MiB.");
    if (blob.type === "image/png") return blob;
    const bitmap = await createImageBitmap(blob);
    try {
      if (bitmap.width > 8192 || bitmap.height > 8192 || bitmap.width * bitmap.height > 33554432) throw new Error("Clipboard image dimensions are too large.");
      const canvas = document.createElement("canvas");
      canvas.width = bitmap.width; canvas.height = bitmap.height;
      canvas.getContext("2d")!.drawImage(bitmap, 0, 0);
      return await new Promise<Blob>((resolve, reject) => canvas.toBlob(value => value ? resolve(value) : reject(new Error("Could not read clipboard image.")), "image/png"));
    } finally { bitmap.close(); }
  }

  async function transfer(blob: Blob, session: number, shift: boolean, current=operation, mirroredId?:number) {
    if (!options.images()) throw new Error("This server does not support image clipboard transfer.");
    const image = await png(blob);
    if (image.size > MAX_IMAGE) throw new Error("Clipboard image exceeds 8 MiB.");
    const bytes = new Uint8Array(await image.arrayBuffer());
    if (session !== options.session() || !options.ready()) return;
    if(current!==operation)return;
    const id = mirroredId??++sequence;
    const flags=mirroredId===undefined?{}:{mirror:true};
    if(mirroredId===undefined)options.release();
    await request({ type: "clipboard_image_start", size: bytes.length,...flags }, id, 0);
    let step = 1;
    for (let offset = 0; offset < bytes.length; offset += CHUNK) {
      if (current!==operation || session !== options.session() || !options.ready()) return;
      const slice=bytes.subarray(offset,offset+CHUNK);
      if(token&&options.binary?.()) {
        // The ordered socket only needs an acknowledgement for start and
        // commit. Keep a small bounded pipeline without base64 conversion.
        const link=socket;
        const until=performance.now()+12000;
        while(link && link.readyState===WebSocket.OPEN && link.bufferedAmount>192*1024){
          if(current!==operation || session!==options.session() || !options.ready())return;
          if(performance.now()>=until)throw Error("Clipboard transfer timed out.");
          await new Promise(done=>setTimeout(done,6));
        }
        if(current!==operation || session!==options.session() || !options.ready())return;
        if(!link || link!==socket || link.readyState!==WebSocket.OPEN)throw Error("Clipboard connection interrupted.");
        const buffer=new Uint8Array(13+slice.length),view=new DataView(buffer.buffer);
        buffer[0]=5;view.setBigUint64(1,BigInt(id),true);view.setUint32(9,step++,true);
        buffer.set(slice,13);
        link.send(buffer);
      }else{
        const data = btoa(String.fromCharCode(...slice));
        await request({ type: "clipboard_image_chunk", data,...flags }, id, step++);
      }
    }
    if (current===operation && session === options.session() && options.ready()) {
      await request({ type: mirroredId===undefined?"clipboard_image_paste":"clipboard_image_set", shift,...flags }, id, step);
      if(mirroredId===undefined)options.message("Clipboard image pasted.");
    }
  }

  async function perform(read: () => Promise<Selection>, shift=options.shift?.()??false) {
    if (busy || !options.ready()) return;
    busy = true;
    const current = ++operation;
    const session = options.session();
    try {
      const value = await read();
      if (session !== options.session() || !options.ready()) return;
      if (typeof value === "string") options.text(value,shift);
      else if (isRich(value)) options.text(value.text,shift,shift?undefined:value.html);
      else if(value) await transfer(value,session,shift,current);
      else options.message("No text or image is available in the clipboard.");
    } catch (error) {
      if (session === options.session() && options.ready()) options.message(`Clipboard: ${error instanceof Error ? error.message : String(error)}`);
    } finally { if (current === operation) busy = false; }
  }

  return {
    receive, reset, connect, copyKey, send, setSharing,
    copying:()=>copy!==null&&copy.id<4_000_000_000_000_000,
    localFocusLeft, localFocusEntered,
    // Raw keyboard capture otherwise forwards Ctrl+V before the bulk socket
    // has acknowledged the copy made in a different application.
    needsLocalPaste: () => synchronize && !!token && (focusPending || mirrorBusy) && focused(),
    canReadLocal: () => access.canRead() || access.granted(),
    localChanged:()=>{cancelCopy();copyError=null;cancelMirror();setTimeout(()=>{void mirrorLocal();},0);},
    paste(event: ClipboardEvent) {
      cancelMirror();
      event.preventDefault();
      const items = Array.from(event.clipboardData?.items ?? []);
      const image = items.find(item => item.kind === "file" && ["image/png", "image/jpeg", "image/webp"].includes(item.type))?.getAsFile();
      const text = event.clipboardData?.getData("text/plain") ?? "";
      const html=options.rich?.()?formatting(event.clipboardData?.getData("text/html")??"",text):undefined;
      const current=copy,shift=options.shift?.()??false,session=options.session();
      const paste=async()=>{
        const copied=current?await current.outcome:false;
        if(!options.ready()||session!==options.session())return;
        if(copied&&current){
          try{await current.localReady;}catch{options.message("Clipboard synchronization failed; stale content was not pasted.");return;}
          return this.read(true,shift);
        }
        if(copyError){options.message("Clipboard synchronization failed; stale content was not pasted.");return;}
        if(image)return perform(async()=>image);
        html && !shift ? options.text(text,shift,html) : options.text(text,shift);
      };
      if(current||copyError)return paste();
      if (image) return perform(async () => image);
      if (options.ready()) { if(html && !shift)options.text(text,shift,html);else options.text(text,shift); }
    },
    read(forceLocal=false,shift=options.shift?.()??false,onRead?:()=>void):Promise<void> {
      cancelMirror();
      const current=copy,session=options.session();
      if(!forceLocal&&(current||copyError)) {
        return (async()=>{const copied=current?await current.outcome:false;if(!options.ready()||session!==options.session())return;
          if(copied&&current){try{await current.localReady;}catch{options.message("Clipboard synchronization failed; stale content was not pasted.");return;}}
          if(copyError){options.message("Clipboard synchronization failed; stale content was not pasted.");return;}
          await this.read(true,shift);
        })();
      }
      if(forceLocal)copyError=null;
      return perform(async () => {
        try {
          const value = await readLocal();
          if (session===options.session() && options.ready()) {
            access.succeeded("read");
            if (value) onRead?.();
          }
          return value;
        } catch (error) {
          if (session===options.session()) access.failed("read", error);
          throw error;
        }
      },shift);
    },
  };
}
