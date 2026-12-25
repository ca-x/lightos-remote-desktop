# 场景 1：切换后得到目标桌面
ID: SC-SWITCH-TO-TARGET-DESKTOP
Profile: draft
Gate: required
Given 用户连接了虚拟桌面且本机物理桌面可用
When 用户切换到物理桌面，再切回虚拟桌面
Then 每次切换完成后显示所选桌面的画面
And 虚拟桌面原有应用继续运行

# 同一账号在其他控制端恢复该设备的桌面来源
ID: SC-DESKTOP-SOURCE-PREFERENCE
Profile: draft
Gate: required
Given 同一微服账号可以连接两台同时支持物理与虚拟桌面的设备
When 先在一台设备切换到虚拟桌面，再在另一台设备选择物理桌面
Then 每台设备的画面和输入均对应选中的桌面，切换时旧画面不可操作
When 重新打开窗口或换一台控制端访问
Then 分别连接上次成功选择的桌面，其他账号的选择不受影响
And 切换失败或临时无屏回退不会覆盖上次成功的选择

# 远程访问时让本机显示器待机
ID: SC-DESKTOP-MONITOR-STANDBY
Profile: draft
Gate: required
Given 被控机支持虚拟桌面与显示器待机，初次连接时该选项关闭
When 用户开启“远程访问时关闭显示器”并获得控制权
Then 亮屏的显示器可以进入待机，已待机的显示器保持待机，远程画面和键鼠仍可使用
And 再次访问该设备沿用开关状态，不改变原先保存的桌面来源
When 关闭选项或结束会话
Then 释放本次临时接管的显示布局，关闭选项后优先返回原先选择的桌面
And 在 Mac 和 Windows 上，开启选项后移动远程鼠标再退出，原本亮屏的实体屏恢复亮屏，原本已待机的实体屏回到待机
And 如果本机已接管显示布局，不强制关闭新接入的显示器

# 场景 2：关闭旧连接不会无限等待
ID: SC-RECOVER-FROM-STALLED-CLOSE
Profile: draft
Gate: required
Given 用户已连接桌面且访问链路无法确认旧会话停止控制，也无法完成关闭握手
When 用户切换桌面
Then 用户在三秒内看到旧连接关闭超时的反馈
And 用户可以主动重连或重新选择桌面，迟到的旧连接消息不会改变当前桌面

# 场景 3：失败后停止自动重试
ID: SC-BOUND-FAILED-RECONNECTS
Profile: draft
Gate: required
Given 用户选择的桌面持续连接失败
When 首次连接和两次自动重试均失败
Then 页面停止自动重试并保留错误原因
And 用户可以主动重新连接或切回虚拟桌面

# 场景 4：放弃初始化后释放控制权
ID: SC-CANCEL-PENDING-DESKTOP
Profile: draft
Gate: required
Given 用户发起了尚未就绪的物理桌面连接
When 用户关闭该连接
Then 服务取消该次初始化并允许后续控制端连接
And 两个控制端不能同时向桌面发送输入


# 场景 5：声音跟随当前桌面
ID: SC-AUDIO-FOLLOWS-DESKTOP
Profile: draft
Gate: required
Given 虚拟桌面与物理桌面均有可用音源且播放不同音频
When 用户分别连接这两个桌面并开启声音
Then 每次只播放当前桌面的声音
And 切换桌面、锁屏或关闭连接后停止旧音频，缺失的音源不会使用麦克风或另一桌面的音源替代

# 场景 6：手机恢复被中断的播放
ID: SC-MOBILE-AUDIO-RECOVERY
Profile: draft
Gate: required
Given 用户已开启桌面声音，手机浏览器暂时中断了音频播放
When 用户再次触摸页面或点击声音按钮
Then 浏览器尝试恢复媒体播放并据实际播放状态显示声音开关
And 恢复失败时提示用户重试，画面连接不受影响

# 场景 7：锁屏时由用户明确选择独立桌面
ID: SC-EXPLICIT-VIRTUAL-DESKTOP-WHILE-PHYSICAL-LOCKED
Profile: draft
Gate: required
Given 用户有权访问的设备已开启远程桌面，当前物理桌面已锁定，系统禁止共享锁屏，且设备具备独立虚拟会话能力
When 用户连接物理桌面
Then 页面明确提示物理桌面已锁定，不自动切换或解锁，并提供使用虚拟桌面的选择
When 用户选择使用虚拟桌面并打开应用，再断开并重新连接该虚拟桌面
Then 用户可查看并操作独立桌面，原有虚拟应用仍在运行，物理桌面保持锁定
And 物理桌面解锁后不会自动改变当前所选桌面

# 场景 8：连接物理桌面的锁屏并恢复原会话
ID: SC-UNLOCK-PHYSICAL-DESKTOP-THROUGH-SYSTEM-PROMPT
Profile: draft
Gate: required
Given 用户已在 macOS、Windows 或 Linux 物理机上完成首次远程访问授权，该设备保持在线，物理桌面已登录并锁屏
When 用户在外部网络通过平板打开懒猫远程
Then 设备卡片显示“已锁屏”并提供进入锁屏界面的入口
When 用户点击该入口
Then 连接显示该桌面的系统锁屏界面，桌面音频和剪贴板暂停
When 用户用平板软键盘在系统锁屏界面输入正确的密码
Then 用户可以在同一连接中继续使用原有桌面会话，仍能看到锁屏前打开的窗口
When 被控设备在连接期间再次锁屏
Then 当前连接显示系统锁屏界面，用户可再次输入密码解锁并继续原会话
When 已获授权的 Windows 设备在连接期间锁屏，系统为本次登录只显示“登录”按钮
Then 远程画面停止显示旧桌面，登录按钮可见并可点击，程序不会代为确认
When 用户在远程画面中点击“登录”并由 Windows 确认成功
Then 同一连接恢复原桌面，无需在被控端本地操作

# 当前登录桌面跟随观看窗口
ID: SC-SHARED-DESKTOP-FOLLOW-WINDOW
Profile: draft
Gate: required
Given macOS 或 Windows 被控端已授权，原桌面有正在使用的应用
When PC 用户按默认设置连接物理桌面，随后拖动窗口或进入、退出全屏
Then “适应窗口”和“原始大小”均未勾选，不提供“完整显示”菜单项，远端分辨率保持不变，画面等比居中，菜单栏、任务栏和四角均可见
When PC 用户开启“适应窗口”后再次点击该项，即使上次调整请求仍在等待应答
Then 勾选消失，恢复原显示模式，等比容纳整个桌面，迟到的应答和后续窗口变化不会重新开启自动调整
When PC 首次进入虚拟桌面，包括 Linux 独立会话、手动切换虚拟主屏或无显示器自动回退
Then 默认勾选“适应窗口”，使用可用区域计算远端尺寸，明确支持时在首次视频协商前提交
And 已识别的 Mac 和 Windows 主动切换到虚拟主屏时，连接请求携带初始尺寸
And 手动关闭后同一页面重连或切回该类型时保持关闭，切到物理桌面时使用物理桌面自己的设置
When PC 用户主动选择“适应窗口”，或手机、平板按默认设置连接
Then 当前桌面根据可用区域调整，页面显示实际尺寸并提示会同步调整被控机
And 显示菜单及设置不再提供单独的跟随开关，选择“原始大小”后调整窗口不改变主机分辨率，再选“适应窗口”可重新调整
And 已有窗口与新启动的应用可直接操作
And 四角点击、拖动、PC 键盘与移动端文本输入仍对准目标，弹出软键盘不会反复重设显示模式
And 选择“原始大小”、锁屏、切换或断开时恢复原显示模式，不覆盖用户中途自行修改的配置
And 连续拖动过程中，即使被控端尚未显示上一次调整后的画面，停止拖动后仍按最后的可用尺寸调整，四边内容完整，Dock 或任务栏可操作
And 同一手机、方向和系统键盘高度下，Windows 与 Mac 的触控板、设置和系统键盘共用相同面板高度，切换时工具栏位置不随远端分辨率变化
When Windows 桌面原分辨率为 2560×1440，PC 用户在 941×642 的窗口中点击“恢复本机原分辨率”
Then 主机恢复到 2560×1440，观看端完整显示桌面，拖动窗口不会再自动调整主机分辨率，只有主动选择“原始大小”才切到 1:1 显示
When 手机点击“恢复本机原分辨率”
Then 被控机恢复原分辨率，手机等比显示完整桌面，设置、触控板和键盘入口仍可点击，重选“适应窗口”可再次铺满

# 当前桌面不支持请求的模式
ID: SC-SHARED-DESKTOP-MODE-UNAVAILABLE
Profile: draft
Gate: required
Given 系统无法提供请求的精确尺寸或方向
When 用户选择“适应窗口”或调整观看窗口
Then 采用可用的接近模式并反馈实际尺寸，无法调整时说明原因并恢复原桌面
And Mac 短暂黑屏后恢复原尺寸时，不将请求尺寸报告为已生效，改变观看窗口尺寸后允许再次调整
And 不把用户送进空白扩展屏，不安装显示驱动

# 同一账号切换虚拟主屏并继续工作
ID: SC-SHARED-VIRTUAL-PRIMARY
Profile: draft
Gate: required
Given 已登录且授权的 Mac 或 Windows 支持虚拟主屏，物理桌面有打开的应用和未保存的内容
When 用户在“桌面来源”中切换到虚拟桌面并调整观看窗口
Then 界面提示共用当前账号和键鼠，原来的文件和应用仍可用，画面跟随窗口，新打开的应用能直接点击和输入
And 切回物理桌面再进入虚拟桌面，原窗口和编辑内容仍在，断开连接后恢复原显示布局

# Windows 首次使用虚拟桌面无需手工下载驱动
ID: SC-WINDOWS-VIRTUAL-DISPLAY-ON-DEMAND
Profile: draft
Gate: required
Given Windows x64 被控机有可用实体屏、未安装虚拟显示设备，用户已连接物理桌面，完成应用授权，并在 Windows 要求时允许安装随包驱动
When 用户明确选择虚拟桌面
Then 无需手工下载或为内置驱动再次提权即可进入虚拟桌面，切回或断开后恢复实体屏
When 在尚未批准权限的同等条件下拒绝管理员确认，或在首次授权中拒绝 Windows 的驱动批准
Then 物理桌面仍可用，未完成的权限可重试，且 Windows 安全策略不变

# 没有活动物理屏时进入虚拟桌面
ID: SC-AUTO-VIRTUAL-WITHOUT-MONITOR
Profile: draft
Gate: required
Given 已登录且授权的 Mac 或 Windows 支持虚拟主屏，设备没有活动物理显示器
When 用户连接远程桌面
Then 无需手动选择显示器就能看到虚拟桌面，在当前账号下打开应用和输入
And Windows 已批准虚拟显示准备权限且系统已接受随包驱动时，即使虚拟显示设备未安装或未启用，也能在没有实体屏的情况下进入虚拟桌面，不额外弹出提权确认
And Mac 拔掉最后一台显示器后，即使系统临时提供占位屏，远程画面也来自新建的虚拟主屏，随窗口横竖切换，断开后释放该屏
And 接回显示器后可选择物理桌面，再次断开最后一台物理显示器后能自动回到虚拟桌面
And 失去权限或发生系统锁屏时继续遵守原有授权和锁屏规则，不显示旧桌面内容

# 工具栏在多块屏幕间切换
ID: SC-DESKTOP-MONITOR-SWITCH
Profile: draft
Gate: required
Given 已登录的桌面有两块尺寸不同且排列位置不同的屏幕
When 在工具栏的显示器菜单依次切屏，点击各自画面并拔出所选屏
Then 每次只呈现一块屏幕且输入落在相应位置，移除后旧画面不再接受输入
And 仍可从可用列表选择屏幕，重新连接显示器后可再次选择

# 已授权会话掉线后在原窗口恢复
ID: SC-DESKTOP-RECONNECT-PRIVACY
Profile: draft
Gate: required
Given 已授权的设备在窗口内显示可操作的桌面
When 控制连接断开，浏览器离线或重试超过 1.5 秒
Then 原桌面不可操作且画布不保留旧像素，重试不延长旧图的显示时间
When 网络恢复且控制权仍可用
Then 原窗口重新鉴权，显示完整的新画面并接受新的输入
When 被控桌面异常退出且设备控制服务仍在自动重启桌面
Then 原窗口等待设备重新就绪，不重复启动进程，授权仍有效时恢复新画面
And 撤销权限、关闭桌面或设备身份改变后不得复用旧连接
When 授权完成且前台窗口就绪后仍未收到视频
Then 尝试一次重新请求画面，持续无数据时重连，等待授权或桌面暂停期间不催发画面
When 另一个窗口取消接管
Then 原窗口保留控制权
When 另一个窗口确认接管
Then 原窗口清空画布、停止输入并不自动夺回控制权
