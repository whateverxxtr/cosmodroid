//! `cosmodroid-guest-agent` — Standalone Android guest daemon listening on `AF_VSOCK`
//! (default port `5500`) or a Unix domain socket for host-side development/testing.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use clap::Parser;
use cosmodroid_guest_agent::{
    AgentIdentity, AndroidSystem, MockAndroidSystem, ShellAndroidSystem, serve_unix_socket,
    serve_vsock,
};
use cosmodroid_proto::DEFAULT_VSOCK_PORT;
use tokio::sync::watch;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "cosmodroid-guest-agent",
    version,
    about = "Android guest RPC daemon for CosmoDroid (virtio-vsock)"
)]
struct Args {
    #[arg(
        long,
        default_value_t = DEFAULT_VSOCK_PORT,
        help = "AF_VSOCK port to listen on inside Android"
    )]
    vsock_port: u32,

    #[arg(
        long,
        help = "Listen on a Unix domain socket instead of AF_VSOCK (for local testing)"
    )]
    unix_socket: Option<PathBuf>,

    #[arg(
        long,
        help = "Use an in-memory mock Android OS executor instead of shelling out to pm/am/wm"
    )]
    mock: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    let identity = AgentIdentity::default();
    let system: Arc<dyn AndroidSystem> = if args.mock {
        info!("starting guest-agent with MockAndroidSystem");
        Arc::new(MockAndroidSystem::with_defaults())
    } else {
        Arc::new(ShellAndroidSystem)
    };

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            let _ = shutdown_tx.send(true);
        }
    });

    if let Some(sock) = args.unix_socket {
        serve_unix_socket(&sock, identity, system, shutdown_rx).await?;
    } else {
        serve_vsock(args.vsock_port, identity, system, shutdown_rx).await?;
    }

    Ok(())
}
