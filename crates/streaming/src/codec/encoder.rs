use std::{collections::HashMap, sync::Arc, task::Poll};

use anyhow::{Result, anyhow};
use codec::{VideoCodec, VideoEncoder, VideoEncoderOptions, VideoFrame, VideoFrameType};
use hal::{EncoderHardware, HardwareBackend};

use super::{
    IBridgeError, ICodecSupport, IEncodedImage, IEncoderInfo, IRateControlParameters,
    ISdpVideoFormat, IVideoCodecSettings, IVideoEncoder, IVideoEncoderFactory,
    IVideoEncoderOptions, VideoCodecId,
};

pub(super) struct INictusVideoEncoderFactory {
    codec: VideoCodec,
    codec_id: VideoCodecId,
}

impl INictusVideoEncoderFactory {
    pub(super) fn new(codec: VideoCodec, codec_id: VideoCodecId) -> Self {
        Self { codec, codec_id }
    }
}

impl IVideoEncoderFactory for INictusVideoEncoderFactory {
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
            return Err(anyhow!(IBridgeError::Unsupported(
                "requested encoder codec does not match this factory"
            )));
        }

        Ok(Box::new(INictusVideoEncoder::new(
            self.codec,
            self.codec_id,
        )))
    }
}

#[derive(Debug, Clone, Copy)]
struct IFrameMetadata {
    rtp_timestamp: u32,
    capture_timestamp_us: i64,
}

struct INictusVideoEncoder {
    codec: VideoCodec,
    codec_id: VideoCodecId,
    settings: Option<IVideoCodecSettings>,
    encoder: Option<VideoEncoder>,
    pending_metadata: HashMap<i64, IFrameMetadata>,
    last_metadata: Option<IFrameMetadata>,
}

impl INictusVideoEncoder {
    fn new(codec: VideoCodec, codec_id: VideoCodecId) -> Self {
        Self {
            codec,
            codec_id,
            settings: None,
            encoder: None,
            pending_metadata: HashMap::new(),
            last_metadata: None,
        }
    }

    fn create_hardware(&self) -> Result<Option<EncoderHardware>> {
        Ok(match self.codec {
            VideoCodec::Nvidia(_) => Some(EncoderHardware::new(HardwareBackend::Nvidia)?),
            VideoCodec::Qsv(_) => Some(EncoderHardware::new(HardwareBackend::Intel)?),
            VideoCodec::Fallback(_) => None,
        })
    }

    fn create_backend(&self, settings: IVideoCodecSettings) -> Result<VideoEncoder> {
        let fps = settings.max_framerate.clamp(1, u32::from(u8::MAX)) as u8;
        let min_bitrate = settings.min_bitrate.max(1);
        let max_bitrate = settings.max_bitrate.max(min_bitrate);
        let bitrate = settings.start_bitrate.clamp(min_bitrate, max_bitrate);
        let hardware = self.create_hardware()?;

        Ok(VideoEncoder::new(
            VideoEncoderOptions {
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

impl IVideoEncoder for INictusVideoEncoder {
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
            return Err(anyhow!(IBridgeError::InvalidArgument(
                "encoder settings use a different codec"
            )));
        }

        if settings.width == 0 || settings.height == 0 || settings.max_framerate == 0 {
            return Err(anyhow!(IBridgeError::InvalidArgument(
                "encoder dimensions and frame rate must be non-zero"
            )));
        }

        let encoder = self.create_backend(settings)?;
        self.settings = Some(settings);
        self.encoder = Some(encoder);
        self.pending_metadata.clear();
        self.last_metadata = None;

        Ok(())
    }

    fn encode(&mut self, mut frame: VideoFrame, types: &[VideoFrameType]) -> Result<()> {
        if self.settings.is_none() {
            return Err(anyhow!(IBridgeError::InvalidArgument(
                "encoder must be initialized before encoding"
            )));
        }

        let encoder = self.encoder.as_mut().ok_or_else(|| {
            anyhow!(IBridgeError::InvalidArgument(
                "encoder must be initialized before encoding"
            ))
        })?;

        if types.contains(&VideoFrameType::Key) {
            frame.ty = VideoFrameType::Key;
        } else if !types.is_empty() {
            frame.ty = VideoFrameType::Delta;
        }

        let metadata = IFrameMetadata {
            rtp_timestamp: frame.rtp_timestamp,
            capture_timestamp_us: frame.timestamp_us.min(i64::MAX as u64) as i64,
        };

        let pts = (u128::from(frame.timestamp_us) * 90 / 1000).min(i64::MAX as u128) as i64;
        let _ = encoder.encode(frame)?;

        self.pending_metadata.insert(pts, metadata);
        self.last_metadata = Some(metadata);

        Ok(())
    }

    fn next_encoded_image(&mut self) -> Result<Option<IEncodedImage>> {
        let Some(encoder) = self.encoder.as_mut() else {
            return Ok(None);
        };

        let packet = match encoder.next_packet()? {
            Poll::Ready(packet) => packet,
            Poll::Pending => return Ok(None),
        };

        let settings = self.settings.expect("initialized encoder has settings");
        let metadata = self
            .pending_metadata
            .remove(&packet.pts())
            .or(self.last_metadata)
            .unwrap_or(IFrameMetadata {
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
