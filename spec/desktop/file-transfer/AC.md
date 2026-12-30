# 场景 1：将文件与目录交给远端应用
ID: SC-DESKTOP-UPLOAD-BATCH
Profile: draft
Gate: required
Given 用户已获授权并持有已解锁桌面的控制权
When 将本机文件和包含多层目录的文件夹拖入远程桌面窗口
Then 窗口右上角依次显示上传进度，文件和文件夹直接出现在远端下载目录，保留原有层次和内容，不多出随机命名的外层目录。同名项添加序号，原文件保持不变
And 文件路径较长或窗口变窄时卡片没有水平滚动条，进度与取消按钮完整可见
And 完成后远端文件管理器打开保存位置，成功提示两秒后关闭

# 场景 2：控制权变更终止文件访问
ID: SC-DESKTOP-UPLOAD-REVOKED
Profile: draft
Gate: required
Given 原控制者正在上传一组文件
When 桌面锁定或控制权转给其他连接
Then 未完成的批次不会出现在接收结果中，旧连接无法继续写入
And 原文件浏览窗口和下载停止工作，新控制者无法复用旧连接的文件列表或复制记录

# 场景 3：从远端选择文件下载
ID: SC-DESKTOP-BROWSE-DOWNLOAD
Profile: draft
Gate: required
Given 用户持有已解锁桌面的控制权
When 打开「通用 → 文件 → 下载文件」
Then 文件窗口从远端用户主目录开始，显示当前路径、文件夹、文件名和大小
When 用户进入有权访问的本机磁盘和子目录，返回上级目录后选择一个普通文件并下载
Then 浏览器收到名称和内容与所选文件一致的文件，无需先在远端复制
