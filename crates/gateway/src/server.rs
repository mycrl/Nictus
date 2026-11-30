//! Gateway protocol services over an externally managed protorpc router.

use std::{
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};

use anyhow::Result;
use futures_util::{Stream, StreamExt};
use protorpc::{request::Request, response::Response, result::RpcError, routers::Routes};
use tokio::sync::{
    mpsc::{UnboundedSender, unbounded_channel},
    oneshot,
};

use tokio_stream::wrappers::UnboundedReceiverStream;

pub use crate::NodeTransport;

use crate::{
    BrowserSessionMessage, GatewayFault, HostSessionMessage, Node, NodeEvent, Session, SessionInfo,
    SessionParams, SessionServerMessage, Snapshot, VideoCapabilities, proto,
};

const MAX_SNAPSHOT_BYTES: usize = 1024 * 1024;

/// Serves the node control RPCs over an external protorpc router.
pub async fn serve_node_control<S>(
    routes: Arc<Routes>,
    service: Arc<S>,
    transport: NodeTransport,
    registered: Arc<Mutex<Option<String>>>,
) where
    S: Service,
{
    routes
        .start_service::<proto::server::NodeControlServer<_>>(NodeControlContext {
            service,
            transport,
            registered,
        })
        .await;
}

/// Serves the browser control RPCs over an external protorpc router.
pub async fn serve_browser_control<S>(routes: Arc<Routes>, service: Arc<S>, browser_id: u64)
where
    S: Service,
{
    routes
        .start_service::<proto::server::BrowserControlServer<_>>(BrowserControlContext {
            service,
            browser_id,
        })
        .await;
}

/// Application service used by the gateway transport.
///
/// Implementations work exclusively with Rust protocol types. Protocol buffer
/// messages remain private to this crate.
#[protorpc::async_trait]
pub trait Service: Send + Sync + 'static {
    /// Registers a node and returns its identifier.
    async fn register(
        &self,
        name: String,
        capabilities: VideoCapabilities,
    ) -> Result<String, GatewayFault>;

    /// Refreshes node liveness.
    async fn send_heartbeat(&self, node: String) -> Result<(), GatewayFault>;

    /// Returns the latest cached preview for one node.
    async fn get_snapshot(&self, node: &str) -> Option<Snapshot>;

    /// Stores one uploaded preview and returns its new revision.
    async fn set_snapshot(&self, node: &str, jpeg: Vec<u8>) -> Option<u64>;

    /// Returns the current public node list.
    async fn list_nodes(&self) -> Result<Vec<Node>, GatewayFault>;

    /// Returns the current active-session list.
    async fn list_sessions(&self) -> Result<Vec<SessionInfo>, GatewayFault>;

    /// Attaches the transport for a newly registered node.
    async fn attach_node(&self, node: String, transport: NodeTransport)
    -> Result<(), GatewayFault>;

    /// Removes a disconnected node.
    async fn detach_node(&self, node: &str);

    /// Registers one browser event receiver.
    async fn attach_browser(
        &self,
        id: u64,
        output: UnboundedSender<NodeEvent>,
    ) -> Result<(), GatewayFault>;

    /// Removes one browser event receiver.
    async fn detach_browser(&self, id: u64);

    /// Validates a session and returns its node transport.
    async fn open_session(
        &self,
        params: SessionParams,
    ) -> Result<(Session, NodeTransport), GatewayFault>;

    /// Removes one session after either stream half closes.
    async fn session_finished(&self, session: &str);

    /// Runs heartbeat timeout maintenance.
    fn maintain(&self);
}

struct NodeControlContext<S> {
    service: Arc<S>,
    transport: NodeTransport,
    registered: Arc<std::sync::Mutex<Option<String>>>,
}

#[protorpc::async_trait]
impl<S> proto::server::NodeControlServerHandler for NodeControlContext<S>
where
    S: Service,
{
    async fn register(
        &self,
        request: Request<proto::RegisterRequest>,
    ) -> Result<Response<proto::RegisterResponse>, RpcError> {
        let capabilities = request
            .payload
            .capabilities
            .ok_or_else(|| RpcError::invalid_data("node capabilities are missing"))?
            .try_into()
            .map_err(|error: String| RpcError::invalid_data(&error))?;

        let node = self
            .service
            .register(request.payload.name, capabilities)
            .await
            .map_err(fault)?;

        self.service
            .attach_node(node.clone(), self.transport.clone())
            .await
            .map_err(fault)?;

        *self
            .registered
            .lock()
            .expect("registered node lock poisoned") = Some(node.clone());

        Ok(Response::new(proto::RegisterResponse { node_id: node }))
    }

    async fn send_heartbeat(
        &self,
        request: Request<proto::NodeRequest>,
    ) -> Result<Response<proto::Empty>, RpcError> {
        self.service
            .send_heartbeat(request.payload.node)
            .await
            .map_err(fault)?;

        Ok(Response::new(proto::Empty {}))
    }

    async fn upload_snapshot(
        &self,
        request: Request<proto::SnapshotUpload>,
    ) -> Result<Response<proto::SnapshotAck>, RpcError> {
        let node = self
            .registered
            .lock()
            .expect("registered node lock poisoned")
            .clone()
            .ok_or_else(|| RpcError::invalid_data("node is not registered"))?;
        let jpeg = request.payload.jpeg;

        if jpeg.is_empty() {
            return Err(RpcError::invalid_data("snapshot image is empty"));
        }

        if jpeg.len() > MAX_SNAPSHOT_BYTES {
            return Err(RpcError::invalid_data("snapshot image exceeds 1 MiB"));
        }

        let revision = self
            .service
            .set_snapshot(&node, jpeg)
            .await
            .ok_or_else(|| RpcError::invalid_data("node is not registered"))?;

        Ok(Response::new(proto::SnapshotAck { revision }))
    }
}

struct BrowserControlContext<S> {
    service: Arc<S>,
    browser_id: u64,
}

#[protorpc::async_trait]
impl<S> proto::server::BrowserControlServerHandler for BrowserControlContext<S>
where
    S: Service,
{
    async fn list_nodes(
        &self,
        _request: Request<proto::Empty>,
    ) -> Result<Response<proto::NodeList>, RpcError> {
        let nodes = self.service.list_nodes().await.map_err(fault)?;

        Ok(Response::new(proto::NodeList {
            nodes: nodes.into_iter().map(Into::into).collect(),
        }))
    }

    async fn list_sessions(
        &self,
        _request: Request<proto::Empty>,
    ) -> Result<Response<proto::SessionList>, RpcError> {
        let sessions = self.service.list_sessions().await.map_err(fault)?;

        Ok(Response::new(proto::SessionList {
            sessions: sessions.into_iter().map(Into::into).collect(),
        }))
    }

    async fn get_snapshot(
        &self,
        request: Request<proto::NodeRequest>,
    ) -> Result<Response<proto::SnapshotResponse>, RpcError> {
        let snapshot = self.service.get_snapshot(&request.payload.node).await;

        Ok(Response::new(proto::SnapshotResponse {
            snapshot: snapshot.map(Into::into),
        }))
    }

    type WatchEventsStream = protorpc::Stream<Result<proto::NodeEvent, RpcError>>;

    async fn watch_events(
        &self,
        _request: Request<proto::Empty>,
    ) -> Result<Response<Self::WatchEventsStream>, RpcError> {
        let (events_sender, mut events_receiver) = unbounded_channel();
        self.service
            .attach_browser(self.browser_id, events_sender)
            .await
            .map_err(fault)?;

        let nodes = self.service.list_nodes().await.map_err(fault)?;
        let (output_sender, output_receiver) = unbounded_channel();
        output_sender
            .send(Ok(proto::NodeEvent::from(NodeEvent::NodeList { nodes })))
            .map_err(|_| RpcError::terminated())?;

        let (cancel_sender, mut cancel_receiver) = oneshot::channel();
        let service = self.service.clone();
        let browser_id = self.browser_id;
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut cancel_receiver => break,
                    event = events_receiver.recv() => {
                        let Some(event) = event else {
                            break;
                        };

                        if output_sender.send(Ok(event.into())).is_err() {
                            break;
                        }
                    }
                }
            }

            service.detach_browser(browser_id).await;
        });

        Ok(Response::new(protorpc::Stream::from(GuardedStream {
            inner: UnboundedReceiverStream::new(output_receiver),
            _cancel: DropSignal(Some(cancel_sender)),
        })))
    }

    type OpenSessionStream = protorpc::Stream<Result<proto::SessionServerMessage, RpcError>>;

    async fn open_session(
        &self,
        request: Request<protorpc::Stream<Result<proto::BrowserSessionMessage, RpcError>>>,
    ) -> Result<Response<Self::OpenSessionStream>, RpcError> {
        let mut browser = request.payload;

        let first = browser
            .next()
            .await
            .ok_or_else(RpcError::invalid_stream)?
            .map_err(|error| RpcError::internal(&error.to_string()))?;
        let BrowserSessionMessage::Open(params) = BrowserSessionMessage::try_from(first)
            .map_err(|error| RpcError::invalid_data(&error))?
        else {
            return Err(RpcError::invalid_data("session does not start with Open"));
        };

        let (session, transport) = self.service.open_session(params).await.map_err(fault)?;
        let host = proto::client::HostSessionClient::with_transport(transport);

        let (input_sender, input_receiver) = unbounded_channel();
        input_sender
            .send(Ok(HostSessionMessage::Open(session.clone()).into()))
            .map_err(|_| RpcError::terminated())?;

        let input_task = tokio::spawn(async move {
            while let Some(message) = browser.next().await {
                let result = message.and_then(|message| {
                    BrowserSessionMessage::try_from(message)
                        .map_err(|error| RpcError::invalid_data(&error))
                        .and_then(|message| match message {
                            BrowserSessionMessage::Signal(signal) => {
                                Ok(HostSessionMessage::Signal(signal).into())
                            }
                            BrowserSessionMessage::Open(_) => {
                                Err(RpcError::invalid_data("session was already opened"))
                            }
                        })
                });

                if input_sender.send(result).is_err() {
                    break;
                }
            }
        });

        let mut host_output = match host
            .open(Request::new(protorpc::Stream::from(
                UnboundedReceiverStream::new(input_receiver),
            )))
            .await
        {
            Ok(response) => response.payload,
            Err(error) => {
                input_task.abort();
                self.service.session_finished(&session.id).await;

                return Err(RpcError::internal(&error.to_string()));
            }
        };

        let (output_sender, output_receiver) = unbounded_channel();
        output_sender
            .send(Ok(proto::SessionServerMessage::from(session.clone())))
            .map_err(|_| RpcError::terminated())?;

        let (cancel_sender, mut cancel_receiver) = oneshot::channel();
        let service = self.service.clone();
        let session_id = session.id;
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut cancel_receiver => break,
                    message = host_output.next() => {
                        let Some(message) = message else {
                            break;
                        };

                        let message = match message {
                            Ok(message) => SessionServerMessage::try_from(message)
                                .map_err(|error| RpcError::invalid_data(&error))
                                .and_then(|message| match message {
                                    SessionServerMessage::Signal(signal) => {
                                        Ok(proto::SessionServerMessage::from(signal))
                                    }
                                    SessionServerMessage::Opened(_) => {
                                        Err(RpcError::invalid_data(
                                            "node returned an unexpected opened session",
                                        ))
                                    }
                                }),
                            Err(error) => Err(RpcError::internal(&error.to_string())),
                        };

                        if output_sender.send(message).is_err() {
                            break;
                        }
                    }
                }
            }

            input_task.abort();
            service.session_finished(&session_id).await;
        });

        Ok(Response::new(protorpc::Stream::from(GuardedStream {
            inner: UnboundedReceiverStream::new(output_receiver),
            _cancel: DropSignal(Some(cancel_sender)),
        })))
    }
}

fn fault(error: GatewayFault) -> RpcError {
    RpcError::internal(&error.to_string())
}

struct DropSignal(Option<oneshot::Sender<()>>);

impl Drop for DropSignal {
    fn drop(&mut self) {
        if let Some(sender) = self.0.take() {
            let _ = sender.send(());
        }
    }
}

struct GuardedStream<S> {
    inner: S,
    _cancel: DropSignal,
}

impl<S> Stream for GuardedStream<S>
where
    S: Stream + Unpin,
{
    type Item = S::Item;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.inner).poll_next(context)
    }
}
