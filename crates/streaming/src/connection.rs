use std::{
    ffi::{CString, NulError, c_char, c_void},
    fmt, ptr,
    sync::Arc,
};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::{
    codec::{IDecoderFactoryHandle, IEncoderFactoryHandle, VideoCodecConfig, VideoCodecId},
    cxx::{BundelPolicy, IceTransportPolicy, RtcpMuxPolicy},
    description::{
        CreateDescriptionError, CreateDescriptionKind, RTCSessionDescription, SetDescriptionError,
        SetDescriptionKind,
    },
    observer::{Observer, RTCPeerConnectionObserver},
    track::TrackOwner,
};

/// Failure from a [`RTCPeerConnection`] operation.
#[derive(Debug)]
pub enum RTCError {
    /// The native peer connection constructor returned null.
    CreateRTCFailed,
    /// WebRTC rejected the requested send-side bitrate constraints.
    SetBitrateFailed,
    /// No Rust encoder backend is available for the selected codec.
    CodecUnavailable(VideoCodecId),
    /// Data channel creation failed or returned a null channel.
    CreateDataChannelFailed(crate::channel::DataChannelError),
    /// Adding a track failed.
    AddTrackFailed(crate::track::TrackAddError),
    /// Removing a track failed.
    RemoveTrackFailed(crate::track::TrackRemoveError),
    /// The native completion callback never ran.
    CallbackDropped,
    /// A string passed to librtc contained an interior nul.
    NulError(NulError),
}

impl std::error::Error for RTCError {}

impl std::fmt::Display for RTCError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

/// One STUN or TURN server used by ICE.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RTCIceServer {
    /// STUN or TURN URLs.
    pub urls: Vec<String>,
    /// Optional TURN username.
    pub username: Option<String>,
    /// Optional TURN credential.
    pub credential: Option<String>,
}

/// Builder for [`RTCIceServer`].
///
/// Strings must not contain an interior nul. Omitted URLs, username, and
/// credential stay empty.
#[derive(Default)]
pub struct RTCIceServerBuilder(RTCIceServer);

impl RTCIceServerBuilder {
    /// Sets the TURN password.
    ///
    /// STUN servers ignore it.
    ///
    /// # Errors
    ///
    /// Returns [`NulError`] when `credential` contains an interior nul.
    pub fn set_credential(mut self, credential: String) -> Result<Self, NulError> {
        CString::new(credential.as_str())?;
        self.0.credential = Some(credential);

        Ok(self)
    }

    /// Sets the TURN username.
    ///
    /// STUN servers ignore it.
    ///
    /// # Errors
    ///
    /// Returns [`NulError`] when `username` contains an interior nul.
    pub fn set_username(mut self, username: String) -> Result<Self, NulError> {
        CString::new(username.as_str())?;
        self.0.username = Some(username);

        Ok(self)
    }

    /// Replaces the server URLs.
    ///
    /// Each entry is a STUN or TURN URL, such as `stun:stun.l.google.com:19302`
    /// or `turn:example.com:3478`. An empty list clears any URLs set earlier.
    ///
    /// # Errors
    ///
    /// Returns [`NulError`] when any URL contains an interior nul.
    pub fn set_urls(mut self, urls: Vec<String>) -> Result<Self, NulError> {
        for url in &urls {
            CString::new(url.as_str())?;
        }

        self.0.urls = urls;
        Ok(self)
    }

    /// Returns the server description.
    pub fn build(self) -> RTCIceServer {
        self.0
    }
}

/// One custom WebRTC field trial.
///
/// `name` and `value` must be non-empty and must not contain `/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RTCFieldTrial {
    /// Field trial name, for example `WebRTC-Experiment`.
    pub name: String,
    /// Field trial value or parameter group.
    pub value: String,
}

/// Playout-delay RTP field trial values in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RTCPlayoutDelayFieldTrial {
    /// Minimum requested playout delay.
    pub min_ms: u32,
    /// Maximum requested playout delay.
    pub max_ms: u32,
}

/// Structured WebRTC field trials.
///
/// This type formats its fields into WebRTC's
/// `Name/Value/Name/Value/` representation only at the native boundary.
/// Unknown or version-specific options can be supplied through
/// [`Self::custom`].
///
/// # Examples
///
/// ```
/// use nictus_streaming::connection::{
///     RTCFieldTrials,
///     RTCPlayoutDelayFieldTrial,
/// };
///
/// let trials = RTCFieldTrials {
///     force_send_playout_delay: Some(RTCPlayoutDelayFieldTrial {
///         min_ms: 0,
///         max_ms: 0,
///     }),
///     pacer_fast_retransmissions: Some(true),
///     ..RTCFieldTrials::default()
/// };
/// assert_eq!(
///     trials.to_string(),
///     "WebRTC-ForceSendPlayoutDelay/min_ms:0,max_ms:0/\
///      WebRTC-Pacer-FastRetransmissions/Enabled/"
/// );
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RTCFieldTrials {
    /// Forces the sender playout-delay RTP header extension.
    pub force_send_playout_delay: Option<RTCPlayoutDelayFieldTrial>,
    /// Congestion-window queue limit in milliseconds.
    pub congestion_window_queue_size_ms: Option<u32>,
    /// Minimum bitrate used when congestion-window pushback begins.
    pub congestion_window_min_bitrate_bps: Option<u32>,
    /// Whether congestion-window pushback is limited to frame dropping.
    pub congestion_window_drop_frame: Option<bool>,
    /// Video pacer rate relative to the bandwidth estimate.
    pub pacing_factor: Option<f64>,
    /// Enables probing while the sender is application limited.
    pub alr_probing: Option<bool>,
    /// Controls draining of old packets when the pacer queue exceeds its limit.
    pub pacer_drain_queue: Option<bool>,
    /// Sends retransmissions outside normal pacer serialization.
    pub pacer_fast_retransmissions: Option<bool>,
    /// Enables faster recovery probing after a bandwidth drop.
    pub bwe_rapid_recovery_experiment: Option<bool>,
    /// Additional version-specific trials.
    pub custom: Vec<RTCFieldTrial>,
}

impl fmt::Display for RTCFieldTrials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(delay) = self.force_send_playout_delay {
            write!(
                formatter,
                "WebRTC-ForceSendPlayoutDelay/min_ms:{},max_ms:{}/",
                delay.min_ms, delay.max_ms
            )?;
        }

        let mut congestion_window = Vec::new();
        if let Some(queue_size_ms) = self.congestion_window_queue_size_ms {
            congestion_window.push(format!("QueueSize:{queue_size_ms}"));
        }

        if let Some(min_bitrate_bps) = self.congestion_window_min_bitrate_bps {
            congestion_window.push(format!("MinBitrate:{min_bitrate_bps}"));
        }

        if let Some(drop_frame) = self.congestion_window_drop_frame {
            congestion_window.push(format!("DropFrame:{drop_frame}"));
        }

        if !congestion_window.is_empty() {
            write!(
                formatter,
                "WebRTC-CongestionWindow/{}/",
                congestion_window.join(",")
            )?;
        }

        let mut video_rate_control = Vec::new();
        if let Some(pacing_factor) = self.pacing_factor {
            video_rate_control.push(format!("pacing_factor:{pacing_factor}"));
        }

        if let Some(alr_probing) = self.alr_probing {
            video_rate_control.push(format!("alr_probing:{alr_probing}"));
        }

        if !video_rate_control.is_empty() {
            write!(
                formatter,
                "WebRTC-VideoRateControl/{}/",
                video_rate_control.join(",")
            )?;
        }

        if let Some(value) = self.pacer_drain_queue {
            write!(
                formatter,
                "WebRTC-Pacer-DrainQueue/{}/",
                if value { "Enabled" } else { "Disabled" }
            )?;
        }

        if let Some(value) = self.pacer_fast_retransmissions {
            write!(
                formatter,
                "WebRTC-Pacer-FastRetransmissions/{}/",
                if value { "Enabled" } else { "Disabled" }
            )?;
        }

        if let Some(value) = self.bwe_rapid_recovery_experiment {
            write!(
                formatter,
                "WebRTC-BweRapidRecoveryExperiment/{}/",
                if value { "Enabled" } else { "Disabled" }
            )?;
        }

        for trial in &self.custom {
            write!(formatter, "{}/{}/", trial.name, trial.value)?;
        }

        Ok(())
    }
}

/// Configuration passed to [`RTCPeerConnection::new`].
///
/// [`RTCConfiguration::default`] uses librtc's bundle, ICE, and RTCP policies
/// and does not configure STUN or TURN. Without ice servers, ICE can only
/// connect peers that already share a network path. Use
/// [`RTCConfigurationBuilder`] to replace those defaults.
///
/// # Example
///
/// ```no_run
/// use rtc::{RTCConfigurationBuilder, RTCIceServerBuilder};
///
/// let stun = RTCIceServerBuilder::default()
///     .set_urls(vec!["stun:stun.l.google.com:19302".into()])
///     .expect("url")
///     .build();
/// let config = RTCConfigurationBuilder::default()
///     .set_ice_servers(vec![stun])
///     .build();
/// # let _ = config;
/// ```
#[derive(Clone)]
pub struct RTCConfiguration {
    bundle_policy: BundelPolicy,
    ice_transport_policy: IceTransportPolicy,
    peer_identity: Option<CString>,
    rtcp_mux_policy: RtcpMuxPolicy,
    ice_servers: Vec<RTCIceServer>,
    ice_candidate_pool_size: u8,
    pacer_burst_interval_ms: Option<u32>,
    field_trials: Option<RTCFieldTrials>,
}

impl Default for RTCConfiguration {
    fn default() -> Self {
        Self {
            bundle_policy: BundelPolicy::BundelPolicyDefault,
            ice_transport_policy: IceTransportPolicy::IceTransportPolicyDefault,
            peer_identity: None,
            rtcp_mux_policy: RtcpMuxPolicy::RtcpMuxPolicyDefault,
            ice_servers: Vec::new(),
            ice_candidate_pool_size: 0,
            pacer_burst_interval_ms: None,
            field_trials: None,
        }
    }
}

/// Builder for [`RTCConfiguration`].
///
/// Each setter replaces the previous value. [`Self::build`] consumes the
/// builder.
#[derive(Default)]
pub struct RTCConfigurationBuilder(RTCConfiguration);

impl RTCConfigurationBuilder {
    /// Sets how media is grouped onto DTLS transports.
    ///
    /// See [`BundelPolicy`]. A BUNDLE-aware remote peer still finishes on one
    /// transport.
    pub fn set_bundle_policy(mut self, bundle_policy: BundelPolicy) -> Self {
        self.0.bundle_policy = bundle_policy;
        self
    }

    /// Sets which ICE candidates may be used.
    ///
    /// See [`IceTransportPolicy`].
    pub fn set_ice_transport_policy(mut self, ice_transport_policy: IceTransportPolicy) -> Self {
        self.0.ice_transport_policy = ice_transport_policy;
        self
    }

    /// Stores a target peer identity.
    ///
    /// librtc currently accepts the value and does not enforce it. The
    /// connection is not rejected when the remote peer presents a different
    /// identity.
    ///
    /// # Errors
    ///
    /// Returns [`NulError`] when `peer_identity` contains an interior nul.
    pub fn set_peer_identity(mut self, peer_identity: String) -> Result<Self, NulError> {
        self.0.peer_identity = Some(CString::new(peer_identity)?);
        Ok(self)
    }

    /// Sets whether RTCP is multiplexed onto RTP candidates.
    ///
    /// See [`RtcpMuxPolicy`].
    pub fn set_rtcp_mux_policy(mut self, rtcp_mux_policy: RtcpMuxPolicy) -> Self {
        self.0.rtcp_mux_policy = rtcp_mux_policy;
        self
    }

    /// Replaces the STUN and TURN servers.
    ///
    /// An empty list removes every server. Without a server, ICE can only
    /// connect peers that already share a network path.
    pub fn set_ice_servers(mut self, ice_servers: Vec<RTCIceServer>) -> Self {
        self.0.ice_servers = ice_servers;
        self
    }

    /// Sets how many ICE candidates are gathered before
    /// [`RTCPeerConnection::set_local_description`].
    ///
    /// `0`, the default, gathers candidates only after the local description
    /// is set. A larger pool can make the first connection faster.
    pub fn set_ice_candidate_pool_size(mut self, ice_candidate_pool_size: u8) -> Self {
        self.0.ice_candidate_pool_size = ice_candidate_pool_size;
        self
    }

    /// Sets the pacer burst interval in milliseconds.
    ///
    /// `None` keeps WebRTC's default, and `Some(0)` is treated the same way.
    /// Lower positive values reduce packet microbursts while increasing
    /// scheduling granularity.
    pub fn set_pacer_burst_interval_ms(mut self, pacer_burst_interval_ms: Option<u32>) -> Self {
        self.0.pacer_burst_interval_ms = pacer_burst_interval_ms;
        self
    }

    /// Sets WebRTC field trials used by the peer-connection factory.
    ///
    /// The value is formatted only when the native peer connection is created.
    pub fn set_field_trials(mut self, field_trials: RTCFieldTrials) -> Self {
        self.0.field_trials = Some(field_trials);
        self
    }

    /// Returns the configuration.
    pub fn build(self) -> RTCConfiguration {
        self.0
    }
}

/// Send-side bandwidth constraints.
///
/// Unset fields keep WebRTC's current constraint. The start rate is also used
/// as the initial encoder rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RTCBitrateSettings {
    /// Minimum transport bitrate in bits per second.
    pub min_bitrate_bps: Option<u32>,
    /// Initial estimator and encoder bitrate in bits per second.
    pub start_bitrate_bps: Option<u32>,
    /// Maximum transport bitrate in bits per second.
    pub max_bitrate_bps: Option<u32>,
}

fn optional_cstring_as_ptr(cstring: Option<&CString>) -> *const c_char {
    cstring.map_or(ptr::null(), |value| value.as_ptr().cast())
}

/// A WebRTC connection to one remote peer.
///
/// The connection is [`Send`] and [`Sync`]. Observer callbacks arrive on
/// WebRTC threads and must not block or call back into this connection.
/// Dropping the connection closes it and releases the native handle.
pub struct RTCPeerConnection {
    raw: *const c_void,
    _observer: Observer,
    tracks: Mutex<Vec<Arc<dyn TrackOwner>>>,
}

unsafe impl Send for RTCPeerConnection {}
unsafe impl Sync for RTCPeerConnection {}

impl RTCPeerConnection {
    /// Returns the native peer-connection handle.
    ///
    /// The pointer stays valid until this value is dropped. The caller must
    /// not free it or use it after that.
    pub fn as_ptr(&self) -> *const c_void {
        self.raw
    }

    /// Updates WebRTC's send-side bandwidth constraints.
    ///
    /// The start rate is both an initial bandwidth-estimator prior and the
    /// initial encoder rate. Returns `false` when the connection is closed or
    /// WebRTC rejects the constraints.
    pub fn set_bitrate(&self, settings: RTCBitrateSettings) -> bool {
        let values = [
            settings.min_bitrate_bps,
            settings.start_bitrate_bps,
            settings.max_bitrate_bps,
        ];
        if values
            .into_iter()
            .flatten()
            .any(|value| i32::try_from(value).is_err())
        {
            return false;
        }

        let convert = |value: Option<u32>| value.map(|value| value as i32).unwrap_or(-1);

        unsafe {
            crate::cxx::rtc_set_peer_connection_bitrate(
                self.as_ptr().cast_mut(),
                crate::cxx::RTCBitrateSettings {
                    min_bitrate_bps: convert(settings.min_bitrate_bps),
                    start_bitrate_bps: convert(settings.start_bitrate_bps),
                    max_bitrate_bps: convert(settings.max_bitrate_bps),
                },
            )
        }
    }

    pub(crate) fn tracks(&self) -> &Mutex<Vec<Arc<dyn TrackOwner>>> {
        &self.tracks
    }

    pub(crate) fn take_tracks(&mut self) -> Vec<Arc<dyn TrackOwner>> {
        std::mem::take(&mut *self.tracks.get_mut())
    }

    /// Creates a peer connection.
    ///
    /// `observer` is called from WebRTC threads and must not block or call
    /// back into the connection. `codecs` selects the encoder and decoder
    /// independently; leave either side `None` when that video direction is
    /// unused. Use [`codec::VideoCodecCatalog::available`] to discover which Rust
    /// codecs this build can use. This call initializes librtc's SSL state when
    /// [`crate::initialize`] has not run. It does not install the log hook and
    /// does not check [`crate::ABI_VERSION`].
    ///
    /// # Errors
    ///
    /// Returns [`RTCError::CodecUnavailable`] when an encoder codec is selected
    /// without a usable Rust backend. Returns [`RTCError::CreateRTCFailed`]
    /// when librtc cannot allocate or initialize the connection.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use rtc::{
    ///     RTCConfiguration,
    ///     RTCError,
    ///     RTCPeerConnection,
    ///     codec::{VideoCodecConfig, VideoCodecId},
    ///     observer::RTCPeerConnectionObserver,
    /// };
    ///
    /// struct App;
    ///
    /// impl RTCPeerConnectionObserver for App {}
    ///
    /// fn main() -> Result<(), RTCError> {
    ///     let codecs = VideoCodecConfig::symmetric(VideoCodecId::AV1);
    ///     let pc = RTCPeerConnection::new(&RTCConfiguration::default(), codecs, App)?;
    ///     let _ = pc;
    ///     Ok(())
    /// }
    /// ```
    pub fn new<T>(
        config: &RTCConfiguration,
        codecs: VideoCodecConfig,
        observer: T,
    ) -> Result<Self, RTCError>
    where
        T: RTCPeerConnectionObserver + 'static,
    {
        let ice_servers = config
            .ice_servers
            .iter()
            .map(|server| {
                let urls = server
                    .urls
                    .iter()
                    .map(|url| CString::new(url.as_str()))
                    .collect::<Result<Vec<_>, _>>()?;
                let username = server.username.as_deref().map(CString::new).transpose()?;
                let credential = server.credential.as_deref().map(CString::new).transpose()?;

                Ok::<_, NulError>((urls, username, credential))
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(RTCError::NulError)?;

        let url_ptrs = ice_servers
            .iter()
            .map(|(urls, _, _)| {
                urls.iter()
                    .map(|url| url.as_ptr().cast())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();

        let raw_ice_servers = ice_servers
            .iter()
            .zip(&url_ptrs)
            .map(
                |((urls, username, credential), urls_ptr)| crate::cxx::RTCIceServer {
                    credential: optional_cstring_as_ptr(credential.as_ref()),
                    username: optional_cstring_as_ptr(username.as_ref()),
                    urls: urls_ptr.as_ptr(),
                    urls_size: urls.len() as i32,
                },
            )
            .collect::<Vec<_>>();
        let field_trials = config
            .field_trials
            .as_ref()
            .map(ToString::to_string)
            .map(CString::new)
            .transpose()
            .map_err(RTCError::NulError)?;

        let config = crate::cxx::RTCPeerConnectionConfigure {
            bundle_policy: config.bundle_policy,
            ice_transport_policy: config.ice_transport_policy,
            rtcp_mux_policy: config.rtcp_mux_policy,
            ice_servers: raw_ice_servers.as_ptr(),
            ice_servers_size: raw_ice_servers.len() as i32,
            ice_candidate_pool_size: config.ice_candidate_pool_size as i32,
            peer_identity: optional_cstring_as_ptr(config.peer_identity.as_ref()),
            pacer_burst_interval_ms: config
                .pacer_burst_interval_ms
                .filter(|interval| *interval > 0)
                .unwrap_or(0),
            field_trials: optional_cstring_as_ptr(field_trials.as_ref()),
        };

        let codecs = crate::cxx::RTCVideoCodecImplementation {
            size: std::mem::size_of::<crate::cxx::RTCVideoCodecImplementation>(),
            encoder: codecs
                .encoder
                .map(|codec| {
                    IEncoderFactoryHandle::create(codec, codecs.encoder_implementation)
                        .ok_or(RTCError::CodecUnavailable(codec))
                })
                .transpose()?
                .unwrap_or(ptr::null_mut()),
            decoder: codecs
                .decoder
                .map(IDecoderFactoryHandle::create)
                .unwrap_or(ptr::null_mut()),
        };

        let observer = Observer::new(observer);
        let raw = unsafe {
            crate::cxx::rtc_create_peer_connection_with_codecs(
                ptr::from_ref(&config),
                ptr::from_ref(&codecs),
                observer.as_ptr(),
            )
            .cast_const()
        };

        drop(url_ptrs);
        drop(raw_ice_servers);
        drop(ice_servers);

        if raw.is_null() {
            Err(RTCError::CreateRTCFailed)
        } else {
            Ok(Self {
                _observer: observer,
                tracks: Mutex::new(Vec::with_capacity(10)),
                raw,
            })
        }
    }

    /// Creates an SDP offer for the tracks and data channels already added.
    ///
    /// Send the description to the remote peer, then apply that same value
    /// locally with [`set_local_description`](Self::set_local_description).
    /// The description is moved into that call.
    ///
    /// # Errors
    ///
    /// Returns [`CreateDescriptionError`] when librtc rejects the offer or the
    /// completion callback does not run.
    pub async fn create_offer(&self) -> Result<RTCSessionDescription, CreateDescriptionError> {
        self.create_description(CreateDescriptionKind::Offer).await
    }

    /// Creates an SDP answer to a remote offer already applied with
    /// [`set_remote_description`](Self::set_remote_description).
    ///
    /// Apply the returned description with
    /// [`set_local_description`](Self::set_local_description), which takes
    /// ownership of it.
    ///
    /// # Errors
    ///
    /// Returns [`CreateDescriptionError`] when librtc rejects the answer or the
    /// completion callback does not run.
    pub async fn create_answer(&self) -> Result<RTCSessionDescription, CreateDescriptionError> {
        self.create_description(CreateDescriptionKind::Answer).await
    }

    /// Applies `desc` as the local session description.
    ///
    /// `desc` is consumed. Clone it first when the signaling channel still
    /// needs the SDP text.
    ///
    /// # Errors
    ///
    /// Returns [`SetDescriptionError`] when the SDP contains an interior nul,
    /// librtc rejects the description, or the completion callback does not run.
    pub async fn set_local_description(
        &self,
        desc: RTCSessionDescription,
    ) -> Result<(), SetDescriptionError> {
        self.set_description(SetDescriptionKind::Local, desc).await
    }

    /// Applies `desc` as the remote peer's offer or answer.
    ///
    /// `desc` is consumed.
    ///
    /// # Errors
    ///
    /// Returns [`SetDescriptionError`] when the SDP contains an interior nul,
    /// librtc rejects the description, or the completion callback does not run.
    pub async fn set_remote_description(
        &self,
        desc: RTCSessionDescription,
    ) -> Result<(), SetDescriptionError> {
        self.set_description(SetDescriptionKind::Remote, desc).await
    }
}

impl Drop for RTCPeerConnection {
    fn drop(&mut self) {
        self.clear_tracks();

        unsafe { crate::cxx::rtc_close_peer_connection(self.raw.cast_mut()) };
    }
}
