import { animateConnection } from "./connecting.js";

const zh = navigator.language.toLowerCase().startsWith("zh");
const query = new URLSearchParams(location.search);
const id = query.get("id");
const direct = location.pathname.startsWith("/remote-desktop/");
const fromLightOS = query.get("from") === "lightos";
const destination = "/desktop/" + id + "/" + (fromLightOS ? "?from=lightos" : "");
const loader = document.querySelector("canvas");
const card = document.querySelector(".reconnect-card");
const back = card.querySelector("a");
const button = card.querySelector("button");
const status = card.querySelector("[role=status]");
document.documentElement.lang = zh ? "zh-CN" : "en";
loader.setAttribute("aria-label", zh ? "正在连接远程桌面" : "Connecting to remote desktop");
const stop = animateConnection(loader);
back.href = !direct && fromLightOS ? "/return/lightos" : "/";
back.textContent = zh ? "返回主页" : "Back home";
button.textContent = zh ? "立即重试" : "Retry now";
card.querySelector("h1").textContent = zh ? "暂时无法连接桌面" : "Desktop unavailable";
let retry, countdown, busy = false, attempts = 0;
let lastLaunch = 0, firstFailure = 0;

function recover(reason,auto=true) {
  clearTimeout(retry);
  clearInterval(countdown);
  firstFailure ||= Date.now();
  // The initial failure isn't a retry. Short outages never open the panel.
  const failedRetries = attempts++;
  const delay = [1,2,5,8][failedRetries] ?? 15;
  if (auto) {
    retry = setTimeout(connect,delay*1000);
    if (card.hidden && (failedRetries < 3 || Date.now()-firstFailure < 8000)) return;
  }
  stop();
  loader.hidden = true;
  card.hidden = false;
  card.querySelector("p").textContent = reason;
  button.disabled = false;
  status.hidden = !auto;
  if (!auto) {
    window.removeEventListener("online",connect);
    return;
  }
  const until = Date.now()+delay*1000;
  const tick = () => {
    const seconds = Math.max(1,Math.ceil((until-Date.now())/1000));
    status.textContent = zh ? `${seconds} 秒后自动重连` : `Retrying in ${seconds}s`;
  };
  tick();
  countdown = setInterval(tick,1000);
}

async function connect() {
  if (busy) return;
  clearTimeout(retry);
  clearInterval(countdown);
  if (!direct && !/^[0-9a-f]{32}$/.test(id)) {
    recover(zh?"桌面地址无效，请返回主页重新选择设备。":"Invalid desktop link. Select a device on the home page.",false);
    button.hidden=true;
    return;
  }
  busy = true;
  button.disabled = true;
  status.hidden = false;
  status.textContent = zh ? "正在重新连接…" : "Reconnecting…";
  try {
    if (direct) {
      // LightOS can still serve this page while its instance is booting.
      // A probe uses the authenticated URL but never follows a login redirect.
      const page = await fetch(location.href, {cache:"no-store",redirect:"error",signal:AbortSignal.timeout(8000)});
      if (!page.ok || !page.headers.get("content-type")?.includes("text/html")) throw Error();
      location.reload();
      return;
    }
    const response = await fetch(query.has("recover") ? "/api/targets" : "/api/targets?kind=device",{cache:"no-store",signal:AbortSignal.timeout(8000)});
    if (response.redirected || response.status===401) {
      recover(zh?"登录已过期，请返回主页重新登录。":"Sign in again from the home page.",false);
      return;
    }
    if (!response.ok) throw Error();
    const item = (await response.json()).targets.find(target=>target.id===id);
    if (!item?.online) {
      recover(zh?"设备暂时离线，开机后将自动恢复连接。":"The device is offline. We’ll reconnect when it comes online.");
      return;
    }
    if (item.current_device || item.status==="permission_required" || item.kind==="device" && (!item.access_enabled || !item.installed)) {
      recover(zh?"请返回主页检查设备的远程访问权限和服务状态。":"Check remote access and permissions on the device card.",false);
      return;
    }
    if (item.can_connect && item.ready) {
      if (query.has("recover") || !card.hidden) {
        // A freshly registered agent can precede the actual HTTP service.
        const check = await fetch(destination,{redirect:"error",cache:"no-store",signal:AbortSignal.timeout(6500)});
        if (!check.ok || !check.headers.get("content-type")?.includes("text/html")) throw Error();
      }
      location.replace(destination);
      return;
    }
    if (item.can_launch && Date.now()-lastLaunch > 12000) {
      lastLaunch=Date.now();
      const launch = await fetch("/api/hosts/"+id+"/connect",{method:"POST",headers:{"Content-Type":"application/json"},body:"{}",signal:AbortSignal.timeout(16000)});
      if (!launch.ok || launch.redirected) throw Error();
      // The agent may already have reported readiness while the POST ran.
      // Recheck once immediately, then back off as before if still starting.
      retry = setTimeout(connect, 0);
      return;
    }
    if (card.hidden && lastLaunch && Date.now()-lastLaunch<10000) {
      retry=setTimeout(connect,700);
      return;
    }
    recover(zh?"设备已在线，正在等待桌面服务就绪。":"The device is online. Waiting for the desktop service.");
  } catch {
    recover(zh?"请检查网络连接，或等待设备重新上线。":"Can’t reach the device. Check your network connection.");
  } finally { busy=false; }
}

button.onclick = () => {lastLaunch=0;void connect();};
window.addEventListener("online",connect);
void connect();
