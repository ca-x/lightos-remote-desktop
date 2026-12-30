import i18n from "./i18n";

type Item = {name:string; size:number};
export type Transfer = {index:number; received:number; parts:ArrayBuffer[]};

export function saveDownload(name:string,parts:ArrayBuffer[]) {
  const link=document.createElement("a");
  const url=URL.createObjectURL(new Blob(parts,{type:"application/octet-stream"}));
  link.href=url;link.download=name;
  document.body.append(link);link.click();link.remove();
  setTimeout(()=>URL.revokeObjectURL(url),30000);
}

// Both the file picker and clipboard use sequential, offer-bound packets.
export function appendDownload(current:Transfer,offer:number,size:number,data:ArrayBuffer) {
  if(data.byteLength<17 || new Uint8Array(data)[0]!==6)return false;
  const view=new DataView(data);
  if(Number(view.getBigUint64(1,true))!==offer || view.getUint32(9,true)!==current.index)return false;
  const length=data.byteLength-17;
  if(view.getUint32(13,true)!==current.received || length!==Math.min(size-current.received,256*1024))return false;
  current.parts.push(data.slice(17));
  current.received+=length;
  return true;
}

// One outstanding chunk per connection bounds the data in flight on cancel.
// File lists and bytes stay in this tab and never enter the account relay.
export function createDownloads(send:(command:Record<string,unknown>)=>boolean, message:(notice:string)=>void) {
  let offer:number|null=null;
  let items:Item[]=[];
  let panel:HTMLElement|null=null;
  let current:Transfer|null=null;
  let timeout:ReturnType<typeof setTimeout>|undefined;
  const buttons:HTMLButtonElement[]=[];
  const status=document.createElement("p");

  function clear(cancel=false) {
    clearTimeout(timeout);
    if(cancel && offer!==null)send({type:"clipboard_download_cancel",offer});
    panel?.remove();
    panel=null;offer=null;items=[];current=null;buttons.length=0;
  }
  function fail() {
    if(!panel)return;
    current=null;
    clearTimeout(timeout);
    status.textContent=i18n.t("downloadFailed");
    for(const button of buttons)button.disabled=true;
    timeout=setTimeout(()=>clear(true),6000);
  }
  function request() {
    if(!current || offer===null)return;
    clearTimeout(timeout);
    timeout=setTimeout(fail,20000);
    if(!send({type:"clipboard_download",offer,index:current.index,offset:current.received}))fail();
  }
  function receive(value:Record<string,unknown>) {
    if(value.type==="clipboard_files_busy"){
      message(i18n.t("downloadBusy"));return true;
    }
    if(value.type==="clipboard_files_unavailable"){
      const interrupted=current!==null;
      clear();message((interrupted?i18n.t("downloadInterrupted")+" ":"")+i18n.t("downloadLimit"));return true;
    }
    if(value.type==="clipboard_download_failed"){
      if(current && offer===value.offer && current.index===value.index)fail();
      return true;
    }
    if(value.type!=="clipboard_files")return false;
    // Another copy can reach the host before our first chunk request.
    if(current)message(i18n.t("downloadInterrupted"));
    clear();
    if(!Number.isSafeInteger(value.offer)||!Array.isArray(value.files)||!value.files.length||value.files.length>32)return true;
    if(value.files.some(item=>!item||typeof item.name!=="string"||!Number.isSafeInteger(item.size)||item.size<0||item.size>128*1024*1024))return true;
    items=value.files;
    offer=Number(value.offer);
    panel=document.createElement("section");
    const header=document.createElement("div");
    const title=document.createElement("strong");
    title.textContent=i18n.t("downloadFiles");
    const close=document.createElement("button");
    close.textContent="×";
    close.setAttribute("aria-label",i18n.t("cancelDownload"));
    close.onclick=()=>clear(true);
    header.append(title,close);
    panel.append(header);
    items.forEach(({name,size},index)=>{
      const line=document.createElement("div");
      const label=document.createElement("strong");
      label.textContent=name;
      label.title=name;
      const button=document.createElement("button");
      button.className="file-download";
      button.textContent=i18n.t("download")+" · "+(size<1024?size+" B":(size/1048576).toFixed(2)+" MiB");
      button.onclick=()=>{
        if(current)return;
        for(const b of buttons)b.disabled=true;
        current={index,received:0,parts:[]};
        status.textContent="0%";
        request();
      };
      buttons.push(button);
      line.append(label,button);panel!.append(line);
    });
    status.textContent="";
    status.setAttribute("role","status");
    panel.append(status);
    document.getElementById("upload-stack")?.prepend(panel);
    timeout=setTimeout(()=>clear(true),115000);
    return true;
  }
  function binary(data:ArrayBuffer) {
    if(!data.byteLength || new Uint8Array(data)[0]!==6)return false;
    if(!current || data.byteLength<17)return true;
    const view=new DataView(data);
    if(Number(view.getBigUint64(1,true))!==offer || view.getUint32(9,true)!==current.index)return true;
    const {name,size}=items[current.index];
    if(offer===null || !appendDownload(current,offer,size,data)){fail();return true;}
    if(current.received<size){
      status.textContent=Math.floor(100*current.received/size)+"%";
      request();return true;
    }
    clearTimeout(timeout);
    saveDownload(name,current.parts);
    buttons[current.index].closest("div")?.remove();
    for(const button of buttons)button.disabled=false;
    current=null;status.textContent="";
    if(!buttons.some(button=>button.isConnected))clear(true);
    else timeout=setTimeout(()=>clear(true),115000);
    return true;
  }
  return {clear,receive,binary};
}
