//! `cosmodroid-daemon` — Standalone background VM orchestrator binary.

use std::sync::Arc;

use anyhow::Result;
use cosmodroid_core::CosmoDroidPaths;
use cosmodroid_daemon::{Orchestrator, serve_unix_socket};
use tokio::sync::watch;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let paths = CosmoDroidPaths::resolve()?;
    let socket_path = paths.daemon_socket();
    let orchestrator = Arc::new(Orchestrator::new(paths)?);

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            info!("received Ctrl-C; stopping cosmodroid-daemon");
            let _ = shutdown_tx.send(true);
        }
    });

    serve_unix_socket(&socket_path, orchestrator, shutdown_rx).await?;
    Ok(())
}
