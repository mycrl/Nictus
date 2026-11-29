use anyhow::{Result, anyhow};
use codec::VideoFrame;

use super::{
    IBridgeError, IEncodedImage, ISdpVideoFormat, IVideoDecoder, IVideoDecoderFactory,
    IVideoDecoderOptions, IVideoDecoderSettings, VideoCodecId,
};

pub(super) struct IUnsupportedVideoDecoderFactory {
    codec_id: VideoCodecId,
}

impl IUnsupportedVideoDecoderFactory {
    pub(super) fn new(codec_id: VideoCodecId) -> Self {
        Self { codec_id }
    }
}

impl IVideoDecoderFactory for IUnsupportedVideoDecoderFactory {
    fn get_supported_formats(&self) -> Vec<ISdpVideoFormat> {
        Vec::new()
    }

    fn create(&self, format: &ISdpVideoFormat) -> Result<Box<dyn IVideoDecoder>> {
        if format.codec_id != self.codec_id {
            return Err(anyhow!(IBridgeError::Unsupported(
                "requested decoder codec does not match this factory"
            )));
        }

        Ok(Box::new(IUnsupportedVideoDecoder))
    }
}

struct IUnsupportedVideoDecoder;

impl IVideoDecoder for IUnsupportedVideoDecoder {
    fn init(
        &mut self,
        _settings: IVideoDecoderSettings,
        _options: IVideoDecoderOptions,
    ) -> Result<()> {
        Err(anyhow!(IBridgeError::Unsupported(
            "nictus-codec does not yet provide a decoder backend"
        )))
    }

    fn decode(
        &mut self,
        _image: IEncodedImage,
        _missing_frames: bool,
        _render_time_ms: i64,
    ) -> Result<()> {
        Err(anyhow!(IBridgeError::Unsupported(
            "nictus-codec does not yet provide a decoder backend"
        )))
    }

    fn next_decoded_image(&mut self) -> Result<Option<VideoFrame>> {
        Err(anyhow!(IBridgeError::Unsupported(
            "nictus-codec does not yet provide a decoder backend"
        )))
    }

    fn release(&mut self) {}
}
