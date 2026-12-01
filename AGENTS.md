# Nictus Development Guide

Read this guide before changing the repository. It documents the module boundaries
and the ownership rules that connect Windows Graphics Capture, WebRTC, the Rust
codec, D3D11, and FFmpeg.

## Hard Limits

- Never use vision capabilities. This includes `view_image`, screenshots, video
  inspection, browser screenshots, computer-use screen capture, and any other
  image or video understanding tool.
- If visual confirmation is required, ask the user to inspect the result and
  report it in text.
- Prefer logs, command output, DOM data, structured data, and typed APIs for
  debugging.
- Do not run destructive Git commands such as `git reset --hard` or
  `git checkout --`. Do not remove or overwrite unrelated worktree changes.
- The video pipeline is often uncommitted and under active migration. Check
  `git status` and `git diff` before editing. Preserve existing changes.

## Project Overview

Nictus is a low-latency Windows desktop capture and WebRTC streaming system.

- `apps/node`: Host process. It owns gateway registration, session threads,
  preview snapshots, and transport lifecycle. Media-session capture, WebRTC,
  browser input, and signaling are delegated to `sdk/rust`.
- `apps/router`: Central HTTP and static browser server. One HTTP server exposes
  the browser WebSocket, node WebSocket, snapshot routes, and renderer files.
  It depends on `nictus` with `default-features = false` and uses the SDK's
  re-exported `gateway` and `protorpc` modules.
- `crates/gateway`: transport-neutral protorpc services, clients, node discovery,
  browser events, session forwarding, and snapshot RPCs. It builds for native
  and wasm. Its browser wrapper and generated WASM are published as the
  `@nictus/gateway` npm package. Physical WebSocket and yamux ownership belongs
  to `apps/router` and `apps/node`.
- `crates/hal`: Windows hardware interop. It owns encoder adapter/device
  selection, shared texture import, keyed-mutex leases, and imported texture
  caches.
- `crates/capture`: Windows Graphics Capture, frame limiting, audio capture, and
  the GPU output texture pool.
- `crates/convert`: libplacebo/D3D11 conversion from BGRA or RGBA to NV12.
- `crates/codec`: Shared media frames and the low-latency FFmpeg video encoder.
  It carries HAL texture types but must not perform direct D3D11 COM operations.
  Do not move FFmpeg back into `streaming`.
- `crates/interop`: Stateless extension traits for converting gateway signaling
  types into streaming/WebRTC types and back. Only the SDK depends on it;
  gateway and streaming must never depend on interop.
- `crates/streaming`: librtc C ABI wrappers, tracks, connections, WebRTC codec
  adapters, and the Rust/C++ bridge.
- `crates/input`: Browser-to-host mouse and keyboard injection.
- `sdk/typescript`: Browser SDK published as `@nictus/sdk`. It depends on and
  re-exports `@nictus/gateway`, keeps Gateway lifecycle and discovery
  application-owned, and exposes high-level `StreamingService` media
  connections with WebRTC, MediaStream, input, and managed statistics.
  Lower-level WebRTC and input primitives remain available through the
  `./session` and `./input` subpaths.
- `apps/renderer`: React browser application. It implements the SDK transport,
  binds media to DOM elements, provides UI, and must not reintroduce mock node
  or media data.
- `sdk/rust`: High-level native SDK exposed as the `nictus` crate. Crate-level
  initialization and the `Nictus` facade live in `lib.rs`; `session.rs` owns
  `MediaSession` capture, WebRTC, input, and signaling behavior behind the
  default `media` feature. With that feature disabled, only the shared gateway
  and protorpc APIs remain available. The media feature also re-exports
  `interop`; applications should use `nictus::interop` instead of depending on
  the interop crate directly.

The browser SDK exposes `StreamingService` as its unified media-connection entry
point. Applications create and dispose a `Gateway`, while the SDK converts
friendly stream settings into Gateway session requests and tracks
`StreamingConnection` objects. The root package must not implement a concrete
WebSocket transport; applications provide `GatewayObserver`.

The primary video path is:

```text
WGC BGRA frame
  -> FrameLimiter
  -> GPU convert to NV12 in a shared D3D11 pool slot
  -> CapturedFrame/Arc<ID3D11Texture2D>
  -> codec::VideoFrame
  -> nictus-hal EncoderHardware import/lease
  -> streaming C ABI lease
  -> WebRTC VideoFrame scheduling
  -> C++ IVideoEncoder adapter
  -> Rust codec bridge
  -> nictus-codec / FFmpeg encoder
  -> WebRTC encoded-image callback
  -> RTP
```

Do not insert a timer-driven queue between capture, conversion, encoding, and
network submission without analyzing latency, backpressure, and frame dropping.
WGC is change-driven, and capture should continue to drive the cadence.

## Build And Runtime

Native dependency locations are configured in `.cargo/config.toml`:

- `FFMPEG_DIR=third_party/ffmpeg`
- `LIBPLACEBO_DIR=third_party/libplacebo-install`
- `WEBRTC_DIR=third_party/webrtc/src`

Prepare dependencies once:

```powershell
node build.js setup
```

Common checks and builds:

```powershell
# Fast Rust and C++ compile check for the host.
cargo build -p nictus-node

# Strict scoped validation.
cargo clippy -p nictus-hal -p nictus-codec -p nictus-capture `
  -p nictus-streaming -p nictus-node --all-targets -- -D warnings

# Skip wasm and React when browser sources did not change.
node build.js build --skip-browser

# Validate renderer changes.
yarn build:renderer
```

Important build details:

- `CMakeLists.txt` is for IDE indexing only. Cargo build scripts compile the
  production C++ sources with `cc`.
- WebRTC is always linked from
  `third_party/webrtc/src/out/Release`, even when Rust uses the debug profile.
- Windows artifacts use the static CRT. Keep
  `-C target-feature=+crt-static` aligned with `/MT`.
- `node build.js build` stages runtime DLLs and executables under `dist`.
- Do not hard-code developer-machine dependency paths. Use the environment
  variables already configured by `.cargo/config.toml`.

## Gateway And Service Boundaries

- The gateway talks only through `protorpc::Transport` and
  `protorpc::IOStream`. The router and node own WebSocket/yamux connection
  lifecycle and attach yamux streams to protorpc `Routes`.
- Browsers and nodes connect to the same router over WebSocket. Do not add a
  second TCP or WebSocket server.
- Generated protobuf types are private to `crates/gateway`. Public APIs use
  Rust-style serde types and explicit `From` or `TryFrom` conversions. Do not
  expose `proto::*` outside the crate.
- Use `cfg(target_arch = "wasm32")` for platform differences. Do not simulate
  native and wasm targets with Cargo features.
- Signaling uses protorpc bidirectional streams. Do not create a separate event
  service for media signaling.
- Snapshot JPEG bytes use HTTP. Event streams carry only
  `SnapshotUpdated` and its revision. Never embed snapshots or media frames in
  event RPCs.
- The router validates node capabilities and caches snapshots. Renderers fetch
  the cached snapshot while loading the node list and refresh it when the
  revision changes.
- The input data channel is bounded. Drop new input when its queue is full;
  never block media delivery for input.

## Configuration Sources

- `apps/node/node.toml` is the source of truth for advertised resolutions in
  `[capture].resolutions` and frame rates in `[capture].frame-rates`.
- The node deduplicates these values and registers them as capabilities. The
  router validates sessions against those capabilities. The renderer must use
  only the capabilities reported by the node.
- `capture::MonitorInfo::width`, `height`, and `refresh_rate` describe the
  current physical display. They do not define a second set of selectable
  encoding resolutions.
- A session selects the output resolution and frame rate. Capture converts to
  that NV12 size. NV12 dimensions must be even.
- The browser-selected bitrate is a maximum budget, not a fixed encoder
  bitrate. The node reports a 500 Kbps floor, and WebRTC's initial and runtime
  bitrate recommendations control the actual target within those bounds.
- `[snapshot]` controls periodic JPEG capture and HTTP upload. Snapshots are not
  frame-stream data.

## WebRTC Codec Bridge

- WebRTC continues to drive `VideoEncoderFactory`, `VideoEncoder`,
  `VideoDecoderFactory`, and `VideoDecoder` lifecycles.
- Rust owns the real stateful implementation and exposes it to C++ through an
  explicit C ABI interface and method tables. The current bridge uses bindgen,
  not the `cxx` crate.
- `crates/codec` receives an externally constructed `hal::EncoderHardware`.
  Adapter choice, device creation, shared-texture import, and keyed-mutex
  synchronization stay in HAL or the integration layer.
- `RuntimeCodecProbe` belongs to `nictus-codec`. It resolves each encoder by
  name, allocates and configures a minimal FFmpeg context, calls
  `avcodec_open2`, and immediately releases the context. It must not construct a
  full `VideoEncoder`.
- `VideoEncoder::new` requires `Some(EncoderHardware)` for NVIDIA and QSV
  backends, and requires `None` for the software fallback. Do not add implicit
  hardware or software fallback behavior.
- `crates/streaming` consumes `RuntimeCodecProbe` results and constructs one
  `EncoderHardware` for the active encoder.
- The H.264 factory advertises High profile, Level 5.1, packetization mode 1,
  and level asymmetry 1. The AV1 factory advertises WebRTC's canonical Profile
  0 format. The C++ adapter validates incoming `SdpVideoFormat` parameters
  before reporting support or creating an encoder.
- C++ adapters only map fields, forward calls, invoke WebRTC callbacks, and copy
  data where required. C++ must not become the owner of FFmpeg codecs.
- Bridge only fields required by the Rust codec. Do not copy the entire WebRTC
  codec surface. `SdpVideoFormat` currently carries only the codec identity.
- Rust allocates interface objects. C++ may release them only through the
  method table's `destroy` callback. Never mix `Box::from_raw`, `delete`, or
  allocators across the ABI.
- Catch every Rust panic at the FFI boundary. Return `ICodecStatus` values
  instead of using sentinel values to indicate success.
- Any layout or semantic change to `crates/streaming/cxx/rtc.h` must update both
  `LIBRTC_ABI_VERSION` and `ABI_VERSION` in `crates/streaming/src/lib.rs`.
- The decoder is still a placeholder. A wired interface does not mean decoding
  is implemented.

## Frame Format Rules

- Hardware encoders accept only D3D11 `ID3D11Texture2D` input in NV12 format.
- Software encoders accept only contiguous YUV420P/I420 data in Y, U, V plane
  order with explicit byte strides.
- Hardware encoders reject software frames. Software encoders reject hardware
  frames. Do not hide a mismatch by copying or downloading GPU data implicitly.
- I420 strides may be larger than the visible width. Copy only visible rows and
  preserve the supplied plane alignment.
- `NativeVideoFrameBuffer::ToI420()` intentionally returns `nullptr`. The native
  path must not trigger an implicit GPU-to-system-memory fallback.
- Frame dimensions must match encoder initialization. NV12 width and height must
  be even.

## Timestamp Rules

- `VideoFrame.timestamp_us` is an absolute microsecond timestamp.
- `rtp_timestamp` uses the 90 kHz video clock.
- Do not give WebRTC a relative capture tick as its wall-clock timestamp.
  WebRTC can classify that frame as stale and drop it.
- The Rust codec derives FFmpeg PTS with `timestamp_us * 90 / 1000` and maps the
  PTS back to capture and RTP timestamps. When FFmpeg delays output, preserve
  per-packet metadata instead of attaching the newest frame's metadata.
- FFmpeg returns `AVERROR(EAGAIN)`, which is negative `-11`.
  `ffmpeg-sys-next` also exports a positive `EAGAIN` value of `11`. Send,
  receive, and flush paths must use `AVERROR(EAGAIN)`; otherwise encoding appears
  to fail after the first packet.

## Ownership And Lifetime Rules

Most streaming regressions are ownership bugs. Every change involving
`IVideoFrame`, `RTCVideoFrameLease`, `Arc<ID3D11Texture2D>`, `AVFrame`, or
`NativeVideoFrameBuffer` must account for every retain and release.

### C ABI Views Are Borrowed By Default

- Device pointers, textures, I420 planes, and encoded-image bytes in
  `IVideoFrame` are borrowed unless the API explicitly documents otherwise.
- A consumer that keeps data past the current call must copy it or call the
  matching retain callback.
- Never construct an owning `Arc` from a raw pointer unless the matching strong
  reference increase is known and transferred exactly once.
- `NativeVideoFrameBuffer::CreateD3D11` retains the lease once. Its destructor
  releases that retained lease if it still owns it.

### `RTCVideoFrameLease`

`RTCVideoFrameLease.context` is a Rust `Arc<ID3D11Texture2D>` token.

- `retain(context)` increments the strong count.
- `release(context)` decrements the strong count. Releasing the final external
  reference returns the keyed mutex to the capture writer.
- `take_texture_lease()` transfers ownership. It is not a clone. After taking
  the lease, the original `NativeVideoFrameBuffer._texture_lease` must be empty
  to prevent a double release.

### Required WebRTC Encode Reference Chain

The normal path must preserve these semantics:

1. The capture pool slot owns one `Arc`.
2. `CapturedFrame::texture_arc()` and the temporary `VideoFrame` add references.
3. `video_frame_to_raw` creates a C lease token, and C++ retains another
   reference when it creates `NativeVideoFrameBuffer`.
4. During WebRTC encode, C++ calls the frame conversion with
   `take_texture_lease=true`. This moves the lease out of the
   WebRTC-owned buffer and into the temporary `IVideoFrame`.
5. Rust `video_frame_from_raw` retains the lease and stores that `Arc` in the
   codec frame before encoding.
6. After Rust encode returns, C++ releases the temporary C-frame lease.
7. The codec transfers its `hal::TextureLease` into FFmpeg through an
   `av_buffer_create` free callback. FFmpeg and the hardware encoder keep the
   texture alive until they finish consuming it.
8. After every holder is released, the capture slot's `Arc::strong_count` must
   return to `1`.

If WebRTC keeps frames while `NativeVideoFrameBuffer` also keeps their leases,
all eight capture slots eventually stay above one strong reference. WGC keeps
producing callbacks, but conversion is skipped and the stream freezes. Do not
increase the pool size to hide this leak.

Do not remove lease transfer, and do not replace the retain in
`video_frame_from_raw` with a direct `Arc::from_raw` takeover. Either change can
cause a double release, premature release, or permanent pool exhaustion.

### Capture Texture Pool

- `TEXTURE_POOL_SIZE` is 8. At 4K this consumes a significant amount of memory.
- A slot is reusable only when `Arc::strong_count(texture) == 1` and its keyed
  mutex can be acquired for writing.
- Temporary logging, metrics, or diagnostic collections must not clone and
  retain texture `Arc`s.
- HAL's imported-texture cache must keep the producer as
  `Weak<ID3D11Texture2D>`. It may own the imported consumer texture, but it must
  not add another long-lived strong reference to the producer.
- On pool exhaustion, drop new frames and log once. Do not queue old frames.

### D3D11 Keyed Mutex Protocol

Shared textures use fixed mutex keys:

- Capture acquires key `0` to write.
- The HAL consumer acquires key `1` to read.
- Capture calls `ReleaseSync(1)` after writing.
- The consumer calls `ReleaseSync(0)` after reading.

Every acquire must have exactly one matching release. Never drop a texture while
holding its mutex, and never reuse a shared slot without acquiring it.
`hal::TextureLease::drop` owns the consumer-side release.

### Cross-Device And Cross-GPU Sharing

- Capture and encoding may run on different devices, for example integrated-GPU
  capture with NVIDIA NVENC.
- Cross-device sharing requires both
  `D3D11_RESOURCE_MISC_SHARED_NTHANDLE` and
  `D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX`.
- HAL opens the shared NT handle on its encoder device and closes the
  handle immediately after `OpenSharedResource1`.
- If producer and encoder share the same device, the COM texture may be cloned
  directly, but lease accounting must remain unchanged.
- There is currently no automatic cross-adapter GPU copy fallback. Do not add an
  unchecked CPU or GPU copy path. A fallback requires explicit device, format,
  synchronization, and lifetime handling.

### FFmpeg `AVFrame` And `AVBufferRef`

- FFmpeg's `AVD3D11VADeviceContext` takes ownership of its `ID3D11Device`
  reference and calls `Release()` when the hardware-device context is freed.
  Transfer a retained handle through HAL, never the HAL's base borrowed pointer.
  Passing the base pointer causes a double release during probe teardown and
  encoder shutdown.
- For a hardware frame, `data[0]` points to the encoder-facing texture and
  `data[1]` stores the texture array index.
- `AVFrame.buf[0]` is created with `av_buffer_create`. Its opaque value owns
  `Box<Arc<hal::TextureLease>>`.
- FFmpeg calls `texture_free_callback` when it releases the frame. This is the
  final point that releases the producer `Arc` and keyed mutex.
- After a successful `avcodec_send_frame`, FFmpeg may retain the frame. The local
  `TypedAVFrame` may be dropped, but the underlying buffer and texture lease
  must remain alive.
- QSV requires a derived QSV device and frame context. Mapped QSV frames must
  preserve source PTS, picture type, flags, and dimensions.

### Encoded Images And Packets

- Rust `EncodedImage.data` is borrowed by C++. C++ must copy it or finish the
  WebRTC callback before calling `free_encoded_image`.
- `PacketRef` borrows the mutable `VideoEncoder`. Dropping it unrefs the FFmpeg
  packet. Do not retain `bytes()` beyond the packet lifetime.
- The C++ adapter drains available packets before returning from `Encode` so the
  encoder does not remain blocked on `EAGAIN`.

### Shutdown Order

- Stop capture before releasing tracks, peer connections, data channels, and
  frames.
- Call `rtc::shutdown()` only after all librtc objects are gone. Do not create
  librtc objects after shutdown.
- Destroy the FFmpeg context and `EncoderHardware` cache before the producer
  device and external texture pool disappear.

## Threading And Backpressure

- `FrameSink::on_frame` runs on the WGC capture thread. It must return quickly.
  Do not sleep, block indefinitely, or accumulate an unbounded queue.
- Conversion uses the D3D11 immediate context associated with the WGC frame.
  An immediate context is not a concurrency-safe command queue.
- Each node session runs on a dedicated thread with a current-thread Tokio
  runtime.
- A single Rust codec instance is serialized by a mutex. FFmpeg codec contexts
  must never encode or decode concurrently.
- Use Tokio synchronization only when a guard must be held across `.await`.
  Use `parking_lot` for ordinary synchronous state.

## Renderer Rules

- Keep the landing page a compact node list with thin separators. Avoid large
  cards that consume vertical space when many nodes exist.
- Resolution, frame-rate, and codec choices must come from node capabilities.
  The renderer must not calculate or mock its own lists.
- The connection settings button defaults to the top-left, can be dragged, and
  persists its position. Keep that logic in a dedicated component rather than
  `StreamPage`.
- Relative mouse input uses Pointer Lock. Keep the local web cursor visible so
  the user can see the remote pointer.
- Control, audio, stats mode, language, and fullscreen are independent actions
  exposed through `RtcService`.
- Latency, RTT, FPS, bitrate, jitter, and packet loss come from
  `RTCPeerConnection.getStats()`. Do not fill the UI with synthetic values.
- Vite development proxies `/api` to the real gateway at `127.0.0.1:8080`.
  Mock data has been removed and must not be reintroduced.

## Code Style

### Rust

- Treat `struct` plus `impl` as a class boundary. Keep state and behavior
  together.
- Use free functions only for genuinely reusable behavior, pure conversions, or
  required FFI callbacks. Avoid one-use private helpers.
- Do not add mechanical intermediate variables. Keep them when ownership,
  lifetimes, awaits, or readability require them.
- Prefer runnable doc tests for API examples. Do not add standalone `#[test]`
  functions unless explicitly requested or the behavior cannot reasonably be
  expressed as a doc test.
- Preserve `#![warn(missing_docs)]`. Document every unsafe operation and
  non-obvious FFI ownership transfer.
- Do not make FFmpeg, D3D11, COM reference counting, or cross-FFI containers
  shorter at the expense of explicit ownership.
- Leave one blank line after control-flow blocks unless the block ends an
  independent scope and nothing follows.

### C++

- Follow Microsoft C++ style and run the repository `.clang-format`.
- Use C++20, `nullptr`, RAII, and explicit ownership.
- Leave blank lines after control-flow blocks and between multiple control
  flows.
- At FFI boundaries, validate the ABI version, method table, context, and
  required callbacks.
- Do not retain borrowed Rust pointers beyond their documented lifetime.
- Catch Rust panics in C ABI wrappers. Unwinding must never cross the C++ stack.

## Review Checklist

For every video-path change, verify:

- Does every new texture retain have exactly one matching release?
- Can every capture slot return to `strong_count == 1`?
- Are keyed-mutex acquires and releases paired with keys `0` and `1`?
- Does `take_texture_lease` still transfer the lease from WebRTC to the codec?
- Does all D3D device/import/mutex work stay behind `nictus-hal`?
- Can FFmpeg still execute `texture_free_callback`?
- Are hardware and software frame payloads still strictly separated?
- Does FFmpeg use negative `AVERROR(EAGAIN)` rather than positive `EAGAIN`?
- Are WebRTC timestamps absolute microseconds with 90 kHz RTP timestamps?
- Do resolutions and frame rates still come from `node.toml` capabilities?
- Did an ABI layout change update both ABI version constants?
- Did the change expose private protobuf types or misuse a wasm-specific branch?
- Are snapshot upload, caching, and retrieval still handled over HTTP?

## Verification

- Proactively run checks that reveal implementation mistakes: `cargo check`,
  Clippy, type checking, C++ and Rust compilation, and scoped package builds.
- Prefer scoped checks, for example:

```powershell
cargo clippy -p nictus-hal -p nictus-codec -p nictus-capture -p nictus-streaming `
  -p nictus-node --all-targets -- -D warnings
```

- Do not proactively run behavioral or runtime validation. This includes
  integration tests, browser or device interaction, service startup, smoke
  tests, and manual audio or video verification. Leave those checks to the user.
- Run `.clang-format` for C++ changes and scoped `cargo fmt` for Rust changes.
- Finish with a concise description of changed files and expected behavior, and
  state which verification remains with the user.
