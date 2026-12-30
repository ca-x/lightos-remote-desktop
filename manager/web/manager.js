import { enableCardOrder } from "./card-order.js";
import { settingsScrollbar } from "./overlay-scrollbar.js";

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
    windows_approval_pending: "请先在被控电脑上完成或取消管理员确认，再安装、更新或卸载。", windowsApprovalTimedOut: "本机确认已超时，未开启远程管理员确认。", windowsApprovalDeclined: "本机未批准，远程管理员确认未开启。",
    count: n => `${n} 台设备`, menu: "设备设置", updateAvailable: "有可用更新", uninstall: "卸载远程桌面", removing: "正在卸载远程桌面", working: "处理中…", currentDevice: "当前设备",
    accessTitle: "远程桌面", accessDescription: "在该设备上运行远程桌面服务。",
    wolTitle: "WoL 远程唤醒", wolDescription: "在该设备休眠时，通过同一局域网内的微服唤醒设备。", wolPaused: "开启远程桌面后生效。",
    wolChecking: "正在检查设备与微服是否支持唤醒…", wolUpdate: "设备暂不支持此设置。请检查远程桌面更新。", wol_unavailable: "暂时无法设置远程唤醒，请稍后重试。", wol_adapter_unavailable: "未找到已启用 WoL 的有线网卡。", wol_lan_unavailable: "微服与该设备不在同一可唤醒的局域网内。",
    powerTitle: "防止休眠", powerDescription: "即使没有远程连接，也让该设备保持唤醒。",
    uninstallAction: "卸载", uninstallDescription: "移除该设备上的远程桌面程序。再次连接需重新安装。", uninstallInterrupt: "卸载会中断当前远程桌面连接。",
    installAction: "安装", installDescription: "在这台设备上安装远程桌面程序，以便从其他设备连接。", updateAction: "更新", updateDescription: "安装最新构建，保留现有设置。", updateTo: version => `更新至 ${version}，保留现有设置。`,
    windowsService: "Windows 系统服务", windowsDriver: "虚拟显示驱动", windowsServiceHint: "旧服务缺少新版功能。更新会保留已授予的权限，需在电脑上确认。", windowsDriverHint: "仅使用虚拟显示时需要。现有远程控制权限不受影响。",
    permissionRowTitle: "设备权限", permissionWaiting: "等待确认…", runtimeUnsupported: "当前平台不支持在此安装或更新远程桌面。", unmanagedDevice: "此设备的远程桌面无法在这里管理。",
    cleanupAction: "重试清理", cleanupFailed: "旧文件未清理。请先在被控电脑关闭管理员确认窗口，再重试。", cleanupProgress: "正在清理旧程序…", windowsApprovalHint: "如需从远程操作 Windows 管理员确认，请先在被控电脑上完成本机授权。", copyError: "复制", errorCopied: "已复制", errorSelect: "请手动复制",
    powerPending: "请在被控设备上确认系统授权", power_unknown: "暂时无法读取休眠状态",
    power_update_required: "更新远程桌面后可管理休眠", power_busy: "设备正在处理其他请求，请稍后重试。", power_not_applied: "休眠设置未完成，请检查被控设备上的系统授权或电源策略。",
    screen: "屏幕录制", input: "键盘与鼠标", granted: "已授权", denied: "未授权", needs_user_action: "待确认", unknown: "待检查",
    updating: "正在更新", disabled: "已关闭", running: "运行中", starting: "启动中", locked: "已锁屏", temporarily_unavailable: "暂不可连接", permission_required: "待授权", error: "启动失败", offline: "离线",
    permissions: "请求设备权限", requesting: "等待设备确认", instanceManagedFallback: "版本和状态由 LightOS 管理",
    enterDesktop: "点击进入桌面", enterLocked: "点击进入锁屏界面",
    lockHelperUnavailable: "请在被控电脑上解锁后再连接。",
    lockStarting: "正在尝试恢复连接…",
    stopped: "桌面进程已退出，请重新进入桌面。", runtime: "懒猫远程", not_installed: "未安装", installedUnknown: "已安装（版本未知）", latest: "最新", install: "安装远程桌面", update: "更新远程桌面", instanceManaged: "由 LightOS 管理",
    client_update_required: "请先更新并重启这台设备上的懒猫 PC 客户端，再安装或更新远程桌面。",
    interruptNotice: "更新会中断当前远程桌面连接。确认后将自动关闭服务并更新，完成后恢复服务。", cancel: "取消", confirm: "确认", stopping: "关闭中",
    stop_pending: "关闭待确认", stopRetrying: "设备尚未确认关闭。设备在线时会自动重试。",
    preparing: "正在准备", downloading: "正在下载", verifying: "正在校验", installing: "正在安装", checking: "正在检查新版本", cleaning: "正在清理旧版本", failedInstall: "安装 / 更新失败，可重试", retryRemoval: "重试卸载", retryOperation: "重试",
    virtualAvailable: "可连接独立虚拟桌面；物理桌面仍需解锁或授权，不会自动切换。", physicalLocked: "物理桌面已锁定，请在被控电脑解锁后重新连接。",
    usable: "可用", details: "查看原因", permissionTitle: "桌面访问检查", diagnosticDetails: "诊断详情", recheck: "刷新状态", rechecking: "正在检查…", checkRequested: "设备状态会根据后台检查结果自动更新。", close: "关闭",
    connectionHelp: "首次使用请先申请权限。", enableConnectionHelp: "可先申请权限，再开启远程桌面。", currentConnectionHelp: "可在此申请权限，授权后从另一台设备连接。",
    authorizeAt: name => `请在「${name}」电脑的系统窗口中允许屏幕与输入访问。当前页面会显示申请结果。`, authorizationSuccess: "已授权。现在可以连接桌面。", authorizationPending: "正在等待被控电脑确认…", authorizationIncomplete: "授权尚未完成。请处理被控电脑上的系统提示，或重新申请。", authorizationNotSaved: "系统没有保存这次授权，连接桌面时仍需确认。", retryAuthorization: "重新申请", authorizationUpdate: "请先更新这台设备的远程桌面，再使用独立授权入口。", authorizationNotStarted: "申请尚未启动，请稍后重试。",
    permissionHelp: {
      unlock_pam_missing: "GNOME 已锁屏。请安装 pamtester 并检查 gdm-password 认证配置，或在被控电脑上解锁。",
      unlock_grant_required: "GNOME 已锁屏。请先在被控电脑上解锁并授权桌面共享，再重新连接。",
      session_unavailable: "无法定位当前登录的图形桌面。请在这台电脑登录桌面，并从该桌面启动客户端后重新检查。", portal_unavailable: "系统没有可用的桌面共享组件。请检查 xdg-desktop-portal 及与当前桌面匹配的后端是否已安装并可运行。", portal_session_mismatch: "暂时无法连接这台电脑的桌面，会自动重新检查。若持续失败，可点击“重新检查”或提供诊断详情。", portal_input_unavailable: "当前桌面共享组件不支持键盘与鼠标控制，需要支持远程控制的桌面后端。", portal_capture_unavailable: "当前桌面共享组件不支持显示器采集，请检查或更新对应的桌面后端。", portal_cursor_unavailable: "当前桌面共享组件缺少所需的光标支持，请检查或更新对应的桌面后端。", portal_timeout: "桌面共享服务没有及时响应。请重新检查，并确认当前图形会话的桌面共享服务正常运行。", capture_unavailable: "当前图形会话没有可用的屏幕与输入接口。请查看诊断详情，检查会话配置和桌面共享组件。" },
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
    windows_approval_pending: "Complete or cancel administrator approval on the controlled PC before installing, updating, or uninstalling.", windowsApprovalTimedOut: "Local approval timed out. Remote administrator confirmation was not enabled.", windowsApprovalDeclined: "Local access was not approved. Remote administrator confirmation was not enabled.",
    count: n => `${n} devices`, menu: "Device settings", updateAvailable: "Update available", uninstall: "Uninstall remote desktop", removing: "Uninstalling remote desktop", working: "Working…", currentDevice: "Current device",
    accessTitle: "Remote desktop", accessDescription: "Run the remote desktop service on this device.",
    wolTitle: "Wake-on-LAN", wolDescription: "Wake this device from sleep through a Lazycat microserver on the same local network.", wolPaused: "Takes effect when remote desktop is enabled.",
    wolChecking: "Checking wake support on the device and microserver…", wolUpdate: "This setting is unavailable on the device. Check for a remote desktop update.", wol_unavailable: "Wake-on-LAN is unavailable right now. Try again shortly.", wol_adapter_unavailable: "No wired network adapter with Wake-on-LAN enabled was found.", wol_lan_unavailable: "The microserver and device do not share a local network that supports wake.",
    powerTitle: "Prevent sleep", powerDescription: "Keep this device awake even without a remote connection.",
    uninstallAction: "Uninstall", uninstallDescription: "Remove the remote desktop software. Reinstall it to connect again.", uninstallInterrupt: "Uninstalling will disconnect the current remote desktop session.",
    installAction: "Install", installDescription: "Install remote desktop software so you can connect from another device.", updateAction: "Update", updateDescription: "Install the latest build and keep your settings.", updateTo: version => `Update to ${version} and keep your settings.`,
    windowsService: "Windows service", windowsDriver: "Virtual display driver", windowsServiceHint: "The older service lacks a required feature. Confirm the update on the PC to keep your existing access.", windowsDriverHint: "Optional for virtual displays. Your existing remote access is unaffected.",
    permissionRowTitle: "Device permissions", permissionWaiting: "Waiting…", runtimeUnsupported: "Remote desktop installation and updates are unavailable on this platform.", unmanagedDevice: "Remote desktop on this device cannot be managed here.",
    cleanupAction: "Retry cleanup", cleanupFailed: "Old files could not be removed. Close the administrator approval window on the controlled PC before retrying.", cleanupProgress: "Removing old files…", windowsApprovalHint: "To handle Windows administrator prompts remotely, first approve access on the controlled PC itself.", copyError: "Copy", errorCopied: "Copied", errorSelect: "Copy manually",
    powerPending: "Confirm the system prompt on the device", power_unknown: "Sleep settings unavailable",
    power_update_required: "Update remote desktop to manage sleep", power_busy: "Another request is in progress on this device. Try again shortly.", power_not_applied: "The sleep setting was not applied. Check approval and power policy on the device.",
    screen: "Screen", input: "Input", granted: "Granted", denied: "Not granted", needs_user_action: "Needs approval", unknown: "Not checked",
    updating: "Updating", disabled: "Disabled", running: "Running", starting: "Starting", locked: "Locked", temporarily_unavailable: "Temporarily unavailable", permission_required: "Needs permission", error: "Failed", offline: "Offline",
    permissions: "Request access", requesting: "Waiting for approval", instanceManagedFallback: "Version and status managed by LightOS",
    enterDesktop: "Open desktop", enterLocked: "Open lock screen",
    lockHelperUnavailable: "Unlock the remote computer to connect.",
    lockStarting: "Restoring the connection…",
    stopped: "The desktop process exited. Open the desktop again.", runtime: "Lazycat Remote", not_installed: "Not installed", installedUnknown: "Installed (version unknown)", latest: "Latest", install: "Install remote desktop", update: "Update remote desktop", instanceManaged: "Managed by LightOS",
    client_update_required: "Update and restart the Lazycat PC client on this device before installing or updating remote desktop.",
    interruptNotice: "Updating will disconnect the current remote desktop session. Confirm to stop the service and update it. The service will resume when the update finishes.", cancel: "Cancel", confirm: "Confirm", stopping: "Stopping",
    stop_pending: "Disable pending", stopRetrying: "The device has not confirmed shutdown. It will retry automatically while the device is online.",
    preparing: "Preparing", downloading: "Downloading", verifying: "Verifying", installing: "Installing", checking: "Checking the new version", cleaning: "Removing the old version", failedInstall: "Installation / update failed; retry is available", retryRemoval: "Retry uninstall", retryOperation: "Retry",
    virtualAvailable: "A separate virtual desktop is available. Physical access still requires unlocking or consent; switching is never automatic.", physicalLocked: "The physical desktop is locked. Unlock the controlled computer before reconnecting.",
    usable: "Available", details: "View details", permissionTitle: "Desktop access check", diagnosticDetails: "Diagnostic details", recheck: "Refresh status", rechecking: "Checking…", checkRequested: "Device status updates automatically from background checks.", close: "Close",
    connectionHelp: "Request permissions before first use.", enableConnectionHelp: "You can approve permissions before enabling the desktop.", currentConnectionHelp: "Approve permissions here, then connect from another device.",
    authorizeAt: name => `Allow screen and input access in the system dialog on “${name}”. The result will appear here.`, authorizationSuccess: "Permissions approved. You can now connect to the desktop.", authorizationPending: "Waiting for approval on the controlled computer…", authorizationIncomplete: "Approval is not complete. Respond to the system dialog on the controlled computer or request again.", authorizationNotSaved: "The system did not retain this approval. Confirmation is still needed when connecting.", retryAuthorization: "Request again", authorizationUpdate: "Update this device's desktop runtime before requesting permissions here.", authorizationNotStarted: "The request has not started. Try again shortly.",
    permissionHelp: {
      unlock_pam_missing: "GNOME is locked. Install pamtester and check the gdm-password PAM service, or unlock locally.",
      unlock_grant_required: "GNOME is locked. Unlock locally and authorize desktop sharing before reconnecting.",
      session_unavailable: "The logged-in graphical desktop could not be located. Sign in to that desktop, launch the client there and check again.", portal_unavailable: "Desktop sharing services are unavailable. Check that xdg-desktop-portal and the backend for this desktop are installed and running.", portal_session_mismatch: "The system desktop service is temporarily unavailable. Checks retry automatically; you can also select Check again.", portal_input_unavailable: "The sharing service does not support keyboard and mouse control. A remote-control-capable desktop backend is required.", portal_capture_unavailable: "The sharing service does not support monitor capture. Check or update the desktop backend.", portal_cursor_unavailable: "The sharing service lacks the required cursor support. Check or update the desktop backend.", portal_timeout: "The sharing service did not respond in time. Check again and verify that the service is running in the selected graphical session.", capture_unavailable: "No usable screen and input interface was found. Review the diagnostic details and check the graphical session and desktop sharing services." },
  };
  const controlFailures = new Set([
    "update_confirmation_required", "client_update_required", "device_unavailable",
    "device_authorization_failed", "control_unavailable", "control_rejected",
    "invalid_control_response", "invalid_control_origin", "desktop_control_busy", "desktop_preference_save_failed", "power_busy",
    "wol_unavailable", "wol_lan_unavailable", "wol_adapter_unavailable", "windows_approval_pending",
  ]);
  document.documentElement.lang = zh ? "zh-CN" : "en";
  document.title = copy.title;
  document.querySelectorAll("[data-text]").forEach(node => { node.textContent = copy[node.dataset.text]; });
  const grid = document.getElementById("desktops"), status = document.getElementById("status"), warning = document.getElementById("warning"), empty = document.getElementById("empty");
  const cards = new Map(), pendingActions = new Map(), pendingPermissions = new Set();
  let requestedSettings = location.hash.match(/^#settings-([a-f0-9]{32})$/)?.[1];
  const settings = document.getElementById("device-settings");
  if (mobile) settings.dataset.layout = "page";
  const settingsScroll = settingsScrollbar(settings.querySelector(".device-settings-content"),
    settings.querySelector(".device-settings-body"), settings.querySelector(".device-settings-scrollbar"));
  const setting = name => document.getElementById(`settings-${name}`);
  const accessSwitch = setting("access"), wolSwitch = setting("wol"), powerSwitch = setting("power"), settingsClose = setting("close");
  settingsClose.ariaLabel = copy.close;
  let openMenu = null, finishSettingsClose;
  function closeMenu(restoreFocus = false, animate = false) {
    if (!openMenu) {
      if (!animate) finishSettingsClose?.();
      return;
    }
    const { trigger } = openMenu;
    openMenu = null;
    const finish = () => {
      if (finishSettingsClose !== finish) return;
      finishSettingsClose = undefined;
      if (settings.open) settings.close();
      settingsScroll.close();
      settings.inert = false;
      delete settings.dataset.motion;
      if (restoreFocus && trigger.isConnected && !trigger.closest("[hidden]")) trigger.focus();
    };
    finishSettingsClose = finish;
    if (!animate || !settings.open || document.hidden) { finish(); return; }
    // Keep the native modal in the top layer until the fade ends. Its old
    // controls must not accept input while the panel is leaving.
    settings.inert = true;
    settings.dataset.motion = "closing";
    const transition = settings.getAnimations?.().find(animation => ["opacity", "transform"].includes(animation.transitionProperty));
    if (transition) void transition.finished.then(finish, finish);
    else finish();
  }
  settingsClose.addEventListener("click", () => closeMenu(true, true));
  let pressedBackdrop = false;
  function onBackdrop(event) {
    if (event.target !== settings) return false;
    const bounds = settings.getBoundingClientRect();
    return event.clientX < bounds.left || event.clientX >= bounds.right || event.clientY < bounds.top || event.clientY >= bounds.bottom;
  }
  settings.addEventListener("pointerdown", event => { pressedBackdrop = event.isPrimary && event.button === 0 && onBackdrop(event); });
  settings.addEventListener("pointercancel", () => { pressedBackdrop = false; });
  settings.addEventListener("click", event => {
    if (pressedBackdrop && onBackdrop(event)) closeMenu(true, true);
    pressedBackdrop = false;
  });
  settings.addEventListener("cancel", event => { event.preventDefault(); closeMenu(true, true); });
  settings.addEventListener("close", () => { if (!settings.open) closeMenu(true); });
  function text(node, value) {
    if (node.textContent !== value) node.textContent = value;
  }
  function note(node, value) {
    node.hidden = !value;
    text(node, value);
  }
  setting("copy-error").addEventListener("click", async () => {
    const scope = openMenu, message = setting("error"), value = message.textContent;
    if (!scope || !value) return;
    try {
      await navigator.clipboard.writeText(value);
      if (openMenu === scope && message.textContent === value) {
        scope.copiedError = value;
        text(setting("copy-error"), copy.errorCopied);
      }
    } catch {
      if (openMenu !== scope || message.textContent !== value) return;
      const range = document.createRange();
      range.selectNodeContents(message);
      const selection = window.getSelection();
      selection?.removeAllRanges(); selection?.addRange(range);
      text(setting("copy-error"), copy.errorSelect);
    }
  });
  function renderIssue(scope, ...messages) {
    const value = [...new Set(messages.filter(Boolean))].join("\n");
    if (scope.copiedError !== value) scope.copiedError = undefined;
    setting("issue").hidden = !value;
    text(setting("error"), value);
    text(setting("copy-error"), scope.copiedError ? copy.errorCopied : copy.copyError);
  }
  function packageAction(action) {
    return action === "update-confirmed" ? "update" : ["install", "update", "uninstall"].includes(action) ? action : "";
  }
  function packageStatus(action) {
    return action === "update" ? "updating" : action === "uninstall" ? "removing" : "installing";
  }
  function renderPackageSettings(card) {
    const item = card.target, state = card.settingsState, deployment = item.deployment || {};
    const action = state.packageAction || (item.installed ? "update" : "install");
    const installing = state.packageRunning && action === "install";
    const hasUpdate = item.installed && (item.update_available || state.packageAction === "update");
    const rows = {install: !item.installed || installing, update: hasUpdate && !installing, uninstall: item.installed && !installing};
    for (const [key, visible] of Object.entries(rows)) {
      setting(`${key}-row`).hidden = !visible;
      const button = setting(key);
      button.disabled = state.packageBusy || !item.can_install || key === "uninstall" && !item.can_uninstall;
      const retry = !state.packageRunning && state.packageError && key === action;
      text(button, retry ? copy.retryOperation : copy[`${key}Action`]);
      button.setAttribute("aria-label", retry ? `${copy.retryOperation} · ${copy[key]}` : copy[key]);
    }
    text(setting("update-description"), item.available_version && item.available_version !== item.runtime_version
      ? copy.updateTo(item.available_version) : copy.updateDescription);
    const status = setting("package-status"), displayedAction = rows[action] ? action : item.installed ? "uninstall" : "install";
    const row = setting(`${displayedAction}-row`), progressBlock = setting("package-progress");
    const description = setting(`${displayedAction}-description`);
    for (const key of Object.keys(rows)) setting(`${key}-description`).hidden = state.packageRunning && key === displayedAction;
    if (description.nextElementSibling !== progressBlock) description.after(progressBlock);
    if (row.nextElementSibling !== status) row.after(status);
    status.hidden = !state.packageNote;
    progressBlock.hidden = !state.packageRunning;
    if (state.packageRunning) {
      // Leave the operation name steady while its internal steps change.
      text(setting("package-stage"), state.cleanup ? copy.cleanupProgress : copy[packageStatus(action)]);
      const progress = setting("package-meter");
      if (state.deploymentActive && Number.isFinite(deployment.progress)) {
        const value = Math.max(0, Math.min(100, deployment.progress));
        if (progress.value !== value || !progress.hasAttribute("value")) progress.value = value;
        const bytes = deployment.stage === "downloading" && deployment.total > 0
          ? ` · ${((deployment.received || 0) / 1048576).toFixed(1)} / ${(deployment.total / 1048576).toFixed(1)} MiB` : "";
        text(setting("package-value"), `${value}%${bytes}`);
      } else {
        progress.removeAttribute("value");
        text(setting("package-value"), "");
      }
    }
    const cleanup = setting("cleanup");
    cleanup.hidden = !state.cleanup || state.packageRunning || !state.packageError;
    cleanup.disabled = state.packageBusy || !item.can_install || !item.can_uninstall;
    note(setting("package-note"), state.packageNote);
  }
  function renderSettings(scope) {
    const { card } = scope, item = card.target, state = card.settingsState;
    text(document.getElementById("device-settings-title"), item.name);
    text(setting("summary"), deviceSummary(item));
    const managed = item.kind === "device" && item.managed;
    setting("options").hidden = !managed;
    const options = setting("options"), packages = setting("packages");
    packages.hidden = !managed;
    packages.classList.toggle("device-packages-first", !item.installed);
    if (item.installed && options.nextElementSibling !== packages) options.after(packages);
    if (!item.installed && packages.nextElementSibling !== options) options.before(packages);
    note(setting("managed-note"), !managed && item.kind !== "instance" ? copy.unmanagedDevice : "");
    renderIssue(scope, state.packageError, state.error, state.permissionError, card.powerError);
    if (!managed) return;
    accessSwitch.checked = item.installed && item.access_enabled;
    accessSwitch.disabled = !item.installed || state.busy;
    wolSwitch.checked = item.installed && item.wol_enabled === true;
    wolSwitch.disabled = !item.installed || state.busy || !item.access_enabled || (!item.wol_supported && !item.wol_enabled);
    note(setting("wol-note"), !item.installed ? "" : pendingActions.get(item.id)?.action === "wol-enable" ? copy.wolChecking
      : !item.access_enabled ? copy.wolPaused : !item.wol_supported && !item.wol_enabled ? copy.wolUpdate : "");
    powerSwitch.checked = item.installed && card.lastPowerEnabled === true;
    powerSwitch.disabled = !item.installed || !item.power_supported || state.busy || Boolean(card.powerRead) || Boolean(card.powerChanging) ||
      Boolean(card.powerError) || typeof card.lastPowerEnabled !== "boolean";
    note(setting("power-note"), !item.installed ? "" : !item.power_supported ? copy.power_update_required : card.powerChanging ? copy.powerPending : "");
    setting("power-retry").hidden = !item.installed || !item.power_supported || !card.powerError || !!card.powerRead;
    setting("power-retry").disabled = state.busy || Boolean(card.powerChanging);
    const permission = setting("permissions");
    setting("permission-row").hidden = !item.installed || !state.permissionAction && !state.permissionNote;
    permission.hidden = !state.permissionAction;
    permission.disabled = state.busy || state.permissionWaiting;
    const refresh = state.permissionAction === "refresh", driver = state.permissionAction === "driver";
    text(setting("permission-title"), refresh ? copy.windowsService : driver ? copy.windowsDriver : copy.permissionRowTitle);
    text(permission, state.permissionWaiting ? copy.permissionWaiting : refresh ? copy.updateAction : driver ? copy.installAction
      : state.permissionAction === "details" ? copy.details : copy.permissions);
    note(setting("permissions-note"), state.permissionNote);
    renderPackageSettings(card);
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
  async function readPower(scope, retry = false) {
    const { card } = scope;
    if (openMenu !== scope || document.hidden || card.powerRead || card.powerChanging || !card.target.installed ||
        !card.target.power_supported || card.settingsState.busy || card.powerProbed && !retry) return;
    const controller = new AbortController();
    card.powerRead = controller;
    renderSettings(scope);
    try {
      const enabled = await requestPower(card.target.id, "read", controller.signal);
      if (!controller.signal.aborted) {
        card.lastPowerEnabled = enabled;
        card.powerError = "";
        card.powerProbed = true;
      }
    } catch (error) {
      if (!controller.signal.aborted) {
        card.powerError = copy[error.message] || copy.power_unknown;
        card.powerProbed = true;
      }
    } finally {
      card.powerRead = null;
      if (openMenu?.card === card) renderSettings(openMenu);
    }
  }
  async function changePower(card) {
    const scope = openMenu;
    if (scope?.card !== card || powerSwitch.disabled) return;
    const action = card.lastPowerEnabled ? "restore" : "enable";
    card.powerChanging = true;
    card.powerError = "";
    renderSettings(scope);
    try {
      card.lastPowerEnabled = await requestPower(card.target.id, action, AbortSignal.timeout(115000));
    } catch (error) {
      card.powerError = copy[error.message] || copy.power_not_applied;
    } finally {
      card.powerChanging = false;
      if (openMenu?.card === card) renderSettings(openMenu);
    }
  }
  accessSwitch.addEventListener("change", async () => {
    const scope = openMenu;
    if (!scope) return;
    const { card } = scope, action = card.target.access_enabled ? "stop" : "start";
    const result = await act(card.target.id, action);
    if (openMenu === scope && action === "start" && result?.access_enabled && canAskMac(card.target)) {
      showPermissionDetails(card.target, true);
    }
  });
  wolSwitch.addEventListener("change", async () => {
    const scope = openMenu;
    if (!scope) return;
    const { card } = scope;
    await act(card.target.id, card.target.wol_enabled ? "wol-disable" : "wol-enable");
    if (openMenu === scope) void readPower(scope);
  });
  powerSwitch.addEventListener("change", () => { if (openMenu) void changePower(openMenu.card); });
  setting("power-retry").addEventListener("click", () => { if (openMenu) void readPower(openMenu, true); });
  setting("permissions").addEventListener("click", () => {
    if (!openMenu) return;
    const { card } = openMenu, item = card.target;
    const action = card.settingsState.permissionAction;
    if (action === "details") showPermissionDetails(item);
    else if (action === "authorize") showPermissionDetails(item, true);
    else if (action === "refresh" || action === "driver") void act(item.id, "windows-" + action);
    else if (action) void act(item.id, "permissions");
  });
  setting("install").addEventListener("click", () => { if (openMenu) void act(openMenu.card.target.id, "install"); });
  setting("update").addEventListener("click", async () => {
    const scope = openMenu;
    if (!scope) return;
    const { id, enabled } = scope.card.target;
    if (enabled && !(await confirmUpdate())) return;
    if (openMenu === scope) void act(id, enabled ? "update-confirmed" : "update");
  });
  setting("cleanup").addEventListener("click", () => { if (openMenu) void act(openMenu.card.target.id, "uninstall"); });
  setting("uninstall").addEventListener("click", async () => {
    const scope = openMenu;
    if (!scope) return;
    const item = scope.card.target;
    if (await confirmUpdate(true, item.ready) && openMenu === scope) void act(item.id, "uninstall");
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
    const reason = item.permissions?.reason_code;
    if (["unlock_pam_missing", "unlock_grant_required", "session_unavailable", "session_locked"].includes(reason)) {
      const detail = reason === "session_locked" ? copy.physicalLocked : copy.permissionHelp[reason];
      return item.permissions.virtual_available ? detail + " " + copy.virtualAvailable : detail;
    }
    if (item.permissions?.virtual_available === true) return copy.virtualAvailable;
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
  function confirmUpdate(uninstall = false, connected = false) {
    const dialog = document.getElementById("update-confirmation");
    if (dialog.open) return Promise.resolve(false);
    document.getElementById("update-title").textContent = uninstall ? copy.uninstall : copy.update;
    document.getElementById("update-message").textContent = uninstall
      ? [copy.uninstallDescription, connected ? copy.uninstallInterrupt : ""].filter(Boolean).join(" ") : copy.interruptNotice;
    const confirm = dialog.querySelector('[value="confirm"]');
    confirm.textContent = uninstall ? copy.uninstallAction : copy.confirm;
    confirm.classList.toggle("destructive-action", uninstall);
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
  function deviceSummary(item) {
    if (item.kind === "instance") {
      return item.runtime_version
        ? `${copy.runtime} v${String(item.runtime_version).replace(/^v/, "")} · ${copy.instanceManaged}`
        : copy.instanceManagedFallback;
    }
    return `${copy.runtime} · ${item.installed ? item.runtime_version || copy.installedUnknown : copy.not_installed}`;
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
    const notices = element("div", "preview-notices"), badge = element("span", "badge");
    badge.setAttribute("role", "status");
    notices.append(badge);
    cover.append(image, connect, notices);

    const body = element("div", "card-body"), identity = element("div", "device-identity"), icon = element("img", "platform-icon"), name = element("h2", "device-name");
    const trigger = document.getElementById("device-settings-trigger").content.firstElementChild.cloneNode(true);
    const updateMark = trigger.querySelector(".menu-update-mark");
    identity.setAttribute("role", "group");
    identity.setAttribute("aria-describedby", "order-hint");
    identity.setAttribute("aria-keyshortcuts", "ArrowLeft ArrowRight ArrowUp ArrowDown");
    icon.draggable = false;
    icon.alt = ""; identity.append(icon, name);
    body.append(identity, trigger); card.append(cover, body);
    card.parts = { identity, cover, image, name, icon, badge, connect, connectLabel, trigger, updateMark };
    trigger.addEventListener("click", () => {
      if (settings.open) return;
      openMenu = { trigger, card };
      renderSettings(openMenu);
      settings.dataset.motion = "opening";
      settings.showModal();
      settingsScroll.open();
      // Commit the initial pose before removing it, including in WebViews
      // that don't yet animate the dialog's display and overlay properties.
      settings.getBoundingClientRect();
      delete settings.dataset.motion;
      void readPower(openMenu);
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
    grid.append(card); return card;
  }
  function updateCard(card, item) {
    if (card.target && card.target.installed && !item.installed) {
      card.powerRead?.abort();
      card.powerProbed = false;
      card.lastPowerEnabled = undefined;
      card.powerError = "";
    }
    card.target = item;
    const p = card.parts, permissions = item.permissions || {}, deployment = item.deployment || { stage: "idle" };
    const active = !["idle", "completed", "failed"].includes(deployment.stage || "idle");
    const stopping = item.status === "stopping", stopPending = item.status === "stop_pending";
    let pending = pendingActions.get(item.id);
    if (pending && (Date.now() > pending.until || pending.action === "start" && item.access_enabled || pending.action === "stop" && !item.access_enabled)) {
      pendingActions.delete(item.id); pending = undefined;
    }
    const processing = Boolean(pending);
    const linux = linuxDevice(item), deferred = connectionConsent(item), unavailable = linux && item.installed && permissions.can_start === false;
    const physicalLocked = linux && ["session_locked", "unlock_pam_missing", "unlock_grant_required"].includes(permissions.reason_code);
    const physicalUnavailable = physicalLocked || linux && permissions.reason_code === "session_unavailable";
    p.name.textContent = item.name; p.name.title = item.name;
    const icon = platformIcon(item);
    p.icon.dataset.platform = icon; p.icon.alt = platformNames[icon]; p.icon.title = platformNames[icon];
    const iconSource = `./platforms/${icon}.svg`;
    if (p.icon.getAttribute("src") !== iconSource) p.icon.src = iconSource;
    updateCover(p, item, icon);
    const mac = macDevice(item);
    const permissionApproved = permissions.screen === "granted" && permissions.input === "granted";
    const windows = icon === "windows" && item.installed;
    const lockUnavailable = windows && permissions.reason_code === "session_locked" && permissions.can_start === false;
    const recoveringLock = item.windows_lock?.kind === "recover" && item.windows_lock.phase !== "done";
    const windowsPermissionMessage = lockUnavailable
      ? (recoveringLock || permissions.lock_screen_status === "starting" ? copy.lockStarting : copy.lockHelperUnavailable) : "";
    const managed = item.kind === "device" && item.managed;
    const canRequest = managed && item.installed && !item.update_available && !active;
    const state = item.status || (item.ready ? "running" : "disabled");
    const canEnter = item.can_connect ?? (item.managed ? item.access_enabled && item.can_launch === true : item.ready === true);
    const requestOnConnect = canRequest && canAskMac(item) && item.access_enabled && !permissions.requesting;
    const canConnect = !item.current_device && item.online !== false && !lockUnavailable && !active && !stopping && !stopPending && !processing &&
      (requestOnConnect || canEnter && (!mac || permissionApproved)) && !(deferred && permissions.requesting);
    const pendingPackage = packageAction(pending?.action);
    const failed = deployment.stage === "failed";
    const localPackageError = packageAction(card.actionErrorAction);
    const currentPackage = pendingPackage || (localPackageError && !active ? localPackageError : "") ||
      (active || failed ? card.packageOperation || (item.removing ? "uninstall" : item.installed ? "update" : "install") : "");
    const packageRunning = active || !!pendingPackage;
    // The installed flag can change before the last cleanup stage finishes.
    card.packageOperation = packageRunning || failed ? currentPackage : "";
    let badge = state;
    if (managed && packageRunning) badge = packageStatus(currentPackage);
    else if (pending?.action === "start") badge = "starting";
    else if (pending?.action === "stop") badge = "stopping";
    else if (item.kind === "device" && !item.installed) badge = "not_installed";
    else if (item.managed && !stopping && !stopPending) {
      if (!item.access_enabled) badge = "disabled";
      else if (physicalLocked || permissions.reason_code === "session_locked") badge = "locked";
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
    const updateAvailable = managed && item.installed && item.update_available === true;
    p.updateMark.toggleAttribute("hidden", !updateAvailable);
    p.trigger.ariaLabel = `${copy.menu}: ${item.name}${updateAvailable ? ` · ${copy.updateAvailable}` : ""}`;
    p.trigger.title = updateAvailable ? copy.updateAvailable : copy.menu;
    const windowsAccess = canRequest && item.windows_access_request === true;
    const windowsAccessPending = ["access", "refresh", "driver"].includes(item.windows_lock?.kind) && item.windows_lock.phase !== "done";
    const maintenance = windowsAccessPending ? item.windows_lock.kind : canRequest && item.windows_maintenance;
    const linuxRequest = linux && (permissions.request_mode === "system" || deferred);
    const linuxDetails = linux && !linuxRequest && (unavailable || physicalUnavailable);
    const windowsCanRequest = !windows || ["system", "settings"].includes(permissions.request_mode);
    const needsPermission = canRequest && windowsCanRequest && !lockUnavailable && !permissionApproved && (!linux || linuxRequest || linuxDetails);
    const permissionAction = windowsAccessPending ? maintenance : windowsAccess ? "request" : needsPermission
      ? linuxDetails ? "details" : linuxRequest || canAskMac(item) ? "authorize" : "request" : maintenance || "";
    const permissionWaiting = permissions.requesting === true || pendingPermissions.has(item.id) || windowsAccessPending;
    const windowsApprovalResult = windows && !item.windows_consent && item.windows_lock?.kind === "access" && item.windows_lock.phase === "done"
      ? ({timed_out: copy.windowsApprovalTimedOut, declined: copy.windowsApprovalDeclined})[item.windows_lock.result] : "";
    const maintenanceFailed = maintenance && item.windows_lock?.kind === maintenance && item.windows_lock.phase === "done" &&
      !["authorized", "no_action", "submitted"].includes(item.windows_lock.result);
    const permissionError = (card.actionErrorAction === "permissions" ? card.actionError : "") || windowsApprovalResult || (maintenanceFailed ? copy.failed : "");
    const permissionNote = lockUnavailable ? windowsPermissionMessage
      : permissionAction === "refresh" ? copy.windowsServiceHint
      : permissionAction === "driver" ? copy.windowsDriverHint
      : physicalUnavailable ? permissionHelp(item)
      : linux && unavailable && !deferred ? permissions.reason || permissionHelp(item)
      : (windowsAccess || windowsAccessPending) && !item.windows_consent && !permissionError ? copy.windowsApprovalHint : "";
    const settingsBusy = item.online === false || processing || active;
    const packageBusy = settingsBusy || stopping || stopPending || Boolean(card.powerChanging) || windows && permissionWaiting;
    const cleanup = managed && !item.installed && currentPackage === "uninstall";
    const failure = (localPackageError ? card.actionError : "") ||
      (failed ? deployment.error || (item.removing ? copy.failed : copy.failedInstall) : "");
    const packageError = packageRunning ? "" : cleanup && failure ? `${copy.cleanupFailed}\n${failure}` : failure;
    const packageNote = managed && (!item.installed || item.update_available) && !item.can_install && !packageBusy && !packageError
      ? item.controller_protocol < 2 || !item.controller_protocol ? copy.client_update_required : copy.runtimeUnsupported : "";
    const serviceError = card.actionErrorAction && !localPackageError && card.actionErrorAction !== "permissions" ? card.actionError : "";
    const runtimeMessage = !packageRunning && !failed && !(windows && item.runtime_error === "permission_check_failed")
      ? item.runtime_error === "desktop_process_stopped" ? copy.stopped : item.runtime_error || "" : "";
    card.settingsState = {
      busy: settingsBusy, packageBusy, packageAction: currentPackage, packageRunning, packageError, packageNote, cleanup, deploymentActive: active,
      permissionAction, permissionWaiting, permissionNote, permissionError,
      error: [...new Set([serviceError, stopPending ? copy.stopRetrying : "", runtimeMessage].filter(Boolean))].join("\n"),
    };
    if (openMenu?.card === card) {
      renderSettings(openMenu);
      void readPower(openMenu);
    }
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
    if (requestedSettings && cards.has(requestedSettings)) {
      cards.get(requestedSettings).parts.trigger.click();
      requestedSettings = undefined;
    }
  }
  async function act(id, action) {
    const card = cards.get(id);
    const timeout = action === "uninstall" ? 28000 : action === "wol-enable" ? 22000 : 16000;
    const repeatable = action === "permissions" && macDevice(card?.target);
    if (action === "permissions") {
      if (!repeatable && pendingPermissions.has(id)) return;
      if (!repeatable) pendingPermissions.add(id);
    } else {
      if (pendingActions.has(id)) return;
      pendingActions.set(id, { action, until: Date.now() + timeout });
      // The package command supersedes the settings dialog's background
      // power status read. Don't show its cancellation as a package failure.
      if (packageAction(action)) card?.powerRead?.abort();
    }
    try {
      if (card) { card.actionError = ""; card.actionErrorAction = ""; updateCard(card, card.target); }
      const response = await fetch(`/api/hosts/${encodeURIComponent(id)}/${action}`, { method: "POST", credentials: "same-origin", headers: { "Content-Type": "application/json" }, body: "{}", signal: AbortSignal.timeout(timeout) });
      if (response.redirected || response.status === 401) throw Error("login_required");
      if (!response.ok) {
        const failure = await response.json().catch(() => null);
        if (controlFailures.has(failure?.error)) throw Error(failure.error);
        throw Error(response.status === 403 ? "login_required" : "failed");
      }
      warning.hidden = true;
      const reply = await response.json();
      if (["install", "update", "update-confirmed", "uninstall", "windows-refresh", "windows-driver"].includes(action)) pendingActions.delete(id);
      const state = reply?.state;
      controlRevision += 1;
      if (card && typeof reply.wol_enabled === "boolean") {
        pendingActions.delete(id);
        updateCard(card, { ...card.target, wol_enabled: reply.wol_enabled });
      }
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
      if (card?.isConnected) { card.actionError = message; card.actionErrorAction = action; }
      if (!card?.isConnected || error.message === "login_required") { warning.textContent = message; warning.hidden = false; }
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
    const requesting = [...cards.values()].some(({target}) => target.permissions?.requesting || target.windows_lock && target.windows_lock.phase !== "done");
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
    const viewerRoot = document.documentElement;
    viewerRoot.setAttribute("data-remote-viewer", "");
    viewerRoot.style.colorScheme = "dark";
    viewerRoot.classList.add("entering-desktop");
    document.querySelector('meta[name="theme-color"]')?.setAttribute("content", "#101115");
    document.body.replaceChildren(root);
    document.querySelector('meta[name=viewport]').content = "width=device-width, initial-scale=1, minimum-scale=1, maximum-scale=1, user-scalable=no, viewport-fit=cover, interactive-widget=resizes-visual";
    const meta = (name,content) => {
      const node = document.createElement("meta");
      node.name = name;
      node.content = content;
      document.head.append(node);
    };
    meta("color-scheme", "dark");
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
  let wakeRequested = false;
  function startRefresh() {
    if (entering || document.hidden || document.prerendering || timer !== undefined) return;
    if (!wakeRequested) {
      wakeRequested = true;
      void fetch("/api/wake-on-entry", {
        method: "POST", credentials: "same-origin", headers: { "Content-Type": "application/json" },
        body: "{}", signal: AbortSignal.timeout(5000),
      }).catch(() => {});
    }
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
  document.addEventListener("prerenderingchange", startRefresh, { once: true });
  window.addEventListener("pagehide", stopRefresh);
  window.addEventListener("pageshow", event => {
    if (event.persisted) wakeRequested = false;
    startRefresh();
  });
  startRefresh();
})();
