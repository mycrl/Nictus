# Nictus Development Guide

Nictus is a low-latency Windows desktop capture and WebRTC streaming SDK.
Applications can use the Rust native SDK and TypeScript browser SDK directly;
`apps/node`, `apps/router`, and `apps/renderer` are reference integrations.

## Hard Limits

- Never use vision capabilities, screenshots, image/video inspection, or
  computer-use screen capture.
- If visual confirmation is needed, ask the user to inspect and report it as
  text.
- Prefer logs, command output, DOM data, typed APIs, and structured metrics.
- Do not run destructive Git commands. Check `git status` and `git diff` before
  editing and preserve unrelated worktree changes.

## Module Responsibilities

- `apps/node`: loads `node.toml`, registers the host, maintains heartbeat and
  reconnect, and runs each media session on its own thread. Media behavior is
  delegated to `sdk/rust`.
- `apps/router`: owns the single HTTP server and the browser/node WebSocket
  endpoints. It validates node capabilities, manages sessions, and caches
  preview snapshots.
- `crates/gateway`: owns transport-neutral protorpc services, node/session
  signaling types, capability exchange, and public Rust/WASM conversions.
  Protobuf types stay private to the crate.
- `crates/capture`: owns WGC, audio capture, frame limiting, frame sinks,
  converted texture pools, keyed-mutex handling, and the generic pre-conversion
  `TextureProcessor` hook.
- `crates/convert`: owns libplacebo/D3D11 BGRA/RGBA to NV12 conversion and
  FFmpeg audio conversion.
- `crates/codec`: owns media frame types, codec probing, FFmpeg contexts, encoder
  output, and packet/frame lifetime. It must not perform direct D3D11 COM work.
- `crates/hal`: owns adapter/device selection, shared texture import,
  `TextureLease`, keyed-mutex consumer access, and imported texture caches.
- `crates/streaming`: owns librtc, PeerConnection/track objects, WebRTC codec
  adapters, RTP submission, transport configuration, and the C ABI.
- `crates/input`: owns browser-to-host keyboard and mouse injection.
- `crates/measurement`: owns optional GPU latency-marker rendering. It consumes
  WGC textures through `capture::TextureProcessor` and returns replacement
  textures. It must not own encoding or WebRTC.
- `sdk/rust`: owns capture-backed `MediaSession`, signaling, tracks, input, and
  SDK lifecycle. Feature `latency-measurement` separately wires measurement into
  capture.
- `sdk/typescript`: owns browser Gateway integration, WebRTC sessions, media
  stream delivery, input transport, statistics, adaptive jitter buffering, and
  visual latency decoding.
- `apps/renderer`: binds SDK media to the DOM and implements UI. It must use node
  capabilities and real stats, never mock node or media data.

## Main Flows

Video:

```text
WGC BGRA
  -> FrameLimiter
  -> optional latency TextureProcessor
  -> BGRA/RGBA to NV12 conversion
  -> Rust/FFmpeg encoder
  -> WebRTC/RTP
  -> browser decode
  -> HTMLVideoElement
```

Control plane:

```text
node.toml
  -> node registration and capabilities
  -> router node entry
  -> browser session request
  -> protorpc signaling
  -> MediaSession
```

Measurement:

```text
node latency flag
  -> replacement WGC texture with timestamp marker
  -> browser requestVideoFrameCallback
  -> marker decode
  -> capture-to-display estimate
```

## Critical Pitfalls

### Textures and Lifetime

- `FrameSink::on_frame` runs on the capture path and must return quickly. Do not
  queue frames, sleep, or block for input/network work.
- Do not clone texture `Arc`s for logs, metrics, or temporary diagnostics.
- The capture pool has eight slots. Reuse requires
  `Arc::strong_count(texture) == 1` and a successfully acquired mutex.
- Keyed mutex keys are fixed: producer acquires/releases `0`, consumer acquires/
  releases `1`. Every acquire needs one matching release.
- Preserve `take_texture_lease`. Never replace its retain in
  `video_frame_from_raw` with `Arc::from_raw` or a borrowed-pointer takeover.
- FFmpeg hardware frames retain the texture lease through `AVBufferRef`; the
  final release occurs in `texture_free_callback`.
- Do not add implicit GPU upload/download or hardware/software frame fallback.
  Hardware frames are NV12 D3D11 textures; software frames are I420 planes.

### Timestamps and FFmpeg

- `VideoFrame.timestamp_us` is absolute Unix microseconds.
- RTP timestamps use the 90 kHz video clock.
- FFmpeg PTS is derived with `timestamp_us * 90 / 1000`.
- Use negative `AVERROR(EAGAIN)`, not positive `EAGAIN`.
- When FFmpeg delays a packet, keep packet metadata matched to its source frame.
- C++ must copy borrowed encoded bytes or finish `OnEncodedImage` before freeing
  the Rust encoded image.

### Threading, Locks, and Backpressure

- Each node session uses a dedicated thread and current-thread Tokio runtime.
- Use `parking_lot` for normal synchronous locks. Use Tokio locks only when a
  guard must live across `.await`.
- Do not hold codec, texture, or service locks across signaling/network waits.
- Drop old/new frames instead of building stale latency queues.
- Input is bounded and lower priority. Drop new input when full; never block
  media for input.
- Stop capture before releasing tracks, data channels, peer connections, and
  frames. Call `nictus::shutdown()` only after all librtc objects are gone.

### Boundaries and Protocol

- All D3D11 device/import/mutex work stays in capture or HAL.
- Gateway signaling uses protorpc streams; do not add another signaling socket.
- Public gateway APIs use Rust serde types; generated protobuf types remain
  private.
- A `crates/streaming/cxx/rtc.h` layout or semantic change updates both ABI
  version constants.
- Resolutions and frame rates come from `node.toml`. Browser bitrate is a
  ceiling; WebRTC recommendations choose the active target.

## Code Style

Leave a blank line after a control-flow block unless it ends an independent
scope and nothing follows it. Separate adjacent control flows.

```cpp
if (a == 0) {
    a = 1;
}

for (auto& a : b) {
}
```

- C++ follows Microsoft style and repository `.clang-format`, using C++20,
  RAII, and explicit ownership.
- Validate ABI version, method tables, contexts, and callbacks at FFI boundaries.
- Rust code preserves `#![warn(missing_docs)]`, documents unsafe behavior, and
  prefers doc tests for public examples.
- Treat `struct` plus `impl` as a class boundary. Avoid single-use helper
  functions and duplicate service protocols.
- Keep `main` thin and keep capture, conversion, codec, streaming, gateway, and
  application responsibilities separate.

## Renderer

- Keep the node list compact with thin separators.
- Keep connection-settings state in a dedicated component and restore its saved
  position.
- Keep the local cursor visible in relative mouse mode; use Pointer Lock.
- Populate latency, RTT, FPS, bitrate, jitter, and loss from real WebRTC stats.

## Verification

Run scoped checks relevant to changed files:

```powershell
cargo build -p nictus-node
cargo clippy -p nictus-hal -p nictus-codec -p nictus-capture `
  -p nictus-streaming -p nictus-node --all-targets -- -D warnings
yarn workspace @nictus/sdk typecheck
yarn build:renderer
```

Format changed C++ with repository `clang-format` and changed Rust with scoped
`cargo fmt`. Do not proactively start services or run browser/device/audio/video
validation; leave runtime checks to the user and report what remains.
