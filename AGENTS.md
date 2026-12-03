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
  reconnect, validates advertised codecs against the shared graphics device,
  and runs each media session on its own thread. Media behavior is delegated to
  `sdk/rust`.
- `apps/router`: owns the single HTTP server and the browser/node WebSocket
  endpoints. It validates node capabilities, manages sessions, and caches
  preview snapshots.
- `crates/gateway`: owns transport-neutral protorpc services, node/session
  signaling types, capability exchange, and public Rust/WASM conversions.
  Protobuf types stay private to the crate.
- `crates/capture`: owns `windows-capture` WGC and WASAPI capture, frame
  limiting, the capture worker thread, and immediate conversion into HAL
  texture slots.
- `crates/hal`: owns the single D3D11 device and immediate context, GPU texture
  wrappers, reusable capture texture slots, libplacebo conversion, NV12→I420
  software conversion support, and texture lifetime. Cross-device sharing is
  intentionally unsupported.
- `crates/convert`: owns libplacebo D3D11 conversion and FFmpeg software
  NV12→I420 conversion plus FFmpeg audio conversion.
- `crates/codec`: owns media frame types, FFmpeg encoder contexts, hardware frame
  setup, lazy RGB→NV12 conversion, packet output, and frame lifetime. It uses
  `hal::Graphics`/`hal::Texture` and does not perform direct D3D11 COM work.
- `crates/streaming`: owns librtc, PeerConnection/track objects, WebRTC codec
  interfaces, RTP submission, transport configuration, and the C ABI. Concrete
  encoder factories are injected by the caller.
- `crates/input`: owns browser-to-host keyboard and mouse injection, including
  the USB/IP virtual HID server used by usbip-win2.
- `sdk/rust`: owns the high-level `Nictus` instance, shared `Graphics`, concrete
  FFmpeg codec catalog/factories, capture-backed `MediaSession`, signaling,
  tracks, input, and SDK lifecycle.
- `sdk/typescript`: owns browser Gateway integration, WebRTC sessions, media
  stream delivery, input transport, statistics, and adaptive jitter buffering.
- `apps/renderer`: binds SDK media to the DOM and implements UI. It must use node
  capabilities and real stats, never mock node or media data.

## Main Flows

Video:

```text
shared Graphics device/context
  -> WGC BGRA
  -> FrameLimiter
  -> libplacebo scale/convert directly into an NV12 texture slot
  -> WebRTC VideoAdapter frame drop
  -> injected Rust/FFmpeg encoder factory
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
  -> MediaSession using the node's shared Nictus graphics
```

## Critical Pitfalls

### Textures and Lifetime

- `FrameSink::on_frame` runs on the capture path and must return quickly. Do not
  queue frames, sleep, or block for input/network work.
- Do not clone texture `Arc`s for logs, metrics, or temporary diagnostics.
- `windows-capture` exposes the original WGC texture through
  `Frame::as_raw_texture`; it does not copy frames internally.
- WGC frame textures are valid only during `on_frame_arrived`. After rate
  limiting, render directly into a HAL texture slot before invoking the sink.
- `TextureSlots::prepare` reserves a slot with an atomic CAS before conversion.
  The returned `Texture` owns one slot through `Arc<Slot>` and releases it only
  by the final `Texture` Drop. Callers never acquire or release slots separately.
- If every slot is occupied, drop the newest WGC frame before conversion. Never
  wait, queue, or evict an in-flight texture.
- Capture, conversion, and encoding use the same Graphics immediate context.
  D3D11 command ordering provides synchronization; do not add a per-frame GPU
  query or blocking wait to the Texture handoff path.
- Capture, conversion, and hardware encoding must use the same
  `Arc<hal::Graphics>`. Never copy a raw `ID3D11Texture2D` between devices.
- `Graphics` enables D3D11 multithread protection because capture and encoder
  threads share one immediate context. The libplacebo converter is additionally
  serialized by its internal mutex.
- `Texture` retains `Arc<Graphics>` and owns its COM texture independently.
  Do not add a fixed texture-slot pool without first restoring explicit
  lifetime and reclamation rules.
- Native WebRTC frames carry an opaque Rust-owned texture owner. Ownership moves
  from Rust to C++ and back into the Rust encoder. Only call `Arc::from_raw`
  where the C ABI transfers ownership back; use `release_native_frame_owner`
  when C++ discards a frame.
- Do not manually `AddRef()` a `webrtc::RefCountedObject` immediately before
  returning it through `webrtc::scoped_refptr<T>(raw)`. The scoped pointer
  constructor already adds a reference. A duplicate reference keeps the
  `NativeVideoFrameBuffer` alive forever, which in turn pins its Rust texture
  owner and permanently consumes a slot.
- FFmpeg hardware frames retain the owned `Texture` through an `AVBufferRef`.
  Its `D3D11FrameDescriptor` must remain alive until FFmpeg invokes
  `texture_owner_free`.
- When handing a D3D11 device or immediate context to FFmpeg, transfer a
  separately retained COM reference. FFmpeg releases both pointers when it
  destroys `AVD3D11VADeviceContext`.
- The leading layout of the Rust D3D11 frame descriptor must match
  `AVD3D11FrameDescriptor`: the texture pointer followed by a pointer-sized
  index. FFmpeg reads those fields directly; a `u32` index is incorrect on x64.
- Hardware capture requires a hardware encoder. Do not add an implicit GPU
  upload/download or hardware/software fallback to the media path; the software
  fallback's texture→I420 conversion is an explicit codec path only.
- `Texture::texture_format` currently treats unknown formats as a programming
  error. Validate new formats and extend the HAL mapping before passing them
  through codec code.

### Timestamps and FFmpeg

- `VideoFrame.timestamp_us` is absolute Unix microseconds.
- RTP timestamps use the 90 kHz video clock.
- FFmpeg PTS is derived with `timestamp_us * 90 / 1000`.
- `MediaSessionVideoSink` anchors the WGC clock to Unix time and advances
  repeated/non-monotonic WGC timestamps by at least one microsecond.
- Use negative `AVERROR(EAGAIN)`, not positive `EAGAIN`.
- When FFmpeg delays a packet, keep packet metadata matched to its source frame.
- C++ must copy borrowed encoded bytes or finish `OnEncodedImage` before freeing
  the Rust encoded image.
- Force the first frame after encoder initialization to be a keyframe. Keep
  conversion errors, rate-control updates, and encoder release visible through
  the `codec.lifecycle` diagnostic target.

### Threading, Locks, and Backpressure

- Each node session uses a dedicated thread and current-thread Tokio runtime.
- Each capture uses a dedicated WGC thread with its own WinRT apartment and
  dispatcher queue. Session startup waits until capture has published its
  control handles or returned an error.
- Use `parking_lot` for normal synchronous locks. Use Tokio locks only when a
  guard must live across `.await`.
- Do not hold codec, texture, slot, or service locks across signaling/network
  waits.
- Drop old/new frames instead of building stale latency queues.
- WebRTC owns source-level frame dropping. Capture keeps its configured output
  fps and publishes fixed-resolution native frames; `VideoAdapter` consumes the
  aggregated sink wants and decides `should_send` before encoding.
- Input is bounded and lower priority. Drop new input when full; never block
  media for input.
- `crates/input` starts a loopback USB/IP server, exports one HID keyboard/mouse
  device, and invokes `usbip.exe` to attach it. Report `1` is keyboard input and
  report `2` is relative mouse input. Relative reports are sent unchanged so
  Windows pointer acceleration does not desynchronize an internal position.
  Absolute mouse events use `SetCursorPos` inside the capture bounds. Release
  held keys and buttons and detach the USB/IP port before shutdown.
- Input absolute coordinates are constrained to the active capture monitor's
  desktop rectangle. Relative pointer deltas are clamped to the same monitor.
  Browser wheel `deltaY` is inverted at the Windows injection boundary.
- Stop capture before releasing tracks, data channels, peer connections, and
  frames. Call `nictus::shutdown()` only after all librtc objects are gone.

### Boundaries and Protocol

- All D3D11 device, texture, conversion, and lifetime work stays in HAL.
- `crates/codec` may construct FFmpeg hardware contexts from the HAL device
  handle, but must use HAL APIs for texture access and conversion.
- `crates/streaming` must not depend on a concrete FFmpeg codec. Concrete
  `IVideoEncoderFactory` implementations are injected through
  `RTCVideoCodecFactories`; the reference SDK implementations live in
  `sdk/rust/src/codec.rs`.
- Gateway signaling uses protorpc streams; do not add another signaling socket.
- Public gateway APIs use Rust serde types; generated protobuf types remain
  private.
- A `crates/streaming/cxx/rtc.h` layout or semantic change updates both ABI
  version constants. They are currently version 19.
- Node codecs are advertised only after probing implementations on the shared
  `Graphics` device. Do not advertise a codec that has no usable encoder.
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
cargo clippy -p nictus-hal -p nictus-convert -p nictus-codec `
  -p nictus-capture -p nictus-streaming -p nictus -p nictus-node `
  --all-targets -- -D warnings
yarn workspace @nictus/sdk typecheck
yarn build:renderer
```

Format changed C++ with repository `clang-format` and changed Rust with scoped
`cargo fmt`. Do not proactively start services or run browser/device/audio/video
validation; leave runtime checks to the user and report what remains. If
`crates/streaming/cxx/rtc.h` changes, also rebuild the native librtc bridge and
`crates/gateway/dist` when its public bridge changes.
