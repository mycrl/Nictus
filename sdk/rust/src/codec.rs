//! Concrete Nictus codec implementations and codec discovery.

use std::{collections::HashMap, sync::Arc, task::Poll};

use anyhow::{Result, anyhow};
use hal::Graphics;
use streaming::codec::{
    ICodecError, ICodecSupport, IEncodedImage, IEncoderInfo, IRateControlParameters,
    ISdpVideoFormat, IVideoCodecSettings, IVideoEncoder, IVideoEncoderFactory,
    IVideoEncoderOptions,
};

pub use ::codec::{
    AudioFrame, RuntimeCodecProbe, VideoCodec, VideoCodecId, VideoCodecType, VideoEncoder,
    VideoEncoderError, VideoEncoderOptions, VideoFrame, VideoFramePayload, VideoFrameType,
    remove_log_handler, set_log_handler,
};

fn encoder_error(error: VideoEncoderError) -> anyhow::Error {
    let category = match error {
        VideoEncoderError::CodecNotFound
        | VideoEncoderError::InvalidCodec
        | VideoEncoderError::UnsupportedFrame
        | VideoEncoderError::FrameKindMismatch
        | VideoEncoderError::UnsupportedTextureFormat => {
            ICodecError::Unsupported("video encoder does not support this input")
        }
        VideoEncoderError::InvalidDimensions
        | VideoEncoderError::InvalidFrameRate
        | VideoEncoderError::InvalidBitrate
        | VideoEncoderError::InvalidSoftwareFrame
        | VideoEncoderError::TextureSizeMismatch
        | VideoEncoderError::TextureDeviceMismatch => {
            ICodecError::InvalidArgument("video encoder configuration is invalid")
        }
        VideoEncoderError::CreateHardwareDevice
        | VideoEncoderError::InitHardwareDevice
        | VideoEncoderError::CreateHardwareFrames
        | VideoEncoderError::InitHardwareFrames
        | VideoEncoderError::CreateQsvDevice
        | VideoEncoderError::CreateQsvFrames
        | VideoEncoderError::CreateContext
        | VideoEncoderError::CreatePacket
        | VideoEncoderError::CreateFrame
        | VideoEncoderError::ReferenceHardwareFrames
        | VideoEncoderError::CreateFrameBuffer
        | VideoEncoderError::TextureConversionFailed => {
            ICodecError::ResourceExhausted("video encoder resource allocation failed")
        }
        _ => ICodecError::Internal("video encoder operation failed"),
    };

    anyhow!(category)
}

/// One video codec with an available encoder implementation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoCodecInfo {
    /// Codec identity.
    pub id: VideoCodecId,
    /// SDP format name.
    pub sdp_name: &'static str,
    /// Whether an encoder backend is available.
    pub encoder_available: bool,
    /// Whether the encoder backend uses hardware acceleration.
    pub encoder_hardware: bool,
}

/// Codec discovery for the current machine and Graphics device.
pub struct VideoCodecCatalog;

impl VideoCodecCatalog {
    /// Returns every codec with an encoder available on `graphics`.
    pub fn available(graphics: &Arc<Graphics>) -> Vec<VideoCodecInfo> {
        [VideoCodecId::AVC, VideoCodecId::HEVC, VideoCodecId::AV1]
            .into_iter()
            .filter_map(|id| {
                let encoders = Self::encoder_implementations(id, graphics);
                (!encoders.is_empty()).then(|| VideoCodecInfo {
                    id,
                    sdp_name: match id {
                        VideoCodecId::AV1 => "AV1",
                        VideoCodecId::AVC => "H264",
                        VideoCodecId::HEVC => "H265",
                    },
                    encoder_available: true,
                    encoder_hardware: encoders
                        .iter()
                        .any(|codec| !matches!(codec, VideoCodec::Fallback(_))),
                })
            })
            .collect()
    }

    /// Returns encoder implementations available for `id`.
    pub fn encoder_implementations(id: VideoCodecId, graphics: &Arc<Graphics>) -> Vec<VideoCodec> {
        RuntimeCodecProbe::new(graphics.clone()).probe(VideoCodecType::Encoder(id))
    }

    /// Returns decoder implementations available for `id`.
    ///
    /// The streaming layer retains decoder interfaces, but this SDK does not
    /// install a concrete decoder implementation yet.
    pub fn decoder_implementations(_id: VideoCodecId) -> Vec<VideoCodec> {
        Vec::new()
    }

    /// Returns the first codec with an encoder available.
    pub fn default_encoder(graphics: &Arc<Graphics>) -> Option<VideoCodecId> {
        let codecs = Self::available(graphics);
        codecs
            .iter()
            .find(|codec| codec.encoder_hardware)
            .or_else(|| codecs.first())
            .map(|codec| codec.id)
    }

    /// Returns the first codec with a decoder available.
    pub fn default_decoder() -> Option<VideoCodecId> {
        None
    }
}

pub(crate) struct NictusVideoEncoderFactory {
    codec: VideoCodec,
    codec_id: VideoCodecId,
    graphics: Arc<Graphics>,
}

impl NictusVideoEncoderFactory {
    pub(crate) fn new(codec: VideoCodec, codec_id: VideoCodecId, graphics: Arc<Graphics>) -> Self {
        Self {
            codec,
            codec_id,
            graphics,
        }
    }
}

impl IVideoEncoderFactory for NictusVideoEncoderFactory {
    fn get_supported_formats(&self) -> Vec<ISdpVideoFormat> {
        vec![self.codec_id.into()]
    }

    fn query_codec_support(
        &self,
        format: &ISdpVideoFormat,
        scalability_mode: Option<&str>,
    ) -> ICodecSupport {
        ICodecSupport {
            is_supported: format.codec_id == self.codec_id
                && scalability_mode
                    .is_none_or(|mode| mode.is_empty() || mode.eq_ignore_ascii_case("L1T1")),
            is_power_efficient: !matches!(self.codec, VideoCodec::Fallback(_)),
        }
    }

    fn create(&self, format: &ISdpVideoFormat) -> Result<Box<dyn IVideoEncoder>> {
        if format.codec_id != self.codec_id {
            return Err(anyhow!(ICodecError::Unsupported(
                "requested encoder codec does not match this factory"
            )));
        }

        tracing::info!(
            target: "codec.lifecycle",
            codec = ?self.codec,
            implementation = self.codec.codec_name(),
            "WebRTC video encoder instance created"
        );

        Ok(Box::new(NictusVideoEncoder::new(
            self.codec,
            self.codec_id,
            self.graphics.clone(),
        )))
    }
}

#[derive(Debug, Clone, Copy)]
struct FrameMetadata {
    rtp_timestamp: u32,
    capture_timestamp_us: i64,
}

struct NictusVideoEncoder {
    codec: VideoCodec,
    codec_id: VideoCodecId,
    graphics: Arc<Graphics>,
    settings: Option<IVideoCodecSettings>,
    encoder: Option<VideoEncoder>,
    pending_metadata: HashMap<i64, FrameMetadata>,
    last_metadata: Option<FrameMetadata>,
    force_initial_keyframe: bool,
}

impl NictusVideoEncoder {
    fn new(codec: VideoCodec, codec_id: VideoCodecId, graphics: Arc<Graphics>) -> Self {
        Self {
            codec,
            codec_id,
            graphics,
            settings: None,
            encoder: None,
            pending_metadata: HashMap::new(),
            last_metadata: None,
            force_initial_keyframe: false,
        }
    }

    fn create_backend(&self, settings: IVideoCodecSettings) -> Result<VideoEncoder> {
        let fps = settings.max_framerate.clamp(1, u32::from(u8::MAX)) as u8;
        let min_bitrate = settings.min_bitrate.max(1);
        let max_bitrate = settings.max_bitrate.max(min_bitrate);
        let bitrate = settings.start_bitrate.clamp(min_bitrate, max_bitrate);

        VideoEncoder::new(
            VideoEncoderOptions {
                codec: self.codec,
                width: u32::from(settings.width),
                height: u32::from(settings.height),
                fps,
                bitrate,
                max_bitrate,
                min_bitrate,
            },
            self.graphics.clone(),
        )
        .map_err(|error| {
            tracing::error!(
                target: "codec.lifecycle",
                implementation = self.codec.codec_name(),
                %error,
                "failed to initialize video encoder backend"
            );

            encoder_error(error)
        })
    }
}

impl IVideoEncoder for NictusVideoEncoder {
    fn get_encoder_info(&self) -> IEncoderInfo {
        let hardware = !matches!(self.codec, VideoCodec::Fallback(_));

        IEncoderInfo {
            implementation_name: format!("ffmpeg-{}", self.codec.codec_name()),
            is_hardware_accelerated: hardware,
            supports_native_handle: hardware,
            has_trusted_rate_controller: false,
            requested_resolution_alignment: 2,
        }
    }

    fn init(
        &mut self,
        settings: IVideoCodecSettings,
        _options: IVideoEncoderOptions,
    ) -> Result<()> {
        if settings.ty != self.codec_id {
            return Err(anyhow!(ICodecError::InvalidArgument(
                "encoder settings use a different codec"
            )));
        }

        if settings.width == 0 || settings.height == 0 || settings.max_framerate == 0 {
            return Err(anyhow!(ICodecError::InvalidArgument(
                "encoder dimensions and frame rate must be non-zero"
            )));
        }

        self.encoder = Some(self.create_backend(settings)?);
        self.settings = Some(settings);
        self.pending_metadata.clear();
        self.last_metadata = None;
        self.force_initial_keyframe = true;

        tracing::info!(
            target: "codec.lifecycle",
            implementation = self.codec.codec_name(),
            settings = ?settings,
            "video encoder initialized"
        );

        Ok(())
    }

    fn encode(&mut self, mut frame: VideoFrame, types: &[VideoFrameType]) -> Result<()> {
        if self.settings.is_none() {
            return Err(anyhow!(ICodecError::InvalidArgument(
                "encoder must be initialized before encoding"
            )));
        }

        self.encoder.as_ref().ok_or_else(|| {
            anyhow!(ICodecError::InvalidArgument(
                "encoder must be initialized before encoding"
            ))
        })?;

        if self.force_initial_keyframe {
            frame.ty = VideoFrameType::Key;

            tracing::debug!(
                target: "codec.lifecycle",
                implementation = self.codec.codec_name(),
                "forcing initial video keyframe"
            );
        } else if types.contains(&VideoFrameType::Key) {
            frame.ty = VideoFrameType::Key;
        } else if !types.is_empty() {
            frame.ty = VideoFrameType::Delta;
        }

        let metadata = FrameMetadata {
            rtp_timestamp: frame.rtp_timestamp,
            capture_timestamp_us: frame.timestamp_us.min(i64::MAX as u64) as i64,
        };

        let pts = (u128::from(frame.timestamp_us) * 90 / 1000).min(i64::MAX as u128) as i64;

        let encoder = self.encoder.as_mut().expect("encoder was checked above");
        match encoder.encode(frame).map_err(encoder_error)? {
            Poll::Ready(()) => {}
            Poll::Pending => {
                tracing::warn!("video encoder input queue is full");
            }
        }

        self.force_initial_keyframe = false;
        self.pending_metadata.insert(pts, metadata);
        self.last_metadata = Some(metadata);

        Ok(())
    }

    fn next_encoded_image(&mut self) -> Result<Option<IEncodedImage>> {
        let Some(encoder) = self.encoder.as_mut() else {
            return Ok(None);
        };

        let packet = match encoder.next_packet().map_err(encoder_error)? {
            Poll::Ready(packet) => packet,
            Poll::Pending => return Ok(None),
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

        Ok(Some(IEncodedImage {
            data: Arc::from(packet.bytes()),
            ty: if packet.is_keyframe() {
                VideoFrameType::Key
            } else {
                VideoFrameType::Delta
            },
            width: u32::from(settings.width),
            height: u32::from(settings.height),
            rtp_timestamp: metadata.rtp_timestamp,
            capture_timestamp_us: metadata.capture_timestamp_us,
        }))
    }

    fn set_rates(&mut self, parameters: IRateControlParameters) -> Result<()> {
        let Some(mut settings) = self.settings else {
            return Ok(());
        };

        tracing::debug!(
            target: "codec.lifecycle",
            implementation = self.codec.codec_name(),
            parameters = ?parameters,
            settings = ?settings,
            "video rate control requested"
        );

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
        let bitrate = bitrate.clamp(min_bitrate, max_bitrate);

        if let Some(encoder) = self.encoder.as_mut() {
            encoder
                .set_rates(bitrate, max_bitrate, fps)
                .map_err(|error| {
                    tracing::error!(
                        target: "codec.lifecycle",
                        implementation = self.codec.codec_name(),
                        bitrate,
                        max_bitrate,
                        fps,
                        %error,
                        "failed to update video encoder rates"
                    );

                    encoder_error(error)
                })?;
        }

        let _ = parameters.bandwidth;

        if settings.start_bitrate != bitrate || settings.max_framerate != fps {
            settings.start_bitrate = bitrate;
            settings.max_framerate = fps;

            tracing::debug!(
                target: "codec.lifecycle",
                implementation = self.codec.codec_name(),
                parameters = ?parameters,
                settings = ?settings,
                rc_buffer_bytes = settings.start_bitrate / 8,
                backend_active = self.encoder.is_some(),
                "video encoder rate configuration updated"
            );
        }

        self.settings = Some(settings);

        Ok(())
    }

    fn release(&mut self) {
        if self.encoder.take().is_some() {
            tracing::info!(
                target: "codec.lifecycle",
                implementation = self.codec.codec_name(),
                settings = ?self.settings,
                "video encoder released with pending packet metadata"
            );

            // Pending output metadata no longer has a backend that can consume it.
        }

        self.pending_metadata.clear();
        self.last_metadata = None;
        self.force_initial_keyframe = false;
    }
}

impl Drop for NictusVideoEncoder {
    fn drop(&mut self) {
        if self.encoder.is_some() {
            tracing::info!(
                target: "codec.lifecycle",
                implementation = self.codec.codec_name(),
                "dropping live video encoder without explicit release"
            );

            // The backend field is released immediately after this hook returns.
        }
    }
}
