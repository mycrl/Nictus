use std::sync::Arc;

use anyhow::{Result, anyhow};
use futures_util::StreamExt;
use protorpc::{
    request::Request, response::Response, result::RpcError, routers::Routes, transport::Transport,
};

use tokio_stream::wrappers::ReceiverStream;

use crate::{
    HostSessionMessage, NodeTransport, SessionHandler, SignalInput, VideoCapabilities, proto,
};

/// Connected native node.
#[derive(Clone)]
pub struct NodeClient {
    inner: Arc<NodeInner>,
}

struct NodeInner {
    control: proto::client::NodeControlClient<NodeTransport>,
    node_id: String,
}

impl NodeClient {
    /// Registers over an externally managed protorpc transport.
    pub async fn register<T>(
        transport: T,
        name: String,
        capabilities: VideoCapabilities,
    ) -> Result<Self>
    where
        T: Transport + 'static,
    {
        let client =
            proto::client::NodeControlClient::with_transport(NodeTransport::new(transport));
        let response = client
            .register(Request::new(proto::RegisterRequest {
                name,
                capabilities: Some(capabilities.into()),
            }))
            .await
            .map_err(|error| anyhow!("{error:?}"))?
            .into_inner();

        Ok(Self {
            inner: Arc::new(NodeInner {
                control: client,
                node_id: response.node_id,
            }),
        })
    }

    /// Returns the server-assigned node identifier.
    pub fn node_id(&self) -> &str {
        &self.inner.node_id
    }

    /// Sends one heartbeat.
    pub async fn send_heartbeat(&self) -> Result<()> {
        self.inner
            .control
            .send_heartbeat(Request::new(proto::NodeRequest {
                node: self.inner.node_id.clone(),
            }))
            .await
            .map_err(|error| anyhow!("{error:?}"))?;

        Ok(())
    }

    /// Uploads one browser preview and returns the gateway revision.
    pub async fn upload_snapshot(&self, jpeg: Vec<u8>) -> Result<u64> {
        let response = self
            .inner
            .control
            .upload_snapshot(Request::new(proto::SnapshotUpload { jpeg }))
            .await
            .map_err(|error| anyhow!("{error:?}"))?
            .into_inner();

        Ok(response.revision)
    }
}

/// Serves server-opened WebRTC sessions over an external protorpc router.
pub async fn serve_host_sessions(routes: Arc<Routes>, handler: Arc<dyn SessionHandler>) {
    routes
        .start_service::<proto::server::HostSessionServer<_>>(HostSessionService { handler })
        .await;
}

struct HostSessionService {
    handler: Arc<dyn SessionHandler>,
}

#[protorpc::async_trait]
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
