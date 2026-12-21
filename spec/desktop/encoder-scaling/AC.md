---
id: AC-DESKTOP-ENCODER-SCALING-001
status: active
---

# 场景 1：在显示像素上限内保留比例和彩色细节
ID: SC-ENCODER-SCALE-BOUNDS
Profile: draft
Gate: required
Given 已协商编码前缩放，有可解码的原始桌面帧和含彩色文字的测试画面
When 连续请求较小、相同、大于源尺寸以及无效的编码尺寸
Then 仅在需要时等比例缩小，输出为偶数尺寸并满足 H.264 的最小尺寸要求
And JPEG 和 H.264 均实际解码为目标尺寸，JPEG 保留 4:4:4 彩色细节
And 相同尺寸保持原帧 Arc 身份，连续缩放复用缓冲，拒绝无效尺寸与错误的 RGBA 长度

# 场景 2：静态桌面修改上限与恢复原始清晰度
ID: SC-ENCODER-REFRESH-STATIC
Profile: draft
Gate: required
Given WebSocket 已协商显示上限且远端桌面静止
When 调整上限，再选择清晰度优先或原始大小
Then 每次切换均能刷新静态桌面，编码配置与实际帧一致，清晰度优先或自动模式下的原始大小使用原生尺寸
And 未协商缩放的旧服务端或客户端继续使用原生路径
And 只对实测链路报告性能，不从缩放尺寸推断端到端帧率或普遍带宽收益

# 场景 3：局部放大时保持指针位置与隐私边界
ID: SC-ENCODER-ZOOM-MAPPING
Profile: draft
Gate: required
Given 用户正在查看物理桌面，帧元数据携带捕获尺寸
When 放大并平移画面，切换编码尺寸，再退出放大
Then 自动和清晰度优先在放大期间使用原生编码，编码尺寸变化保留局部缩放与平移，退出后恢复显示像素上限
And 浏览器按帧元数据恢复捕获尺寸，DPR、桌面分辨率菜单、自动分辨率、独立光标和输入坐标分别正确
And 现有锁屏与编码期间的隐私切换回归通过，旧会话的帧不会呈现
