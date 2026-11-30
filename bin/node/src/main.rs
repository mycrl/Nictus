mod config;
mod monitor;
mod node;
mod session;
mod transport;

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Parser;
use tracing_subscriber::{EnvFilter, Layer, layer::SubscriberExt, util::SubscriberInitExt};

use crate::{config::Config, node::Node};

/// Requests the high-performance NVIDIA GPU through the NVIDIA Optimus driver
/// convention. The driver reads this exported data symbol from the executable.
/// A low bit of `1` expresses the preference; it does not force an explicit
/// DXGI adapter selection.
#[unsafe(no_mangle)]
#[used]
pub static NvOptimusEnablement: u32 = 1;

/// Requests the high-performance AMD GPU through the AMD PowerXpress driver
/// convention. The driver reads this exported data symbol from the executable.
/// A value of `1` expresses the preference; it does not override an adapter
/// selected explicitly by the application or the user.
#[unsafe(no_mangle)]
#[used]
pub static AmdPowerXpressRequestHighPerformance: u32 = 1;

#[derive(Debug, Parser)]
#[command(name = "node", version, about = "Nictus headless streaming node")]
struct Args {
    /// Host configuration file.
    #[arg(short, long, default_value = "./node.toml")]
    config: PathBuf,

    /// Tracing filter.
    #[arg(long, default_value = "node=info")]
    log_filter: String,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();

    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(true)
                .with_writer(std::io::stderr)
                .with_filter(EnvFilter::new(&args.log_filter)),
        )
        .init();

    tracing::info!(path = %args.config.display(), "Nictus node starting");

    let config = Config::load(&args.config)?;

    capture::initialize_runtime().context("failed to initialize capture runtime")?;

    streaming::initialize()
        .map_err(|error| anyhow::anyhow!("failed to initialize WebRTC: {error:?}"))?;

    let result = tokio::select! {
        result = Node::run(config) => result,
        _ = tokio::signal::ctrl_c() => Ok(()),
    };

    streaming::shutdown();

    result
}
