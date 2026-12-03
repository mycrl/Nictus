//! One capture-backed Nictus media session.
//!
//! The SDK owns display/audio capture, WebRTC tracks, the input data channel,
//! and the signaling state machine. Applications provide a [`MediaSessionSignaling`]
//! implementation and exchange the descriptions and candidates produced by
//! [`MediaSession`].

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Sender, SyncSender, TrySendError, channel, sync_channel},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use capture::{
    AudioCapture, AudioCaptureOptions, AudioFrame as CapturedAudioFrame, AudioSink, Capture,
    CaptureOptions, CapturedFrame, FrameSink, MonitorInfo,
};

use gateway::{RTCSessionDescription as GatewayDescription, Session, Signal};
use hal::{DEFAULT_VIDEO_SLOT_COUNT, Graphics, TextureFormat, TextureSlots};
use input::{Input, InputBounds, InputMessage};
use interop::{IntoGateway, IntoStreaming};
use parking_lot::Mutex;
use streaming::{
    channel::{RTCDataChannel, Sink, SinkListener},
    codec::RTCVideoCodecFactories,
    connection::{
        RTCBitrateSettings, RTCConfigurationBuilder, RTCFieldTrial, RTCFieldTrials,
        RTCPeerConnection,
    },
    cxx::PeerConnectionState,
    description::RTCIceCandidate,
    observer::RTCPeerConnectionObserver,
    track::{
        AudioTrack, MediaStreamError as TrackError, MediaStreamTrack, VideoSenderParameters,
        VideoTrack,
    },
};

use crate::codec::{
    AudioFrame, NictusVideoEncoderFactory, VideoCodec as EncoderImplementation, VideoCodecCatalog,
    VideoCodecId, VideoCodecType, VideoFrame, VideoFrameType,
};

const INPUT_CHANNEL: &str = "input";
const INPUT_QUEUE: usize = 256;
const MIN_VIDEO_BITRATE_BPS: u32 = 500_000;

/// Failure from capture setup, WebRTC signaling, or SDK lifecycle operations.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MediaSessionError {
    /// The selected display could not be used for capture.
    #[error("capture failed: {0}")]
    Capture(#[from] capture::CaptureError),

    /// The shared D3D11 graphics device could not be created or used.
    #[error("graphics failed: {0}")]
    Graphics(#[from] hal::GraphicsError),

    /// System-audio capture could not be created or started.
    #[error("system-audio capture failed: {0}")]
    AudioCapture(#[from] capture::AudioCaptureError),

    /// WebRTC could not create or configure the peer connection.
    #[error("peer connection failed: {0}")]
    Rtc(#[from] streaming::connection::RTCError),

    /// A video or audio track could not be created.
    #[error("media track failed: {0}")]
    Track(#[from] TrackError),

    /// WebRTC could not create an offer or answer.
    #[error("description creation failed: {0}")]
    CreateDescription(#[from] streaming::description::CreateDescriptionError),

    /// WebRTC could not apply a local or remote description.
    #[error("description application failed: {0}")]
    SetDescription(#[from] streaming::description::SetDescriptionError),

    /// WebRTC rejected a remote ICE candidate.
    #[error("ICE candidate failed: {0}")]
    IceCandidate(#[from] streaming::description::AddIceCandidateError),

    /// The input worker thread could not be started.
    #[error("input worker failed: {0}")]
    InputWorker(#[from] std::io::Error),

    /// The configured input backend could not be initialized or used.
    #[error("input backend failed: {0}")]
    Input(#[from] input::InputError),

    /// The capture controller thread could not be started.
    #[error("capture worker failed: {0}")]
    CaptureWorker(std::io::Error),

    /// No display was provided for capture.
    #[error("no display was provided")]
    NoDisplay,

    /// The output resolution contains a zero dimension.
    #[error("video resolution must be greater than zero")]
    InvalidResolution,

    /// Capture and NV12 encoding require even dimensions.
    #[error("video resolution must use even dimensions")]
    OddResolution,

    /// The output frame rate is zero.
    #[error("video FPS must be greater than zero")]
    InvalidFps,

    /// The output bitrate is zero.
    #[error("video bitrate must be greater than zero")]
    InvalidBitrate,

    /// The selected encoder implementation does not match the session codec.
    #[error("encoder implementation does not match the session codec")]
    InvalidEncoderImplementation,

    /// Capture-backed video requires a hardware encoder for D3D11 textures.
    #[error("capture-backed video requires a hardware encoder")]
    HardwareEncoderRequired,

    /// A remote description has already been applied.
    #[error("a remote description is already active")]
    RemoteDescriptionAlreadySet,

    /// The remote SDP is empty.
    #[error("received an empty SDP")]
    EmptySdp,

    /// The SDK has not been initialized by the embedding application.
    #[error("Nictus SDK is not initialized; call nictus::initialize() first")]
    NotInitialized,
}

/// Result type used by the SDK.
pub type Result<T> = std::result::Result<T, MediaSessionError>;

/// Full configuration for one media session.
#[derive(Debug)]
pub struct MediaSessionConfig {
    /// Display selected for capture.
    pub monitor: MonitorInfo,
    /// Optional system-audio loopback configuration.
    pub audio: Option<AudioCaptureOptions>,
    /// Number of ICE candidates gathered before a local description is set.
    pub ice_candidate_pool_size: u8,
    /// Pacer burst interval in milliseconds.
    ///
    /// `None` or `Some(0)` keeps WebRTC's default.
    pub pacer_burst_interval_ms: Option<u32>,
    /// WebRTC field trials applied when creating the peer connection.
    ///
    /// The SDK default prioritizes frame dropping over queue growth and enables
    /// faster bandwidth probing after congestion clears.
    pub field_trials: Option<RTCFieldTrials>,
    /// Optional send-side bandwidth constraints.
    pub bitrate_settings: Option<RTCBitrateSettings>,
    /// Exact encoder implementation, or automatic selection when `None`.
    pub encoder_implementation: Option<EncoderImplementation>,
    /// Whether Windows Graphics Capture includes the cursor.
    pub cursor: bool,
    /// Whether Windows Graphics Capture draws its border.
    pub draw_border: bool,
    /// Whether to accept browser input on the `input` data channel.
    pub input_enabled: bool,
}

impl MediaSessionConfig {
    /// Creates a configuration with default capture and input options.
    pub fn new(monitor: MonitorInfo) -> Self {
        Self {
            monitor,
            audio: None,
            ice_candidate_pool_size: 4,
            pacer_burst_interval_ms: None,
            field_trials: Some(Self::default_field_trials()),
            bitrate_settings: None,
            encoder_implementation: None,
            cursor: true,
            draw_border: false,
            input_enabled: false,
        }
    }

    fn default_field_trials() -> RTCFieldTrials {
        RTCFieldTrials {
            congestion_window_queue_size_ms: Some(250),
            congestion_window_min_bitrate_bps: Some(30_000),
            congestion_window_drop_frame: Some(true),
            alr_probing: Some(true),
            bwe_rapid_recovery_experiment: Some(true),
            custom: vec![RTCFieldTrial {
                name: "WebRTC-AddPacingToCongestionWindowPushback".to_owned(),
                value: "Enabled".to_owned(),
            }],
            ..RTCFieldTrials::default()
        }
    }

    pub(crate) fn validate(&self, session: &Session) -> Result<()> {
        if session.settings.resolution.width == 0 || session.settings.resolution.height == 0 {
            return Err(MediaSessionError::InvalidResolution);
        }

        if !session.settings.resolution.width.is_multiple_of(2)
            || !session.settings.resolution.height.is_multiple_of(2)
        {
            return Err(MediaSessionError::OddResolution);
        }

        if session.settings.fps == 0 {
            return Err(MediaSessionError::InvalidFps);
        }

        if session.settings.bitrate_kbps == 0 {
            return Err(MediaSessionError::InvalidBitrate);
        }

        if self.encoder_implementation.is_some_and(|implementation| {
            implementation.ty() != VideoCodecType::Encoder(session.settings.codec.into_streaming())
        }) {
            return Err(MediaSessionError::InvalidEncoderImplementation);
        }

        Ok(())
    }

    fn select_hardware_encoder(
        &mut self,
        codec: VideoCodecId,
        graphics: &Arc<Graphics>,
    ) -> Result<()> {
        if self.encoder_implementation.is_some_and(|implementation| {
            matches!(implementation, EncoderImplementation::Fallback(_))
        }) {
            return Err(MediaSessionError::HardwareEncoderRequired);
        }

        if self.encoder_implementation.is_none() {
            self.encoder_implementation =
                VideoCodecCatalog::encoder_implementations(codec, graphics)
                    .into_iter()
                    .find(|implementation| {
                        !matches!(implementation, EncoderImplementation::Fallback(_))
                    });
        }

        if self.encoder_implementation.is_none() {
            return Err(MediaSessionError::HardwareEncoderRequired);
        }

        tracing::info!(
            target: "codec.lifecycle",
            codec = ?codec,
            encoder = ?self.encoder_implementation,
            "video encoder selected"
        );

        Ok(())
    }
}

/// SDK lifecycle state independent of WebRTC-specific types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaSessionState {
    /// The peer connection has been created.
    New,
    /// ICE or DTLS negotiation is in progress.
    Connecting,
    /// Media and data can flow.
    Connected,
    /// Connectivity was temporarily lost.
    Disconnected,
    /// The connection failed and cannot recover by itself.
    Failed,
    /// The peer connection closed.
    Closed,
}

impl From<PeerConnectionState> for MediaSessionState {
    fn from(state: PeerConnectionState) -> Self {
        match state {
            PeerConnectionState::PeerConnectionStateNew => Self::New,
            PeerConnectionState::PeerConnectionStateConnecting => Self::Connecting,
            PeerConnectionState::PeerConnectionStateConnected => Self::Connected,
            PeerConnectionState::PeerConnectionStateDisconnected => Self::Disconnected,
            PeerConnectionState::PeerConnectionStateFailed => Self::Failed,
            PeerConnectionState::PeerConnectionStateClose => Self::Closed,
        }
    }
}

/// Callbacks emitted by the SDK.
pub trait MediaSessionSignaling: Send + Sync + 'static {
    /// Receives a gateway signal generated by the SDK.
    ///
    /// Deliver this signal to the gateway session output associated with the
    /// remote browser. For example, when the SDK answers a browser offer, the
    /// callback receives [`Signal::Answer`]; when the SDK creates a local ICE
    /// candidate, it receives [`Signal::IceCandidate`]. Callers must not block
    /// this callback.
    ///
    /// This is the output direction. Signals received from the gateway session
    /// input go to [`MediaSession::on_signal`], not back to this callback.
    fn on_signal(&self, signal: Signal);

    /// Receives media-stream state changes.
    #[allow(unused_variables)]
    fn on_state_change(&self, state: MediaSessionState) {}

    /// Receives asynchronous capture or connection failures.
    #[allow(unused_variables)]
    fn on_error(&self, message: &str) {}
}

/// Signaling implementation that ignores all callbacks.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopMediaSessionSignaling;

impl MediaSessionSignaling for NoopMediaSessionSignaling {
    fn on_signal(&self, _signal: Signal) {}
}

/// One active capture and WebRTC media session.
///
/// Fields are intentionally ordered so capture resources are dropped before
/// the peer connection. [`Drop`] stops the input worker before automatic field
/// destruction.
pub struct MediaSession {
    session: Session,
    signaling: Arc<dyn MediaSessionSignaling>,
    _capture: MediaSessionCaptureController,
    input: Option<Arc<Mutex<MediaSessionInputChannels>>>,
    peer: RTCPeerConnection,
    remote_description: bool,
    pending_candidates: Vec<RTCIceCandidate>,
}

impl MediaSession {
    /// Returns the gateway session associated with this stream.
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Starts negotiation when this SDK instance is the offerer.
    ///
    /// The generated gateway offer is delivered through
    /// [`MediaSessionSignaling::on_signal`]. Send it to the gateway session output
    /// for the remote browser.
    pub async fn start(&mut self) -> Result<()> {
        let offer = self.peer.create_offer().await?;
        self.peer.set_local_description(offer.clone()).await?;
        self.signaling
            .on_signal(Signal::Offer(offer.into_gateway()));

        Ok(())
    }

    /// Handles one signal received from the browser-side gateway session input.
    ///
    /// Forward every [`Signal`] read from the gateway session input to this
    /// method. It applies answers and ICE candidates, or creates and applies an
    /// answer when the browser sent an offer.
    ///
    /// This is the input direction. Signals produced while handling the input
    /// are delivered to the gateway session output through
    /// [`MediaSessionSignaling::on_signal`].
    pub async fn on_signal(&mut self, signal: Signal) -> Result<()> {
        match signal {
            Signal::Offer(offer) => {
                if self.remote_description {
                    return Err(MediaSessionError::RemoteDescriptionAlreadySet);
                }

                self.apply_remote_description(offer).await?;
                let answer = self.peer.create_answer().await?;
                self.peer.set_local_description(answer.clone()).await?;
                self.signaling
                    .on_signal(Signal::Answer(answer.into_gateway()));
            }
            Signal::Answer(answer) => {
                if self.remote_description {
                    return Err(MediaSessionError::RemoteDescriptionAlreadySet);
                }

                self.apply_remote_description(answer).await?;
            }
            Signal::IceCandidate(candidate) => {
                if self.remote_description {
                    self.peer()
                        .add_ice_candidate(candidate.into_streaming())
                        .await?;
                } else {
                    self.pending_candidates.push(candidate.into_streaming());
                }
            }
        }

        Ok(())
    }

    async fn apply_remote_description(&mut self, description: GatewayDescription) -> Result<()> {
        if description.sdp.is_empty() {
            return Err(MediaSessionError::EmptySdp);
        }

        self.peer
            .set_remote_description(description.into_streaming())
            .await?;

        self.remote_description = true;

        for candidate in std::mem::take(&mut self.pending_candidates) {
            self.peer().add_ice_candidate(candidate).await?;
        }

        Ok(())
    }

    fn peer(&self) -> &RTCPeerConnection {
        &self.peer
    }
}

impl Drop for MediaSession {
    fn drop(&mut self) {
        tracing::info!(
            target: "nictus",
            session_id = %self.session.id,
            input = self.input.is_some(),
            "dropping media session; stopping input before capture and WebRTC teardown"
        );

        if let Some(input) = &self.input {
            input.lock().stop();
        }
    }
}

struct MediaSessionObserver {
    signaling: Arc<dyn MediaSessionSignaling>,
    input: Option<Arc<Mutex<MediaSessionInputChannels>>>,
    media_active: Arc<AtomicBool>,
}

struct MediaSessionCaptureStartup {
    config: MediaSessionConfig,
    graphics: Arc<Graphics>,
    video: gateway::VideoSettings,
    video_track: Arc<MediaStreamTrack<VideoTrack>>,
    audio_track: Option<Arc<MediaStreamTrack<AudioTrack>>>,
    signaling: Arc<dyn MediaSessionSignaling>,
    media_active: Arc<AtomicBool>,
}

struct MediaSessionCaptureController {
    stop: Sender<()>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl MediaSessionCaptureController {
    fn new(startup: MediaSessionCaptureStartup) -> Result<Self> {
        let (stop, receiver) = channel();
        let (startup_tx, startup_rx) = channel();
        let worker = std::thread::Builder::new()
            .name("nictus-capture".to_owned())
            .spawn(move || Self::run(receiver, startup, startup_tx))
            .map_err(MediaSessionError::CaptureWorker)?;

        match startup_rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(message)) => {
                let _ = worker.join();

                return Err(MediaSessionError::CaptureWorker(std::io::Error::other(
                    message,
                )));
            }
            Err(_) => {
                let _ = worker.join();

                return Err(MediaSessionError::CaptureWorker(std::io::Error::other(
                    "capture worker exited before publishing startup",
                )));
            }
        }

        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }

    fn run(
        receiver: std::sync::mpsc::Receiver<()>,
        startup: MediaSessionCaptureStartup,
        startup_tx: Sender<std::result::Result<(), String>>,
    ) {
        let audio_capture = match start_audio_capture(
            startup.config.audio.as_ref(),
            startup.audio_track.as_ref(),
            startup.media_active.clone(),
        ) {
            Ok(capture) => capture,
            Err(error) => {
                let _ = startup_tx.send(Err(error.to_string()));
                startup.signaling.on_error(&error.to_string());

                return;
            }
        };

        let screen_capture = match start_screen_capture(
            startup.config.monitor.clone(),
            startup.graphics,
            &startup.config,
            &startup.video,
            startup.video_track,
            &startup.signaling,
            startup.media_active,
        ) {
            Ok(capture) => capture,
            Err(error) => {
                let _ = startup_tx.send(Err(error.to_string()));
                startup.signaling.on_error(&error.to_string());

                return;
            }
        };

        let _captures = (audio_capture, screen_capture);

        tracing::info!(
            target: "capture",
            config = ?startup.config,
            video = ?startup.video,
            audio = startup.audio_track.is_some(),
            "capture session running; frames are gated until WebRTC connects"
        );

        let _ = startup_tx.send(Ok(()));
        let _ = receiver.recv();
    }
}

impl Drop for MediaSessionCaptureController {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }

        tracing::info!(
            target: "capture",
            "capture session worker stopped; audio and screen capture resources released"
        );

        // Matching audio and screen capture owners were dropped by the worker.
    }
}

impl RTCPeerConnectionObserver for MediaSessionObserver {
    fn on_connection_change(&self, state: PeerConnectionState) {
        self.signaling.on_state_change(state.into());
        self.media_active.store(
            state == PeerConnectionState::PeerConnectionStateConnected,
            Ordering::Release,
        );
    }

    fn on_ice_candidate(&self, candidate: RTCIceCandidate) {
        self.signaling
            .on_signal(Signal::IceCandidate(candidate.into_gateway()));
    }

    fn on_data_channel(&self, channel: RTCDataChannel) {
        if channel.label() != INPUT_CHANNEL {
            return;
        }

        let Some(input) = &self.input else {
            return;
        };

        let mut input = input.lock();
        let listener = channel.register_sink(MediaSessionInputSink {
            sender: input.sender.clone(),
            stop: input.stop.clone(),
        });

        input.active.push((channel, listener));
    }
}

struct MediaSessionInputChannels {
    sender: SyncSender<Vec<u8>>,
    stop: Arc<AtomicBool>,
    active: Vec<(RTCDataChannel, SinkListener)>,
}

impl MediaSessionInputChannels {
    fn new(monitor: &MonitorInfo) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = sync_channel::<Vec<u8>>(INPUT_QUEUE);
        let worker_stop = stop.clone();
        let bounds = InputBounds::new(monitor.left, monitor.top, monitor.width, monitor.height);
        let mut input = Input::new(bounds)?;

        std::thread::Builder::new()
            .name("nictus-input".to_owned())
            .spawn(move || {
                while !worker_stop.load(Ordering::Acquire) {
                    let Ok(bytes) = receiver.recv_timeout(Duration::from_millis(100)) else {
                        continue;
                    };

                    match InputMessage::from_msgpack(&bytes) {
                        Ok(message) => {
                            if let Err(error) = input.send(&message) {
                                tracing::warn!(%error, "failed to inject browser input");

                                continue;
                            }
                        }
                        Err(error) => {
                            tracing::warn!(%error, "invalid browser input message");

                            continue;
                        }
                    }
                }
            })
            .map_err(MediaSessionError::InputWorker)?;

        Ok(Self {
            sender,
            stop,
            active: Vec::new(),
        })
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.active.clear();
    }
}

struct MediaSessionInputSink {
    sender: SyncSender<Vec<u8>>,
    stop: Arc<AtomicBool>,
}

impl Sink for MediaSessionInputSink {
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

struct MediaSessionAudioSink {
    track: Arc<MediaStreamTrack<AudioTrack>>,
    media_active: Arc<AtomicBool>,
}

impl AudioSink for MediaSessionAudioSink {
    fn on_audio(&self, frame: &CapturedAudioFrame<'_>) {
        if !self.media_active.load(Ordering::Acquire) {
            return;
        }

        self.track.add_frame(&AudioFrame {
            frames: frame.frames() as usize,
            channels: usize::from(frame.channels()),
            sample_rate: frame.sample_rate() as i32,
            timestamp_ms: frame.timestamp().as_millis() as i64,
            samples: frame.samples().to_vec(),
        });
    }
}

#[derive(Default)]
struct MediaSessionVideoTimestamps {
    // The first delivered frame anchors the Windows Graphics Capture clock to
    // the Unix clock used by WebRTC.
    origin_us: Option<i64>,
    // WGC may occasionally repeat a presentation timestamp. WebRTC rejects
    // non-monotonic frames, so the last value is advanced by at least 1 us.
    last_us: i64,
}

struct MediaSessionVideoSink {
    track: Arc<MediaStreamTrack<VideoTrack>>,
    timestamps: Mutex<MediaSessionVideoTimestamps>,
    failed: AtomicBool,
    signaling: Arc<dyn MediaSessionSignaling>,
    media_active: Arc<AtomicBool>,
}

impl MediaSessionVideoSink {
    fn fail(&self, message: &str) {
        if !self.failed.swap(true, Ordering::AcqRel) {
            tracing::error!("{message}");

            self.signaling.on_error(message);
        }
    }
}

impl FrameSink for MediaSessionVideoSink {
    fn on_frame(&self, frame: &CapturedFrame) {
        if !self.media_active.load(Ordering::Acquire) {
            return;
        }

        let texture = frame.texture().clone();
        let now_us = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_micros() as i64)
            .unwrap_or_default();

        let timestamp_us = {
            let mut timestamps = self.timestamps.lock();

            timestamps.last_us = ((*timestamps
                .origin_us
                .get_or_insert(now_us - frame.timestamp().as_micros() as i64))
                + frame.timestamp().as_micros() as i64)
                .max(timestamps.last_us.saturating_add(1));

            timestamps.last_us
        };

        let rtp_timestamp = ((timestamp_us.max(0) as u128 * 90) / 1000) as u32;
        let video = VideoFrame::d3d11(
            VideoFrameType::Delta,
            texture,
            0,
            frame.width(),
            frame.height(),
            timestamp_us.max(0) as u64,
            rtp_timestamp,
        );

        let accepted = self.track.add_frame(&video);
        if !accepted {
            self.fail("WebRTC rejected the D3D11 video frame");
        }
    }
}

fn start_audio_capture(
    config: Option<&AudioCaptureOptions>,
    track: Option<&Arc<MediaStreamTrack<AudioTrack>>>,
    media_active: Arc<AtomicBool>,
) -> Result<Option<AudioCapture>> {
    let (Some(config), Some(track)) = (config, track) else {
        return Ok(None);
    };

    let mut capture = AudioCapture::new_with_options(
        config.clone(),
        MediaSessionAudioSink {
            track: track.clone(),
            media_active,
        },
    )?;

    capture.start()?;

    Ok(Some(capture))
}

fn start_screen_capture(
    monitor: MonitorInfo,
    graphics: Arc<Graphics>,
    config: &MediaSessionConfig,
    video: &gateway::VideoSettings,
    track: Arc<MediaStreamTrack<VideoTrack>>,
    signaling: &Arc<dyn MediaSessionSignaling>,
    media_active: Arc<AtomicBool>,
) -> Result<Capture> {
    let slots = Arc::new(TextureSlots::new(
        graphics,
        video.resolution.width,
        video.resolution.height,
        TextureFormat::NV12,
        DEFAULT_VIDEO_SLOT_COUNT,
    )?);

    let mut capture = Capture::new_with_options(
        monitor.id,
        slots,
        MediaSessionVideoSink {
            track,
            timestamps: Mutex::new(MediaSessionVideoTimestamps::default()),
            failed: AtomicBool::new(false),
            signaling: signaling.clone(),
            media_active,
        },
        CaptureOptions {
            output_fps: f64::from(video.fps),
            cursor: config.cursor,
            draw_border: config.draw_border,
        },
    )?;

    capture.start()?;

    Ok(capture)
}

/// Creates and starts one capture-backed media session.
///
/// Capture starts while this future runs so device and conversion resources are
/// warm before negotiation completes. Captured audio and video are discarded
/// until WebRTC reports the peer connection as connected. Signals received from
/// the gateway session input are passed to [`MediaSession::on_signal`]. Signals
/// produced while handling them are delivered through
/// [`MediaSessionSignaling::on_signal`].
///
/// The application must call [`crate::initialize`] before this function.
///
/// ```no_run
/// use nictus::{
///     gateway::{self, Session, Signal},
///     session::{MediaSessionConfig, MediaSessionError, MediaSessionSignaling},
///     Nictus,
///     capture,
/// };
///
/// struct Signaling;
///
/// impl MediaSessionSignaling for Signaling {
///     fn on_signal(&self, signal: Signal) {
///         // Send this to the gateway session output associated with the browser.
///         println!("{signal:?}");
///     }
/// }
///
/// # async fn run(session: Session) -> Result<(), MediaSessionError> {
/// nictus::initialize();
/// let nictus = Nictus::new()?;
/// let monitor = capture::list_monitors()
///     .map_err(MediaSessionError::Capture)?
///     .into_iter()
///     .next()
///     .ok_or(MediaSessionError::NoDisplay)?;
/// let mut media_session =
///     nictus.create_media_session(MediaSessionConfig::new(monitor), session, Signaling).await?;
/// // Call `media_session.start().await?` instead when this side is the offerer.
/// // Forward every gateway input signal to the SDK:
/// // for each signal received from the gateway input:
/// // media_session.on_signal(signal).await?;
/// drop(media_session);
/// # Ok(())
/// # }
/// ```
pub async fn create_media_session<H>(
    mut config: MediaSessionConfig,
    session: Session,
    signaling: H,
    graphics: Arc<Graphics>,
) -> Result<MediaSession>
where
    H: MediaSessionSignaling + 'static,
{
    config.validate(&session)?;
    config.select_hardware_encoder(session.settings.codec.into_streaming(), &graphics)?;

    tracing::info!(
        target: "nictus",
        session_id = %session.id,
        config = ?config,
        video = ?session.settings,
        ice_servers = session.ice_servers.len(),
        "starting media session"
    );

    let signaling: Arc<dyn MediaSessionSignaling> = Arc::new(signaling);
    let input = config
        .input_enabled
        .then(|| MediaSessionInputChannels::new(&config.monitor))
        .transpose()?
        .map(|input| Arc::new(Mutex::new(input)));

    let video_track = Arc::new(MediaStreamTrack::<VideoTrack>::new("screen")?);
    let audio_track = config
        .audio
        .as_ref()
        .map(|_| MediaStreamTrack::<AudioTrack>::new("system-audio"))
        .transpose()?
        .map(Arc::new);

    let ice_candidate_pool_size = config.ice_candidate_pool_size;
    let pacer_burst_interval_ms = config.pacer_burst_interval_ms;
    let field_trials = config.field_trials.clone();
    let bitrate_settings = config.bitrate_settings;
    let encoder_implementation = config.encoder_implementation;
    let media_active = Arc::new(AtomicBool::new(false));
    let capture = MediaSessionCaptureController::new(MediaSessionCaptureStartup {
        graphics: graphics.clone(),
        video: session.settings.clone(),
        config,
        video_track: video_track.clone(),
        audio_track: audio_track.clone(),
        signaling: signaling.clone(),
        media_active: media_active.clone(),
    })?;

    let observer = MediaSessionObserver {
        signaling: signaling.clone(),
        input: input.clone(),
        media_active,
    };

    let mut rtc_configuration = RTCConfigurationBuilder::default()
        .set_ice_servers(
            session
                .ice_servers
                .iter()
                .cloned()
                .map(IntoStreaming::into_streaming)
                .collect(),
        )
        .set_ice_candidate_pool_size(ice_candidate_pool_size)
        .set_pacer_burst_interval_ms(pacer_burst_interval_ms);

    if let Some(field_trials) = field_trials {
        rtc_configuration = rtc_configuration.set_field_trials(field_trials);
    }

    let rtc = rtc_configuration.build();
    let encoder_factory = encoder_implementation.map(|codec| {
        Box::new(NictusVideoEncoderFactory::new(
            codec,
            session.settings.codec.into_streaming(),
            graphics.clone(),
        )) as Box<dyn streaming::codec::IVideoEncoderFactory>
    });

    let peer = RTCPeerConnection::new(
        &rtc,
        RTCVideoCodecFactories {
            encoder: encoder_factory,
            decoder: None,
        },
        observer,
    )?;

    if let Some(settings) = bitrate_settings
        && !peer.set_bitrate(settings)
    {
        return Err(streaming::connection::RTCError::SetBitrateFailed.into());
    }

    if let Some(audio_track) = &audio_track {
        peer.add_track(audio_track.as_ref().clone(), "stream")
            .await?;
    }

    let max_bitrate_bps = session.settings.bitrate_kbps.saturating_mul(1000);
    peer.add_video_track(
        video_track.as_ref().clone(),
        "stream",
        VideoSenderParameters {
            min_bitrate_bps: max_bitrate_bps.min(MIN_VIDEO_BITRATE_BPS),
            max_bitrate_bps,
            max_framerate: f64::from(session.settings.fps),
        },
    )
    .await?;

    tracing::info!(
        target: "nictus",
        session_id = %session.id,
        video = ?session.settings,
        encoder = ?encoder_implementation,
        "media session started"
    );

    Ok(MediaSession {
        session,
        signaling,
        _capture: capture,
        input,
        peer,
        remote_description: false,
        pending_candidates: Vec::new(),
    })
}
