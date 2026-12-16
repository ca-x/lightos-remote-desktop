# Windows 锁屏授权与实际可用性

Windows 11 已登录物理桌面进入锁屏，现有 0.1.1 服务仍在运行，但没有提供当前会话的锁屏界面。原连接报告不可用，重新进入报 0x80070002。该设备的实际锁屏解锁测试未通过。

设备诊断先检查原有授权，再对该会话的辅助服务做只读就绪检查。正在处理已有请求与端点缺失分开处理，原有身份校验和会话检查不变。服务未就绪时保留已授权状态，管理器提示稍后重试或在本机解锁。新连接允许辅助程序在 2.6 秒内启动，期间不缓存输入。检查依据见 [Microsoft WaitNamedPipeW 接口](https://learn.microsoft.com/en-us/windows/win32/api/namedpipeapi/nf-namedpipeapi-waitnamedpipew)。

同机同一锁定状态原程序返回 can_start=true、lock_screen_ready。新程序返回 can_start=false、session_locked，lock_screen_authorized 仍为 true，无需重复申请。实测连接等待 2657 ms 后给出明确原因，未发送桌面帧。测试结束后仅留下原 2560 × 1440、180 Hz 物理屏，未替换、重启或改动现有系统服务。Windows 发布构建、管理器脚本语法及两个 Go 包构建通过，Go 包没有测试。

本提交修复就绪状态误报，尚需验证辅助服务恢复后的真实解锁。单独回退将恢复旧版仅检查服务状态的诊断。
