import { enableCardOrder } from "./card-order.js";

(() => {
  "use strict";
  const platform = navigator.userAgentData?.platform || navigator.platform || "";
  const mobile = /\b(Android|iPhone|iPad|iPod)\b/i.test(`${platform} ${navigator.userAgent}`)
    || (/\bMac/i.test(platform) && navigator.maxTouchPoints > 1);
  const zh = navigator.language.toLowerCase().startsWith("zh");
  const copy = zh ? {
    orderHint: "拖动或使用方向键调整设备顺序", orderFailed: "未能保存设备顺序，请重试。",
    title: "懒猫远程", subtitle: "懒猫微服网络保障您的隐私和数据安全。", devices: "在线设备", empty: "暂无在线设备",
    help: "在电脑上登录懒猫微服客户端，即可在这里管理。", loading: "正在获取设备…", connect: "连接桌面", consent: "需本机授权",
    failed: "操作未完成，请刷新设备状态后重试。", login_required: "登录已失效，请重新登录后刷新。", unavailable: "部分桌面来源暂不可用，其他设备仍可使用。",
    device_unavailable: "暂时无法确认设备可用，请刷新设备列表后重试。",
    device_authorization_failed: "微服暂时无法获取设备控制授权，请稍后重试。",
    control_unavailable: "此设备客户端网络状态异常",
    control_rejected: "设备控制通道未接受这次操作，请刷新设备状态后重试。",
    invalid_control_response: "无法确认设备返回的操作结果，请先刷新设备状态。",
    invalid_control_origin: "当前页面无法发起设备操作，请重新打开懒猫远程管理页。",
    control_timeout: "等待操作结果超时，请刷新设备状态，确认操作是否已开始。",
    desktop_control_busy: "设备正在处理远程桌面启停，请稍后重试。",
    desktop_preference_save_failed: "微服未能保存这次启停设置，请重试。",
    count: n => `${n} 台设备`, menu: "设备菜单", start: "开启远程桌面", stop: "关闭远程桌面", uninstall: "卸载远程桌面", removing: "正在卸载远程桌面", working: "处理中…", currentDevice: "当前设备",
    powerEnable: "申请禁用休眠", powerRestore: "关闭防止休眠", powerPending: "请在被控设备上确认系统授权", power_unknown: "暂时无法读取休眠状态",
    power_update_required: "更新远程桌面后可管理休眠", power_busy: "设备正在处理其他请求，请稍后重试。", power_not_applied: "休眠设置未完成，请检查被控设备上的系统授权或电源策略。",
    screen: "屏幕录制", input: "键盘与鼠标", granted: "已授权", denied: "未授权", needs_user_action: "待确认", unknown: "待检查",
    updating: "正在更新", disabled: "已关闭", running: "运行中", starting: "启动中", locked: "已锁屏", temporarily_unavailable: "暂不可连接", permission_required: "待授权", error: "启动失败", offline: "离线",
    permissions: "请求设备权限", requesting: "等待设备确认", lockSetup: "启用锁屏访问", instanceManagedFallback: "版本和状态由 LightOS 管理", footnote: "开启后允许连接。进入桌面时启动服务，最后一个连接断开后停止服务。",
    enterDesktop: "点击进入桌面", enterLocked: "点击进入锁屏界面",
    lockHelperUnavailable: "已授权，但 Windows 锁屏服务暂时不可用。请稍后重试，或在这台电脑上解锁。",
    lockUpdate: "更新锁屏服务", lockRepair: "修复锁屏服务",
    lockRepairHelp: "锁屏访问已授权，但服务未运行。请在解锁后的被控电脑上确认修复。",
    lockStarting: "锁屏服务正在启动，原有授权仍然有效。",
    lockDisabled: "Windows 已停用锁屏服务。请由这台电脑的管理员检查服务设置。",
    lockStatusUnknown: "暂时无法检查 Windows 锁屏服务，不会重新申请授权。",
    lockUpdateHelp: "更新会保留原有授权。请在对应的 Windows 登录桌面确认更新。",
    lockUpdateLocked: "锁屏服务有可用更新。请在 Windows 电脑解锁后，从这里发起更新。",
    lockAccessHelp: "如需锁屏访问，请在对应的 Windows 登录桌面确认安装锁屏服务。",
    lockSending: "正在发送…", lockSendingHelp: "正在向 Windows 发送锁屏服务请求…",
    lockDelivered: "Windows 已收到请求。",
    lockAccessPending: "请在对应的 Windows 登录桌面确认“锁屏访问”弹窗。如需管理员授权，请在该电脑上操作，控制端无法代为确认。",
    lockAccessDeferred: "未能确认请求已送达 Windows。请检查懒猫客户端是否在线后重试。",
    lockNoResult: "未收到锁屏服务的处理结果。请查看 Windows 登录桌面的提示，必要时重试。",
    lockRequestResults: {
      console_required: "请使用对应的 Windows 账户登录并解锁桌面，在该桌面启动懒猫客户端后重试。",
      session_changed: "Windows 登录会话已切换。请回到原账户的桌面后重试。",
      prompt_failed: "Windows 未能显示确认窗口。请在该电脑上检查登录状态后重试。",
      dispatch_failed: "锁屏服务请求未能送达。请检查 Windows 上的懒猫客户端和网络后重试。",
      timed_out: "等待 Windows 确认超时。请重试并在对应的登录桌面确认。",
      install_failed: "锁屏服务安装失败。请检查 Windows 管理员权限后重试。",
      service_not_ready: "安装程序已退出，锁屏服务尚未就绪。请稍后重试。",
      declined: "已在 Windows 上取消本次请求。可重新申请。",
      unlock_required: "请先解锁 Windows 登录桌面，再重试。",
      failed: "锁屏服务设置未完成。请检查 Windows 上的管理员确认后重试。",
      submitted: "已提交安装请求。请在 Windows 登录桌面检查安装进度。",
    },
    stopped: "桌面进程已退出，请重新进入桌面。", runtime: "懒猫远程", not_installed: "未安装", installedUnknown: "已安装（版本未知）", latest: "最新", install: "安装远程桌面", update: "更新远程桌面", instanceManaged: "由 LightOS 管理",
    client_update_required: "请先更新并重启这台设备上的懒猫 PC 客户端，再安装或更新远程桌面。",
    interruptNotice: "更新会中断当前远程桌面连接。确认后将自动关闭服务并更新，完成后恢复服务。", cancel: "取消", confirm: "确认", stopping: "关闭中",
    stop_pending: "关闭待确认", stopRetrying: "设备尚未确认关闭。设备在线时会自动重试。",
    preparing: "正在准备", downloading: "正在下载", verifying: "正在校验", installing: "正在安装", checking: "正在检查新版本", cleaning: "正在清理旧版本", failedInstall: "安装 / 更新失败，可重试", retryRemoval: "重试卸载", retryOperation: "重试",
    virtualAvailable: "可连接独立虚拟桌面；物理桌面仍需解锁或授权，不会自动切换。", physicalLocked: "物理桌面已锁定，请在被控电脑解锁后重新连接。",
    usable: "可用", details: "查看原因", permissionTitle: "桌面访问检查", diagnosticDetails: "诊断详情", recheck: "刷新状态", rechecking: "正在检查…", checkRequested: "设备状态会根据后台检查结果自动更新。", close: "关闭",
    connectionHelp: "首次使用请先申请权限。", enableConnectionHelp: "可先申请权限，再开启远程桌面。", currentConnectionHelp: "可在此申请权限，授权后从另一台设备连接。",
    authorizeAt: name => `请在「${name}」电脑的系统窗口中允许屏幕与输入访问。当前页面会显示申请结果。`, authorizationSuccess: "已授权。现在可以连接桌面。", authorizationPending: "正在等待被控电脑确认…", authorizationIncomplete: "授权尚未完成。请处理被控电脑上的系统提示，或重新申请。", authorizationNotSaved: "系统没有保存这次授权，连接桌面时仍需确认。", retryAuthorization: "重新申请", authorizationUpdate: "请先更新这台设备的远程桌面，再使用独立授权入口。", authorizationNotStarted: "申请尚未启动，请稍后重试。",
    permissionHelp: { session_unavailable: "无法定位当前登录的图形桌面。请在这台电脑登录桌面，并从该桌面启动客户端后重新检查。", portal_unavailable: "系统没有可用的桌面共享组件。请检查 xdg-desktop-portal 及与当前桌面匹配的后端是否已安装并可运行。", portal_session_mismatch: "暂时无法连接这台电脑的桌面，会自动重新检查。若持续失败，可点击“重新检查”或提供诊断详情。", portal_input_unavailable: "当前桌面共享组件不支持键盘与鼠标控制，需要支持远程控制的桌面后端。", portal_capture_unavailable: "当前桌面共享组件不支持显示器采集，请检查或更新对应的桌面后端。", portal_cursor_unavailable: "当前桌面共享组件缺少所需的光标支持，请检查或更新对应的桌面后端。", portal_timeout: "桌面共享服务没有及时响应。请重新检查，并确认当前图形会话的桌面共享服务正常运行。", capture_unavailable: "当前图形会话没有可用的屏幕与输入接口。请查看诊断详情，检查会话配置和桌面共享组件。" },
  } : {
    orderHint: "Drag or use the arrow keys to reorder devices", orderFailed: "Could not save the device order. Please try again.",
    title: "Lazycat Remote", subtitle: "The Lazycat network protects your privacy and data security.", devices: "Online devices", empty: "No online devices",
    help: "Sign in to the Lazycat client on your computer to manage it here.", loading: "Loading devices…", connect: "Connect", consent: "Local consent required",
    failed: "The operation could not be completed. Refresh the device status and try again.", login_required: "Your session expired. Sign in again.", unavailable: "Some desktop sources are unavailable. Other devices remain available.",
    device_unavailable: "Device availability could not be confirmed. Refresh the device list and try again.",
    device_authorization_failed: "The microserver could not get permission to control this device. Try again shortly.",
    control_unavailable: "This device's client is experiencing network issues.",
    control_rejected: "The device control channel did not accept the request. Refresh the device status and try again.",
    invalid_control_response: "The device's response could not be confirmed. Refresh the device status first.",
    invalid_control_origin: "This page cannot send device commands. Reopen the Lazycat Remote management page.",
    control_timeout: "The operation timed out. Refresh the device status to check whether it started.",
    desktop_control_busy: "This device is applying a remote desktop command. Try again shortly.",
    desktop_preference_save_failed: "The microserver could not save this remote desktop setting. Try again.",
    count: n => `${n} devices`, menu: "Device actions", start: "Enable remote desktop", stop: "Disable remote desktop", uninstall: "Uninstall remote desktop", removing: "Uninstalling remote desktop", working: "Working…", currentDevice: "Current device",
    powerEnable: "Request sleep prevention", powerRestore: "Turn off sleep prevention", powerPending: "Confirm the system prompt on the device", power_unknown: "Sleep settings unavailable",
    power_update_required: "Update remote desktop to manage sleep", power_busy: "Another request is in progress on this device. Try again shortly.", power_not_applied: "The sleep setting was not applied. Check approval and power policy on the device.",
    screen: "Screen", input: "Input", granted: "Granted", denied: "Not granted", needs_user_action: "Needs approval", unknown: "Not checked",
    updating: "Updating", disabled: "Disabled", running: "Running", starting: "Starting", locked: "Locked", temporarily_unavailable: "Temporarily unavailable", permission_required: "Needs permission", error: "Failed", offline: "Offline",
    permissions: "Request access", requesting: "Waiting for approval", lockSetup: "Enable lock screen access", instanceManagedFallback: "Version and status managed by LightOS", footnote: "Enable a device to allow connections. Opening its desktop starts the service. The service stops after the last connection closes.",
    enterDesktop: "Open desktop", enterLocked: "Open lock screen",
    lockHelperUnavailable: "Access is approved, but the Windows lock screen is unavailable. Retry shortly or unlock the PC locally.",
    lockUpdate: "Update lock screen service", lockRepair: "Repair lock screen service",
    lockRepairHelp: "Lock screen access is approved, but the service isn't running. Confirm the repair on the unlocked PC.",
    lockStarting: "The lock screen service is starting. Existing approval is still valid.",
    lockDisabled: "Windows has disabled the lock screen service. Ask the administrator of this PC to check the service settings.",
    lockStatusUnknown: "Cannot check the Windows lock screen service right now. No new approval will be requested.",
    lockUpdateHelp: "Confirm the update on the signed-in Windows desktop. Existing access will be preserved.",
    lockUpdateLocked: "A lock screen service update is available. Unlock the Windows computer before requesting the update here.",
    lockAccessHelp: "To enable access while locked, confirm installation on the signed-in Windows desktop.",
    lockSending: "Sending…", lockSendingHelp: "Sending the lock screen service request to Windows…",
    lockDelivered: "Windows received the request. ",
    lockAccessPending: "Confirm the prompt on the signed-in Windows desktop. Handle any administrator prompt locally on that PC.",
    lockAccessDeferred: "Delivery to Windows could not be confirmed. Check that the Lazycat client is online and retry.",
    lockNoResult: "No result received. Check the signed-in Windows desktop for a prompt before retrying.",
    lockRequestResults: {
      console_required: "Sign in with the correct Windows account, unlock its desktop and start the Lazycat client there before retrying.",
      session_changed: "The Windows session changed. Return to the original account’s desktop and retry.",
      prompt_failed: "Windows could not show the prompt. Check the signed-in desktop and retry.",
      dispatch_failed: "The request could not reach Windows. Check the Lazycat client and network on the PC and retry.",
      timed_out: "Windows confirmation timed out. Retry and confirm on the signed-in Windows desktop.",
      install_failed: "Installation failed. Check administrator permissions on the PC and retry.",
      service_not_ready: "The installer exited, but the lock screen service is not ready. Try again shortly.",
      declined: "The request was cancelled on Windows. You can try again.",
      unlock_required: "Unlock the Windows desktop and retry.",
      failed: "Setup did not finish. Check the administrator prompt on Windows and retry.",
      submitted: "Installation was requested. Check progress on the signed-in Windows desktop.",
    },
    stopped: "The desktop process exited. Open the desktop again.", runtime: "Lazycat Remote", not_installed: "Not installed", installedUnknown: "Installed (version unknown)", latest: "Latest", install: "Install remote desktop", update: "Update remote desktop", instanceManaged: "Managed by LightOS",
    client_update_required: "Update and restart the Lazycat PC client on this device before installing or updating remote desktop.",
    interruptNotice: "Updating will disconnect the current remote desktop session. Confirm to stop the service and update it. The service will resume when the update finishes.", cancel: "Cancel", confirm: "Confirm", stopping: "Stopping",
    stop_pending: "Disable pending", stopRetrying: "The device has not confirmed shutdown. It will retry automatically while the device is online.",
    preparing: "Preparing", downloading: "Downloading", verifying: "Verifying", installing: "Installing", checking: "Checking the new version", cleaning: "Removing the old version", failedInstall: "Installation / update failed; retry is available", retryRemoval: "Retry uninstall", retryOperation: "Retry",
    virtualAvailable: "A separate virtual desktop is available. Physical access still requires unlocking or consent; switching is never automatic.", physicalLocked: "The physical desktop is locked. Unlock the controlled computer before reconnecting.",
    usable: "Available", details: "View details", permissionTitle: "Desktop access check", diagnosticDetails: "Diagnostic details", recheck: "Refresh status", rechecking: "Checking…", checkRequested: "Device status updates automatically from background checks.", close: "Close",
    connectionHelp: "Request permissions before first use.", enableConnectionHelp: "You can approve permissions before enabling the desktop.", currentConnectionHelp: "Approve permissions here, then connect from another device.",
    authorizeAt: name => `Allow screen and input access in the system dialog on “${name}”. The result will appear here.`, authorizationSuccess: "Permissions approved. You can now connect to the desktop.", authorizationPending: "Waiting for approval on the controlled computer…", authorizationIncomplete: "Approval is not complete. Respond to the system dialog on the controlled computer or request again.", authorizationNotSaved: "The system did not retain this approval. Confirmation is still needed when connecting.", retryAuthorization: "Request again", authorizationUpdate: "Update this device's desktop runtime before requesting permissions here.", authorizationNotStarted: "The request has not started. Try again shortly.",
    permissionHelp: { session_unavailable: "The logged-in graphical desktop could not be located. Sign in to that desktop, launch the client there and check again.", portal_unavailable: "Desktop sharing services are unavailable. Check that xdg-desktop-portal and the backend for this desktop are installed and running.", portal_session_mismatch: "The system desktop service is temporarily unavailable. Checks retry automatically; you can also select Check again.", portal_input_unavailable: "The sharing service does not support keyboard and mouse control. A remote-control-capable desktop backend is required.", portal_capture_unavailable: "The sharing service does not support monitor capture. Check or update the desktop backend.", portal_cursor_unavailable: "The sharing service lacks the required cursor support. Check or update the desktop backend.", portal_timeout: "The sharing service did not respond in time. Check again and verify that the service is running in the selected graphical session.", capture_unavailable: "No usable screen and input interface was found. Review the diagnostic details and check the graphical session and desktop sharing services." },
  };
  const controlFailures = new Set([
    "update_confirmation_required", "client_update_required", "device_unavailable",
    "device_authorization_failed", "control_unavailable", "control_rejected",
    "invalid_control_response", "invalid_control_origin", "desktop_control_busy", "desktop_preference_save_failed", "power_busy",
  ]);
  document.documentElement.lang = zh ? "zh-CN" : "en";
  document.title = copy.title;
  document.querySelectorAll("[data-text]").forEach(node => { node.textContent = copy[node.dataset.text]; });
  const grid = document.getElementById("desktops"), status = document.getElementById("status"), warning = document.getElementById("warning"), empty = document.getElementById("empty");
  const cards = new Map(), pendingActions = new Map(), pendingPermissions = new Set();
  let openMenu = null;
  function closeMenu(restoreFocus = false) {
    if (!openMenu) return;
    const { menu, trigger, read, timer } = openMenu;
    read?.abort();
    clearTimeout(timer);
    menu.hidden = true;
    trigger.setAttribute("aria-expanded", "false");
    if (restoreFocus) trigger.focus();
    openMenu = null;
  }
  function renderPower(scope) {
    const { card, power } = scope;
    power.disabled = !card.target.power_supported || card.parts.toggle.disabled || Boolean(scope.read) || Boolean(card.powerChanging) || typeof scope.enabled !== "boolean";
    // Previous readings are display hints only. A fresh result enables the action.
    const enabled = scope.enabled ?? card.lastPowerEnabled;
    power.textContent = !card.target.power_supported ? copy.power_update_required : card.powerChanging ? copy.powerPending
      : enabled ? copy.powerRestore : copy.powerEnable;
    power.title = scope.readFailed ? copy.power_unknown : "";
  }
  async function requestPower(id, action, signal) {
    const response = await fetch(`/api/hosts/${encodeURIComponent(id)}/power-${action}`, {
      method: "POST", credentials: "same-origin", headers: { "Content-Type": "application/json" }, body: "{}", signal,
    });
    if (response.redirected || response.status === 401) throw Error("login_required");
    const body = await response.json();
    if (!response.ok || typeof body.enabled !== "boolean") throw Error(body.error || "power_unknown");
    return body.enabled;
  }
  async function readPower(scope) {
    if (openMenu !== scope || document.hidden || scope.read || scope.card.powerChanging) {
      if (openMenu === scope) renderPower(scope);
      return;
    }
    clearTimeout(scope.timer);
    let nextCheck = 10000;
    if (scope.card.target.power_supported && !scope.card.parts.toggle.disabled) {
      const controller = new AbortController();
      scope.read = controller;
      renderPower(scope);
      try {
        const enabled = await requestPower(scope.card.target.id, "read", controller.signal);
        if (!controller.signal.aborted) {
          scope.enabled = enabled;
          scope.card.lastPowerEnabled = enabled;
          scope.readFailed = false;
        }
      } catch (error) {
        if (!controller.signal.aborted) {
          scope.enabled = undefined;
          scope.readFailed = true;
        }
        if (error.message === "power_busy") nextCheck = 3000;
      } finally {
        if (scope.read === controller) scope.read = null;
      }
    } else { scope.enabled = undefined; }
    if (openMenu !== scope || document.hidden || scope.card.powerChanging) return;
    renderPower(scope);
    scope.timer = setTimeout(() => void readPower(scope), nextCheck);
  }
  async function changePower(card) {
    const scope = openMenu;
    if (scope?.card !== card || scope.power.disabled) return;
    scope.read?.abort();
    clearTimeout(scope.timer);
    const action = scope.enabled ? "restore" : "enable";
    scope.enabled = undefined;
    card.powerChanging = true;
    card.actionError = "";
    updateCard(card, card.target);
    let confirmed;
    try {
      confirmed = await requestPower(card.target.id, action, AbortSignal.timeout(115000));
    } catch (error) {
      card.actionError = copy[error.message] || copy.power_not_applied;
    } finally {
      card.powerChanging = false;
      if (typeof confirmed === "boolean") card.lastPowerEnabled = confirmed;
      if (card.isConnected) updateCard(card, card.target);
      const current = openMenu;
      if (current?.card === card && !document.hidden) {
        if (typeof confirmed === "boolean") {
          current.enabled = confirmed;
          renderPower(current);
          current.timer = setTimeout(() => void readPower(current), 10000);
        } else { void readPower(current); }
      }
    }
  }
  document.addEventListener("click", event => {
    if (openMenu && !openMenu.actions.contains(event.target)) closeMenu();
  });
  document.addEventListener("keydown", event => {
    if (event.key === "Escape") closeMenu(true);
  });
  document.addEventListener("focusin", event => {
    if (openMenu && !openMenu.actions.contains(event.target)) closeMenu();
  });
  const permissionDialog = document.getElementById("permission-dialog");
  let permissionDevice = null;
  let permissionMode = "diagnostics", authorizationSubmission = null, authorizationNotice = "";
  const linuxDevice = item => item.kind === "device" && item.platform === "linux";
  const macDevice = item => item?.kind === "device" && ["darwin", "macos"].includes(item.platform);
  function macPermissionsHelp(item) {
    const permissions = item.permissions || {};
    const settings = permissions.settings || [], missing = [];
    if (permissions.screen !== "granted") {
      missing.push(zh ? "录屏与系统录音（或屏幕录制）" : "Screen & System Audio Recording (or Screen Recording)");
    }
    if (permissions.input !== "granted") {
      if (settings.includes("system_app_protection_override")) {
        missing.push(zh ? "系统与 App 保护覆盖" : "System & App Protection Override");
      } else if (settings.includes("device_control_data_access")) {
        missing.push(zh ? "设备控制和数据访问" : "Device Control and Data Access");
      } else if (settings.includes("accessibility")) {
        missing.push(zh ? "辅助功能（或无障碍）" : "Accessibility");
      } else {
        missing.push(zh ? "键鼠控制（辅助功能或设备控制和数据访问）" : "keyboard and mouse control (Accessibility or Device Control and Data Access)");
      }
    }
    const appName = item.controller_protocol >= 2
      ? (zh ? "懒猫微服客户端（LCMD）" : "the Lazycat PC client (LCMD)")
      : copy.runtime;
    return zh
      ? `请在被控 Mac 上确认系统弹窗，为${appName}允许${missing.map(name => `「${name}」`).join("和")}。`
      : `Follow the prompts on the Mac to allow ${missing.join(" and ")} for ${appName} in Privacy & Security.`;
  }
  const connectionConsent = item => linuxDevice(item) && (item.permissions?.backend === "portal" || item.permissions?.request_mode === "on_connection" || item.requires_consent === true) && ![item.permissions?.screen, item.permissions?.input].every(value => value === "granted");
  function permissionHelp(item) {
    if (!linuxDevice(item) || !item.installed) return "";
    if (item.permissions?.virtual_available === true) return copy.virtualAvailable;
    if (item.permissions?.reason_code === "session_locked") return copy.physicalLocked;
    if (connectionConsent(item)) return item.current_device ? copy.currentConnectionHelp : item.access_enabled ? copy.connectionHelp : copy.enableConnectionHelp;
    if (item.permissions?.can_start === false) return copy.permissionHelp[item.permissions.reason_code] || copy.permissionHelp.capture_unavailable;
    return "";
  }
  // A visible, user-initiated authorization is the only place allowed to
  // advance to another macOS prompt. Background device polls stay read-only.
  let macAuthorization;
  function canAskMac(item) {
    const p = item.permissions;
    return macDevice(item) && item.managed && item.online && item.installed &&
      p?.request_mode === "system" && p.reason_code !== "session_locked" &&
      (p.screen !== "granted" || p.input !== "granted");
  }
  function advanceMacAuthorization(item) {
    const intent = macAuthorization;
    if (!intent || item.id !== intent.id || document.hidden || !permissionDialog.open) return;
    if (Date.now() > intent.until || !item.online || !item.installed || item.runtime_version !== intent.version) {
      macAuthorization = undefined;
      return;
    }
    const p = item.permissions;
    if (p?.screen !== "granted") return;
    if (p.input !== "granted") {
      if (intent.waitScreen && canAskMac(item) && !authorizationSubmission && !p.requesting) {
        intent.waitScreen = false;
        void requestPermissions(item.id);
      }
      return;
    }
    if (intent.connect && item.access_enabled && item.can_launch && !item.current_device) {
      macAuthorization = undefined;
      permissionDialog.close();
      location.assign("/open.html?id=" + encodeURIComponent(item.id));
    }
  }
  function updatePermissionDialog(item) {
    if (!permissionDialog.open || item.id !== permissionDevice) return;
    if (permissionMode === "authorization") {
      advanceMacAuthorization(item);
      const p = item.permissions || {}, granted = p.screen === "granted" && p.input === "granted";
      document.getElementById("permission-title").textContent = copy.permissions;
      document.getElementById("permission-summary").textContent = granted ? copy.authorizationSuccess
        : macDevice(item) ? macPermissionsHelp(item) : copy.authorizeAt(item.name);
      document.getElementById("permission-feedback").textContent = granted ? "" : authorizationNotice || (p.requesting || authorizationSubmission?.id === item.id ? copy.authorizationPending : p.reason_code === "authorization_not_saved" ? copy.authorizationNotSaved : copy.authorizationIncomplete);
      const failed = p.reason_code === "authorization_failed" || p.reason_code === "authorization_not_saved" || p.can_start === false;
      document.getElementById("permission-diagnostic").textContent = failed ? p.reason || "" : "";
      document.getElementById("permission-details").hidden = !failed || !p.reason;
      const check = document.getElementById("permission-recheck");
      check.hidden = granted;check.textContent = copy.retryAuthorization;
      check.disabled = !item.online || p.requesting === true || authorizationSubmission?.id === item.id;
      return;
    }
    document.getElementById("permission-title").textContent = copy.permissionTitle;
    document.getElementById("permission-summary").textContent = permissionHelp(item) || copy.usable;
    document.getElementById("permission-diagnostic").textContent = item.permissions?.reason || "";
    document.getElementById("permission-details").hidden = !item.permissions?.reason;
    const check = document.getElementById("permission-recheck");
    check.hidden = false;
    check.disabled = !item.online || item.permissions?.requesting === true || pendingActions.has(item.id);
    check.textContent = item.permissions?.requesting ? copy.rechecking : copy.recheck;
  }
  function showPermissionDetails(item, authorize = false, connect = false) {
    if (permissionDialog.open) return;
    if (authorize && canAskMac(item)) {
      macAuthorization = { id: item.id, version: item.runtime_version, connect,
        waitScreen: item.permissions.screen !== "granted", until: Date.now() + 120000 };
    }
    permissionDevice = item.id;
    permissionMode = authorize ? "authorization" : "diagnostics";authorizationNotice = "";
    document.getElementById("permission-feedback").textContent = "";
    permissionDialog.showModal();
    updatePermissionDialog(item);
    if (authorize) void requestPermissions(item.id);
  }
  async function requestPermissions(id) {
    const item = cards.get(id)?.target;
    if (!item || authorizationSubmission?.id === id) return;
    if (item.permissions?.request_mode !== "system") { authorizationNotice = copy.authorizationUpdate;updatePermissionDialog(item);return; }
    const submission = { id };authorizationSubmission = submission;authorizationNotice = "";updatePermissionDialog(item);
    try {
      // The existing controller may already be running a read-only probe.
      // Retry only when its reply explicitly says a request has not started.
      for (let attempt = 0; attempt < 10 && permissionDevice === id && authorizationSubmission === submission; attempt++) {
        const reply = await act(id, "permissions");
        if (permissionDevice !== id || authorizationSubmission !== submission) break;
        if (!reply) { authorizationNotice = copy.failed;break; }
        const p = reply.state?.permissions;
        // The macOS controller acknowledges the request immediately, while
        // the runtime handles consent and the read-only polling reports it.
        if (macDevice(item) || !p || p.requesting || p.screen === "granted" && p.input === "granted") break;
        if (attempt === 9) authorizationNotice = copy.authorizationNotStarted;
        else await new Promise(resolve => setTimeout(resolve, 400));
      }
    } finally {
      if (authorizationSubmission === submission) authorizationSubmission = null;
      const current = cards.get(id)?.target;if (current) updatePermissionDialog(current);
    }
  }
  permissionDialog.addEventListener("close", () => { permissionDevice = null; macAuthorization = undefined; });
  document.getElementById("permission-recheck").addEventListener("click", () => {
    if (!permissionDevice) return;
    if (permissionMode === "authorization") { void requestPermissions(permissionDevice);return; }
    document.getElementById("permission-feedback").textContent = copy.checkRequested;
    void load(true);
  });
  let busy = false, pending, reloadRequested = false, refreshedAt = 0, controlRevision = 0;
  const platformNames = { apple: "macOS", windows: "Windows", linux: "Linux", omarchy: "Omarchy", debian: "Debian", arch: "Arch Linux", ubuntu: "Ubuntu" };
  function platformIcon(item) {
    const platform = String(item.platform || "").trim().toLowerCase();
    if (["darwin", "macos", "mac", "osx"].includes(platform)) return "apple";
    if (["win32", "windows", "win64"].includes(platform)) return "windows";
    const identity = [platform, item.distro, item.os_release?.id, item.os?.id].filter(value => typeof value === "string").join(" ").toLowerCase();
    if (/\bomarchy\b/.test(identity)) return "omarchy";
    if (/\bubuntu\b/.test(identity)) return "ubuntu";
    if (/\bdebian\b/.test(identity)) return "debian";
    if (/\barch(?:\s*linux)?\b/.test(identity)) return "arch";
    return "linux";
  }
  function element(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text) node.textContent = text;
    return node;
  }
  function confirmUpdate() {
    const dialog = document.getElementById("update-confirmation");
    if (dialog.open) return Promise.resolve(false);
    dialog.returnValue = "cancel";
    return new Promise(resolve => {
      dialog.addEventListener("close", () => resolve(dialog.returnValue === "confirm"), { once: true });
      dialog.showModal();
    });
  }
  function updateCover({ cover, image }, item, icon) {
    const wallpaper = icon === "apple" ? "macos" : icon === "windows" ? "windows" : "linux";
    if (cover.dataset.wallpaper !== wallpaper) cover.dataset.wallpaper = wallpaper;

    let source = "";
    if (item.preview) {
      try {
        const url = new URL(item.preview, location.href);
        if (url.origin === location.origin && url.pathname === "/api/previews/" + item.id) source = url.href;
      } catch { /* An invalid preview falls back to the local wallpaper. */ }
    }
    // Reuse the existing visible-page refresh loop for failed downloads only.
    if ((image.getAttribute("src") || "") === source &&
        (!cover.retryAfter || Date.now() < cover.retryAfter)) return;
    cover.retryAfter = 0;
    cover.classList.remove("has-preview");
    if (source) image.src = source;
    else image.removeAttribute("src");
  }
  function createCard(item) {
    const card = element("article", "device-card"), cover = element("div", "cover"), image = element("img", "cover-image");
    image.alt = ""; image.loading = "lazy";
    image.addEventListener("load", () => {
      if (image.naturalWidth && image.currentSrc === image.src) cover.classList.add("has-preview");
    });
    image.addEventListener("error", () => {
      cover.classList.remove("has-preview");
      if (image.hasAttribute("src")) cover.retryAfter = Date.now() + 15000;
    });

    const connect = element("a", "preview-link"), connectLabel = element("span", "preview-action");
    connect.hidden = true;
    if (!mobile) { connect.target = "_blank"; connect.rel = "noopener noreferrer"; }
    connect.append(connectLabel);
    const notices = element("div", "preview-notices"), badge = element("span", "badge"), error = element("p", "device-error");
    badge.setAttribute("role", "status");
    error.id = `device-error-${item.id}`; error.hidden = true; error.tabIndex = 0; error.setAttribute("role", "status");
    notices.append(badge, error);
    const operation = element("div", "deployment"), operationLabel = element("span", "deployment-label"), operationValue = element("span", "deployment-value"), operationHeading = element("div", "deployment-heading"), progress = element("progress", "deployment-progress");
    operation.hidden = true; progress.max = 100; operationHeading.append(operationLabel, operationValue); operation.append(operationHeading, progress);
    cover.append(image, connect, notices, operation);

    const body = element("div", "card-body"), heading = element("div", "device-heading"), identity = element("div", "device-identity"), icon = element("img", "platform-icon"), name = element("h2", "device-name"), actions = element("div", "device-actions");
    const trigger = element("button", "menu-trigger"), menu = element("div", "device-menu");
    const toggle = element("button"), power = element("button"), uninstall = element("button");
    menu.hidden = true;
    menu.id = `device-menu-${item.id}`;
    trigger.type = power.type = uninstall.type = "button";
    trigger.textContent = "⋯";
    trigger.setAttribute("aria-expanded", "false");
    trigger.setAttribute("aria-controls", menu.id);
    uninstall.textContent = copy.uninstall;
    menu.append(toggle, power, uninstall);
    actions.append(trigger, menu);
    identity.setAttribute("role", "group");
    identity.setAttribute("aria-describedby", "order-hint");
    identity.setAttribute("aria-keyshortcuts", "ArrowLeft ArrowRight ArrowUp ArrowDown");
    icon.draggable = false;
    icon.alt = ""; identity.append(icon, name);
    const request = element("button", "text-action request-permissions");
    const versionRow = element("div", "version-row"), version = element("p", "runtime-version"), install = element("button", "text-action install-runtime");
    toggle.type = request.type = install.type = "button";
    heading.append(identity, actions); versionRow.append(version, install, request);
    body.append(heading, versionRow); card.append(cover, body);
    card.parts = { identity, version, install, operation, operationLabel, operationValue, progress, cover, image, name, icon, badge, connect, connectLabel, actions, trigger, toggle, uninstall, request, error };
    install.addEventListener("click", async () => {
      const { id, installed, enabled } = card.target;
      if (card.target.removing && card.target.deployment?.stage === "failed") {
        void act(id, "uninstall");
        return;
      }
      if (installed && enabled && !(await confirmUpdate())) return;
      void act(id, installed ? enabled ? "update-confirmed" : "update" : "install");
    });
    trigger.addEventListener("click", () => {
      const opening = menu.hidden;
      closeMenu();
      if (opening) {
        openMenu = { actions, menu, trigger, card, power };
        menu.hidden = false;
        trigger.setAttribute("aria-expanded", "true");
        toggle.focus();
        void readPower(openMenu);
      }
    });
    toggle.addEventListener("click", async () => {
      closeMenu(true);
      const action = toggleAction(card.target);
      const result = await act(card.target.id, action);
      if (action === "start" && result?.access_enabled && canAskMac(card.target)) {
        showPermissionDetails(card.target, true);
      }
    });
    connect.addEventListener("click", event => {
      if (canAskMac(card.target)) {
        event.preventDefault();
        showPermissionDetails(card.target, true, true);
      } else if (mobile && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey &&
                 /^[a-f0-9]{32}$/.test(card.target.id) && card.target.url === "/desktop/"+card.target.id+"/") {
        event.preventDefault();
        void enterMobileDesktop(card.target).catch(() => location.replace(connect.href));
      }
    });
    power.addEventListener("click", () => void changePower(card));
    uninstall.addEventListener("click", () => { closeMenu(true); void act(card.target.id, "uninstall"); });
    request.addEventListener("click", () => (linuxDevice(card.target) || canAskMac(card.target)) ? showPermissionDetails(card.target, card.target.permissions?.request_mode === "system" || connectionConsent(card.target)) : act(card.target.id, "permissions"));
    grid.append(card); return card;
  }
  const toggleAction = item => item.access_enabled ? "stop" : "start";
  // A successful POST may return the old permissions snapshot. Wait for
  // the worker's report, without reviving the last failure on a retry.
  function lockRequestStatus(card, item) {
    const permissions = item.permissions;
    const request = card.lockRequest;
    const code = permissions.lock_screen_request_result;
    const result = Object.hasOwn(copy.lockRequestResults, code) ? copy.lockRequestResults[code] : "";
    if (request?.sending) return { waiting: true, message: copy.lockSendingHelp };
    if (!permissions.requesting) {
      if (!request) return { message: result };
      if (result && (request.started || code !== request.previous)) {
        card.lockRequest = undefined;
        return { message: result };
      }
      if (request.error) return { message: request.error };
      if (Date.now() >= request.until || item.runtime_error === "permission_check_failed") {
        request.error = copy.lockNoResult;
        return { message: request.error };
      }
    } else if (request) {
      if (request.error) return { message: request.error };
      request.started = true;
    }
    return { waiting: true, message: (request?.delivered ? copy.lockDelivered : "") + copy.lockAccessPending };
  }
  function updateCard(card, item) {
    card.target = item;
    const p = card.parts, permissions = item.permissions || {}, deployment = item.deployment || { stage: "idle" };
    const active = !["idle", "completed", "failed"].includes(deployment.stage || "idle"), switching = active;
    const stopping = item.status === "stopping", stopPending = item.status === "stop_pending";
    let pending = pendingActions.get(item.id);
    if (pending && (Date.now() > pending.until || pending.action === "start" && item.access_enabled || pending.action === "stop" && !item.access_enabled)) {
      pendingActions.delete(item.id); pending = undefined;
    }
    const processing = Boolean(pending);
    const linux = linuxDevice(item), deferred = connectionConsent(item), unavailable = linux && item.installed && permissions.can_start === false;
    const physicalUnavailable = linux && permissions.reason_code === "session_locked";
    p.name.textContent = item.name; p.name.title = item.name;
    const icon = platformIcon(item);
    p.icon.dataset.platform = icon; p.icon.alt = platformNames[icon]; p.icon.title = platformNames[icon];
    const iconSource = `./platforms/${icon}.svg`;
    if (p.icon.getAttribute("src") !== iconSource) p.icon.src = iconSource;
    updateCover(p, item, icon);
    const mac = macDevice(item);
    const permissionApproved = permissions.screen === "granted" && permissions.input === "granted";
    const windowsWithoutHelper = icon === "windows" && item.installed && permissions.lock_screen_authorized === false;
    const lockAuthorizationMissing = windowsWithoutHelper && permissions.lock_screen_setup_required !== false;
    const lockUpdate = icon === "windows" && item.installed && permissions.lock_screen_authorized === true &&
      permissions.lock_screen_update_available === true;
    const lockRepair = icon === "windows" && item.installed && permissions.lock_screen_authorized === true && permissions.lock_screen_status === "stopped";
    const needsSetup = lockAuthorizationMissing || lockUpdate || lockRepair;
    const locked = needsSetup && (item.status === "locked" || ["session_locked", "lock_screen_ready"].includes(permissions.reason_code));
    const consoleRequired = needsSetup && permissions.lock_screen_console_required === true;
    const lockHelperUnavailable = icon === "windows" && item.installed && permissions.lock_screen_authorized === true &&
      permissions.reason_code === "session_locked" && permissions.can_start === false;
    const waitForUnlock = lockHelperUnavailable ||
      windowsWithoutHelper && permissions.lock_screen_setup_required === false && permissions.reason_code === "session_locked";
    card.needsLockSetup = needsSetup;
    if (!needsSetup || locked || consoleRequired || item.update_available || active) card.lockRequest = undefined;
    const lockStatus = needsSetup ? lockRequestStatus(card, item) : {};
    const lockServiceState = icon === "windows" && item.installed ? permissions.lock_screen_status : undefined;
    const windowsPermissionMessage = locked ? (lockUpdate ? copy.lockUpdateLocked : lockRepair ? copy.lockRepairHelp : copy.lockRequestResults.unlock_required)
      : consoleRequired ? copy.lockRequestResults.console_required
      : lockServiceState === "starting" ? copy.lockStarting
      : lockServiceState === "disabled" ? copy.lockDisabled
      : lockServiceState === "unavailable" ? copy.lockStatusUnknown
      : waitForUnlock ? (lockHelperUnavailable ? copy.lockHelperUnavailable : copy.physicalLocked)
      : !needsSetup ? "" : lockStatus.message || (item.runtime_error === "permission_check_failed" ? copy.lockNoResult
        : lockUpdate ? copy.lockUpdateHelp : lockRepair ? copy.lockRepairHelp : copy.lockAccessHelp);
    const runtimeAction = item.kind === "device" && item.managed &&
      (!item.installed || item.update_available || active || deployment.stage === "failed");
    const canRequest = item.kind === "device" && item.managed && item.installed && !runtimeAction;
    const state = item.status || (item.ready ? "running" : "disabled");
    const canEnter = item.can_connect ?? (item.managed ? item.access_enabled && item.can_launch === true : item.ready === true);
    const requestOnConnect = canRequest && canAskMac(item) && item.access_enabled && !permissions.requesting;
    const canConnect = !item.current_device && item.online !== false && !lockHelperUnavailable && !active && !stopping && !stopPending && !processing &&
      (requestOnConnect || canEnter && (!mac || permissionApproved)) && !(deferred && permissions.requesting);
    let badge = state;
    if (pending?.action === "start") badge = "starting";
    else if (pending?.action === "stop") badge = "stopping";
    else if (active || processing) badge = item.removing || pending?.action === "uninstall" ? "removing" : item.installed ? "updating" : "installing";
    else if (item.kind === "device" && !item.installed) badge = "not_installed";
    else if (item.managed && !stopping && !stopPending) {
      if (!item.access_enabled) badge = "disabled";
      else if (permissions.reason_code === "session_locked") badge = "locked";
      else if (!["starting", "locked", "error", "permission_required"].includes(state)) {
        if (item.current_device) badge = "currentDevice";
        else if (canConnect) badge = "running";
        else if (permissions.requesting || mac && !permissionApproved) badge = "permission_required";
        else badge = "temporarily_unavailable";
      }
    }
    const badgeText = copy[badge] || copy.disabled;
    if (p.badge.textContent !== badgeText) p.badge.textContent = badgeText;
    p.badge.dataset.state = badge;
    if (item.kind === "instance") {
      p.version.textContent = item.runtime_version ? `${copy.runtime} v${String(item.runtime_version).replace(/^v/, "")} · ${copy.instanceManaged}` : copy.instanceManagedFallback;
    } else {
      p.version.textContent = `${copy.runtime} · ${item.installed ? item.runtime_version || copy.installedUnknown : copy.not_installed}`;
      if ((!item.installed || item.update_available) && item.available_version) p.version.textContent += ` · ${copy.latest} ${item.available_version}`;
    }
    p.version.title = p.version.textContent;
    p.operation.hidden = !active;
    p.operationLabel.textContent = item.removing ? copy.removing : copy[deployment.stage] || copy.working;
    const value = Number.isFinite(deployment.progress) ? Math.max(0, Math.min(100, deployment.progress)) : 0;
    p.progress.value = value; p.progress.setAttribute("aria-label", p.operationLabel.textContent);
    p.operationValue.textContent = `${value}%`;
    if (deployment.stage === "downloading" && deployment.total > 0) p.operationValue.textContent += ` · ${(deployment.received / 1048576).toFixed(1)} / ${(deployment.total / 1048576).toFixed(1)} MiB`;
    p.install.hidden = !runtimeAction;
    p.install.textContent = item.installed ? copy.update : copy.install;
    if (active) p.install.textContent = copy.working;
    else if (deployment.stage === "failed" && item.removing) p.install.textContent = copy.retryRemoval;
    else if (deployment.stage === "failed" && item.installed) p.install.textContent = copy.retryOperation;
    p.install.disabled = item.online === false || !item.can_install || active || processing || stopping || stopPending;
    const clientUpdateRequired = item.kind === "device" && item.online && !p.install.hidden
      && !item.can_install && !(item.controller_protocol >= 2) && !active && !processing;
    p.install.title = clientUpdateRequired ? copy.client_update_required : item.available_version ? `${copy.latest} ${item.available_version}` : "";
    if (clientUpdateRequired) p.install.setAttribute("aria-describedby", p.error.id);
    else p.install.removeAttribute("aria-describedby");
    p.actions.hidden = !item.managed || !item.installed;
    p.trigger.ariaLabel = `${copy.menu}: ${item.name}`;
    if (p.actions.hidden && openMenu?.trigger === p.trigger) closeMenu();
    const toggleLabel = copy[toggleAction(item)];
    p.toggle.textContent = toggleLabel;
    p.toggle.disabled = item.online === false || processing || switching;
    if (openMenu?.card === card) renderPower(openMenu);
    p.toggle.ariaLabel = `${toggleLabel}: ${item.name}`;
    p.uninstall.disabled = p.toggle.disabled || stopping || stopPending || !item.can_install || !item.can_uninstall;
    const linuxRequest = linux && (permissions.request_mode === "system" || deferred);
    const linuxDetails = linux && !linuxRequest && (unavailable || physicalUnavailable);
    const waiting = !mac && (permissions.requesting || pendingPermissions.has(item.id) || lockStatus.waiting);
    p.request.hidden = !canRequest || waitForUnlock || locked || consoleRequired || (permissionApproved && !needsSetup)
      || (linux && !linuxRequest && !linuxDetails);
    p.request.textContent = card.lockRequest?.sending ? copy.lockSending : waiting ? copy.requesting : lockUpdate ? copy.lockUpdate
      : lockRepair ? copy.lockRepair : lockAuthorizationMissing && permissionApproved ? copy.lockSetup : linuxDetails ? copy.details : copy.permissions;
    p.request.disabled = item.online === false || waiting || processing || stopping || stopPending;
    p.request.title = linux ? permissionHelp(item) : windowsPermissionMessage;
    p.connect.hidden = !canConnect;
    if (canConnect) {
      const enter = requestOnConnect ? (zh ? "授权并连接" : "Allow and connect") : state === "locked" && permissions.reason_code === "lock_screen_ready" ? copy.enterLocked : copy.enterDesktop;
      // A verified local viewer can launch a cold device from the session page.
      const direct = item.can_connect && (item.ready || item.manager_viewer) && /^[a-f0-9]{32}$/.test(item.id) && item.url === "/desktop/"+item.id+"/";
      p.connect.href = requestOnConnect ? "#permission-dialog" : item.can_launch && !direct ? `/open.html?id=${encodeURIComponent(item.id)}` : item.url;
      p.connectLabel.textContent = enter;
      p.connect.ariaLabel = `${enter}: ${item.name}`;
    } else {
      p.connect.removeAttribute("href");
    }
    const runtimeMessage = deployment.stage === "failed" ? deployment.error || copy.failedInstall
      : needsSetup && item.runtime_error === "permission_check_failed" ? ""
      : item.runtime_error === "desktop_process_stopped" ? copy.stopped : item.runtime_error || "";
    const macHint = mac && canRequest && !permissionApproved;
    if (macHint || needsSetup) p.request.setAttribute("aria-describedby", p.error.id);
    else p.request.removeAttribute("aria-describedby");
    const message = [...new Set([card.actionError || "", stopPending ? copy.stopRetrying : "", runtimeAction ? "" : windowsPermissionMessage,
      runtimeMessage, clientUpdateRequired ? copy.client_update_required : "", macHint ? macPermissionsHelp(item) : "",
      runtimeAction ? "" : unavailable ? permissions.reason || permissionHelp(item) : deferred ? permissionHelp(item) : ""].filter(Boolean))].join("\n");
    card.classList.toggle("lock-setup", needsSetup && !runtimeAction);
    if (p.error.textContent !== message) {
      p.error.textContent = message;
      if (needsSetup) p.error.scrollTop = 0;
    }
    p.error.hidden = !message;
    updatePermissionDialog(item);
  }
  const order = enableCardOrder(grid, copy, closeMenu, () => {
    // Ignore any list response that started before this write completed.
    controlRevision++;
    void load(true);
  });
  function render(targets) {
    const visible = targets.filter(item => item.online !== false);
    const ids = new Set(visible.map(item => item.id));
    if (permissionDevice && !ids.has(permissionDevice)) permissionDialog.close();
    for (const [id, card] of cards) if (!ids.has(id)) { if (openMenu?.trigger === card.parts.trigger) closeMenu(); card.remove(); cards.delete(id); pendingActions.delete(id); }
    for (const item of visible) {
      let card = cards.get(item.id);
      if (!card) { card = createCard(item); cards.set(item.id, card); }
      updateCard(card, item);
    }
    order.sync(visible.map(item => cards.get(item.id)));
    empty.hidden = visible.length > 0; status.textContent = copy.count(visible.length);
  }
  async function act(id, action) {
    const card = cards.get(id);
    const timeout = action === "uninstall" ? 28000 : 16000;
    const repeatable = action === "permissions" && macDevice(card?.target);
    if (action === "permissions") {
      if (!repeatable && pendingPermissions.has(id)) return;
      if (!repeatable) pendingPermissions.add(id);
    } else {
      if (pendingActions.has(id)) return;
      pendingActions.set(id, { action, until: Date.now() + timeout });
    }
    const lockRequest = action === "permissions" && card?.needsLockSetup
      ? { sending: true, previous: card.target.permissions.lock_screen_request_result } : null;
    if (lockRequest) card.lockRequest = lockRequest;
    if (card) { card.actionError = ""; updateCard(card, card.target); }
    try {
      const response = await fetch(`/api/hosts/${encodeURIComponent(id)}/${action}`, { method: "POST", credentials: "same-origin", headers: { "Content-Type": "application/json" }, body: "{}", signal: AbortSignal.timeout(timeout) });
      if (response.redirected || response.status === 401) throw Error("login_required");
      if (!response.ok) {
        const failure = await response.json().catch(() => null);
        if (controlFailures.has(failure?.error)) throw Error(failure.error);
        throw Error(response.status === 403 ? "login_required" : "failed");
      }
      warning.hidden = true;
      const reply = await response.json();
      if (lockRequest) {
        lockRequest.sending = false;
        lockRequest.delivered = reply?.permission_request_delivered === true;
        lockRequest.until = Date.now() + 8000;
        if (reply?.permission_request_deferred === true) lockRequest.error = copy.lockAccessDeferred;
      }
      if (["install", "update", "update-confirmed", "uninstall"].includes(action)) pendingActions.delete(id);
      const state = reply?.state;
      controlRevision += 1;
      // The toggle reply only acknowledges intent. Keep the transition visible
      // until the device list returns the new setting and connection eligibility together.
      if (card && state && typeof state.ready === "boolean" && typeof state.enabled === "boolean") {
        updateCard(card, { ...card.target, enabled: state.enabled, ready: state.ready,
          status: state.status, permissions: state.permissions || card.target.permissions,
          deployment: state.deployment || card.target.deployment, runtime_error: state.error });
      }
      await load(true);
      return reply;
    } catch (error) {
      if (action !== "permissions") pendingActions.delete(id);
      if (error.message === "update_confirmation_required") {
        await load();
        if (await confirmUpdate()) await act(id, "update-confirmed");
        return;
      }
      const message = error.name === "TimeoutError" ? copy.control_timeout : copy[error.message] || copy.failed;
      if (lockRequest) {
        lockRequest.sending = false;
        lockRequest.error = message;
      }
      if (!card?.isConnected || error.message === "login_required") { warning.textContent = message; warning.hidden = false; }
      else if (!lockRequest) card.actionError = message;
      if (action === "permissions" && permissionDevice === id) document.getElementById("permission-feedback").textContent = message;
      if (card) updateCard(card, card.target);
    } finally {
      if (action === "permissions" && !repeatable) {
        pendingPermissions.delete(id);
        if (card?.isConnected) updateCard(card, card.target);
      }
    }
  }
  let permissionRefresh;
  function refreshMacPermissions() {
    const scope = permissionRefresh;
    if (!scope || document.hidden || Date.now() < scope.nextCheck) return;
    for (const { target: item } of cards.values()) {
      if (!macDevice(item) || item.online === false || !item.managed || !item.installed || !item.permission_check ||
          !["idle", "completed", "failed"].includes(item.deployment?.stage || "idle") || scope.pending.has(item.id)) continue;
      scope.pending.add(item.id);
      scope.nextCheck = Date.now() + 2000;
      void fetch(`/api/hosts/${encodeURIComponent(item.id)}/permissions-check`, {
        method: "POST", credentials: "same-origin", headers: { "Content-Type": "application/json" }, body: "{}",
        signal: scope.controller.signal,
      }).then(async response => {
        if (!response.ok) return;
        const { state } = await response.json();
        const card = cards.get(item.id);
        if (permissionRefresh !== scope || !card || !state?.permissions ||
            state.version !== card.target.runtime_version || document.hidden) return;
        updateCard(card, { ...card.target, permissions: state.permissions });
      }).catch(() => {}).finally(() => scope.pending.delete(item.id));
    }
  }
  async function load(force = false) {
    if (entering || document.hidden) return;
    if (busy) { reloadRequested ||= force; return; }
    busy = true;
    refreshedAt = Date.now();
    const revision = controlRevision, scope = permissionRefresh;
    const initialControls = mobile && !cards.size ? loadControls() : null;
    if (mobile && !initialControls) void loadControls();
    if (!cards.size) status.textContent = copy.loading;
    const controller = new AbortController(); pending = controller;
    const timeout = setTimeout(() => controller.abort(), 20000);
    try {
      const response = await fetch("/api/targets", { credentials: "same-origin", cache: "no-store", signal: controller.signal });
      if (response.redirected || response.status === 401 || response.status === 403) throw Error("login_required");
      if (!response.ok) throw Error("failed");
      const data = await response.json();
      if (!Array.isArray(data.targets)) throw Error("failed");
      if (revision !== controlRevision) { reloadRequested = true; return; }
      viewerQuery = /^[a-f0-9]{64}$/.test(data.viewer_revision) ? "?v=" + data.viewer_revision : "";
      if (initialControls) await initialControls;
      const targets = data.targets.filter(item => {
        if (!item || typeof item.id !== "string" || typeof item.url !== "string" || typeof item.name !== "string") return false;
        try { const url = new URL(item.url, location.href); return url.protocol === "https:" && !url.username && !url.password || url.origin === location.origin && url.pathname.startsWith("/desktop/"); } catch { return false; }
      });
      if (scope !== permissionRefresh || document.hidden) return;
      if (!mobile && viewerQuery && targets.some(item => item.manager_viewer && item.can_connect)) prepareViewer();
      render(targets); warning.textContent = copy.unavailable; warning.hidden = !data.unavailable?.length;
      refreshMacPermissions();
    } catch (error) {
      if (scope !== permissionRefresh || document.hidden) return;
      status.textContent = ""; warning.textContent = copy[error.message] || copy.failed; warning.hidden = false;
      if (error.message === "login_required") render([]);
    } finally {
      clearTimeout(timeout); busy = false; pending = undefined;
      if (reloadRequested) { reloadRequested = false; void load(); }
    }
  }
  function refresh() {
    refreshMacPermissions();
    const transitioning = [...pendingActions.values()].some(p => p.action === "start" || p.action === "stop") || [...cards.values()].some(card => ["starting", "stopping"].includes(card.target.status));
    const active = [...cards.values()].some(card => !["idle", "completed", "failed"].includes(card.target.deployment?.stage || "idle"));
    const requesting = [...cards.values()].some(card => card.target.permissions?.requesting || card.lockRequest && !card.lockRequest.error);
    if (Date.now() - refreshedAt >= (transitioning ? 250 : active || requesting ? 1000 : 4000)) void load();
  }
  let timer, entering = false, controls = {}, viewerQuery = "";
  async function loadControls() {
    try {
      const response = await fetch("/api/control-preferences", {cache:"no-store", signal:AbortSignal.timeout(1800)});
      if (response.ok) controls = await response.json();
    } catch { /* The live viewer also synchronizes on focus. */ }
  }

  // Only fetch static files after an eligible device is listed. Leave
  // launch, authorization and the WebSocket to the opened desktop window.
  let preparedQuery = "";
  function prepareViewer() {
    if (viewerQuery === preparedQuery || navigator.connection?.saveData) return;
    preparedQuery = viewerQuery;
    const script = document.createElement("link");
    script.rel = "modulepreload";
    script.crossOrigin = "anonymous";
    script.href = "/viewer/app.js" + viewerQuery;
    const style = document.createElement("link");
    style.rel = "prefetch";
    style.as = "style";
    style.crossOrigin = "anonymous";
    style.href = "/viewer/style.css" + viewerQuery;
    document.head.append(script,style);
  }

  async function enterMobileDesktop(target) {
    if (entering) return;
    entering = true;
    stopRefresh();
    const root = element("div");
    root.id = "root";
    const loader = element("canvas");
    loader.setAttribute("aria-label",zh ? "正在连接远程桌面" : "Connecting to remote desktop");
    root.append(loader);
    const previous = document.querySelector('link[rel="stylesheet"]');
    // Discard list scroll while the original document can still scroll.
    // WKWebView otherwise carries its offset into the keyboard animation.
    window.scrollTo(0, 0);
    document.documentElement.classList.add("entering-desktop");
    document.body.replaceChildren(root);
    document.querySelector('meta[name=viewport]').content = "width=device-width, initial-scale=1, minimum-scale=1, maximum-scale=1, user-scalable=no, viewport-fit=cover, interactive-widget=resizes-visual";
    const meta = (name,content) => {
      const node = document.createElement("meta");
      node.name = name;
      node.content = content;
      document.head.append(node);
    };
    meta("lazycat-controls",JSON.stringify(controls));
    meta("lightos-desktop-name",target.name);
    if (target.runtime_version) meta("lightos-version",target.runtime_version);
    if (target.managed) meta("lazycat-managed-desktop",target.ready ? "true" : "launch");
    history.pushState(null,"",target.url);
    window.syncRemoteCloseButton?.();
    window.addEventListener("popstate",()=>location.reload(),{once:true});
    const style = document.createElement("link");
    style.rel = "stylesheet";
    style.href = "/viewer/style.css" + viewerQuery;
    const loaded = new Promise((resolve,reject) => {style.onload=resolve;style.onerror=reject;});
    const viewer = document.createElement("link");
    viewer.rel = "modulepreload";
    viewer.href = "/viewer/app.js" + viewerQuery;
    document.head.append(style,viewer);
    const {animateConnection} = await import("/connecting.js");
    const stop = animateConnection(loader);
    await loaded;
    previous?.remove();
    try { await import(viewer.href); }
    finally { stop(); document.documentElement.classList.remove("entering-desktop"); }
  }
  function startRefresh() {
    if (entering || document.hidden || timer !== undefined) return;
    permissionRefresh = { controller: new AbortController(), pending: new Set(), nextCheck: 0 };
    timer = setInterval(refresh, 250);
    void load(true);
  }
  function stopRefresh() {
    order.cancel();
    closeMenu();
    pending?.abort();
    permissionRefresh?.controller.abort();
    permissionRefresh = undefined;
    clearInterval(timer);
    timer = undefined;
  }
  document.addEventListener("visibilitychange", () => { if (document.hidden) stopRefresh(); else startRefresh(); });
  window.addEventListener("pagehide", stopRefresh);
  window.addEventListener("pageshow", startRefresh);
  startRefresh();
})();
