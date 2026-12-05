//! Standalone `rom-server` executable entrypoint.

use rom_server::{RomServer, ServerConfig};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let config = ServerConfig::from_env();
    let handle = RomServer::start(config).await?;
    tracing::info!(
        url = %handle.base_url(),
        environment_id = %handle.state().services().identity.environment_id(),
        "rom-server listening"
    );

    tokio::signal::ctrl_c().await?;
    handle.shutdown().await?;
    Ok(())
}
