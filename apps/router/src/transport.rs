//! Router-owned WebSocket and yamux transport.

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::{Context as AnyhowContext, Result};
use axum::{
    extract::WebSocketUpgrade,
    routing::{MethodRouter, get},
};

use futures_util::{StreamExt, stream::FuturesUnordered};
use nictus::{
    gateway::server::{NodeTransport, Service, serve_browser_control, serve_node_control},
    protorpc::{
        self,
        result::IoResult,
        routers::Routes,
        transport::{IOStream, Transport},
    },
};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_yamux::{Config, Control, Session as YamuxSession};

use crate::socket::{self, WebSocketIo};

static NEXT_BROWSER_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
struct YamuxTransport {
    control: Control,
}

impl YamuxTransport {
    fn new(control: Control) -> Self {
        Self { control }
    }
}

#[protorpc::async_trait]
impl Transport for YamuxTransport {
    async fn create_stream(&self, _id: u128) -> IoResult<IOStream> {
        let stream = self
            .control
            .clone()
            .open_stream()
            .await
            .map_err(|error| std::io::Error::other(error.to_string()))?;

        Ok(stream.into())
    }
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
            .expect("router transport may only be run once")
    }
}

/// Router-owned HTTP and WebSocket server.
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
    /// Creates the HTTP router around one gateway service.
    pub fn new(service: S) -> Self {
        let service = Arc::new(service);
        let client = WebSocketConnections::new();
        let nodes = WebSocketConnections::new();
        let router = axum::Router::new()
            .route("/client/stream", client.handler())
            .route("/node/stream", nodes.handler());

        Self {
            router,
            service,
            client,
            nodes,
        }
    }

    /// Returns the HTTP and WebSocket router.
    pub fn create_router(&self) -> axum::Router {
        self.router.clone()
    }

    /// Runs connection management and gateway maintenance.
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
                            tracing::debug!(%error, "browser WebSocket connection stopped");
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
    let routes = Arc::new(Routes::new());
    let transport = NodeTransport::new(YamuxTransport::new(connection.control()));
    let registered = Arc::new(Mutex::new(None::<String>));
    let mut service_task = Box::pin(serve_node_control(
        routes.clone(),
        service.clone(),
        transport,
        registered.clone(),
    ));

    loop {
        tokio::select! {
            _ = &mut service_task => break,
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
    let routes = Arc::new(Routes::new());
    let mut service_task = Box::pin(serve_browser_control(
        routes.clone(),
        service.clone(),
        browser_id,
    ));

    loop {
        tokio::select! {
            _ = &mut service_task => break,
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
