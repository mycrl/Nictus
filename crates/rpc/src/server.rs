//! Native node listener and browser WebSocket bridge.

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll},
};

use anyhow::{Context as AnyhowContext, Result};
use axum::{
    extract::WebSocketUpgrade,
    routing::{MethodRouter, get},
};
use futures_util::{Stream, StreamExt, stream::FuturesUnordered};
use protorpc::{request::Request, response::Response, result::RpcError};
use tokio::sync::{
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    oneshot,
};
use tokio_stream::wrappers::UnboundedReceiverStream;
use tokio_yamux::{Config, Session as YamuxSession};

use crate::{
    BrowserSessionMessage, HostSessionMessage, Node, NodeEvent, Router, RpcFault, Session,
    SessionParams, SessionServerMessage, VideoCapabilities, YamuxTransport, proto,
    websocket::{self, WebSocketIo},
};

static NEXT_BROWSER_ID: AtomicU64 = AtomicU64::new(1);

/// A cloneable handle for opening server-initiated RPC calls to one node.
#[derive(Clone)]
pub struct NodeTransport {
    transport: YamuxTransport,
}

/// Application backend used by the RPC transport.
///
/// Implementations work exclusively with Rust protocol types. Protocol buffer
/// messages remain private to this crate.
#[protorpc::async_trait]
pub trait Backend: Send + Sync + 'static {
    /// Registers a node and returns its identifier.
    async fn register(
        &self,
        name: String,
        capabilities: VideoCapabilities,
    ) -> Result<String, RpcFault>;

    /// Refreshes node liveness.
    async fn heartbeat(&self, node: String) -> Result<(), RpcFault>;

    /// Returns the current public node list.
    async fn nodes(&self) -> Result<Vec<Node>, RpcFault>;

    /// Attaches the transport for a newly registered node.
    async fn attach_node(&self, node: String, transport: NodeTransport) -> Result<(), RpcFault>;

    /// Removes a disconnected node.
    async fn detach_node(&self, node: &str);

    /// Registers one browser event receiver.
    async fn attach_browser(
        &self,
        id: u64,
        output: UnboundedSender<NodeEvent>,
    ) -> Result<(), RpcFault>;

    /// Removes one browser event receiver.
    async fn detach_browser(&self, id: u64);

    /// Validates a session and returns its node transport.
    async fn open_session(
        &self,
        params: SessionParams,
    ) -> Result<(Session, NodeTransport), RpcFault>;

    /// Removes one session after either stream half closes.
    async fn session_finished(&self, session: &str);

    /// Runs heartbeat timeout maintenance.
    fn maintain(&self);
}

struct WebSocketConnections {
    output: UnboundedSender<WebSocketIo>,
    input: Option<UnboundedReceiver<WebSocketIo>>,
}

impl WebSocketConnections {
    fn new() -> Self {
        let (output, input) = unbounded_channel();

        Self {
            output,
            input: Some(input),
        }
    }

    fn handler(&self) -> MethodRouter {
        let output = self.output.clone();

        get(move |upgrade: WebSocketUpgrade| {
            let output = output.clone();
            async move {
                upgrade.on_upgrade(move |socket| async move {
                    let io = websocket::accept(socket).await;
                    let _ = output.send(io);
                })
            }
        })
    }

    fn take(&mut self) -> UnboundedReceiver<WebSocketIo> {
        self.input.take().expect("RPC server may only be run once")
    }
}

/// RPC listener used by the application HTTP server.
pub struct RpcServer<S> {
    backend: Arc<S>,
    browser: WebSocketConnections,
    nodes: WebSocketConnections,
}

impl<S> RpcServer<S>
where
    S: Backend,
{
    /// Creates an RPC server around one application backend.
    pub fn new(backend: S) -> Self {
        Self::from_shared(Arc::new(backend))
    }

    /// Creates an RPC server around an application backend shared with HTTP routes.
    pub fn from_shared(backend: Arc<S>) -> Self {
        Self {
            backend,
            browser: WebSocketConnections::new(),
            nodes: WebSocketConnections::new(),
        }
    }

    /// Returns the Axum browser WebSocket route handler.
    pub fn websocket_handler(&self) -> MethodRouter {
        self.browser.handler()
    }

    /// Returns the Axum node WebSocket route handler.
    pub fn node_websocket_handler(&self) -> MethodRouter {
        self.nodes.handler()
    }

    /// Runs the node and browser WebSocket connection managers.
    pub async fn run(mut self) -> Result<()> {
        let backend = self.backend;
        let maintenance = {
            let backend = backend.clone();

            tokio::spawn(async move {
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));

                loop {
                    interval.tick().await;
                    backend.maintain();
                }
            })
        };

        let connections = ConnectionManager {
            backend,
            node_connections: self.nodes.take(),
            browser_connections: self.browser.take(),
            tasks: FuturesUnordered::new(),
        };

        connections.run().await;
        maintenance.abort();

        Ok(())
    }
}

struct ConnectionManager<S> {
    backend: Arc<S>,
    node_connections: UnboundedReceiver<WebSocketIo>,
    browser_connections: UnboundedReceiver<WebSocketIo>,
    tasks: FuturesUnordered<Pin<Box<dyn Future<Output = ()>>>>,
}

impl<S> ConnectionManager<S>
where
    S: Backend,
{
    async fn run(self) {
        let Self {
            backend,
            mut node_connections,
            mut browser_connections,
            mut tasks,
        } = self;

        loop {
            tokio::select! {
                io = node_connections.recv() => {
                    let Some(io) = io else {
                        return;
                    };

                    let backend = backend.clone();
                    tasks.push(Box::pin(async move {
                        if let Err(error) = serve_node(io, backend).await {
                            tracing::debug!(%error, "node WebSocket connection stopped");
                        }
                    }));
                }
                io = browser_connections.recv() => {
                    let Some(io) = io else {
                        return;
                    };

                    let backend = backend.clone();
                    tasks.push(Box::pin(async move {
                        if let Err(error) = serve_browser(io, backend).await {
                            tracing::debug!(%error, "browser connection stopped");
                        }
                    }));
                }
                _ = tasks.next(), if !tasks.is_empty() => {}
            }
        }
    }
}

async fn serve_node<S>(io: WebSocketIo, backend: Arc<S>) -> Result<()>
where
    S: Backend,
{
    let mut connection = YamuxSession::new_server(io, Config::default());
    let transport = NodeTransport {
        transport: YamuxTransport::new(connection.control()),
    };
    let registered = Arc::new(std::sync::Mutex::new(None::<String>));
    let Router {
        routes,
        mut service,
    } = Router::start::<proto::server::NodeControlServer<_>>(NodeControlContext {
        backend: backend.clone(),
        transport,
        registered: registered.clone(),
    })
    .await;

    loop {
        tokio::select! {
            _ = &mut service => break,
            stream = connection.next() => {
                let Some(stream) = stream else {
                    break;
                };

                routes.add_stream(stream.context("yamux stream failed")?.into()).await;
            }
        }
    }

    let node = registered
        .lock()
        .expect("registered node lock poisoned")
        .take();
    if let Some(node) = node {
        backend.detach_node(&node).await;
    }

    Ok(())
}

async fn serve_browser<S>(io: WebSocketIo, backend: Arc<S>) -> Result<()>
where
    S: Backend,
{
    let mut connection = YamuxSession::new_server(io, Config::default());
    let browser_id = NEXT_BROWSER_ID.fetch_add(1, Ordering::Relaxed);
    let Router {
        routes,
        mut service,
    } = Router::start::<proto::server::BrowserControlServer<_>>(BrowserControlContext {
        backend: backend.clone(),
        browser_id,
    })
    .await;

    loop {
        tokio::select! {
            _ = &mut service => break,
            stream = connection.next() => {
                let Some(stream) = stream else {
                    break;
                };

                routes.add_stream(stream.context("yamux stream failed")?.into()).await;
            }
        }
    }

    backend.detach_browser(browser_id).await;

    Ok(())
}

struct NodeControlContext<S> {
    backend: Arc<S>,
    transport: NodeTransport,
    registered: Arc<std::sync::Mutex<Option<String>>>,
}

#[protorpc::async_trait]
impl<S> proto::server::NodeControlServerHandler for NodeControlContext<S>
where
    S: Backend,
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
            .backend
            .register(request.payload.name, capabilities)
            .await
            .map_err(fault)?;
        self.backend
            .attach_node(node.clone(), self.transport.clone())
            .await
            .map_err(fault)?;
        *self
            .registered
            .lock()
            .expect("registered node lock poisoned") = Some(node.clone());

        Ok(Response::new(proto::RegisterResponse { node_id: node }))
    }

    async fn heartbeat(
        &self,
        request: Request<proto::NodeRequest>,
    ) -> Result<Response<proto::Empty>, RpcError> {
        self.backend
            .heartbeat(request.payload.node)
            .await
            .map_err(fault)?;

        Ok(Response::new(proto::Empty {}))
    }
}

struct BrowserControlContext<S> {
    backend: Arc<S>,
    browser_id: u64,
}

#[protorpc::async_trait]
impl<S> proto::server::BrowserControlServerHandler for BrowserControlContext<S>
where
    S: Backend,
{
    async fn nodes(
        &self,
        _request: Request<proto::Empty>,
    ) -> Result<Response<proto::NodeList>, RpcError> {
        let nodes = self.backend.nodes().await.map_err(fault)?;

        Ok(Response::new(proto::NodeList {
            nodes: nodes.into_iter().map(Into::into).collect(),
        }))
    }

    type WatchNodesStream = protorpc::Stream<Result<proto::NodeEvent, RpcError>>;

    async fn watch_nodes(
        &self,
        _request: Request<proto::Empty>,
    ) -> Result<Response<Self::WatchNodesStream>, RpcError> {
        let (events_sender, mut events_receiver) = unbounded_channel();
        self.backend
            .attach_browser(self.browser_id, events_sender)
            .await
            .map_err(fault)?;
        let nodes = self.backend.nodes().await.map_err(fault)?;
        let (output_sender, output_receiver) = unbounded_channel();
        output_sender
            .send(Ok(proto::NodeEvent::from(NodeEvent::NodeList { nodes })))
            .map_err(|_| RpcError::terminated())?;

        let (cancel_sender, mut cancel_receiver) = oneshot::channel();
        let backend = self.backend.clone();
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

            backend.detach_browser(browser_id).await;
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

        let (session, transport) = self.backend.open_session(params).await.map_err(fault)?;
        let host = proto::client::HostSessionClient::with_transport(transport.transport);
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

                return Err(RpcError::internal(&error.to_string()));
            }
        };
        let (output_sender, output_receiver) = unbounded_channel();
        output_sender
            .send(Ok(proto::SessionServerMessage::from(session.clone())))
            .map_err(|_| RpcError::terminated())?;
        let (cancel_sender, mut cancel_receiver) = oneshot::channel();
        let backend = self.backend.clone();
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
            backend.session_finished(&session_id).await;
        });

        Ok(Response::new(protorpc::Stream::from(GuardedStream {
            inner: UnboundedReceiverStream::new(output_receiver),
            _cancel: DropSignal(Some(cancel_sender)),
        })))
    }
}

fn fault(error: RpcFault) -> RpcError {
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
