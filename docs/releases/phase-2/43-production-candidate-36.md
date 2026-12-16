# 懒猫远程 0.1.2-test.36 生产环境测试包

包含 [静态会话尺寸切换](42-idle-hyprland-resize.md)、[Wayland 硬件编码](41-wayland-vaapi.md)、[浏览器计时](39-viewer-startup-marks.md)、[实时帧率](37-viewer-cadence.md) 和 [Windows 锁屏服务候选修复](36-windows-login-transport.md)。部署管理程序后需要分别核对已安装的客户端与容器程序。预先保留 test.35 和 LightOS 0.3.78-test.31 回退包。

| 文件 | 字节 |
| --- | ---: |
| 懒猫远程 LPK | 52,582,400 |
| macOS arm64 运行包 | 7,008,349 |
| macOS x64 运行包 | 7,631,917 |
| Windows x64 运行包 | 6,888,318 |
| Linux x86_64 运行包 | 11,789,663 |

懒猫远程 LPK 的 SHA-256 为 `2ab918524b1642e23bd9c37a315984b4ed4530b1e67448c242ef99980bc56292`。供 LightOS 复用的 Linux 主程序 SHA-256 为 `710931613e2a491ae5d9bb49d8b4694c8219daa8dc5d9688abf88bcb9e1807cc`。

四个架构均通过打包检查，Mac Rust 113 项、Node 127 项、Vitest 82 项通过。线上对照以从设备卡片打开至出现有效画面为准，单独记录达到目标尺寸的时间。Windows 解锁、满负载性能和 24 小时稳定性尚未完成验收。
