mod service;

use std::{net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};

use anyhow::Result;
use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderValue, StatusCode, header},
    response::IntoResponse,
    routing::{get, get_service},
};

use clap::Parser;
use rpc::{RTCIceServer, server::RpcServer};
use tokio::net::TcpListener;
use tower_http::services::{ServeDir, ServeFile};
use tracing_subscriber::EnvFilter;

use crate::service::Service;

#[derive(Debug, Parser)]
#[command(
    name = "server",
    version,
    about = "Nictus browser and signaling server"
)]
struct Args {
    /// HTTP listen address.
    #[arg(long, default_value = "127.0.0.1:8080")]
    bind: SocketAddr,

    /// Directory containing the built browser client.
    #[arg(long)]
    browser_dir: PathBuf,

    /// ICE servers as a JSON array shared by hosts and browsers.
    #[arg(long, default_value = "[]", value_name = "JSON")]
    ice_servers: String,

    /// Tracing filter.
    #[arg(long, default_value = "server=info")]
    log_filter: String,

    /// Seconds before an inactive node leaves discovery.
    #[arg(long, default_value_t = 35, value_parser = clap::value_parser!(u64).range(1..))]
    node_timeout: u64,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let ice_servers: Vec<RTCIceServer> =
        serde_json::from_str(&args.ice_servers).unwrap_or_else(|error| {
            eprintln!("invalid --ice-servers JSON: {error}");

            std::process::exit(2);
        });

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new(args.log_filter))
        .init();

    let service = Arc::new(Service::new(
        ice_servers,
        Duration::from_secs(args.node_timeout),
    ));

    let rpc = RpcServer::from_shared(service.clone());

    let index_service = ServeFile::new(args.browser_dir.join("index.html"));
    let app = Router::new()
        .route("/rpc/ws", rpc.websocket_handler())
        .route("/node/ws", rpc.node_websocket_handler())
        .route(
            "/api/nodes/{node}/snapshot",
            get(
                |Path(node): Path<String>, State(service): State<Arc<Service>>| async move {
                    let Some(snapshot) = service.cached_snapshot(&node) else {
                        return StatusCode::NOT_FOUND.into_response();
                    };

                    let mut response = snapshot.jpeg.into_response();

                    response
                        .headers_mut()
                        .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));

                    response
                        .headers_mut()
                        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));

                    if let Ok(revision) = HeaderValue::from_str(&snapshot.revision.to_string()) {
                        response
                            .headers_mut()
                            .insert("x-snapshot-revision", revision);
                    }

                    response
                },
            )
            .post(
                |Path(node): Path<String>, State(service): State<Arc<Service>>, jpeg: Bytes| async move {
                    if jpeg.is_empty() {
                        return StatusCode::BAD_REQUEST.into_response();
                    }

                    if service.store_snapshot(&node, jpeg).is_some() {
                        StatusCode::NO_CONTENT.into_response()
                    } else {
                        StatusCode::NOT_FOUND.into_response()
                    }
                },
            )
            .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
            .with_state(service),
        )
        .route("/", get_service(index_service.clone()))
        .route("/stream/{*session}", get_service(index_service))
        .nest_service("/assets", ServeDir::new(args.browser_dir.join("assets")));

    let listener = TcpListener::bind(args.bind).await?;

    tracing::info!("Nictus HTTP server listening on http://{}", args.bind);

    tokio::select! {
        result = axum::serve(listener, app)
            .with_graceful_shutdown(shutdown_signal()) => result.map_err(Into::into),
        result = rpc.run() => result,
    }
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
