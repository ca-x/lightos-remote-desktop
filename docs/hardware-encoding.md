# Desktop video encoding

The viewer defaults to Auto. WebRTC prefers H.265 when the receiver offers
a compatible Main profile and a hardware encoder passes the host probe. If
either end cannot use H.265, the session falls back to H.264, then JPEG.
The WebSocket stream carries H.264 or JPEG while WebRTC connects.

The video menu also offers H.265, H.264 and JPEG. Choosing H.265 keeps the
fallback available. Choosing H.264 excludes HEVC from negotiation. The
current codec and encoder reflect decoded video and can differ from the
saved preference. A fallback only affects the current connection.

## Native hardware encoding

The host includes its platform encoders. Install the desktop runtime for the
target OS and architecture. The operating system supplies the GPU drivers.
The same encoding backends are used for managed [LPK](management-lpk.md)
installations and standalone hosts.

| Host | Encoding path |
| --- | --- |
| macOS (Apple Silicon and Intel) | VideoToolbox with hardware encoding required. Compatible ScreenCaptureKit frames can be passed as native pixel buffers. |
| Windows x64 | NVIDIA NVENC, or hardware Media Foundation transforms for Intel and AMD. The host launches a copy of its own executable to isolate driver failures. |
| Linux x64 | VA-API on supported Intel and AMD devices, or NVENC through CUDA on NVIDIA devices. The service account needs access to the selected GPU. |

Hardware availability depends on the driver, codec, resolution and current
session. The host encodes a test frame and checks for a keyframe before
advertising a backend. The receiver checks decoding separately. A reported
hardware encoder does not establish that the browser used hardware decoding.

Auto tries an available hardware encoder first. If hardware initialization
or encoding fails, the session can use software H.264 through OpenH264 and
then JPEG through TurboJPEG. A browser decoder failure can trigger a software
decode retry on the same stream. Check the active encoder and fallback reason
in the viewer before changing the saved preference.

## Dedicated and hybrid GPU selection

Linux administrators can select an encoder device for the transport service.
These settings leave the capture display unchanged.

| Environment variable | Value |
| --- | --- |
| `LIGHTOS_VAAPI_DEVICE` | Absolute UTF-8 path to a render device. A stable `/dev/dri/by-path/*-render` link can be used. |
| `LIGHTOS_NVENC_GPU` | Nonnegative CUDA device index. The default is `0`. CUDA indices are independent of DRM render node numbers. |

For example, place this setting in a systemd drop-in for
`lightos-remote-desktop.service`, substituting the device path for your host.

```ini
[Service]
Environment=LIGHTOS_VAAPI_DEVICE=/dev/dri/by-path/pci-0000:03:00.0-render
```

Reload the service configuration and restart the transport to apply the change.
Existing browser connections will reconnect. Leave
`lightos-remote-desktop-session.service` running to preserve desktop applications.

The same device selection applies at probe time and when encoding. Invalid
or inaccessible devices make that backend unavailable. Auto can try another
backend or fall back to software. On container hosts, verify both the mapped
device and the permissions of the user running the transport.

## Verification limits

The host caches hardware capability results and refreshes them after changes
to detected GPU identity or device settings. A connection can trigger a
refresh after ten minutes for failed probes or one hour for successful ones.
A build on a runner without a GPU only checks the code. To validate a GPU,
connect to the intended desktop, check the active backend, and confirm
that the browser displays changing frames at the target resolution.
