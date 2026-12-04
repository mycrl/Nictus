//! Transport-neutral gateway protocol used by Nictus nodes, the router, and
//! browsers.
//!
//! Native callers own their physical connection, multiplexing, and connection
//! lifecycle. They pass byte streams through protorpc
//! [`IOStream`](protorpc::transport::IOStream) values and implement protorpc
//! [`Transport`](protorpc::transport::Transport) when a service needs to open
//! a new stream.
//!
//! Protocol buffer types are private implementation details. Public APIs use the
//! Rust types in this module.

#[cfg(target_arch = "wasm32")]
mod browser;

#[cfg(not(target_arch = "wasm32"))]
pub mod node;

#[cfg(not(target_arch = "wasm32"))]
pub mod server;

#[cfg(not(target_arch = "wasm32"))]
pub mod transport;

#[cfg(not(target_arch = "wasm32"))]
pub use transport::NodeTransport;

mod proto {
    #![allow(
        clippy::all,
        dead_code,
        missing_docs,
        non_camel_case_types,
        non_snake_case,
        non_upper_case_globals
    )]

    include!(concat!(env!("OUT_DIR"), "/nictus.gateway.rs"));
}

pub use protorpc::async_trait;

#[cfg(target_arch = "wasm32")]
pub use browser::Gateway;

#[cfg(not(target_arch = "wasm32"))]
use futures_util::Stream;

#[cfg(not(target_arch = "wasm32"))]
use std::pin::Pin;

use serde::{Deserialize, Serialize};

/// A video codec supported by the host.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    /// ITU-T H.264.
    H264,
    /// ITU-T H.265/HEVC.
    Hevc,
    /// AOMedia AV1.
    Av1,
}

impl From<VideoCodec> for proto::VideoCodec {
    fn from(codec: VideoCodec) -> Self {
        match codec {
            VideoCodec::H264 => Self::H264,
            VideoCodec::Hevc => Self::Hevc,
            VideoCodec::Av1 => Self::Av1,
        }
    }
}

impl TryFrom<proto::VideoCodec> for VideoCodec {
    type Error = String;

    fn try_from(codec: proto::VideoCodec) -> Result<Self, Self::Error> {
        match codec {
            proto::VideoCodec::H264 => Ok(Self::H264),
            proto::VideoCodec::Hevc => Ok(Self::Hevc),
            proto::VideoCodec::Av1 => Ok(Self::Av1),
        }
    }
}

/// One encoded video resolution.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoResolution {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
}

impl From<VideoResolution> for proto::VideoResolution {
    fn from(resolution: VideoResolution) -> Self {
        Self {
            width: resolution.width,
            height: resolution.height,
        }
    }
}

impl From<proto::VideoResolution> for VideoResolution {
    fn from(resolution: proto::VideoResolution) -> Self {
        Self {
            width: resolution.width,
            height: resolution.height,
        }
    }
}

/// Video settings selected for one session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoSettings {
    /// Codec used in both directions.
    pub codec: VideoCodec,
    /// Requested output resolution.
    pub resolution: VideoResolution,
    /// Maximum output frame rate.
    pub fps: u32,
    /// Maximum target bitrate in kilobits per second.
    pub bitrate_kbps: u32,
}

impl From<VideoSettings> for proto::VideoSettings {
    fn from(settings: VideoSettings) -> Self {
        Self {
            codec: proto::VideoCodec::from(settings.codec) as i32,
            resolution: Some(settings.resolution.into()),
            fps: settings.fps,
            bitrate_kbps: settings.bitrate_kbps,
        }
    }
}

impl TryFrom<proto::VideoSettings> for VideoSettings {
    type Error = String;

    fn try_from(settings: proto::VideoSettings) -> Result<Self, Self::Error> {
        let codec = proto::VideoCodec::try_from(settings.codec)
            .map_err(|_| format!("unknown video codec value {}", settings.codec))?;
        let resolution = settings
            .resolution
            .ok_or_else(|| "video resolution is missing".to_owned())?;

        Ok(Self {
            codec: codec.try_into()?,
            resolution: resolution.into(),
            fps: settings.fps,
            bitrate_kbps: settings.bitrate_kbps,
        })
    }
}

/// Video choices advertised by one host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoCapabilities {
    /// Codecs for which the host has an encoder.
    pub codecs: Vec<VideoCodec>,
    /// Output resolutions accepted by the host.
    pub resolutions: Vec<VideoResolution>,
    /// Output frame rates accepted by the host.
    pub frame_rates: Vec<u32>,
}

impl From<VideoCapabilities> for proto::VideoCapabilities {
    fn from(capabilities: VideoCapabilities) -> Self {
        Self {
            codecs: capabilities
                .codecs
                .into_iter()
                .map(|codec| proto::VideoCodec::from(codec) as i32)
                .collect(),
            resolutions: capabilities
                .resolutions
                .into_iter()
                .map(Into::into)
                .collect(),
            frame_rates: capabilities.frame_rates,
        }
    }
}

impl TryFrom<proto::VideoCapabilities> for VideoCapabilities {
    type Error = String;

    fn try_from(capabilities: proto::VideoCapabilities) -> Result<Self, Self::Error> {
        Ok(Self {
            codecs: capabilities
                .codecs
                .into_iter()
                .map(|codec| {
                    proto::VideoCodec::try_from(codec)
                        .map_err(|_| format!("unknown video codec value {codec}"))
                        .and_then(VideoCodec::try_from)
                })
                .collect::<Result<_, _>>()?,
            resolutions: capabilities
                .resolutions
                .into_iter()
                .map(Into::into)
                .collect(),
            frame_rates: capabilities.frame_rates,
        })
    }
}

/// One STUN or TURN endpoint.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RTCIceServer {
    /// STUN or TURN URLs.
    pub urls: Vec<String>,
    /// TURN username.
    pub username: Option<String>,
    /// TURN credential.
    pub credential: Option<String>,
}

impl From<RTCIceServer> for proto::IceServer {
    fn from(server: RTCIceServer) -> Self {
        Self {
            urls: server.urls,
            username: server.username,
            credential: server.credential,
        }
    }
}

impl From<proto::IceServer> for RTCIceServer {
    fn from(server: proto::IceServer) -> Self {
        Self {
            urls: server.urls,
            username: server.username,
            credential: server.credential,
        }
    }
}

/// Which part of an offer/answer exchange an SDP description represents.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RTCSessionDescriptionType {
    /// Initial proposal.
    Offer,
    /// Provisional answer.
    #[serde(rename = "pranswer")]
    PrAnswer,
    /// Final answer.
    Answer,
    /// Rollback to the previous stable state.
    Rollback,
}

/// One SDP offer, answer, provisional answer, or rollback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RTCSessionDescription {
    /// Description kind.
    #[serde(rename = "type")]
    pub kind: RTCSessionDescriptionType,
    /// Session description text.
    pub sdp: String,
}

impl From<RTCSessionDescription> for proto::SdpDescription {
    fn from(description: RTCSessionDescription) -> Self {
        Self {
            kind: match description.kind {
                RTCSessionDescriptionType::Offer => "offer",
                RTCSessionDescriptionType::PrAnswer => "pranswer",
                RTCSessionDescriptionType::Answer => "answer",
                RTCSessionDescriptionType::Rollback => "rollback",
            }
            .to_owned(),
            sdp: description.sdp,
        }
    }
}

impl TryFrom<proto::SdpDescription> for RTCSessionDescription {
    type Error = String;

    fn try_from(description: proto::SdpDescription) -> Result<Self, Self::Error> {
        let kind = match description.kind.as_str() {
            "offer" => RTCSessionDescriptionType::Offer,
            "pranswer" => RTCSessionDescriptionType::PrAnswer,
            "answer" => RTCSessionDescriptionType::Answer,
            "rollback" => RTCSessionDescriptionType::Rollback,
            value => return Err(format!("unknown SDP description kind {value}")),
        };

        Ok(Self {
            kind,
            sdp: description.sdp,
        })
    }
}

/// One ICE candidate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RTCIceCandidate {
    /// SDP candidate attribute.
    pub candidate: String,
    /// Identification tag of the media section.
    pub sdp_mid: String,
    /// Zero-based media-section index.
    pub sdp_mline_index: u8,
}

impl From<RTCIceCandidate> for proto::IceCandidate {
    fn from(candidate: RTCIceCandidate) -> Self {
        Self {
            candidate: candidate.candidate,
            sdp_mid: candidate.sdp_mid,
            sdp_mline_index: u32::from(candidate.sdp_mline_index),
        }
    }
}

impl TryFrom<proto::IceCandidate> for RTCIceCandidate {
    type Error = String;

    fn try_from(candidate: proto::IceCandidate) -> Result<Self, Self::Error> {
        Ok(Self {
            candidate: candidate.candidate,
            sdp_mid: candidate.sdp_mid,
            sdp_mline_index: candidate
                .sdp_mline_index
                .try_into()
                .map_err(|_| "ICE media-section index exceeds 255".to_owned())?,
        })
    }
}

/// One WebRTC signaling payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum Signal {
    /// Session offer.
    Offer(RTCSessionDescription),
    /// Session answer.
    Answer(RTCSessionDescription),
    /// Trickled ICE candidate.
    IceCandidate(RTCIceCandidate),
}

impl From<Signal> for proto::Signal {
    fn from(signal: Signal) -> Self {
        let signal = match signal {
            Signal::Offer(description) => proto::signal::Signal::Offer(description.into()),
            Signal::Answer(description) => proto::signal::Signal::Answer(description.into()),
            Signal::IceCandidate(candidate) => {
                proto::signal::Signal::IceCandidate(candidate.into())
            }
        };

        Self {
            signal: Some(signal),
        }
    }
}

impl TryFrom<proto::Signal> for Signal {
    type Error = String;

    fn try_from(signal: proto::Signal) -> Result<Self, Self::Error> {
        match signal
            .signal
            .ok_or_else(|| "signal payload is missing".to_owned())?
        {
            proto::signal::Signal::Offer(description) => Ok(Self::Offer(description.try_into()?)),
            proto::signal::Signal::Answer(description) => Ok(Self::Answer(description.try_into()?)),
            proto::signal::Signal::IceCandidate(candidate) => {
                Ok(Self::IceCandidate(candidate.try_into()?))
            }
        }
    }
}

/// Public information about one connected host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    /// Stable node identifier.
    pub id: String,
    /// Human-readable node name.
    pub name: String,
    /// Host media capabilities.
    pub capabilities: VideoCapabilities,
}

impl From<Node> for proto::Node {
    fn from(node: Node) -> Self {
        Self {
            id: node.id,
            name: node.name,
            capabilities: Some(node.capabilities.into()),
        }
    }
}

impl TryFrom<proto::Node> for Node {
    type Error = String;

    fn try_from(node: proto::Node) -> Result<Self, Self::Error> {
        let capabilities = node
            .capabilities
            .ok_or_else(|| "node capabilities are missing".to_owned())?;

        Ok(Self {
            id: node.id,
            name: node.name,
            capabilities: capabilities.try_into()?,
        })
    }
}

/// One cached browser preview image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// JPEG image bytes.
    pub jpeg: Vec<u8>,
    /// Monotonic revision assigned by the gateway.
    pub revision: u64,
}

impl From<Snapshot> for proto::Snapshot {
    fn from(snapshot: Snapshot) -> Self {
        Self {
            jpeg: snapshot.jpeg,
            revision: snapshot.revision,
        }
    }
}

impl TryFrom<proto::Snapshot> for Snapshot {
    type Error = String;

    fn try_from(snapshot: proto::Snapshot) -> Result<Self, Self::Error> {
        if snapshot.jpeg.is_empty() {
            return Err("snapshot image is empty".to_owned());
        }

        Ok(Self {
            jpeg: snapshot.jpeg,
            revision: snapshot.revision,
        })
    }
}

/// Server-created immutable session metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    /// Stable session identifier.
    pub id: String,
    /// Host node identifier.
    pub node: String,
    /// Browser-selected settings.
    pub settings: VideoSettings,
    /// ICE servers shared by both peers.
    pub ice_servers: Vec<RTCIceServer>,
}

/// Public session metadata exposed to browser occupancy discovery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// Stable session identifier.
    pub id: String,
    /// Host node identifier.
    pub node: String,
    /// Browser-selected settings.
    pub settings: VideoSettings,
}

impl From<&Session> for SessionInfo {
    fn from(session: &Session) -> Self {
        Self {
            id: session.id.clone(),
            node: session.node.clone(),
            settings: session.settings.clone(),
        }
    }
}

impl From<SessionInfo> for proto::SessionInfo {
    fn from(session: SessionInfo) -> Self {
        Self {
            id: session.id,
            node: session.node,
            settings: Some(session.settings.into()),
        }
    }
}

impl TryFrom<proto::SessionInfo> for SessionInfo {
    type Error = String;

    fn try_from(session: proto::SessionInfo) -> Result<Self, Self::Error> {
        let settings = session
            .settings
            .ok_or_else(|| "session video settings are missing".to_owned())?;

        Ok(Self {
            id: session.id,
            node: session.node,
            settings: settings.try_into()?,
        })
    }
}

impl From<Session> for proto::SessionServerMessage {
    fn from(session: Session) -> Self {
        Self {
            message: Some(proto::session_server_message::Message::Opened(
                session.into(),
            )),
        }
    }
}

impl From<Signal> for proto::SessionServerMessage {
    fn from(signal: Signal) -> Self {
        Self {
            message: Some(proto::session_server_message::Message::Signal(
                signal.into(),
            )),
        }
    }
}

impl From<Session> for proto::Session {
    fn from(session: Session) -> Self {
        Self {
            id: session.id,
            node: session.node,
            settings: Some(session.settings.into()),
            ice_servers: session.ice_servers.into_iter().map(Into::into).collect(),
        }
    }
}

impl TryFrom<proto::Session> for Session {
    type Error = String;

    fn try_from(session: proto::Session) -> Result<Self, Self::Error> {
        let settings = session
            .settings
            .ok_or_else(|| "session video settings are missing".to_owned())?;

        Ok(Self {
            id: session.id,
            node: session.node,
            settings: settings.try_into()?,
            ice_servers: session.ice_servers.into_iter().map(Into::into).collect(),
        })
    }
}

/// Parameters used by a browser to open one session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionParams {
    /// Target node identifier.
    pub node: String,
    /// Requested media settings.
    pub settings: VideoSettings,
}

pub(crate) enum BrowserSessionMessage {
    Open(SessionParams),
    Signal(Signal),
}

impl From<BrowserSessionMessage> for proto::BrowserSessionMessage {
    fn from(message: BrowserSessionMessage) -> Self {
        let message = match message {
            BrowserSessionMessage::Open(params) => {
                proto::browser_session_message::Message::Open(params.into())
            }
            BrowserSessionMessage::Signal(signal) => {
                proto::browser_session_message::Message::Signal(signal.into())
            }
        };

        Self {
            message: Some(message),
        }
    }
}

impl TryFrom<proto::BrowserSessionMessage> for BrowserSessionMessage {
    type Error = String;

    fn try_from(message: proto::BrowserSessionMessage) -> Result<Self, Self::Error> {
        match message
            .message
            .ok_or_else(|| "browser session payload is missing".to_owned())?
        {
            proto::browser_session_message::Message::Open(params) => {
                Ok(Self::Open(params.try_into()?))
            }
            proto::browser_session_message::Message::Signal(signal) => {
                Ok(Self::Signal(signal.try_into()?))
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) enum HostSessionMessage {
    Open(Session),
    Signal(Signal),
}

impl From<SessionParams> for proto::SessionParams {
    fn from(params: SessionParams) -> Self {
        Self {
            node: params.node,
            settings: Some(params.settings.into()),
        }
    }
}

impl TryFrom<proto::SessionParams> for SessionParams {
    type Error = String;

    fn try_from(params: proto::SessionParams) -> Result<Self, Self::Error> {
        let settings = params
            .settings
            .ok_or_else(|| "session video settings are missing".to_owned())?;

        Ok(Self {
            node: params.node,
            settings: settings.try_into()?,
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl From<HostSessionMessage> for proto::HostSessionMessage {
    fn from(message: HostSessionMessage) -> Self {
        let message = match message {
            HostSessionMessage::Open(session) => {
                proto::host_session_message::Message::Open(session.into())
            }
            HostSessionMessage::Signal(signal) => {
                proto::host_session_message::Message::Signal(signal.into())
            }
        };

        Self {
            message: Some(message),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl TryFrom<proto::HostSessionMessage> for HostSessionMessage {
    type Error = String;

    fn try_from(message: proto::HostSessionMessage) -> Result<Self, Self::Error> {
        match message
            .message
            .ok_or_else(|| "host session payload is missing".to_owned())?
        {
            proto::host_session_message::Message::Open(session) => {
                Ok(Self::Open(session.try_into()?))
            }
            proto::host_session_message::Message::Signal(signal) => {
                Ok(Self::Signal(signal.try_into()?))
            }
        }
    }
}

pub(crate) enum SessionServerMessage {
    #[allow(dead_code)]
    Opened(Session),
    Signal(Signal),
}

impl TryFrom<proto::SessionServerMessage> for SessionServerMessage {
    type Error = String;

    fn try_from(message: proto::SessionServerMessage) -> Result<Self, Self::Error> {
        match message
            .message
            .ok_or_else(|| "session response payload is missing".to_owned())?
        {
            proto::session_server_message::Message::Opened(session) => {
                Ok(Self::Opened(session.try_into()?))
            }
            proto::session_server_message::Message::Signal(signal) => {
                Ok(Self::Signal(signal.try_into()?))
            }
        }
    }
}

/// Browser node-discovery event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum NodeEvent {
    /// Complete node snapshot.
    NodeList {
        /// Current online nodes.
        nodes: Vec<Node>,
    },
    /// A node became available.
    NodeOnline {
        /// Newly available node.
        node: Node,
    },
    /// A node changed its public capabilities.
    NodeUpdated {
        /// Updated node.
        node: Node,
    },
    /// A node left discovery.
    NodeOffline {
        /// Offline node identifier.
        node: String,
        /// Why the node left discovery.
        reason: NodeOfflineReason,
    },
    /// A node uploaded a new preview snapshot.
    SnapshotUpdated {
        /// Node identifier.
        node: String,
        /// Monotonic snapshot revision.
        revision: u64,
    },
}

impl From<NodeEvent> for proto::NodeEvent {
    fn from(event: NodeEvent) -> Self {
        let event = match event {
            NodeEvent::NodeList { nodes } => proto::node_event::Event::NodeList(proto::NodeList {
                nodes: nodes.into_iter().map(Into::into).collect(),
            }),
            NodeEvent::NodeOnline { node } => proto::node_event::Event::NodeOnline(node.into()),
            NodeEvent::NodeUpdated { node } => proto::node_event::Event::NodeUpdated(node.into()),
            NodeEvent::NodeOffline { node, reason } => {
                proto::node_event::Event::NodeOffline(proto::NodeOffline {
                    node,
                    reason: match reason {
                        NodeOfflineReason::Disconnected => "disconnected",
                        NodeOfflineReason::HeartbeatTimeout => "heartbeatTimeout",
                    }
                    .to_owned(),
                })
            }
            NodeEvent::SnapshotUpdated { node, revision } => {
                proto::node_event::Event::SnapshotUpdated(proto::SnapshotUpdated { node, revision })
            }
        };

        Self { event: Some(event) }
    }
}

impl TryFrom<proto::NodeEvent> for NodeEvent {
    type Error = String;

    fn try_from(event: proto::NodeEvent) -> Result<Self, Self::Error> {
        match event
            .event
            .ok_or_else(|| "node event payload is missing".to_owned())?
        {
            proto::node_event::Event::NodeList(list) => Ok(Self::NodeList {
                nodes: list
                    .nodes
                    .into_iter()
                    .map(Node::try_from)
                    .collect::<Result<_, _>>()?,
            }),
            proto::node_event::Event::NodeOnline(node) => Ok(Self::NodeOnline {
                node: node.try_into()?,
            }),
            proto::node_event::Event::NodeUpdated(node) => Ok(Self::NodeUpdated {
                node: node.try_into()?,
            }),
            proto::node_event::Event::NodeOffline(node) => Ok(Self::NodeOffline {
                node: node.node,
                reason: match node.reason.as_str() {
                    "heartbeatTimeout" => NodeOfflineReason::HeartbeatTimeout,
                    _ => NodeOfflineReason::Disconnected,
                },
            }),
            proto::node_event::Event::SnapshotUpdated(snapshot) => Ok(Self::SnapshotUpdated {
                node: snapshot.node,
                revision: snapshot.revision,
            }),
        }
    }
}

/// Reason a node left browser discovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NodeOfflineReason {
    /// The node connection closed.
    Disconnected,
    /// The server stopped receiving heartbeats.
    HeartbeatTimeout,
}

/// Error returned by a gateway operation or session stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayFault {
    /// Human-readable failure reason.
    pub message: String,
}

impl GatewayFault {
    /// Creates one operation failure.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for GatewayFault {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for GatewayFault {}

/// Boxed signals written into a session.
///
/// Closing this stream closes the associated session.
#[cfg(not(target_arch = "wasm32"))]
pub type SignalInput = Pin<Box<dyn Stream<Item = Signal> + Send + 'static>>;

/// Boxed signals read from a session.
#[cfg(not(target_arch = "wasm32"))]
pub type SignalOutput = Pin<Box<dyn Stream<Item = Result<Signal, GatewayFault>> + Send + 'static>>;

/// Output future returned by a node [`SessionHandler`].
#[cfg(not(target_arch = "wasm32"))]
pub type SessionFuture =
    Pin<Box<dyn std::future::Future<Output = Result<SignalOutput, GatewayFault>> + Send + 'static>>;

/// Node-side handler for one bidirectional session stream.
///
/// The handler owns the browser signal stream and returns the signals produced
/// by WebRTC. Ending either stream closes the session.
///
/// ```no_run
/// use futures_util::stream;
/// use nictus_gateway::{Session, SessionFuture, SessionHandler, SignalInput};
///
/// struct Handler;
///
/// impl SessionHandler for Handler {
///     fn on_session(&self, _session: Session, _input: SignalInput) -> SessionFuture {
///         Box::pin(async {
///             Ok(Box::pin(stream::empty()) as nictus_gateway::SignalOutput)
///         })
///     }
/// }
/// ```
#[cfg(not(target_arch = "wasm32"))]
pub trait SessionHandler: Send + Sync + 'static {
    /// Starts one session and returns its output signal stream.
    fn on_session(&self, session: Session, input: SignalInput) -> SessionFuture;
}
