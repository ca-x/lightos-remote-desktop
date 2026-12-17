# Native media (v0.1.2)

The host encodes video with the platform APIs described in
[hardware encoding](hardware-encoding.md). WebRTC can carry H.265 or H.264
with Opus audio. The WebSocket path supports H.264 and JPEG.

## Software fallback

If no usable hardware encoder is available, a dedicated thread runs the
source-built OpenH264 encoder. It converts RGBA to I420 and uses real-time
screen-content mode. The host can adjust the bitrate and frame rate during a
stream. Resize recreates the encoder and produces fresh SPS, PPS and IDR data.
If H.264 cannot be used, TurboJPEG supplies independent JPEG frames.

## Linux / hot-path follow-up

- The capture worker reuses each AF_UNIX/Wayland connection for at most eight
  frames and checks a 250 ms expiry before the next capture. This is not a hard
  connection lifetime bound when capture blocks or runs at a low frame rate.
  Periodic rebuilding still bounds retained
  libwayshot protocol objects and refreshes output information. External monitor
  layout changes can take one batch to appear. Single-output capture avoids
  composing an unnecessary multi-output mosaic; multi-output capture is retained.
  A failed screenshot discards the batch and retries with fresh outputs up to
  three times; a missing explicitly selected output remains an error.
- JPEG compression runs only when a JPEG packet is actually requested, on the
  blocking pool with a thread-local compressor. H.264 capture no longer also
  compresses every frame as JPEG. Frame-local caching reuses a requested JPEG.
- Software H.264 requests hold the capture's `Arc<[u8]>`; they no longer copy a full RGBA
  allocation into the encoding worker. This is shared CPU memory, not DMA-BUF
  or GPU zero-copy. CPU color conversion and SHM capture allocations remain.
- Accepted TCP connections enable `TCP_NODELAY`. Proxy/network/browser buffering
  remains outside this setting's scope. No global kernel, priority or affinity
  settings are changed.

## Audio

On Linux, a dedicated thread owns a libpulse context, recording stream and nonblocking
mainloop. It connects to the session's explicit Pulse server/source without
changing process-global environment. Context/stream startup has a five-second
deadline. Stop/disconnect sets a cancellation flag and joins the worker; idle
polling sleeps at most two milliseconds between checks.
The stream requests ten-millisecond fragments. Data is packetized in 3840-byte
chunks, preserving stereo sample alignment across peek boundaries and filling
Pulse holes with silence. A four-packet (40 ms) queue preserves normal batched
fragments and replaces the oldest packets only when that bound is exceeded.
Windows uses WASAPI loopback and macOS uses ScreenCaptureKit.

The WebSocket fallback uses a session-bound, independently authenticated audio
connection. Its async sender and blocking-pool initialization are separate from
the video transmit loop. Legacy clients retain the original multiplexed path.
See `audio-channel.md` for cancellation, connection limits and bandwidth scope.

Audio now negotiates source-built libopus (20 ms / 128 kbit/s stereo) when the
browser's Worker supports WebCodecs audio decoding. Decoded audio is transferred
directly to a bounded AudioWorklet ring. PCM and the legacy main-thread player
remain compatibility paths. See `audio-channel.md` for protocol and diagnostics.

## Dependencies and scope

Linux builds require a native C/C++ toolchain, NASM and libpulse development headers.
OpenH264 is compiled from pinned crate source, not loaded from an arbitrary
system blob. libpulse is dynamically linked. PipeWire/Pulse, WirePlumber and
pactl still provide the isolated desktop audio graph.

Distribution includes the upstream and wrapper notices for source-built
OpenH264. See [third-party components](third-party.md) for licensing details.
