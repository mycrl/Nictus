use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{SyncSender, TrySendError, sync_channel},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use capture::{
    AudioCapture, AudioFrame as CapturedAudioFrame, AudioSink, Capture, CaptureOptions,
    CaptureOutput, CapturedFrame, CapturedPixelFormat, FrameLease, FrameSink, ScalingMode,
    VideoOutput, list_audio_devices,
};

use futures_util::{SinkExt, StreamExt};
use gateway::{
    RTCIceCandidate as RpcIceCandidate, RTCSessionDescription as RpcSessionDescription,
    RTCSessionDescriptionType as RpcSessionDescriptionType, Session as SessionConfig, Signal,
    SignalInput, VideoCodec as RpcVideoCodec, VideoSettings as RpcVideoSettings,
};

use input::{Input, InputMessage};
use parking_lot::Mutex;
use streaming::{
    VideoSettings,
    channel::{RTCDataChannel, Sink, SinkListener},
    codec::VideoCodecConfig,
    connection::{RTCConfigurationBuilder, RTCPeerConnection},
    cxx::PeerConnectionState,
    description::RTCIceCandidate,
    frame::{AudioFrame, NativeFrameKind, NativeVideoFrame},
    observer::RTCPeerConnectionObserver,
    track::{AudioTrack, MediaStreamTrack, VideoSenderParameters, VideoTrack},
};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::{config::Config, monitor::Monitor};

const INPUT_CHANNEL: &str = "input";
const INPUT_QUEUE: usize = 256;

/// One host-side RTC session running on a dedicated runtime thread.
pub struct Session;

impl Session {
    /// Spawns a session driven by one input signal stream.
    pub fn spawn(
        output: futures_channel::mpsc::Sender<Signal>,
        input: SignalInput,
        session: SessionConfig,
        config: &Config,
    ) -> Result<()> {
        let session_id = session.id.clone();
        std::thread::Builder::new()
            .name(format!("nictus-session-{session_id}"))
            .spawn({
                let config = config.clone();
                let thread_session_id = session_id.clone();
                move || {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("failed to create session runtime");

                    runtime.block_on(async move {
                        let (failure_tx, failure_rx) = tokio::sync::mpsc::unbounded_channel();
                        let result = async {
                            Runtime::new(output, failure_tx, session, &config)
                                .await?
                                .run(input, failure_rx)
                                .await
                        }
                        .await;

                        if let Err(error) = result {
                            tracing::error!(%thread_session_id, %error, "RTC session failed");
                        }
                    });
                }
            })
            .context("failed to spawn session thread")?;

        Ok(())
    }
}

struct Runtime {
    outbound: futures_channel::mpsc::Sender<Signal>,
    failures: UnboundedSender<String>,
    session_id: String,
    settings: VideoSettings,
    config: Config,
    peer: Option<RTCPeerConnection>,
    video_track: Arc<MediaStreamTrack<VideoTrack>>,
    audio_track: Option<Arc<MediaStreamTrack<AudioTrack>>>,
    input_state: Option<Arc<Mutex<InputChannels>>>,
    audio_capture: Option<AudioCapture>,
    screen_capture: Option<ScreenCapture>,
    remote_description: bool,
    pending_candidates: Vec<RTCIceCandidate>,
}

impl Runtime {
    async fn new(
        outbound: futures_channel::mpsc::Sender<Signal>,
        failures: UnboundedSender<String>,
        session: SessionConfig,
        config: &Config,
    ) -> Result<Self> {
        let SessionConfig {
            id: session_id,
            settings: rpc_settings,
            ice_servers: rpc_ice_servers,
            ..
        } = session;
        let settings = video_settings(rpc_settings);

        let ice_servers = rpc_ice_servers
            .into_iter()
            .map(|server| streaming::connection::RTCIceServer {
                urls: server.urls,
                username: server.username,
                credential: server.credential,
            })
            .collect();

        let rtc_config = RTCConfigurationBuilder::default()
            .set_ice_servers(ice_servers)
            .set_ice_candidate_pool_size(config.streaming.ice_candidate_pool_size)
            .build();

        let codec = settings.codec;
        let input_state = config.input.enabled.then(|| {
            let (stop, sender) = Self::input_worker();
            Arc::new(Mutex::new(InputChannels {
                sender,
                stop,
                active: Vec::new(),
            }))
        });

        let observer = SessionObserver {
            outbound: outbound.clone(),
            failures: failures.clone(),
            input: input_state.clone(),
        };

        let peer = RTCPeerConnection::new(
            &rtc_config,
            VideoCodecConfig {
                encoder: Some(codec),
                decoder: Some(codec),
            },
            observer,
        )?;

        let video_track = Arc::new(MediaStreamTrack::<VideoTrack>::new("screen")?);
        let audio_track = config
            .audio
            .enabled
            .then(|| MediaStreamTrack::<AudioTrack>::new("system-audio").map(Arc::new))
            .transpose()?;

        if let Some(audio_track) = &audio_track {
            peer.add_track(audio_track.as_ref().clone(), "stream")
                .await?;
        }

        peer.add_video_track(
            video_track.as_ref().clone(),
            "stream",
            VideoSenderParameters {
                min_bitrate_bps: settings.bitrate_kbps.saturating_mul(1000) * 3 / 5,
                max_bitrate_bps: settings.bitrate_kbps.saturating_mul(1000),
                max_framerate: f64::from(settings.fps),
            },
        )
        .await?;

        Ok(Self {
            outbound,
            failures,
            session_id,
            settings,
            config: config.clone(),
            peer: Some(peer),
            video_track,
            audio_track,
            input_state,
            audio_capture: None,
            screen_capture: None,
            remote_description: false,
            pending_candidates: Vec::new(),
        })
    }

    async fn run(
        mut self,
        mut input: SignalInput,
        mut failures: UnboundedReceiver<String>,
    ) -> Result<()> {
        let result = loop {
            tokio::select! {
                signal = input.next() => {
                    let Some(signal) = signal else {
                        break Ok(());
                    };

                    if let Err(error) = self.handle_signal(signal).await {
                        break Err(error);
                    }
                }
                failure = failures.recv() => {
                    break failure.map_or(Ok(()), |message| Err(anyhow::anyhow!(message)));
                }
            }
        };

        self.stop();

        result
    }

    async fn handle_signal(&mut self, signal: Signal) -> Result<()> {
        match signal {
            Signal::Offer(description) => {
                if self.remote_description {
                    tracing::warn!(%self.session_id, "ignored an additional browser offer");

                    return Ok(());
                }

                if description.sdp.is_empty() {
                    bail!("received an empty SDP");
                }

                self.peer
                    .as_ref()
                    .expect("peer is live until cleanup")
                    .set_remote_description(rtc_description(description))
                    .await?;

                self.remote_description = true;
                self.flush_candidates().await?;

                let peer = self.peer.as_ref().expect("peer is live until cleanup");
                let answer = peer.create_answer().await?;
                peer.set_local_description(answer.clone()).await?;
                self.send(Signal::Answer(rpc_description(answer))).await?;

                self.start_captures()?;
            }
            Signal::Answer(description) => {
                if description.sdp.is_empty() {
                    bail!("received an empty SDP");
                }

                self.peer
                    .as_ref()
                    .expect("peer is live until cleanup")
                    .set_remote_description(rtc_description(description))
                    .await?;

                self.remote_description = true;
                self.flush_candidates().await?;
            }
            Signal::IceCandidate(candidate) => {
                if self.remote_description {
                    self.peer
                        .as_ref()
                        .expect("peer is live until cleanup")
                        .add_ice_candidate(rtc_candidate(candidate))
                        .await?;
                } else {
                    self.pending_candidates.push(rtc_candidate(candidate));
                }
            }
        }

        Ok(())
    }

    async fn flush_candidates(&mut self) -> Result<()> {
        for candidate in self.pending_candidates.drain(..) {
            self.peer
                .as_ref()
                .expect("peer is live until cleanup")
                .add_ice_candidate(candidate)
                .await?;
        }

        Ok(())
    }

    fn start_captures(&mut self) -> Result<()> {
        self.audio_capture = self.audio_capture()?;
        self.screen_capture = Some(ScreenCapture::start(
            &self.config,
            &self.settings,
            self.video_track.clone(),
            self.failures.clone(),
        )?);

        Ok(())
    }

    fn audio_capture(&self) -> Result<Option<AudioCapture>> {
        let Some(track) = self.audio_track.as_ref() else {
            return Ok(None);
        };

        let requested = self.config.audio.device.as_deref();
        let device = match (requested, list_audio_devices()) {
            (Some(requested), Ok(devices))
                if devices.iter().any(|device| device.name == requested) =>
            {
                Some(requested)
            }
            (Some(requested), Ok(_)) => {
                tracing::warn!(%requested, "configured audio device is unavailable; using default");

                None
            }
            (device, Err(error)) => {
                tracing::warn!(%error, "failed to enumerate audio devices");

                device
            }
            (None, Ok(_)) => None,
        };

        let mut capture = AudioCapture::new(
            device,
            RtcAudioSink {
                track: track.clone(),
            },
        )
        .context("failed to initialize system audio capture")?;

        capture
            .start()
            .context("failed to start system audio capture")?;

        Ok(Some(capture))
    }

    fn stop(&mut self) {
        let started = Instant::now();

        if let Some(mut audio) = self.audio_capture.take() {
            let audio_started = Instant::now();
            let _ = audio.stop();

            tracing::debug!(
                session_id = %self.session_id,
                elapsed_ms = audio_started.elapsed().as_secs_f64() * 1000.0,
                "audio capture stopped"
            );
        }

        if let Some(input) = self.input_state.take() {
            let mut input = input.lock();

            input.stop.store(true, Ordering::Release);
            input.active.clear();
        }

        if let Some(peer) = self.peer.take() {
            let peer_started = Instant::now();
            drop(peer);

            tracing::debug!(
                session_id = %self.session_id,
                elapsed_ms = peer_started.elapsed().as_secs_f64() * 1000.0,
                "WebRTC peer connection closed"
            );
        }

        if self.screen_capture.take().is_some() {
            tracing::debug!(
                session_id = %self.session_id,
                elapsed_ms = started.elapsed().as_secs_f64() * 1000.0,
                "screen capture stopped"
            );
        }

        tracing::debug!(
            session_id = %self.session_id,
            elapsed_ms = started.elapsed().as_secs_f64() * 1000.0,
            "session capture pipeline stopped"
        );
    }

    async fn send(&self, signal: Signal) -> Result<()> {
        self.outbound
            .clone()
            .send(signal)
            .await
            .map_err(|_| anyhow::anyhow!("session signal channel is closed"))
    }

    fn input_worker() -> (Arc<AtomicBool>, SyncSender<Vec<u8>>) {
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = sync_channel::<Vec<u8>>(INPUT_QUEUE);
        let worker_stop = stop.clone();

        std::thread::Builder::new()
            .name("nictus-input".to_owned())
            .spawn(move || {
                let input = Input;

                while !worker_stop.load(Ordering::Acquire) {
                    let Ok(bytes) = receiver.recv_timeout(Duration::from_millis(100)) else {
                        continue;
                    };

                    match InputMessage::from_msgpack(&bytes) {
                        Ok(message) => {
                            if let Err(error) = input.send(&message) {
                                tracing::warn!(%error, "failed to inject browser input");
                            }
                        }
                        Err(error) => {
                            tracing::warn!(%error, "invalid browser input message");
                        }
                    }
                }
            })
            .expect("failed to start input worker");

        (stop, sender)
    }
}

struct SessionObserver {
    outbound: futures_channel::mpsc::Sender<Signal>,
    failures: UnboundedSender<String>,
    input: Option<Arc<Mutex<InputChannels>>>,
}

impl RTCPeerConnectionObserver for SessionObserver {
    fn on_connection_change(&self, state: PeerConnectionState) {
        if state == PeerConnectionState::PeerConnectionStateFailed {
            let _ = self
                .failures
                .send("WebRTC peer connection failed".to_owned());
        }
    }

    fn on_ice_candidate(&self, candidate: RTCIceCandidate) {
        let _ = self
            .outbound
            .clone()
            .try_send(Signal::IceCandidate(rpc_candidate(candidate)));
    }

    fn on_data_channel(&self, channel: RTCDataChannel) {
        if channel.label() != INPUT_CHANNEL {
            return;
        }

        let Some(input) = &self.input else {
            tracing::warn!(
                label = channel.label(),
                "[input].enabled is false; browser input channel ignored"
            );

            return;
        };

        let mut input = input.lock();
        let listener = channel.register_sink(InputSink {
            sender: input.sender.clone(),
            stop: input.stop.clone(),
        });

        input.active.push((channel, listener));
        tracing::info!("browser input channel attached");
    }
}

struct InputChannels {
    sender: SyncSender<Vec<u8>>,
    stop: Arc<AtomicBool>,
    active: Vec<(RTCDataChannel, SinkListener)>,
}

struct InputSink {
    sender: SyncSender<Vec<u8>>,
    stop: Arc<AtomicBool>,
}

impl Sink for InputSink {
    fn sink(&self, bytes: &[u8]) -> bool {
        match self.sender.try_send(bytes.to_vec()) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => false,
            Err(TrySendError::Disconnected(_)) => {
                self.stop.store(true, Ordering::Release);
                false
            }
        }
    }

    fn close(&self) {
        self.stop.store(true, Ordering::Release);
    }
}

struct RtcAudioSink {
    track: Arc<MediaStreamTrack<AudioTrack>>,
}

impl AudioSink for RtcAudioSink {
    fn on_audio(&self, frame: &CapturedAudioFrame<'_>) {
        self.track.add_frame(&AudioFrame {
            frames: frame.frames() as usize,
            channels: usize::from(frame.channels()),
            sample_rate: frame.sample_rate() as i32,
            timestamp_ms: frame.timestamp().as_millis() as i64,
            samples: frame.samples().to_vec(),
        });
    }
}

struct ScreenCapture {
    _capture: Capture,
}

impl ScreenCapture {
    fn start(
        config: &Config,
        settings: &VideoSettings,
        track: Arc<MediaStreamTrack<VideoTrack>>,
        failures: UnboundedSender<String>,
    ) -> Result<Self> {
        let monitor = Monitor::find(config.capture.monitor.as_deref())?;

        let mut capture = Capture::new_with_options(
            monitor.id,
            ScreenSink {
                track,
                origin_us: Mutex::new(None),
                failed: AtomicBool::new(false),
                failures,
            },
            CaptureOptions {
                output_fps: f64::from(settings.fps),
                cursor: config.capture.cursor,
                draw_border: config.capture.draw_border,
                output: CaptureOutput::Converted(VideoOutput {
                    width: settings.resolution.width,
                    height: settings.resolution.height,
                    format: CapturedPixelFormat::Nv12,
                    scaling: ScalingMode::Stretch,
                    shared: true,
                }),
            },
        )
        .map_err(|error| anyhow::anyhow!(error))?;

        capture.start().map_err(|error| anyhow::anyhow!(error))?;

        Ok(Self { _capture: capture })
    }
}

struct ScreenSink {
    track: Arc<MediaStreamTrack<VideoTrack>>,
    origin_us: Mutex<Option<i64>>,
    failed: AtomicBool,
    failures: UnboundedSender<String>,
}

impl ScreenSink {
    fn fail(&self, message: &str) {
        if !self.failed.swap(true, Ordering::AcqRel) {
            tracing::error!("{message}");
            let _ = self.failures.send(message.to_owned());
        }
    }
}

impl FrameSink for ScreenSink {
    fn on_frame(&self, frame: &CapturedFrame<'_>) {
        let Some(lease) = frame.retain() else {
            self.fail("librtc requires a retained converted video frame");

            return;
        };

        let now_us = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_micros() as i64)
            .unwrap_or_default();

        let origin = {
            let mut origin = self.origin_us.lock();
            *origin.get_or_insert(now_us - frame.timestamp().as_micros() as i64)
        };

        let timestamp_us = origin + frame.timestamp().as_micros() as i64;
        let release_context = Box::into_raw(Box::new(lease)).cast::<std::ffi::c_void>();
        let native = NativeVideoFrame {
            kind: NativeFrameKind::D3D11Texture,
            device: frame.device_raw(),
            object: frame.texture_raw(),
            array_index: 0,
            format: frame.dxgi_format(),
            width: frame.width(),
            height: frame.height(),
            timestamp_us,
            rtp_timestamp: ((timestamp_us.max(0) as u128 * 90) / 1000) as u32,
            release: Some(release_video_frame),
            release_context,
        };

        if !self.track.add_native_frame(&native) {
            frame.discard_shared();

            unsafe {
                drop(Box::from_raw(release_context.cast::<FrameLease>()));
            }

            self.fail("librtc rejected the converted D3D11 video frame");
        }
    }
}

unsafe extern "C" fn release_video_frame(context: *mut std::ffi::c_void) {
    if context.is_null() {
        return;
    }

    unsafe {
        drop(Box::from_raw(context.cast::<FrameLease>()));
    }
}

fn video_settings(settings: RpcVideoSettings) -> VideoSettings {
    VideoSettings {
        codec: match settings.codec {
            RpcVideoCodec::H264 => streaming::codec::VideoCodecId::H264,
            RpcVideoCodec::Av1 => streaming::codec::VideoCodecId::Av1,
        },
        resolution: streaming::VideoResolution {
            width: settings.resolution.width,
            height: settings.resolution.height,
        },
        fps: settings.fps,
        bitrate_kbps: settings.bitrate_kbps,
    }
}

fn rtc_description(
    description: RpcSessionDescription,
) -> streaming::description::RTCSessionDescription {
    streaming::description::RTCSessionDescription {
        kind: match description.kind {
            RpcSessionDescriptionType::Offer => {
                streaming::description::RTCSessionDescriptionType::Offer
            }
            RpcSessionDescriptionType::PrAnswer => {
                streaming::description::RTCSessionDescriptionType::PrAnswer
            }
            RpcSessionDescriptionType::Answer => {
                streaming::description::RTCSessionDescriptionType::Answer
            }
            RpcSessionDescriptionType::Rollback => {
                streaming::description::RTCSessionDescriptionType::Rollback
            }
        },
        sdp: description.sdp,
    }
}

fn rpc_description(
    description: streaming::description::RTCSessionDescription,
) -> RpcSessionDescription {
    RpcSessionDescription {
        kind: match description.kind {
            streaming::description::RTCSessionDescriptionType::Offer => {
                RpcSessionDescriptionType::Offer
            }
            streaming::description::RTCSessionDescriptionType::PrAnswer => {
                RpcSessionDescriptionType::PrAnswer
            }
            streaming::description::RTCSessionDescriptionType::Answer => {
                RpcSessionDescriptionType::Answer
            }
            streaming::description::RTCSessionDescriptionType::Rollback => {
                RpcSessionDescriptionType::Rollback
            }
        },
        sdp: description.sdp,
    }
}

fn rtc_candidate(candidate: RpcIceCandidate) -> RTCIceCandidate {
    RTCIceCandidate {
        candidate: candidate.candidate,
        sdp_mid: candidate.sdp_mid,
        sdp_mline_index: candidate.sdp_mline_index,
    }
}

fn rpc_candidate(candidate: RTCIceCandidate) -> RpcIceCandidate {
    RpcIceCandidate {
        candidate: candidate.candidate,
        sdp_mid: candidate.sdp_mid,
        sdp_mline_index: candidate.sdp_mline_index,
    }
}
