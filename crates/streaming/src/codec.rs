//! Video codec selection.
//!
//! librtc owns every codec implementation. Rust only discovers what the current
//! build can do and asks for one codec per direction. There are no encoder or
//! decoder traits here on purpose: codec logic stays in C++.

use serde::{Deserialize, Serialize};

use crate::cxx;

/// A video codec identity that librtc, FFmpeg or a hardware backend can
/// provide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum VideoCodecId {
    /// AOMedia AV1.
    Av1,
    /// ITU-T H.264 / ISO AVC.
    H264,
}

impl VideoCodecId {
    /// Returns the SDP name WebRTC uses for this codec.
    pub fn sdp_name(self) -> &'static str {
        match self {
            Self::Av1 => "AV1",
            Self::H264 => "H264",
        }
    }

    pub(crate) fn into_raw(self) -> cxx::RTCVideoCodecType {
        match self {
            Self::Av1 => cxx::RTCVideoCodecType::RTCVideoCodecTypeAV1,
            Self::H264 => cxx::RTCVideoCodecType::RTCVideoCodecTypeH264,
        }
    }

    pub(crate) fn from_sys(value: cxx::RTCVideoCodecType) -> Option<Self> {
        match value {
            cxx::RTCVideoCodecType::RTCVideoCodecTypeAV1 => Some(Self::Av1),
            cxx::RTCVideoCodecType::RTCVideoCodecTypeH264 => Some(Self::H264),
            _ => None,
        }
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
/// The two directions are independent. Leave `encoder` as `None` for a
/// receive-only connection, and `decoder` as `None` for a send-only one; librtc
/// then picks the first codec with a usable backend for that direction.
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

/// Returns every video codec this build can actually use.
///
/// The list is probed from the compiled-in backends, so it can be empty when
/// the crate was built without FFmpeg.
pub fn available_video_codecs() -> Vec<VideoCodecInfo> {
    let mut count = 0usize;
    // SAFETY: count is a valid out-parameter. The returned pointer is static
    // storage owned by librtc and stays valid for the process lifetime.
    let raw = unsafe { cxx::rtc_get_video_codecs(&mut count) };
    if raw.is_null() || count == 0 {
        return Vec::new();
    }

    // SAFETY: librtc guarantees `count` initialized entries at `raw`.
    let entries = unsafe { std::slice::from_raw_parts(raw, count) };

    entries
        .iter()
        .filter_map(|entry| {
            let id = VideoCodecId::from_sys(entry.type_)?;
            // SAFETY: sdp_name points at static storage for a known codec.
            let sdp_name = if entry.sdp_name.is_null() {
                id.sdp_name()
            } else {
                unsafe { std::ffi::CStr::from_ptr(entry.sdp_name) }
                    .to_str()
                    .unwrap_or(id.sdp_name())
            };

            Some(VideoCodecInfo {
                id,
                sdp_name,
                encoder_available: entry.encoder_available,
                decoder_available: entry.decoder_available,
                encoder_hardware: entry.encoder_hardware,
                decoder_hardware: entry.decoder_hardware,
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

/// Returns the first codec with an available decoder, preferring hardware.
pub fn default_decoder_codec() -> Option<VideoCodecId> {
    let codecs = available_video_codecs();
    codecs
        .iter()
        .find(|codec| codec.decoder_available && codec.decoder_hardware)
        .or_else(|| codecs.iter().find(|codec| codec.decoder_available))
        .map(|codec| codec.id)
}

mod new {}
