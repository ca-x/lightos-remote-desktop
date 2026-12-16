# GNOME 50 虚拟桌面分辨率与系统缩放

## 适用范围

Ubuntu 生产实例原先固定为 1920 × 1080。确认其实际运行 GNOME Shell 50.1、Mutter devkit 和服务专用 Weston kiosk。[GNOME 的可变窗口](https://raw.githubusercontent.com/GNOME/mutter/50.1/mdk/mdk-monitor.c)将窗口分配尺寸传给 [Mutter devkit 的输出流](https://raw.githubusercontent.com/GNOME/mutter/50.1/mdk/mdk-stream.c)。在该实例上，外层窗口变化后约 47–55 毫秒，Mutter 报告的新像素尺寸也跟着变化。

新启动器仅在 GNOME 50 及以后、独立 Weston 会话时启用。要求单个已确认的虚拟输出、系统允许配置和已安装的尺寸工具。等同名输出实际采用目标像素后，才通过 Mutter 的临时配置设置缩放。缩放相同则跳过，像素相同也不重复调整外层窗口。GNOME 49、旧启动器、授权范围外的桌面均保持原行为。

## 验证

临时测试程序调用本次 Linux display-control 库和尺寸脚本，对无远端控制连接的真实 Ubuntu 虚拟桌面执行调整。每次复核 Mutter 输出和缩放。2560 × 1440 @ 2 用时 665 毫秒，恢复 1920 × 1080 @ 1 用时 312 毫秒，竖屏 1440 × 1800 @ 1.5 用时 126 毫秒，再次恢复用时 183 毫秒。Linux 显示控制包常规测试 32 项通过。此项只验证显示控制，升级后仍需核验产品窗口、视频像素和点击位置。
