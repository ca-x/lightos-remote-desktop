# Windows 采集与 DXGI 纹理直送

默认继续使用 Windows Graphics Capture。已授权的普通桌面可显式设置 `LIGHTOS_REMOTE_DESKTOP_WINDOWS_CAPTURE=dxgi` 试用桌面复制。选择的显示器必须匹配，锁屏不走此路径。旋转、初始化失败、首帧超时或读取失败时按会话和输出身份重新检查后走 WGC。保留首帧，过滤仅移动光标的更新。参见 [Microsoft 桌面复制说明](https://learn.microsoft.com/en-us/windows/win32/direct3ddxgi/desktop-dup-api)。

DXGI 的 BGRA 纹理可通过 D3D11 共享槽直接交给 NVENC。软件及 JPEG 路径保留颜色转换。

## Windows 11 实测

RTX 3060 Laptop，Edge，H.264 NVENC，物理屏 2560 × 1440，180 Hz，120 FPS 上限。滚动测试窗口每次采样 11 秒，按浏览器绘制新帧的刷新回调计数。

| 采集 | WebRTC | WebSocket | 记录 |
| --- | ---: | ---: | --- |
| WGC | 68.2 | 88.8 | wm96h / wm96j |
| DXGI | 67.0 | 80.6 | wd102h / wd102j |

增加显示器身份复查后 wd103h 为 66.2 FPS。没有测出切换默认采集的收益。wd102a、wd102v、wd103a、wd103v 覆盖物理 2560 × 1440、虚拟 3840 × 2160 及虚拟 3024 × 1964。四边均完整，每次四角按下与释放成对，测试圆宽高差最多 1 像素，细线对比度为 210。验证过红蓝色块。未注入驱动故障。

macOS 宿主 114 项测试通过。Windows 交叉链接成功，运行文件从 17,352,704 增至 17,396,736 字节。链接器报告运行库缺少调试符号 LNK4099。
