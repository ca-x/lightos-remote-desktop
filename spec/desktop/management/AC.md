# 场景 1：在同一入口查看并连接有权访问的设备
ID: SC-OPENS-AVAILABLE-CONTAINER-AND-PHYSICAL-DESKTOPS
Profile: draft
Gate: required
Given 当前账号拥有可连接的容器和运行着控制程序的在线物理机，容器管理应用保持原版本
When 用户打开懒猫远程
Then 懒猫远程以带封面的卡片展示设备名称、平台图标和运行状态
And 卡片正文只显示设备名、平台图标和设置入口，不显示版本或来源管理说明。点击可连接的预览进入对应桌面，预览底部靠近下沿居中显示“点击进入桌面”，背景为向上淡出的深色渐变，没有胶囊或毛玻璃
And 设备名左侧显示实际平台标志，区分 Apple、Windows、Omarchy、Debian、Arch 和 Ubuntu，未知 Linux 发行版使用通用 Linux 标志，平台图标保留品牌原色而不统一黑白着色
And 打开设置窗口后，设备名称下方显示版本或来源管理说明：物理机显示“懒猫远程 · 当前版本”；LightOS 来源提供版本时显示版本及“由 LightOS 管理”，缺少版本时显示“版本和状态由 LightOS 管理”
And 设备昵称不随状态变化，有可用更新时在设置按钮右上角显示升级图标，不添加“待更新”等文字。设置入口不因未安装或等待更新而隐藏。未安装时设置窗口显示安装入口，已安装时显示卸载入口，有更新时在卸载上方另显示更新且不妨碍卸载
And Windows 普通桌面可用时不显示锁屏访问提醒；已锁屏且不能连接时才提示在被控电脑上解锁
And 标题下方显示“懒猫微服网络保障您的隐私和数据安全。”，页面自动更新且没有刷新按钮
And 滚动设备列表时顶部标题和主题操作保持吸顶可见，内容经过顶部栏时不与标题重叠
And 明暗主题均使用黑白灰界面，在微服沉浸模式中尊重宿主安全区，设备操作不会被状态栏或关闭按钮遮挡
And 已安装且已授权的在线物理机在总开关开启、服务空闲时显示“点击进入桌面”，离线设备不显示

# 场景 2：从管理页管理默认开启的物理机远程桌面
ID: SC-PERSISTS-PHYSICAL-DESKTOP-ENABLEMENT
Profile: draft
Gate: required
Given 用户首次运行包含常驻控制模块的客户端，已登录微服，“接入 LightOS”保持关闭
When 用户从另一台设备打开懒猫远程查看该设备
Then 尚未安装桌面时设备仍可见并显示安装入口，首次安装后总开关默认开启，控制模块仍在线，PC 设置页没有远程桌面开关
When 用户首次安装后查看设备，尚未打开桌面窗口
Then 服务保持空闲，可连接的设备显示“运行中”。未获批准的系统权限仍有提醒，用户可直接发起授权并在被控设备确认
When 用户完成必要授权并从另一台设备点击预览
Then 桌面服务自动启动，窗口就绪后可查看和操作设备
When 最后一个桌面连接断开且 5 秒内没有重连
Then 服务停止，卡片仍显示“运行中”，再次进入会启动服务
When 连接期间用户打开设备设置并关闭“远程桌面”开关
Then 现有连接断开，服务停止，卡片显示“已关闭”。管理服务或控制程序重启后，预览和已保存的链接都不能启动桌面，直到用户再次开启

# 场景 3：远程桌面与终端分别授权
ID: SC-DESKTOP-INDEPENDENT-OF-TERMINAL
Profile: draft
Gate: required
Given 用户已登录微服，物理机运行独立控制程序且“接入 LightOS”关闭
When 用户从懒猫远程开启并连接该物理机，再开启和关闭“接入 LightOS”
Then 桌面可查看和操作，终端设置变化不改变桌面连接
When 用户切换客户端当前登录账号
Then 旧账号不能继续控制或连接当前设备，新账号独立使用默认开关，桌面进程等待该账号发起连接

# 场景 4：离线设备隐藏并在上线后恢复卡片
ID: SC-HIDES-OFFLINE-DEVICES-AND-RESTORES-ONLINE-CARDS
Profile: draft
Gate: required
Given 当前账号曾管理另一台物理机并保存过连接预览
When 该设备离线或管理应用重启
Then 该设备从页面和在线计数中移除，页面没有离线设备列表
When 设备重新上线并完成登记
Then 卡片自动重新出现并沿用原有封面，无需手动刷新
And 其他账号不能读取该设备的控制信息或预览

# 场景 5：从微服安装匹配平台的桌面程序
ID: SC-INSTALLS-MATCHING-RUNTIME-FROM-LPK
Profile: draft
Gate: required
Given 当前账号拥有另一台尚未安装远程桌面的在线设备，客户端控制模块已运行，LPK 已构建当前系统和架构的程序
When 用户在设备设置窗口点击安装远程桌面
Then 安装说明的位置持续显示“正在安装”和实际进度，不显示“关闭中”；设备只从当前微服应用域名下载匹配平台的程序并校验
And 首次安装完成后显示已安装版本，可连接时显示“运行中”。桌面服务等待连接，未授权权限可在设备设置中主动申请
When 用户从设备设置确认卸载远程桌面并刷新设备列表
Then 原托管版本目录已删除，卡片显示未安装，设置窗口重新提供安装；重启管理服务后仍可通过该入口重新下载安装，Windows 已批准的锁屏授权组件保留
And 未安装时远程桌面、WoL 远程唤醒和防止休眠开关不可操作

# Windows 卸载只清理本应用独占的虚拟显示驱动
ID: SC-WINDOWS-UNINSTALL-PRESERVES-OTHER-DISPLAYS
Profile: draft
Gate: required
Given Windows 被控机有可用实体屏，虚拟显示驱动由懒猫远程安装且未被共用
When 用户从设备菜单卸载远程桌面并按系统提示在被控机批准
Then 远程桌面和应用安装的虚拟显示驱动被移除，实体屏仍可用
And 在已有第三方驱动或虚拟屏是唯一可用显示输出的同等卸载操作中，驱动保留

# 场景 6：确认中断后更新正在运行的桌面
ID: SC-CONFIRMS-INTERRUPTION-BEFORE-UPDATE
Profile: draft
Gate: required
Given 设备已开启远程桌面且正在被连接，LPK 提供不同版本
When 用户点击设备设置中的“更新远程桌面”
Then 弹窗说明更新会中断当前连接，并提供取消和确认
When 用户取消
Then 桌面与当前连接保持可用，安装没有开始
When 用户再次点击更新并确认
Then 当前连接被结束，服务自动停止并开始下载安装，无需手动断开；更新说明的位置持续显示“正在更新”和实际进度，不显示“关闭中”
And 完成后恢复原有开启状态、显示新版本、删除旧版本二进制并立即隐藏进度和完成提示

# 场景 7：更新失败时保留可用的旧版本
ID: SC-RETAINS-WORKING-RUNTIME-ON-UPDATE-FAILURE
Profile: draft
Gate: required
Given 当前版本可用，但本次下载包损坏、签名身份不匹配或无法正常运行
When 用户尝试更新远程桌面
Then 设置窗口顶部明确显示可复制的失败原因，并提供重试，原有已安装版本及其二进制仍保留
And 不会把未通过检查的版本用于桌面服务

# 场景 8：直接更新已关闭的桌面
ID: SC-UPDATES-DISABLED-DESKTOP-DIRECTLY
Profile: draft
Gate: required
Given 设备已经关闭远程桌面且 LPK 提供不同版本
When 用户点击更新远程桌面
Then 直接开始更新，不显示中断连接确认弹窗
And 完成后保持关闭、显示新版本并立即隐藏进度和完成提示

# 场景 9：保留本机卡片并阻止循环连接
ID: SC-SHOWS-CURRENT-DEVICE-AND-BLOCKS-SELF-CONNECTION
Profile: draft
Gate: required
Given 微服能够识别当前客户端的设备身份，当前账号已登记该物理机及其他可访问设备
When 用户打开懒猫远程或等待自动刷新
Then 在线本机保留在列表及在线计数中，预览连接入口禁用且文案为“当前设备”
And 本机的安装、更新、权限与启停入口按实际状态保持可用，管理服务重启后继续识别本机
And 其他设备与 LightOS 实例保持可见，不因名称或操作系统相同而被隐藏
When 用户打开先前保存的本机桌面连接地址
Then 连接被阻止并提示从另一台设备访问
When 用户从另一台设备打开懒猫远程
Then 原设备仍按正常在线、权限和运行状态显示并可连接

# 场景 10：启动失败后能够退出并恢复
ID: SC-RECOVERS-FROM-MANAGED-STARTUP-FAILURE
Profile: draft
Gate: required
Given 已安装的桌面服务由客户端控制模块管理
When 服务因桌面不可用等实际错误启动失败
Then 服务进程能够退出，控制模块识别失败，不会因父进程监测停留在无响应的启动状态
And 故障解除后用户可重新开启并连接

# 场景 11：卡片状态与错误变化保持尺寸稳定
ID: SC-KEEPS-DEVICE-CARDS-STABLE-DURING-STATUS-CHANGES
Profile: draft
Gate: required
Given 同一视口下展示在线物理机和 LightOS 实例卡片
When 物理机总开关在运行中和已关闭之间切换，或出现长错误、权限提示及安装更新进度
Then 状态位于预览左上角，使用小尺寸圆角胶囊、通透底色、同色文字及左侧圆点，不设边框并靠近预览左上角；运行中为绿色、已关闭为灰色，背景不使用模糊或毛玻璃
And 启停过程中左上角显示“启动中”或“关闭中”。只有预览可连接时，底部才显示进入提示及渐变
And 错误只显示在设置窗口顶部且可以复制，安装更新进度只显示在窗口对应操作原有的说明位置；卡片正文和封面尺寸保持不变
And 窗口标题为设备名，点关闭图标、按 Esc 或在桌面端点窗口外空白处关闭
And 桌面端点击卡片的三点按钮后，设置窗口居中显示，列表尺寸不变。移动端全屏抽屉从右侧滑入、向右退出，左上角和左下角为直角。启用减少动态效果时只做淡入淡出
And 在 iOS 小程序中，设置窗口打开时隐藏宿主关闭按钮；关闭嵌套弹层不恢复该按钮，最后一个弹层关闭后才恢复

# 场景 12：Linux 物理机按实际授权方式提供操作
ID: SC-LINUX-PHYSICAL-PERMISSION-GUIDANCE
Profile: draft
Gate: required
Given 用户通过 PC 客户端接入 Linux 物理机
When 用户查看权限状态并开启、连接远程桌面
Then 已可用的设备直接连接当前真实桌面，连接时确认的设备明确提示在被控机批准屏幕与输入访问
And 系统不支持直接申请时没有无效的申请按钮，会话或组件不可用时可查看原因及处理建议并重新检查
And 拒绝或取消授权后不自动重试、不切换到虚拟桌面，用户可主动重连
And 成功授权后隐藏权限申请入口，恢复预览连接入口
And 系统提供可恢复授权时，断线、运行时重启和升级后继续使用已批准授权，不重复要求确认；系统撤销或授权失效时重新确认

# 场景 13：物理机授权调整不改变容器实例连接
ID: SC-CONTAINER-DESKTOP-INDEPENDENT-OF-PHYSICAL-PERMISSIONS
Profile: draft
Gate: required
Given 当前账号有可连接的 LightOS 容器实例，其桌面来源保持原版本
When 用户更新远程桌面管理应用并打开该实例
Then 卡片沿用来源提供的权限与连接地址，实例画面和输入继续可用
And 不出现物理机授权诊断或系统权限申请，不改变实例的桌面会话

# 场景 14：普通应用数据变化不阻止物理桌面连接
ID: SC-PORTAL-IGNORES-UNRELATED-USER-DATA-CHANGES
Profile: draft
Gate: required
Given Linux 物理机已登录图形桌面，系统桌面共享组件和配置保持有效
When 其他应用更新普通用户数据，或桌面共享组件在启动过程中短暂未就绪
Then 无关数据变化不会使桌面变成不可用，暂态检测失败自动进行有限重试
And 用户无需修改专业配置或重启图形桌面，已有授权继续按实际状态使用
And 检测不弹授权窗口，真实授权被拒绝后不自动重复申请，不切换到虚拟桌面
And 系统保护桌面进程时，能验证其来源的正常 KDE 桌面仍可连接，不要求用户解除保护或以管理员身份运行

# 场景 15：未授权设备提供独立的权限申请入口
ID: SC-REQUESTS-PHYSICAL-PERMISSIONS-WITHOUT-NAVIGATION
Profile: draft
Gate: required
Given Linux 物理机具备桌面共享能力但尚未授权，已安装支持独立申请的运行时且无需更新
When 用户在设备设置的“设备权限”标题右侧点击“请求设备权限”
Then 留在管理页显示申请进度和结果，不直接跳转到桌面页面，也不改变原有桌面启停意图
And 成功保存授权后隐藏权限申请入口，预览连接入口只负责进入桌面
And 取消、拒绝或无法保存授权时显示真实结果，不把未完成的申请标记为成功
And 状态刷新仅重新获取诊断结果，不触发系统授权或重复弹窗
When 用户直接连接尚未授权的物理桌面
Then 等待页面明确提示在被控电脑确认权限，确认后自动显示画面

# 场景 16：旧客户端无法更新时说明升级前置条件
ID: SC-EXPLAINS-PC-CLIENT-UPDATE-PREREQUISITE
Profile: draft
Gate: required
Given 在线物理机因旧 PC 客户端不具备安装更新能力，没有正在处理的操作
When 用户打开该设备的设置窗口
Then 安装或更新入口保持禁用，窗口直接提示先更新并重启被控设备上的懒猫 PC 客户端，中文与英文均可读且无需鼠标悬停
And 离线、正在安装更新或其他操作导致的临时禁用不误报为需要升级客户端，LightOS 实例不展示该提示
When 用户更新并重启被控设备上的 PC 客户端，设备恢复在线并报告安装更新能力
Then 页面自动移除客户端升级提示，安装更新入口按实际状态恢复，不自动开始安装或更新

# 场景 17：管理物理设备的持久防休眠
ID: SC-MANAGES-PERSISTENT-HOST-SLEEP-POLICY
Profile: draft
Gate: required
Given 已安装支持此功能的运行时，设备在线，未建立桌面连接
When 用户打开 macOS、Windows 或 systemd Linux 设备的设置窗口
Then 卸载项上方显示“防止休眠”开关，读取期间保留最近一次确认的状态、不可操作、不显示读取进度，也不触发授权
And 读到当前设置后，开关反映真实设置；读取失败时不得使用默认值或上次状态修改设置
When 用户在允许休眠的设备上开启防止休眠，按系统要求在该机确认
Then 核实系统已应用后开关显示开启，接电、电池、合盖和重启后均继续生效
When 用户在系统授权窗口取消或拒绝
Then 提示操作未完成，重新读取真实设置，保留原有远程桌面开关和连接状态
When 用户关闭防止休眠
Then 优先恢复开启前的电源设置；设备已自行禁用休眠且没有备份时，恢复常规休眠配置并回读结果
When 用户在同一管理页关闭后再次打开设备设置
Then 开关沿用本页已确认的状态，不再次自动查询；先前读取失败时可以手动刷新状态

# 场景 18：按账号保存设备卡片顺序
ID: SC-PERSISTS-DEVICE-CARD-ORDER-PER-ACCOUNT
Profile: draft
Gate: required
Given 当前账号有多张在线卡片，其中两台设备登记为 Mac-mini-ponzS.lan 和 Mac-mini-ponzS.local
When 用户打开管理页
Then 两张卡片均显示 Mac-mini-ponzS，仍分别对应原设备
When 用户从设备名或左侧平台图标拖动卡片并保存成功
Then 刷新或从另一台设备用同一账号打开管理页时顺序保持一致，其他账号的排序不受影响
And 新发现的设备排在已排序卡片之后
When 用户从封面、设置按钮或空白区域拖动
Then 不触发卡片排序
When 用户再次调整顺序但服务端保存失败
Then 页面恢复本次拖动前的顺序
