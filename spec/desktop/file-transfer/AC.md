# 场景 1：将文件与目录交给远端应用
ID: SC-DESKTOP-UPLOAD-BATCH
Profile: draft
Gate: required
Given 用户已获授权并持有已解锁桌面的控制权
When 将本机文件和包含多层目录的文件夹拖入远程桌面窗口
Then 窗口右上角依次显示上传进度，远端下载目录下的新目录保留原有层次和内容
And 文件路径较长或窗口变窄时卡片没有水平滚动条，进度与取消按钮完整可见
And 完成后远端文件管理器打开保存位置，成功提示两秒后关闭

# 场景 2：控制权变更终止文件访问
ID: SC-DESKTOP-UPLOAD-REVOKED
Profile: draft
Gate: required
Given 原控制者正在上传一组文件
When 桌面锁定或控制权转给其他连接
Then 未完成的批次不会出现在接收结果中，旧连接无法继续写入
And 新控制者无法通过旧连接的上传批次或复制记录读取远端文件
