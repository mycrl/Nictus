use std::sync::Arc;

use anyhow::{Context, Result};
use futures_util::StreamExt;
use nictus::{
    Nictus,
    capture::{AudioCaptureOptions, list_audio_devices},
    gateway::{Session as GatewaySession, Signal, SignalInput, VideoCodec},
    hal::Graphics,
    session::{MediaSession, MediaSessionConfig, MediaSessionSignaling, MediaSessionState},
};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::{config::Config, monitor::Monitor};

/// One host-side SDK media session running on a dedicated runtime thread.
pub struct HostSession;

impl HostSession {
    /// Spawns a session driven by one browser signal stream.
    pub fn spawn(
        output: futures_channel::mpsc::Sender<Signal>,
        input: SignalInput,
        session: GatewaySession,
        config: &Config,
        nictus: Arc<Nictus>,
    ) -> Result<()> {
        let session_id = session.id.clone();
        std::thread::Builder::new()
            .name(format!("nictus-session-{session_id}"))
            .spawn({
                let config = config.clone();
                let thread_session_id = session_id.clone();

                move || {
                    let runtime = match tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    {
                        Ok(runtime) => runtime,
                        Err(error) => {
                            tracing::error!(
                                session_id = %thread_session_id,
                                %error,
                                "failed to create session runtime"
                            );

                            return;
                        }
                    };

                    runtime.block_on(async move {
                        let result = async {
                            HostSessionRuntime::new(output, session, &config, nictus)
                                .await?
                                .run(input)
                                .await
                        }
                        .await;

                        if let Err(error) = result {
                            tracing::error!(
                                session_id = %thread_session_id,
                                %error,
                                "media session failed"
                            );
                        }
                    });
                }
            })
            .context("failed to spawn session thread")?;

        Ok(())
    }

    fn media_config(
        config: &Config,
        codec: VideoCodec,
        graphics: &Arc<Graphics>,
    ) -> Result<MediaSessionConfig> {
        let monitor = Monitor::find(config.capture.monitor.as_deref())?;
        let audio = if config.audio.enabled {
            let device = match (config.audio.device.as_deref(), list_audio_devices()) {
                (Some(requested), Ok(devices))
                    if devices.iter().any(|device| device.name == requested) =>
                {
                    Some(requested.to_owned())
                }
                (Some(requested), Ok(_)) => {
                    tracing::warn!(
                        %requested,
                        "configured audio device is unavailable; using default"
                    );

                    None
                }
                (Some(requested), Err(error)) => {
                    tracing::warn!(%error, "failed to enumerate audio devices");

                    Some(requested.to_owned())
                }
                (None, Err(error)) => {
                    tracing::warn!(%error, "failed to enumerate audio devices");

                    None
                }
                (None, Ok(_)) => None,
            };

            Some(AudioCaptureOptions {
                device,
                ..Default::default()
            })
        } else {
            None
        };

        let mut media = MediaSessionConfig::new(monitor);
        media.audio = audio;
        media.ice_candidate_pool_size = config.streaming.ice_candidate_pool_size;
        media.encoder_implementation = config.streaming.encoder(codec, graphics)?;
        media.cursor = config.capture.cursor;
        media.draw_border = config.capture.draw_border;
        media.input_enabled = config.input.enabled;

        Ok(media)
    }
}

struct HostSessionRuntime {
    media: MediaSession,
    failures: UnboundedReceiver<String>,
}

impl HostSessionRuntime {
    async fn new(
        output: futures_channel::mpsc::Sender<Signal>,
        session: GatewaySession,
        config: &Config,
        nictus: Arc<Nictus>,
    ) -> Result<Self> {
        let session_id = session.id.clone();
        let (failure_tx, failures) = tokio::sync::mpsc::unbounded_channel();
        let media = nictus
            .create_media_session(
                HostSession::media_config(config, session.settings.codec, nictus.graphics())?,
                session,
                SessionSignaling {
                    outbound: output,
                    failures: failure_tx,
                    session_id,
                },
            )
            .await?;

        Ok(Self { media, failures })
    }

    async fn run(mut self, mut input: SignalInput) -> Result<()> {
        loop {
            tokio::select! {
                signal = input.next() => {
                    let Some(signal) = signal else {
                        return Ok(());
                    };

                    self.media.on_signal(signal).await?;
                }
                failure = self.failures.recv() => {
                    return failure.map_or(Ok(()), |message| Err(anyhow::anyhow!(message)));
                }
            }
        }
    }
}

struct SessionSignaling {
    outbound: futures_channel::mpsc::Sender<Signal>,
    failures: UnboundedSender<String>,
    session_id: String,
}

impl MediaSessionSignaling for SessionSignaling {
    fn on_signal(&self, signal: Signal) {
        if let Err(error) = self.outbound.clone().try_send(signal) {
            tracing::warn!(
                session_id = %self.session_id,
                error = ?error,
                "failed to queue WebRTC signal"
            );
        }
    }

    fn on_state_change(&self, state: MediaSessionState) {
        match state {
            MediaSessionState::Connected => {
                tracing::info!(session_id = %self.session_id, "media session connected");
            }
            MediaSessionState::Disconnected => {
                tracing::warn!(session_id = %self.session_id, "media session disconnected");
            }
            MediaSessionState::Failed => {
                let _ = self
                    .failures
                    .send("WebRTC peer connection failed".to_owned());
            }
            MediaSessionState::New | MediaSessionState::Connecting | MediaSessionState::Closed => {}
        }
    }

    fn on_error(&self, message: &str) {
        let _ = self.failures.send(message.to_owned());
    }
}
