//! Video codec selection and the Rust implementation of WebRTC's codec
//! interfaces.
//!
//! Rust owns encoder and decoder state. C++ exposes thin adapters that forward
//! WebRTC calls through the C ABI in [`crate::cxx`]. The adapters retain
//! WebRTC's lifecycle and rate-control behavior while encoded and decoded
//! media are produced by the `nictus-codec` crate.

use std::{
    collections::HashMap,
    ffi::c_char,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr, slice, str,
    sync::Arc,
};

use anyhow::{Result, anyhow};
use codec as nictus_codec;
use hal::{EncoderHardware, HardwareBackend};
use parking_lot::Mutex;

use crate::{cxx, media::video_frame_from_raw};

pub use nictus_codec::VideoCodecId;

const STATUS_OK: cxx::ICodecStatus = cxx::ICodecStatusOk as cxx::ICodecStatus;
const STATUS_INVALID_ARGUMENT: cxx::ICodecStatus =
    cxx::ICodecStatusInvalidArgument as cxx::ICodecStatus;
const STATUS_UNSUPPORTED: cxx::ICodecStatus = cxx::ICodecStatusUnsupported as cxx::ICodecStatus;
const STATUS_RESOURCE_EXHAUSTED: cxx::ICodecStatus =
    cxx::ICodecStatusResourceExhausted as cxx::ICodecStatus;
const STATUS_INTERNAL: cxx::ICodecStatus = cxx::ICodecStatusInternal as cxx::ICodecStatus;
const STATUS_PENDING: cxx::ICodecStatus = cxx::ICodecStatusPending as cxx::ICodecStatus;

const ABI_CODEC_AV1: cxx::ICodecVideoCodecId = cxx::ICodecVideoCodecAV1 as cxx::ICodecVideoCodecId;
const ABI_CODEC_H264: cxx::ICodecVideoCodecId =
    cxx::ICodecVideoCodecH264 as cxx::ICodecVideoCodecId;
const ABI_FRAME_KEY: cxx::ICodecVideoFrameType =
    cxx::ICodecVideoFrameTypeKey as cxx::ICodecVideoFrameType;
const ABI_FRAME_DELTA: cxx::ICodecVideoFrameType =
    cxx::ICodecVideoFrameTypeDelta as cxx::ICodecVideoFrameType;
const ABI_MODE_SCREENSHARE: cxx::ICodecVideoCodecMode =
    cxx::ICodecVideoCodecModeScreenshare as cxx::ICodecVideoCodecMode;

fn codec_sdp_name(codec: VideoCodecId) -> &'static str {
    match codec {
        VideoCodecId::AV1 => "AV1",
        VideoCodecId::H264 => "H264",
    }
}

fn codec_to_abi(codec: VideoCodecId) -> cxx::ICodecVideoCodecId {
    match codec {
        VideoCodecId::AV1 => ABI_CODEC_AV1,
        VideoCodecId::H264 => ABI_CODEC_H264,
    }
}

fn codec_from_abi(codec: cxx::ICodecVideoCodecId) -> Option<VideoCodecId> {
    match codec {
        ABI_CODEC_AV1 => Some(VideoCodecId::AV1),
        ABI_CODEC_H264 => Some(VideoCodecId::H264),
        _ => None,
    }
}

/// One video codec this build can encode and/or decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoCodecInfo {
    /// Codec identity.
    pub id: VideoCodecId,
    /// SDP format name.
    pub sdp_name: &'static str,
    /// Whether an encoder backend is available.
    pub encoder_available: bool,
    /// Whether a decoder backend is available.
    pub decoder_available: bool,
    /// Whether the encoder backend uses hardware acceleration.
    pub encoder_hardware: bool,
    /// Whether the decoder backend uses hardware acceleration.
    pub decoder_hardware: bool,
}

/// Encoder and decoder codec selection for one peer connection.
///
/// `None` leaves that video direction unavailable. A selected codec uses the
/// Rust implementation when a suitable backend is available.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VideoCodecConfig {
    /// Codec used to encode outgoing video.
    pub encoder: Option<VideoCodecId>,
    /// Codec used to decode incoming video.
    pub decoder: Option<VideoCodecId>,
}

impl VideoCodecConfig {
    /// Selects `codec` for both directions.
    pub fn symmetric(codec: VideoCodecId) -> Self {
        Self {
            encoder: Some(codec),
            decoder: Some(codec),
        }
    }
}

/// Returns every video codec with an encoder backend available in this build.
///
/// Decoding is reported as unavailable until `nictus-codec` exposes a decoder
/// implementation.
pub fn available_video_codecs() -> Vec<VideoCodecInfo> {
    [VideoCodecId::H264, VideoCodecId::AV1]
        .into_iter()
        .filter_map(|id| {
            let implementations =
                nictus_codec::RuntimeCodecProbe::probe(nictus_codec::VideoCodecType::Encoder(id));
            let encoder_available = !implementations.is_empty();
            if !encoder_available {
                return None;
            }

            Some(VideoCodecInfo {
                id,
                sdp_name: codec_sdp_name(id),
                encoder_available,
                decoder_available: false,
                encoder_hardware: implementations
                    .iter()
                    .any(|codec| !matches!(codec, nictus_codec::VideoCodec::Fallback(_))),
                decoder_hardware: false,
            })
        })
        .collect()
}

/// Returns the first codec with an available encoder, preferring hardware.
pub fn default_encoder_codec() -> Option<VideoCodecId> {
    let codecs = available_video_codecs();
    codecs
        .iter()
        .find(|codec| codec.encoder_available && codec.encoder_hardware)
        .or_else(|| codecs.iter().find(|codec| codec.encoder_available))
        .map(|codec| codec.id)
}

/// Returns the first codec with an available Rust decoder.
///
/// `nictus-codec` does not expose a decoder backend yet, so this currently
/// always returns `None`.
pub fn default_decoder_codec() -> Option<VideoCodecId> {
    None
}

/// One codec format offered by a factory.
///
/// Each Rust factory serves one canonical profile: H.264 High or AV1 Profile 0.
/// The C++ adapter expands the identity into the WebRTC-specific SDP parameters
/// and validates them before creating or querying an encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SdpVideoFormat {
    /// Codec advertised by the factory.
    pub codec_id: VideoCodecId,
}

impl From<VideoCodecId> for SdpVideoFormat {
    fn from(codec_id: VideoCodecId) -> Self {
        Self { codec_id }
    }
}

/// Encoder support information for one negotiated format.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CodecSupport {
    /// Whether the requested format can be encoded.
    pub is_supported: bool,
    /// Whether WebRTC may prefer the implementation when power is constrained.
    pub is_power_efficient: bool,
}

/// Intended media mode reported to the encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodecMode {
    /// Interactive real-time video.
    RealtimeVideo,
    /// Screen sharing with mostly static content.
    Screensharing,
}

/// Encoder settings derived from WebRTC's negotiated video codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoCodecSettings {
    /// Codec selected for this stream.
    pub ty: VideoCodecId,
    /// Negotiated width in pixels.
    pub width: u16,
    /// Negotiated height in pixels.
    pub height: u16,
    /// Initial target bitrate in bits per second.
    pub start_bitrate: u32,
    /// Maximum target bitrate in bits per second.
    pub max_bitrate: u32,
    /// Minimum target bitrate in bits per second.
    pub min_bitrate: u32,
    /// Maximum encoding frame rate.
    pub max_framerate: u32,
    /// Whether the encoder should currently produce frames.
    pub active: bool,
    /// Maximum QP accepted by the sender.
    pub qp_max: u64,
    /// Intended media mode.
    pub mode: VideoCodecMode,
}

/// One compressed video image.
#[derive(Clone)]
pub struct EncodedImage {
    /// Complete codec bitstream for this image.
    pub data: Arc<[u8]>,
    /// Whether this image is a key frame or a delta frame.
    pub ty: nictus_codec::VideoFrameType,
    /// Encoded width in pixels.
    pub width: u32,
    /// Encoded height in pixels.
    pub height: u32,
    /// RTP timestamp using the 90 kHz video clock.
    pub rtp_timestamp: u32,
    /// Capture timestamp in microseconds, when available.
    pub capture_timestamp_us: i64,
}

/// Encoder capabilities exposed to WebRTC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncoderInfo {
    /// Human-readable encoder implementation name.
    pub implementation_name: String,
    /// Whether frames are encoded by dedicated hardware.
    pub is_hardware_accelerated: bool,
    /// Whether the encoder accepts native GPU frames.
    pub supports_native_handle: bool,
    /// Whether the encoder owns rate control and therefore should not be
    /// filtered by WebRTC's software rate controller.
    pub has_trusted_rate_controller: bool,
    /// Resolution alignment requested from WebRTC.
    pub requested_resolution_alignment: u32,
}

/// Runtime rate-control update supplied by WebRTC.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RateControlParameters {
    /// Target bitrate requested by WebRTC in bits per second.
    pub target_bitrate: u32,
    /// Adjusted bitrate selected by WebRTC in bits per second.
    pub bitrate: u32,
    /// Target frame rate in frames per second.
    pub fps: f32,
    /// Estimated network bandwidth in bits per second.
    pub bandwidth: u32,
}

/// Immutable options passed when an encoder is initialized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoEncoderOptions {
    /// Number of CPU cores reported by WebRTC.
    pub number_of_cores: u32,
    /// Maximum encoded payload size in bytes.
    pub max_payload_size: usize,
    /// Optional cap on encoder threads.
    pub encoder_thread_limit: Option<u32>,
}

/// One stateful video encoder.
pub trait VideoEncoder: Send {
    /// Returns current encoder capabilities.
    fn get_encoder_info(&self) -> EncoderInfo;

    /// Initializes or reconfigures the stream.
    fn init(&mut self, settings: VideoCodecSettings, options: VideoEncoderOptions) -> Result<()>;

    /// Submits one frame.
    fn encode(
        &mut self,
        frame: nictus_codec::VideoFrame,
        types: &[nictus_codec::VideoFrameType],
    ) -> Result<()>;

    /// Returns the next compressed image, or `None` when no packet is ready.
    fn next_encoded_image(&mut self) -> Result<Option<EncodedImage>>;

    /// Applies updated network and frame-rate targets.
    fn set_rates(&mut self, parameters: RateControlParameters) -> Result<()>;

    /// Releases stream resources while keeping the object safe to drop.
    fn release(&mut self);
}

/// Creates encoder instances for one negotiated codec.
pub trait VideoEncoderFactory: Send + Sync {
    /// Formats this factory can produce.
    fn get_supported_formats(&self) -> Vec<SdpVideoFormat>;

    /// Reports support for a format and optional scalability mode.
    fn query_codec_support(
        &self,
        format: &SdpVideoFormat,
        scalability_mode: Option<&str>,
    ) -> CodecSupport;

    /// Creates an encoder for `format`.
    fn create(&self, format: &SdpVideoFormat) -> Result<Box<dyn VideoEncoder>>;
}

/// Decoder-specific initialization settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoDecoderSettings {
    /// Codec selected for this decoder.
    pub ty: VideoCodecId,
}

/// Immutable options passed when a decoder is initialized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoDecoderOptions {
    /// Number of CPU cores reported by WebRTC.
    pub number_of_cores: u32,
    /// Maximum compressed payload size in bytes.
    pub max_payload_size: usize,
}

/// One stateful video decoder.
pub trait VideoDecoder: Send {
    /// Initializes or reconfigures the decoder.
    fn init(&mut self, settings: VideoDecoderSettings, options: VideoDecoderOptions) -> Result<()>;

    /// Submits one compressed image.
    fn decode(
        &mut self,
        image: EncodedImage,
        missing_frames: bool,
        render_time_ms: i64,
    ) -> Result<()>;

    /// Returns the next decoded frame, or `None` when no frame is ready.
    fn next_decoded_image(&mut self) -> Result<Option<nictus_codec::VideoFrame>>;

    /// Releases stream resources while keeping the object safe to drop.
    fn release(&mut self);
}

/// Creates decoder instances for one negotiated codec.
pub trait VideoDecoderFactory: Send + Sync {
    /// Formats this factory can decode.
    fn get_supported_formats(&self) -> Vec<SdpVideoFormat>;

    /// Creates a decoder for `format`.
    fn create(&self, format: &SdpVideoFormat) -> Result<Box<dyn VideoDecoder>>;
}

#[derive(Debug, Clone, Copy)]
enum BridgeError {
    InvalidArgument(&'static str),
    Unsupported(&'static str),
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidArgument(message) | Self::Unsupported(message) => {
                formatter.write_str(message)
            }
        }
    }
}

impl std::error::Error for BridgeError {}

struct NictusVideoEncoderFactory {
    codec: nictus_codec::VideoCodec,
    codec_id: VideoCodecId,
}

impl VideoEncoderFactory for NictusVideoEncoderFactory {
    fn get_supported_formats(&self) -> Vec<SdpVideoFormat> {
        vec![self.codec_id.into()]
    }

    fn query_codec_support(
        &self,
        format: &SdpVideoFormat,
        scalability_mode: Option<&str>,
    ) -> CodecSupport {
        CodecSupport {
            is_supported: format.codec_id == self.codec_id
                && scalability_mode
                    .is_none_or(|mode| mode.is_empty() || mode.eq_ignore_ascii_case("L1T1")),
            is_power_efficient: !matches!(self.codec, nictus_codec::VideoCodec::Fallback(_)),
        }
    }

    fn create(&self, format: &SdpVideoFormat) -> Result<Box<dyn VideoEncoder>> {
        if format.codec_id != self.codec_id {
            return Err(anyhow!(BridgeError::Unsupported(
                "requested encoder codec does not match this factory"
            )));
        }

        Ok(Box::new(NictusVideoEncoder {
            codec: self.codec,
            codec_id: self.codec_id,
            settings: None,
            encoder: None,
            pending_metadata: HashMap::new(),
            last_metadata: None,
        }))
    }
}

#[derive(Debug, Clone, Copy)]
struct FrameMetadata {
    rtp_timestamp: u32,
    capture_timestamp_us: i64,
}

struct NictusVideoEncoder {
    codec: nictus_codec::VideoCodec,
    codec_id: VideoCodecId,
    settings: Option<VideoCodecSettings>,
    encoder: Option<nictus_codec::VideoEncoder>,
    pending_metadata: HashMap<i64, FrameMetadata>,
    last_metadata: Option<FrameMetadata>,
}

impl NictusVideoEncoder {
    fn create_hardware(&self) -> Result<Option<EncoderHardware>> {
        Ok(match self.codec {
            nictus_codec::VideoCodec::Nvidia(_) => {
                Some(EncoderHardware::new(HardwareBackend::Nvidia)?)
            }
            nictus_codec::VideoCodec::Qsv(_) => Some(EncoderHardware::new(HardwareBackend::Intel)?),
            nictus_codec::VideoCodec::Fallback(_) => None,
        })
    }

    fn create_backend(&self, settings: VideoCodecSettings) -> Result<nictus_codec::VideoEncoder> {
        let fps = settings.max_framerate.clamp(1, u32::from(u8::MAX)) as u8;
        let min_bitrate = settings.min_bitrate.max(1);
        let max_bitrate = settings.max_bitrate.max(min_bitrate);
        let bitrate = settings.start_bitrate.clamp(min_bitrate, max_bitrate);
        let hardware = self.create_hardware()?;

        Ok(nictus_codec::VideoEncoder::new(
            nictus_codec::VideoEncoderOptions {
                codec: self.codec,
                width: u32::from(settings.width),
                height: u32::from(settings.height),
                fps,
                bitrate,
                max_bitrate,
                min_bitrate,
            },
            hardware,
        )?)
    }
}

impl VideoEncoder for NictusVideoEncoder {
    fn get_encoder_info(&self) -> EncoderInfo {
        let hardware = !matches!(self.codec, nictus_codec::VideoCodec::Fallback(_));

        EncoderInfo {
            implementation_name: format!("ffmpeg-{}", self.codec.codec_name()),
            is_hardware_accelerated: hardware,
            supports_native_handle: hardware,
            has_trusted_rate_controller: true,
            requested_resolution_alignment: 2,
        }
    }

    fn init(&mut self, settings: VideoCodecSettings, _options: VideoEncoderOptions) -> Result<()> {
        if settings.ty != self.codec_id {
            return Err(anyhow!(BridgeError::InvalidArgument(
                "encoder settings use a different codec"
            )));
        }

        if settings.width == 0 || settings.height == 0 || settings.max_framerate == 0 {
            return Err(anyhow!(BridgeError::InvalidArgument(
                "encoder dimensions and frame rate must be non-zero"
            )));
        }

        self.settings = Some(settings);
        self.encoder = None;
        self.pending_metadata.clear();
        self.last_metadata = None;
        Ok(())
    }

    fn encode(
        &mut self,
        mut frame: nictus_codec::VideoFrame,
        types: &[nictus_codec::VideoFrameType],
    ) -> Result<()> {
        let settings = self.settings.ok_or_else(|| {
            anyhow!(BridgeError::InvalidArgument(
                "encoder must be initialized before encoding"
            ))
        })?;
        if types.contains(&nictus_codec::VideoFrameType::Key) {
            frame.ty = nictus_codec::VideoFrameType::Key;
        } else if !types.is_empty() {
            frame.ty = nictus_codec::VideoFrameType::Delta;
        }

        let metadata = FrameMetadata {
            rtp_timestamp: frame.rtp_timestamp,
            capture_timestamp_us: frame.timestamp_us.min(i64::MAX as u64) as i64,
        };
        let pts = (u128::from(frame.timestamp_us) * 90 / 1000).min(i64::MAX as u128) as i64;

        if self.encoder.is_none() {
            self.encoder = Some(self.create_backend(settings)?);
        }

        let encoder = self.encoder.as_mut().expect("encoder was initialized");
        let _ = encoder.encode(frame)?;
        self.pending_metadata.insert(pts, metadata);
        self.last_metadata = Some(metadata);
        Ok(())
    }

    fn next_encoded_image(&mut self) -> Result<Option<EncodedImage>> {
        let Some(encoder) = self.encoder.as_mut() else {
            return Ok(None);
        };

        let packet = match encoder.next_packet()? {
            std::task::Poll::Ready(packet) => packet,
            std::task::Poll::Pending => return Ok(None),
        };
        let settings = self.settings.expect("initialized encoder has settings");
        let metadata = self
            .pending_metadata
            .remove(&packet.pts())
            .or(self.last_metadata)
            .unwrap_or(FrameMetadata {
                rtp_timestamp: 0,
                capture_timestamp_us: 0,
            });
        Ok(Some(EncodedImage {
            data: Arc::from(packet.bytes()),
            ty: if packet.is_keyframe() {
                nictus_codec::VideoFrameType::Key
            } else {
                nictus_codec::VideoFrameType::Delta
            },
            width: u32::from(settings.width),
            height: u32::from(settings.height),
            rtp_timestamp: metadata.rtp_timestamp,
            capture_timestamp_us: metadata.capture_timestamp_us,
        }))
    }

    fn set_rates(&mut self, parameters: RateControlParameters) -> Result<()> {
        let Some(mut settings) = self.settings else {
            return Ok(());
        };
        let bitrate = if parameters.bitrate == 0 {
            parameters.target_bitrate
        } else {
            parameters.bitrate
        }
        .max(1);
        let fps = if parameters.fps.is_finite() && parameters.fps > 0.0 {
            parameters.fps.round().min(u32::MAX as f32) as u32
        } else {
            settings.max_framerate
        };

        let min_bitrate = settings.min_bitrate.max(1);
        let max_bitrate = settings.max_bitrate.max(min_bitrate);
        // WebRTC suggestions stay authoritative inside the configured bounds.
        let bitrate = bitrate.clamp(min_bitrate, max_bitrate);
        settings.start_bitrate = bitrate;
        settings.max_framerate = fps;
        self.settings = Some(settings);

        if let Some(encoder) = self.encoder.as_mut() {
            encoder.set_rates(bitrate, max_bitrate, fps)?;
        }

        let _ = parameters.bandwidth;
        Ok(())
    }

    fn release(&mut self) {
        self.encoder = None;
        self.pending_metadata.clear();
        self.last_metadata = None;
    }
}

struct UnsupportedVideoDecoderFactory {
    codec_id: VideoCodecId,
}

impl VideoDecoderFactory for UnsupportedVideoDecoderFactory {
    fn get_supported_formats(&self) -> Vec<SdpVideoFormat> {
        Vec::new()
    }

    fn create(&self, format: &SdpVideoFormat) -> Result<Box<dyn VideoDecoder>> {
        if format.codec_id != self.codec_id {
            return Err(anyhow!(BridgeError::Unsupported(
                "requested decoder codec does not match this factory"
            )));
        }

        Ok(Box::new(UnsupportedVideoDecoder))
    }
}

struct UnsupportedVideoDecoder;

impl VideoDecoder for UnsupportedVideoDecoder {
    fn init(
        &mut self,
        _settings: VideoDecoderSettings,
        _options: VideoDecoderOptions,
    ) -> Result<()> {
        Err(anyhow!(BridgeError::Unsupported(
            "nictus-codec does not yet provide a decoder backend"
        )))
    }

    fn decode(
        &mut self,
        _image: EncodedImage,
        _missing_frames: bool,
        _render_time_ms: i64,
    ) -> Result<()> {
        Err(anyhow!(BridgeError::Unsupported(
            "nictus-codec does not yet provide a decoder backend"
        )))
    }

    fn next_decoded_image(&mut self) -> Result<Option<nictus_codec::VideoFrame>> {
        Err(anyhow!(BridgeError::Unsupported(
            "nictus-codec does not yet provide a decoder backend"
        )))
    }

    fn release(&mut self) {}
}

#[repr(C)]
struct EncoderFactoryHandle {
    interface: cxx::ICodecVideoEncoderFactory,
    factory: Box<dyn VideoEncoderFactory>,
}

#[repr(C)]
struct EncoderHandle {
    interface: cxx::ICodecVideoEncoder,
    encoder: Mutex<Box<dyn VideoEncoder>>,
}

#[repr(C)]
struct DecoderFactoryHandle {
    interface: cxx::ICodecVideoDecoderFactory,
    factory: Box<dyn VideoDecoderFactory>,
}

#[repr(C)]
struct DecoderHandle {
    interface: cxx::ICodecVideoDecoder,
    decoder: Mutex<Box<dyn VideoDecoder>>,
}

// SAFETY: The C++ adapter may move these objects between WebRTC threads. Each
// mutable codec object is protected by its Mutex, while the ABI header is
// initialized before the handle is returned and never modified afterwards.
unsafe impl Send for EncoderFactoryHandle {}
unsafe impl Sync for EncoderFactoryHandle {}
unsafe impl Send for EncoderHandle {}
unsafe impl Sync for EncoderHandle {}
unsafe impl Send for DecoderFactoryHandle {}
unsafe impl Sync for DecoderFactoryHandle {}
unsafe impl Send for DecoderHandle {}
unsafe impl Sync for DecoderHandle {}

pub(crate) fn create_encoder_factory(
    codec_id: VideoCodecId,
) -> Option<*mut cxx::ICodecVideoEncoderFactory> {
    let codec =
        nictus_codec::RuntimeCodecProbe::probe(nictus_codec::VideoCodecType::Encoder(codec_id))
            .into_iter()
            .next()?;
    let mut handle = Box::new(EncoderFactoryHandle {
        interface: cxx::ICodecVideoEncoderFactory {
            abi_version: crate::ABI_VERSION,
            reserved: 0,
            methods: &ENCODER_FACTORY_METHODS,
            context: ptr::null_mut(),
        },
        factory: Box::new(NictusVideoEncoderFactory { codec, codec_id }),
    });
    let interface = ptr::from_mut(&mut handle.interface).cast();
    handle.interface.context = interface;
    Some(Box::into_raw(handle).cast())
}

pub(crate) fn create_decoder_factory(
    codec_id: VideoCodecId,
) -> *mut cxx::ICodecVideoDecoderFactory {
    let mut handle = Box::new(DecoderFactoryHandle {
        interface: cxx::ICodecVideoDecoderFactory {
            abi_version: crate::ABI_VERSION,
            reserved: 0,
            methods: &DECODER_FACTORY_METHODS,
            context: ptr::null_mut(),
        },
        factory: Box::new(UnsupportedVideoDecoderFactory { codec_id }),
    });
    let interface = ptr::from_mut(&mut handle.interface).cast();
    handle.interface.context = interface;
    Box::into_raw(handle).cast()
}

fn ffi_status(callback: impl FnOnce() -> cxx::ICodecStatus) -> cxx::ICodecStatus {
    catch_unwind(AssertUnwindSafe(callback)).unwrap_or(STATUS_INTERNAL)
}

fn status_from_error(error: &anyhow::Error) -> cxx::ICodecStatus {
    if let Some(error) = error.downcast_ref::<BridgeError>() {
        return match error {
            BridgeError::InvalidArgument(_) => STATUS_INVALID_ARGUMENT,
            BridgeError::Unsupported(_) => STATUS_UNSUPPORTED,
        };
    }

    if let Some(error) = error.downcast_ref::<nictus_codec::VideoEncoderError>() {
        return match error {
            nictus_codec::VideoEncoderError::CodecNotFound
            | nictus_codec::VideoEncoderError::InvalidCodec
            | nictus_codec::VideoEncoderError::UnsupportedFrame
            | nictus_codec::VideoEncoderError::FrameKindMismatch
            | nictus_codec::VideoEncoderError::UnsupportedTextureFormat
            | nictus_codec::VideoEncoderError::OpenSharedTexture
            | nictus_codec::VideoEncoderError::HardwareUnavailable => STATUS_UNSUPPORTED,
            nictus_codec::VideoEncoderError::InvalidDimensions
            | nictus_codec::VideoEncoderError::InvalidFrameRate
            | nictus_codec::VideoEncoderError::InvalidBitrate
            | nictus_codec::VideoEncoderError::InvalidSoftwareFrame
            | nictus_codec::VideoEncoderError::TextureSizeMismatch
            | nictus_codec::VideoEncoderError::UnexpectedHardwareDevice => STATUS_INVALID_ARGUMENT,
            nictus_codec::VideoEncoderError::CreateHardwareDevice
            | nictus_codec::VideoEncoderError::InitHardwareDevice
            | nictus_codec::VideoEncoderError::CreateHardwareFrames
            | nictus_codec::VideoEncoderError::InitHardwareFrames
            | nictus_codec::VideoEncoderError::CreateQsvDevice
            | nictus_codec::VideoEncoderError::CreateQsvFrames
            | nictus_codec::VideoEncoderError::CreateContext
            | nictus_codec::VideoEncoderError::CreatePacket
            | nictus_codec::VideoEncoderError::CreateFrame
            | nictus_codec::VideoEncoderError::ReferenceHardwareFrames
            | nictus_codec::VideoEncoderError::CreateFrameBuffer
            | nictus_codec::VideoEncoderError::AcquireSharedTexture => STATUS_RESOURCE_EXHAUSTED,
            _ => STATUS_INTERNAL,
        };
    }

    STATUS_INTERNAL
}

unsafe fn encoder_factory_handle<'a>(
    interface: *mut cxx::ICodecVideoEncoderFactory,
) -> Option<&'a EncoderFactoryHandle> {
    let context = unsafe { interface.as_ref() }?.context;
    if context.is_null() {
        return None;
    }

    Some(unsafe { &*context.cast() })
}

unsafe fn encoder_handle<'a>(interface: *mut cxx::ICodecVideoEncoder) -> Option<&'a EncoderHandle> {
    let context = unsafe { interface.as_ref() }?.context;
    if context.is_null() {
        return None;
    }

    Some(unsafe { &*context.cast() })
}

unsafe fn decoder_factory_handle<'a>(
    interface: *mut cxx::ICodecVideoDecoderFactory,
) -> Option<&'a DecoderFactoryHandle> {
    let context = unsafe { interface.as_ref() }?.context;
    if context.is_null() {
        return None;
    }

    Some(unsafe { &*context.cast() })
}

unsafe fn decoder_handle<'a>(interface: *mut cxx::ICodecVideoDecoder) -> Option<&'a DecoderHandle> {
    let context = unsafe { interface.as_ref() }?.context;
    if context.is_null() {
        return None;
    }

    Some(unsafe { &*context.cast() })
}

unsafe fn read_format(format: *const cxx::ICodecSdpVideoFormat) -> Result<SdpVideoFormat> {
    let format = unsafe { format.as_ref() }.ok_or_else(|| {
        anyhow!(BridgeError::InvalidArgument(
            "codec format pointer must not be null"
        ))
    })?;
    let codec_id = codec_from_abi(format.codec).ok_or_else(|| {
        anyhow!(BridgeError::Unsupported(
            "WebRTC requested an unsupported codec"
        ))
    })?;

    Ok(SdpVideoFormat { codec_id })
}

unsafe fn write_formats(
    formats: &[SdpVideoFormat],
    output: *mut cxx::ICodecVideoFormatList,
) -> cxx::ICodecStatus {
    let Some(output) = (unsafe { output.as_mut() }) else {
        return STATUS_INVALID_ARGUMENT;
    };
    output.count = 0;
    if formats.is_empty() || output.capacity == 0 {
        return STATUS_OK;
    }

    if output.items.is_null() {
        return STATUS_INVALID_ARGUMENT;
    }

    let count = formats.len().min(output.capacity);
    for (index, format) in formats.iter().take(count).enumerate() {
        unsafe {
            output.items.add(index).write(cxx::ICodecSdpVideoFormat {
                codec: codec_to_abi(format.codec_id),
            });
        }
    }

    output.count = count;
    STATUS_OK
}

unsafe extern "C" fn encoder_factory_get_supported_formats(
    interface: *mut cxx::ICodecVideoEncoderFactory,
    output: *mut cxx::ICodecVideoFormatList,
) -> cxx::ICodecStatus {
    ffi_status(|| {
        let Some(handle) = (unsafe { encoder_factory_handle(interface) }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        unsafe { write_formats(&handle.factory.get_supported_formats(), output) }
    })
}

unsafe extern "C" fn encoder_factory_query_codec_support(
    interface: *mut cxx::ICodecVideoEncoderFactory,
    format: *const cxx::ICodecSdpVideoFormat,
    scalability_mode: *const c_char,
    scalability_mode_len: usize,
    output: *mut cxx::ICodecCodecSupport,
) -> cxx::ICodecStatus {
    ffi_status(|| {
        let Some(handle) = (unsafe { encoder_factory_handle(interface) }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let format = match unsafe { read_format(format) } {
            Ok(format) => format,
            Err(error) => return status_from_error(&error),
        };
        let scalability_mode = if scalability_mode.is_null() {
            if scalability_mode_len != 0 {
                return STATUS_INVALID_ARGUMENT;
            }

            None
        } else {
            let bytes = unsafe {
                slice::from_raw_parts(scalability_mode.cast::<u8>(), scalability_mode_len)
            };
            match str::from_utf8(bytes) {
                Ok(mode) => Some(mode),
                Err(_) => return STATUS_INVALID_ARGUMENT,
            }
        };
        let Some(output) = (unsafe { output.as_mut() }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let support = handle
            .factory
            .query_codec_support(&format, scalability_mode);
        *output = cxx::ICodecCodecSupport {
            is_supported: u8::from(support.is_supported),
            is_power_efficient: u8::from(support.is_power_efficient),
        };
        STATUS_OK
    })
}

unsafe extern "C" fn encoder_factory_create(
    interface: *mut cxx::ICodecVideoEncoderFactory,
    format: *const cxx::ICodecSdpVideoFormat,
    output: *mut *mut cxx::ICodecVideoEncoder,
) -> cxx::ICodecStatus {
    ffi_status(|| {
        let Some(handle) = (unsafe { encoder_factory_handle(interface) }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let Some(output) = (unsafe { output.as_mut() }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        *output = ptr::null_mut();
        let format = match unsafe { read_format(format) } {
            Ok(format) => format,
            Err(error) => return status_from_error(&error),
        };
        let encoder = match handle.factory.create(&format) {
            Ok(encoder) => encoder,
            Err(error) => return status_from_error(&error),
        };
        let mut encoder = Box::new(EncoderHandle {
            interface: cxx::ICodecVideoEncoder {
                abi_version: crate::ABI_VERSION,
                reserved: 0,
                methods: &ENCODER_METHODS,
                context: ptr::null_mut(),
            },
            encoder: Mutex::new(encoder),
        });
        let interface = ptr::from_mut(&mut encoder.interface).cast();
        encoder.interface.context = interface;
        *output = Box::into_raw(encoder).cast();
        STATUS_OK
    })
}

unsafe extern "C" fn encoder_factory_destroy(interface: *mut cxx::ICodecVideoEncoderFactory) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(handle) = (unsafe { encoder_factory_handle(interface) }) else {
            return;
        };
        unsafe {
            drop(Box::from_raw(ptr::from_ref(handle).cast_mut()));
        }
    }));
}

unsafe extern "C" fn encoder_get_info(
    interface: *mut cxx::ICodecVideoEncoder,
    output: *mut cxx::ICodecEncoderInfo,
) -> cxx::ICodecStatus {
    ffi_status(|| {
        let Some(handle) = (unsafe { encoder_handle(interface) }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let Some(output) = (unsafe { output.as_mut() }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let info = handle.encoder.lock().get_encoder_info();
        unsafe {
            *output = std::mem::zeroed();
        }

        for (target, source) in output
            .implementation_name
            .iter_mut()
            .take(cxx::ICodecImplementationNameCapacity as usize - 1)
            .zip(info.implementation_name.bytes())
        {
            *target = source as c_char;
        }

        output.is_hardware_accelerated = u8::from(info.is_hardware_accelerated);
        output.supports_native_handle = u8::from(info.supports_native_handle);
        output.has_trusted_rate_controller = u8::from(info.has_trusted_rate_controller);
        output.requested_resolution_alignment = info.requested_resolution_alignment.max(1);
        STATUS_OK
    })
}

unsafe extern "C" fn encoder_init(
    interface: *mut cxx::ICodecVideoEncoder,
    settings: *const cxx::ICodecVideoCodecSettings,
    options: *const cxx::ICodecVideoEncoderOptions,
) -> cxx::ICodecStatus {
    ffi_status(|| {
        let Some(handle) = (unsafe { encoder_handle(interface) }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let Some(settings) = (unsafe { settings.as_ref() }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let Some(options) = (unsafe { options.as_ref() }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let Some(codec_id) = codec_from_abi(settings.codec) else {
            return STATUS_UNSUPPORTED;
        };
        let settings = VideoCodecSettings {
            ty: codec_id,
            width: settings.width,
            height: settings.height,
            start_bitrate: settings.start_bitrate,
            max_bitrate: settings.max_bitrate,
            min_bitrate: settings.min_bitrate,
            max_framerate: settings.max_framerate,
            active: settings.active != 0,
            qp_max: settings.qp_max,
            mode: if settings.mode == ABI_MODE_SCREENSHARE {
                VideoCodecMode::Screensharing
            } else {
                VideoCodecMode::RealtimeVideo
            },
        };
        let options = VideoEncoderOptions {
            number_of_cores: options.number_of_cores,
            max_payload_size: options.max_payload_size,
            encoder_thread_limit: (options.has_encoder_thread_limit != 0)
                .then_some(options.encoder_thread_limit),
        };

        match handle.encoder.lock().init(settings, options) {
            Ok(()) => STATUS_OK,
            Err(error) => status_from_error(&error),
        }
    })
}

unsafe extern "C" fn encoder_encode(
    interface: *mut cxx::ICodecVideoEncoder,
    frame: *const cxx::IVideoFrame,
    frame_types: *const cxx::ICodecVideoFrameType,
    frame_type_count: usize,
) -> cxx::ICodecStatus {
    ffi_status(|| {
        let Some(handle) = (unsafe { encoder_handle(interface) }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let Some(frame) = (unsafe { frame.as_ref() }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let frame_types = if frame_type_count == 0 {
            &[][..]
        } else if frame_types.is_null() {
            return STATUS_INVALID_ARGUMENT;
        } else {
            unsafe { slice::from_raw_parts(frame_types, frame_type_count) }
        };
        let ty = if frame_types.contains(&ABI_FRAME_KEY) {
            nictus_codec::VideoFrameType::Key
        } else {
            nictus_codec::VideoFrameType::Delta
        };
        let frame = match video_frame_from_raw(frame, ty) {
            Ok(frame) => frame,
            Err(error) => {
                tracing::warn!(
                    target: "codec",
                    ?error,
                    buffer_type = frame.buffer_type as i32,
                    width = frame.width,
                    height = frame.height,
                    "failed to convert WebRTC frame for Rust codec"
                );
                return STATUS_INVALID_ARGUMENT;
            }
        };
        let requested_types = [frame.ty];

        match handle.encoder.lock().encode(frame, &requested_types) {
            Ok(()) => STATUS_OK,
            Err(error) => status_from_error(&error),
        }
    })
}

unsafe extern "C" fn encoder_next_image(
    interface: *mut cxx::ICodecVideoEncoder,
    output: *mut cxx::ICodecEncodedImage,
) -> cxx::ICodecStatus {
    ffi_status(|| {
        let Some(handle) = (unsafe { encoder_handle(interface) }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let Some(output) = (unsafe { output.as_mut() }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *output = std::mem::zeroed();
        }
        let image = match handle.encoder.lock().next_encoded_image() {
            Ok(Some(image)) => image,
            Ok(None) => return STATUS_PENDING,
            Err(error) => return status_from_error(&error),
        };
        let data: Box<[u8]> = image.data.iter().copied().collect();
        let data_len = data.len();
        let data = Box::into_raw(data).cast::<u8>();
        *output = cxx::ICodecEncodedImage {
            data,
            data_len,
            type_: if image.ty == nictus_codec::VideoFrameType::Key {
                ABI_FRAME_KEY
            } else {
                ABI_FRAME_DELTA
            },
            width: image.width,
            height: image.height,
            rtp_timestamp: image.rtp_timestamp,
            capture_timestamp_us: image.capture_timestamp_us,
        };
        STATUS_OK
    })
}

unsafe extern "C" fn encoded_image_free(image: *mut cxx::ICodecEncodedImage) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(image) = (unsafe { image.as_mut() }) else {
            return;
        };
        if !image.data.is_null() && image.data_len != 0 {
            let data = ptr::slice_from_raw_parts_mut(image.data.cast_mut(), image.data_len);
            unsafe {
                drop(Box::from_raw(data));
            }
        }

        unsafe {
            *image = std::mem::zeroed();
        }
    }));
}

unsafe extern "C" fn encoder_set_rates(
    interface: *mut cxx::ICodecVideoEncoder,
    parameters: *const cxx::ICodecRateControlParameters,
) -> cxx::ICodecStatus {
    ffi_status(|| {
        let Some(handle) = (unsafe { encoder_handle(interface) }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let Some(parameters) = (unsafe { parameters.as_ref() }) else {
            return STATUS_INVALID_ARGUMENT;
        };

        match handle.encoder.lock().set_rates(RateControlParameters {
            target_bitrate: parameters.target_bitrate,
            bitrate: parameters.bitrate,
            fps: parameters.fps,
            bandwidth: parameters.bandwidth,
        }) {
            Ok(()) => STATUS_OK,
            Err(error) => status_from_error(&error),
        }
    })
}

unsafe extern "C" fn encoder_release(interface: *mut cxx::ICodecVideoEncoder) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if let Some(handle) = unsafe { encoder_handle(interface) } {
            handle.encoder.lock().release();
        }
    }));
}

unsafe extern "C" fn encoder_destroy(interface: *mut cxx::ICodecVideoEncoder) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(handle) = (unsafe { encoder_handle(interface) }) else {
            return;
        };
        unsafe {
            drop(Box::from_raw(ptr::from_ref(handle).cast_mut()));
        }
    }));
}

unsafe extern "C" fn decoder_factory_get_supported_formats(
    interface: *mut cxx::ICodecVideoDecoderFactory,
    output: *mut cxx::ICodecVideoFormatList,
) -> cxx::ICodecStatus {
    ffi_status(|| {
        let Some(handle) = (unsafe { decoder_factory_handle(interface) }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        unsafe { write_formats(&handle.factory.get_supported_formats(), output) }
    })
}

unsafe extern "C" fn decoder_factory_create(
    interface: *mut cxx::ICodecVideoDecoderFactory,
    format: *const cxx::ICodecSdpVideoFormat,
    output: *mut *mut cxx::ICodecVideoDecoder,
) -> cxx::ICodecStatus {
    ffi_status(|| {
        let Some(handle) = (unsafe { decoder_factory_handle(interface) }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let Some(output) = (unsafe { output.as_mut() }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        *output = ptr::null_mut();
        let format = match unsafe { read_format(format) } {
            Ok(format) => format,
            Err(error) => return status_from_error(&error),
        };
        let decoder = match handle.factory.create(&format) {
            Ok(decoder) => decoder,
            Err(error) => return status_from_error(&error),
        };
        let mut decoder = Box::new(DecoderHandle {
            interface: cxx::ICodecVideoDecoder {
                abi_version: crate::ABI_VERSION,
                reserved: 0,
                methods: &DECODER_METHODS,
                context: ptr::null_mut(),
            },
            decoder: Mutex::new(decoder),
        });
        let interface = ptr::from_mut(&mut decoder.interface).cast();
        decoder.interface.context = interface;
        *output = Box::into_raw(decoder).cast();
        STATUS_OK
    })
}

unsafe extern "C" fn decoder_factory_destroy(interface: *mut cxx::ICodecVideoDecoderFactory) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(handle) = (unsafe { decoder_factory_handle(interface) }) else {
            return;
        };
        unsafe {
            drop(Box::from_raw(ptr::from_ref(handle).cast_mut()));
        }
    }));
}

unsafe extern "C" fn decoder_init(
    interface: *mut cxx::ICodecVideoDecoder,
    settings: *const cxx::ICodecVideoDecoderSettings,
    options: *const cxx::ICodecVideoDecoderOptions,
) -> cxx::ICodecStatus {
    ffi_status(|| {
        let Some(handle) = (unsafe { decoder_handle(interface) }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let Some(settings) = (unsafe { settings.as_ref() }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let Some(options) = (unsafe { options.as_ref() }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let Some(codec_id) = codec_from_abi(settings.codec) else {
            return STATUS_UNSUPPORTED;
        };

        match handle.decoder.lock().init(
            VideoDecoderSettings { ty: codec_id },
            VideoDecoderOptions {
                number_of_cores: options.number_of_cores,
                max_payload_size: options.max_payload_size,
            },
        ) {
            Ok(()) => STATUS_OK,
            Err(error) => status_from_error(&error),
        }
    })
}

unsafe extern "C" fn decoder_decode(
    interface: *mut cxx::ICodecVideoDecoder,
    input: *const cxx::ICodecEncodedImage,
    missing_frames: u8,
    render_time_ms: i64,
) -> cxx::ICodecStatus {
    ffi_status(|| {
        let Some(handle) = (unsafe { decoder_handle(interface) }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let Some(input) = (unsafe { input.as_ref() }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        if !input.data.is_null() && input.data_len == 0 {
            return STATUS_INVALID_ARGUMENT;
        }
        let data = if input.data_len == 0 {
            Arc::from([])
        } else if input.data.is_null() {
            return STATUS_INVALID_ARGUMENT;
        } else {
            Arc::from(unsafe { slice::from_raw_parts(input.data, input.data_len) })
        };

        match handle.decoder.lock().decode(
            EncodedImage {
                data,
                ty: if input.type_ == ABI_FRAME_KEY {
                    nictus_codec::VideoFrameType::Key
                } else {
                    nictus_codec::VideoFrameType::Delta
                },
                width: input.width,
                height: input.height,
                rtp_timestamp: input.rtp_timestamp,
                capture_timestamp_us: input.capture_timestamp_us,
            },
            missing_frames != 0,
            render_time_ms,
        ) {
            Ok(()) => STATUS_OK,
            Err(error) => status_from_error(&error),
        }
    })
}

unsafe extern "C" fn decoder_next_image(
    interface: *mut cxx::ICodecVideoDecoder,
    output: *mut cxx::IVideoFrame,
) -> cxx::ICodecStatus {
    ffi_status(|| {
        let Some(handle) = (unsafe { decoder_handle(interface) }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        let Some(output) = (unsafe { output.as_mut() }) else {
            return STATUS_INVALID_ARGUMENT;
        };
        unsafe {
            *output = std::mem::zeroed();
        }

        match handle.decoder.lock().next_decoded_image() {
            Ok(Some(frame)) => match video_frame_to_abi(frame, output) {
                Ok(()) => STATUS_OK,
                Err(error) => status_from_error(&error),
            },
            Ok(None) => STATUS_PENDING,
            Err(error) => status_from_error(&error),
        }
    })
}

unsafe extern "C" fn decoded_frame_free(frame: *mut cxx::IVideoFrame) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(frame) = (unsafe { frame.as_mut() }) else {
            return;
        };
        if frame.buffer_type == cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI420
            && !frame.planes[0].is_null()
        {
            let height = frame.height as usize;
            let chroma_height = height.div_ceil(2);
            let total = (frame.strides[0] as usize)
                .saturating_mul(height)
                .saturating_add((frame.strides[1] as usize).saturating_mul(chroma_height))
                .saturating_add((frame.strides[2] as usize).saturating_mul(chroma_height));
            if total != 0 {
                let data = ptr::slice_from_raw_parts_mut(frame.planes[0].cast_mut(), total);
                unsafe {
                    drop(Box::from_raw(data));
                }
            }
        }

        unsafe {
            *frame = std::mem::zeroed();
        }
    }));
}

unsafe extern "C" fn decoder_release(interface: *mut cxx::ICodecVideoDecoder) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if let Some(handle) = unsafe { decoder_handle(interface) } {
            handle.decoder.lock().release();
        }
    }));
}

unsafe extern "C" fn decoder_destroy(interface: *mut cxx::ICodecVideoDecoder) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(handle) = (unsafe { decoder_handle(interface) }) else {
            return;
        };
        unsafe {
            drop(Box::from_raw(ptr::from_ref(handle).cast_mut()));
        }
    }));
}

fn video_frame_to_abi(
    frame: nictus_codec::VideoFrame,
    output: &mut cxx::IVideoFrame,
) -> Result<()> {
    let nictus_codec::VideoFramePayload::Software {
        data,
        strides: [stride_y, stride_u, stride_v],
    } = frame.payload
    else {
        return Err(anyhow!(BridgeError::Unsupported(
            "decoded native frames are not implemented"
        )));
    };

    let data_len = data.len();
    let height = frame.height as usize;
    let chroma_height = height.div_ceil(2);
    let offset_u = (stride_y as usize)
        .checked_mul(height)
        .filter(|offset| *offset <= data_len)
        .ok_or_else(|| anyhow!(BridgeError::InvalidArgument("invalid chroma offset")))?;
    let offset_v = offset_u
        .checked_add(
            (stride_u as usize)
                .checked_mul(chroma_height)
                .ok_or_else(|| anyhow!(BridgeError::InvalidArgument("invalid chroma size")))?,
        )
        .filter(|offset| *offset <= data_len)
        .ok_or_else(|| anyhow!(BridgeError::InvalidArgument("invalid chroma offset")))?;
    let _data_end = offset_v
        .checked_add(
            (stride_v as usize)
                .checked_mul(chroma_height)
                .ok_or_else(|| anyhow!(BridgeError::InvalidArgument("invalid chroma size")))?,
        )
        .filter(|end| *end <= data_len)
        .ok_or_else(|| anyhow!(BridgeError::InvalidArgument("invalid I420 frame size")))?;
    let data: Box<[u8]> = data.as_ref().into();
    let data = Box::into_raw(data).cast::<u8>();

    unsafe {
        *output = std::mem::zeroed();
        output.buffer_type = cxx::RTCVideoFrameBufferType::RTCVideoFrameBufferTypeI420;
        output.width = frame.width;
        output.height = frame.height;
        output.timestamp = frame.timestamp_us.min(i64::MAX as u64) as i64;
        output.rtp_timestamp = frame.rtp_timestamp;
        output.plane_count = 3;
        output.planes[0] = data;
        output.planes[1] = data.add(offset_u);
        output.planes[2] = data.add(offset_v);
        output.strides[0] = stride_y;
        output.strides[1] = stride_u;
        output.strides[2] = stride_v;
    }

    Ok(())
}

static ENCODER_FACTORY_METHODS: cxx::ICodecVideoEncoderFactoryMethods =
    cxx::ICodecVideoEncoderFactoryMethods {
        get_supported_formats: Some(encoder_factory_get_supported_formats),
        query_codec_support: Some(encoder_factory_query_codec_support),
        create: Some(encoder_factory_create),
        destroy: Some(encoder_factory_destroy),
    };

static ENCODER_METHODS: cxx::ICodecVideoEncoderMethods = cxx::ICodecVideoEncoderMethods {
    get_encoder_info: Some(encoder_get_info),
    init: Some(encoder_init),
    encode: Some(encoder_encode),
    next_encoded_image: Some(encoder_next_image),
    free_encoded_image: Some(encoded_image_free),
    set_rates: Some(encoder_set_rates),
    release: Some(encoder_release),
    destroy: Some(encoder_destroy),
};

static DECODER_FACTORY_METHODS: cxx::ICodecVideoDecoderFactoryMethods =
    cxx::ICodecVideoDecoderFactoryMethods {
        get_supported_formats: Some(decoder_factory_get_supported_formats),
        create: Some(decoder_factory_create),
        destroy: Some(decoder_factory_destroy),
    };

static DECODER_METHODS: cxx::ICodecVideoDecoderMethods = cxx::ICodecVideoDecoderMethods {
    init: Some(decoder_init),
    decode: Some(decoder_decode),
    next_decoded_image: Some(decoder_next_image),
    free_video_frame: Some(decoded_frame_free),
    release: Some(decoder_release),
    destroy: Some(decoder_destroy),
};
