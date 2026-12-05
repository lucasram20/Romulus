//! Wire-accurate DTOs for the high-traffic `WsRpcGroup` domains that Phases 2 and 3 build on.
//!
//! Every struct mirrors a schema in `packages/contracts/src/` field for field, keyed the way the
//! Effect serializer puts it on the wire: `#[serde(rename_all = "camelCase")]`, `null` for a
//! contract's `Schema.NullOr`, and an omitted key for a contract's `Schema.optional`. Decoding is
//! always forward compatible, because unknown keys are ignored.
//!
//! Two deliberate boundaries keep this module small:
//!
//! - Deeply nested, separately owned trees (settings, keybindings, providers, observability,
//!   attachment payloads) stay [`serde_json::Value`]. Their Rust models belong to the settings,
//!   provider-registry, and observability crates, and duplicating them here would create a second
//!   source of truth for one wire shape.
//! - `OrchestrationDispatchCommand` types the `type`, `commandId`, and `threadId` that every
//!   command carries and keeps the remaining command-specific keys in `fields`, so a dispatcher can
//!   match on the command kind while all 64 command payloads still roundtrip unchanged.

use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

/// Deserializes a contract `Schema.optional(Schema.NullOr(T))` field.
///
/// Serde folds a present `null` into the outer `None`, so this restores the three wire states the
/// contract distinguishes: an absent key decodes to `None`, an explicit `null` to `Some(None)`, and
/// a value to `Some(Some(value))`. Without it, a `null` would re-encode as an absent key.
fn deserialize_optional_null_as_some<'de, D, T>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// The model a thread, project, or scheduled task runs with (`modelSelection.ts`).
///
/// `options` stays a [`serde_json::Value`] because the contract accepts both an object map and an
/// array of option selections on input and always emits an object map on output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSelection {
    /// Provider instance the model belongs to.
    pub instance_id: String,
    /// Model identifier the provider understands.
    pub model: String,
    /// Provider option selections; absent means the provider's defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Value>,
}

/// How much authority an agent turn has (`providerPolicy.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeMode {
    /// Every action needs approval.
    ApprovalRequired,
    /// Edits are accepted automatically, everything else needs approval.
    AutoAcceptEdits,
    /// The provider decides what needs approval.
    Auto,
    /// No approvals at all.
    FullAccess,
}

/// Whether a provider turn plans or acts (`providerPolicy.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderInteractionMode {
    /// The provider may take actions.
    Default,
    /// The provider writes a plan first.
    Plan,
}

/// Who caused a write (`OrchestrationV2Actor` in `orchestrationV2.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OrchestrationActor {
    /// A person.
    User,
    /// An agent.
    Agent,
    /// The server itself.
    System,
}

/// Which surface asked for a write (`OrchestrationV2CreationSource`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OrchestrationCreationSource {
    /// The web client.
    Web,
    /// The mobile client.
    Mobile,
    /// An MCP client.
    Mcp,
    /// A provider.
    Provider,
    /// The server.
    Server,
}

/// The platform an environment runs on (`ExecutionEnvironmentPlatform`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionEnvironmentPlatform {
    /// Operating system.
    pub os: String,
    /// CPU architecture.
    pub arch: String,
    /// Machine kind, such as `server` or `desktop`, when a newer server reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<String>,
}

/// Identity and capabilities of the environment a client just connected to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionEnvironmentDescriptor {
    /// Stable environment id.
    pub environment_id: String,
    /// Name the user sees for this environment.
    pub label: String,
    /// Host platform.
    pub platform: ExecutionEnvironmentPlatform,
    /// Server version string.
    pub server_version: String,
    /// Orchestration protocol version the server speaks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orchestration_protocol_version: Option<u32>,
    /// Highest database migration the server holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database_migration: Option<u32>,
    /// Capability flags; kept open so newer servers can advertise more.
    #[serde(default)]
    pub capabilities: Value,
}

/// How this environment authenticates clients (`ServerAuthDescriptor` in `auth.ts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerAuthDescriptor {
    /// Auth policy the environment runs under, such as `desktop-managed-local`.
    pub policy: String,
    /// Ways a client may bootstrap a session.
    pub bootstrap_methods: Vec<String>,
    /// Ways a client may present a session.
    pub session_methods: Vec<String>,
    /// Cookie that carries a browser session.
    pub session_cookie_name: String,
    /// Scope that authorizes a self-update, when a newer server reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_update_scope: Option<String>,
}

/// The `server.getConfig` and `subscribeServerConfig` snapshot (`ServerConfig` in `server.ts`).
///
/// Settings, keybindings, provider descriptors, config issues, and observability stay
/// [`serde_json::Value`] on purpose: each is a large schema with its own Rust owner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerConfigSnapshot {
    /// Identity and capabilities of this environment.
    pub environment: ExecutionEnvironmentDescriptor,
    /// How clients authenticate here.
    pub auth: ServerAuthDescriptor,
    /// Server process working directory.
    pub cwd: String,
    /// The machine's own name, which file URIs from its shells may carry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
    /// Where the keybindings file lives.
    pub keybindings_config_path: String,
    /// Resolved keybindings.
    #[serde(default)]
    pub keybindings: Value,
    /// Configuration problems to surface to the user.
    #[serde(default)]
    pub issues: Vec<Value>,
    /// Configured providers.
    #[serde(default)]
    pub providers: Vec<Value>,
    /// Editors the "open in editor" action offers.
    #[serde(default)]
    pub available_editors: Vec<String>,
    /// Local diagnostics snapshot.
    #[serde(default)]
    pub observability: Value,
    /// Resolved settings.
    #[serde(default)]
    pub settings: Value,
    /// Remote open targets, when advertised.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_open_targets: Option<Vec<String>>,
    /// Addresses this environment may answer on. Hints only; each still has to be verified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_endpoints: Option<Vec<Value>>,
    /// The administrator policy summary, when a policy file manages this environment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_policy: Option<Value>,
    /// The shell resumes with a completion marker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_resume_completion_marker: Option<bool>,
    /// Snapshots may omit idle subagent children.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_thread_families: Option<bool>,
    /// Snapshots may omit older settled threads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_older_settled: Option<bool>,
    /// The shell can reveal a path in the OS file manager.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_reveal_in_file_manager: Option<bool>,
    /// How the shell reveals in the file manager.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_reveal_in_file_manager_kind: Option<String>,
    /// Thread resumes with a completion marker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_resume_completion_marker: Option<bool>,
    /// Thread snapshots page their windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_snapshot_pagination: Option<bool>,
    /// Thread find is available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_find: Option<bool>,
    /// Thread find streams results progressively.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_find_progressive: Option<bool>,
    /// Settings patches may carry `secretProviders`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_provider_settings: Option<bool>,
    /// Secret settings may point at a secret provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_references: Option<bool>,
    /// Secret requests may be answered with a provider reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_request_references: Option<bool>,
    /// Root used for scratch workspaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scratch_workspace_root: Option<String>,
    /// Root used for new projects.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_projects_root: Option<String>,
    /// Feature flags the server enables.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_flags: Option<Value>,
    /// The latest event-loop stall long enough to notice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_loop_stall: Option<Value>,
    /// The host's clock when it built the config, so clients can absorb clock skew.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_time: Option<String>,
}

/// Where a project's threads run by default (`ThreadEnvMode` in `environment.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThreadEnvMode {
    /// In the project checkout.
    Local,
    /// In a worktree.
    Worktree,
}

/// The icon a project script shows (`ProjectScriptIcon`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectScriptIcon {
    /// Run.
    Play,
    /// Tests.
    Test,
    /// Linting.
    Lint,
    /// Configuration.
    Configure,
    /// Build.
    Build,
    /// Debug.
    Debug,
}

/// A script a project offers to run (`ProjectScript`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectScript {
    /// Stable script id.
    pub id: String,
    /// Name the user sees.
    pub name: String,
    /// Shell command.
    pub command: String,
    /// Icon the UI shows.
    pub icon: ProjectScriptIcon,
    /// Run when a worktree is created.
    #[serde(default)]
    pub run_on_worktree_create: bool,
    /// Run when the thread settles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_on_settle: Option<bool>,
    /// Stop the script when the thread settles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_on_settle: Option<bool>,
    /// Run without blocking the thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#async: Option<bool>,
    /// Preview URL to open when the script starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_url: Option<String>,
    /// Open the preview automatically.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_open_preview: Option<bool>,
}

/// A folder a project works in besides its home folder (`ProjectTrackedFolder`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTrackedFolder {
    /// Absolute path, meaningful only on the project's own environment.
    pub path: String,
    /// Display name.
    pub name: String,
    /// The server found this repository inside the project folder and keeps it in step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discovered: Option<bool>,
}

/// A project row as the shell and the project lists read it (`Project` in `project.ts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    /// Stable project id.
    pub id: String,
    /// Title the user sees.
    pub title: String,
    /// Absolute workspace root.
    pub workspace_root: String,
    /// Git identity, when the project is a repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository_identity: Option<Value>,
    /// Favicon path, when the project has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favicon_path: Option<String>,
    /// Uploaded project icon, when the user chose one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_icon: Option<Value>,
    /// Model selection new threads start from.
    #[serde(default)]
    pub default_model_selection: Option<ModelSelection>,
    /// Environment new threads start in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_thread_env_mode: Option<ThreadEnvMode>,
    /// Whether background sync may pull.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_pull: Option<bool>,
    /// Scripts the project offers.
    #[serde(default)]
    pub scripts: Vec<ProjectScript>,
    /// Extra folders the project works in; absent means a single-folder project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracked_folders: Option<Vec<ProjectTrackedFolder>>,
    /// When the user pinned the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_at: Option<String>,
    /// When the user archived the project.
    ///
    /// The contract is `Schema.optional(Schema.NullOr(...))`, where an absent key and an explicit
    /// `null` are different wire values, so the outer option omits the key and the inner writes it.
    #[serde(
        default,
        deserialize_with = "deserialize_optional_null_as_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub archived_at: Option<Option<String>>,
    /// Creation time.
    pub created_at: String,
    /// Last update time.
    pub updated_at: String,
    /// Soft-delete time.
    #[serde(default)]
    pub deleted_at: Option<String>,
}

/// A thread row as the shell projection reads it (`OrchestrationV2AppThread` in `orchestrationV2.ts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSummary {
    /// Stable thread id.
    pub id: String,
    /// Owning project.
    pub project_id: String,
    /// Title the user sees.
    pub title: String,
    /// Provider instance the thread runs on.
    pub provider_instance_id: String,
    /// Model selection the next turn runs with.
    pub model_selection: ModelSelection,
    /// Authority the next turn has.
    pub runtime_mode: RuntimeMode,
    /// Whether the next turn plans or acts.
    pub interaction_mode: ProviderInteractionMode,
    /// Branch the thread works on.
    #[serde(default)]
    pub branch: Option<String>,
    /// Worktree the thread works in.
    #[serde(default)]
    pub worktree_path: Option<String>,
    /// Provider-native thread currently holding the conversation.
    #[serde(default)]
    pub active_provider_thread_id: Option<String>,
    /// Who created the thread.
    pub created_by: OrchestrationActor,
    /// Which surface created the thread.
    pub creation_source: OrchestrationCreationSource,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Last update time.
    pub updated_at: DateTime<Utc>,
    /// When the user archived the thread.
    #[serde(default)]
    pub archived_at: Option<DateTime<Utc>>,
    /// When the thread settled.
    #[serde(default)]
    pub settled_at: Option<DateTime<Utc>>,
    /// When the thread stopped being settled.
    ///
    /// The contract is `Schema.optional(Schema.NullOr(...))`, where an absent key and an explicit
    /// `null` are different wire values, so the outer option omits the key and the inner writes it.
    #[serde(
        default,
        deserialize_with = "deserialize_optional_null_as_some",
        skip_serializing_if = "Option::is_none"
    )]
    pub unsettled_at: Option<Option<DateTime<Utc>>>,
    /// When the user snoozed the thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed_until: Option<DateTime<Utc>>,
    /// When the user pinned the thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_at: Option<DateTime<Utc>>,
    /// When the user last opened the thread.
    #[serde(default)]
    pub last_visited_at: Option<DateTime<Utc>>,
    /// Tags the user gave the thread.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Soft-delete time.
    #[serde(default)]
    pub deleted_at: Option<DateTime<Utc>>,
}

/// Lifecycle of one provider turn (`OrchestrationV2ProviderTurn.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnStatus {
    /// Accepted, not started.
    Pending,
    /// Running now.
    Running,
    /// Finished normally.
    Completed,
    /// Stopped by the user or the server.
    Interrupted,
    /// Failed.
    Failed,
    /// Cancelled before it started.
    Cancelled,
}

/// One provider turn of a thread (`OrchestrationV2ProviderTurn`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSummary {
    /// Stable turn id.
    pub id: String,
    /// Provider-native thread holding the turn.
    pub provider_thread_id: String,
    /// Execution node the turn belongs to.
    pub node_id: String,
    /// Attempt that produced the turn.
    #[serde(default)]
    pub run_attempt_id: Option<String>,
    /// Provider's own handle for the turn, when it reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_turn_ref: Option<Value>,
    /// Position within the provider thread, starting at 1.
    pub ordinal: i64,
    /// Lifecycle state.
    pub status: TurnStatus,
    /// When the turn started.
    #[serde(default)]
    pub started_at: Option<DateTime<Utc>>,
    /// When the turn finished.
    #[serde(default)]
    pub completed_at: Option<DateTime<Utc>>,
    /// Token usage the provider reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_usage: Option<Value>,
    /// The model the provider reported running the turn's root agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// True when the provider dropped the request before persisting it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_dropped: Option<bool>,
}

/// Lifecycle of one turn item (`OrchestrationV2TurnItemStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnItemStatus {
    /// Placeholder, not started.
    Idle,
    /// Queued.
    Pending,
    /// Running now.
    Running,
    /// Waiting on the user or another agent.
    Waiting,
    /// Finished normally.
    Completed,
    /// Failed.
    Failed,
    /// Cancelled before it started.
    Cancelled,
    /// Stopped after it started.
    Interrupted,
}

/// One row of a thread's transcript (`OrchestrationV2TurnItem`).
///
/// `item_type` keeps the union's own tag, so a row whose payload variant a later phase adds still
/// decodes and re-encodes without loss.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnItemSummary {
    /// The union tag, such as `assistant_message` or `reasoning`.
    #[serde(rename = "type")]
    pub item_type: String,
    /// Stable item id.
    pub id: String,
    /// Owning thread.
    pub thread_id: String,
    /// Run the item belongs to.
    #[serde(default)]
    pub run_id: Option<String>,
    /// Execution node the item belongs to.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Provider-native thread holding the item.
    #[serde(default)]
    pub provider_thread_id: Option<String>,
    /// Provider turn holding the item.
    #[serde(default)]
    pub provider_turn_id: Option<String>,
    /// Provider's own handle for the item.
    #[serde(default)]
    pub native_item_ref: Option<Value>,
    /// Parent item, for nested work.
    #[serde(default)]
    pub parent_item_id: Option<String>,
    /// Position within the thread, starting at 0.
    pub ordinal: i64,
    /// Lifecycle state.
    pub status: TurnItemStatus,
    /// One-line summary the UI shows, when it has one.
    #[serde(default)]
    pub title: Option<String>,
    /// When the item started.
    #[serde(default)]
    pub started_at: Option<DateTime<Utc>>,
    /// When the item finished.
    #[serde(default)]
    pub completed_at: Option<DateTime<Utc>>,
    /// Last update time.
    pub updated_at: DateTime<Utc>,
    /// Collapsed-work cursor, for items the shell collapsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deferred_work: Option<Value>,
    /// Surface a tool call ran on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_surface: Option<String>,
}

/// The `orchestration.dispatchCommand` envelope (`OrchestrationV2Command`).
///
/// The union carries 64 command kinds. This types the fields every command shares and keeps the
/// command-specific keys in `fields`, so one dispatcher can route on `command_type` while every
/// payload still survives a decode/encode roundtrip unchanged.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrchestrationDispatchCommand {
    /// Command kind, such as `thread.stop` or `message.dispatch`.
    #[serde(rename = "type")]
    pub command_type: String,
    /// Idempotency id the server echoes back.
    pub command_id: String,
    /// Thread the command applies to, for the kinds that name one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    /// Command-specific keys.
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

/// A write phase of one logical terminal paste (`TerminalWriteInput` phases).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TerminalWritePhase {
    /// First chunk.
    Start,
    /// Middle chunk.
    Continue,
    /// Last chunk.
    End,
    /// The user abandoned the paste.
    Abort,
}

/// The `terminal.open` payload (`TerminalOpenInput` in `terminal.ts`).
///
/// `env` reads an absent key as an empty map, which is how the server treats it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalOpenInput {
    /// Owning thread.
    pub thread_id: String,
    /// Client-chosen terminal id; the server never allocates one.
    pub terminal_id: String,
    /// Directory the shell starts in.
    pub cwd: String,
    /// Worktree the thread works in, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    /// Initial column count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cols: Option<i64>,
    /// Initial row count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<i64>,
    /// Extra environment variables for the shell.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub env: IndexMap<String, String>,
    /// Provider instance the terminal's agent runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_instance_id: Option<String>,
    /// Stop the terminal when the thread settles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_on_settle: Option<bool>,
}

/// The `terminal.write` payload (`TerminalWriteInput`).
///
/// `data` carries at most 65,536 UTF-16 code units, and with `binary` it carries one byte per code
/// unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalWriteInput {
    /// Owning thread.
    pub thread_id: String,
    /// Terminal to write to.
    pub terminal_id: String,
    /// Bytes or text to write.
    pub data: String,
    /// Phase of a bracketed paste this write belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bracketed_paste: Option<TerminalWritePhase>,
    /// Phase of a plain write this write belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plain_write: Option<TerminalWritePhase>,
    /// `data` is one byte per UTF-16 code unit rather than text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary: Option<bool>,
    /// This write is a renderer's answer to a terminal query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<bool>,
    /// Reject the write if the process that owns the paste has gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_pid: Option<i64>,
}

/// The `terminal.resize` payload (`TerminalResizeInput`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalResizeInput {
    /// Owning thread.
    pub thread_id: String,
    /// Terminal to resize.
    pub terminal_id: String,
    /// Column count.
    pub cols: i64,
    /// Row count.
    pub rows: i64,
}

/// The `vcs.refreshStatus` and `subscribeVcsStatus` payload (`VcsStatusInput` in `git.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VcsStatusInput {
    /// Checkout to read.
    pub cwd: String,
}

/// Branch state of a checkout (`VcsBranchStatus`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VcsBranchStatus {
    /// Current branch, or `null` for a detached HEAD.
    #[serde(default)]
    pub ref_name: Option<String>,
    /// Whether the path is still a repository. Absent from servers that predate the field, where a
    /// removed checkout looks like a detached HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_repo: Option<bool>,
}

/// The file part of an `AssetResource` (`MediaFile.disposition`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaDisposition {
    /// Serve as a download.
    Attachment,
}

/// How an uploaded attachment is served (`AssetResource.attachment.disposition`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AttachmentDisposition {
    /// Serve inline, after the viewer checks the type is safe.
    Inline,
    /// Serve as a download.
    Attachment,
}

/// What an asset URL points at (`AssetResource` in `assets.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum AssetResource {
    /// A file inside a thread's workspace.
    WorkspaceFile {
        /// Owning thread.
        #[serde(rename = "threadId")]
        thread_id: String,
        /// Path relative to the thread's workspace.
        path: String,
    },
    /// A media file inside a thread's workspace.
    MediaFile {
        /// Owning thread.
        #[serde(rename = "threadId")]
        thread_id: String,
        /// Path relative to the thread's workspace.
        path: String,
        /// How to serve the file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        disposition: Option<MediaDisposition>,
        /// Written relative to that host's workspace, so only that host's file is meant.
        #[serde(rename = "hostOnly", default, skip_serializing_if = "Option::is_none")]
        host_only: Option<bool>,
    },
    /// A file under a draft workspace.
    DraftWorkspaceFile {
        /// Workspace root.
        cwd: String,
        /// Path relative to `cwd`.
        path: String,
        /// How to serve the file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        disposition: Option<MediaDisposition>,
    },
    /// An uploaded attachment.
    Attachment {
        /// Attachment id.
        #[serde(rename = "attachmentId")]
        attachment_id: String,
        /// Original file name.
        #[serde(rename = "fileName", default, skip_serializing_if = "Option::is_none")]
        file_name: Option<String>,
        /// Content type.
        #[serde(rename = "mimeType", default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
        /// How to serve the file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        disposition: Option<AttachmentDisposition>,
        /// Render as an MCP app surface.
        #[serde(
            rename = "renderIntent",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        render_intent: Option<String>,
    },
    /// An image a tool call produced.
    ToolOutputImage {
        /// Owning thread.
        #[serde(rename = "threadId")]
        thread_id: String,
        /// Turn item that produced the image.
        #[serde(rename = "itemId")]
        item_id: String,
        /// Index of the image among the item's output.
        index: i64,
    },
    /// A project's favicon.
    ProjectFavicon {
        /// Project workspace root.
        cwd: String,
        /// Cache-key hint; the project projection holds the authoritative path.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// A native application's icon.
    NativeAppIcon {
        /// Application reference.
        app: Value,
    },
    /// An environment theme background.
    EnvironmentThemeBackground {
        /// Theme id.
        #[serde(rename = "themeId")]
        theme_id: String,
    },
    /// Credentialed media a source control host serves.
    GithubMedia {
        /// Checkout whose driver credential fetches the media.
        cwd: String,
        /// Media URL.
        url: String,
        /// The change request's repository, which can differ from the checkout at `cwd`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repository: Option<String>,
    },
}

/// The `assets.createUrl` payload (`AssetCreateUrlInput`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetCreateUrlInput {
    /// What the URL should point at.
    pub resource: AssetResource,
}

/// Image pixel size (`AssetImageDimensions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetImageDimensions {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// The `assets.createUrl` result (`AssetCreateUrlResult`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetCreateUrlResult {
    /// Signed URL relative to the server origin.
    pub relative_url: String,
    /// Milliseconds since the epoch when the signature expires.
    pub expires_at: i64,
    /// Path the asset came from, when the server knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    /// Pixel size, for images.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_dimensions: Option<AssetImageDimensions>,
    /// Changes only when the file's contents or identity change, unlike `relative_url`, which is
    /// re-signed on every mint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_revision: Option<String>,
}

/// Which attachment upload shape a request asks for (`AttachmentCreateUploadUrlInput.type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AttachmentUploadKind {
    /// An image the provider can send.
    Image,
    /// Any other file.
    File,
}

/// The `attachments.createUploadUrl` payload (`AttachmentCreateUploadUrlInput`).
///
/// The contract is a union of an image shape and a file shape; `kind` is the union's optional tag,
/// which the server reads as `image` when it is absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentCreateUploadUrlInput {
    /// Upload shape.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<AttachmentUploadKind>,
    /// Original file name.
    pub name: String,
    /// Content type.
    pub mime_type: String,
    /// Size in bytes.
    pub size_bytes: i64,
}

/// The `attachments.createUploadUrl` result (`AttachmentCreateUploadUrlResult`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentCreateUploadUrlResult {
    /// Attachment the upload will belong to.
    pub attachment_id: String,
    /// Signed upload URL relative to the server origin.
    pub relative_url: String,
    /// Milliseconds since the epoch when the URL expires.
    pub expires_at: i64,
}

/// One repository a workspace strategy should check out (`WorkspaceStrategy.repositories[]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceRepositoryRef {
    /// Absolute path of the repository.
    pub path: String,
}

/// Where a scheduled task's runs work (`OrchestrationV2ThreadLaunchWorkspaceStrategy`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ThreadLaunchWorkspaceStrategy {
    /// Run in the checkout itself.
    Root {
        /// Branch to check out first.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
    },
    /// Run in a worktree that already exists.
    ExistingWorktree {
        /// Absolute worktree path.
        #[serde(rename = "worktreePath")]
        worktree_path: String,
        /// Branch to check out first.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
    },
    /// Create a worktree and run there.
    Worktree {
        /// Ref the new branch starts from.
        #[serde(rename = "baseRef")]
        base_ref: String,
        /// Name for the new branch.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        /// Start from the remote ref rather than the local one.
        #[serde(
            rename = "startFromOrigin",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        start_from_origin: Option<bool>,
        /// Extra repositories to check out alongside.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repositories: Option<Vec<WorkspaceRepositoryRef>>,
    },
}

/// How a webhook body is signed (`ScheduledTaskWebhookSignature.encoding`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WebhookSignatureEncoding {
    /// Lower-case hex digest.
    Hex,
    /// Base64 digest.
    Base64,
}

/// An HMAC-SHA256 check on a webhook body (`ScheduledTaskWebhookSignature`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskWebhookSignature {
    /// Header carrying the signature, such as `x-hub-signature-256`.
    pub header: String,
    /// Digest encoding.
    pub encoding: WebhookSignatureEncoding,
    /// Text before the digest, such as `sha256=`.
    pub prefix: String,
}

/// When a scheduled task runs (`ScheduledTaskSchedule` in `scheduledTask.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ScheduledTaskSchedule {
    /// Every N milliseconds.
    Interval {
        /// Interval length.
        #[serde(rename = "everyMs")]
        every_ms: i64,
    },
    /// At a local time of day.
    FixedTime {
        /// Local time as `HH:MM`.
        #[serde(rename = "timeOfDay")]
        time_of_day: String,
        /// Weekdays, 0 is Sunday. Absent means every day.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        weekdays: Option<Vec<i64>>,
    },
    /// Once, at an instant.
    Once {
        /// ISO date and time with an offset.
        #[serde(rename = "runAt")]
        run_at: String,
    },
    /// On each webhook request.
    Webhook {
        /// Signature check; `null` means the URL token alone authorizes the call.
        #[serde(default)]
        signature: Option<ScheduledTaskWebhookSignature>,
        /// Reject deliveries older than this.
        #[serde(
            rename = "maxDeliveryAgeMinutes",
            default,
            skip_serializing_if = "Option::is_none"
        )]
        max_delivery_age_minutes: Option<i64>,
        /// How repeated deliveries are collapsed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dedupe: Option<Value>,
        /// Which deliveries run the task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filters: Option<Value>,
    },
}

/// What a scheduled task should run (`ScheduledTask` minus its run state).
///
/// This is the create and update shape: `id` is absent when the caller adds a task, and `thread_id`
/// names the thread a run continues, `null` when each run starts its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledTaskSpec {
    /// Existing task, for an edit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Title the user sees.
    pub title: String,
    /// Prompt each run sends.
    pub prompt: String,
    /// Whether the task is armed.
    pub enabled: bool,
    /// When runs start.
    pub schedule: ScheduledTaskSchedule,
    /// Project runs happen in.
    pub project_id: String,
    /// Thread a run continues.
    #[serde(default)]
    pub thread_id: Option<String>,
    /// Where runs go: a new thread, the bound thread, or a fresh session there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_mode: Option<String>,
    /// Folders a run works in.
    pub workspace_strategy: ThreadLaunchWorkspaceStrategy,
    /// Model each run uses.
    pub model_selection: ModelSelection,
    /// Authority each run has.
    pub runtime_mode: RuntimeMode,
    /// Whether each run plans or acts.
    pub interaction_mode: ProviderInteractionMode,
    /// Who created the task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<OrchestrationActor>,
    /// Which surface created the task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creation_source: Option<OrchestrationCreationSource>,
}

/// Access level a peer or MCP client was granted (`AuthMcpClientAccess` in `auth.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum McpClientAccess {
    /// Read threads, change nothing.
    ReadOnly,
    /// Every write needs approval.
    ApprovalRequired,
    /// Edits are accepted automatically.
    AutoAcceptEdits,
    /// The client decides what needs approval.
    Auto,
    /// No approvals at all.
    FullAccess,
}

/// Whether a peer link can be used now (`PeerLinkStatus` in `peerLink.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PeerLinkStatus {
    /// The peer answered.
    Reachable,
    /// The peer did not answer.
    Unreachable,
    /// The link's access expired.
    Expired,
}

/// A link from this environment to another one, as `peerLinks.list` reports it (`PeerLinkSummary`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerLinkSummary {
    /// The peer's environment id.
    pub environment_id: String,
    /// Name the user gave the peer.
    pub label: String,
    /// Addresses the peer was linked at, tried in order.
    pub urls: Vec<String>,
    /// Access this environment was granted there.
    pub access: McpClientAccess,
    /// When the link was made.
    pub linked_at: DateTime<Utc>,
    /// When the link's access expires.
    pub expires_at: DateTime<Utc>,
    /// When the peer last answered.
    #[serde(default)]
    pub last_reached_at: Option<DateTime<Utc>>,
    /// Why the last attempt failed.
    #[serde(default)]
    pub last_error: Option<String>,
    /// Whether the link can be used now.
    pub status: PeerLinkStatus,
}

/// Status of one message a guest proposed (`ThreadGuestMessageStatus` in `guestShare.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GuestMessageStatus {
    /// Waiting for the owner to send or dismiss it.
    Pending,
    /// Sent into the thread.
    Sent,
    /// Dismissed by the owner.
    Dismissed,
}

/// One message a guest proposed (`ThreadGuestMessage`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestShareMessage {
    /// Stable message id.
    pub id: String,
    /// Text the guest wrote; empty when only files were attached.
    pub text: String,
    /// Whether the owner sent it.
    pub status: GuestMessageStatus,
    /// When the guest submitted it.
    pub submitted_at: String,
    /// Files the guest attached; the chat-attachment contract owns their shape.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Value>,
}

/// A guest share of one thread (`ThreadGuestShare`, plus the URL a create returns).
///
/// Credentials are derived from the share id with a server key and never travel in this value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestShareDescriptor {
    /// Stable share id.
    pub id: String,
    /// Tunnel hostname the link points at.
    pub host: String,
    /// When the share was created.
    pub created_at: String,
    /// When the share expires.
    pub expires_at: String,
    /// Name the guest chose, once they redeemed the link.
    #[serde(default)]
    pub guest_name: Option<String>,
    /// Messages the guest proposed.
    #[serde(default)]
    pub messages: Vec<GuestShareMessage>,
    /// The link itself; only a create response carries it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use serde::de::DeserializeOwned;

    use super::*;

    /// Decodes, re-encodes, and decodes again, asserting the wire value never drifts.
    fn roundtrip<T>(json: &str)
    where
        T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        let expected: Value = serde_json::from_str(json).unwrap();
        let decoded: T = serde_json::from_str(json).unwrap();
        let encoded = serde_json::to_value(&decoded).unwrap();
        assert_eq!(encoded, expected);
        let redecoded: T = serde_json::from_value(encoded).unwrap();
        assert_eq!(redecoded, decoded);
    }

    #[test]
    fn model_and_policy_dtos_roundtrip() {
        roundtrip::<ModelSelection>(
            r#"{"instanceId":"claude","model":"claude-sonnet-4","options":{"thinking":{"kind":"bool","value":true}}}"#,
        );
        roundtrip::<ModelSelection>(r#"{"instanceId":"codex","model":"gpt-5"}"#);
        for (json, mode) in [
            (r#""approval-required""#, RuntimeMode::ApprovalRequired),
            (r#""auto-accept-edits""#, RuntimeMode::AutoAcceptEdits),
            (r#""auto""#, RuntimeMode::Auto),
            (r#""full-access""#, RuntimeMode::FullAccess),
        ] {
            roundtrip::<RuntimeMode>(json);
            assert_eq!(serde_json::from_str::<RuntimeMode>(json).unwrap(), mode);
        }
        roundtrip::<ProviderInteractionMode>(r#""plan""#);
        roundtrip::<OrchestrationActor>(r#""agent""#);
        roundtrip::<OrchestrationCreationSource>(r#""mcp""#);
        roundtrip::<ThreadEnvMode>(r#""worktree""#);
        roundtrip::<ProjectScriptIcon>(r#""lint""#);
        roundtrip::<McpClientAccess>(r#""full-access""#);
    }

    #[test]
    fn server_config_snapshot_roundtrips() {
        roundtrip::<ServerConfigSnapshot>(
            r#"{
                "environment": {
                    "environmentId": "env-1",
                    "label": "workstation",
                    "platform": {"os": "linux", "arch": "x86_64", "machine": "desktop"},
                    "serverVersion": "0.2.0-nightly.0",
                    "orchestrationProtocolVersion": 2,
                    "databaseMigration": 159,
                    "capabilities": {"repositoryIdentity": true, "attachmentUploads": true}
                },
                "auth": {
                    "policy": "desktop-managed-local",
                    "bootstrapMethods": ["desktop-bootstrap"],
                    "sessionMethods": ["browser-session-cookie"],
                    "sessionCookieName": "rom_session",
                    "serverUpdateScope": "environment:maintain"
                },
                "cwd": "/home/dev/romulus",
                "hostname": "workstation",
                "keybindingsConfigPath": "/home/dev/.rom/keybindings.json",
                "keybindings": {"bindings": []},
                "issues": [{"kind": "settings", "message": "no editor found"}],
                "providers": [{"id": "claude", "state": "ready"}],
                "availableEditors": ["vscode", "zed"],
                "observability": {"traces": []},
                "settings": {"theme": "dark"},
                "remoteOpenTargets": ["ssh"],
                "directEndpoints": [{"label": "lan", "url": "http://192.168.1.5:7400"}],
                "managedPolicy": {"managed": false},
                "shellResumeCompletionMarker": true,
                "shellThreadFamilies": true,
                "shellOlderSettled": true,
                "shellRevealInFileManager": true,
                "shellRevealInFileManagerKind": "xdg-open",
                "threadResumeCompletionMarker": true,
                "threadSnapshotPagination": true,
                "threadFind": true,
                "threadFindProgressive": true,
                "secretProviderSettings": true,
                "secretReferences": true,
                "secretRequestReferences": true,
                "scratchWorkspaceRoot": "/home/dev/.rom/scratch",
                "newProjectsRoot": "/home/dev/projects",
                "featureFlags": {"workflows": true},
                "lastEventLoopStall": {"ms": 1200},
                "serverTime": "2024-05-05T10:00:00Z"
            }"#,
        );

        // A minimal snapshot keeps every optional snapshot capability flag absent rather than
        // emitting nulls. `environment.capabilities` is required by the contract, so it is present.
        roundtrip::<ServerConfigSnapshot>(
            r#"{
                "environment": {
                    "environmentId": "env-1",
                    "label": "workstation",
                    "platform": {"os": "linux", "arch": "x86_64"},
                    "serverVersion": "0.2.0-nightly.0",
                    "capabilities": {}
                },
                "auth": {
                    "policy": "unsafe-no-auth",
                    "bootstrapMethods": [],
                    "sessionMethods": [],
                    "sessionCookieName": "rom_session"
                },
                "cwd": "/home/dev/romulus",
                "keybindingsConfigPath": "/home/dev/.rom/keybindings.json",
                "keybindings": {},
                "issues": [],
                "providers": [],
                "availableEditors": [],
                "observability": {},
                "settings": {}
            }"#,
        );
    }

    #[test]
    fn project_summary_roundtrips() {
        roundtrip::<ProjectSummary>(
            r#"{
                "id": "proj-1",
                "title": "Romulus",
                "workspaceRoot": "/home/dev/romulus",
                "repositoryIdentity": {"canonicalKey": "github.com/lucasram20/Romulus"},
                "faviconPath": "/home/dev/romulus/assets/favicon.png",
                "defaultModelSelection": {"instanceId": "claude", "model": "claude-sonnet-4"},
                "defaultThreadEnvMode": "worktree",
                "autoPull": true,
                "scripts": [{
                    "id": "script-1",
                    "name": "test",
                    "command": "cargo test",
                    "icon": "test",
                    "runOnWorktreeCreate": true,
                    "runOnSettle": true,
                    "stopOnSettle": false,
                    "async": true,
                    "previewUrl": "http://localhost:3000",
                    "autoOpenPreview": true
                }],
                "trackedFolders": [{"path": "/home/dev/romulus/native", "name": "native", "discovered": true}],
                "pinnedAt": "2024-05-05T10:00:00Z",
                "archivedAt": null,
                "createdAt": "2024-05-05T10:00:00Z",
                "updatedAt": "2024-05-05T10:00:00Z",
                "deletedAt": null
            }"#,
        );

        // The reserved word keeps its wire spelling.
        let script: ProjectScript = serde_json::from_str(
            r#"{"id":"s","name":"build","command":"make","icon":"build","runOnWorktreeCreate":false,"async":true}"#,
        )
        .unwrap();
        assert_eq!(script.r#async, Some(true));
        assert_eq!(
            serde_json::to_value(&script).unwrap()["async"],
            Value::Bool(true)
        );
    }

    #[test]
    fn thread_summary_roundtrips() {
        roundtrip::<ThreadSummary>(
            r#"{
                "id": "thread-1",
                "projectId": "proj-1",
                "title": "Fix the flaky test",
                "providerInstanceId": "claude",
                "modelSelection": {"instanceId": "claude", "model": "claude-sonnet-4"},
                "runtimeMode": "full-access",
                "interactionMode": "default",
                "branch": "dev-nightly",
                "worktreePath": "/home/dev/worktrees/romulus-thread-1",
                "activeProviderThreadId": "native-1",
                "createdBy": "user",
                "creationSource": "web",
                "createdAt": "2024-05-05T10:00:00Z",
                "updatedAt": "2024-05-05T10:05:00Z",
                "archivedAt": null,
                "settledAt": "2024-05-05T10:05:00Z",
                "unsettledAt": null,
                "snoozedUntil": "2024-05-06T09:00:00Z",
                "pinnedAt": "2024-05-05T10:06:00Z",
                "lastVisitedAt": "2024-05-05T10:07:00Z",
                "tags": ["bug", "flaky"],
                "deletedAt": null
            }"#,
        );

        // A detached HEAD and no worktree stay null, and absent optionals stay absent.
        roundtrip::<ThreadSummary>(
            r#"{
                "id": "thread-2",
                "projectId": "proj-1",
                "title": "Scratch",
                "providerInstanceId": "codex",
                "modelSelection": {"instanceId": "codex", "model": "gpt-5"},
                "runtimeMode": "approval-required",
                "interactionMode": "plan",
                "branch": null,
                "worktreePath": null,
                "activeProviderThreadId": null,
                "createdBy": "agent",
                "creationSource": "server",
                "createdAt": "2024-05-05T10:00:00Z",
                "updatedAt": "2024-05-05T10:00:00Z",
                "archivedAt": null,
                "settledAt": null,
                "lastVisitedAt": null,
                "deletedAt": null
            }"#,
        );
    }

    #[test]
    fn turn_and_turn_item_summaries_roundtrip() {
        roundtrip::<TurnSummary>(
            r#"{
                "id": "turn-1",
                "providerThreadId": "native-1",
                "nodeId": "node-1",
                "runAttemptId": null,
                "nativeTurnRef": {"driver": "claude-code", "nativeId": "t-9"},
                "ordinal": 1,
                "status": "completed",
                "startedAt": "2024-05-05T10:00:00Z",
                "completedAt": "2024-05-05T10:02:00Z",
                "tokenUsage": {"inputTokens": 1200, "outputTokens": 800},
                "model": "claude-sonnet-4",
                "promptDropped": true
            }"#,
        );
        roundtrip::<TurnSummary>(
            r#"{
                "id": "turn-2",
                "providerThreadId": "native-1",
                "nodeId": "node-1",
                "runAttemptId": "attempt-1",
                "ordinal": 2,
                "status": "interrupted",
                "startedAt": null,
                "completedAt": null
            }"#,
        );
        roundtrip::<TurnItemSummary>(
            r#"{
                "type": "assistant_message",
                "id": "item-1",
                "threadId": "thread-1",
                "runId": "run-1",
                "nodeId": "node-1",
                "providerThreadId": "native-1",
                "providerTurnId": "turn-1",
                "nativeItemRef": null,
                "parentItemId": null,
                "ordinal": 3,
                "status": "completed",
                "title": "Explained the failure",
                "startedAt": "2024-05-05T10:00:00Z",
                "completedAt": "2024-05-05T10:01:00Z",
                "updatedAt": "2024-05-05T10:01:00Z",
                "deferredWork": {"cursor": "c1", "itemCount": 4, "lastOrdinal": 7},
                "toolSurface": "shell"
            }"#,
        );
        roundtrip::<TurnItemSummary>(
            r#"{
                "type": "reasoning",
                "id": "item-2",
                "threadId": "thread-1",
                "runId": null,
                "nodeId": null,
                "providerThreadId": null,
                "providerTurnId": null,
                "nativeItemRef": null,
                "parentItemId": "item-1",
                "ordinal": 4,
                "status": "failed",
                "title": null,
                "startedAt": null,
                "completedAt": null,
                "updatedAt": "2024-05-05T10:01:00Z"
            }"#,
        );
    }

    #[test]
    fn dispatch_command_preserves_command_specific_fields() {
        let stop = r#"{
            "type": "thread.stop",
            "commandId": "cmd-1",
            "threadId": "thread-1",
            "reason": "user asked",
            "stopDelegatedTasks": false
        }"#;
        roundtrip::<OrchestrationDispatchCommand>(stop);
        let parsed: OrchestrationDispatchCommand = serde_json::from_str(stop).unwrap();
        assert_eq!(parsed.command_type, "thread.stop");
        assert_eq!(parsed.thread_id.as_deref(), Some("thread-1"));
        assert_eq!(parsed.fields["reason"], Value::from("user asked"));

        roundtrip::<OrchestrationDispatchCommand>(
            r#"{
                "type": "message.dispatch",
                "commandId": "cmd-2",
                "threadId": "thread-1",
                "messageId": "msg-1",
                "text": "run the tests",
                "attachments": []
            }"#,
        );
        roundtrip::<OrchestrationDispatchCommand>(
            r#"{"type": "run.interrupt", "commandId": "cmd-3", "threadId": "thread-1", "runId": "run-1"}"#,
        );
    }

    #[test]
    fn terminal_dtos_roundtrip() {
        roundtrip::<TerminalOpenInput>(
            r#"{
                "threadId": "thread-1",
                "terminalId": "term-1",
                "cwd": "/home/dev/romulus",
                "worktreePath": "/home/dev/worktrees/romulus-thread-1",
                "cols": 120,
                "rows": 40,
                "env": {"PATH": "/usr/bin", "ROM_THREAD": "thread-1"},
                "providerInstanceId": "claude",
                "stopOnSettle": true
            }"#,
        );
        roundtrip::<TerminalOpenInput>(
            r#"{"threadId":"thread-1","terminalId":"term-2","cwd":"/home/dev/romulus"}"#,
        );
        roundtrip::<TerminalWriteInput>(
            r#"{
                "threadId": "thread-1",
                "terminalId": "term-1",
                "data": "cargo test\n",
                "bracketedPaste": "start",
                "plainWrite": "continue",
                "binary": true,
                "reply": false,
                "expectedPid": 4321
            }"#,
        );
        roundtrip::<TerminalWriteInput>(
            r#"{"threadId":"thread-1","terminalId":"term-1","data":""}"#,
        );
        roundtrip::<TerminalResizeInput>(
            r#"{"threadId":"thread-1","terminalId":"term-1","cols":80,"rows":24}"#,
        );
        for (json, phase) in [
            (r#""start""#, TerminalWritePhase::Start),
            (r#""continue""#, TerminalWritePhase::Continue),
            (r#""end""#, TerminalWritePhase::End),
            (r#""abort""#, TerminalWritePhase::Abort),
        ] {
            roundtrip::<TerminalWritePhase>(json);
            assert_eq!(
                serde_json::from_str::<TerminalWritePhase>(json).unwrap(),
                phase
            );
        }
    }

    #[test]
    fn vcs_dtos_roundtrip() {
        roundtrip::<VcsStatusInput>(r#"{"cwd":"/home/dev/romulus"}"#);
        roundtrip::<VcsBranchStatus>(r#"{"refName":"dev-nightly","isRepo":true}"#);
        roundtrip::<VcsBranchStatus>(r#"{"refName":null}"#);
    }

    #[test]
    fn asset_dtos_roundtrip() {
        for resource in [
            r#"{"resource":{"type":"workspace-file","threadId":"thread-1","path":"src/lib.rs"}}"#,
            r#"{"resource":{"type":"media-file","threadId":"thread-1","path":"shot.png","disposition":"attachment","hostOnly":true}}"#,
            r#"{"resource":{"type":"draft-workspace-file","cwd":"/home/dev/romulus","path":"a.md"}}"#,
            r#"{"resource":{"type":"attachment","attachmentId":"att-1","fileName":"a.png","mimeType":"image/png","disposition":"inline","renderIntent":"mcp-app"}}"#,
            r#"{"resource":{"type":"tool-output-image","threadId":"thread-1","itemId":"item-1","index":0}}"#,
            r#"{"resource":{"type":"project-favicon","cwd":"/home/dev/romulus","path":"assets/icon.png"}}"#,
            r#"{"resource":{"type":"native-app-icon","app":{"type":"app-path","path":"/usr/bin/zed"}}}"#,
            r#"{"resource":{"type":"environment-theme-background","themeId":"theme-1"}}"#,
            r#"{"resource":{"type":"github-media","cwd":"/home/dev/romulus","url":"https://github.com/a.png","repository":"lucasram20/Romulus"}}"#,
        ] {
            roundtrip::<AssetCreateUrlInput>(resource);
        }
        roundtrip::<AssetCreateUrlResult>(
            r#"{
                "relativeUrl": "/api/assets/thread-1/src-lib.rs",
                "expiresAt": 1714989600000,
                "sourcePath": "src/lib.rs",
                "imageDimensions": {"width": 640, "height": 480},
                "fileRevision": "rev-1"
            }"#,
        );
        roundtrip::<AssetCreateUrlResult>(
            r#"{"relativeUrl":"/api/assets/a/b.png","expiresAt":1714989600000}"#,
        );
    }

    #[test]
    fn attachment_dtos_roundtrip() {
        roundtrip::<AttachmentCreateUploadUrlInput>(
            r#"{"type":"image","name":"shot.png","mimeType":"image/png","sizeBytes":2048}"#,
        );
        roundtrip::<AttachmentCreateUploadUrlInput>(
            r#"{"type":"file","name":"log.txt","mimeType":"text/plain","sizeBytes":10}"#,
        );

        // The image shape allows the union tag to be absent.
        let untagged: AttachmentCreateUploadUrlInput =
            serde_json::from_str(r#"{"name":"shot.png","mimeType":"image/png","sizeBytes":2048}"#)
                .unwrap();
        assert_eq!(untagged.kind, None);
        assert!(
            serde_json::to_value(&untagged)
                .unwrap()
                .get("type")
                .is_none()
        );

        roundtrip::<AttachmentCreateUploadUrlResult>(
            r#"{"attachmentId":"att-1","relativeUrl":"/api/attachments/upload/att-1","expiresAt":1714989600000}"#,
        );
    }

    #[test]
    fn scheduled_task_spec_roundtrips() {
        for schedule in [
            r#"{"type":"interval","everyMs":60000}"#,
            r#"{"type":"fixed_time","timeOfDay":"09:30","weekdays":[1,2,3,4,5]}"#,
            r#"{"type":"fixed_time","timeOfDay":"09:30"}"#,
            r#"{"type":"once","runAt":"2024-06-01T09:00:00Z"}"#,
            r#"{"type":"webhook","signature":{"header":"x-hub-signature-256","encoding":"hex","prefix":"sha256="},"maxDeliveryAgeMinutes":5}"#,
            r#"{"type":"webhook","signature":null}"#,
        ] {
            roundtrip::<ScheduledTaskSchedule>(schedule);
        }

        for strategy in [
            r#"{"type":"root","branch":"dev-nightly"}"#,
            r#"{"type":"root"}"#,
            r#"{"type":"existing_worktree","worktreePath":"/home/dev/worktrees/w1"}"#,
            r#"{"type":"worktree","baseRef":"origin/dev-nightly","branch":"nightly-1","startFromOrigin":true,"repositories":[{"path":"/home/dev/romulus"}]}"#,
        ] {
            roundtrip::<ThreadLaunchWorkspaceStrategy>(strategy);
        }

        roundtrip::<ScheduledTaskSpec>(
            r#"{
                "id": "task-1",
                "title": "Nightly triage",
                "prompt": "Triage the open issues",
                "enabled": true,
                "schedule": {"type":"fixed_time","timeOfDay":"09:30","weekdays":[1,2,3,4,5]},
                "projectId": "proj-1",
                "threadId": null,
                "threadMode": "new_thread",
                "workspaceStrategy": {"type":"worktree","baseRef":"origin/dev-nightly","branch":"nightly-triage","startFromOrigin":true},
                "modelSelection": {"instanceId":"claude","model":"claude-sonnet-4"},
                "runtimeMode": "auto",
                "interactionMode": "default",
                "createdBy": "user",
                "creationSource": "web"
            }"#,
        );
        roundtrip::<ScheduledTaskSpec>(
            r#"{
                "title": "Webhook run",
                "prompt": "Handle the delivery",
                "enabled": false,
                "schedule": {"type":"webhook","signature":null},
                "projectId": "proj-1",
                "threadId": "thread-1",
                "workspaceStrategy": {"type":"root"},
                "modelSelection": {"instanceId":"codex","model":"gpt-5"},
                "runtimeMode": "full-access",
                "interactionMode": "plan"
            }"#,
        );
    }

    #[test]
    fn peer_link_summary_roundtrips() {
        roundtrip::<PeerLinkSummary>(
            r#"{
                "environmentId": "env-peer",
                "label": "studio mac",
                "urls": ["https://studio.tailnet.ts.net", "http://192.168.1.9:7400"],
                "access": "auto-accept-edits",
                "linkedAt": "2024-05-05T10:00:00Z",
                "expiresAt": "2024-06-05T10:00:00Z",
                "lastReachedAt": "2024-05-05T10:30:00Z",
                "lastError": null,
                "status": "reachable"
            }"#,
        );
        roundtrip::<PeerLinkSummary>(
            r#"{
                "environmentId": "env-peer",
                "label": "studio mac",
                "urls": ["https://studio.tailnet.ts.net"],
                "access": "read-only",
                "linkedAt": "2024-05-05T10:00:00Z",
                "expiresAt": "2024-06-05T10:00:00Z",
                "lastReachedAt": null,
                "lastError": "connection refused",
                "status": "unreachable"
            }"#,
        );
        roundtrip::<PeerLinkStatus>(r#""expired""#);
    }

    #[test]
    fn guest_share_descriptor_roundtrips() {
        roundtrip::<GuestShareDescriptor>(
            r#"{
                "id": "share-1",
                "host": "demo.t3-connect.app",
                "createdAt": "2024-05-05T10:00:00Z",
                "expiresAt": "2024-05-06T10:00:00Z",
                "guestName": null,
                "messages": [],
                "url": "https://demo.t3-connect.app/api/guest?share=share-1"
            }"#,
        );
        roundtrip::<GuestShareDescriptor>(
            r#"{
                "id": "share-2",
                "host": "demo.t3-connect.app",
                "createdAt": "2024-05-05T10:00:00Z",
                "expiresAt": "2024-05-06T10:00:00Z",
                "guestName": "Ada",
                "messages": [{
                    "id": "msg-1",
                    "text": "Could you add a test?",
                    "status": "pending",
                    "submittedAt": "2024-05-05T10:10:00Z",
                    "attachments": [{"type": "file", "name": "notes.txt"}]
                }]
            }"#,
        );
        roundtrip::<GuestMessageStatus>(r#""dismissed""#);
    }
}
