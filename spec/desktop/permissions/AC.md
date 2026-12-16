# 场景 1：首次启动请求缺少的权限
ID: SC-REQUESTS-MISSING-MACOS-PERMISSIONS
Profile: draft
Gate: required
Given macOS 用户运行独立控制程序并已登录微服，在已解锁的 GUI 会话中从懒猫远程开启桌面，屏幕录制或辅助功能尚未授权
When 客户端准备启动被控运行程序
Then 系统向用户请求缺少的权限，设备卡片显示对应授权状态，系统提示在被控设备上出现
When 用户在被控设备上完成授权
Then 远程桌面自动重试启动，授权前不会接受桌面控制

# 场景 2：拒绝授权或关闭功能不反复弹窗
ID: SC-RESPECTS-MACOS-PERMISSION-DECISIONS
Profile: draft
Gate: required
Given 用户在本次客户端启动中已收到系统授权请求，并拒绝或暂未完成授权
When 定时状态刷新和重连发生
Then 系统授权请求不会被重复弹出，用户可以从设备卡片主动重新申请权限
When 用户关闭远程桌面
Then 等待中的授权操作被取消，远程桌面保持停止，迟到的授权结果不会重新启用它

# 场景 3：可见的管理页跟踪 Mac 授权
ID: SC-REFRESH-MACOS-PERMISSIONS-WHILE-VISIBLE
Profile: draft
Gate: required
Given 在线 Mac 已安装远程桌面运行时，屏幕录制和辅助功能均未授权
When 用户从可见的管理页点击请求设备权限
Then 运行时先请求屏幕录制，在该项获准后再请求键鼠控制，卡片提示两项权限都需要批准
And 再次申请尚未批准的权限时，系统直接打开对应的隐私设置页，已批准的项目无需重复申请
When 用户在系统设置中逐项授权，然后撤销其中一项
Then 两项均批准时显示权限已批准，撤销任一项后显示权限未批准并恢复请求入口
When 用户隐藏管理页后重新打开
Then 隐藏期间停止管理页的授权检查，恢复可见后读取最新权限状态

# 场景 4：从设备卡片更新已授权的 Windows 锁屏服务
ID: SC-WINDOWS-LOCK-SERVICE-UPDATE
Profile: draft
Gate: required
Given Windows 当前账户已批准锁屏访问，仍运行需要更新的服务
When 更新远程桌面程序并刷新设备卡片
Then 保留已有授权并显示服务需要更新，普通刷新和连接不会发起本机安装
And 若设备处于锁屏状态则提示解锁后更新，不把更新提示视为已成功解锁
When 设备解锁后用户主动请求更新，并在本机同意更新及系统要求的管理员确认
Then 更新成功后提示消失，原有访问授权仍有效，随后只更新查看器不重复申请
And 若用户取消则保留原服务和重试入口，不自动重复弹窗
