# 场景 1：PC 高分屏采集
ID: SC-PC-NATIVE-DENSITY
Profile: draft
Gate: required
Given 像素比为 2 的 PC 已连接支持缩放的虚拟桌面并选择“适应窗口”
When 可用窗口为 1280×800 个 CSS 像素
Then 远端采集为 2560×1600 像素且桌面缩放为 2
And 文字及控件的逻辑尺寸仍对应 1280×800

# 场景 2：PC 缩放变化与手动分辨率
ID: SC-PC-DENSITY-CHANGE
Profile: draft
Gate: required
Given PC 已选择“适应窗口”且远端支持 125% 桌面缩放
When 设备像素比从 2 变为 1.25 而窗口 CSS 尺寸不变
Then 1280×800 窗口重新匹配为 1600×1000 采集像素及 1.25 桌面缩放
And 手动指定分辨率后，窗口变化不再覆盖该尺寸，再次选择“适应窗口”时恢复自动调整

# 场景 3：物理画面按窗口适配
ID: SC-PC-PHYSICAL-NATIVE-PIXELS
Profile: draft
Gate: required
Given 被控设备不支持调整显示模式，PC 正以“适应窗口”查看 1920×1080 的物理桌面且设备像素比为 2
When 可用窗口为 1280×800 个 CSS 像素
Then 显示区域为 1280×720 个 CSS 像素并保持原画面宽高比
And 物理显示器分辨率及缩放不变

# 场景 4：JPEG 保留彩色细节
ID: SC-JPEG-COLOR-DETAIL
Profile: draft
Gate: required
Given 远端 JPEG 画面包含单像素宽的相邻彩色细节
When 画面在客户端解码
Then 相邻细节的颜色保持可区分且没有因色度抽样合并
And H.264 与用户选择的传输策略保持原有行为

# 场景 5：通过 LPK 更新后使用可用的物理机硬件编码
ID: SC-USES-BUNDLED-PHYSICAL-HARDWARE-ENCODERS
Profile: draft
Gate: required
Given Windows 的 Intel QSV 或 macOS 的 VideoToolbox 可用，用户通过懒猫远程安装当前运行时
When 用户连接桌面并使用自动编码
Then 系统完成硬件能力探测后使用对应硬件编码，页面报告实际后端且能持续显示有效画面
And 用户无需另外安装 FFmpeg，硬件不可用时保留软件回退且不把软件编码标为硬件

# 场景 6：Mac Retina 采集保留实际像素
ID: SC-CAPTURES-MAC-RETINA-BACKING-PIXELS
Profile: draft
Gate: required
Given Mac 当前显示模式的逻辑尺寸与实际渲染像素尺寸不同，物理桌面已解锁并授权
When 用户通过另一台设备连接该 Mac 并调整观看窗口
Then 采集保留当前模式的实际像素，传输按观看端视口和像素倍率动态适配
And 文字不因源画面先降为逻辑尺寸而丢失细节，点击位置仍与画面一致，Mac 的显示器设置不变

# 小窗口仍能完整操作当前桌面
ID: SC-SHARED-DESKTOP-WORKSPACE
Profile: draft
Gate: required
Given 观看端可用区域为 800×500，Mac 支持按指定尺寸调整当前桌面
When 用户按默认设置连接并将窗口在普通屏幕与高分屏间移动
Then 两种屏幕都显示完整的 1440×900 逻辑工作区，桌面铺满窗口，图标尺寸不因采集倍率而翻倍
And 将窗口放大到 1920×1080 后可以利用增加的空间，菜单栏和四角仍可见且点击准确

# PC 窗口比例与 Windows 显示模式不一致
ID: SC-WINDOWS-PC-FIT
Profile: draft
Gate: required
Given PC 以“适应窗口”连接支持自动调整的 Windows，显示器只能使用 16∶9 模式
When 用户将可用画面区域从 1583×795 调整至 1280×900
Then 两种尺寸下完整桌面均铺满可用区域，左右和上下均无黑边，标题栏与任务栏完整可见
And 点击四角、拖动窗口及点击任务栏上的按钮时，操作落在画面指示的位置
And 若 Windows 拒绝调整，页面提示原因，原桌面仍铺满窗口，同一尺寸不反复触发切换

# 首次适配和窗口跟随
ID: SC-DISPLAY-FAST-FIT
Profile: draft
Gate: required
Given 用同一网络和被控机，记录连接就绪、发送尺寸、首帧及调整后的画面时间
When 用相同尺寸和不同尺寸连接，接着切换全屏、旋转、连续拖动窗口
Then 匹配的原生显示器不重建，不匹配时首个尺寸请求先于首次视频协商，相同尺寸的布局通知不触发重复切换
And 从竖屏手机换到展开的折叠屏首次进入时，若一秒内取得新尺寸的画面，不闪现旧比例的窄画面。若只有旧尺寸的静止画面，一秒后也能进入桌面
And 连续调整结束后自动跟随最终可用尺寸，无需点击，四角与任务栏均可操作
And 选择原始大小或手动指定分辨率后，改变窗口大小不会改写被控机的显示模式
