mod service;
mod socket;
mod transport;

use std::{net::SocketAddr, path::PathBuf, time::Duration};

use anyhow::Result;
use axum::{Router, routing::get_service};

use clap::Parser;
use nictus::gateway::RTCIceServer;
use tokio::net::TcpListener;
use tower_http::services::{ServeDir, ServeFile};
use tracing_subscriber::EnvFilter;

use crate::service::Service;
use crate::transport::GatewayServer;

#[derive(Debug, Parser)]
#[command(
    name = "router",
    version,
    about = "Nictus HTTP, WebSocket, and gateway router"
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
    #[arg(long, default_value = "router=info")]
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

    let gateway = GatewayServer::new(Service::new(
        ice_servers,
        Duration::from_secs(args.node_timeout),
    ));

    let index_service = ServeFile::new(args.browser_dir.join("index.html"));
    let app = Router::new()
        .nest("/api", gateway.create_router())
        .route("/", get_service(index_service.clone()))
        .route("/stream/{*session}", get_service(index_service))
        .nest_service("/assets", ServeDir::new(args.browser_dir.join("assets")));

    let listener = TcpListener::bind(args.bind).await?;

    tracing::info!("Nictus HTTP server listening on http://{}", args.bind);

    tokio::select! {
        result = axum::serve(listener, app)
            .with_graceful_shutdown(shutdown_signal()) => result.map_err(Into::into),
        result = gateway.run() => result,
    }
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
