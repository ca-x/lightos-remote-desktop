---
id: AC-DESKTOP-STREAM-STRATEGY-001
status: active
---

# 场景 1：桌面、手机和平板使用同一组选项
ID: SC-STREAM-STRATEGY-CHOICES
Profile: draft
Gate: required
Given 用户没有传输策略偏好并已连接远程桌面
When 打开桌面显示菜单、视频与传输设置或移动设置列表，分别在横屏和竖屏点开传输策略
Then 仅按顺序显示自动、清晰度优先、刷新率优先、省流量优先，默认选中自动
And 移动列表首次展开即可看到当前值，切换入口或旋转屏幕后显示与实际选择一致

# 场景 2：连接中切换与回退
ID: SC-STREAM-STRATEGY-LIVE
Profile: draft
Gate: required
Given 远端显示有静止小字、彩色细线和连续变化的序号
When 正向和反向切换四档并操作远端，分别验证 WebRTC、WebSocket 视频和 JPEG，再恢复原传输
Then 不需要手动重连，远端操作有回显，静止桌面得到更新，实际调度与选择一致
And 切换策略不会改变系统显示尺寸或输入位置，旧运行时降级不会覆盖本机选择

# 场景 3：在相同负载下核验四档取舍
ID: SC-STREAM-STRATEGY-OUTCOMES
Profile: draft
Gate: required
Given 两端设备、图卡、操作和时长相同，分别准备资源充足和受限环境
When 交替显示静止、滚动和动态画面，并将链路带宽从 20 Mbps 降至 4 Mbps 后恢复至 15 Mbps
Then 自动随条件变化调整并恢复，清晰度优先的文字与细线保真度最高或并列最高
And 刷新率优先的有效更新频率最高或并列最高，重复帧不计入
And 省流量优先完成同样操作时包含控制、媒体和重传的总字节数最低或并列最低，不能靠冻结或漏操作达成

# 场景 4：本地保存与旧偏好迁移
ID: SC-STREAM-STRATEGY-LOCAL
Profile: draft
Gate: required
Given 用户分别从独立入口和微服入口选择四档，或从旧版本升级
When 刷新、重新连接或重启浏览器，并在另一台主控上用同一账号选择其他策略
Then 恢复本机选择，首次下发与实际生效值一致，自动按当前条件重新评估
And 旧清晰优先、流畅优先分别恢复为清晰度优先、刷新率优先，低延迟优先、未知值和空值恢复为自动
And 存储不可用时本次会话仍能切换，账号偏好延迟返回不会覆盖本地选择

# 场景 5：设置画面传输方式并在本地恢复
ID: SC-STREAM-STRATEGY-TRANSPORT
Profile: draft
Gate: required
Given 在桌面、手机和平板打开没有站点偏好的远程桌面，远端持续显示变化的序号
When 查看「画面传输方式」，依次切换三个选项，每次刷新页面并重启浏览器
Then 选项顺序为自动、WebRTC、WebSocket，首次默认自动，切换后重新连接同一桌面，画面持续更新
And 首次握手采用保存的选择，传输策略不变，切回兼容的方式后恢复原先的编码偏好

# 场景 6：自动优先 WebRTC，手动仅使用指定方式
ID: SC-STREAM-STRATEGY-TRANSPORT-FAILURE
Profile: draft
Gate: required
Given 使用支持两种方式的被控端，保持控制连接可用，分别记录画面帧、协商消息和实际显示
When 分别让 WebRTC 在首次协商时超时和显示画面后中断，再测试手动 WebSocket 断线重连
Then 自动优先尝试 WebRTC，失败时 WebSocket 画面持续更新，偏好仍为自动
And 手动 WebRTC 从首帧到失败期间没有 WebSocket 画面包，失败可见，重试仍为 WebRTC，只有用户明确选择自动才恢复自动
And 手动 WebSocket 在首次连接、切换策略和重连时均无 WebRTC 协商，WebSocket 画面恢复后可操作
And 锁屏或显示调整的正常暂停不触发跨方式回退，恢复后仍遵守手动选择

# 场景 7：周期性关键帧期间的滚动连续性
ID: SC-STREAM-STRATEGY-KEYFRAMES
Profile: draft
Gate: required
Given Windows 被控端支持 NVENC，隔离显示器以 2560×1440、60 Hz 连续绘制带序号的文字，使用 WebRTC H.264 自动策略，链路无丢包且带宽充足
When 稳定连接后观察至少四个连续的关键帧周期，记录源端绘制时间、接收字节、解码关键帧计数与主控可见序号
Then 源端保持连续更新，主控观察到的相邻不同序号之间没有超过 200 毫秒的停顿
And 周期性关键帧仍可解码，流量调整后画面持续更新，停止滚动后能看到最终内容

# 场景 8：静止首帧的文字恢复
ID: SC-STREAM-STRATEGY-IDLE-DETAIL
Profile: draft
Gate: required
Given Windows NVENC 被控端已显示静止文字，分别用自动和清晰度优先连接，不移动鼠标
When 观察初次画面、两秒后的文字和接下来一秒的编码记录，再滚动并停止
Then 文字细节在没有输入的情况下主动恢复，清晰度优先的稳定文字保真度不低于自动，补帧结束后不再持续编码
And 期间如有新的桌面内容，及时显示最新画面，滚动结束后保留终帧

# 场景 9：媒体先于控制通道恢复
ID: SC-STREAM-STRATEGY-RECOVERY
Profile: draft
Gate: required
Given 隔离桌面稳定播放带递增序号的画面，手动选择 WebRTC 并确认已正常解码
When 中断该连接的双向 UDP 和控制消息十秒，先恢复 UDP，再等待至少一秒后恢复控制消息
Then 断流期间视频发送降频，UDP 恢复后一秒内主控显示新序号且不倒退，无需切换画面传输方式
And 控制恢复后更新连续，桌面停止变化并补完细节后，视频编码停止

# 场景 10：缩小传输画面仍保留最后一次更新
ID: SC-STREAM-STRATEGY-SCALED-FINAL
Profile: draft
Gate: required
Given Windows 隔离屏以 2560×1440 显示带顺序标记、彩色文字与角标的桌面，选择省流量优先
When 确认编码尺寸降至 960×540，滚动后停止，再观察静止期间的编码和累计传输字节数
Then 桌面分辨率不变，画面方向和颜色正确，初始角标、终帧序号和角标的出现或消失与源端一致，静止恢复结束后不持续编码
And 在支持共享纹理的 NVENC 设备上核对缩放帧与原生缓冲帧的计数，另记录不支持共享纹理时的实际回退结果

# 场景 11：编码过载与恢复
ID: SC-STREAM-STRATEGY-ENCODER-LOAD
Profile: draft
Gate: required
Given 隔离桌面以稳定速率滚动，刷新率优先，主控能正常解码且网络有足够余量
When 增加滚动画面的细节复杂度或限制本次被控进程可用的编码资源，确认编码持续来不及完成，再解除压力并继续滚动
Then 过载时编码尺寸可以降低，资源恢复且有足够余量时逐步回升，主控可见序号不倒退，停止滚动后保留最后一帧
And 在相同条件下核验自动模式的降档，切换清晰度优先或省流量优先后不会沿用编码过载引入的尺寸限制

# 场景 12：运行中的硬编进程退出
ID: SC-STREAM-STRATEGY-WORKER-EXIT
Profile: draft
Gate: required
Given 隔离桌面持续滚动，确认本次 WebRTC 会话已由独立硬编进程产出可见画面
When 只结束属于本次测试服务的编码子进程，后续仍有原生硬编资源
Then 同一会话重新建立可独立解码的参考链并继续更新，手动 WebRTC 不得转到 WebSocket，原生纹理仍可用时应恢复原生路径
And 核对前后进程、首个可见新序号、关键帧计数、最终序号与空闲编码。连续故障不得无限重试

# 场景 13：停滚瞬间丢失最后画面
ID: SC-STREAM-STRATEGY-TAIL-LOSS
Profile: draft
Gate: required
Given 隔离桌面以 WebRTC 显示递增序号，主控浏览器可读接收端的 RTP 时间戳
When 在停止滚动的瞬间仅阻断本连接的下行媒体约 170 毫秒，源端切到终帧，不再产生新的画面
Then 即使后面没有新包触发 NACK，网络恢复后一秒内也应看到源端终帧，随后静止编码归零
And 未丢包且已显示最后画面时不得重复请求修复，测试须同时记录终帧、修复请求与关键帧数

# 场景 14：限速恢复时的编码尺寸切换
ID: SC-STREAM-STRATEGY-LINK-RESIZE
Profile: draft
Gate: required
Given Windows 隔离副屏 1440p60 使用 NVENC 和 WebRTC 持续滚动，主控可接收完整尺寸
When 仅在该媒体连接内限制带宽并产生丢包，稳定后解除限制
Then 核对源端新序号、有效更新、关键帧、编码尺寸和带宽恢复时间，单列缺包期间的间隔
And 在 GPU 允许并行创建编码会话时，切换尺寸本身不应造成超过 200 毫秒的停顿，不提交预热帧，切换后保留最终画面
