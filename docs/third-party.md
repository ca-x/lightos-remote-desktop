# Third-party components

The current project license is [PolyForm Noncommercial License 1.0.0](../LICENSE).
The original MIT notice for project code distributed through commit `0e31fb2`
is retained in [lightos-remote-desktop-mit.txt](licenses/lightos-remote-desktop-mit.txt)
and accompanies release packages. Third-party licenses and notices below remain
unchanged.

Cargo.lock pins Rust dependency resolution. Crate licenses remain their own;
inventory the exact resolved graph before distributing a release.

The WebRTC sender [lzc-rtc](https://github.com/ponzS/lzc-rtc) uses the
[PolyForm Noncommercial License 1.0.0](https://github.com/ponzS/lzc-rtc/blob/main/LICENSE).
Runtime packages include its license text in `NOTICE.runtime.txt`.

The optional private Aquamarine build uses official source from
`https://github.com/hyprwm/aquamarine` at commit
`f31c47a1b9d300847d8fc3108ad959448103dfc1`, version 0.15.1. Source LICENSE declares
BSD-3-Clause. Preserve its license and copyright notice with any distributed
binary or source derivative. The build source retains the original LICENSE;
`install-compat.sh` carries the required files into the private deployment.

Cage, wlroots, Hyprland, PulseAudio/PipeWire and graphics drivers are
external programs/libraries, not part of the application source. Package choices
affect the resulting distribution's dependency and license
inventory. This file is a provenance note, not a compliance certification.

The `bundled-jpeg` build includes libjpeg-turbo via turbojpeg-sys 1.2.0 and the
turbojpeg 1.5.1 wrapper. CI archives include their LICENSE notices. Icons are
selected paths from lucide-static 1.61.0, including Feather-derived symbols;
their ISC/MIT notices are in `licenses/lucide.txt` and included with release docs.

Native H.264 uses openh264 0.9.9 (BSD-2-Clause) and source-built Cisco OpenH264
through openh264-sys2 0.9.9 (BSD-2-Clause). Release packaging must include both
wrapper and upstream notices (the wrapper crate supplies its attribution and
license declaration in README.md, not a standalone LICENSE file; standard terms
and attribution are also supplied in `licenses/openh264-rust.txt`). Source-built OpenH264 is not Cisco's distributed
binary and must not be represented as covered by that binary's patent licensing
arrangement. Releases distribute this source-built implementation with upstream
and wrapper notices, without claiming Cisco binary patent coverage or providing
a patent/legal clearance guarantee. Distributors must assess their own obligations.
Native audio uses libpulse-binding (MIT/Apache-2.0) and dynamically linked
libpulse; system libpulse and its transitive dependencies retain their licenses.
FFmpeg is not a core runtime dependency. The optional `lightos-codec-ffmpeg`
hardware encoder worker links the matching system FFmpeg libraries; its separate
archive preserves the binding and runtime notices described in
[hardware-encoding.md](hardware-encoding.md).

Native Opus uses the `opus` 0.4.0 wrapper (MIT/Apache-2.0) and `opusic-sys` 0.7.5
(BSD-3-Clause), with its bundled libopus source statically built. CI includes the
wrapper's MIT notice, binding LICENSE and upstream Opus COPYING in each archive.
The application codec does not add a dynamic libopus dependency; existing system
Pulse/libsndfile libraries may themselves depend on a system libopus.

The embedded frontend uses React/React DOM, Headless UI, Lucide React, i18next
and react-i18next, with exact resolutions in package-lock.json. Vite/TypeScript
are build-time tools, not target-machine services. The frontend build collects
license notices from the installed production dependency graph into
web/dist/NOTICE.frontend.txt; CI includes this as licenses/frontend.txt. Lucide's
ISC/MIT notices must be retained, including inherited Feather attribution.

CI runs `scripts/runtime-notices.py` to collect notices for the locked runtime
dependencies of each target, including desktop backends, networking and codec
IPC. Linux packages include the notices in `licenses/protocol-dependencies.txt`.
RustDesk remains a read-only reference. Xvfb is an external test tool.

Some protocol dependencies omit their repository license files from crate archives.
`docs/licenses/protocols/sources.json` records the exact published VCS revisions
and SHA256 hashes of retained upstream notices. Packaging verifies these before
using them.
