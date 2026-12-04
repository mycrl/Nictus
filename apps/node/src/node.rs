use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result};
use futures_util::{StreamExt, stream::BoxStream};
use nictus::{
    Nictus,
    gateway::{
        GatewayFault, Session as SessionConfig, SessionFuture, SessionHandler, Signal, SignalInput,
        SignalOutput, VideoCapabilities, VideoCodec, VideoResolution,
        node::{NodeClient, serve_host_sessions},
    },
    protorpc::routers::Routes,
};

use tokio_yamux::{Config as YamuxConfig, Session as YamuxSession};

use crate::{config::Config, monitor, session::HostSession, transport};

/// One registered node and its heartbeat lifecycle.
pub struct Node;

impl Node {
    /// Registers and runs a node until the connection exits.
    pub async fn run(config: Arc<Config>, nictus: Arc<Nictus>) -> Result<()> {
        config.streaming.validate(nictus.graphics())?;

        loop {
            if let Err(error) = Self::register(config.clone(), nictus.clone()).await {
                tracing::warn!(%error, "server connection lost");
            }

            tokio::time::sleep(Duration::from_secs(config.server.reconnect_seconds)).await;
        }
    }

    async fn register(config: Arc<Config>, nictus: Arc<Nictus>) -> Result<()> {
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
        let io = transport::connect(&websocket_url).await?;
        let connection = YamuxSession::new_client(io, YamuxConfig::default());
        let control = connection.control();
        let routes = Arc::new(Routes::new());
        let mut connection_task = tokio::spawn(drive_connection(connection, routes.clone()));
        let mut host_service = tokio::spawn(serve_host_sessions(
            routes.clone(),
            Arc::new(HostSessions {
                config: config.clone(),
                nictus,
            }),
        ));

        let client = NodeClient::register(
            transport::YamuxTransport::new(control),
            config.server.name.clone(),
            VideoCapabilities {
                codecs: {
                    let mut codecs = Vec::with_capacity(3);
                    for codec in [VideoCodec::H264, VideoCodec::Hevc, VideoCodec::Av1] {
                        if config.streaming.codec_enabled(codec) {
                            codecs.push(codec);
                        }
                    }

                    codecs
                },
                resolutions,
                frame_rates,
            },
        )
        .await;

        let client = match client {
            Ok(client) => client,
            Err(error) => {
                connection_task.abort();
                host_service.abort();

                return Err(error);
            }
        };

        tracing::info!(
            node_id = %client.node_id(),
            server = %websocket_url,
            "host registered"
        );

        let mut heartbeat = {
            let client = client.clone();
            let interval = Duration::from_secs(config.server.heartbeat_seconds.max(1));

            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(interval).await;

                    client.send_heartbeat().await?;
                }
            })
        };

        let snapshot = config
            .snapshot
            .enabled
            .then(|| tokio::spawn(monitor::Monitor::run(client.clone(), config.clone())));

        let result = tokio::select! {
            result = &mut connection_task => result?,
            result = &mut heartbeat => result?,
            result = &mut host_service => {
                result?;

                Ok(())
            }
        };

        if let Some(snapshot) = snapshot {
            snapshot.abort();
        }

        heartbeat.abort();
        connection_task.abort();
        host_service.abort();

        result
    }
}

async fn drive_connection(
    mut connection: YamuxSession<transport::WebSocketIo>,
    routes: Arc<Routes>,
) -> Result<()> {
    while let Some(stream) = connection.next().await {
        routes
            .add_stream(stream.context("yamux stream failed")?.into())
            .await;
    }

    Ok(())
}

struct HostSessions {
    config: Arc<Config>,
    nictus: Arc<Nictus>,
}

impl SessionHandler for HostSessions {
    fn on_session(&self, session: SessionConfig, input: SignalInput) -> SessionFuture {
        let config = self.config.clone();
        let nictus = self.nictus.clone();

        Box::pin(async move {
            let (output, receiver) = futures_channel::mpsc::channel(32);

            HostSession::spawn(output, input, session, &config, nictus)
                .map_err(|error| GatewayFault::new(format!("{error:#}")))?;

            Ok(
                Box::pin(receiver.map(Ok)) as BoxStream<'static, Result<Signal, GatewayFault>>
                    as SignalOutput,
            )
        })
    }
}
