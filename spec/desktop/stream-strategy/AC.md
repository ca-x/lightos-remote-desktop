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
