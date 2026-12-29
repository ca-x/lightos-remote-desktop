# Desktop video encoding

The viewer saves the video transport and codec separately on the local device.

| Video transport | Codecs | If the media path fails |
| --- | --- | --- |
| Auto (default) | WebRTC with H.265 or H.264, WebSocket with optional Main10 HDR10, H.264 or JPEG | WebSocket can show a preview during negotiation and take over if WebRTC fails. |
| WebRTC | H.265 or H.264 | Retry or explicitly change the transport. No WebSocket pictures are sent. |
| WebSocket | Optional Main10 HDR10, H.264 or JPEG | Reconnect over WebSocket without negotiating WebRTC. |

WebRTC can still use a WebSocket for signaling and control. HEVC requires a
compatible receiver and a verified host encoder. When a transport excludes
the preferred codec, the viewer selects a compatible codec for that connection
and keeps the saved preference. See [transport settings](management-lpk.md#画面传输方式).

## Optional HDR10 on WebSocket

Set `LIGHTOS_REMOTE_HDR_FFMPEG` on the host to the absolute path of a trusted
FFmpeg executable with 10-bit libx265 support. Leave the codec and encoder on
Auto and use Auto or WebSocket transport. The host keeps an SDR representation
for previews and fallback. This optional software encoding path increases CPU
and memory usage. Explicit WebRTC sessions continue using the existing profiles.

The source must provide high-depth pixels. Windows uses Desktop Duplication
on an HDR output with FP16 support. macOS 15 and later use ScreenCaptureKit
on an extended-range screen. Linux Portal needs PipeWire XRGB210LE with
BT.2020 primaries and SMPTE ST 2084 transfer metadata. Missing color metadata
leaves the stream in SDR.

The viewer checks the high dynamic range media query, extended float16
canvas and WebCodecs. Check the connection details after the first decoded
frame. HDR10 requires decoded PQ and BT.2020. A decoder or encoder failure
falls back to SDR. Validate actual brightness, gradients and colors on a
calibrated HDR display. A Main10 bitstream alone cannot verify presentation.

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
