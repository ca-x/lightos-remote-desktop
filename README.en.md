<p align="center">
  <img src="docs/assets/logo.png" width="104" height="104" alt="Lazycat Remote" />
</p>
<h1 align="center">Lazycat Remote</h1>
<p align="center">Control Windows, macOS and Linux desktops from your browser</p>
<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#desktops-and-displays">Desktops and displays</a> ·
  <a href="#build-and-test">Build and test</a> ·
  <a href="README.md">简体中文</a>
</p>

Lazycat Remote (LightOS Remote Desktop) pairs a Rust host with a browser viewer for video, audio, keyboard and pointer input. Pick up an open app from another computer, use your phone as a trackpad or work in a separate LightOS container desktop.

## Quick start

### Connect through a Lazycat microserver

1. Sign in to the Lazycat client on the computer you want to control. Open Lazycat Remote on your microserver.
2. Find the computer’s card and select **Install remote desktop**. Updates appear on the same card.
3. Select **Enable remote desktop** and approve screen and input access on the host when prompted. On another device, use the computer’s card to open the desktop.

For a **LightOS container**, open **Settings → Remote desktop** on the instance card to install or update the host. See the [management guide](docs/management-lpk.md) for device status and permissions.

### Standalone installation

You can also run `lightos-remoted` independently. See the installation guides for [Windows](docs/cross-platform-host.md#windows), [macOS](docs/cross-platform-host.md#macos) and [Linux](docs/linux-guide.en.md). On Arch Linux and Omarchy, you can install the AUR package directly.

```sh
yay -S lightos-remoted-bin
```

If you installed the Linux service manually, read the [migration guide](docs/linux-guide.en.md#migrate-a-manual-installation) first. Switching services ends applications running in the old desktop session.

## Desktops and displays

**Fit window** is on by default for virtual desktops and for phones and tablets. On a PC, a physical desktop keeps its original resolution until you enable **Fit window**. Click it again to turn it off. Choose **Actual size** for a 1:1 view. The toolbar lets you switch between monitors.

Use **Display → Desktop source** to switch between physical and virtual desktops. When no monitor is active, a signed-in Mac or Windows host automatically uses a virtual primary display if available.

| Host | Virtual desktop behavior |
| --- | --- |
| macOS | Shares your current login session, including open windows and files. A physical display may mirror the remote view. |
| Windows | Shares your current login session. The x64 host includes a signed virtual display driver and sets it up on first use if needed, with local administrator approval when required. Switching to the virtual primary temporarily blanks the physical screen. Physical desktop access does not require installing the driver. |
| Linux | LightOS containers use independent graphical sessions. Supported Linux computers can also [attach to an existing desktop](docs/desktop-switching.md). |

## Everyday controls

- **Keyboard and trackpad** — Computers use the remote input method by default. Phones and tablets offer a trackpad, two-finger scrolling and local text input. Switch to the full keyboard to send individual keys. Press `Ctrl + Alt + Shift + Esc` to release keyboard capture. [Keyboard guide](docs/viewer-input.md) · [Touch gestures](docs/mobile-input.md)
- **Files and clipboard** — Drag files or folders into the browser window to upload them. Progress appears in the upper right. Copy text and images in either direction. On supported hosts, copy files on the remote desktop and select Download in the upper right. Each selection can contain up to 32 regular files of at most 128 MiB each.
- **Connection and quality** — Automatic mode prefers WebRTC via [lzc-rtc](https://github.com/ponzS/lzc-rtc) with H.265 or H.264 video and Opus audio. It prioritizes hardware acceleration at both ends and can fall back to WebSocket if negotiation or decoding fails. [Media and display settings](docs/management-lpk.md#媒体与显示器)

## Build and test

Use Rust 1.91 or newer, Node.js 24.15+ on the 24 LTS line or 26+, CMake, NASM and a native C/C++ toolchain. On Linux, install the [desktop and media development libraries](docs/linux-guide.en.md#build-from-source) first.

Run these commands from the repository root. The Rust build embeds the web assets, so the installed host can run without Node.js.

```sh
npm ci
npm run build
npm test
```

The following commands use the Linux release features. On macOS and Windows, replace `bundled-jpeg,portal` with `bundled-jpeg` in both commands.

```sh
cargo build --release --locked --features bundled-jpeg,portal
cargo test --locked --features bundled-jpeg,portal
```

The executable is in `target/release/`. Run `lightos-remoted doctor` to check the environment. On Linux, [test on a separate port](docs/linux-guide.en.md#test-on-a-separate-port) to verify video, input and audio.

## License

[PolyForm Noncommercial License 1.0.0](LICENSE) permits noncommercial use under its terms. Third-party components retain their [own licenses](docs/third-party.md).
