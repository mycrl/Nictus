use std::{sync::Arc, time::Duration};

use anyhow::Result;
use futures_util::{StreamExt, stream::BoxStream};
use gateway::{
    GatewayFault, Session as SessionConfig, SessionFuture, SessionHandler, SignalInput,
    SignalOutput, VideoCapabilities, VideoCodec, VideoResolution, node::NodeClient,
};

use streaming::codec::VideoCodecId;

use crate::{config::Config, monitor, session::Session};

/// One registered node and its heartbeat lifecycle.
pub struct Node;

impl Node {
    /// Registers and runs a node until the connection exits.
    pub async fn run(config: Arc<Config>) -> Result<()> {
        loop {
            if let Err(error) = Self::register(config.clone()).await {
                tracing::warn!(%error, "server connection lost");
            }

            tokio::time::sleep(Duration::from_secs(config.server.reconnect_seconds)).await;
        }
    }

    async fn register(config: Arc<Config>) -> Result<()> {
        let mut resolutions = Vec::with_capacity(config.capture.resolutions.len());
        for resolution in &config.capture.resolutions {
            let resolution = VideoResolution {
                width: resolution.width,
                height: resolution.height,
            };

            if !resolutions.contains(&resolution) {
                resolutions.push(resolution);
            }
        }

        let mut frame_rates = Vec::with_capacity(config.capture.frame_rates.len());
        for frame_rate in &config.capture.frame_rates {
            if !frame_rates.contains(frame_rate) {
                frame_rates.push(*frame_rate);
            }
        }

        let websocket_url = config.server.websocket_url()?;
        let client = NodeClient::connect(
            &websocket_url,
            config.server.name.clone(),
            VideoCapabilities {
                codecs: streaming::codec::available_video_codecs()
                    .into_iter()
                    .filter(|codec| codec.encoder_available)
                    .filter_map(|codec| match codec.id {
                        VideoCodecId::H264 => Some(VideoCodec::H264),
                        VideoCodecId::Av1 => Some(VideoCodec::Av1),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
                resolutions,
                frame_rates,
            },
            HostSessions {
                config: config.clone(),
            },
        )
        .await?;

        tracing::info!(
            node_id = %client.node_id(),
            server = %websocket_url,
            "host registered"
        );

        let heartbeat = {
            let client = client.clone();
            let interval = Duration::from_secs(config.server.heartbeat_seconds.max(1));

            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(interval).await;

                    client.heartbeat().await?;
                }
            })
        };

        let snapshot = config.snapshot.enabled.then(|| {
            tokio::spawn(monitor::Monitor::run(
                client.node_id().to_owned(),
                config.clone(),
            ))
        });

        let result = heartbeat.await;
        if let Some(snapshot) = snapshot {
            snapshot.abort();
        }

        result?
    }
}

struct HostSessions {
    config: Arc<Config>,
}

impl SessionHandler for HostSessions {
    fn on_session(&self, session: SessionConfig, input: SignalInput) -> SessionFuture {
        let config = self.config.clone();

        Box::pin(async move {
            let (output, receiver) = futures_channel::mpsc::channel(32);

            Session::spawn(output, input, session, &config)
                .map_err(|error| GatewayFault::new(format!("{error:#}")))?;

            Ok(Box::pin(receiver.map(Ok))
                as BoxStream<'static, Result<gateway::Signal, GatewayFault>>
                as SignalOutput)
        })
    }
}
