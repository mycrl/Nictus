//! Native implementation of the Nictus streaming crate for [librtc](https://github.com/mycrl/librtc), a C ABI
//! over WebRTC M154.
//!
//! Signaling methods return [`Future`]s and do not require
//! a particular async runtime. Native completion callbacks only wake the
//! waiting task.
//!
//! # Native library
//!
//! The crate links the `rtc` shared library. That library's directory must be
//! on the dynamic loader path when a binary runs.
//!
//! [`initialize`] checks [`ABI_VERSION`] and installs the process-wide log
//! hook. Creating a [`RTCPeerConnection`] initializes librtc's
//! SSL state on its own, so [`initialize`] is required only for that ABI check
//! and for routing logs through the [`tracing`] crate. [`shutdown`] must run
//! only after every peer connection, track, data channel, and frame has been
//! dropped. Creating another librtc object after [`shutdown`] is not supported.
//!
//! # Logging
//!
//! [`initialize`] emits WebRTC messages on the `rtc` log target. Verbose
//! lines are [`tracing::Level::Debug`]; info, warning, and error keep those
//! levels. The installed logger decides which of them are printed. Without the
//! hook, WebRTC writes its logs to stderr. [`shutdown`] removes the hook.
//!
//! # Example
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use rtc::{
//!     RTCConfiguration,
//!     RTCPeerConnection,
//!     codec::{VideoCodecConfig, VideoCodecId},
//!     observer::RTCPeerConnectionObserver,
//!     track::{MediaStreamTrack, VideoTrack},
//! };
//!
//! struct App;
//!
//! impl RTCPeerConnectionObserver for App {}
//!
//! async fn offer(pc: &RTCPeerConnection) -> Result<(), Box<dyn std::error::Error>> {
//!     let track = Arc::new(MediaStreamTrack::<VideoTrack>::new("camera")?);
//!     pc.add_track(track, "local").await?;
//!
//!     let offer = pc.create_offer().await?;
//!     pc.set_local_description(offer).await?;
//!     // Send the offer to the remote peer. After its answer arrives:
//!     // pc.set_remote_description(answer).await?;
//!     Ok(())
//! }
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let pc = RTCPeerConnection::new(
//!     &RTCConfiguration::default(),
//!     VideoCodecConfig::symmetric(VideoCodecId::Av1),
//!     App,
//! )?;
//! let _pending = offer(&pc);
//! # Ok(())
//! # }
//! ```

pub mod channel;
pub mod codec;
pub mod connection;
pub mod description;
pub mod frame;
pub mod logger;
pub mod media;
pub mod observer;
pub mod track;

/// Types and functions generated from `cxx/include/rtc.h`.
///
/// Documentation on these items is the comment text from that header.
///
///
pub mod cxx {
    #![allow(
        dead_code,
        missing_docs,
        unused_imports,
        non_snake_case,
        non_camel_case_types,
        non_upper_case_globals,
        rustdoc::broken_intra_doc_links,
        rustdoc::invalid_html_tags,
        rustdoc::private_intra_doc_links
    )]

    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}

use serde::{Deserialize, Serialize};

use crate::codec::VideoCodecId;

/// ABI version this crate was built against.
///
/// [`initialize`] compares it with `rtc_get_abi_version`. A mismatch means the
/// loaded `rtc` library cannot be used with this crate.
pub const ABI_VERSION: u32 = 14;

/// One supported output resolution.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct VideoResolution {
    /// Output width in pixels.
    pub width: u32,
    /// Output height in pixels.
    pub height: u32,
}

/// Video settings selected by the browser for one session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoSettings {
    /// Codec used to encode and decode the session.
    pub codec: VideoCodecId,
    /// Output resolution.
    pub resolution: VideoResolution,
    /// Maximum output frame rate.
    pub fps: u32,
    /// Maximum target bitrate in kilobits per second.
    pub bitrate_kbps: u32,
}

/// Video choices advertised by a node.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoCapabilities {
    /// Codecs with an available encoder.
    pub codecs: Vec<VideoCodecId>,
    /// Supported output resolutions.
    pub resolutions: Vec<VideoResolution>,
}

/// Failure while initializing process-wide librtc state.
#[derive(Debug)]
pub enum InitializeError {
    /// The loaded `rtc` library reported a different ABI than [`ABI_VERSION`].
    ///
    /// The log hook is not installed.
    AbiMismatch {
        /// ABI version this crate was built against.
        expected: u32,
        /// ABI version reported by the loaded library.
        actual: u32,
    },
    /// `rtc_initialize` failed after the log hook was installed.
    InitializeFailed,
}

/// Initializes process-wide librtc state and routes WebRTC logs through
/// [`tracing`].
///
/// The loaded library must report [`ABI_VERSION`]. On success, WebRTC logs are
/// emitted on the `rtc` target: verbose lines as [`tracing::Level::Debug`], and
/// info, warning, and error at those same levels.
///
/// Creating a peer connection also initializes librtc's SSL state. Call this
/// function first when the application needs the ABI check or the log hook.
/// The hook is not installed again when a peer connection is created.
///
/// # Errors
///
/// Returns [`InitializeError::AbiMismatch`] when the loaded library's ABI
/// differs from [`ABI_VERSION`]. The log hook is left unset in that case.
///
/// Returns [`InitializeError::InitializeFailed`] when `rtc_initialize` fails.
/// The log hook is already installed then.
///
/// # Example
///
/// ```no_run
/// fn main() -> Result<(), rtc::InitializeError> {
///     rtc::initialize()?;
///     Ok(())
/// }
/// ```
pub fn initialize() -> Result<(), InitializeError> {
    let abi_version = unsafe { cxx::rtc_get_abi_version() };
    if abi_version != crate::ABI_VERSION {
        return Err(InitializeError::AbiMismatch {
            expected: crate::ABI_VERSION,
            actual: abi_version,
        });
    }

    crate::logger::set_log_handler();

    unsafe {
        if !cxx::rtc_initialize() {
            return Err(InitializeError::InitializeFailed);
        }
    }

    Ok(())
}

/// Releases process-wide librtc state and removes the WebRTC log hook.
///
/// Drop every peer connection, track, data channel, and frame first. Creating
/// another librtc object after this returns is not supported. WebRTC writes
/// later logs to stderr again.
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
///     let pc = RTCPeerConnection::new(
///         &RTCConfiguration::default(),
///         VideoCodecConfig::symmetric(VideoCodecId::Av1),
///         App,
///     )?;
///     drop(pc);
///     rtc::shutdown();
///     Ok(())
/// }
/// ```
pub fn shutdown() {
    unsafe {
        cxx::rtc_shutdown();
    }

    crate::logger::remove_log_handler();
}
