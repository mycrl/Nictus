//! High-level Nictus SDK.
//!
//! The default `media` feature enables Windows capture, WebRTC media sessions,
//! browser input, and the associated codec stack. Disable default features to
//! use only the shared gateway and protorpc exports.

#[cfg(feature = "media")]
pub mod session;

#[cfg(feature = "media")]
use std::sync::{
    LazyLock,
    atomic::{AtomicBool, Ordering},
};

#[cfg(feature = "media")]
pub use capture;

#[cfg(feature = "media")]
pub use codec;

#[cfg(feature = "media")]
pub use input;

#[cfg(feature = "media")]
pub use interop;

#[cfg(feature = "media")]
pub use streaming;

pub use gateway;
pub use protorpc;

#[cfg(feature = "media")]
static INITIALIZED: LazyLock<AtomicBool> = LazyLock::new(|| AtomicBool::new(false));

/// Initializes process-wide capture, WebRTC, and log handling.
///
/// Repeated calls are safe. The function returns whether initialization was
/// attempted successfully by the underlying runtime setup.
#[cfg(feature = "media")]
pub fn initialize() -> bool {
    if INITIALIZED.load(Ordering::Acquire) {
        return true;
    }

    if let Err(error) = capture::initialize_runtime() {
        tracing::error!(target: "nictus", "{error}");

        return false;
    }

    if let Err(error) = streaming::initialize() {
        tracing::error!(target: "nictus", "{error:?}");

        return false;
    }

    codec::set_log_handler();
    INITIALIZED.store(true, Ordering::Release);

    true
}

/// Releases process-wide SDK hooks.
///
/// All [`session::MediaSession`] values must be dropped before calling this function.
#[cfg(feature = "media")]
pub fn shutdown() {
    if INITIALIZED.swap(false, Ordering::AcqRel) {
        codec::remove_log_handler();
        streaming::shutdown();
    }
}

#[cfg(feature = "media")]
pub(crate) fn ensure_initialized() -> session::Result<()> {
    if INITIALIZED.load(Ordering::Acquire) {
        Ok(())
    } else {
        Err(session::MediaSessionError::NotInitialized)
    }
}

/// Convenience SDK facade.
#[cfg(feature = "media")]
pub struct Nictus;

#[cfg(feature = "media")]
impl Nictus {
    /// Creates one capture-backed media session.
    ///
    /// This forwards to [`session::create_media_session`], which owns the
    /// implementation.
    pub async fn create_media_session<H>(
        config: session::MediaSessionConfig,
        session: gateway::Session,
        signaling: H,
    ) -> session::Result<session::MediaSession>
    where
        H: session::MediaSessionSignaling + 'static,
    {
        ensure_initialized()?;
        config.validate(&session)?;

        session::create_media_session(config, session, signaling).await
    }
}
