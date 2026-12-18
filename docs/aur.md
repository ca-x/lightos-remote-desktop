# Arch Linux / AUR

Install and update the x86_64 binary package:

```sh
yay -S lightos-remoted-bin
yay -Syu
```

The desktop package includes native VA-API and NVIDIA encoder support.
The service account needs access to the device and its driver. When hardware
encoding is unavailable, the host can use OpenH264 and then JPEG.
See [hardware configuration](hardware-encoding.md#dedicated-and-hybrid-gpu-selection).

On a fresh system, installation creates the nonroot `lightos-remoted` account,
generates a private random password, checks the candidate, and enables/starts
`lightos-remote-desktop.service`. No manual service enable step is required. The
installer also enables/starts `lightos-remote-desktop-session.service` for a fresh
virtual desktop. That service owns the desktop and its applications independently.
Ghostty is installed for the generic desktop.
Open `http://HOST:8766`; the initial username is `admin`. Read the password locally
as root:

```sh
sudo cat /etc/lightos/remote-desktop.env
```

Keep this file private. Existing configuration is never replaced or evaluated as
a shell script. Edit it with `sudoedit /etc/lightos/remote-desktop.env`; an optional
`/etc/lightos/remote-desktop-native.env` is loaded afterwards. The existing
`LIGHTOS_REMOTE_DESKTOP_*` configuration keys remain supported.

| Purpose | Path |
| --- | --- |
| Command | `/usr/bin/lightos-remoted` |
| Packaged executable | `/usr/lib/lightos-remoted/lightos-remoted` |
| Automatic setup/retry | `lightos-remoted install-service --package-managed` |
| Private Aquamarine library | `/usr/lib/lightos-remoted/aquamarine/libaquamarine.so.14` |
| Configuration | `/etc/lightos/remote-desktop.env` |
| Desktop account home/data | `/var/lib/lightos-remoted` |
| Root-owned package recovery data | `/var/lib/lightos-remoted-package` |
| Transport / desktop runtime | `/run/lightos-remoted` / `/run/lrd-session` |

The release executable owns both service definitions and all installation
behavior. During packaging, `makepkg` exports the two units with
`lightos-remoted install-service --print-unit transport` and `--print-unit session`
as the build user, then installs those files under pacman ownership. The package
contains no separate bootstrap or activation script. Its install/upgrade/removal
hooks call the installed executable with `install-service --package-managed`
after installation or upgrade, `install-service --snapshot` before an upgrade,
and `install-service --remove` before removal. Standalone installation uses the same installer without `--package-managed`; it creates
both services and refuses to overwrite package-owned files.

## Offline rootfs / OCI builds

For a fresh, isolated image root, explicitly defer package activation:

```sh
LIGHTOS_REMOTED_PACKAGE_STAGE_ONLY=1 pacman -U ./lightos-remoted-bin-*.pkg.tar.zst
```

The package hooks call the binary's read-only
`install-service --package-managed --stage-only` validator. It checks the
installed executable and that both packaged units match its embedded definitions.
It uses O_PATH to reject non-regular inodes before any data open, then reads
the pinned regular inode through Linux procfs; procfs is required for staging.
It does not create an account, credentials, recovery state or a service enablement,
and never invokes systemctl or starts a desktop. Unset or `0` keeps
normal activation. Invalid values fail.
This is explicit, not inferred from the presence of a container or systemd.

Use this only while assembling an offline image, not as a persistent image
`ENV` or a substitute for activation. Older packages' pre-upgrade hooks predate
this option, so do not assume it retroactively makes an old rootfs upgrade safe.
Do not bake `/etc/lightos/remote-desktop.env`, host keys or recovery state into
the image. After boot, let LightOS finish configuring the instance and its
intended desktop attachment, then run:

```sh
lightos-remoted install-service --package-managed
```

Normal activation creates fresh private authentication or preserves existing
values. The two canonical service names and configuration paths are unchanged.
Staging does not select Niri, establish a VT/logind session, or prove
capture, input or hardware encoding. Without an explicit supported attachment,
activation still selects the existing Cage/Hyprland virtual owner.

## Normal upgrades

Normal upgrades check the candidate and restart only the transport. The desktop
owner has no `PartOf`/`BindsTo` relationship to the transport, so existing desktop
applications keep running. Package hooks select `--package-managed` so the
installer activates the pacman-owned payload and units. The existing service names
and canonical auth file remain unchanged because LightOS platform setup scripts
depend on them; no service aliases are installed.

Before replacing a previous new-layout package, the upgrade hook snapshots its
binary. Persistent digest markers allow only a successfully activated payload to replace this recovery copy;
a candidate rejected by the doctor or later activation gates cannot displace it.
If activation fails, the hook reports failure and attempts to restart the previous
transport through a runtime systemd override. It does not overwrite package-owned files or restart
the desktop owner. This recovery override lasts until reboot; correct the failed
package before rebooting. After correcting dependencies or installing a working
package, retry the same checks and activation with:

```sh
sudo lightos-remoted install-service --package-managed
systemctl status lightos-remote-desktop.service lightos-remote-desktop-session.service
journalctl -u lightos-remote-desktop.service -u lightos-remote-desktop-session.service
```

Removing the package disables future transport and desktop-owner startup while
retaining running services, credentials/account/data, and older installations.
Finish and save remote work before deliberately stopping/removing retained sessions.

### Hyprland cursor companion

Starting with `0.1.22-2`, the package builds `lightos-cursor.so` from the same
release tag against the installed Hyprland headers, and installs it next to the
managed executable. The transport verifies independent cursor/cursor-free capture
before declaring the desktop ready; omitting this companion can fail activation
even when `doctor` reports every executable dependency available. Rebuild the AUR
package after a Hyprland ABI change; do not copy a plugin from another ABI.
Correcting this payload and reactivating the transport does not require restarting
`lightos-remote-desktop-session.service` or replacing authentication settings.

## Existing installations and manual migration

The setup hook detects an old transport or owner unit in `/etc/systemd/system`,
or an active transport whose `/proc/PID/exe` is outside the new packaged/recovery
binary paths. A running instance of this package is recognized by its executable
path and remains eligible for normal upgrades. When a legacy instance is
detected, setup leaves it untouched and skips new-service activation, preventing
a second server on port 8766. Installing this package does not migrate or stop its persistent desktop.

Migration requires an intentional session cutover. Back up the old units,
drop-ins, `/etc/lightos/remote-desktop.env`,
`/etc/lightos/remote-desktop-native.env`, and any settings/data you need. Save
work in the old remote desktop. Stop/disable the legacy transport and then stop
its owner `lightos-remote-desktop-session.service`; this ends that desktop's GUI
applications. Remove the legacy units/drop-ins after saving them elsewhere.
In particular, the old installer's `90-native.conf` and `95-session.conf` point at
the old payload/runtime and must not override the complete AUR units. Do not
rewrite these live while the old desktop is running. Continue by
preserving `/etc/lightos` and `/opt/lightos/remote-desktop` (the original Python
payload/platform setup integration). Reload systemd, and run `sudo lightos-remoted install-service --package-managed`. Confirm the new
service and browser login work before deleting any old configuration, state or
binaries. The [migration guide](linux-guide.en.md#migrate-a-manual-installation) lists the cleanup commands. Package hooks never run
those cleanup commands.

The old `/usr/local/lib/lightos-remote-desktop/current` deployment, releases,
compatibility library and `/var/lib/lightos-remote-desktop` recovery state are
retained until you remove them yourself. The canonical
`/etc/lightos/remote-desktop.env` and optional native environment are preserved
byte for byte. If `LIGHTOS_REMOTE_DESKTOP_USER` names an existing nonroot account,
the binary installer honors its UID, primary group and home in both service units.
After reloading systemd it also resolves both effective unit users through NSS
and requires the configured nonroot UID, including when later drop-ins override
`User=`. Root aliases and a mismatched desktop-owner UID are rejected before
running the candidate.
Without a configured user, fresh installs use the dedicated account. Existing
shell preferences and private library settings are retained; review old absolute
paths before deliberately deleting their targets. Do not delete the platform's
Python payload or setup scripts as part of removing the old Rust deployment.

## Aquamarine compatibility

The main application is precompiled; `makepkg` builds a small private Aquamarine
0.15.1 compatibility library as the build user. The source is pinned to commit
`f31c47a1b9d300847d8fc3108ad959448103dfc1` and the reviewed protocol-version patch.
No build happens in the root install hook. The package requires system Aquamarine
0.15.1 and verifies Hyprland's SONAME-14 dependency at build time. Its private
library has generated dependencies on the actual hyprutils/display-info SONAMEs.
If Arch changes these ABIs, update/rebuild and revalidate the package before
upgrading; a different compositor ABI is not silently accepted.

Before deleting an old compatibility-library directory, use `sudoedit
/etc/lightos/remote-desktop-native.env` and set
`LIGHTOS_REMOTE_DESKTOP_AQUAMARINE_DIR=/usr/lib/lightos-remoted/aquamarine`.
Remove or update any other assignment of this key in that file, then run the
bootstrap and verify the desktop after a planned owner restart. Changing the
owner library requires ending that desktop session, so save application work
first. Keep the old library until that verification succeeds.

Fresh installations include the Cage/Hyprland desktop, Mesa, private D-Bus and
PipeWire/Pulse/WirePlumber audio programs, Ghostty, and a usable font. They use the
generic minimal desktop under the dedicated account. When an existing
configured account is retained, its own home and shell preferences are used;
configuration is not copied between accounts.

## Release automation

After publishing a stable release, the upstream workflow runs `aur.yml` on
that same tag. This keeps the PKGBUILD, install hooks and checksums aligned
with the release even when the next version is already on the main branch.
The AUR workflow publishes only `lightos-remoted-bin`. It requires a published
stable `vX.Y.Z` release and successful CI for the exact tag and commit. It checks
the Linux x64, Windows x64 and two macOS archives and their SHA-256 files,
then validates the Linux executable before publishing.

To retry publication after the release and its assets are available, use
the matching release tag.

```sh
tag=v0.1.30
gh workflow run aur.yml --repo ca-x/lightos-remote-desktop --ref "$tag" -f "version=$tag"
```

A new version starts at pkgrel 1. A same-version dispatch retains the tracked
pkgrel and skips an up-to-date package unless `force=true`. A version or
pkgrel downgrade is rejected.

The pinned deployment action uses `AUR_USERNAME`, `AUR_EMAIL` and
`AUR_SSH_PRIVATE_KEY`. It generates source checksums and `.SRCINFO` and
publishes only `PKGBUILD`, `.SRCINFO`, `lightos-remoted-bin.install` and
`aquamarine-wayland.patch`. The package installs the release executable,
unit definitions exported by that executable, license notices, both READMEs
and the bundled documentation.

Validation must distinguish mocked service activation from a real fresh-machine
installation. The installer fixtures exercise initialization, preservation,
transport-only upgrades, activation recovery, legacy detection and removal
without changing host services. A successful fixture run alone does not establish
that every supported GPU or fresh Arch machine can run the nested desktop.

## v0.1.12 runtime-path correction

The persistent desktop now uses `/run/lrd-session` with mode `0700`. The previous
longer default could exceed the Unix socket path limit after Hyprland appended
its instance signature and IPC socket name. Explicit owner runtime directories
are checked before child processes start, including a budget for the signature.

A transport upgrade can reuse a validated live desktop at the previous default
`/run/lightos-remoted-session`, preserving its applications until the owner is
explicitly restarted. After reboot, the owner uses the new short default. This
fallback applies only to the managed default, not arbitrary custom paths.

The shared installer removes the paired `60-short-runtime.conf` workaround from
v0.1.11 only when both files exactly match the known generated contents and are
regular files. Modified, partial or symlinked administrator overrides remain.
The new exported units provide the same settings; AUR maintains no separate
service definitions. This cleanup does not restart the desktop owner.
