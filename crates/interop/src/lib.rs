#![warn(missing_docs)]

//! Conversions between transport-neutral gateway types and WebRTC streaming
//! types.
//!
//! This crate is an adapter boundary for the Nictus SDK. It depends on both
//! `gateway` and `streaming`; those crates must not depend on it.

use gateway::{
    RTCIceCandidate as GatewayIceCandidate, RTCIceServer as GatewayIceServer,
    RTCSessionDescription as GatewayDescription,
    RTCSessionDescriptionType as GatewayDescriptionType, VideoCodec as GatewayVideoCodec,
    VideoResolution as GatewayVideoResolution, VideoSettings as GatewayVideoSettings,
};

use streaming::{
    VideoResolution, VideoSettings,
    codec::VideoCodecId,
    connection::RTCIceServer,
    description::{RTCIceCandidate, RTCSessionDescription, RTCSessionDescriptionType},
};

/// Converts a gateway type into its streaming representation.
///
/// The trait is defined by this crate because neither `gateway` nor `streaming`
/// owns both types involved in these conversions.
///
/// ```
/// use gateway::VideoCodec;
/// use nictus_interop::IntoStreaming;
/// use streaming::codec::VideoCodecId;
///
/// assert_eq!(
///     VideoCodec::H264.into_streaming(),
///     VideoCodecId::AVC
/// );
/// ```
pub trait IntoStreaming {
    /// Converted streaming type.
    type Output;

    /// Converts this gateway value into its streaming representation.
    fn into_streaming(self) -> Self::Output;
}

/// Converts a streaming type into its gateway representation.
///
/// ```
/// use gateway::VideoCodec;
/// use nictus_interop::IntoGateway;
/// use streaming::codec::VideoCodecId;
///
/// assert_eq!(
///     VideoCodecId::AV1.into_gateway(),
///     VideoCodec::Av1
/// );
/// ```
pub trait IntoGateway {
    /// Converted gateway type.
    type Output;

    /// Converts this streaming value into its gateway representation.
    fn into_gateway(self) -> Self::Output;
}

impl IntoStreaming for GatewayVideoCodec {
    type Output = VideoCodecId;

    fn into_streaming(self) -> Self::Output {
        match self {
            Self::H264 => VideoCodecId::AVC,
            Self::Hevc => VideoCodecId::HEVC,
            Self::Av1 => VideoCodecId::AV1,
        }
    }
}

impl IntoGateway for VideoCodecId {
    type Output = GatewayVideoCodec;

    fn into_gateway(self) -> Self::Output {
        match self {
            Self::AVC => GatewayVideoCodec::H264,
            Self::HEVC => GatewayVideoCodec::Hevc,
            Self::AV1 => GatewayVideoCodec::Av1,
        }
    }
}

impl IntoStreaming for GatewayVideoResolution {
    type Output = VideoResolution;

    fn into_streaming(self) -> Self::Output {
        VideoResolution {
            width: self.width,
            height: self.height,
        }
    }
}

impl IntoGateway for VideoResolution {
    type Output = GatewayVideoResolution;

    fn into_gateway(self) -> Self::Output {
        GatewayVideoResolution {
            width: self.width,
            height: self.height,
        }
    }
}

impl IntoStreaming for GatewayVideoSettings {
    type Output = VideoSettings;

    fn into_streaming(self) -> Self::Output {
        VideoSettings {
            codec: self.codec.into_streaming(),
            resolution: self.resolution.into_streaming(),
            fps: self.fps,
            bitrate_kbps: self.bitrate_kbps,
        }
    }
}

impl IntoGateway for VideoSettings {
    type Output = GatewayVideoSettings;

    fn into_gateway(self) -> Self::Output {
        GatewayVideoSettings {
            codec: self.codec.into_gateway(),
            resolution: self.resolution.into_gateway(),
            fps: self.fps,
            bitrate_kbps: self.bitrate_kbps,
        }
    }
}

impl IntoStreaming for GatewayIceServer {
    type Output = RTCIceServer;

    fn into_streaming(self) -> Self::Output {
        RTCIceServer {
            urls: self.urls,
            username: self.username,
            credential: self.credential,
        }
    }
}

impl IntoGateway for RTCIceServer {
    type Output = GatewayIceServer;

    fn into_gateway(self) -> Self::Output {
        GatewayIceServer {
            urls: self.urls,
            username: self.username,
            credential: self.credential,
        }
    }
}

impl IntoStreaming for GatewayDescriptionType {
    type Output = RTCSessionDescriptionType;

    fn into_streaming(self) -> Self::Output {
        match self {
            Self::Offer => RTCSessionDescriptionType::Offer,
            Self::PrAnswer => RTCSessionDescriptionType::PrAnswer,
            Self::Answer => RTCSessionDescriptionType::Answer,
            Self::Rollback => RTCSessionDescriptionType::Rollback,
        }
    }
}

impl IntoGateway for RTCSessionDescriptionType {
    type Output = GatewayDescriptionType;

    fn into_gateway(self) -> Self::Output {
        match self {
            Self::Offer => GatewayDescriptionType::Offer,
            Self::PrAnswer => GatewayDescriptionType::PrAnswer,
            Self::Answer => GatewayDescriptionType::Answer,
            Self::Rollback => GatewayDescriptionType::Rollback,
        }
    }
}

impl IntoStreaming for GatewayDescription {
    type Output = RTCSessionDescription;

    fn into_streaming(self) -> Self::Output {
        RTCSessionDescription {
            kind: self.kind.into_streaming(),
            sdp: self.sdp,
        }
    }
}

impl IntoGateway for RTCSessionDescription {
    type Output = GatewayDescription;

    fn into_gateway(self) -> Self::Output {
        GatewayDescription {
            kind: self.kind.into_gateway(),
            sdp: self.sdp,
        }
    }
}

impl IntoStreaming for GatewayIceCandidate {
    type Output = RTCIceCandidate;

    fn into_streaming(self) -> Self::Output {
        RTCIceCandidate {
            candidate: self.candidate,
            sdp_mid: self.sdp_mid,
            sdp_mline_index: self.sdp_mline_index,
        }
    }
}

impl IntoGateway for RTCIceCandidate {
    type Output = GatewayIceCandidate;

    fn into_gateway(self) -> Self::Output {
        GatewayIceCandidate {
            candidate: self.candidate,
            sdp_mid: self.sdp_mid,
            sdp_mline_index: self.sdp_mline_index,
        }
    }
}
