# Linux installation and builds

[Project home](../README.en.md) · [简体中文](linux-guide.md)

| Scenario | Where to start |
| --- | --- |
| Fresh Arch Linux or Omarchy install | Run `yay -S lightos-remoted-bin` and update with `yay -Syu`. See the [AUR guide](aur.md) |
| Move a legacy manual install to AUR | [Migrate a manual installation](#migrate-a-manual-installation) |
| Downloaded the Linux x86_64 archive | Extract the archive, enter its directory and follow [Standalone installation and rollback](#standalone-installation-and-rollback) |
| Local development | [Build from source](#build-from-source) and [test on a separate port](#test-on-a-separate-port) |

A fresh service listens on port 8766 by default. Read the credentials in `/etc/lightos/remote-desktop.env` locally as root and keep them private. At a gateway, use HTTPS and WSS and preserve the Host header and configured URL prefix.

## Migrate a manual installation

Use these steps only if you installed `lightos-remoted-bin` and the old service is still running. The AUR hook skips activation when it detects a legacy installation. **Switching ends applications on the old desktop. Save your work and use a local terminal or a separate SSH session.** Stay in the same shell and resolve any errors before proceeding.

### Back up the old installation

Save the credentials, unit files and rollback state. Back up any custom state directory separately. Verify the backup before stopping services.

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

### Switch services

Keep `/etc/lightos/remote-desktop.env`. The old `90-native.conf` and `95-session.conf` would override the AUR units. Review any other custom settings and migrate the ones you need separately. These commands move the old definitions to the backup directory.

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

### Verify and clean up

```sh
lightos-remoted --version
systemctl status lightos-remote-desktop.service lightos-remote-desktop-session.service --no-pager
systemctl show lightos-remote-desktop.service -p ExecStart
```

Sign in through a browser and check video, input and application startup. Confirm the transport runs `/usr/lib/lightos-remoted/lightos-remoted`. If `/etc/lightos/remote-desktop-native.env` still references the old compatibility library, follow the [AUR compatibility instructions](aur.md#compatibility-and-optional-encoding), save work, restart the desktop session and verify it again.

**Optional cleanup** is safe only after verification, once you have removed all references to the old Rust deployment and no longer need rollback.

```sh
sudo rm -rf -- /usr/local/lib/lightos-remote-desktop /var/lib/lightos-remote-desktop
```

Keep `/etc/lightos`, `/opt/lightos/remote-desktop` and `/usr/local/bin/lightos-remote-desktop-*.sh`. LightOS still uses these files.

## Standalone installation and rollback

Install [desktop dependencies and any required compatibility library](install.md#capture-backends-and-runtime-libraries) first. From the extracted directory, review the read-only plan before installing. Use the package manager for AUR installations.

```sh
./lightos-remoted install-service --dry-run
sudo ./lightos-remoted install-service
```

The installer preserves existing settings and initializes a nonroot account and credentials when needed. `install-service --stage-only` only deploys files. Routine upgrades restart the transport while keeping the virtual desktop and applications running.

- To undo a standalone upgrade, run `sudo ./lightos-remoted rollback-service`. Credentials are retained.
- Undoing the first install removes the new service files. Save work and stop both the transport and desktop session services before running `sudo ./lightos-remoted rollback-service --stage-only`.
- For older LightOS installations, see [legacy migration](install.md#legacy-migration-reference) for `install-service --legacy` and `rollback-service --legacy`.

## Build from source

Work from the repository root. Use stable Rust (1.91 or later), Node.js 24.15+ on the 24 LTS line or 26+, a C/C++ toolchain, CMake, NASM and pkg-config. Install development files for Wayland, libxkbcommon, libpulse, PipeWire and SPA, plus libclang. The release configuration below bundles libjpeg-turbo and requires `libpipewire-0.3.so.0` at runtime. Without `bundled-jpeg`, provide libturbojpeg 3+.

On Ubuntu 22.04 x86_64, first replace the outdated SPA headers for this build. The [build helper](../.github/scripts/prepare-spa-build-sdk.sh) checks the archive and extracts SPA 1.0.5 headers while keeping the system PipeWire runtime.

```sh
sdk=$(mktemp -d /tmp/lrd-spa.XXXXXXXX)
bash .github/scripts/prepare-spa-build-sdk.sh "$sdk"
export PKG_CONFIG_PATH="$sdk/usr/lib/x86_64-linux-gnu/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
```

Build the frontend first. Rust embeds the assets so the installed host runs without Node.js. Use `npm run dev` for UI previews and the compiled host to verify login and desktop connections.

```sh
npm ci
npm run build
export TURBOJPEG_SOURCE=vendor TURBOJPEG_STATIC=1
cargo build --release --locked --features bundled-jpeg,portal
```

Run these checks locally. The last command explicitly runs the ten-second startup timeout test.

```sh
npm test
cargo fmt --check
cargo test --locked --features bundled-jpeg,portal
cargo clippy --locked --features bundled-jpeg,portal --all-targets -- -D warnings
bash tests/installer.sh
bash scripts/test-install-compat.sh
cargo test --locked --features bundled-jpeg,portal unresponsive_compositor -- --ignored
```

## Test on a separate port

Run as the desktop user. Set `LIGHTOS_REMOTE_DESKTOP_AUTH_PASSWORD` privately to a non-placeholder password of at least 12 bytes. Keep it out of command arguments and version control.

```sh
target/release/lightos-remoted doctor
target/release/lightos-remoted serve --listen 127.0.0.1 --port 18766
```

Open `http://127.0.0.1:18766` and check actual video, input and audio. `doctor` checks configuration and dependencies. `/healthz` reports service status. See `lightos-remoted serve --help` for options.

- The default virtual desktop needs Cage, Hyprland, D-Bus and access to the render device, typically `/dev/dri/renderD128`. `--desktop-shell auto` detects Omarchy settings, `minimal` starts a terminal desktop and `omarchy` requires Omarchy. Use `--desktop-config FILE` for a custom configuration.
- Hyprland needs a cursor plugin built against its current headers. Install the headers and run `bash scripts/build-hyprland-cursor.sh`. For Aquamarine 0.15.1, use CMake, Ninja and `bash scripts/build-aquamarine.sh` to build the compatibility library. Add `--aquamarine-dir "$PWD/.local/aquamarine/build"` when starting the host. Check the version again after system upgrades.
- To [attach to an existing desktop](desktop-switching.md), use `--wayland-socket /absolute/socket` with a compositor that supports capture and virtual input. This keeps the physical resolution. Wayland text clipboard can use wl-clipboard. X11 requires xauth and XTest. See [audio settings](audio-channel.md) and [session lifetime](install.md#persistent-desktop-session).
