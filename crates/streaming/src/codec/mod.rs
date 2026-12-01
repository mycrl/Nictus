//! Video codec selection and the Rust implementation of WebRTC's codec
//! interfaces.
//!
//! Rust owns encoder and decoder state. C++ exposes thin adapters that forward
//! WebRTC calls through the C ABI in [`crate::cxx`]. The adapters retain
//! WebRTC's lifecycle and rate-control behavior while encoded and decoded
//! media are produced by the `nictus-codec` crate.

use std::{ffi::c_char, ptr, slice, sync::Arc};

use anyhow::{Result, anyhow};
use codec::{RuntimeCodecProbe, VideoFrame, VideoFrameType};

use crate::cxx::{
    ICodecEncodedImage, ICodecEncoderInfo, ICodecImplementationNameCapacity,
    ICodecRateControlParameters, ICodecSdpVideoFormat, ICodecStatus, ICodecStatusInvalidArgument,
    ICodecStatusOk, ICodecVideoCodecAV1, ICodecVideoCodecH264, ICodecVideoCodecId,
    ICodecVideoCodecMode, ICodecVideoCodecModeScreenshare, ICodecVideoCodecSettings,
    ICodecVideoDecoderOptions, ICodecVideoDecoderSettings, ICodecVideoEncoderOptions,
    ICodecVideoFormatList, ICodecVideoFrameType, ICodecVideoFrameTypeDelta,
    ICodecVideoFrameTypeKey,
};

pub use codec::{VideoCodec, VideoCodecId, VideoCodecType};

mod bridge;
mod decoder;
mod encoder;

pub(crate) use bridge::{IDecoderFactoryHandle, IEncoderFactoryHandle};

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
    /// Codec identity used to encode outgoing video.
    pub encoder: Option<VideoCodecId>,
    /// Exact encoder implementation. `None` selects the first available
    /// implementation for [`Self::encoder`].
    pub encoder_implementation: Option<VideoCodec>,
    /// Codec used to decode incoming video.
    pub decoder: Option<VideoCodecId>,
}

impl VideoCodecConfig {
    /// Selects `codec` for both directions.
    pub fn symmetric(codec: VideoCodecId) -> Self {
        Self {
            encoder: Some(codec),
            encoder_implementation: None,
            decoder: Some(codec),
        }
    }
}

impl VideoCodecInfo {
    fn new(id: VideoCodecId, implementations: &[VideoCodec]) -> Self {
        Self {
            id,
            sdp_name: ISdpVideoFormat::new(id).name(),
            encoder_available: !implementations.is_empty(),
            decoder_available: false,
            encoder_hardware: implementations
                .iter()
                .any(|codec| !matches!(codec, VideoCodec::Fallback(_))),
            decoder_hardware: false,
        }
    }
}

/// Codec discovery for the current machine.
pub struct VideoCodecCatalog;

impl VideoCodecCatalog {
    /// Returns every video codec with an encoder backend available in this
    /// build.
    pub fn available() -> Vec<VideoCodecInfo> {
        [VideoCodecId::H264, VideoCodecId::AV1]
            .into_iter()
            .filter_map(|id| {
                let implementations = Self::encoder_implementations(id);
                (!implementations.is_empty()).then(|| VideoCodecInfo::new(id, &implementations))
            })
            .collect()
    }

    /// Returns encoder implementations available for `id`.
    pub fn encoder_implementations(id: VideoCodecId) -> Vec<VideoCodec> {
        RuntimeCodecProbe::probe(VideoCodecType::Encoder(id))
    }

    /// Returns the first codec with an available encoder, preferring hardware.
    pub fn default_encoder() -> Option<VideoCodecId> {
        let codecs = Self::available();
        codecs
            .iter()
            .find(|codec| codec.encoder_available && codec.encoder_hardware)
            .or_else(|| codecs.iter().find(|codec| codec.encoder_available))
            .map(|codec| codec.id)
    }

    /// Returns the first codec with an available Rust decoder.
    ///
    /// `nictus-codec` does not expose a decoder backend yet.
    pub fn default_decoder() -> Option<VideoCodecId> {
        None
    }
}

/// One codec format offered by a factory.
///
/// Each Rust factory serves one canonical profile: H.264 High or AV1 Profile 0.
/// The C++ adapter expands the identity into the WebRTC-specific SDP parameters
/// and validates them before creating or querying an encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ISdpVideoFormat {
    /// Codec advertised by the factory.
    pub codec_id: VideoCodecId,
}

impl From<VideoCodecId> for ISdpVideoFormat {
    fn from(codec_id: VideoCodecId) -> Self {
        Self { codec_id }
    }
}

impl ISdpVideoFormat {
    fn new(codec_id: VideoCodecId) -> Self {
        Self { codec_id }
    }

    fn name(self) -> &'static str {
        match self.codec_id {
            VideoCodecId::AV1 => "AV1",
            VideoCodecId::H264 => "H264",
        }
    }

    fn from_raw(codec: ICodecVideoCodecId) -> Option<Self> {
        match codec {
            value if value == ICodecVideoCodecAV1 as ICodecVideoCodecId => {
                Some(Self::new(VideoCodecId::AV1))
            }
            value if value == ICodecVideoCodecH264 as ICodecVideoCodecId => {
                Some(Self::new(VideoCodecId::H264))
            }
            _ => None,
        }
    }

    fn to_raw(self) -> ICodecVideoCodecId {
        match self.codec_id {
            VideoCodecId::AV1 => ICodecVideoCodecAV1 as ICodecVideoCodecId,
            VideoCodecId::H264 => ICodecVideoCodecH264 as ICodecVideoCodecId,
        }
    }

    unsafe fn read(format: *const ICodecSdpVideoFormat) -> Result<Self> {
        let format = unsafe { format.as_ref() }.ok_or_else(|| {
            anyhow!(IBridgeError::InvalidArgument(
                "codec format pointer must not be null"
            ))
        })?;

        Self::from_raw(format.codec).ok_or_else(|| {
            anyhow!(IBridgeError::Unsupported(
                "WebRTC requested an unsupported codec"
            ))
        })
    }

    unsafe fn write_list(formats: &[Self], output: *mut ICodecVideoFormatList) -> ICodecStatus {
        let Some(output) = (unsafe { output.as_mut() }) else {
            return ICodecStatusInvalidArgument as ICodecStatus;
        };

        output.count = 0;
        if formats.is_empty() || output.capacity == 0 {
            return ICodecStatusOk as ICodecStatus;
        }

        if output.items.is_null() {
            return ICodecStatusInvalidArgument as ICodecStatus;
        }

        let count = formats.len().min(output.capacity);
        for (index, format) in formats.iter().take(count).enumerate() {
            unsafe {
                output.items.add(index).write(ICodecSdpVideoFormat {
                    codec: format.to_raw(),
                });
            }
        }

        output.count = count;

        ICodecStatusOk as ICodecStatus
    }
}

/// Encoder support information for one negotiated format.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ICodecSupport {
    /// Whether the requested format can be encoded.
    pub is_supported: bool,
    /// Whether WebRTC may prefer the implementation when power is constrained.
    pub is_power_efficient: bool,
}

/// Intended media mode reported to the encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IVideoCodecMode {
    /// Interactive real-time video.
    RealtimeVideo,
    /// Screen sharing with mostly static content.
    Screensharing,
}

/// Encoder settings derived from WebRTC's negotiated video codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IVideoCodecSettings {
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
    pub mode: IVideoCodecMode,
}

impl IVideoCodecSettings {
    unsafe fn from_raw(settings: &ICodecVideoCodecSettings) -> Result<Self> {
        let codec = ISdpVideoFormat::from_raw(settings.codec).ok_or_else(|| {
            anyhow!(IBridgeError::Unsupported(
                "WebRTC requested an unsupported codec"
            ))
        })?;

        Ok(Self {
            ty: codec.codec_id,
            width: settings.width,
            height: settings.height,
            start_bitrate: settings.start_bitrate,
            max_bitrate: settings.max_bitrate,
            min_bitrate: settings.min_bitrate,
            max_framerate: settings.max_framerate,
            active: settings.active != 0,
            qp_max: settings.qp_max,
            mode: if settings.mode == ICodecVideoCodecModeScreenshare as ICodecVideoCodecMode {
                IVideoCodecMode::Screensharing
            } else {
                IVideoCodecMode::RealtimeVideo
            },
        })
    }
}

/// One compressed video image.
#[derive(Clone)]
pub struct IEncodedImage {
    /// Complete codec bitstream for this image.
    pub data: Arc<[u8]>,
    /// Whether this image is a key frame or a delta frame.
    pub ty: VideoFrameType,
    /// Encoded width in pixels.
    pub width: u32,
    /// Encoded height in pixels.
    pub height: u32,
    /// RTP timestamp using the 90 kHz video clock.
    pub rtp_timestamp: u32,
    /// Capture timestamp in microseconds, when available.
    pub capture_timestamp_us: i64,
}

impl IEncodedImage {
    fn into_raw(self) -> ICodecEncodedImage {
        let data: Box<[u8]> = self.data.iter().copied().collect();
        let data_len = data.len();
        let data = Box::into_raw(data).cast::<u8>();

        ICodecEncodedImage {
            data,
            data_len,
            type_: if self.ty == VideoFrameType::Key {
                ICodecVideoFrameTypeKey as ICodecVideoFrameType
            } else {
                ICodecVideoFrameTypeDelta as ICodecVideoFrameType
            },
            width: self.width,
            height: self.height,
            rtp_timestamp: self.rtp_timestamp,
            capture_timestamp_us: self.capture_timestamp_us,
        }
    }

    unsafe fn from_raw(image: &ICodecEncodedImage) -> Result<Self> {
        if !image.data.is_null() && image.data_len == 0 {
            return Err(anyhow!(IBridgeError::InvalidArgument(
                "encoded image data length is zero"
            )));
        }

        let data = if image.data_len == 0 {
            Arc::from([])
        } else if image.data.is_null() {
            return Err(anyhow!(IBridgeError::InvalidArgument(
                "encoded image data must not be null"
            )));
        } else {
            Arc::from(unsafe { slice::from_raw_parts(image.data, image.data_len) })
        };

        Ok(Self {
            data,
            ty: if image.type_ == ICodecVideoFrameTypeKey as ICodecVideoFrameType {
                VideoFrameType::Key
            } else {
                VideoFrameType::Delta
            },
            width: image.width,
            height: image.height,
            rtp_timestamp: image.rtp_timestamp,
            capture_timestamp_us: image.capture_timestamp_us,
        })
    }
}

impl ICodecEncodedImage {
    unsafe fn release_encoded(image: *mut Self) {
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
    }
}

/// Encoder capabilities exposed to WebRTC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IEncoderInfo {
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

impl IEncoderInfo {
    unsafe fn write_abi(&self, output: &mut ICodecEncoderInfo) {
        for (target, source) in output
            .implementation_name
            .iter_mut()
            .take(ICodecImplementationNameCapacity as usize - 1)
            .zip(self.implementation_name.bytes())
        {
            *target = source as c_char;
        }

        output.is_hardware_accelerated = u8::from(self.is_hardware_accelerated);
        output.supports_native_handle = u8::from(self.supports_native_handle);
        output.has_trusted_rate_controller = u8::from(self.has_trusted_rate_controller);
        output.requested_resolution_alignment = self.requested_resolution_alignment.max(1);
    }
}

/// Runtime rate-control update supplied by WebRTC.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IRateControlParameters {
    /// Target bitrate requested by WebRTC in bits per second.
    pub target_bitrate: u32,
    /// Adjusted bitrate selected by WebRTC in bits per second.
    pub bitrate: u32,
    /// Target frame rate in frames per second.
    pub fps: f32,
    /// Estimated network bandwidth in bits per second.
    pub bandwidth: u32,
}

impl IRateControlParameters {
    unsafe fn from_raw(parameters: &ICodecRateControlParameters) -> Self {
        Self {
            target_bitrate: parameters.target_bitrate,
            bitrate: parameters.bitrate,
            fps: parameters.fps,
            bandwidth: parameters.bandwidth,
        }
    }
}

/// Immutable options passed when an encoder is initialized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IVideoEncoderOptions {
    /// Number of CPU cores reported by WebRTC.
    pub number_of_cores: u32,
    /// Maximum encoded payload size in bytes.
    pub max_payload_size: usize,
    /// Optional cap on encoder threads.
    pub encoder_thread_limit: Option<u32>,
}

impl IVideoEncoderOptions {
    unsafe fn from_raw(options: &ICodecVideoEncoderOptions) -> Self {
        Self {
            number_of_cores: options.number_of_cores,
            max_payload_size: options.max_payload_size,
            encoder_thread_limit: (options.has_encoder_thread_limit != 0)
                .then_some(options.encoder_thread_limit),
        }
    }
}

/// One stateful video encoder.
pub trait IVideoEncoder: Send {
    /// Returns current encoder capabilities.
    fn get_encoder_info(&self) -> IEncoderInfo;

    /// Initializes or reconfigures the stream.
    fn init(&mut self, settings: IVideoCodecSettings, options: IVideoEncoderOptions) -> Result<()>;

    /// Submits one frame.
    fn encode(&mut self, frame: VideoFrame, types: &[VideoFrameType]) -> Result<()>;

    /// Returns the next compressed image, or `None` when no packet is ready.
    fn next_encoded_image(&mut self) -> Result<Option<IEncodedImage>>;

    /// Applies updated network and frame-rate targets.
    fn set_rates(&mut self, parameters: IRateControlParameters) -> Result<()>;

    /// Releases stream resources while keeping the object safe to drop.
    fn release(&mut self);
}

/// Creates encoder instances for one negotiated codec.
pub trait IVideoEncoderFactory: Send + Sync {
    /// Formats this factory can produce.
    fn get_supported_formats(&self) -> Vec<ISdpVideoFormat>;

    /// Reports support for a format and optional scalability mode.
    fn query_codec_support(
        &self,
        format: &ISdpVideoFormat,
        scalability_mode: Option<&str>,
    ) -> ICodecSupport;

    /// Creates an encoder for `format`.
    fn create(&self, format: &ISdpVideoFormat) -> Result<Box<dyn IVideoEncoder>>;
}

/// Decoder-specific initialization settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IVideoDecoderSettings {
    /// Codec selected for this decoder.
    pub ty: VideoCodecId,
}

impl IVideoDecoderSettings {
    unsafe fn from_raw(settings: &ICodecVideoDecoderSettings) -> Result<Self> {
        let codec = ISdpVideoFormat::from_raw(settings.codec).ok_or_else(|| {
            anyhow!(IBridgeError::Unsupported(
                "WebRTC requested an unsupported decoder codec"
            ))
        })?;

        Ok(Self { ty: codec.codec_id })
    }
}

/// Immutable options passed when a decoder is initialized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IVideoDecoderOptions {
    /// Number of CPU cores reported by WebRTC.
    pub number_of_cores: u32,
    /// Maximum compressed payload size in bytes.
    pub max_payload_size: usize,
}

impl IVideoDecoderOptions {
    unsafe fn from_raw(options: &ICodecVideoDecoderOptions) -> Self {
        Self {
            number_of_cores: options.number_of_cores,
            max_payload_size: options.max_payload_size,
        }
    }
}

/// One stateful video decoder.
pub trait IVideoDecoder: Send {
    /// Initializes or reconfigures the decoder.
    fn init(
        &mut self,
        settings: IVideoDecoderSettings,
        options: IVideoDecoderOptions,
    ) -> Result<()>;

    /// Submits one compressed image.
    fn decode(
        &mut self,
        image: IEncodedImage,
        missing_frames: bool,
        render_time_ms: i64,
    ) -> Result<()>;

    /// Returns the next decoded frame, or `None` when no frame is ready.
    fn next_decoded_image(&mut self) -> Result<Option<VideoFrame>>;

    /// Releases stream resources while keeping the object safe to drop.
    fn release(&mut self);
}

/// Creates decoder instances for one negotiated codec.
pub trait IVideoDecoderFactory: Send + Sync {
    /// Formats this factory can decode.
    fn get_supported_formats(&self) -> Vec<ISdpVideoFormat>;

    /// Creates a decoder for `format`.
    fn create(&self, format: &ISdpVideoFormat) -> Result<Box<dyn IVideoDecoder>>;
}

#[derive(Debug, Clone, Copy)]
enum IBridgeError {
    InvalidArgument(&'static str),
    Unsupported(&'static str),
}

impl std::fmt::Display for IBridgeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidArgument(message) | Self::Unsupported(message) => {
                formatter.write_str(message)
            }
        }
    }
}

impl std::error::Error for IBridgeError {}
