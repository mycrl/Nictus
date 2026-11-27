use std::sync::Arc;

use anyhow::{Result, anyhow};
use futures_util::StreamExt;
use protorpc::{request::Request, response::Response, result::RpcError};
use tokio_stream::wrappers::ReceiverStream;
use tokio_yamux::{Config, Session as YamuxSession};

use crate::{
    HostSessionMessage, Router, SessionHandler, SignalInput, VideoCapabilities, YamuxTransport,
    proto,
    websocket::{self, WebSocketIo},
};

/// Connected native node.
#[derive(Clone)]
pub struct NodeClient {
    inner: Arc<NodeInner>,
}

struct NodeInner {
    control: proto::client::NodeControlClient<YamuxTransport>,
    node_id: String,
    driver: tokio::task::JoinHandle<()>,
}

impl Drop for NodeInner {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

impl NodeClient {
    /// Connects, registers, and starts accepting server-opened sessions.
    pub async fn connect<H>(
        address: &str,
        name: String,
        capabilities: VideoCapabilities,
        handler: H,
    ) -> Result<Self>
    where
        H: SessionHandler,
    {
        let io = websocket::connect(address).await?;
        let connection = YamuxSession::new_client(io, Config::default());
        let control = connection.control();
        let control_transport = YamuxTransport::new(control.clone());
        let driver = tokio::spawn(drive_connection(connection, Arc::new(handler)));

        let client = proto::client::NodeControlClient::with_transport(control_transport);
        let response = match client
            .register(Request::new(proto::RegisterRequest {
                name,
                capabilities: Some(capabilities.into()),
            }))
            .await
        {
            Ok(response) => response.into_inner(),
            Err(error) => {
                driver.abort();

                return Err(anyhow!("{error:?}"));
            }
        };

        Ok(Self {
            inner: Arc::new(NodeInner {
                control: client,
                node_id: response.node_id,
                driver,
            }),
        })
    }

    /// Returns the server-assigned node identifier.
    pub fn node_id(&self) -> &str {
        &self.inner.node_id
    }

    /// Sends one heartbeat.
    pub async fn heartbeat(&self) -> Result<()> {
        self.inner
            .control
            .heartbeat(Request::new(proto::NodeRequest {
                node: self.inner.node_id.clone(),
            }))
            .await
            .map_err(|error| anyhow!("{error:?}"))?;

        Ok(())
    }
}

async fn drive_connection<H>(mut connection: YamuxSession<WebSocketIo>, handler: Arc<H>)
where
    H: SessionHandler,
{
    let Router {
        routes,
        mut service,
    } = Router::start::<proto::server::HostSessionServer<_>>(HostSessionService { handler }).await;

    loop {
        tokio::select! {
            _ = &mut service => break,
            stream = connection.next() => {
                let Some(stream) = stream else {
                    break;
                };
                let Ok(stream) = stream else {
                    break;
                };

                routes.add_stream(stream.into()).await;
            }
        }
    }
}

struct HostSessionService {
    handler: Arc<dyn SessionHandler>,
}

#[cfg_attr(target_family = "wasm", protorpc::async_trait(?Send))]
#[cfg_attr(not(target_family = "wasm"), protorpc::async_trait)]
impl proto::server::HostSessionServerHandler for HostSessionService {
    type OpenStream = protorpc::Stream<Result<proto::SessionServerMessage, RpcError>>;

    async fn open(
        &self,
        request: Request<protorpc::Stream<Result<proto::HostSessionMessage, RpcError>>>,
    ) -> Result<Response<Self::OpenStream>, RpcError> {
        let mut input = request.payload;

        let first = input.next().await.ok_or_else(RpcError::invalid_stream)?;
        let first =
            HostSessionMessage::try_from(first?).map_err(|error| RpcError::invalid_data(&error))?;

        let HostSessionMessage::Open(session) = first else {
            return Err(RpcError::invalid_data("session does not start with Open"));
        };

        let (sender, receiver) = tokio::sync::mpsc::channel(32);
        let input_task = tokio::spawn(async move {
            while let Some(message) = input.next().await {
                let Ok(message) = message else {
                    break;
                };
                let Ok(HostSessionMessage::Signal(signal)) = HostSessionMessage::try_from(message)
                else {
                    continue;
                };
                if sender.send(signal).await.is_err() {
                    break;
                }
            }
        });

        let input: SignalInput = Box::pin(ReceiverStream::new(receiver));
        let output: crate::SignalOutput = match self.handler.on_session(session, input).await {
            Ok(output) => output,
            Err(error) => {
                input_task.abort();

                return Err(RpcError::internal(&error.to_string()));
            }
        };

        let output = output.map(|signal| {
            signal
                .map(proto::SessionServerMessage::from)
                .map_err(|error| RpcError::internal(&error.to_string()))
        });

        Ok(Response::new(protorpc::Stream::from(Box::pin(output))))
    }
}
