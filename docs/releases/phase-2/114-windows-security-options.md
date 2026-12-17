# 按本机策略请求 Windows 安全选项

按已确认的 [权限边界](../../../spec/desktop/permissions/REQ.md)，当前 Windows 桌面可从键盘菜单或组合键发送器请求 Ctrl+Alt+Del。仅在控制权、会话和桌面仍然有效且系统明确允许服务调用时，向已授权服务提交一次操作。服务重新检查策略、账户和当前会话。旧服务在策略未开启时继续负责原有锁屏访问。此功能不写注册表，不改服务权限，不重试操作，不代替本机用户确认 UAC。

Windows 通过 [系统登录策略](https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-admx-winlogon#softwaresasgeneration) 控制可调用方。[SendSAS](https://learn.microsoft.com/en-us/windows/win32/api/sas/nf-sas-sendsas) 没有界面成功与否的返回值，因此只能提示请求已提交。安全桌面保持原有会话检查。普通桌面另检查前台窗口归属，遇到系统提权确认或无法验证的前台进程时暂停，恢复走原会话边界。没有向服务增加普通远程输入能力。

## 实机证据

Windows 11、Edge 159、物理 2560 × 1440，系统未配置服务发送安全序列，管理员提权没有确认窗口。第一次实测发现服务端反馈未送达浏览器，修正后在 WebRTC 与 WebSocket 各点一次真实菜单，均显示「Windows 系统策略不允许远程发送 Ctrl+Alt+Del。」每轮一条请求和一条拒绝，普通按键和组合键计数均为零，控制连接未关闭。提示在 1280 × 720 视口内完整显示。测试前后策略一致。

ws224a/b 各收到 24 对正常按下与释放，反馈中位数 43.7 / 42.7 ms，P95 为 54.1 / 53.5 ms，仍超过目标。wm224p/s 滚动为 84.3 / 88.8 FPS。Mac 工作区 114 项、Windows 原生 37 项、前端 127 + 82 项、规格与改动文件格式检查通过。

系统策略允许时的安全选项界面、不同服务权限和真实 UAC 弹窗仍未验证。没有为测试放宽系统策略或更换已安装的 .39 服务。
