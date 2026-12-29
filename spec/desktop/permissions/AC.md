# 场景 1：首次启动请求缺少的权限
ID: SC-REQUESTS-MISSING-MACOS-PERMISSIONS
Profile: draft
Gate: required
Given macOS 用户运行独立控制程序并已登录微服，在已解锁的 GUI 会话中从懒猫远程开启桌面，屏幕录制或辅助功能尚未授权
When 客户端准备启动被控运行程序
Then 被控设备显示缺少权限的系统提示，设备卡片提示所需权限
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
Given 在线 Mac 已安装远程桌面且无需更新，屏幕录制和辅助功能均未授权
When 用户从可见的管理页点击请求设备权限
Then 运行时先请求屏幕录制，在该项获准后再请求键鼠控制，卡片提示两项权限都需要批准
And 再次申请尚未批准的权限时，系统直接打开对应的隐私设置页，已批准的项目无需重复申请
When 用户在系统设置中批准两项权限
Then 版本右侧的权限申请入口自动隐藏
When 用户撤销其中一项
Then 卡片恢复“请求设备权限”入口，不增加权限状态行
When 用户隐藏管理页后重新打开
Then 隐藏期间停止管理页的授权检查，恢复可见后读取最新权限状态

# 场景 4：普通 Windows 桌面不等待锁屏访问授权
ID: SC-WINDOWS-LOCK-SERVICE-UPDATE
Profile: draft
Gate: required
Given Windows 已解锁且允许连接普通桌面，但尚未批准锁屏访问
When 用户安装或更新远程桌面后点击进入桌面
Then 不因锁屏访问要求管理员确认，也不展示等待提示，用户直接看到普通桌面
Given Windows 当前账户已批准锁屏访问，服务暂时停止或 Windows 重启
When 远程桌面尝试恢复已批准的锁屏访问
Then 不重新申请授权；锁屏时不能连接且无法恢复时提示在被控电脑上解锁

Given 当前账号已为这台 Windows 电脑和微服授权锁屏访问与 UAC 远控
When 用户连续更新微服应用、PC 运行时并再次连接
Then 连接使用新版界面，兼容服务保留已有授权，管理页不要求重新申请设备权限，电脑不因常规更新弹出管理员确认
When 支持可信更新的系统服务收到同一发布者签名的新版本
Then 空闲时完成升级并保留授权，签名不符则拒绝安装，新服务无法启动则恢复原服务
When 用户主动撤销远控授权后再次更新
Then 不恢复已撤销的受保护桌面访问

# 场景 5：按 Windows 本机策略请求安全选项
ID: SC-WINDOWS-SECURITY-OPTIONS
Profile: draft
Gate: required
Given 当前 Windows 用户已授权远程控制，观看者持有控制权且系统允许已授权的服务请求安全选项
When 观看者主动发送 Ctrl+Alt+Del
Then 只向 Windows 请求一次安全选项，不自动操作后续界面
When 系统策略不允许或缺少服务权限时再次请求
Then 观看者看到无法请求的原因，仍能继续操作原桌面，系统策略保持不变
And 旧控制者的请求在交接后不会执行

# 场景 6：未授权的远端无法查看或操作 Windows 提权窗口
ID: SC-WINDOWS-LOCAL-CONSENT
Profile: draft
Gate: required
Given Windows 用户已允许远程控制，但被控端管理员未开启 UAC 远控，包括只开启了锁屏访问的设备
When Windows 显示 UAC 确认窗口
Then 远端不能看到该窗口，也不能确认或取消提权
When 本机用户完成决定并返回原桌面
Then 当前授权仍有效时恢复远程控制，不重放确认期间的输入

# 场景 7：授权控制者可操作 Windows 原生提权窗口
ID: SC-WINDOWS-AUTHORIZED-REMOTE-ELEVATION-CONSENT
Profile: draft
Gate: required
Given 被控端管理员已在本机单独开启 UAC 远控，且远端用户持有当前连接的控制权
When Windows 在被控端显示 UAC 窗口
Then 控制者可在同一连接中看到并选择同意或取消
And Windows 要求管理员凭据时，由控制者在原生提示中手动输入，远程桌面不记录凭据、不保存弹窗为设备预览
When 控制权失效或窗口关闭
Then 旧控制者不能再操作该弹窗，未执行的输入不会重放到任何桌面；窗口关闭且当前授权仍有效时，同一连接恢复原桌面
