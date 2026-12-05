//! Native Rust ACP v1/v2 adapter.
//!
//! One adapter owns at most one agent child process. Sessions multiplex over its
//! stdio NDJSON connection; a background reader task demultiplexes agent frames
//! into correlated responses, `session/update` notifications, and agent→user
//! permission requests.
//!
//! Termination policy: only the exact spawned child handle is ever signalled,
//! through [`StdioTransport`]. Nothing here pattern-matches process names.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, MutexGuard as StdMutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot};

use crate::adapter::{
    ExternalSessionSummary, PermissionDecision, ProviderAdapter, ProviderCapabilities,
    ProviderDescriptor, ProviderDriverKind, ProviderEvent, ProviderModelInfo,
    ProviderSessionHandle, RuntimeMode, SessionStartRequest, TurnRequest,
};
use crate::drivers::process::{SpawnSpec, StdioTransport};
use crate::error::{ProviderError, ProviderResult};

use super::protocol::{
    JsonRpcId, JsonRpcMessage, JsonRpcRequest, JsonRpcResponse, METHOD_INITIALIZE,
    METHOD_NOT_FOUND, METHOD_SESSION_CANCEL, METHOD_SESSION_CLOSE, METHOD_SESSION_LIST,
    METHOD_SESSION_LOAD, METHOD_SESSION_NEW, METHOD_SESSION_PROMPT, REQUEST_PERMISSION_METHOD,
    SESSION_RETRYING_METHOD, SESSION_UPDATE_METHOD, auto_approves, available_commands_from,
    classify_acp_error, classify_value, current_model_id_from, encode_error, encode_notification,
    encode_request, encode_response, expect_result, initialize_params, models_from, modes_from,
    negotiate_protocol_version, next_protocol_version, permission_outcome,
    select_permission_option, session_cancel_params, session_list_params, session_load_params,
    session_new_params, session_prompt_params, session_update_events, token_usage_from,
};

/// Timeout for the `initialize` handshake.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(60);

/// Timeout for short session control requests.
const CONTROL_TIMEOUT: Duration = Duration::from_secs(120);

/// Timeout for one `session/prompt` turn, which streams for its whole duration.
const TURN_TIMEOUT: Duration = Duration::from_secs(3_600);

/// Configuration for one spawned ACP agent program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpAdapterConfig {
    /// Romulus provider instance id this adapter answers to.
    pub provider_instance_id: String,
    /// Driver kind reported by the adapter (`AcpRegistry` or `AcpLocal`).
    pub driver_kind: ProviderDriverKind,
    /// Human-readable name surfaced in [`ProviderDescriptor`].
    pub display_name: String,
    /// Resolved agent executable.
    pub program: PathBuf,
    /// Extra CLI arguments passed to the agent.
    pub args: Vec<String>,
    /// Extra environment variables for the child process.
    pub env: BTreeMap<String, String>,
    /// Client name advertised during `initialize`.
    pub client_name: String,
    /// Request ACP v2 first and fall back to v1 automatically.
    pub prefer_acp_v2: bool,
    /// Fixed working directory for the child process, when required.
    pub default_cwd: Option<PathBuf>,
}

impl AcpAdapterConfig {
    /// Creates a v2-first configuration for a resolved agent program.
    pub fn new(
        provider_instance_id: impl Into<String>,
        driver_kind: ProviderDriverKind,
        program: PathBuf,
    ) -> Self {
        Self {
            provider_instance_id: provider_instance_id.into(),
            driver_kind,
            display_name: "ACP agent".to_string(),
            program,
            args: Vec::new(),
            env: BTreeMap::new(),
            client_name: "romulus".to_string(),
            prefer_acp_v2: true,
            default_cwd: None,
        }
    }

    /// Creates a configuration for an ACP Registry agent install.
    pub fn acp_registry(provider_instance_id: impl Into<String>, program: PathBuf) -> Self {
        Self::new(
            provider_instance_id,
            ProviderDriverKind::AcpRegistry,
            program,
        )
    }

    /// Creates a configuration for a locally discovered ACP agent.
    pub fn acp_local(provider_instance_id: impl Into<String>, program: PathBuf) -> Self {
        Self::new(provider_instance_id, ProviderDriverKind::AcpLocal, program)
    }

    /// Creates a configuration for a locally installed Mistral Vibe ACP binary.
    pub fn mistral_vibe(program: PathBuf) -> Self {
        Self::acp_local("acp:mistral-vibe", program).with_display_name("Mistral Vibe")
    }

    /// Sets the descriptor display name.
    pub fn with_display_name(mut self, display_name: impl Into<String>) -> Self {
        self.display_name = display_name.into();
        self
    }

    /// Appends CLI arguments passed to the agent.
    pub fn with_args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// Merges extra environment variables for the child process.
    pub fn with_env(mut self, env: BTreeMap<String, String>) -> Self {
        self.env.extend(env);
        self
    }

    /// Fixes the child working directory.
    pub fn with_cwd(mut self, cwd: PathBuf) -> Self {
        self.default_cwd = Some(cwd);
        self
    }

    /// Disables the ACP v2 attempt so only v1 is negotiated.
    pub fn with_acp_v2(mut self, prefer_acp_v2: bool) -> Self {
        self.prefer_acp_v2 = prefer_acp_v2;
        self
    }

    /// First protocol generation this configuration attempts.
    pub fn initial_protocol_version(&self) -> u32 {
        if self.prefer_acp_v2 {
            super::protocol::SUPPORTED_PROTOCOL_VERSION
        } else {
            super::protocol::PROTOCOL_VERSION_V1
        }
    }
}

/// Live session routing registered by `start_session`.
struct SessionState {
    events: mpsc::Sender<ProviderEvent>,
    runtime_mode: RuntimeMode,
    external_session_id: Option<String>,
    active_turn: Option<String>,
    models: Vec<ProviderModelInfo>,
    modes: Vec<String>,
}

/// A pending agent→client permission request awaiting a decision.
struct PendingPermission {
    jsonrpc_id: JsonRpcId,
    options: Value,
    session_id: String,
}

/// Correlated JSON-RPC responses awaiting delivery to their waiter.
type PendingResponses = BTreeMap<String, oneshot::Sender<JsonRpcResponse>>;

/// Per-session routing table.
type SessionRoutes = BTreeMap<String, SessionState>;

/// Agent permission requests awaiting a user decision.
type PendingPermissions = BTreeMap<String, PendingPermission>;

/// Connection state shared with the background reader task.
struct AgentShared {
    label: String,
    driver_kind: ProviderDriverKind,
    next_id: AtomicU64,
    closed: AtomicBool,
    pending: StdMutex<PendingResponses>,
    sessions: StdMutex<SessionRoutes>,
    permissions: StdMutex<PendingPermissions>,
    protocol_version: StdMutex<Option<u32>>,
    models: StdMutex<Vec<ProviderModelInfo>>,
}

fn poisoned(provider: &str, label: &str) -> ProviderError {
    ProviderError::Process {
        provider: provider.to_string(),
        message: format!("{label} lock poisoned"),
    }
}

impl AgentShared {
    fn lock_pending(&self) -> ProviderResult<StdMutexGuard<'_, PendingResponses>> {
        self.pending
            .lock()
            .map_err(|_| poisoned(&self.label, "pending request"))
    }

    fn lock_sessions(&self) -> ProviderResult<StdMutexGuard<'_, SessionRoutes>> {
        self.sessions
            .lock()
            .map_err(|_| poisoned(&self.label, "session"))
    }

    fn lock_permissions(&self) -> ProviderResult<StdMutexGuard<'_, PendingPermissions>> {
        self.permissions
            .lock()
            .map_err(|_| poisoned(&self.label, "permission"))
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn protocol_version(&self) -> Option<u32> {
        self.protocol_version.lock().ok().and_then(|guard| *guard)
    }

    fn set_protocol_version(&self, version: u32) -> ProviderResult<()> {
        let mut guard = self
            .protocol_version
            .lock()
            .map_err(|_| poisoned(&self.label, "protocol version"))?;
        *guard = Some(version);
        Ok(())
    }

    fn set_models(&self, models: Vec<ProviderModelInfo>) -> ProviderResult<()> {
        let mut guard = self
            .models
            .lock()
            .map_err(|_| poisoned(&self.label, "model"))?;
        *guard = models;
        Ok(())
    }

    fn models(&self) -> Vec<ProviderModelInfo> {
        self.models
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    fn event_sender(&self, session_id: &str) -> Option<mpsc::Sender<ProviderEvent>> {
        self.lock_sessions()
            .ok()
            .and_then(|sessions| sessions.get(session_id).map(|state| state.events.clone()))
    }

    fn set_events(
        &self,
        session_id: &str,
        sender: mpsc::Sender<ProviderEvent>,
    ) -> ProviderResult<()> {
        let mut sessions = self.lock_sessions()?;
        match sessions.get_mut(session_id) {
            Some(state) => {
                state.events = sender;
                Ok(())
            }
            None => Err(ProviderError::SessionNotFound(session_id.to_string())),
        }
    }

    fn set_active_turn(&self, session_id: &str, turn_id: Option<String>) -> ProviderResult<()> {
        let mut sessions = self.lock_sessions()?;
        if let Some(state) = sessions.get_mut(session_id) {
            state.active_turn = turn_id;
        }
        Ok(())
    }

    fn active_turn(&self, session_id: &str) -> Option<String> {
        self.lock_sessions().ok().and_then(|sessions| {
            sessions
                .get(session_id)
                .and_then(|state| state.active_turn.clone())
        })
    }

    fn runtime_mode(&self, session_id: &str) -> Option<RuntimeMode> {
        self.lock_sessions()
            .ok()
            .and_then(|sessions| sessions.get(session_id).map(|state| state.runtime_mode))
    }

    fn external_session_id(&self, session_id: &str) -> Option<String> {
        self.lock_sessions().ok().and_then(|sessions| {
            sessions
                .get(session_id)
                .and_then(|state| state.external_session_id.clone())
        })
    }

    fn session_models(&self, session_id: &str) -> Option<Vec<ProviderModelInfo>> {
        self.lock_sessions()
            .ok()
            .and_then(|sessions| sessions.get(session_id).map(|state| state.models.clone()))
    }

    fn session_modes(&self, session_id: &str) -> Option<Vec<String>> {
        self.lock_sessions()
            .ok()
            .and_then(|sessions| sessions.get(session_id).map(|state| state.modes.clone()))
    }

    /// Resolves the Romulus session a params block belongs to.
    fn resolve_session_id(&self, params: &Value) -> Option<String> {
        if let Some(session_id) = params.get("sessionId").and_then(Value::as_str) {
            return Some(session_id.to_string());
        }
        self.lock_sessions().ok().and_then(|sessions| {
            let mut ids = sessions.keys();
            match (ids.next(), ids.next()) {
                (Some(only), None) => Some(only.clone()),
                _ => None,
            }
        })
    }

    async fn emit(&self, session_id: &str, event: ProviderEvent) {
        match self.event_sender(session_id) {
            Some(sender) => send_event(&sender, event).await,
            None => tracing::debug!(
                target: "rom_providers::acp",
                label = %self.label,
                "dropping an event for unknown session {session_id}"
            ),
        }
    }

    /// Fails every in-flight request and closes all sessions after a stream end.
    async fn fail_all(&self, reason: &str) {
        self.closed.store(true, Ordering::SeqCst);
        if let Ok(mut pending) = self.pending.lock() {
            pending.clear();
        }
        if let Ok(mut permissions) = self.permissions.lock() {
            permissions.clear();
        }
        let drained = self.lock_sessions().ok().map(|mut sessions| {
            std::mem::take(&mut *sessions)
                .into_iter()
                .map(|(session_id, state)| (session_id, state.events))
                .collect::<Vec<(String, mpsc::Sender<ProviderEvent>)>>()
        });
        for (session_id, sender) in drained.unwrap_or_default() {
            send_event(
                &sender,
                ProviderEvent::SessionClosed {
                    session_id,
                    reason: Some(reason.to_string()),
                },
            )
            .await;
        }
    }
}

async fn send_event(sender: &mpsc::Sender<ProviderEvent>, event: ProviderEvent) {
    if let Err(error) = sender.send(event).await {
        tracing::debug!(
            target: "rom_providers::acp",
            "provider event receiver dropped: {error}"
        );
    }
}

/// One live agent connection: the exact spawned child plus its reader task.
struct AgentConnection {
    shared: Arc<AgentShared>,
    transport: Arc<StdioTransport>,
}

impl AgentConnection {
    async fn close(&self, reason: &str) -> ProviderResult<()> {
        self.shared.fail_all(reason).await;
        self.transport.terminate().await
    }
}

/// Native Rust adapter for one ACP agent child process.
pub struct AcpProviderAdapter {
    config: AcpAdapterConfig,
    connection: AsyncMutex<Option<Arc<AgentConnection>>>,
}

impl AcpProviderAdapter {
    /// Creates an adapter for one ACP agent program.
    pub fn new(config: AcpAdapterConfig) -> Self {
        Self {
            config,
            connection: AsyncMutex::new(None),
        }
    }

    /// Configuration this adapter was built from.
    pub fn config(&self) -> &AcpAdapterConfig {
        &self.config
    }

    /// ACP generation negotiated with the live agent, once connected.
    pub async fn protocol_version(&self) -> Option<u32> {
        let guard = self.connection.lock().await;
        guard
            .as_ref()
            .and_then(|connection| connection.shared.protocol_version())
    }

    /// Models the live agent advertised for one session.
    pub async fn session_models(&self, session_id: &str) -> Vec<ProviderModelInfo> {
        let guard = self.connection.lock().await;
        guard
            .as_ref()
            .and_then(|connection| connection.shared.session_models(session_id))
            .unwrap_or_default()
    }

    /// Mode ids the live agent advertised for one session.
    pub async fn session_modes(&self, session_id: &str) -> Vec<String> {
        let guard = self.connection.lock().await;
        guard
            .as_ref()
            .and_then(|connection| connection.shared.session_modes(session_id))
            .unwrap_or_default()
    }

    fn protocol_error(&self, message: impl Into<String>) -> ProviderError {
        ProviderError::Protocol {
            provider: self.config.provider_instance_id.clone(),
            message: message.into(),
        }
    }

    fn spawn_spec(&self) -> SpawnSpec {
        let mut spec = SpawnSpec::new(self.config.program.clone()).args(self.config.args.clone());
        if let Some(cwd) = self.config.default_cwd.as_ref() {
            spec = spec.with_cwd(cwd.clone());
        }
        if !self.config.env.is_empty() {
            spec = spec.with_env(&self.config.env);
        }
        spec
    }

    /// Spawns the agent and starts its frame-reading task.
    async fn open_connection(&self) -> ProviderResult<Arc<AgentConnection>> {
        let transport = StdioTransport::spawn(self.config.driver_kind, &self.spawn_spec()).await?;
        let shared = Arc::new(AgentShared {
            label: self.config.provider_instance_id.clone(),
            driver_kind: self.config.driver_kind,
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            pending: StdMutex::new(BTreeMap::new()),
            sessions: StdMutex::new(BTreeMap::new()),
            permissions: StdMutex::new(BTreeMap::new()),
            protocol_version: StdMutex::new(None),
            models: StdMutex::new(Vec::new()),
        });
        tokio::spawn(run_reader(Arc::clone(&shared), Arc::clone(&transport)));
        Ok(Arc::new(AgentConnection { shared, transport }))
    }

    /// Returns the live connection, spawning and initializing the agent once.
    async fn connect(&self) -> ProviderResult<Arc<AgentConnection>> {
        let mut guard = self.connection.lock().await;
        let existing = guard
            .as_ref()
            .filter(|connection| !connection.shared.is_closed())
            .map(Arc::clone);
        if let Some(existing) = existing {
            return Ok(existing);
        }
        *guard = None;
        let connection = self.open_connection().await?;
        if let Err(error) = self.initialize_on(&connection).await {
            let _ = connection.close("initialize failed").await;
            return Err(error);
        }
        *guard = Some(Arc::clone(&connection));
        Ok(connection)
    }

    /// Sends one JSON-RPC request and awaits its correlated response.
    async fn request_on(
        &self,
        connection: &Arc<AgentConnection>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> ProviderResult<Value> {
        let id = JsonRpcId::Number(connection.shared.next_id.fetch_add(1, Ordering::SeqCst) as i64);
        let (sender, receiver) = oneshot::channel();
        connection.shared.lock_pending()?.insert(id.key(), sender);
        let frame = encode_request(&id, method, params)?;
        if let Err(error) = connection.transport.write_line(&frame).await {
            if let Ok(mut pending) = connection.shared.pending.lock() {
                let _ = pending.remove(&id.key());
            }
            return Err(error);
        }
        match tokio::time::timeout(timeout, receiver).await {
            Ok(Ok(response)) => expect_result(&response, &self.config.provider_instance_id, method),
            Ok(Err(_)) => Err(self.protocol_error(format!(
                "ACP agent closed the connection before answering {method}"
            ))),
            Err(_) => {
                if let Ok(mut pending) = connection.shared.pending.lock() {
                    let _ = pending.remove(&id.key());
                }
                Err(ProviderError::Timeout(format!("ACP {method} response")))
            }
        }
    }

    /// Sends one JSON-RPC notification to the agent.
    async fn notify_on(
        &self,
        connection: &Arc<AgentConnection>,
        method: &str,
        params: Value,
    ) -> ProviderResult<()> {
        let frame = encode_notification(method, params)?;
        connection.transport.write_line(&frame).await
    }

    /// Negotiates the ACP generation, retrying at v1 when v2 is rejected.
    async fn initialize_on(&self, connection: &Arc<AgentConnection>) -> ProviderResult<u32> {
        let mut attempted = self.config.initial_protocol_version();
        loop {
            let params = initialize_params(
                attempted,
                &self.config.client_name,
                env!("CARGO_PKG_VERSION"),
            );
            match self
                .request_on(connection, METHOD_INITIALIZE, params, HANDSHAKE_TIMEOUT)
                .await
            {
                Ok(result) => {
                    let version = negotiate_protocol_version(attempted, &result);
                    connection.shared.set_protocol_version(version)?;
                    connection.shared.set_models(models_from(&result))?;
                    tracing::debug!(
                        target: "rom_providers::acp",
                        label = %self.config.provider_instance_id,
                        "negotiated ACP v{version} from a v{attempted} request"
                    );
                    return Ok(version);
                }
                Err(error) => match next_protocol_version(attempted) {
                    Some(fallback) => {
                        tracing::debug!(
                            target: "rom_providers::acp",
                            label = %self.config.provider_instance_id,
                            "ACP v{attempted} initialize was rejected, retrying v{fallback}: {error}"
                        );
                        attempted = fallback;
                    }
                    None => return Err(error),
                },
            }
        }
    }

    /// Creates or resumes one provider session and registers its event routing.
    async fn open_session_on(
        &self,
        connection: &Arc<AgentConnection>,
        request: &SessionStartRequest,
    ) -> ProviderResult<(Option<String>, Value)> {
        match request.resume_provider_session_id.as_ref() {
            Some(external_session_id) => {
                let result = self
                    .request_on(
                        connection,
                        METHOD_SESSION_LOAD,
                        session_load_params(
                            external_session_id,
                            &request.cwd,
                            &request.mcp_servers,
                        ),
                        CONTROL_TIMEOUT,
                    )
                    .await?;
                Ok((Some(external_session_id.clone()), result))
            }
            None => {
                let result = self
                    .request_on(
                        connection,
                        METHOD_SESSION_NEW,
                        session_new_params(&request.cwd, &request.mcp_servers),
                        CONTROL_TIMEOUT,
                    )
                    .await?;
                let external_session_id = result
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                Ok((external_session_id, result))
            }
        }
    }
}

#[async_trait]
impl ProviderAdapter for AcpProviderAdapter {
    fn provider_instance_id(&self) -> &str {
        &self.config.provider_instance_id
    }

    fn driver_kind(&self) -> ProviderDriverKind {
        self.config.driver_kind
    }

    async fn probe(&self) -> ProviderResult<ProviderDescriptor> {
        let connection = self.open_connection().await?;
        let outcome = self.initialize_on(&connection).await;
        let models = connection.shared.models();
        let version = connection.shared.protocol_version();
        let _ = connection.close("probe finished").await;
        let negotiated = outcome?;
        Ok(ProviderDescriptor {
            provider_instance_id: self.config.provider_instance_id.clone(),
            driver_kind: self.config.driver_kind,
            display_name: self.config.display_name.clone(),
            available: true,
            executable_path: Some(self.config.program.clone()),
            version: version.map(|version| version.to_string()),
            capabilities: ProviderCapabilities {
                streaming: true,
                tool_calls: true,
                mcp_stdio_bridge: true,
                session_resume: true,
                session_list: true,
                slash_commands: true,
                permission_arbitration: true,
                images: false,
                supports_acp_v2: negotiated >= 2,
            },
            runtime_modes: vec![
                RuntimeMode::ApprovalRequired,
                RuntimeMode::AutoAcceptEdits,
                RuntimeMode::Auto,
                RuntimeMode::FullAccess,
            ],
            models,
            constraints: Vec::new(),
        })
    }

    async fn start_session(
        &self,
        request: SessionStartRequest,
        events: mpsc::Sender<ProviderEvent>,
    ) -> ProviderResult<ProviderSessionHandle> {
        let connection = self.connect().await?;
        // Register first so `session/update` frames emitted during creation route.
        let _ = connection.shared.lock_sessions()?.insert(
            request.session_id.clone(),
            SessionState {
                events,
                runtime_mode: request.runtime_mode,
                external_session_id: request.resume_provider_session_id.clone(),
                active_turn: None,
                models: Vec::new(),
                modes: Vec::new(),
            },
        );
        let outcome = self.open_session_on(&connection, &request).await;
        let (external_session_id, result) = match outcome {
            Ok(value) => value,
            Err(error) => {
                if let Ok(mut sessions) = connection.shared.lock_sessions() {
                    let _ = sessions.remove(&request.session_id);
                }
                return Err(error);
            }
        };
        let models = models_from(&result);
        let modes = modes_from(&result);
        {
            let mut sessions = connection.shared.lock_sessions()?;
            if let Some(state) = sessions.get_mut(&request.session_id) {
                state.external_session_id = external_session_id.clone();
                state.models = models;
                state.modes = modes;
            }
        }
        let active_model = request
            .model
            .clone()
            .or_else(|| current_model_id_from(&result));
        let sender = connection
            .shared
            .event_sender(&request.session_id)
            .ok_or_else(|| ProviderError::SessionNotFound(request.session_id.clone()))?;
        send_event(
            &sender,
            ProviderEvent::SessionStarted {
                session_id: request.session_id.clone(),
                external_session_id: external_session_id.clone(),
                protocol_version: connection
                    .shared
                    .protocol_version()
                    .map(|version| version.to_string()),
            },
        )
        .await;
        let commands = available_commands_from(&result);
        if !commands.is_empty() {
            send_event(&sender, ProviderEvent::SlashCommandsDiscovered { commands }).await;
        }
        Ok(ProviderSessionHandle {
            session_id: request.session_id,
            provider_instance_id: self.config.provider_instance_id.clone(),
            external_session_id,
            active_model,
        })
    }

    async fn run_turn(
        &self,
        request: TurnRequest,
        events: mpsc::Sender<ProviderEvent>,
    ) -> ProviderResult<()> {
        let connection = self.connect().await?;
        // The newest sink receives this turn's stream, including session updates.
        connection
            .shared
            .set_events(&request.session_id, events.clone())?;
        let external_session_id = connection
            .shared
            .external_session_id(&request.session_id)
            .unwrap_or_else(|| request.session_id.clone());
        let turn_id = request.turn_id.clone();
        connection
            .shared
            .set_active_turn(&request.session_id, Some(turn_id.clone()))?;
        send_event(
            &events,
            ProviderEvent::TurnStarted {
                turn_id: turn_id.clone(),
                model: request.model.clone(),
            },
        )
        .await;
        let outcome = self
            .request_on(
                &connection,
                METHOD_SESSION_PROMPT,
                session_prompt_params(&external_session_id, &request.prompt),
                TURN_TIMEOUT,
            )
            .await;
        let _ = connection.shared.set_active_turn(&request.session_id, None);
        match outcome {
            Ok(result) => {
                send_event(
                    &events,
                    ProviderEvent::TurnCompleted {
                        turn_id,
                        stop_reason: result
                            .get("stopReason")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        usage: token_usage_from(&result),
                    },
                )
                .await;
                Ok(())
            }
            Err(error) => {
                let (message, recoverable) = classify_acp_error(&error);
                send_event(
                    &events,
                    ProviderEvent::TurnFailed {
                        turn_id,
                        message,
                        recoverable,
                    },
                )
                .await;
                Err(error)
            }
        }
    }

    async fn respond_permission(
        &self,
        session_id: &str,
        decision: PermissionDecision,
    ) -> ProviderResult<()> {
        let connection = self.connect().await?;
        let pending = {
            let mut permissions = connection.shared.lock_permissions()?;
            let owned_by_session = permissions
                .get(&decision.request_id)
                .map(|pending| pending.session_id == session_id);
            match owned_by_session {
                Some(true) => permissions.remove(&decision.request_id),
                Some(false) => {
                    return Err(ProviderError::PermissionDenied {
                        provider: self.config.provider_instance_id.clone(),
                        message: format!(
                            "permission request {} belongs to another session",
                            decision.request_id
                        ),
                    });
                }
                None => {
                    return Err(ProviderError::InvalidRequest(format!(
                        "unknown permission request {}",
                        decision.request_id
                    )));
                }
            }
        };
        let Some(pending) = pending else {
            return Err(ProviderError::InvalidRequest(format!(
                "unknown permission request {}",
                decision.request_id
            )));
        };
        let prefer_always = decision.scope.as_deref() == Some("always");
        let option_id = select_permission_option(&pending.options, decision.allow, prefer_always);
        let result = permission_outcome(
            decision.allow,
            option_id.as_deref(),
            decision.reason.as_deref(),
        );
        let frame = encode_response(&pending.jsonrpc_id, result)?;
        connection.transport.write_line(&frame).await
    }

    async fn interrupt_turn(&self, session_id: &str, turn_id: &str) -> ProviderResult<()> {
        let connection = self.connect().await?;
        let external_session_id = connection
            .shared
            .external_session_id(session_id)
            .unwrap_or_else(|| session_id.to_string());
        self.notify_on(
            &connection,
            METHOD_SESSION_CANCEL,
            session_cancel_params(&external_session_id),
        )
        .await?;
        let _ = connection.shared.set_active_turn(session_id, None);
        connection
            .shared
            .emit(
                session_id,
                ProviderEvent::TurnInterrupted {
                    turn_id: turn_id.to_string(),
                },
            )
            .await;
        Ok(())
    }

    async fn close_session(&self, session_id: &str) -> ProviderResult<()> {
        let mut guard = self.connection.lock().await;
        let Some(connection) = guard.as_ref().map(Arc::clone) else {
            return Ok(());
        };
        let state = {
            let mut sessions = connection.shared.lock_sessions()?;
            sessions.remove(session_id)
        };
        let Some(state) = state else {
            return Ok(());
        };
        if let Some(external_session_id) = state.external_session_id.as_ref()
            && let Ok(frame) = encode_notification(
                METHOD_SESSION_CLOSE,
                session_cancel_params(external_session_id),
            )
            && let Err(error) = connection.transport.write_line(&frame).await
        {
            tracing::debug!(
                target: "rom_providers::acp",
                label = %self.config.provider_instance_id,
                "failed to notify the agent about the session close: {error}"
            );
        }
        send_event(
            &state.events,
            ProviderEvent::SessionClosed {
                session_id: session_id.to_string(),
                reason: None,
            },
        )
        .await;
        let remaining = connection.shared.lock_sessions()?.len();
        if remaining == 0 {
            let _ = connection.close("last session closed").await;
            *guard = None;
        }
        Ok(())
    }

    async fn list_sessions(
        &self,
        cwd: Option<&PathBuf>,
    ) -> ProviderResult<Vec<ExternalSessionSummary>> {
        let connection = self.connect().await?;
        let result = self
            .request_on(
                &connection,
                METHOD_SESSION_LIST,
                session_list_params(cwd.map(PathBuf::as_path)),
                CONTROL_TIMEOUT,
            )
            .await?;
        let entries = result
            .get("sessions")
            .and_then(Value::as_array)
            .or_else(|| result.as_array());
        Ok(entries
            .map(|entries| entries.iter().filter_map(session_summary).collect())
            .unwrap_or_default())
    }
}

fn session_summary(entry: &Value) -> Option<ExternalSessionSummary> {
    let external_session_id = entry
        .get("sessionId")
        .and_then(Value::as_str)
        .or_else(|| entry.get("id").and_then(Value::as_str))?
        .to_string();
    Some(ExternalSessionSummary {
        external_session_id,
        title: entry
            .get("title")
            .and_then(Value::as_str)
            .map(str::to_string),
        cwd: entry.get("cwd").and_then(Value::as_str).map(PathBuf::from),
        updated_at: entry
            .get("updatedAt")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

/// Background reader: demultiplexes every inbound agent frame.
async fn run_reader(shared: Arc<AgentShared>, transport: Arc<StdioTransport>) {
    loop {
        match transport.read_frame().await {
            Ok(Some(frame)) => {
                if let Err(error) = handle_agent_frame(&shared, &transport, &frame).await {
                    tracing::debug!(
                        target: "rom_providers::acp",
                        label = %shared.label,
                        "failed to handle an agent frame: {error}"
                    );
                }
            }
            Ok(None) => break,
            Err(error) => {
                tracing::debug!(
                    target: "rom_providers::acp",
                    label = %shared.label,
                    "agent stream errored: {error}"
                );
                break;
            }
        }
    }
    shared.fail_all("ACP agent stream closed").await;
}

async fn handle_agent_frame(
    shared: &Arc<AgentShared>,
    transport: &Arc<StdioTransport>,
    frame: &Value,
) -> ProviderResult<()> {
    let Some(message) = classify_value(frame) else {
        tracing::debug!(
            target: "rom_providers::acp",
            label = %shared.label,
            "ignoring an unrecognized agent frame: {frame}"
        );
        return Ok(());
    };
    match message {
        JsonRpcMessage::Response(response) => {
            let key = response.id.key();
            let sender = shared.lock_pending()?.remove(&key);
            match sender {
                Some(sender) => {
                    let _ = sender.send(response);
                }
                None => tracing::debug!(
                    target: "rom_providers::acp",
                    label = %shared.label,
                    "ignoring an unsolicited response {key}"
                ),
            }
            Ok(())
        }
        JsonRpcMessage::Notification(notification) => {
            handle_notification(shared, frame, &notification.method, &notification.params).await;
            Ok(())
        }
        JsonRpcMessage::Request(request) => handle_agent_request(shared, transport, &request).await,
    }
}

async fn handle_notification(
    shared: &Arc<AgentShared>,
    frame: &Value,
    method: &str,
    params: &Value,
) {
    if method == SESSION_RETRYING_METHOD {
        let attempt = params.get("attempt").and_then(Value::as_u64);
        let delay_ms = params
            .get("delayMs")
            .or_else(|| params.get("retryAfterMs"))
            .and_then(Value::as_u64);
        let reason = params
            .get("reason")
            .or_else(|| params.get("message"))
            .and_then(Value::as_str);
        tracing::warn!(
            target: "rom_providers::acp",
            label = %shared.label,
            attempt = ?attempt,
            delay_ms = ?delay_ms,
            reason = ?reason,
            "ACP agent reported transient upstream retry"
        );
        return;
    }
    if method != SESSION_UPDATE_METHOD {
        tracing::debug!(
            target: "rom_providers::acp",
            label = %shared.label,
            "ignoring agent notification {method}"
        );
        return;
    }
    let Some(session_id) = shared.resolve_session_id(params) else {
        tracing::debug!(
            target: "rom_providers::acp",
            label = %shared.label,
            "cannot attribute a session/update frame to a session"
        );
        return;
    };
    let turn_id = shared.active_turn(&session_id).unwrap_or_default();
    match session_update_events(shared.driver_kind, frame, &turn_id) {
        Ok(events) => {
            for event in events {
                shared.emit(&session_id, event).await;
            }
        }
        Err(error) => tracing::debug!(
            target: "rom_providers::acp",
            label = %shared.label,
            "failed to map a session/update frame: {error}"
        ),
    }
}

async fn handle_agent_request(
    shared: &Arc<AgentShared>,
    transport: &Arc<StdioTransport>,
    request: &JsonRpcRequest,
) -> ProviderResult<()> {
    if request.method == REQUEST_PERMISSION_METHOD {
        return handle_permission_request(shared, transport, request).await;
    }
    // Filesystem and terminal access are never granted, so refuse explicitly.
    let frame = encode_error(
        &request.id,
        METHOD_NOT_FOUND,
        &format!("romulus does not implement {}", request.method),
    )?;
    transport.write_line(&frame).await
}

async fn handle_permission_request(
    shared: &Arc<AgentShared>,
    transport: &Arc<StdioTransport>,
    request: &JsonRpcRequest,
) -> ProviderResult<()> {
    let params = &request.params;
    let Some(session_id) = shared.resolve_session_id(params) else {
        let denial = permission_outcome(false, None, Some("no active romulus session"));
        transport
            .write_line(&encode_response(&request.id, denial)?)
            .await?;
        return Ok(());
    };
    let runtime_mode = shared
        .runtime_mode(&session_id)
        .unwrap_or(RuntimeMode::ApprovalRequired);
    let action = params
        .get("toolCall")
        .and_then(|tool_call| tool_call.get("title"))
        .and_then(Value::as_str)
        .or_else(|| params.get("title").and_then(Value::as_str))
        .unwrap_or("tool_call")
        .to_string();
    let options = params.get("options").cloned().unwrap_or(Value::Null);
    if auto_approves(runtime_mode, &action) {
        let option_id =
            select_permission_option(&options, true, runtime_mode == RuntimeMode::FullAccess);
        let granted = permission_outcome(true, option_id.as_deref(), None);
        transport
            .write_line(&encode_response(&request.id, granted)?)
            .await?;
        tracing::debug!(
            target: "rom_providers::acp",
            label = %shared.label,
            "auto-approved {action} under {runtime_mode:?}"
        );
        return Ok(());
    }
    let request_id = match &request.id {
        JsonRpcId::Number(number) => number.to_string(),
        JsonRpcId::Text(text) => text.clone(),
    };
    let _ = shared.lock_permissions()?.insert(
        request_id.clone(),
        PendingPermission {
            jsonrpc_id: request.id.clone(),
            options,
            session_id: session_id.clone(),
        },
    );
    let turn_id = shared.active_turn(&session_id).unwrap_or_default();
    let summary = params
        .get("reason")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| Some(action.clone()));
    shared
        .emit(
            &session_id,
            ProviderEvent::PermissionRequested {
                turn_id,
                request_id,
                summary,
                action,
                details: params.clone(),
            },
        )
        .await;
    Ok(())
}
