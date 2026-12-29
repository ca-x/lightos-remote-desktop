# Linux 安装与构建

[项目首页](../README.md) · [English](linux-guide.en.md)

| 使用场景 | 从这里开始 |
| --- | --- |
| Arch Linux 或 Omarchy 新安装 | `yay -S lightos-remoted-bin`，常规更新用 `yay -Syu`。详见 [AUR 说明](aur.md) |
| 已手动安装旧版，计划改用 AUR | [迁移旧版手动安装](#迁移旧版手动安装) |
| 已下载 Linux x86_64 压缩包 | 解压后进入可执行文件所在目录，按[独立安装与回退](#独立安装与回退)操作 |
| 本地编译与调试 | [从源码构建](#从源码构建)，再[在独立端口验证](#在独立端口验证) |

全新服务安装默认监听 8766 端口。请在本机以管理员权限查看 `/etc/lightos/remote-desktop.env` 中的登录信息，妥善保管凭据。通过网关访问时使用 HTTPS 和 WSS，保留 Host 和配置的 URL 前缀。

## 管理独立安装

以下命令针对 systemd 独立服务。由微服管理的设备继续在管理页配置和更新。

| 命令 | 行为 |
| --- | --- |
| `sudo lightos-remoted start` | 启动持久桌面和传输服务 |
| `sudo lightos-remoted stop` | 停止传输，保留桌面和应用 |
| `sudo lightos-remoted direct status` | 分别显示配置地址、服务运行状态、传输进程实际监听地址和匹配结果。修改运行中的服务后会检查监听状态，失败时恢复原配置并报告恢复结果。已停止的服务保持停止。 |
| `sudo lightos-remoted direct on --address 192.168.1.20 --port 8766` | 绑定本机指定地址。省略地址会监听所有 IPv4 接口 |
| `sudo lightos-remoted direct off` | 仅监听本机回环地址 |
| `sudo lightos-remoted direct port 8766` | 保持当前地址并修改端口 |
| `lightos-remoted update --check` 和 `lightos-remoted update` | 使用 yay 或 paru 检查、更新 AUR 包，使用普通用户运行 |
| `lightos-remoted wake MAC` | 向本地网络发送一次唤醒广播。发送成功不能证明设备已经启动 |

直连沿用现有凭据。更改配置会尝试重启已运行的传输服务，当前连接可能中断。原生配置覆盖监听参数时命令会报告冲突。

## 物理桌面

在支持多屏选择的 Portal 授权窗口勾选所需显示器，连接后在工具栏切换。服务通过当前会话的 `ConnectToEIS` 和 `libei.so.1` 使用已授权的键鼠设备，缺少能力时沿用 Portal 通知。多屏的 EIS 绝对指针需要匹配的映射 ID。

GNOME Wayland 的锁屏解锁要求已有用户登录和有效的 Portal 授权记录。客户端通过 HTTPS 和 WSS 连接。主机需提供 `/usr/bin/pamtester`、`/etc/pam.d/gdm-password` 和 logind，系统必须允许当前用户解锁。服务进程每分钟最多处理 5 次尝试。遇到缺少组件、需要共享授权、认证失败或尝试次数过多时，请按页面提示操作。连接中再次锁屏可在被控电脑解锁，或点击“重新连接”重新检查远程解锁条件。解锁请求两分钟后超时。

## 迁移旧版手动安装

仅适用于已安装 `lightos-remoted-bin`，但旧服务仍在运行的情况。AUR 检测到旧安装时会跳过激活。**切换会结束旧桌面中的应用。请先保存工作，改用本机终端或独立 SSH 会话操作。** 以下步骤使用同一个 shell，任一步失败都应先排查再继续。

### 备份

备份认证配置、旧服务定义和回滚记录。如有自定义状态目录，请另行备份。确认备份完整后再停止服务。

```sh
backup=$(sudo mktemp -d /root/lightos-remote-desktop-backup.XXXXXXXX)
(
  set -eu
  sudo test -d "${backup:?}"
  printf '%s\n' "$backup"
  for source_path in /etc/lightos \
    /etc/systemd/system/lightos-remote-desktop.service \
    /etc/systemd/system/lightos-remote-desktop.service.d \
    /etc/systemd/system/lightos-remote-desktop-session.service \
    /etc/systemd/system/lightos-remote-desktop-session.service.d \
    /var/lib/lightos-remote-desktop; do
    if sudo test -e "$source_path" || sudo test -L "$source_path"; then
      sudo cp -a --parents "$source_path" "$backup/"
    fi
  done
  sudo touch "$backup/complete"
  sudo ls -la "$backup"
)
```

### 切换服务

保留 `/etc/lightos/remote-desktop.env`。旧的 `90-native.conf` 和 `95-session.conf` 会覆盖 AUR 的完整服务定义。先检查其他自定义设置，将需要保留的部分单独迁移。以下命令把旧定义移到备份目录。

```sh
(
  set -eu
  sudo test -d "${backup:?}"
  sudo test -f "$backup/complete"
  sudo test -x /usr/bin/lightos-remoted
  sudo mkdir -m 0700 "$backup/disabled"
  sudo systemctl disable --now lightos-remote-desktop.service
  sudo systemctl stop lightos-remote-desktop-session.service
  for unit in lightos-remote-desktop.service lightos-remote-desktop-session.service; do
    for source_path in "/etc/systemd/system/$unit" "/etc/systemd/system/$unit.d"; do
      if sudo test -e "$source_path" || sudo test -L "$source_path"; then
        sudo mv -- "$source_path" "$backup/disabled/"
      fi
    done
  done
  sudo systemctl daemon-reload
  sudo /usr/bin/lightos-remoted install-service --package-managed
)
```

### 验证与清理

```sh
lightos-remoted --version
systemctl status lightos-remote-desktop.service lightos-remote-desktop-session.service --no-pager
systemctl show lightos-remote-desktop.service -p ExecStart
```

用浏览器登录，检查画面、输入与应用启动。确认传输服务使用 `/usr/lib/lightos-remoted/lightos-remoted`。若 `/etc/lightos/remote-desktop-native.env` 仍指向旧兼容库，请按 [AUR 兼容库说明](aur.md#aquamarine-compatibility)更换路径，在保存工作并重启桌面会话后再次验证。

**仅在验证通过、旧路径无引用且无需回退后**，才可选择清理旧的 Rust 程序和恢复记录。

```sh
sudo rm -rf -- /usr/local/lib/lightos-remote-desktop /var/lib/lightos-remote-desktop
```

保留 `/etc/lightos`、`/opt/lightos/remote-desktop` 和 `/usr/local/bin/lightos-remote-desktop-*.sh`。LightOS 仍使用这些文件。

## 独立安装与回退

请先安装[桌面依赖和所需兼容库](install.md#capture-backends-and-runtime-libraries)。在解压目录执行只读预览，核对计划后再安装。已由 AUR 管理的系统请继续通过包管理器更新。

```sh
./lightos-remoted install-service --dry-run
sudo ./lightos-remoted install-service
```

安装器会保留已有配置，按需初始化非 root 账户和认证。`install-service --stage-only` 仅部署文件。通常更新只重启传输服务，保留运行中的虚拟桌面和应用。

- 回退上次独立更新用 `sudo ./lightos-remoted rollback-service`，认证信息保留。
- 撤销首次安装会移除新装的服务文件。先保存工作并停止传输和桌面会话两个服务，再执行 `sudo ./lightos-remoted rollback-service --stage-only`。
- 旧版 LightOS 的 `install-service --legacy` 和 `rollback-service --legacy` 见[旧版迁移说明](install.md#legacy-migration-reference)。

## 从源码构建

在源码根目录使用稳定版 Rust（最低 1.91）、Node.js 24.15+（24 LTS）或 26+、C/C++ 工具链、CMake、NASM 和 pkg-config。安装 Wayland、libxkbcommon、libpulse、PipeWire、SPA 的开发文件和 libclang。以下配置与 Linux 发布包一致，静态内置 libjpeg-turbo，运行时需要 `libpipewire-0.3.so.0`。若关闭 `bundled-jpeg`，需另备 libturbojpeg 3+。

在 Ubuntu 22.04 x86_64 上，先处理系统 SPA 头文件过旧的问题。[构建脚本](../.github/scripts/prepare-spa-build-sdk.sh)校验并解压 SPA 1.0.5 头文件，保留系统 PipeWire 运行库。

```sh
sdk=$(mktemp -d /tmp/lrd-spa.XXXXXXXX)
bash .github/scripts/prepare-spa-build-sdk.sh "$sdk"
export PKG_CONFIG_PATH="$sdk/usr/lib/x86_64-linux-gnu/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
```

先编译前端，Rust 构建会嵌入静态资源。安装后无需 Node.js。`npm run dev` 仅预览界面，登录和桌面连接请用编译后的程序验证。

```sh
npm ci
npm run build
export TURBOJPEG_SOURCE=vendor TURBOJPEG_STATIC=1
cargo build --release --locked --features bundled-jpeg,portal
```

日常检查可用以下命令。最后一条单独运行约 10 秒的启动超时测试。

```sh
npm test
cargo fmt --check
cargo test --locked --features bundled-jpeg,portal
cargo clippy --locked --features bundled-jpeg,portal --all-targets -- -D warnings
bash tests/installer.sh
bash scripts/test-install-compat.sh
cargo test --locked --features bundled-jpeg,portal unresponsive_compositor -- --ignored
```

## 在独立端口验证

以桌面用户运行，在私有环境中设置 `LIGHTOS_REMOTE_DESKTOP_AUTH_PASSWORD`（至少 12 字节，避免占位密码）。勿把密码写入命令参数或提交环境文件。

```sh
target/release/lightos-remoted doctor
target/release/lightos-remoted serve --listen 127.0.0.1 --port 18766
```

打开 `http://127.0.0.1:18766`，验证实际画面、键鼠和音频。`doctor` 检查依赖和配置，`/healthz` 报告服务状态。更多选项见 `lightos-remoted serve --help`。

- 默认虚拟桌面需要 Cage、Hyprland、D-Bus 和渲染设备访问权限（通常为 `/dev/dri/renderD128`）。`--desktop-shell auto` 会识别 Omarchy 配置，`minimal` 启动终端桌面，`omarchy` 要求已安装 Omarchy。`--desktop-config FILE` 可指定自定义配置。
- Hyprland 需匹配当前版本的光标插件。安装对应开发头文件后运行 `bash scripts/build-hyprland-cursor.sh`。使用 Aquamarine 0.15.1 的环境可用 CMake、Ninja 和 `bash scripts/build-aquamarine.sh` 构建兼容库，启动时追加 `--aquamarine-dir "$PWD/.local/aquamarine/build"`。系统升级后重新验证版本匹配。
- [连接已有桌面](desktop-switching.md)可指定 `--wayland-socket /absolute/socket`，需要合成器支持采集和虚拟输入。该模式保持物理屏分辨率。Wayland 文本剪贴板可使用 wl-clipboard，X11 需要 xauth 和 XTest。另见[音频配置](audio-channel.md)和[会话生命周期](install.md#persistent-desktop-session)。
