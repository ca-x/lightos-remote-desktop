import "./uploads.css";

export type UploadItem = {path:string; file?:File};
export type UploadTarget = {session:string; send:(items:UploadItem[])=>void};
type Batch = {items:UploadItem[]; token:string; panel:HTMLElement; status:HTMLElement; title:HTMLElement;
  retry:HTMLButtonElement; progress:HTMLProgressElement; stop:AbortController; timer?:number; running:boolean};
type Options = { onStart:()=>void; token:()=>string|null; signal:AbortSignal; pressure:()=>number; message:(text:string)=>void };
const delay = (ms:number)=>new Promise(resolve=>setTimeout(resolve,ms));
const size = (n:number)=> n<1024 ? n+" B" : n<1048576 ? (n/1024).toFixed(1)+" KB" : (n/1048576).toFixed(1)+" MB";

async function walk(entry:FileSystemEntry, prefix:string, out:UploadItem[], stop:AbortSignal) {
  stop.throwIfAborted();
  if(out.length>=10000 || prefix.split("/").length>48) throw Error("每批最多 10000 项、48 层目录");
  const path=prefix+entry.name;
  if(entry.isFile) {
    const file=await new Promise<File>((ok,fail)=>(entry as FileSystemFileEntry).file(ok,fail));
    out.push({path,file});
  } else if(entry.isDirectory) {
    out.push({path});
    const reader=(entry as FileSystemDirectoryEntry).createReader();
    for (;;) {
      const entries=await new Promise<FileSystemEntry[]>((ok,fail)=>reader.readEntries(ok,fail));
      if (!entries.length) break;
      for (const child of entries) await walk(child,path+"/",out,stop);
    }
  } else throw Error("无法读取此文件");
}

export async function readDrop(data:DataTransfer, stop:AbortSignal):Promise<UploadItem[]> {
  // Snapshot every root before the browser revokes the drag data store.
  const items=Array.from(data.items).filter(item=>item.kind==="file");
  const entries=items.map(item=>item.webkitGetAsEntry?.()).filter((e):e is FileSystemEntry=>!!e);
  if(!entries.length)return Array.from(data.files,file=>({file,path:file.webkitRelativePath||file.name}));
  if(entries.length!==items.length)throw Error("有文件无法读取，请重新选择");
  const result:UploadItem[]=[];
  for(const entry of entries)await walk(entry,"",result,stop);
  return result;
}

// Resolve only after the receiver has closed the batch. Limit unacknowledged
// data to bound cancellation latency, even when a proxy buffers socket writes.
async function transmit(job:Batch,pressure:Options["pressure"]) {
  const endpoint=new URL("./upload",location.href);
  endpoint.protocol=location.protocol==="https:"?"wss:":"ws:";
  endpoint.searchParams.set("session",job.token);
  const socket=new WebSocket(endpoint);
  const signal=job.stop.signal;
  const total=job.items.reduce((n,item)=>n+(item.file?.size??0),0);
  let sent=0,confirmed=0,queued=0,index=0,open=false,finished=false;
  let error="",last=performance.now();
  const abort=()=>socket.close();
  signal.addEventListener("abort",abort,{once:true});
  socket.onopen=()=>{open=true;};
  socket.onclose=()=>{if(!finished)error||="连接中断，请重试";};
  socket.onmessage=e=>{
    if(signal.aborted) return;
    const ack=JSON.parse(e.data);
    last=performance.now();
    if(typeof ack==="number") {
      confirmed=ack;
      queued--;
      const ratio=total?confirmed/total:index/job.items.length;
      job.progress.value=ratio;
      job.status.textContent=index+" / "+job.items.length+" 项 · "+size(confirmed)+" / "+size(total)+" · "+Math.floor(ratio*100)+"%";
    } else if(ack.done) {
      finished=true;
      job.progress.value=1;
      job.title.textContent="上传完成";
      job.title.removeAttribute("title");
      const item=ack.name || ack.folder;
      job.status.textContent="已保存到 Downloads"+(item?"/"+item:"");
    } else error="无法保存，请检查重名、文件名和剩余空间";
  };
  const check=()=>{
    signal.throwIfAborted();
    if(error)throw Error(error);
    if(performance.now()-last>35000) throw Error("等待远端确认超时");
  };
  const room=async()=>{
    while(!open || queued>=12 || sent-confirmed>=512*1024 || socket.bufferedAmount>262144) {check();await delay(8);}
    check();
  };
  try {
    let rate=4*1024*1024, next=performance.now(),sample=next;
    for(const {path,file} of job.items){
      await room();
      index++;
      job.title.textContent="正在上传 "+path;
      job.title.title=path;
      socket.send(JSON.stringify(file?{type:"file",path,size:file.size}:{type:"folder",path}));
      queued++;
      if(!file)continue;
      for(let offset=0;offset<file.size;offset+=65536) {
        await room();
        const now=performance.now();
        if(now-sample>=400){
          const load=pressure();
          rate=load>=2?Math.max(128*1024,rate*.45):load>=1?Math.max(256*1024,rate*.78):Math.min(24*1024*1024,rate*1.22);
          sample=now;
        }
        if(next>now+2)await delay(next-now);
        const data=await file.slice(offset,offset+65536).arrayBuffer();
        check();
        next=Math.max(next,performance.now()-8)+data.byteLength*1000/rate;
        socket.send(data);
        sent+=data.byteLength;
        queued++;
      }
    }
    while(queued){check();await delay(8);}
    check();
    socket.send(JSON.stringify({type:"finish"}));
    while(!finished){check();await delay(15);}
  } finally {
    signal.removeEventListener("abort",abort);
    socket.close();
  }
}

export function createUploads(options:Options) {
  const stack=document.getElementById("upload-stack")!;
  const overlay=document.getElementById("upload-drop")!;
  const jobs=new Set<Batch>();
  const pending:Batch[]=[];
  let active=false;
  function remove(job:Batch){
    clearTimeout(job.timer);
    job.stop.abort();
    job.panel.remove();
    jobs.delete(job);
  }
  function reset(){
    overlay.hidden=true;
    pending.length=0;
    for(const job of jobs) remove(job);
  }
  async function drain(){
    if(active)return;
    active=true;
    try {
      while(pending.length){
        const job=pending.shift()!;
        if(!jobs.has(job)||options.token()!==job.token){remove(job);continue;}
        job.running=true;
        try {
          await transmit(job,options.pressure);
          if(jobs.has(job))job.timer=window.setTimeout(()=>remove(job),2000);
        } catch(error){
          if(!jobs.has(job))continue;
          job.panel.dataset.state="error";
          job.title.textContent="上传失败";
          job.status.textContent=error instanceof Error ? error.message : "传输中断";
          job.retry.hidden=false;
        } finally {
          job.running=false;
          // Let the host retire the preceding exclusive lease.
          await delay(100);
        }
      }
    } finally {active=false;}
  }
  function queue(job:Batch) {
    if(!jobs.has(job) || job.running || pending.includes(job))return;
    if (options.token()!==job.token) {remove(job);return;}
    job.title.textContent="等待上传 · "+job.items[0].path;
    job.title.title=job.items[0].path;
    job.status.textContent=job.items.length+" 项";
    job.retry.hidden=true;
    job.progress.value=0;
    job.panel.dataset.state="";
    pending.push(job);
    void drain();
  }
  async function add(source:UploadItem[]|DataTransfer) {
    const token=options.token();
    if(!token)return options.message("需要已解锁的远端桌面和控制权");
    if(jobs.size>=12)return options.message("上传队列已满");
    options.onStart();
    const panel=document.createElement("section");
    const head=document.createElement("div");
    const title=document.createElement("strong");
    title.textContent="正在读取文件…";
    const close=document.createElement("button");
    close.type="button"; close.textContent="×"; close.setAttribute("aria-label","取消上传或关闭提示");
    const status=document.createElement("p");
    const retry=document.createElement("button");
    retry.type="button"; retry.textContent="重试"; retry.hidden=true;
    const progress=document.createElement("progress");
    progress.max=1;
    const job:Batch={items:[],token,panel,title,status,retry,progress,stop:new AbortController(),running:false};
    jobs.add(job);
    head.append(title,retry,close);
    panel.append(head,status,progress);
    panel.setAttribute("aria-live","polite");
    stack.append(panel);
    close.onclick=()=>remove(job);
    retry.onclick=()=>queue(job);
    try {
      job.items=Array.isArray(source)?source:await readDrop(source,job.stop.signal);
      if(!job.items.length || job.items.length>10000)throw Error("请选择 1 到 10000 个文件或文件夹");
      queue(job);
    } catch(error) {
      if(!jobs.has(job))return;
      panel.dataset.state="error";
      title.textContent="读取失败，请重新选择";
      status.textContent=error instanceof Error ? error.message : "无法读取文件";
      progress.value=0;
    }
  }
  const signal=options.signal;
  window.addEventListener("dragover",e=>{
    if(e.defaultPrevented || !e.dataTransfer?.types.includes("Files"))return;
    e.preventDefault();
    e.dataTransfer.dropEffect=options.token()?"copy":"none";
    overlay.hidden=!options.token();
  },{signal});
  window.addEventListener("dragleave",e=>{if(!e.relatedTarget)overlay.hidden=true;},{signal});
  window.addEventListener("drop",e=>{
    overlay.hidden=true;
    const data=e.dataTransfer;
    if(e.defaultPrevented || !data?.types.includes("Files"))return;
    e.preventDefault();
    void add(data);
  },{signal});
  function target():UploadTarget|undefined {
    const session=options.token();
    if(!session)return;
    return {session,send(items){
      // A picker opened by the previous controller cannot send after reconnect.
      if(options.token()===session)void add(items);
    }};
  }
  signal.addEventListener("abort",reset,{once:true});
  return {reset,target};
}
