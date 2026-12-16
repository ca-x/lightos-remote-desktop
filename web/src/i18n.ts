import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import { languageKey, languages, readPreference, resolveLanguage } from "./preferences";

const en = {
  activateIME: "Tap to open the system keyboard", shortcutSettings:"Customize shortcuts", addShortcut:"Add shortcut", editShortcut:"Edit shortcut",
  save:"Save", back:"Back", modifiers:"Modifiers", keyLabel:"Button label", deleteShortcut:"Delete shortcut", duplicateShortcut:"This shortcut or label is already in use.",
  resetShortcuts:"Restore defaults", confirmReset:"Confirm reset", moveUp:"Move {{name}} up", moveDown:"Move {{name}} down",
  connectionLost:"Connection interrupted", connectionLostHint:"The device or desktop service may be offline. We’ll reconnect when it’s available.",
  returnHome:"Back home", retryNow:"Retry now", nextRetry:"Retrying in {{seconds}}s", retrying:"Reconnecting…",
  syncRetry:"Changes pending. Retrying sync…", connectingDesktop:"Connecting to remote desktop",
  adjustingDisplay:"Adjusting display. Input will resume shortly.",
  productName: "LightOS Remote Desktop", activeEncoder: "In use",
  sessionDetails: "Session details", displayPresets: "Presets",
  controlLayout: "Controls", mobileLayout: "Mobile", pcLayout: "PC", keyboardType: "Keyboard type",
  macCursor: "Mac pointer", cursorAlways: "Always show",
  trackpadType: "Trackpad type", leftButton: "Left mouse button", rightButton: "Right mouse button",
  wheelButton: "Swipe up or down to scroll, tap to middle-click",
  systemKeys: "System keyboard", keyboardTab: "Keyboard", showTabs: "Show tabs", showKeys: "Show shortcuts",
  deviceAndAudio: "Desktop & sound", sound: "Sound", inputSettings: "Input", trackpadSettings: "Pointer & gestures",
  pointerSpeed: "Tracking speed", scrollSpeed: "Scrolling speed", naturalScroll: "Natural scrolling",
  momentum: "Inertial scrolling", tapClick: "Tap to click", haptics: "Haptic feedback", customSize: "Custom size",
  disconnectSession: "Disconnect", screenSize: "Resolution", controlsHome: "Session controls",
  useVirtualDesktop: "Use virtual desktop",
  usePhysicalDesktop: "Return to physical desktop",
  sharedDesktopHint: "The virtual desktop uses your current account, apps, keyboard and mouse. The local screen may go blank.",

  virtualDesktopHint: "Open a separate desktop. Its apps stay open when you reconnect.",
  authorizationWaiting: "Waiting for permission on the controlled computer",
  authorizationWaitingHint: "On that computer, allow screen and input access in the system dialog. The desktop will appear here after approval.",
  screenControlMode: "Screen gestures", trackpadMode: "Trackpad", touchscreenMode: "Direct touch",
  enterLandscape: "Enter landscape mode", restorePortrait: "Return to portrait mode",
  rotateForSystemKeyboard: "Rotate your device to landscape to open the system keyboard.",
  lightbookKeyboard: "Full keyboard", lightbookTrackpad: "Trackpad", lightbookSpace: "Space",
  lightbookTrackpadHelp: "Move with one finger, tap to click, or tap with two fingers to right-click. Two-finger scrolling and pinching control the remote application.",
  screenTrackpadHelp: "Move with one finger or tap to click. Pinch directly on the desktop picture to change its local size.",
  desktopOccupied: "Remote desktop is in use", desktopReplaced: "Remote desktop is connected in another session",
  desktopOccupiedHint: "Take over the connection to continue here. Desktop applications will keep running.",
  desktopControllerHint: "Another controller is connected. Disconnect it, then reconnect here.",
  takeoverConfirmation: "This remote desktop is being used by another device or session. Take over the connection? Confirming will disconnect the previous session and reconnect here. Desktop applications will keep running.",
  takeoverDesktop: "Take over connection", confirmTakeover: "Confirm", cancelTakeover: "Cancel", reconnectDesktop: "Reconnect",
  desktopNotConnected: "Desktop not connected",

  pictureSize: "Picture scale", customResolution: "Custom resolution…", moreDisplaySettings: "Display settings…",
  keyboardMenu: "Keyboard", clipboardMenu: "Clipboard", releaseCapture: "Release keyboard capture", keyboardHelpTitle: "Keyboard help…", exitFullscreen: "Exit fullscreen",
  about: "About", aboutDescription: "Protecting your privacy and data security.", developmentBuild: "Development build", license: "License", projectRepository: "Source code", releaseNotes: "Release notes", reportIssue: "Report an issue",
  viewerRate: "Viewer", screenRate: "Screen", frameMeterHint: "Browser FPS (up to 120) and estimated screen refresh rate. Video updates are counted separately.",
  toolbar: "Session toolbar", displayMenu: "Display", connectionInfo: "Connection information", dismissMenu: "Close menu", closeSettings: "Close settings",
  autoCodec: "Auto · H.265 first", encoderBackend: "Hardware encoder", softwareEncoding: "Software (OpenH264)",
  streamSettings: "Video & streaming", videoCodec: "Video encoding", streamStrategy: "Streaming strategy", automatic: "Automatic", lowLatency: "Low latency", smooth: "Smoothness", qualityFirst: "Quality first",
  streamHelp: "If H.265 is unavailable, the session uses H.264, then JPEG if needed. Your preference stays saved.",
  title: "Remote desktop", viewport: "Remote desktop viewport", canvas: "Remote desktop. Focus here to send keyboard and pointer input.",
  open: "Open desktop tools", close: "Close desktop tools", fit: "Fit window", actual: "Actual size", fullscreen: "Fullscreen", audioOn: "Enable audio", audioOff: "Mute audio",
  clipboard: "Text & clipboard", settings: "Settings", source: "Desktop source", monitor: "Display",
  restoreDisplay: "Restore original resolution", fitHint: "Fit window temporarily adjusts the shared display. Choose Actual size or disconnect to restore it.",
  keyboard: "Keyboard & shortcuts", capture: "Capture keyboard in fullscreen", chord: "Send a shortcut to the remote desktop", mainKey: "Main key", sendChord: "Send shortcut",
  remoteInput: "Use remote input method", keyboardHelp: "PC keyboards use the remote input method by default. Uncheck this option for local composition. Phones and tablets use local input with the system keyboard. The full keyboard sends remote keys. Ctrl+Alt+Shift+Esc releases capture.",
  resolution: "Display & resolution", width: "Width", height: "Height", resize: "Apply resolution",
  dropUpload:"Drop to upload to remote Downloads", uploadFiles: "Upload files to Downloads…", uploadDirectory: "Upload folder to Downloads…",
  input: "Text input / clipboard", sendText: "Send text", getClipboard: "Read remote clipboard", setClipboard: "Write remote clipboard", pasteLocal: "Paste local text or image",
  preferences: "Appearance & language", language: "Language", theme: "Theme", system: "Follow system", browser: "Follow browser", light: "Light", dark: "Dark",
  version: "Software version", waiting: "Waiting for video", connecting: "Connecting. Your browser handles authentication.",
  drag: "Drag to any screen edge. Alt+Arrow moves this toolbar with the keyboard.",
  physicalResize: "Physical monitor resolution cannot be changed here.",
  mobileInput: "Remote desktop keyboard input", mobileShortcuts: "Desktop shortcuts", mobileRow1: "Keyboard and navigation", mobileRow2: "Shortcuts and symbols", mobileMenu: "Desktop menu", mobileHome: "Return home",
  mobileLightOSHome: "Return to LightOS", mobileRemoteHome: "Return to Lazycat Remote",
  showKeyboard: "Show keyboard", hideKeyboard: "Hide keyboard", stickyKey: "Sticky {{key}}", arrowUp: "Up arrow", arrowDown: "Down arrow", arrowLeft: "Left arrow", arrowRight: "Right arrow", backspace: "Backspace",
  touchHelp: "Tap to click, drag with one finger, hold to right-click, and scroll with two fingers. Use the leftmost keyboard button to show or hide the keyboard. Highlighted modifiers apply to the next key.",
};
const zh: Record<keyof typeof en, string> = {
  activateIME:"轻点唤起系统键盘", shortcutSettings:"快捷键设置", addShortcut:"添加快捷键", editShortcut:"编辑快捷键",
  save:"保存", back:"返回", modifiers:"修饰键", keyLabel:"按键名称", deleteShortcut:"删除快捷键", duplicateShortcut:"快捷键或名称已存在",
  resetShortcuts:"恢复默认快捷键", confirmReset:"确认恢复", moveUp:"上移 {{name}}", moveDown:"下移 {{name}}",
  connectionLost:"连接已中断", connectionLostHint:"请检查网络连接，或等待设备重新上线。",
  returnHome:"返回主页", retryNow:"立即重试", nextRetry:"{{seconds}} 秒后自动重连", retrying:"正在重新连接…",
  syncRetry:"更改尚未同步，正在重试…", connectingDesktop:"正在连接远程桌面",
  adjustingDisplay:"正在调整分辨率，完成后即可操作",
  productName: "懒猫远程", activeEncoder: "当前编码",
  sessionDetails: "会话详情", displayPresets: "预设尺寸",
  controlLayout: "控件模式", mobileLayout: "移动端", pcLayout: "PC 端", keyboardType: "键盘类型",
  macCursor: "Mac 指针", cursorAlways: "始终显示",
  trackpadType: "触控板类型", leftButton: "鼠标左键", rightButton: "鼠标右键",
  wheelButton: "上下滑动滚轮，轻点中键",
  systemKeys: "系统键盘", keyboardTab: "键盘", showTabs: "显示标签栏", showKeys: "显示快捷键",
  deviceAndAudio: "桌面与声音", sound: "声音", inputSettings: "输入", trackpadSettings: "触摸与指针",
  pointerSpeed: "指针速度", scrollSpeed: "滚动速度", naturalScroll: "自然滚动",
  momentum: "惯性滚动", tapClick: "轻点来点按", haptics: "触感反馈", customSize: "自定义尺寸",
  disconnectSession: "断开连接", screenSize: "分辨率", controlsHome: "会话控件",
  useVirtualDesktop: "使用虚拟桌面",
  usePhysicalDesktop: "返回物理桌面",
  sharedDesktopHint: "虚拟桌面沿用当前账号和应用，共用键鼠。切换后本机屏幕可能变黑。",

  virtualDesktopHint: "打开独立桌面，断线重连后可继续使用原来的应用。",
  authorizationWaiting: "等待被控电脑确认权限",
  authorizationWaitingHint: "请在被控电脑的系统弹窗中允许屏幕与输入访问。确认后，这里会自动显示桌面画面。",
  screenControlMode: "画面触控方式", trackpadMode: "触控板", touchscreenMode: "直接触屏",
  enterLandscape: "切换横屏", restorePortrait: "恢复竖屏",
  rotateForSystemKeyboard: "请将设备转为横屏，再打开系统键盘。",
  lightbookKeyboard: "全键盘", lightbookTrackpad: "触控板", lightbookSpace: "空格",
  lightbookTrackpadHelp: "单指移动，轻点左键，双指轻点右键。双指滑动和捏合用于控制远端应用。",
  screenTrackpadHelp: "单指移动光标，轻点左键。直接在桌面画面上双指捏合可调整画面大小。",
  desktopOccupied: "远程桌面正在被占用", desktopReplaced: "远程桌面已在其他会话连接",
  desktopOccupiedHint: "可点击「抢占连接」在当前窗口继续使用，桌面中已打开的应用不会关闭。",
  desktopControllerHint: "其他控制端正在连接，请先断开该连接，再在此重新连接。",
  takeoverConfirmation: "当前远程桌面正在被另一个设备或会话占用，是否抢占连接？点击确定后，原会话的远程连接将断开，当前窗口将重新连接，桌面中已打开的应用保持运行。",
  takeoverDesktop: "抢占连接", confirmTakeover: "确定", cancelTakeover: "取消", reconnectDesktop: "重新连接",
  desktopNotConnected: "桌面尚未连接",

  pictureSize: "画面缩放", customResolution: "自定义分辨率…", moreDisplaySettings: "显示设置…",
  keyboardMenu: "键盘", clipboardMenu: "剪贴板", releaseCapture: "释放键盘捕获", keyboardHelpTitle: "键盘使用帮助…", exitFullscreen: "退出全屏",
  about: "关于", aboutDescription: "保障您的隐私和数据安全。", developmentBuild: "开发版本", license: "许可证", projectRepository: "源代码", releaseNotes: "版本记录", reportIssue: "反馈问题",
  viewerRate: "控制端", screenRate: "屏幕", frameMeterHint: "浏览器帧率最高显示 120 FPS，屏幕刷新率按浏览器刷新间隔估算。视频更新单独统计。",
  toolbar: "会话工具栏", displayMenu: "显示", connectionInfo: "连接信息", dismissMenu: "关闭菜单", closeSettings: "关闭设置",
  autoCodec: "自动 · H.265 优先", encoderBackend: "硬件编码器", softwareEncoding: "软件编码（OpenH264）",
  streamSettings: "视频与传输", videoCodec: "视频编码", streamStrategy: "传输策略", automatic: "自动", lowLatency: "低延迟优先", smooth: "流畅优先", qualityFirst: "清晰优先",
  streamHelp: "H.265 不可用时改用 H.264，仍不可用时使用 JPEG。回退只影响本次连接。",
  title: "远程桌面", viewport: "远程桌面视口", canvas: "远程桌面，聚焦此处发送键盘和鼠标输入。",
  open: "打开桌面工具栏", close: "收起桌面工具栏", fit: "适应窗口", actual: "原始大小", fullscreen: "全屏", audioOn: "开启声音", audioOff: "关闭声音",
  clipboard: "文字与剪贴板", settings: "设置", source: "桌面来源", monitor: "显示器",
  restoreDisplay: "恢复本机原分辨率", fitHint: "“适应窗口”会临时调整被控机屏幕。选择“原始大小”或断开连接可恢复原分辨率。",
  keyboard: "键盘与组合键", capture: "全屏捕获键盘", chord: "发送任意组合键到远程", mainKey: "主键", sendChord: "发送组合键",
  remoteInput: "使用远端输入法", keyboardHelp: "PC 默认使用远端输入法，取消勾选后可在本地选词。手机和平板的系统键盘默认使用本地输入法，屏幕全键盘直接发送按键。Ctrl+Alt+Shift+Esc 释放键盘捕获。",
  resolution: "画面与分辨率", width: "宽", height: "高", resize: "调整分辨率",
  dropUpload:"松开后上传到远端下载目录", uploadFiles: "上传文件到下载目录…", uploadDirectory: "上传文件夹到下载目录…",
  input: "文字输入 / 剪贴板", sendText: "发送文字", getClipboard: "读取远程剪贴板", setClipboard: "写入远程剪贴板", pasteLocal: "粘贴本地文字或图片",
  preferences: "外观与语言", language: "语言", theme: "主题", system: "跟随系统", browser: "跟随浏览器", light: "浅色", dark: "深色",
  version: "软件版本", waiting: "等待画面", connecting: "正在连接，身份验证使用浏览器登录对话框。",
  drag: "拖动到屏幕任意边缘；Alt+方向键也可调整工具栏位置。", physicalResize: "物理桌面不支持在此更改显示器分辨率。",
  mobileInput: "远程桌面键盘输入", mobileShortcuts: "桌面快捷键", mobileRow1: "键盘与导航", mobileRow2: "组合键与符号", mobileMenu: "桌面菜单", mobileHome: "返回首页",
  mobileLightOSHome: "返回 LightOS 首页", mobileRemoteHome: "返回懒猫远程",
  showKeyboard: "展开键盘", hideKeyboard: "收起键盘", stickyKey: "粘滞 {{key}}", arrowUp: "向上", arrowDown: "向下", arrowLeft: "向左", arrowRight: "向右", backspace: "退格",
  touchHelp: "点按点击，单指拖动，长按右键，双指滚动。使用第一行最左侧的键盘按钮展开或收起键盘；高亮的修饰键作用于下一次按键。",
};

const clientPairs: [string, string][] = [
  ["Clipboard image pasted.", "图片已粘贴到远程桌面。"],
  ["Show keyboard", "展开键盘"], ["Hide keyboard", "收起键盘"],
  ["Scene desktop", "桌面"], ["Scene detail", "细节"], ["Scene motion", "动态画面"], ["Scene scroll", "滚动"],
  ["Desktop pixels", "桌面像素"], ["Display area", "显示区域"], ["Drawn", "绘制"],
  ["Display aspect mismatch, showing the full desktop", "屏幕比例不匹配，已完整等比显示"],
  ["Source below display pixel density", "桌面分辨率低于当前显示区域的像素需求"],
  ["Video smaller than source", "视频尺寸低于桌面分辨率"],
  ["Hardware decode preferred", "硬解优先"], ["Software decode fallback", "软解回退"], ["Browser decoder selection", "浏览器自动选择解码"], ["Actual decoder unknown", "实际解码器未知"],
  ["Local input method active", "使用本地输入法"],
  ["Local input method active. Fullscreen shortcut capture requested.", "使用本地输入法，已请求捕获全屏快捷键。"],
  ["Requested full keyboard capture. Ctrl+Alt+Shift+Esc releases capture.", "已请求捕获所有可用按键。Ctrl+Alt+Shift+Esc 释放捕获并打开工具栏。"],
  ["Encode", "编码"], ["Socket send", "连接发送"], ["Decode wait", "解码等待"],
  ["Captured", "采集"], ["Sampled", "采样"], ["Decoded", "解码"], ["Visible refresh", "可见刷新"],
  ["Hardware encoder", "硬编"], ["Software encoder", "软编"], ["Limit", "上限"], ["Estimate", "估算"],
  ["Loss", "丢包"], ["Retransmissions", "重传"], ["Jitter", "抖动"], ["Browser freezes", "浏览器冻结次数"],
  ["Dropped frames", "丢帧"], ["A/V offset", "音视频播放时差"], ["Input transport", "输入通道"],
  ["Likely power efficient", "预估节能"], ["Unlikely power efficient", "预估非节能"],
  ["Power efficient", "节能解码"], ["Not power efficient", "非节能解码"], ["Acceleration unknown", "加速未知"],
  ["Decoder unknown", "解码器未知"], ["No decoded frames this interval", "本周期无解码输出"],
  ["No new video frames this interval", "本周期画面无更新"], ["Video idle", "视频暂无更新"],
  ["Capture work", "采集处理"], ["Queue", "排队"], ["Next refresh", "等待刷新"],
  ["Current desktop", "当前桌面"],
  ["This display could not switch modes. The whole desktop is visible, with margins if needed.", "系统未接受目标尺寸，已等比显示完整桌面，边缘可能留空"],
  ["Could not change the display resolution. Requested the original resolution.", "无法调整桌面，已请求恢复原分辨率"],
  ["Temporarily resize the local desktop. Restored on disconnect.", "临时调整本机桌面，断开后恢复"],
  ["This display cannot use the requested size or layout", "当前显示器不支持请求的尺寸或布局"],
  ["Audio", "音频"], ["Buffer", "缓冲"], ["Underruns", "欠载次数"], ["Dropped samples", "丢弃采样数"],
  ["Audio unavailable: Audio playback did not start; tap audio to retry.", "音频未能启动，请点击声音按钮重试。"],
  ["Audio unavailable: Audio playback is paused; tap audio to retry.", "音频播放已暂停，请点击声音按钮重试。"],
  ["Audio unavailable: Audio connection stopped; click to retry.", "音频不可用：音频连接已断开，点击声音按钮重试。"],
  ["Connecting", "正在连接"], ["Waiting for desktop", "等待桌面就绪"], ["Disconnected", "已断开"], ["Connected", "已连接"],
  ["Waiting for video", "等待画面"], ["Release keyboard capture", "释放键盘捕获"], ["Capture keyboard in fullscreen", "全屏捕获键盘"],
  ["Fit window", "适应窗口"], ["Actual size · 1:1 pixels", "原始大小 · 按设定分辨率 1:1 显示"], ["Fullscreen · Ctrl+Alt+Shift+Esc releases capture", "全屏 · Ctrl+Alt+Shift+Esc 释放键盘"],
  ["Enable the signed MttVDD virtual display driver to use this feature.", "需要启用已签名的 MttVDD 虚拟显示驱动"],
  ["No physical display detected", "未检测到物理显示器"],
  ["This version of macOS does not support a virtual primary display.", "当前 macOS 不支持虚拟主屏"],
  ["Cannot determine the display layout. Refresh and try again.", "无法确认当前显示配置，请刷新后重试"],
  ["Virtual desktop", "虚拟桌面"], ["Physical desktop", "物理桌面"], ["Desktop unavailable", "桌面不可用"],
  ["No keyboard capture. Try fullscreen capture or send a shortcut below for keys intercepted by your system.", "未捕获键盘。全屏可尝试捕获；系统拦截的按键可通过通用组合键发送器发送。"],
  ["Keyboard capture is unsupported. Use the shortcut sender below for system-intercepted keys.", "浏览器不支持键盘捕获。系统截走的组合键可用下方通用发送器发送。"],
  ["All available keys requested. System-reserved keys may still be intercepted. Ctrl+Alt+Shift+Esc releases capture and opens tools.", "已请求捕获所有可用按键。部分系统快捷键仍可能被本机拦截。Ctrl+Alt+Shift+Esc 释放捕获并打开工具栏。"],
  ["Keyboard capture denied. Check browser permissions or use the shortcut sender below.", "键盘捕获被拒绝，请检查浏览器权限或使用下方通用发送器。"],
  ["Connection is too slow; reconnecting to release input safely.", "连接过慢，正在重新连接以安全释放输入。"],
  ["Waiting for network", "等待网络恢复"],
  ["Connection stopped responding; reconnecting.", "连接长时间无响应，正在重新连接。"],
  ["Remote desktop is connected in another window.", "远程桌面已在其他窗口连接。"],
  ["Another window is using the remote desktop.", "已有窗口正在使用远程桌面。"],
  ["Another controller is using the remote desktop. Disconnect it before reconnecting.", "其他控制端正在使用远程桌面，请先断开该连接再重新连接。"],
  ["Input release failed. Restart the remote desktop service before reconnecting.", "键鼠控制未能安全释放，请重启远程桌面服务后重新连接。"],
  ["Could not release the previous connection. Try again or restart the remote desktop service.", "未能释放原有连接，请重试或重启远程桌面服务。"],
  ["Connection close timed out; retrying.", "连接关闭超时，正在重试。"],
  ["Desktop readiness timed out; reconnecting.", "桌面就绪超时，正在重新连接。"],
  ["Desktop initialization timed out. Reconnect to try again.", "桌面初始化超时，请手动重新连接。"],
  ["Desktop initialization stopped. Reconnect to try again.", "桌面初始化已中断，请手动重新连接。"],
  ["Previous connection did not close within 3 seconds. Reconnect or select another desktop.", "旧连接在 3 秒内未完成关闭，请重新连接或选择其他桌面。"],
  ["Desktop connection failed.", "桌面连接失败。"],
  ["Remote access is unavailable. Check your sign-in and device permissions.", "请检查登录状态和设备的远程访问权限。"],
  ["Connected; waiting for server readiness.", "连接已建立，等待服务就绪。"],
  ["Connection failed. Check browser authentication, server availability, or another active controller.", "连接失败，请检查浏览器身份验证、服务状态或是否有其他控制端。"],
  ["Invalid server JSON.", "服务返回了无效的 JSON。"], ["Server supplied an invalid desktop size.", "服务返回了无效的桌面尺寸。"],
  ["Desktop ready. Audio is on.", "桌面已就绪，声音已开启。"], ["Desktop ready. Audio is off until enabled.", "桌面已就绪，点击声音按钮开启音频。"], ["Desktop ready. Server audio is unavailable.", "桌面已就绪，服务音频不可用。"],
  ["Remote clipboard loaded into the text box.", "已将远程剪贴板内容载入文字框。"],
  ["Server supplied invalid JPEG dimensions.", "服务返回了无效的 JPEG 尺寸。"], ["Could not decode a desktop JPEG frame.", "无法解码桌面 JPEG 画面。"],
  ["H.264 is unavailable; using compatible JPEG video.", "H.264 不可用，使用兼容的 JPEG 视频。"],
  ["Text sent.", "文字已发送。"], ["Shortcut sent to the remote desktop.", "组合键已发送到远程桌面。"],
  ["Resolution must be 320–3840 × 200–2160 whole pixels.", "分辨率须为 320–3840 × 200–2160 范围内的整数。"],
  ["Resize requested; waiting for the server.", "已请求调整分辨率，等待服务响应。"], ["Remote clipboard update requested.", "已请求更新远程剪贴板。"],
  ["Clipboard access denied or unavailable. Paste into the text box instead.", "剪贴板访问被拒绝或不可用，请粘贴到文字框。"],
  ["Canvas rendering is unavailable in this browser.", "此浏览器不支持 Canvas 渲染。"],
  ["Enable audio", "开启声音"], ["Mute audio", "关闭声音"], ["Disconnect", "断开连接"], ["Reconnect", "重新连接"],
  ["Fullscreen", "全屏"], ["Exit fullscreen", "退出全屏"], ["Open desktop tools", "打开桌面工具栏"], ["Close desktop tools", "收起桌面工具栏"],
  ["Resize virtual desktop", "调整虚拟桌面分辨率"], ["Physical monitor resolution cannot be changed here", "物理桌面不支持更改显示器分辨率"],
  ["Desktop locked or temporarily unavailable.", "桌面已锁定或暂时不可用。"],
  ["Enter your password on the system lock screen to unlock.", "在系统锁屏界面输入密码以解锁。"],
  ["Monitor disconnected. Select an available display.", "显示器已断开，请选择可用的显示器。"],
  ["Choose a physical monitor", "选择一块物理显示器"],
];

export function translateClient(text: string): string {
  const pair = clientPairs.find(([english, chinese]) => text === english || text === chinese);
  const chinese = i18n.language.startsWith("zh");
  if (pair) return pair[chinese ? 1 : 0];
  for (const [prefix, chinesePrefix] of [["Server: ", "服务端："], ["Could not connect: ", "无法连接："], ["Audio unavailable: ", "音频不可用："], ["Fullscreen unavailable: ", "全屏不可用："], ["Keyboard capture unavailable: ", "键盘捕获不可用："]]) {
    if (text.startsWith(prefix)) return (chinese ? chinesePrefix : prefix) + translateClient(text.slice(prefix.length));
  }
  if (chinese) return text
    .replace(/^Automatic reconnect stopped after two retries\. /, "自动重连已尝试两次并停止。")
    .replace(/^Reconnecting in (.+)s$/, "$1 秒后重连")
    .replace(/^Could not connect: /, "无法连接：")
    .replace(/^Audio unavailable: /, "音频不可用：")
    .replace(/^Fullscreen unavailable: /, "全屏不可用：")
    .replace(/^Server: /, "服务端：")
    .replace(/^Text is too large \(maximum (.+) KiB UTF-8\)\.$/, "文字过长（最多 $1 KiB UTF-8）。");
  return text.replaceAll("未发现当前用户的物理 Wayland 会话；请先登录本机桌面", "No physical Wayland session found for this user; sign in on the host desktop first")
    .replaceAll("发现多个 Wayland 会话；请用 --physical-wayland-socket 指定物理桌面", "Multiple Wayland sessions found; configure --physical-wayland-socket")
    .replaceAll("服务以外部桌面模式启动", "Service started in external desktop mode")
    .replaceAll("虚拟桌面", "Virtual desktop").replaceAll("物理桌面", "Physical desktop")
    .replaceAll("已连接", "Connected to ").replaceAll("正在连接", "Connecting to ").replaceAll("已选择", "Selected ")
    .replaceAll("尚未确认", "not yet confirmed").replaceAll("尚未连接", "not connected")
    .replaceAll("连接超时，可切回虚拟桌面", " connection timed out; switch back to Virtual desktop")
    .replaceAll("连接失败，请检查会话是否可用，或切回虚拟桌面", " connection failed; check the session or switch to Virtual desktop")
    .replaceAll("列表已刷新，当前连接尚未确认", "List refreshed; connection not yet confirmed")
    .replaceAll("刷新失败：", "Refresh failed: ").replaceAll("仍可切回虚拟桌面", "You can switch back to Virtual desktop")
    .replaceAll("适应窗口：", "Fit window: ").replaceAll("缩放", "scale").replaceAll("位置", "position")
    .replaceAll("不可用", "unavailable").replaceAll("切换桌面来源", "Switch desktop source").replaceAll("超时", "timeout")
    .replaceAll("。", ". ").replaceAll("；", "; ").replaceAll("，", ", ").replaceAll("：", ": ");
}

void i18n.use(initReactI18next).init({
  resources: { en: { translation: en }, zh: { translation: zh } },
  lng: resolveLanguage(readPreference(languageKey, languages, "system"), navigator.languages ?? [navigator.language]),
  fallbackLng: "en",
  initAsync: false,
  interpolation: { escapeValue: false },
});

export default i18n;
