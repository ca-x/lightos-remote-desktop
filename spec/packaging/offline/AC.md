# 场景 1：只读验证镜像内的程序和服务单元
ID: SC-OFFLINE-PAYLOAD
Profile: draft
Gate: required
Given Linux 隔离包目录已安装正式程序和两个原始服务单元，PATH 不可用，且存在原有配置
When 用真实 CLI 执行 `install-service --package-managed --stage-only`
Then 校验成功，文件和配置未被修改，也没有创建账户、凭据、恢复数据、服务启用项或运行目录
And 校验要求两个单元与程序导出内容完全一致，拒绝缺失、被修改或为符号链接的单元，拒绝缺失、不可执行或为符号链接的程序

# 场景 2：拒绝特殊文件并固定被验证的对象
ID: SC-OFFLINE-SPECIAL-FILES
Profile: draft
Gate: required
Given 在隔离目录用 FIFO 和 inotify 观察真实 CLI 对程序和单元文件的访问
When 任一被检查路径是特殊文件，或普通文件在校验与读取之间被替换
Then 特殊文件在打开数据前被拒绝，普通文件在经 Linux procfs 重新打开前已固定到通过验证的 inode
And 测试不使用危险的设备节点

# 场景 3：离线包钩子不干扰运行中的部署
ID: SC-OFFLINE-HOOKS
Profile: draft
Gate: required
Given AUR 包构建流程明确设置 `LIGHTOS_REMOTED_PACKAGE_STAGE_ONLY=1`
When 执行安装、升级、快照、移除及可选编解码器钩子
Then 安装和升级传入离线参数并传递 CLI 的失败结果，快照和移除钩子不发起调用
And 编解码器安装、升级、移除过程都没有 systemctl 调用
When 环境变量取无效值
Then 在调用任何可执行程序前拒绝该值
When 不设置变量或设置为 0
Then 保留正常安装行为，在发布新的 SemVer 标签前由 GitHub Actions 验证普通包生命周期、旧版检测、恢复和所有者保留
