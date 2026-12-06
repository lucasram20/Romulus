use std::collections::BTreeMap;
use std::path::PathBuf;

use async_trait::async_trait;
use rom_protocol::metrics::TurnTokenUsage;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::error::ProviderResult;

/// Canonical provider driver identifiers matching Milestone 1 contracts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderDriverKind {
    AcpRegistry,
    AcpLocal,
    Claude,
    Codex,
    Cursor,
    OpenCode,
    Grok,
    Antigravity,
    Kiro,
    Pi,
    Muse,
    Fx,
    Replay,
}

impl ProviderDriverKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AcpRegistry => "acpRegistry",
            Self::AcpLocal => "acpLocal",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::OpenCode => "opencode",
            Self::Grok => "grok",
            Self::Antigravity => "antigravity",
            Self::Kiro => "kiro",
            Self::Pi => "pi",
            Self::Muse => "muse",
            Self::Fx => "fx",
            Self::Replay => "replay",
        }
    }
}

/// Runtime permission/approval posture requested for a turn or session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeMode {
    ApprovalRequired,
    #[default]
    AutoAcceptEdits,
    Auto,
    FullAccess,
}

/// Model option metadata exposed to UI & MCP `orchestrator_capabilities`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOptionSpec {
    pub id: String,
    pub values: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

/// Descriptor for one model exposed by a provider adapter.
///
/// Limit fields come from the live provider when it reports them, otherwise from the offline
/// model manifest (see [`crate::manifest::ModelContextLimits`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderModelInfo {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<ModelOptionSpec>,
    #[serde(default)]
    pub supports_images: bool,
    #[serde(default)]
    pub supports_streaming: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    /// True when output tokens count against the context window instead of a separate budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_output_budget: Option<bool>,
}

/// Capability flags declared by a provider adapter.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCapabilities {
    pub streaming: bool,
    pub tool_calls: bool,
    pub mcp_stdio_bridge: bool,
    pub session_resume: bool,
    pub session_list: bool,
    pub slash_commands: bool,
    pub permission_arbitration: bool,
    pub images: bool,
    pub supports_acp_v2: bool,
}

/// Static + probed status descriptor for a provider instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderDescriptor {
    pub provider_instance_id: String,
    pub driver_kind: ProviderDriverKind,
    pub display_name: String,
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executable_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default)]
    pub capabilities: ProviderCapabilities,
    #[serde(default)]
    pub runtime_modes: Vec<RuntimeMode>,
    #[serde(default)]
    pub models: Vec<ProviderModelInfo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraints: Vec<String>,
}

/// MCP server injection descriptor passed into provider sessions (`rom-mcp` bridge).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpBridgeInjection {
    pub server_name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_url: Option<String>,
}

/// Configuration for opening or resuming a provider session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStartRequest {
    pub session_id: String,
    pub thread_id: String,
    pub cwd: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default)]
    pub runtime_mode: RuntimeMode,
    #[serde(default)]
    pub options: BTreeMap<String, String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub mcp_servers: Vec<McpBridgeInjection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_provider_session_id: Option<String>,
}

/// Handle returned once a provider session has initialized.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSessionHandle {
    pub session_id: String,
    pub provider_instance_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_model: Option<String>,
}

/// Prompt input submitted for a single turn inside an active session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnRequest {
    pub session_id: String,
    pub turn_id: String,
    pub prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default)]
    pub options: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<TurnAttachment>,
}

/// Attachment reference included with a user turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnAttachment {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_path: Option<PathBuf>,
}

/// User/policy resolution for a provider permission request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionDecision {
    pub request_id: String,
    pub allow: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Token & cost accounting reported by a provider at turn boundaries.
///
/// Drivers normalize to one convention: `input_tokens` includes cache reads and cache writes,
/// and `output_tokens` includes reasoning tokens.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
}

impl TokenUsage {
    /// Converts the provider counters into the `TurnTokenUsage` wire shape.
    pub fn to_turn_token_usage(&self) -> TurnTokenUsage {
        TurnTokenUsage {
            cached_input_tokens: (self.cache_read_tokens > 0).then_some(self.cache_read_tokens),
            cache_creation_tokens: (self.cache_write_tokens > 0).then_some(self.cache_write_tokens),
            reasoning_tokens: self.reasoning_tokens,
            ..TurnTokenUsage::complete(self.input_tokens, self.output_tokens)
        }
    }
}

/// Normalized streaming event emitted by every `ProviderAdapter`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ProviderEvent {
    SessionStarted {
        session_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        external_session_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        protocol_version: Option<String>,
    },
    TurnStarted {
        turn_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    TextDelta {
        turn_id: String,
        text: String,
    },
    ThinkingDelta {
        turn_id: String,
        text: String,
    },
    ToolCallStarted {
        turn_id: String,
        call_id: String,
        tool_name: String,
        arguments: Value,
    },
    ToolCallUpdated {
        turn_id: String,
        call_id: String,
        status: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        output: Option<Value>,
    },
    ToolCallCompleted {
        turn_id: String,
        call_id: String,
        success: bool,
        output: Value,
    },
    PermissionRequested {
        turn_id: String,
        request_id: String,
        action: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        details: Value,
    },
    SlashCommandsDiscovered {
        commands: Vec<String>,
    },
    /// Live context-window occupancy: `used` tokens out of a `size`-token window.
    ContextUsage {
        turn_id: String,
        used: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        size: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        max_output: Option<u64>,
    },
    TurnCompleted {
        turn_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        stop_reason: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        usage: Option<TokenUsage>,
    },
    TurnFailed {
        turn_id: String,
        message: String,
        #[serde(default)]
        recoverable: bool,
    },
    TurnInterrupted {
        turn_id: String,
    },
    SessionClosed {
        session_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

/// Summary record for external/resumable sessions discovered by a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSessionSummary {
    pub external_session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

/// Uniform asynchronous provider adapter trait implemented by ACP v1/v2, Replay, and all direct drivers.
#[async_trait]
pub trait ProviderAdapter: Send + Sync {
    fn provider_instance_id(&self) -> &str;
    fn driver_kind(&self) -> ProviderDriverKind;

    /// Probes local installation/capabilities without making unexpected telemetry requests.
    async fn probe(&self) -> ProviderResult<ProviderDescriptor>;

    /// Starts or resumes a provider session, emitting normalized events to `events`.
    async fn start_session(
        &self,
        request: SessionStartRequest,
        events: mpsc::Sender<ProviderEvent>,
    ) -> ProviderResult<ProviderSessionHandle>;

    /// Executes one prompt turn on an active session, streaming events to `events`.
    async fn run_turn(
        &self,
        request: TurnRequest,
        events: mpsc::Sender<ProviderEvent>,
    ) -> ProviderResult<()>;

    /// Resolves a pending permission prompt emitted via `ProviderEvent::PermissionRequested`.
    async fn respond_permission(
        &self,
        session_id: &str,
        decision: PermissionDecision,
    ) -> ProviderResult<()>;

    /// Interrupts the currently running turn inside a session without destroying the session.
    async fn interrupt_turn(&self, session_id: &str, turn_id: &str) -> ProviderResult<()>;

    /// Closes a session and cleanly terminates only its exact spawned child process (if any).
    async fn close_session(&self, session_id: &str) -> ProviderResult<()>;

    /// Lists external/importable sessions when supported by the provider.
    async fn list_sessions(
        &self,
        _cwd: Option<&PathBuf>,
    ) -> ProviderResult<Vec<ExternalSessionSummary>> {
        Ok(Vec::new())
    }
}
