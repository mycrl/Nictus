//! High-level Nictus media streaming SDK.
//!
//! [`session::MediaSession`] owns display and audio capture, WebRTC tracks, optional
//! browser input, and the signaling state machine. Applications implement
//! [`session::MediaSessionSignaling`] and exchange gateway [signals](gateway::Signal)
//! without operating WebRTC directly.

pub mod session;

use std::sync::{
    LazyLock,
    atomic::{AtomicBool, Ordering},
};

pub use capture;
pub use codec;
pub use gateway;
pub use input;
pub use streaming;

static INITIALIZED: LazyLock<AtomicBool> = LazyLock::new(|| AtomicBool::new(false));

/// Initializes process-wide capture, WebRTC, and log handling.
///
/// Repeated calls are safe. The function returns whether initialization was
/// attempted successfully by the underlying runtime setup.
pub fn initialize() -> bool {
    if !INITIALIZED.load(Ordering::Relaxed) {
        codec::set_log_handler();
        streaming::logger::set_log_handler();

        if let Err(error) = capture::initialize_runtime() {
            tracing::error!(target: "nictus", "{error}");
        }

        INITIALIZED.store(true, Ordering::Relaxed);
    }

    true
}

/// Releases process-wide SDK hooks.
///
/// All [`session::MediaSession`] values must be dropped before calling this function.
pub fn shutdown() {
    if INITIALIZED.load(Ordering::Relaxed) {
        codec::remove_log_handler();
        streaming::logger::remove_log_handler();

        INITIALIZED.store(false, Ordering::Relaxed);
    }
}

pub(crate) fn ensure_initialized() -> session::Result<()> {
    if INITIALIZED.load(Ordering::Acquire) {
        Ok(())
    } else {
        Err(session::MediaSessionError::NotInitialized)
    }
}

/// Convenience SDK facade.
pub struct Nictus;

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
