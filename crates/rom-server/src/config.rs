//! Server configuration and running server handle shared by `rom-cli` and `apps/desktop-tauri`.

use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

use rom_runtime::assets::DEFAULT_MAX_ATTACHMENT_BYTES;
use rom_runtime::auth::ServerMode;
use rom_runtime::traces::DEFAULT_TRACE_MAX_BYTES;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::error::{ServerError, ServerResult};

/// Default loopback host used when no explicit bind host is requested.
pub const DEFAULT_BIND_HOST: &str = "127.0.0.1";

/// Default port matching Milestone 1 `rom` / `rom-server`.
pub const DEFAULT_BIND_PORT: u16 = 3773;

/// Configuration for starting an embedded or standalone `rom-server`.
#[derive(Clone)]
pub struct ServerConfig {
    /// Interface IP/host to bind (`127.0.0.1` by default; `0.0.0.0` for LAN exposure).
    pub host: String,
    /// TCP port to bind (`0` selects an ephemeral OS port, ideal for tests and desktop sidecar).
    pub port: u16,
    /// Directory storing `statev2.sqlite`, `environment-id`, `secrets/`, `attachments/`, and `server.trace.ndjson`.
    pub state_dir: PathBuf,
    /// Optional built static Astro frontend directory (`apps/web-astro/dist`).
    pub static_dir: Option<PathBuf>,
    /// Execution mode controlling whether reusable dev credentials are honored.
    pub mode: ServerMode,
    /// Optional reusable development credential token (ignored outside `ServerMode::Web`).
    pub dev_auth_token: Option<String>,
    /// Optional frontend dev origin URL (required alongside `dev_auth_token` in `ServerMode::Web`).
    pub dev_url: Option<String>,
    /// Hostnames this environment serves for guest share validation.
    pub served_hostnames: Vec<String>,
    /// Maximum allowed attachment upload size in bytes.
    pub max_attachment_bytes: usize,
    /// Maximum size of `server.trace.ndjson` before rotation.
    pub trace_max_bytes: u64,
    /// Uses an in-memory SQLite database and memory keyring (for unit/integration tests).
    pub in_memory: bool,
}

impl fmt::Debug for ServerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("state_dir", &self.state_dir)
            .field("static_dir", &self.static_dir)
            .field("mode", &self.mode)
            .field(
                "dev_auth_token",
                &self.dev_auth_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("dev_url", &self.dev_url)
            .field("served_hostnames", &self.served_hostnames)
            .field("max_attachment_bytes", &self.max_attachment_bytes)
            .field("trace_max_bytes", &self.trace_max_bytes)
            .field("in_memory", &self.in_memory)
            .finish()
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: DEFAULT_BIND_HOST.to_owned(),
            port: DEFAULT_BIND_PORT,
            state_dir: default_state_dir(),
            static_dir: None,
            mode: ServerMode::Production,
            dev_auth_token: None,
            dev_url: None,
            served_hostnames: Vec::new(),
            max_attachment_bytes: DEFAULT_MAX_ATTACHMENT_BYTES,
            trace_max_bytes: DEFAULT_TRACE_MAX_BYTES,
            in_memory: false,
        }
    }
}

impl ServerConfig {
    /// Builds a configuration rooted at an explicit `state_dir` (never implicitly touching `~/.rom/userdata`).
    #[must_use]
    pub fn in_state_dir(state_dir: impl Into<PathBuf>) -> Self {
        Self {
            state_dir: state_dir.into(),
            ..Self::default()
        }
    }

    /// Builds an ephemeral in-memory configuration rooted at `scratch_dir` on port `0` for tests.
    #[must_use]
    pub fn ephemeral_for_tests(scratch_dir: impl Into<PathBuf>) -> Self {
        Self {
            host: DEFAULT_BIND_HOST.to_owned(),
            port: 0,
            state_dir: scratch_dir.into(),
            static_dir: None,
            mode: ServerMode::Production,
            dev_auth_token: None,
            dev_url: None,
            served_hostnames: vec!["localhost".to_owned(), "127.0.0.1".to_owned()],
            max_attachment_bytes: DEFAULT_MAX_ATTACHMENT_BYTES,
            trace_max_bytes: DEFAULT_TRACE_MAX_BYTES,
            in_memory: true,
        }
    }

    /// Reads standard `ROM_*` / `T3CODE_*` environment variables with safe defaults.
    #[must_use]
    pub fn from_env() -> Self {
        let host = std::env::var("ROM_HOST")
            .or_else(|_| std::env::var("T3CODE_HOST"))
            .unwrap_or_else(|_| DEFAULT_BIND_HOST.to_owned());
        let port = std::env::var("ROM_PORT")
            .or_else(|_| std::env::var("T3CODE_PORT"))
            .ok()
            .and_then(|raw| raw.parse::<u16>().ok())
            .unwrap_or(DEFAULT_BIND_PORT);
        let state_dir = std::env::var("ROM_HOME")
            .or_else(|_| std::env::var("T3CODE_HOME"))
            .map(|home| PathBuf::from(home).join("userdata"))
            .unwrap_or_else(|_| default_state_dir());
        let static_dir = std::env::var("ROM_STATIC_DIR")
            .or_else(|_| std::env::var("T3CODE_STATIC_DIR"))
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from);
        let dev_auth_token = std::env::var("T3CODE_DEV_AUTH_TOKEN").ok();
        let dev_url = std::env::var("ROM_DEV_URL")
            .or_else(|_| std::env::var("VITE_DEV_SERVER_URL"))
            .ok();
        let mode = if std::env::var("ROM_MODE").as_deref() == Ok("desktop") {
            ServerMode::Desktop
        } else if dev_url.is_some() {
            ServerMode::Web
        } else {
            ServerMode::Production
        };
        Self {
            host,
            port,
            state_dir,
            static_dir,
            mode,
            dev_auth_token,
            dev_url,
            ..Self::default()
        }
    }

    /// Overrides the bind host.
    #[must_use]
    pub fn with_host(mut self, host: impl Into<String>) -> Self {
        self.host = host.into();
        self
    }

    /// Overrides the bind port (`0` for ephemeral).
    #[must_use]
    pub fn with_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    /// Overrides the static frontend directory.
    #[must_use]
    pub fn with_static_dir(mut self, static_dir: impl Into<PathBuf>) -> Self {
        self.static_dir = Some(static_dir.into());
        self
    }

    /// Overrides the server execution mode.
    #[must_use]
    pub fn with_mode(mut self, mode: ServerMode) -> Self {
        self.mode = mode;
        self
    }
}

/// Resolves `$ROM_HOME/userdata` (or `~/.rom/userdata` fallback) without touching disk.
#[must_use]
pub fn default_state_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".rom")
        .join("userdata")
}

/// Handle to a running `rom-server` instance (standalone or embedded inside Tauri v2).
pub struct ServerHandle {
    addr: SocketAddr,
    state: crate::state::ServerState,
    shutdown_tx: Option<oneshot::Sender<()>>,
    join_handle: Option<JoinHandle<ServerResult<()>>>,
}

impl ServerHandle {
    /// Creates a handle wrapping a spawned Axum server task.
    pub(crate) fn new(
        addr: SocketAddr,
        state: crate::state::ServerState,
        shutdown_tx: oneshot::Sender<()>,
        join_handle: JoinHandle<ServerResult<()>>,
    ) -> Self {
        Self {
            addr,
            state,
            shutdown_tx: Some(shutdown_tx),
            join_handle: Some(join_handle),
        }
    }

    /// Bound TCP socket address.
    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Single-origin HTTP base URL for this bound server.
    #[must_use]
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Single-origin WebSocket URL (`/ws`) for this bound server.
    #[must_use]
    pub fn ws_url(&self) -> String {
        format!("ws://{}/ws", self.addr)
    }

    /// Shared server state backing this running instance.
    #[must_use]
    pub fn state(&self) -> &crate::state::ServerState {
        &self.state
    }

    /// Signals graceful shutdown and awaits task completion.
    pub async fn shutdown(mut self) -> ServerResult<()> {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.join_handle.take() {
            return handle.await.map_err(|error| {
                ServerError::Internal(format!("server task join failed: {error}"))
            })?;
        }
        Ok(())
    }

    /// Awaits server termination until shutdown or error.
    pub async fn wait(mut self) -> ServerResult<()> {
        if let Some(handle) = self.join_handle.take() {
            return handle.await.map_err(|error| {
                ServerError::Internal(format!("server task join failed: {error}"))
            })?;
        }
        Ok(())
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}
