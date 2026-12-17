# 从 GitHub 获取 lzc-rtc

懒猫远程的 `Cargo.toml` 和 `Cargo.lock` 同时锁定 [lzc-rtc 的公开提交 1354324](https://github.com/ponzS/lzc-rtc/commit/13543249c6f7bd49a3db87834f52ca35790a18a9)，保留 `data-channel`。该提交沿用原有实现和历史，补充了与懒猫远程相同的许可证、仓库信息及[贡献说明](https://github.com/ponzS/lzc-rtc#参与贡献)。

## 验证记录

- 禁用 Git 凭据并使用空的 Cargo Git 缓存，确认能从 GitHub 获取锁定提交。macOS 上执行 `cargo test --workspace --exclude media-codec-ffmpeg --locked --features bundled-jpeg`，114 项通过。
- lzc-rtc 的默认配置与全功能配置各通过 19 项测试，`media/sender` 的 7 个验收场景全部通过。运行 Cargo 测试无需 Gitee 账号，首次安装完整验收工具仍需访问 Gitee。
- 为 macOS ARM64、macOS x64、Windows x64 和 Linux x64 生成依赖声明，各自的 `NOTICE.runtime.txt` 均包含 lzc-rtc 的 PolyForm Noncommercial 1.0.0 许可证全文。
