//! Embedded in-process `rom-server` lifecycle and local bootstrap manager (Track 4A).

use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use parking_lot::RwLock;
use rom_runtime::auth::{ENVIRONMENT_ID_FILE, ServerMode, all_grantable_scopes, session_methods};
use rom_runtime::keyring::SecretValue;
use rom_server::{RomServer, ServerConfig, ServerHandle};
use serde::{Deserialize, Serialize};
use tauri::Manager as _;
use tokio::sync::Mutex as AsyncMutex;
use uuid::Uuid;

use crate::error::{DesktopError, DesktopResult};
use crate::state::DesktopState;

/// Canonical bootstrap ID matching `PRIMARY_LOCAL_ENVIRONMENT_ID` in `packages/contracts/src/ipc.ts`.
pub const PRIMARY_LOCAL_ENVIRONMENT_ID: &str = "primary";

/// Human-readable label for the embedded local desktop environment.
pub const PRIMARY_LOCAL_ENVIRONMENT_LABEL: &str = "Local";

/// Local environment bootstrap descriptor matching `DesktopEnvironmentBootstrapSchema`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopEnvironmentBootstrap {
    /// Stable backend identity (`primary` for the embedded local server).
    pub id: String,
    /// Human-readable environment label.
    pub label: String,
    /// Active WSL distro name when targeting WSL; omitted for native local host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_distro: Option<String>,
    /// Single-origin HTTP base URL (no trailing slash), or `null` while unavailable.
    pub http_base_url: Option<String>,
    /// Single-origin WebSocket base URL (no `/ws` suffix), or `null` while unavailable.
    pub ws_base_url: Option<String>,
    /// Local desktop session token presented by the WebView once ready.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bootstrap_token: Option<String>,
}

/// Database schema migration progress matching `DatabaseMigrationProgress` in `packages/contracts/src/server.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseMigrationProgress {
    /// Highest migration applied so far (always `>= 1`).
    pub current: u32,
    /// Total migrations known to this build (`rom_storage::MIGRATION_HEAD`).
    pub total: u32,
}

impl DatabaseMigrationProgress {
    /// Reports the completed schema state at `rom_storage::MIGRATION_HEAD`.
    #[must_use]
    pub const fn completed() -> Self {
        Self {
            current: rom_storage::MIGRATION_HEAD,
            total: rom_storage::MIGRATION_HEAD,
        }
    }
}

/// Immutable snapshot of a running embedded `rom-server` instance.
#[derive(Clone)]
pub struct EmbeddedServerSnapshot {
    environment_id: String,
    addr: SocketAddr,
    http_base_url: String,
    ws_base_url: String,
    ws_url: String,
    bearer_token: SecretValue,
    readiness_challenge: String,
    readiness_proof: String,
    ready: bool,
}

impl fmt::Debug for EmbeddedServerSnapshot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EmbeddedServerSnapshot")
            .field("environment_id", &self.environment_id)
            .field("addr", &self.addr)
            .field("http_base_url", &self.http_base_url)
            .field("ws_base_url", &self.ws_base_url)
            .field("bearer_token", &"[REDACTED]")
            .field("ready", &self.ready)
            .finish_non_exhaustive()
    }
}

impl EmbeddedServerSnapshot {
    /// Stable environment ID generated/loaded by the embedded `rom-server`.
    #[must_use]
    pub fn environment_id(&self) -> &str {
        &self.environment_id
    }

    /// Bound loopback socket address.
    #[must_use]
    pub const fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Single-origin HTTP base URL (`http://127.0.0.1:<port>`).
    #[must_use]
    pub fn http_base_url(&self) -> &str {
        &self.http_base_url
    }

    /// Single-origin WebSocket base URL (`ws://127.0.0.1:<port>`).
    #[must_use]
    pub fn ws_base_url(&self) -> &str {
        &self.ws_base_url
    }

    /// Full WebSocket RPC endpoint (`ws://127.0.0.1:<port>/ws`).
    #[must_use]
    pub fn ws_url(&self) -> &str {
        &self.ws_url
    }

    /// Local desktop bearer token issued for this embedded server run.
    #[must_use]
    pub fn bearer_token(&self) -> &str {
        self.bearer_token.expose()
    }

    /// Random challenge used to verify readiness proof at startup.
    #[must_use]
    pub fn readiness_challenge(&self) -> &str {
        &self.readiness_challenge
    }

    /// HMAC readiness proof matching `/.well-known/t3/desktop-readiness?challenge=...`.
    #[must_use]
    pub fn readiness_proof(&self) -> &str {
        &self.readiness_proof
    }

    /// Whether the embedded server has completed startup and readiness verification.
    #[must_use]
    pub const fn is_ready(&self) -> bool {
        self.ready
    }

    /// Projects this snapshot onto the wire `DesktopEnvironmentBootstrap` contract.
    #[must_use]
    pub fn to_bootstrap(&self) -> DesktopEnvironmentBootstrap {
        DesktopEnvironmentBootstrap {
            id: PRIMARY_LOCAL_ENVIRONMENT_ID.to_owned(),
            label: PRIMARY_LOCAL_ENVIRONMENT_LABEL.to_owned(),
            running_distro: None,
            http_base_url: Some(self.http_base_url.clone()),
            ws_base_url: Some(self.ws_base_url.clone()),
            bootstrap_token: self.ready.then(|| self.bearer_token.expose().to_owned()),
        }
    }
}

struct RunningEmbeddedServer {
    handle: ServerHandle,
    snapshot: EmbeddedServerSnapshot,
}

struct EmbeddedServerManagerInner {
    state_dir: PathBuf,
    running: AsyncMutex<Option<RunningEmbeddedServer>>,
    cached_snapshot: RwLock<Option<EmbeddedServerSnapshot>>,
}

/// Manages the lifecycle of the in-process embedded `rom-server` instance.
///
/// Dropping the last clone cleanly triggers `ServerHandle`'s graceful shutdown channel.
#[derive(Clone)]
pub struct EmbeddedServerManager {
    inner: Arc<EmbeddedServerManagerInner>,
}

impl fmt::Debug for EmbeddedServerManager {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EmbeddedServerManager")
            .field("state_dir", &self.inner.state_dir)
            .field("running", &self.is_running())
            .finish()
    }
}

impl EmbeddedServerManager {
    /// Creates a manager rooted at an explicit `state_dir`.
    #[must_use]
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        Self {
            inner: Arc::new(EmbeddedServerManagerInner {
                state_dir: state_dir.into(),
                running: AsyncMutex::new(None),
                cached_snapshot: RwLock::new(None),
            }),
        }
    }

    /// Configured state directory for this embedded server.
    #[must_use]
    pub fn state_dir(&self) -> &Path {
        &self.inner.state_dir
    }

    /// Returns the last active snapshot without blocking on async startup.
    #[must_use]
    pub fn snapshot(&self) -> Option<EmbeddedServerSnapshot> {
        self.inner.cached_snapshot.read().clone()
    }

    /// True while an embedded `rom-server` instance is active.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.inner.cached_snapshot.read().is_some()
    }

    /// Starts the embedded `rom-server` on an ephemeral loopback port (`127.0.0.1:0`),
    /// issues a desktop local bearer session, verifies the HMAC readiness proof, and caches
    /// the resulting [`EmbeddedServerSnapshot`]. Idempotent if already running.
    pub async fn start(&self) -> DesktopResult<EmbeddedServerSnapshot> {
        let mut guard = self.inner.running.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.snapshot.clone());
        }

        let config = ServerConfig::in_state_dir(self.inner.state_dir.clone())
            .with_port(0)
            .with_mode(ServerMode::Desktop);

        let handle = RomServer::start(config).await?;
        let services = handle.state().services();

        let issued = services.auth.issue_local_session(
            "desktop-local",
            session_methods::DESKTOP,
            all_grantable_scopes(),
            None,
            Utc::now(),
        )?;

        let readiness_challenge = Uuid::new_v4().simple().to_string();
        let readiness_proof = services
            .auth
            .desktop_readiness_proof(&readiness_challenge)?;
        services
            .auth
            .verify_desktop_readiness_proof(&readiness_challenge, &readiness_proof)?;

        let addr = handle.addr();
        let snapshot = EmbeddedServerSnapshot {
            environment_id: services.identity.environment_id().to_owned(),
            addr,
            http_base_url: handle.base_url(),
            ws_base_url: format!("ws://{addr}"),
            ws_url: handle.ws_url(),
            bearer_token: SecretValue::new(issued.session_id),
            readiness_challenge,
            readiness_proof,
            ready: true,
        };

        *self.inner.cached_snapshot.write() = Some(snapshot.clone());
        *guard = Some(RunningEmbeddedServer {
            handle,
            snapshot: snapshot.clone(),
        });

        tracing::info!(
            environment_id = %snapshot.environment_id,
            addr = %snapshot.addr,
            "started embedded rom-server"
        );

        Ok(snapshot)
    }

    /// Gracefully stops the embedded `rom-server` if running. Idempotent if already stopped.
    pub async fn stop(&self) -> DesktopResult<()> {
        let running = {
            let mut guard = self.inner.running.lock().await;
            *self.inner.cached_snapshot.write() = None;
            guard.take()
        };

        if let Some(server) = running {
            tracing::info!(
                environment_id = %server.snapshot.environment_id,
                addr = %server.snapshot.addr,
                "stopping embedded rom-server"
            );
            server.handle.shutdown().await?;
        }
        Ok(())
    }

    /// Verifies a readiness proof against the active embedded server's signing key.
    pub async fn verify_readiness_proof(&self, challenge: &str, proof: &str) -> DesktopResult<()> {
        let guard = self.inner.running.lock().await;
        let Some(server) = guard.as_ref() else {
            return Err(DesktopError::Unavailable(
                "embedded local server is not running".to_owned(),
            ));
        };
        server
            .handle
            .state()
            .services()
            .auth
            .verify_desktop_readiness_proof(challenge, proof)?;
        Ok(())
    }

    /// Returns the running environment ID, or reads `<state_dir>/environment-id` if present.
    pub fn host_environment_id(&self) -> DesktopResult<Option<String>> {
        if let Some(snapshot) = self.snapshot() {
            return Ok(Some(snapshot.environment_id));
        }
        read_host_environment_id_from_dir(&self.inner.state_dir)
    }
}

/// Reads the persisted host environment ID from `<state_dir>/environment-id` without creating it.
pub fn read_host_environment_id_from_dir(state_dir: &Path) -> DesktopResult<Option<String>> {
    let path = state_dir.join(ENVIRONMENT_ID_FILE);
    match std::fs::read_to_string(&path) {
        Ok(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_owned()))
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(DesktopError::Io(error)),
    }
}

/// Returns the managed [`EmbeddedServerManager`], initializing one on demand from [`DesktopState`].
pub fn ensure_managed_server<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    state: &DesktopState,
) -> EmbeddedServerManager {
    if let Some(existing) = app.try_state::<EmbeddedServerManager>() {
        return existing.inner().clone();
    }
    let created = EmbeddedServerManager::new(state.state_dir().clone());
    let _ = app.manage(created.clone());
    app.try_state::<EmbeddedServerManager>()
        .map_or(created, |managed| managed.inner().clone())
}

/// Returns local environment bootstrap descriptors for the WebView RPC transport.
#[tauri::command]
pub async fn desktop_get_local_environment_bootstraps(
    app: tauri::AppHandle,
    state: tauri::State<'_, DesktopState>,
) -> DesktopResult<Vec<DesktopEnvironmentBootstrap>> {
    if !state.local_environment_enabled() {
        return Ok(Vec::new());
    }
    let manager = ensure_managed_server(&app, &state);
    let snapshot = manager.start().await?;
    Ok(vec![snapshot.to_bootstrap()])
}

/// Returns whether the embedded local environment is enabled.
#[tauri::command]
pub fn desktop_get_local_environment_enabled(
    state: tauri::State<'_, DesktopState>,
) -> DesktopResult<bool> {
    Ok(state.local_environment_enabled())
}

/// Enables or disables the embedded local environment, starting or stopping `rom-server` cleanly.
#[tauri::command]
pub async fn desktop_set_local_environment_enabled(
    app: tauri::AppHandle,
    state: tauri::State<'_, DesktopState>,
    enabled: bool,
) -> DesktopResult<()> {
    state.set_local_environment_enabled(enabled);
    let manager = ensure_managed_server(&app, &state);
    if enabled {
        let _ = manager.start().await?;
    } else {
        manager.stop().await?;
    }
    Ok(())
}

/// Returns the host environment ID recorded for this desktop state directory.
#[tauri::command]
pub fn desktop_get_host_environment_id(
    app: tauri::AppHandle,
    state: tauri::State<'_, DesktopState>,
) -> DesktopResult<Option<String>> {
    if let Some(manager) = app.try_state::<EmbeddedServerManager>() {
        return manager.host_environment_id();
    }
    read_host_environment_id_from_dir(state.state_dir())
}

/// Returns the active bearer token for the embedded local environment.
#[tauri::command]
pub async fn desktop_get_local_environment_bearer_token(
    app: tauri::AppHandle,
    state: tauri::State<'_, DesktopState>,
) -> DesktopResult<String> {
    if !state.local_environment_enabled() {
        return Err(DesktopError::Unavailable(
            "local environment is disabled".to_owned(),
        ));
    }
    let manager = ensure_managed_server(&app, &state);
    let snapshot = manager.start().await?;
    Ok(snapshot.bearer_token().to_owned())
}

/// Returns the database migration progress for the local `statev2.sqlite` engine.
#[tauri::command]
pub fn desktop_get_database_migration_progress() -> DesktopResult<Option<DatabaseMigrationProgress>>
{
    Ok(Some(DatabaseMigrationProgress::completed()))
}
