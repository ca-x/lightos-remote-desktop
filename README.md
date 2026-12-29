<p align="center">
  <img src="docs/assets/logo.png" width="104" height="104" alt="懒猫远程" />
</p>
<h1 align="center">懒猫远程</h1>
<p align="center">通过浏览器访问 Windows、macOS 和 Linux 桌面</p>
<p align="center">
  <a href="#快速开始">快速开始</a> ·
  <a href="#桌面与显示器">桌面与显示器</a> ·
  <a href="#构建与测试">构建与测试</a> ·
  <a href="README.en.md">English</a>
</p>

懒猫远程（LightOS Remote Desktop）用 Rust 实现被控端，在浏览器中提供桌面画面、声音和键鼠控制。可以从另一台电脑接着操作已打开的应用，也可以用手机触控板操作家里的电脑，或进入 LightOS 容器的独立桌面。

## 快速开始

### 通过懒猫微服连接

1. 在被控电脑上登录懒猫微服客户端，在微服中打开「懒猫远程」。
2. 找到这台电脑的设备卡片，选择「安装远程桌面」。已安装的设备可在同一位置更新。
3. 开启远程桌面，按提示在被控电脑上允许屏幕和输入访问。授权完成后，从另一台设备打开对应卡片进入桌面。

使用 **LightOS 容器** 时，在实例卡片的「设置 → 远程桌面」中安装或更新被控端。设备状态和权限说明见[管理指南](docs/management-lpk.md)。

### 独立安装

被控端 `lightos-remoted` 也可以独立运行。参阅 [Windows](docs/cross-platform-host.md#windows)、[macOS](docs/cross-platform-host.md#macos) 或 [Linux](docs/linux-guide.md) 安装指南。Arch Linux 和 Omarchy 可以直接从 AUR 安装。

```sh
yay -S lightos-remoted-bin
```

已有手动安装的 Linux 服务时，请先阅读[迁移步骤](docs/linux-guide.md#迁移旧版手动安装)。切换服务会结束旧桌面中的应用。

## 桌面与显示器

电脑连接物理桌面时，默认保留被控机分辨率，在窗口内等比显示整个桌面。点击「适应窗口」可让支持动态分辨率的桌面跟随窗口调整，再次点击即可关闭。虚拟桌面默认开启「适应窗口」。手机和平板连接两种桌面时都默认开启。电脑上需要按 1:1 查看时，可选择「原始大小」。多屏设备可以在工具栏中切换显示器。

在「显示 → 桌面来源」中可以切换物理桌面和虚拟桌面。没有活动显示器时，支持虚拟主屏且已登录的 Mac 和 Windows 电脑会自动使用虚拟主屏。

| 被控端 | 虚拟桌面的工作方式 |
| --- | --- |
| macOS | 沿用当前登录会话，保留原来的窗口和文件。物理屏可能同步显示远端画面。 |
| Windows | 沿用当前登录会话。x64 被控端内置已签名的虚拟显示驱动，首次使用时按需安装，可能需要本机管理员确认。切入虚拟主屏时实体屏会暂时变黑。使用物理桌面无需安装驱动。 |
| Linux | LightOS 容器使用独立图形会话。支持的 Linux 电脑还可以[切换到已有桌面](docs/desktop-switching.md)。 |

## 日常操作

- **键盘与触控板**　电脑默认使用远端输入法。手机和平板支持触控板、双指滚动和本机输入法，切换到全键盘可直接发送按键。按 `Ctrl + Alt + Shift + Esc` 释放键盘捕获。[键盘说明](docs/viewer-input.md) · [移动端手势](docs/mobile-input.md)
- **文件与剪贴板**　把文件或文件夹拖入浏览器窗口即可上传，右上角显示进度。文本和图片可以双向复制粘贴。在支持文件剪贴板的远端桌面复制文件后，点击浏览器右上角的「下载」保存到本机。每次最多 32 个普通文件，每个不超过 128 MiB。
- **连接与画质**　自动模式优先通过 [lzc-rtc](https://github.com/ponzS/lzc-rtc) 建立 WebRTC 连接，支持 H.265、H.264 和 Opus。优先使用两端可用的硬件加速，连接或解码失败时可回退到 WebSocket。[媒体与显示设置](docs/management-lpk.md#媒体与显示器)

## 构建与测试

在仓库根目录使用 Rust 1.91+、Node.js 24.15+（24 LTS）或 26+、CMake、NASM 和本机 C/C++ 工具链。Linux 还需安装[桌面与媒体开发依赖](docs/linux-guide.md#从源码构建)。

先构建浏览器端。Rust 编译时会嵌入静态资源，安装后无需单独运行 Node.js。

```sh
npm ci
npm run build
npm test
```

以下命令使用 Linux 发布包的功能配置。macOS 和 Windows 请将两条命令中的 `bundled-jpeg,portal` 换成 `bundled-jpeg`。

```sh
cargo build --release --locked --features bundled-jpeg,portal
cargo test --locked --features bundled-jpeg,portal
```

编译产物位于 `target/release/`。运行 `lightos-remoted doctor` 检查环境，或按[本机验证步骤](docs/linux-guide.md#在独立端口验证)测试 Linux 桌面的画面、输入和声音。

## 许可证

[PolyForm Noncommercial License 1.0.0](LICENSE) 允许许可证规定的非商业用途。第三方组件保留各自的[许可证](docs/third-party.md)。
