//! Axum HTTP + WebSocket (Effect-RPC JSON) server library for standalone and embedded Tauri execution.
#![recursion_limit = "256"]

pub mod config;
pub mod error;
pub mod http;
pub mod mcp_backend;
pub mod state;
pub mod ws;

use axum::Router;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

pub use config::{DEFAULT_BIND_HOST, DEFAULT_BIND_PORT, ServerConfig, ServerHandle};
pub use error::{ServerError, ServerResult};
pub use state::{ServerServices, ServerState};

/// High-level entry point for embedding or running `rom-server`.
pub struct RomServer;

impl RomServer {
    /// Initializes all backend services and constructs the Axum router without binding a port.
    pub fn build_state(config: ServerConfig) -> ServerResult<ServerState> {
        ServerState::initialize(config)
    }

    /// Builds the complete Axum [`Router`] for an initialized [`ServerState`].
    pub fn build_router(state: ServerState) -> Router {
        http::build_router(state)
    }

    /// Starts `rom-server` on `config.host:config.port` and returns a [`ServerHandle`].
    pub async fn start(config: ServerConfig) -> ServerResult<ServerHandle> {
        let bind_addr = format!("{}:{}", config.host, config.port);
        let state = ServerState::initialize(config)?;
        Self::start_with_state(&bind_addr, state).await
    }

    /// Starts `rom-server` using an already initialized [`ServerState`].
    pub async fn start_with_state(
        bind_addr: &str,
        state: ServerState,
    ) -> ServerResult<ServerHandle> {
        let listener = TcpListener::bind(bind_addr).await?;
        let local_addr = listener.local_addr()?;
        let router = Self::build_router(state.clone());
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        let join_handle = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await
                .map_err(ServerError::Io)
        });

        Ok(ServerHandle::new(
            local_addr,
            state,
            shutdown_tx,
            join_handle,
        ))
    }
}
