//! Shared application state wiring every Rust backend crate into one `axum` state handle.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use dashmap::DashMap;
use parking_lot::Mutex;
use rom_mcp::{McpCallerContext, McpError, McpHttpState, McpResult, McpScopeResolver, McpServer};
use rom_orchestrator::{NoopEffectExecutor, OrchestrationEngine};
use rom_providers::registry::ProviderRegistry;
use rom_runtime::assets::{AssetSigner, AttachmentStore};
use rom_runtime::auth::{
    AuthRequest, AuthSigningKey, EnvironmentAuthService, EnvironmentIdentity, GuestShareState,
    GuestShareTokens, McpOAuthService, ReusableDevCredential, public_session_id,
};
use rom_runtime::device::DeviceBridge;
use rom_runtime::keyring::{FileBackedKeyringStore, MemoryKeyringStore, SecretStore, SecretValue};
use rom_runtime::monitor::{ResourceHistory, ResourceMonitor};
use rom_runtime::peer::{PeerLinkManager, PeerThreadRelay};
use rom_runtime::scheduler::ScheduledTaskService;
use rom_runtime::speech::SpeechModelStore;
use rom_runtime::traces::{LocalTraceWriter, TraceEvent};
use rom_runtime::workflows::WorkflowService;
use rom_storage::StorageEngine;
use rom_terminal::TerminalManager;

use crate::config::ServerConfig;
use crate::error::ServerResult;
use crate::mcp_backend::ServerMcpBackend;

/// Default capacity of the in-memory host resource history ring buffer.
pub const DEFAULT_RESOURCE_HISTORY_CAPACITY: usize = 240;

/// Cached provider status snapshot used to coalesce concurrent probes and prevent duplicate CLI spawns.
pub struct CachedProviderSnapshot {
    /// Serialized `providerInstances` settings fingerprint when this snapshot was captured.
    pub settings_fingerprint: String,
    /// Monotonic timestamp when the probe finished.
    pub probed_at: std::time::Instant,
    /// Wire-ready `ServerProvider[]` JSON entries.
    pub providers: Vec<serde_json::Value>,
}

/// Cached live usage-limit probe snapshot for a single provider instance.
pub struct CachedUsageLimits {
    /// Monotonic timestamp when the CLI usage probe completed.
    pub fetched_at: std::time::Instant,
    /// Wire-ready `ServerProviderUsageLimits` JSON object.
    pub usage_limits: serde_json::Value,
}

/// Core backend services shared by HTTP routes, WebSocket RPC handlers, and the MCP backend.
pub struct ServerServices {
    /// Active server configuration.
    pub config: ServerConfig,
    /// SQLite WAL database engine (`statev2.sqlite` compatible).
    pub storage: StorageEngine,
    /// Pure deterministic orchestrator + atomic EventSink + live stream hub + EffectWorker.
    pub orchestrator: Arc<OrchestrationEngine>,
    /// Thread-safe provider adapter registry + offline model manifest.
    pub providers: Arc<ProviderRegistry>,
    /// Cross-platform PTY session manager.
    pub terminals: Arc<TerminalManager>,
    /// Secret store backing signing keys, peer link tokens, and provider secret references.
    pub secrets: Arc<dyn SecretStore>,
    /// Stable persisted environment identity.
    pub identity: EnvironmentIdentity,
    /// Scoped sessions, pairing links, DPoP verification, WS tickets, and RPC authorization.
    pub auth: Arc<EnvironmentAuthService>,
    /// Stateless MCP OAuth 2.1 + PKCE authorization server.
    pub mcp_oauth: Arc<McpOAuthService>,
    /// Stateless HMAC guest share token signer/verifier.
    pub guest_tokens: Arc<GuestShareTokens>,
    /// Live guest share records keyed by `share_id` (kept out of `auth_sessions`).
    pub guest_shares: DashMap<String, GuestShareState>,
    /// Peer environment links & `linkOrigin` fencing manager.
    pub peer_links: Arc<PeerLinkManager>,
    /// Read-only peer thread HTTP/SSE relay.
    pub peer_relay: Arc<PeerThreadRelay>,
    /// Signed asset URL signer/verifier.
    pub asset_signer: Arc<AssetSigner>,
    /// Safe attachment upload store.
    pub attachments: Arc<AttachmentStore>,
    /// In-process host & process resource monitor with mandatory CLI secret redaction.
    pub monitor: Arc<Mutex<ResourceMonitor>>,
    /// Bounded ring buffer of host resource snapshots.
    pub resource_history: Arc<Mutex<ResourceHistory>>,
    /// Strictly local NDJSON trace writer (`server.trace.ndjson`).
    pub traces: Arc<LocalTraceWriter>,
    /// Scheduled task CRUD, cron computation, and webhook ingestion service.
    pub scheduler: Arc<ScheduledTaskService>,
    /// Workflow definition DAG validator and run service.
    pub workflows: Arc<WorkflowService>,
    /// Mobile/emulator device bridge (`adb` / `simctl`).
    pub device: Arc<DeviceBridge>,
    /// Local speech model directory manager.
    pub speech_models: Arc<SpeechModelStore>,
    /// Ephemeral delegated-task tracking metadata keyed by `task_id`.
    pub delegated_tasks: DashMap<String, serde_json::Value>,
    /// Ephemeral in-memory provider/client preference state (e.g. connect/live-activity preferences).
    pub runtime_prefs: Mutex<HashMap<String, serde_json::Value>>,
    /// Broadcast hub for live `server.subscribeConfig` stream events (`providerStatuses`, `settingsUpdated`, `keybindingsUpdated`).
    pub config_events: tokio::sync::broadcast::Sender<serde_json::Value>,
    /// Single-flight probe cache preventing duplicate concurrent provider CLI subprocess waves.
    pub provider_probe_cache: tokio::sync::Mutex<Option<CachedProviderSnapshot>>,
    /// Short-lived cache of live provider usage-limit snapshots keyed by canonical `instance_id`.
    pub usage_limits_cache: DashMap<String, CachedUsageLimits>,
    /// Server startup timestamp.
    pub started_at: DateTime<Utc>,
}

/// Top-level `axum` application state combining core services and the built-in MCP server.
#[derive(Clone)]
pub struct ServerState {
    inner: Arc<ServerStateInner>,
}

struct ServerStateInner {
    services: Arc<ServerServices>,
    mcp_server: Arc<McpServer>,
    mcp_http: McpHttpState,
}

impl ServerState {
    /// Initializes every backend service from `config` and runs orchestrator crash recovery.
    pub fn initialize(config: ServerConfig) -> ServerResult<Self> {
        std::fs::create_dir_all(&config.state_dir)?;

        let storage = if config.in_memory {
            StorageEngine::open_in_memory()?
        } else {
            StorageEngine::open(&config.state_dir.join("statev2.sqlite"))?
        };

        let secrets: Arc<dyn SecretStore> = if config.in_memory {
            Arc::new(MemoryKeyringStore::new())
        } else {
            Arc::new(FileBackedKeyringStore::open(
                config.state_dir.join("secrets"),
            )?)
        };

        let identity = EnvironmentIdentity::initialize(&config.state_dir)?;
        let signing_key =
            AuthSigningKey::from_secret_store(secrets.as_ref(), "auth-signing-key", 32)?;
        let asset_key_bytes = load_or_create_bytes(secrets.as_ref(), "asset-signing-key", 32)?;
        let asset_signer = Arc::new(AssetSigner::new(asset_key_bytes)?);

        let dev_cred = ReusableDevCredential::from_config(
            config.mode,
            config.dev_url.as_deref(),
            config.dev_auth_token.as_deref(),
        );
        let auth = Arc::new(
            EnvironmentAuthService::new(storage.clone(), identity.clone(), signing_key.clone())
                .with_dev_credential(dev_cred),
        );
        let mcp_oauth = Arc::new(McpOAuthService::new(signing_key.clone()));
        let guest_tokens = Arc::new(GuestShareTokens::new(signing_key));

        let peer_links = Arc::new(PeerLinkManager::new(storage.clone(), Arc::clone(&secrets)));
        let peer_relay = Arc::new(PeerThreadRelay::new(Arc::clone(&peer_links))?);

        let attachments = Arc::new(AttachmentStore::new(
            config.state_dir.join("attachments"),
            config.max_attachment_bytes,
        )?);
        let traces = Arc::new(LocalTraceWriter::in_state_dir(
            &config.state_dir,
            config.trace_max_bytes,
        )?);
        let _ = traces.write_event(&TraceEvent::info(
            "rom_server::state",
            format!(
                "initialized environment {} (in_memory={})",
                identity.environment_id(),
                config.in_memory
            ),
        ));

        let orchestrator = Arc::new(OrchestrationEngine::new(
            storage.clone(),
            Arc::new(NoopEffectExecutor),
        ));
        let _ = orchestrator.recover_on_startup();

        let providers = Arc::new(ProviderRegistry::new_default()?);
        let terminals = Arc::new(TerminalManager::new());
        let scheduler = Arc::new(ScheduledTaskService::new(Arc::new(storage.clone())));
        let workflows = Arc::new(if config.in_memory {
            WorkflowService::in_memory()
        } else {
            WorkflowService::open(config.state_dir.join("workflows"))?
        });
        let device = Arc::new(DeviceBridge::new());
        let speech_models = Arc::new(SpeechModelStore::new(
            config.state_dir.join("speech-models"),
        ));

        let (config_events, _) = tokio::sync::broadcast::channel(64);
        let services = Arc::new(ServerServices {
            config,
            storage,
            orchestrator,
            providers,
            terminals,
            secrets,
            identity,
            auth: Arc::clone(&auth),
            mcp_oauth: Arc::clone(&mcp_oauth),
            guest_tokens,
            guest_shares: DashMap::new(),
            peer_links,
            peer_relay,
            asset_signer,
            attachments,
            monitor: Arc::new(Mutex::new(ResourceMonitor::new())),
            resource_history: Arc::new(Mutex::new(ResourceHistory::new(
                DEFAULT_RESOURCE_HISTORY_CAPACITY,
            ))),
            traces,
            scheduler,
            workflows,
            device,
            speech_models,
            delegated_tasks: DashMap::new(),
            runtime_prefs: Mutex::new(HashMap::new()),
            config_events,
            provider_probe_cache: tokio::sync::Mutex::new(None),
            usage_limits_cache: DashMap::new(),
            started_at: Utc::now(),
        });

        let mcp_backend = Arc::new(ServerMcpBackend::new(Arc::clone(&services)));
        let mcp_server = Arc::new(McpServer::new(mcp_backend));
        let scope_resolver: Arc<dyn McpScopeResolver> =
            Arc::new(AuthMcpScopeResolver { auth, mcp_oauth });
        let mcp_http = McpHttpState::new(Arc::clone(&mcp_server), scope_resolver);

        Ok(Self {
            inner: Arc::new(ServerStateInner {
                services,
                mcp_server,
                mcp_http,
            }),
        })
    }

    /// Borrows the shared core backend services.
    #[must_use]
    pub fn services(&self) -> &Arc<ServerServices> {
        &self.inner.services
    }

    /// Borrows the built-in MCP dispatcher.
    #[must_use]
    pub fn mcp_server(&self) -> &Arc<McpServer> {
        &self.inner.mcp_server
    }

    /// Borrows the Axum state for `/mcp` Streamable HTTP routes.
    #[must_use]
    pub fn mcp_http(&self) -> &McpHttpState {
        &self.inner.mcp_http
    }
}

/// Bridges `rom-mcp` HTTP bearer resolution to both `McpOAuthService` and `EnvironmentAuthService`.
struct AuthMcpScopeResolver {
    auth: Arc<EnvironmentAuthService>,
    mcp_oauth: Arc<McpOAuthService>,
}

impl McpScopeResolver for AuthMcpScopeResolver {
    fn resolve(&self, authorization: Option<&str>) -> McpResult<McpCallerContext> {
        let Some(raw_header) = authorization else {
            return Err(McpError::Unauthorized {
                message: "missing Authorization header for /mcp".to_owned(),
            });
        };
        let token = raw_header
            .trim()
            .strip_prefix("Bearer ")
            .or_else(|| raw_header.trim().strip_prefix("bearer "))
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| McpError::Unauthorized {
                message: "expected `Authorization: Bearer <token>`".to_owned(),
            })?;

        let now = Utc::now();
        if let Ok(claims) = self.mcp_oauth.verify_access_token(token, now) {
            return Ok(McpCallerContext::with_scopes(claims.scopes).with_session(claims.token_id));
        }

        let mut req = AuthRequest::new("POST", "http://localhost/mcp");
        req.bearer = Some(token);
        match self.auth.authenticate(&req, now) {
            Ok(session) => Ok(McpCallerContext::with_scopes(session.scopes)
                .with_session(public_session_id(&session.session_id))),
            Err(error) => Err(McpError::Unauthorized {
                message: error.to_string(),
            }),
        }
    }
}

fn load_or_create_bytes(
    store: &dyn SecretStore,
    name: &str,
    byte_length: usize,
) -> ServerResult<Vec<u8>> {
    match store.get(name)? {
        Some(existing) if !existing.is_empty() => Ok(hex::decode(existing.expose())
            .unwrap_or_else(|_| existing.expose().as_bytes().to_vec())),
        _ => {
            let mut bytes = Vec::with_capacity(byte_length);
            while bytes.len() < byte_length {
                bytes.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
            }
            bytes.truncate(byte_length);
            store.set(name, &SecretValue::new(hex::encode(&bytes)))?;
            Ok(bytes)
        }
    }
}
