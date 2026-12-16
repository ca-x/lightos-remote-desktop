# Windows 实机采集与纹理提交

Windows Graphics Capture 在已协商 NVENC 且不缩放时使用可复用的 GPU 表面。采集回调内完成快照，编码子进程消费期间不覆盖该帧。初始 JPEG、尺寸不一致、其他后端或无法获得共享表面时均保留 CPU 兼容路径。需要旧帧做兼容输出时按需读回。新增 native_buffer_fps，只有实际接受并提交原生像素的编码帧才计入，区分硬编和硬编前的传递方式。

Windows 11 RTX 3060 Laptop，物理桌面 2560 × 1440。Mac Brave 1280 × 720、DPR 2 经测试用 SSH 转发连接，首个 JPEG 和 NVENC H.264 正常显示。WebRTC 在此转发环境超时，WebSocket 持续送帧，13 秒内收到 347 个视频包，未断线。稳定阶段每秒约 28–32 帧，原生缓冲区计数与编码计数一致。另在 Windows 本机 Edge 验证 WebRTC NVENC。分辨率切换中的点击和目标帧率仍需单独验证，未覆盖双显卡、AMD 或 Intel 编码器。

Windows release 交叉编译和本机 Rust 回归通过。还原本提交可切回捕获线程读回及共享内存传递，保留子进程纹理接口。
