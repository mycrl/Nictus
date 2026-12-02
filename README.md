<!--lint disable no-literal-urls-->
<div align="center">
    <h1>Nictus</h1>
</div>
<br/>
<div align="center">
    <strong>A low-latency desktop streaming SDK implemented in Rust</strong>
    <p>Capture Windows desktops, stream media to browsers over WebRTC, and build your own real-time applications.</p>
</div>
<div align="center">
    <img src="https://img.shields.io/badge/implementation-Rust-orange?style=flat-square"/>
    <img src="https://img.shields.io/badge/architecture-SDK--first-blue?style=flat-square"/>
    <img src="https://img.shields.io/github/license/mycrl/Nictus?style=flat-square"/>
    <img src="https://img.shields.io/github/stars/mycrl/Nictus?style=flat-square"/>
</div>
<br/>
<div align="center">
    <img src="./docs/latency.png" alt="Nictus connection latency"/>
</div>

---

Nictus is a low-latency Windows desktop streaming system built for cloud gaming and remote desktop scenarios. It captures the desktop and system audio, transports them to a browser over WebRTC, and sends mouse and keyboard input back to the host.

At its core, Nictus is an SDK. Applications can integrate the native Rust SDK and browser SDK to build their own streaming products, while the included router, node, renderer, and protocol services serve as complete reference implementations.

The project focuses on making the latest frame visible as soon as possible rather than trading responsiveness for a large playback buffer. It combines a low-latency media pipeline with congestion-aware WebRTC transport and browser-side buffering controls.

## Highlights

- SDK-first architecture for building custom streaming applications
- Browser-based streaming without client-side plugins or native viewers
- Windows Graphics Capture for desktop frames
- WASAPI loopback capture for system audio
- H.264 and AV1 streaming paths
- Shared-device GPU frame processing and hardware encoder integration
- WebRTC media, signaling, retransmission, congestion control, and input transport
- Adaptive browser jitter-buffer control for changing network conditions
- Real-time latency, frame, network, and input statistics

## TODO List

- [ ] Implement a mechanism for measuring actual local latency
    - [ ] Create a standalone application that uses `winit` and `wgpu` to render a precisely configured window. The application should retrieve the current high-resolution system time, encode the current millisecond value into a specific visual pattern, and display this pattern within a window positioned at the very top of the screen. It is important to ensure that the rendered graphics are robust against information loss caused by low-bitrate encoding; a QR code is an excellent choice for this purpose.
    - [ ] Once the rendered frame is received on the web client, the numerical data is decoded; simultaneously, a high-resolution timestamp is captured, and by comparing this against the timestamp of the rendered frame, the actual latency is determined.
- [ ] Simulation of input devices
    - [ ] The mouse scroll wheel is reversed.
    - [ ] The game does not respond to simulated mouse and keyboard input.
- [ ] Low latency
    - [ ] Setting up a simulated packet loss and latency environment within an internal network.
    - [ ] Make the WebRTC congestion control probes more aggressive—enabling faster ramp-up and ramp-down—and increase the frequency at which these probes are sent.
        - Loss-based: Do not wait until significant packet loss occurs before reducing speed.
        - Probe: Increase the aggressiveness of bandwidth probing
        - Bandwidth Estimation: Accelerating the Convergence of Bandwidth Estimation
        - RTT and Delay-based Congestion Control: Detecting Queuing Earlier
        - Shorten the ALR detection interval and increase the detection frequency (or multiplier).
        - Feedback frequency and controller update frequency
- [ ] Video encode (Modify the rav1e source code)
    - [ ] Increase the reference frame queue length, but do not bypass the RFC, to ensure the decoder remains able to decode the stream.
    - [ ] Introduce dedicated, fixed-path pipelines tailored for specific use cases—such as gaming or desktop environments—by hardcoding particular encoding configurations and transmission links optimized for these scenarios (For example, a strategy for segmenting fixed content within game scenes based on perceptual criteria).
        - Modify RDO (Rate-Distortion Optimization) and the distortion metric function.
        - Optimized Blocking and Partition Search
            - Content-aware partitioning
            - Terminate pointless searches early
            - Prioritize consistency between blocks
        - Motion Estimation and Motion Compensation
            - Global motion estimation
            - Make more proactive use of historical motion data
            - Optimizing the selection of reference frames
        - Quantizer and Bit-Rate Allocation
            - Transitioning from Frame-Level QP to Block-Level Delta Q
            - Introduce time-domain stability constraints
        - Therefore, it is best to implement block-level classification rather than enabling or disabling Screen Content Tools for the entire frame, as games may contain scenes that resemble a desktop environment—though not exclusively so.

## Architecture

Nictus separates the central browser-facing service from the machines that capture and stream media.

```text
Browser
  <-> Router
        <-> Node
              -> Windows Graphics Capture
              -> GPU frame copy
              -> WebRTC video track
              -> GPU BGRA/RGBA to NV12 + low-latency encoder
              -> WebRTC
```

The router serves the browser application and coordinates sessions. Each node registers its capabilities, captures its local desktop and audio, and runs the media session. Media and browser input flow through WebRTC, while previews and static resources are served over HTTP.

The native SDK is centered on Rust and provides the capture orchestration, codec bridge, WebRTC session management, signaling, and input primitives. Applications can use these APIs to create their own hosts, session managers, capture applications, and client experiences without adopting the included router or renderer UI.

The TypeScript SDK builds on the browser-facing protocol and exposes higher-level streaming, media, input, signaling integration, and statistics APIs. Both SDKs are designed so application lifecycle, discovery, UI, storage, authentication, and business logic remain owned by the integrating application.

## Build with Nictus

Use the native Rust SDK to build custom Windows capture and streaming hosts. Use the TypeScript SDK to build browser clients with WebRTC media, remote input, and connection statistics. The included applications demonstrate one complete way to combine those pieces, but they are not required.

## Design Principles

- Keep the newest frame moving instead of accumulating old frames
- Prefer bounded queues and explicit dropping over increasing latency
- Preserve correct reference-frame dependencies and transport recovery
- Separate capture, conversion, encoding, and networking responsibilities
- Measure transport and playback behavior from the real connection

## License

Nictus is released under the [MIT License](LICENSE).
