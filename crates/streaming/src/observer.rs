//! Connection events delivered by a
//! [`RTCPeerConnection`](crate::RTCPeerConnection).
//!
//! Implement [`RTCPeerConnectionObserver`] and pass it to
//! [`RTCPeerConnection::new`](crate::RTCPeerConnection::new).
//! Every method runs on a WebRTC thread.

use std::ffi::{CStr, c_void};

use crate::{
    channel::RTCDataChannel,
    cxx::{IceConnectionState, IceGatheringState, PeerConnectionState, SignalingState},
    description::RTCIceCandidate,
    track::{AudioTrack, MediaStreamTrack, VideoTrack},
};

struct ObserverContext {
    observer: Box<dyn RTCPeerConnectionObserver>,
}

/// Events for one [`RTCPeerConnection`](crate::RTCPeerConnection).
///
/// Methods are called on WebRTC threads and must not block or call back into
/// the connection. Move work onto the application runtime. Methods that are
/// left at their default do nothing.
///
/// # Example
///
/// Local candidates have to be forwarded to the remote peer. The callback
/// itself cannot await
/// [`RTCPeerConnection::add_ice_candidate`](crate::RTCPeerConnection::add_ice_candidate).
///
/// ```no_run
/// use std::sync::mpsc::Sender;
///
/// use nictus_streaming::{description::RTCIceCandidate, observer::RTCPeerConnectionObserver};
///
/// struct App {
///     ice_tx: Sender<RTCIceCandidate>,
/// }
///
/// impl RTCPeerConnectionObserver for App {
///     fn on_ice_candidate(&self, candidate: RTCIceCandidate) {
///         let _ = self.ice_tx.send(candidate);
///     }
/// }
/// ```
#[allow(unused)]
pub trait RTCPeerConnectionObserver: Send + Sync {
    /// The offer/answer signaling state changed.
    ///
    /// This is the WebRTC `signalingstatechange` event. It fires when a local
    /// or remote description moves the negotiation. `state` is the stage now
    /// in effect: idle when nothing is outstanding, an offer or provisional
    /// answer while an exchange is open, and closed after the connection is
    /// closed. See [`SignalingState`].
    fn on_signaling_change(&self, state: SignalingState) {}

    /// The aggregate connection state changed.
    ///
    /// This is the WebRTC `connectionstatechange` event. It fires when the
    /// combined ICE and DTLS transports change. `state` says whether the
    /// connection is still idle, connecting, usable, temporarily
    /// disconnected, failed, or closed. See [`PeerConnectionState`].
    fn on_connection_change(&self, state: PeerConnectionState) {}

    /// ICE candidate gathering started or finished.
    ///
    /// This is the WebRTC `icegatheringstatechange` event. It fires when the
    /// ICE agent starts collecting local candidates and again when every
    /// transport has finished. `state` is that progress. Candidates found
    /// along the way arrive through
    /// [`on_ice_candidate`](Self::on_ice_candidate). See [`IceGatheringState`].
    fn on_ice_gathering_change(&self, state: IceGatheringState) {}

    /// A local ICE candidate is ready to send to the remote peer.
    ///
    /// This is the WebRTC `icecandidate` event. It fires after
    /// [`set_local_description`](crate::RTCPeerConnection::set_local_description)
    /// as the ICE agent finds each local candidate. Forward `candidate` over
    /// the signaling channel so the remote peer can pass it to
    /// [`add_ice_candidate`](crate::RTCPeerConnection::add_ice_candidate).
    ///
    /// An empty [`RTCIceCandidate::candidate`] is the end-of-candidates marker
    /// for this gathering generation. Forward that marker too.
    fn on_ice_candidate(&self, candidate: RTCIceCandidate) {}

    /// The local session needs another offer/answer exchange.
    ///
    /// This is the WebRTC `negotiationneeded` event. It fires for the initial
    /// setup and again when the session changes, such as when a track is added
    /// or removed or the first data channel is created. Create an offer with
    /// [`create_offer`](crate::RTCPeerConnection::create_offer),
    /// apply it locally, and send it to the remote peer.
    fn on_renegotiation_needed(&self) {}

    /// The ICE connection state changed.
    ///
    /// This is the WebRTC `iceconnectionstatechange` event. It fires each time
    /// connectivity checks move forward. `state` goes from not started,
    /// through checking, to a usable or finished check. A later loss of
    /// connectivity can recover. Failure and close are terminal. See
    /// [`IceConnectionState`].
    fn on_ice_connection_change(&self, state: IceConnectionState) {}

    /// The remote description added an audio track.
    ///
    /// This is the WebRTC `track` event. It fires when
    /// [`set_remote_description`](crate::RTCPeerConnection::set_remote_description)
    /// applies a description that adds an audio track to a receiver. Install a
    /// sink with [`MediaStreamTrack::<AudioTrack>::add_sink`] to receive PCM.
    fn on_audio_track(&self, track: MediaStreamTrack<AudioTrack>) {}

    /// The remote description added a video track.
    ///
    /// This is the WebRTC `track` event. It fires when
    /// [`set_remote_description`](crate::RTCPeerConnection::set_remote_description)
    /// applies a description that adds a video track to a receiver. Install a
    /// sink with [`MediaStreamTrack::<VideoTrack>::add_sink`] to receive video
    /// frames.
    fn on_video_track(&self, track: MediaStreamTrack<VideoTrack>) {}

    /// The remote peer created a data channel.
    ///
    /// This is the WebRTC `datachannel` event. It fires when the remote peer's
    /// [`create_data_channel`](crate::RTCPeerConnection::create_data_channel)
    /// adds a channel to this connection. `channel` is that channel. Call
    /// [`RTCDataChannel::register_sink`] to receive its messages, and
    /// [`RTCDataChannel::send`] once
    /// [`RTCDataChannel::get_state`] reports
    /// [`DataState::DataStateOpen`](crate::cxx::DataState::DataStateOpen).
    fn on_data_channel(&self, channel: RTCDataChannel) {}
}

unsafe extern "C" fn on_signaling_change_callback(
    ctx: *mut c_void,
    state: crate::cxx::SignalingState,
) {
    if !ctx.is_null() {
        unsafe { &*ctx.cast::<ObserverContext>() }
            .observer
            .on_signaling_change(state);
    } else {
        tracing::error!(
            target: "rtc",
            "signaling change callback received a null observer context"
        );
    }
}

unsafe extern "C" fn on_connection_change_callback(
    ctx: *mut c_void,
    state: crate::cxx::PeerConnectionState,
) {
    if !ctx.is_null() {
        unsafe { &*ctx.cast::<ObserverContext>() }
            .observer
            .on_connection_change(state);
    } else {
        tracing::error!(
            target: "rtc",
            "connection change callback received a null observer context"
        );
    }
}

unsafe extern "C" fn on_ice_gathering_change_callback(
    ctx: *mut c_void,
    state: crate::cxx::IceGatheringState,
) {
    if !ctx.is_null() {
        unsafe { &*ctx.cast::<ObserverContext>() }
            .observer
            .on_ice_gathering_change(state);
    } else {
        tracing::error!(
            target: "rtc",
            "ice gathering callback received a null observer context"
        );
    }
}

unsafe extern "C" fn on_ice_candidate_callback(
    ctx: *mut c_void,
    candidate: *mut crate::cxx::RTCIceCandidate,
) {
    if !ctx.is_null() && !candidate.is_null() {
        let raw = unsafe { &*candidate };

        if !raw.candidate.is_null() && !raw.sdp_mid.is_null() {
            let candidate = match unsafe { CStr::from_ptr(raw.candidate) }.to_str() {
                Ok(candidate) => candidate.to_string(),
                Err(_) => {
                    tracing::error!(target: "rtc", "ice candidate text is not valid UTF-8");

                    return;
                }
            };

            let sdp_mid = match unsafe { CStr::from_ptr(raw.sdp_mid) }.to_str() {
                Ok(sdp_mid) => sdp_mid.to_string(),
                Err(_) => {
                    tracing::error!(target: "rtc", "ice candidate sdp_mid is not valid UTF-8");

                    return;
                }
            };

            unsafe { &*ctx.cast::<ObserverContext>() }
                .observer
                .on_ice_candidate(RTCIceCandidate {
                    candidate,
                    sdp_mid,
                    sdp_mline_index: raw.sdp_mline_index as u8,
                });
        } else if raw.candidate.is_null() {
            tracing::error!(target: "rtc", "ice candidate text pointer is null");
        } else {
            tracing::error!(target: "rtc", "ice candidate sdp_mid pointer is null");
        }
    } else if ctx.is_null() {
        tracing::error!(
            target: "rtc",
            "ice candidate callback received a null observer context"
        );
    } else {
        tracing::error!(
            target: "rtc",
            "ice candidate callback received a null candidate"
        );
    }
}

unsafe extern "C" fn on_renegotiation_needed_callback(ctx: *mut c_void) {
    if !ctx.is_null() {
        unsafe { &*ctx.cast::<ObserverContext>() }
            .observer
            .on_renegotiation_needed();
    } else {
        tracing::error!(
            target: "rtc",
            "renegotiation callback received a null observer context"
        );
    }
}

unsafe extern "C" fn on_ice_connection_change_callback(
    ctx: *mut c_void,
    state: crate::cxx::IceConnectionState,
) {
    if !ctx.is_null() {
        unsafe { &*ctx.cast::<ObserverContext>() }
            .observer
            .on_ice_connection_change(state);
    } else {
        tracing::error!(
            target: "rtc",
            "ice connection callback received a null observer context"
        );
    }
}

unsafe extern "C" fn on_datachannel_callback(
    ctx: *mut c_void,
    channel: *mut crate::cxx::RTCDataChannel,
) {
    if !ctx.is_null() && !channel.is_null() {
        if let Some(channel) = RTCDataChannel::from_raw(channel) {
            unsafe { &*ctx.cast::<ObserverContext>() }
                .observer
                .on_data_channel(channel);
        }
    } else if ctx.is_null() {
        tracing::error!(
            target: "rtc",
            "data channel callback received a null observer context"
        );
    } else {
        tracing::error!(target: "rtc", "data channel callback received a null channel");
    }
}

unsafe extern "C" fn on_track_callback(ctx: *mut c_void, track: *mut crate::cxx::MediaStreamTrack) {
    if !ctx.is_null() && !track.is_null() {
        let observer = unsafe { &*ctx.cast::<ObserverContext>() }.observer.as_ref();

        match unsafe { (*track).kind } {
            crate::cxx::MediaStreamTrackKind::MediaStreamTrackKindAudio => {
                if let Some(track) = MediaStreamTrack::<AudioTrack>::from_raw(track) {
                    observer.on_audio_track(track);
                }
            }
            crate::cxx::MediaStreamTrackKind::MediaStreamTrackKindVideo => {
                if let Some(track) = MediaStreamTrack::<VideoTrack>::from_raw(track) {
                    observer.on_video_track(track);
                }
            }
        }
    } else if ctx.is_null() {
        tracing::error!(
            target: "rtc",
            "track callback received a null observer context"
        );
    } else {
        tracing::error!(target: "rtc", "track callback received a null track");
    }
}

pub(crate) struct Observer(*const crate::cxx::RTCObserver);

unsafe impl Send for Observer {}
unsafe impl Sync for Observer {}

impl Observer {
    pub fn new<T>(observer: T) -> Self
    where
        T: RTCPeerConnectionObserver + 'static,
    {
        let ctx = Box::into_raw(Box::new(ObserverContext {
            observer: Box::new(observer),
        }));

        Self(Box::into_raw(Box::new(crate::cxx::RTCObserver {
            ctx: ctx.cast(),
            on_signaling_change: Some(on_signaling_change_callback),
            on_datachannel: Some(on_datachannel_callback),
            on_ice_gathering_change: Some(on_ice_gathering_change_callback),
            on_ice_candidate: Some(on_ice_candidate_callback),
            on_renegotiation_needed: Some(on_renegotiation_needed_callback),
            on_ice_connection_change: Some(on_ice_connection_change_callback),
            on_track: Some(on_track_callback),
            on_connection_change: Some(on_connection_change_callback),
        })))
    }

    pub fn as_ptr(&self) -> *const crate::cxx::RTCObserver {
        self.0
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        let observer = unsafe { Box::from_raw(self.0.cast_mut()) };

        drop(unsafe { Box::from_raw(observer.ctx.cast::<ObserverContext>()) });
    }
}
