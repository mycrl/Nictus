//! Gateway transport, WebSocket connections, and HTTP preview routes.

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
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State, WebSocketUpgrade},
    http::{HeaderValue, StatusCode, header},
    response::IntoResponse,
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
    BrowserSessionMessage, GatewayFault, HostSessionMessage, Node, NodeEvent, Router, Session,
    SessionParams, SessionServerMessage, VideoCapabilities, YamuxTransport, proto,
    socket::{self, WebSocketIo},
};

static NEXT_BROWSER_ID: AtomicU64 = AtomicU64::new(1);

/// A cloneable handle for opening gateway calls to one node.
#[derive(Clone)]
pub struct NodeTransport {
    transport: YamuxTransport,
}

/// One immutable cached preview revision.
pub struct CachedSnapshot {
    /// JPEG bytes uploaded by the node.
    pub jpeg: Bytes,
    /// Monotonic revision assigned by the router.
    pub revision: u64,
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
    async fn heartbeat(&self, node: String) -> Result<(), GatewayFault>;

    /// Returns the latest cached preview for one node.
    async fn get_snapshot(&self, node: &str) -> Option<CachedSnapshot>;

    /// Stores one uploaded preview and returns its new revision.
    async fn set_snapshot(&self, node: &str, jpeg: Bytes) -> Option<u64>;

    /// Returns the current public node list.
    async fn nodes(&self) -> Result<Vec<Node>, GatewayFault>;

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
                    let io = socket::accept(socket).await;
                    let _ = output.send(io);
                })
            }
        })
    }

    fn take(&mut self) -> UnboundedReceiver<WebSocketIo> {
        self.input
            .take()
            .expect("gateway server may only be run once")
    }
}

/// Gateway used by the application HTTP router.
pub struct GatewayServer<S> {
    router: axum::Router,
    service: Arc<S>,
    client: WebSocketConnections,
    nodes: WebSocketConnections,
}

impl<S> GatewayServer<S>
where
    S: Service,
{
    /// Creates a gateway around one application service.
    pub fn new(service: S) -> Self {
        let service = Arc::new(service);

        let client = WebSocketConnections::new();
        let nodes = WebSocketConnections::new();

        let router =
            axum::Router::new()
                .route("/client/stream", client.handler())
                .route("/node/stream", nodes.handler())
                .route(
                    "/nodes/{node}/snapshot",
                    get(
                        |Path(node): Path<String>, State(service): State<Arc<S>>| async move {
                            let Some(snapshot) = service.get_snapshot(&node).await else {
                                return StatusCode::NOT_FOUND.into_response();
                            };

                            let mut response = snapshot.jpeg.into_response();

                            response.headers_mut().insert(
                                header::CONTENT_TYPE,
                                HeaderValue::from_static("image/jpeg"),
                            );

                            response.headers_mut().insert(
                                header::CACHE_CONTROL,
                                HeaderValue::from_static("no-cache"),
                            );

                            if let Ok(revision) =
                                HeaderValue::from_str(&snapshot.revision.to_string())
                            {
                                response
                                    .headers_mut()
                                    .insert("x-snapshot-revision", revision);
                            }

                            response
                        },
                    )
                    .post(
                        |Path(node): Path<String>,
                         State(service): State<Arc<S>>,
                         jpeg: Bytes| async move {
                            if jpeg.is_empty() {
                                return StatusCode::BAD_REQUEST.into_response();
                            }

                            if service.set_snapshot(&node, jpeg).await.is_some() {
                                StatusCode::NO_CONTENT.into_response()
                            } else {
                                StatusCode::NOT_FOUND.into_response()
                            }
                        },
                    )
                    .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
                    .with_state(service.clone()),
                );

        Self {
            router,
            service,
            client,
            nodes,
        }
    }

    /// Returns the gateway HTTP/WebSocket router.
    pub fn create_router(&self) -> axum::Router {
        self.router.clone()
    }

    /// Runs the node and browser WebSocket connection managers.
    pub async fn run(mut self) -> Result<()> {
        let maintenance = {
            let service = self.service.clone();

            tokio::spawn(async move {
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));

                loop {
                    interval.tick().await;
                    service.maintain();
                }
            })
        };

        let connections = ConnectionManager {
            service: self.service,
            node_connections: self.nodes.take(),
            client_connections: self.client.take(),
            tasks: FuturesUnordered::new(),
        };

        connections.run().await;
        maintenance.abort();

        Ok(())
    }
}

struct ConnectionManager<S> {
    service: Arc<S>,
    node_connections: UnboundedReceiver<WebSocketIo>,
    client_connections: UnboundedReceiver<WebSocketIo>,
    tasks: FuturesUnordered<Pin<Box<dyn Future<Output = ()>>>>,
}

impl<S> ConnectionManager<S>
where
    S: Service,
{
    async fn run(self) {
        let Self {
            service,
            mut node_connections,
            mut client_connections,
            mut tasks,
        } = self;

        loop {
            tokio::select! {
                io = node_connections.recv() => {
                    let Some(io) = io else {
                        return;
                    };

                    let service = service.clone();
                    tasks.push(Box::pin(async move {
                        if let Err(error) = serve_node(io, service).await {
                            tracing::debug!(%error, "node WebSocket connection stopped");
                        }
                    }));
                }
                io = client_connections.recv() => {
                    let Some(io) = io else {
                        return;
                    };

                    let service = service.clone();
                    tasks.push(Box::pin(async move {
                        if let Err(error) = serve_browser(io, service).await {
                            tracing::debug!(%error, "browser connection stopped");
                        }
                    }));
                }
                _ = tasks.next(), if !tasks.is_empty() => {}
            }
        }
    }
}

async fn serve_node<S>(io: WebSocketIo, service: Arc<S>) -> Result<()>
where
    S: Service,
{
    let mut connection = YamuxSession::new_server(io, Config::default());
    let transport = NodeTransport {
        transport: YamuxTransport::new(connection.control()),
    };
    let registered = Arc::new(std::sync::Mutex::new(None::<String>));
    let Router { routes, mut task } =
        Router::start::<proto::server::NodeControlServer<_>>(NodeControlContext {
            service: service.clone(),
            transport,
            registered: registered.clone(),
        })
        .await;

    loop {
        tokio::select! {
            _ = &mut task => break,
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
        service.detach_node(&node).await;
    }

    Ok(())
}

async fn serve_browser<S>(io: WebSocketIo, service: Arc<S>) -> Result<()>
where
    S: Service,
{
    let mut connection = YamuxSession::new_server(io, Config::default());
    let browser_id = NEXT_BROWSER_ID.fetch_add(1, Ordering::Relaxed);
    let Router { routes, mut task } =
        Router::start::<proto::server::BrowserControlServer<_>>(BrowserControlContext {
            service: service.clone(),
            browser_id,
        })
        .await;

    loop {
        tokio::select! {
            _ = &mut task => break,
            stream = connection.next() => {
                let Some(stream) = stream else {
                    break;
                };

                routes.add_stream(stream.context("yamux stream failed")?.into()).await;
            }
        }
    }

    service.detach_browser(browser_id).await;

    Ok(())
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

    async fn heartbeat(
        &self,
        request: Request<proto::NodeRequest>,
    ) -> Result<Response<proto::Empty>, RpcError> {
        self.service
            .heartbeat(request.payload.node)
            .await
            .map_err(fault)?;

        Ok(Response::new(proto::Empty {}))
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
    async fn nodes(
        &self,
        _request: Request<proto::Empty>,
    ) -> Result<Response<proto::NodeList>, RpcError> {
        let nodes = self.service.nodes().await.map_err(fault)?;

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
        self.service
            .attach_browser(self.browser_id, events_sender)
            .await
            .map_err(fault)?;

        let nodes = self.service.nodes().await.map_err(fault)?;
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
