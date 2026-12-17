# Mac 与 Windows 五组验收记录

## 点击和打开画面

按[点击分布](./118-input-response-reference.md)记录响应，无严格小于 50 ms 的要求。单机热连接见[第 102 阶段](./102-mac-single-screen.md)。生产入口还要经过设备服务、网络、授权和窗口创建。12 月 17 日通过微服的真实设备卡片进入 test.43，均已授权。以下数值为点击到浏览器可见四边标记的毫秒数，按页面是否需发起设备启动请求分组。每台各 7 个新窗口。

|被控端、可用区域|新启动桌面|已有桌面|冷 / 热中位|首次点击到变色|
|---|---|---|---|---|
|M4，1920 × 1080，1 倍|1064、948、982、897|649、614、632|965 / 632|256–312|
|RTX 3060，1280 × 720，2 倍|1731、1664、1699、3049|915、815、898|1715 / 898|115–439|

14 次都在首次采样发现四边标记时达到目标，Mac 1920 × 1080，Windows 2560 × 1440。画布从 (0,0) 开始且与可用区重合，全部收到变色，每个窗口均只建立一次连接。Mac 稳定后为 VideoToolbox WebRTC，Windows 为 NVENC WebSocket。Windows 最慢一轮从点击到发起连接 2163 ms，连接打开 2673 ms、就绪 2949 ms、接收首包视频 3032 ms、解码完成 3040 ms、首次绘制 3049 ms。没有证据把全部等待归因于解码。生产网络未达到热启动中位 500 ms。分段和点击数据在本地 production-43.json。

## 交互、恢复与体积

- [原窗口恢复](./121-desktop-restart.md)、[断网与接管](./120-reconnect-privacy.md)、[Windows 唤醒](./117-windows-wake-console.md)和[系统策略](./114-windows-security-options.md)分别记录。没有改变 UAC 或安全选项策略。
- [拖动和滚动](./98-precision-wheel.md)、[Windows 虚拟屏和边缘](./95-flipped-display-menu.md)、[Mac 虚拟屏](./102-mac-single-screen.md)、[异常退出](./85-primary-owner-exit.md)、[移动全键盘](./99-touch-keycaps.md)、[首次选词](./100-macos-ime-activation.md)、[文件进度](./12-upload-layout.md)、[Mac 剪贴板](./66-mac-rich-image.md)与[Windows 剪贴板](./68-windows-richedit-clipboard.md)有分项实测。移动键盘包括[Android 模拟器](./82-mobile-ime-viewport.md)与[iOS 模拟器](./83-safari-ime.md)。以上为分阶段结果，不表示每版都重跑全部项目。
- [音画时钟](./86-mac-audio-clock.md)、[动态内容](./97-native-scene-feedback.md)、[高分辨率](./112-uhd-keyframe-pacing.md)、[双端硬件证据](./115-decoder-evidence.md)、[静态刷新读数](./116-refresh-and-input-validation.md)和[同机对照](./122-windows-tailremote.md)按实际口径分列。对照滚动仍有差距，不能用刷新率代替有效更新率。
- test.43 四种运行包压缩字节为 macOS arm64 6,479,049、macOS x64 7,085,237、Windows 6,942,763、Linux x64 11,814,058。完整 LPK 51,609,600 字节，SHA-256 `57f1542fa6a26a867cacaf4eb684da0ca4bbb4c189e3603063f3987001de1882`。相对 test.36 减少 972,800 字节。
- 单列未覆盖的 Intel/AMD Windows 编码、第二块实体屏与实际拔线、手机与外接键盘真机、系统隐私权限撤销、整机 Mac 深睡、注销或更换用户。Mac 测试时出现的系统录屏提醒未由测试程序确认或关闭，最近两次更新前后计数均为 18。
