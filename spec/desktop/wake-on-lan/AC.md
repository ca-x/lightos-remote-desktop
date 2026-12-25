# 场景 1：进入管理页时唤醒休眠的设备
ID: SC-WAKE-ELIGIBLE-DEVICE-ON-ENTRY
Profile: draft
Gate: required
Given 当前账号拥有一台与在线微服同网段的物理机，该设备已开启远程桌面和 WoL，支持网络唤醒并已进入睡眠且登记转为离线
When 账号所有者从另一台设备进入懒猫远程管理页
Then 微服向目标设备发送一次有效的唤醒请求，目标设备唤醒并重新出现在在线设备列表
And 目标设备重新登记前不作为离线卡片出现在列表中

# 场景 2：关闭远程桌面暂停唤醒并保留偏好
ID: SC-WAKE-PREFERENCE-SURVIVES-ACCESS-DISABLE
Profile: draft
Gate: required
Given 一台物理机已开启远程桌面和 WoL，设备所有者关闭远程桌面后使设备进入睡眠并等待其离线
When 账号所有者进入懒猫远程管理页
Then 微服不为该设备发送唤醒包
And 在设备通过本机操作上线后，设备设置仍显示已保存的 WoL 开启状态；重新开启远程桌面后恢复自动唤醒资格
