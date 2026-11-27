//! Media frame types re-exported under the historical `media` path.
//!
//! librtc owns every video codec. There are no encoder, decoder, factory, or
//! packet abstractions here: Rust selects a codec with
//! [`VideoCodecConfig`](crate::codec::VideoCodecConfig) and librtc builds the
//! corresponding FFmpeg backend internally.

use std::fmt;

pub use crate::frame::{
    AudioFrame,
    NativeFrameKind,
    NativeVideoFrame,
    NativeVideoHandle,
    VideoFrame,
    VideoFrameBufferType,
};

/// Failure while converting media values to or from their C ABI forms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaConversionError {
    /// An audio frame has invalid sample data.
    InvalidAudioFrame,
    /// A video frame has invalid dimensions, planes, strides, or native data.
    InvalidVideoFrame,
    /// A compressed packet has invalid data or metadata.
    InvalidPacket,
    /// An SDP video format contains an invalid string or pointer.
    InvalidSdpVideoFormat,
}

impl fmt::Display for MediaConversionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidAudioFrame => "invalid audio frame",
            Self::InvalidVideoFrame => "invalid video frame",
            Self::InvalidPacket => "invalid compressed packet",
            Self::InvalidSdpVideoFormat => "invalid SDP video format",
        })
    }
}

impl std::error::Error for MediaConversionError {}
