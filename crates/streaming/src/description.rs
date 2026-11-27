//! Session descriptions and ICE candidates exchanged during signaling.
//!
//! [`RTCPeerConnection::create_offer`](crate::RTCPeerConnection::create_offer)
//! and [`RTCPeerConnection::create_answer`](crate::RTCPeerConnection::create_answer)
//! produce an [`RTCSessionDescription`]. Apply it with
//! [`set_local_description`](crate::RTCPeerConnection::set_local_description)
//! or [`set_remote_description`](crate::RTCPeerConnection::set_remote_description).
//! Forward local candidates from
//! [`RTCPeerConnectionObserver::on_ice_candidate`](crate::observer::RTCPeerConnectionObserver::on_ice_candidate)
//! and deliver remote candidates with
//! [`RTCPeerConnection::add_ice_candidate`](crate::RTCPeerConnection::add_ice_candidate).

use std::{
    error::Error,
    ffi::{CStr, CString, NulError, c_void},
    fmt,
    str::Utf8Error,
};

use futures::channel::oneshot::{Sender, channel};
use serde::{Deserialize, Serialize};

use crate::connection::RTCPeerConnection;

/// Which part of an offer/answer exchange a session description represents.
#[derive(Debug, Copy, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RTCSessionDescriptionType {
    /// Initial proposal sent from the caller to the callee.
    Offer,
    /// Provisional answer. It is not the final choice in the exchange.
    #[serde(rename = "pranswer")]
    PrAnswer,
    /// Final answer that completes negotiation.
    Answer,
    /// Empty description that rolls the connection back to the previous stable
    /// state.
    Rollback,
}

/// An SDP offer, answer, provisional answer, or rollback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RTCSessionDescription {
    /// Which part of the offer/answer exchange this description is.
    #[serde(rename = "type")]
    pub kind: RTCSessionDescriptionType,
    /// Session description in SDP text form.
    pub sdp: String,
}

/// One ICE candidate or the end-of-candidates marker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RTCIceCandidate {
    /// SDP `candidate` attribute.
    pub candidate: String,
    /// Identification tag of the media section.
    pub sdp_mid: String,
    /// Zero-based index of the media section in the SDP.
    pub sdp_mline_index: u8,
}

/// Failure while creating an offer or an answer.
#[derive(Debug)]
pub enum CreateDescriptionError {
    /// The native description was not valid UTF-8.
    Utf8Error(Utf8Error),
    /// The peer connection has already been closed.
    PeerConnectionClosed,
    /// A native resource required for description creation was unavailable.
    ResourceExhausted,
    /// WebRTC failed while creating the description.
    WebRtcFailure,
    /// WebRTC produced a description that could not be serialized.
    SerializationFailed,
    /// The native completion callback never ran.
    CallbackDropped,
}

impl From<crate::cxx::RTCCreateDescriptionError> for CreateDescriptionError {
    fn from(error: crate::cxx::RTCCreateDescriptionError) -> Self {
        match error {
            crate::cxx::RTCCreateDescriptionError::RTCCreateDescriptionErrorNone => {
                unreachable!("RTCCreateDescriptionErrorNone is not a valid CreateDescriptionError")
            }
            crate::cxx::RTCCreateDescriptionError::RTCCreateDescriptionErrorPeerConnectionClosed => {
                Self::PeerConnectionClosed
            }
            crate::cxx::RTCCreateDescriptionError::RTCCreateDescriptionErrorResourceExhausted => {
                Self::ResourceExhausted
            }
            crate::cxx::RTCCreateDescriptionError::RTCCreateDescriptionErrorWebRtcFailure => {
                Self::WebRtcFailure
            }
            crate::cxx::RTCCreateDescriptionError::RTCCreateDescriptionErrorSerializationFailed => {
                Self::SerializationFailed
            }
        }
    }
}

impl Error for CreateDescriptionError {}

impl fmt::Display for CreateDescriptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

/// Which session description
/// [`RTCPeerConnection::create_description`](crate::RTCPeerConnection::create_description)
/// asks librtc to create.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CreateDescriptionKind {
    /// An initial proposal. Prefer
    /// [`RTCPeerConnection::create_offer`](crate::RTCPeerConnection::create_offer).
    Offer,
    /// A final answer to a remote offer. Prefer
    /// [`RTCPeerConnection::create_answer`](crate::RTCPeerConnection::create_answer).
    Answer,
}

unsafe extern "C" fn create_description_callback(
    error: crate::cxx::RTCCreateDescriptionError,
    desc: *mut crate::cxx::RTCSessionDescription,
    ctx: *mut c_void,
) {
    if !ctx.is_null() {
        let mut sender = unsafe {
            Box::from_raw(
                ctx.cast::<Option<Sender<Result<RTCSessionDescription, CreateDescriptionError>>>>(),
            )
        };

        let result = if !matches!(
            error,
            crate::cxx::RTCCreateDescriptionError::RTCCreateDescriptionErrorNone
        ) {
            Err(error.into())
        } else if desc.is_null() {
            Err(CreateDescriptionError::WebRtcFailure)
        } else if unsafe { (*desc).sdp }.is_null() {
            tracing::error!(
                target: "rtc",
                "create description callback received a null SDP"
            );
            Err(CreateDescriptionError::SerializationFailed)
        } else {
            let desc = unsafe { &*desc };

            match unsafe { CStr::from_ptr(desc.sdp) }.to_str() {
                Ok(sdp) => Ok(RTCSessionDescription {
                    kind: match desc.type_ {
                        crate::cxx::RTCSessionDescriptionType::RTCSessionDescriptionTypeAnswer => {
                            RTCSessionDescriptionType::Answer
                        }
                        crate::cxx::RTCSessionDescriptionType::RTCSessionDescriptionTypeOffer => {
                            RTCSessionDescriptionType::Offer
                        }
                        crate::cxx::RTCSessionDescriptionType::RTCSessionDescriptionTypePrAnswer => {
                            RTCSessionDescriptionType::PrAnswer
                        }
                        crate::cxx::RTCSessionDescriptionType::RTCSessionDescriptionTypeRollback => {
                            RTCSessionDescriptionType::Rollback
                        }
                    },
                    sdp: sdp.to_string(),
                }),
                Err(e) => Err(CreateDescriptionError::Utf8Error(e)),
            }
        };

        if let Some(sender) = sender.take() {
            let _ = sender.send(result);
        }
    } else {
        tracing::error!(
            target: "rtc",
            "create description callback received a null context"
        );
    }
}

impl RTCPeerConnection {
    /// Creates an offer or an answer.
    ///
    /// Prefer [`create_offer`](Self::create_offer) and
    /// [`create_answer`](Self::create_answer). Both forward to this method.
    ///
    /// # Errors
    ///
    /// Returns [`CreateDescriptionError`] when the native SDP is not valid
    /// UTF-8, librtc rejects the request, or the completion callback does not
    /// run.
    pub async fn create_description(
        &self,
        kind: CreateDescriptionKind,
    ) -> Result<RTCSessionDescription, CreateDescriptionError> {
        let (sender, receiver) = channel::<Result<RTCSessionDescription, CreateDescriptionError>>();
        let ctx = Box::into_raw(Box::new(Some(sender)));

        if kind == CreateDescriptionKind::Offer {
            unsafe {
                crate::cxx::rtc_create_offer(
                    self.as_ptr().cast_mut(),
                    Some(create_description_callback),
                    ctx.cast(),
                )
            };
        } else {
            unsafe {
                crate::cxx::rtc_create_answer(
                    self.as_ptr().cast_mut(),
                    Some(create_description_callback),
                    ctx.cast(),
                )
            };
        }

        receiver
            .await
            .map_err(|_| CreateDescriptionError::CallbackDropped)?
    }
}

/// Failure while applying a local or remote session description.
#[derive(Debug)]
pub enum SetDescriptionError {
    /// The SDP contained an interior nul.
    NulError(NulError),
    /// The native error message was not valid UTF-8.
    Utf8Error(Utf8Error),
    /// The peer connection has already been closed.
    PeerConnectionClosed,
    /// A native resource required for applying the description was unavailable.
    ResourceExhausted,
    /// The native description was structurally invalid.
    InvalidDescription,
    /// WebRTC rejected the description.
    WebRtcFailure,
    /// The native completion callback never ran.
    CallbackDropped,
}

impl From<crate::cxx::RTCSetDescriptionError> for SetDescriptionError {
    fn from(error: crate::cxx::RTCSetDescriptionError) -> Self {
        match error {
            crate::cxx::RTCSetDescriptionError::RTCSetDescriptionErrorNone => {
                unreachable!("RTCSetDescriptionErrorNone is not a valid SetDescriptionError")
            }
            crate::cxx::RTCSetDescriptionError::RTCSetDescriptionErrorInvalidArgument => {
                Self::InvalidDescription
            }
            crate::cxx::RTCSetDescriptionError::RTCSetDescriptionErrorPeerConnectionClosed => {
                Self::PeerConnectionClosed
            }
            crate::cxx::RTCSetDescriptionError::RTCSetDescriptionErrorResourceExhausted => {
                Self::ResourceExhausted
            }
            crate::cxx::RTCSetDescriptionError::RTCSetDescriptionErrorWebRtcFailure => {
                Self::WebRtcFailure
            }
        }
    }
}

/// Failure while adding a remote ICE candidate.
#[derive(Debug)]
pub enum AddIceCandidateError {
    /// The candidate or SDP mid contained an interior nul.
    NulError(NulError),
    /// The native candidate was structurally invalid.
    InvalidCandidate,
    /// The peer connection has already been closed.
    PeerConnectionClosed,
    /// WebRTC rejected the candidate.
    Rejected,
    /// The native completion callback never ran.
    CallbackDropped,
}

impl Error for AddIceCandidateError {}

impl fmt::Display for AddIceCandidateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl From<crate::cxx::RTCAddIceCandidateError> for AddIceCandidateError {
    fn from(error: crate::cxx::RTCAddIceCandidateError) -> Self {
        match error {
            crate::cxx::RTCAddIceCandidateError::RTCAddIceCandidateErrorNone => {
                unreachable!("RTCAddIceCandidateErrorNone is not a valid AddIceCandidateError")
            }
            crate::cxx::RTCAddIceCandidateError::RTCAddIceCandidateErrorInvalidArgument => {
                Self::InvalidCandidate
            }
            crate::cxx::RTCAddIceCandidateError::RTCAddIceCandidateErrorPeerConnectionClosed => {
                Self::PeerConnectionClosed
            }
            crate::cxx::RTCAddIceCandidateError::RTCAddIceCandidateErrorInvalidCandidate => {
                Self::InvalidCandidate
            }
            crate::cxx::RTCAddIceCandidateError::RTCAddIceCandidateErrorRejected => Self::Rejected,
        }
    }
}

impl Error for SetDescriptionError {}

impl fmt::Display for SetDescriptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

/// Which end of the connection
/// [`RTCPeerConnection::set_description`](crate::RTCPeerConnection::set_description)
/// updates.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SetDescriptionKind {
    /// The local description. Prefer
    /// [`RTCPeerConnection::set_local_description`](crate::RTCPeerConnection::set_local_description).
    Local,
    /// The remote description. Prefer
    /// [`RTCPeerConnection::set_remote_description`](crate::RTCPeerConnection::set_remote_description).
    Remote,
}

unsafe extern "C" fn set_description_callback(
    error: crate::cxx::RTCSetDescriptionError,
    ctx: *mut c_void,
) {
    if !ctx.is_null() {
        let mut sender =
            unsafe { Box::from_raw(ctx.cast::<Option<Sender<Result<(), SetDescriptionError>>>>()) };

        let result = if !matches!(
            error,
            crate::cxx::RTCSetDescriptionError::RTCSetDescriptionErrorNone
        ) {
            Err(error.into())
        } else {
            Ok(())
        };

        if let Some(sender) = sender.take() {
            let _ = sender.send(result);
        }
    } else {
        tracing::error!(
            target: "rtc",
            "set description callback received a null context"
        );
    }
}

impl RTCPeerConnection {
    /// Applies a local or remote session description.
    ///
    /// Prefer [`set_local_description`](Self::set_local_description) and
    /// [`set_remote_description`](Self::set_remote_description). `desc` is
    /// consumed.
    ///
    /// # Errors
    ///
    /// Returns [`SetDescriptionError::NulError`] when the SDP contains an
    /// interior nul. Native failures are
    /// [`SetDescriptionError::InvalidDescription`],
    /// [`SetDescriptionError::PeerConnectionClosed`],
    /// [`SetDescriptionError::ResourceExhausted`], or
    /// [`SetDescriptionError::WebRtcFailure`].
    /// [`SetDescriptionError::CallbackDropped`] means the completion callback
    /// did not run.
    pub async fn set_description(
        &self,
        kind: SetDescriptionKind,
        desc: RTCSessionDescription,
    ) -> Result<(), SetDescriptionError> {
        let sdp = CString::new(desc.sdp).map_err(SetDescriptionError::NulError)?;
        let desc = crate::cxx::RTCSessionDescription {
            type_: match desc.kind {
                RTCSessionDescriptionType::Offer => {
                    crate::cxx::RTCSessionDescriptionType::RTCSessionDescriptionTypeOffer
                }
                RTCSessionDescriptionType::PrAnswer => {
                    crate::cxx::RTCSessionDescriptionType::RTCSessionDescriptionTypePrAnswer
                }
                RTCSessionDescriptionType::Answer => {
                    crate::cxx::RTCSessionDescriptionType::RTCSessionDescriptionTypeAnswer
                }
                RTCSessionDescriptionType::Rollback => {
                    crate::cxx::RTCSessionDescriptionType::RTCSessionDescriptionTypeRollback
                }
            },
            sdp: sdp.as_ptr().cast(),
        };

        let (sender, receiver) = channel();
        let ctx = Box::into_raw(Box::new(Some(sender)));

        if kind == SetDescriptionKind::Local {
            unsafe {
                crate::cxx::rtc_set_local_description(
                    self.as_ptr().cast_mut(),
                    std::ptr::from_ref(&desc).cast_mut(),
                    Some(set_description_callback),
                    ctx.cast(),
                )
            };
        } else {
            unsafe {
                crate::cxx::rtc_set_remote_description(
                    self.as_ptr().cast_mut(),
                    std::ptr::from_ref(&desc).cast_mut(),
                    Some(set_description_callback),
                    ctx.cast(),
                )
            };
        }

        // extend the life cycle
        drop(sdp);

        receiver
            .await
            .map_err(|_| SetDescriptionError::CallbackDropped)?
    }
}

unsafe extern "C" fn add_ice_candidate_callback(
    error: crate::cxx::RTCAddIceCandidateError,
    ctx: *mut c_void,
) {
    if !ctx.is_null() {
        let mut sender = unsafe {
            Box::from_raw(ctx.cast::<Option<Sender<Result<(), AddIceCandidateError>>>>())
        };

        let result = if !matches!(
            error,
            crate::cxx::RTCAddIceCandidateError::RTCAddIceCandidateErrorNone
        ) {
            Err(error.into())
        } else {
            Ok(())
        };

        if let Some(sender) = sender.take() {
            let _ = sender.send(result);
        }
    } else {
        tracing::error!(
            target: "rtc",
            "add ice candidate callback received a null context"
        );
    }
}

impl RTCPeerConnection {
    /// Adds a remote ICE candidate to the current remote description.
    ///
    /// An empty [`RTCIceCandidate::candidate`] tells the ICE agent that this
    /// generation of remote candidates is complete.
    ///
    /// # Errors
    ///
    /// Returns [`AddIceCandidateError::NulError`] when `candidate` or
    /// `sdp_mid` contains an interior nul. librtc reports
    /// [`AddIceCandidateError::InvalidCandidate`] for a malformed candidate,
    /// [`AddIceCandidateError::Rejected`] when the candidate cannot be applied,
    /// and [`AddIceCandidateError::PeerConnectionClosed`] when the connection
    /// is already closed. [`AddIceCandidateError::CallbackDropped`] means the
    /// completion callback did not run.
    pub async fn add_ice_candidate(
        &self,
        candidate: RTCIceCandidate,
    ) -> Result<(), AddIceCandidateError> {
        let sdp = CString::new(candidate.candidate).map_err(AddIceCandidateError::NulError)?;
        let sdp_mid = CString::new(candidate.sdp_mid).map_err(AddIceCandidateError::NulError)?;
        let candidate = crate::cxx::RTCIceCandidate {
            candidate: sdp.as_ptr().cast(),
            sdp_mid: sdp_mid.as_ptr().cast(),
            sdp_mline_index: candidate.sdp_mline_index as i32,
        };

        let (sender, receiver) = channel();
        let ctx = Box::into_raw(Box::new(sender));

        unsafe {
            crate::cxx::rtc_add_ice_candidate(
                self.as_ptr().cast_mut(),
                std::ptr::from_ref(&candidate).cast_mut(),
                Some(add_ice_candidate_callback),
                ctx.cast(),
            )
        };

        drop(sdp);
        drop(sdp_mid);

        receiver
            .await
            .map_err(|_| AddIceCandidateError::CallbackDropped)?
    }
}
