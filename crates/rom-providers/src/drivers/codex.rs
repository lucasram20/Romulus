//! Codex driver: drives `codex app-server` over its JSON-RPC 2.0 stdio protocol
//! directly, mirroring `packages/effect-codex-app-server` with zero Node.js.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use serde_json::{Value, json};

use crate::adapter::{
    PermissionDecision, ProviderCapabilities, ProviderDriverKind, ProviderEvent, ProviderModelInfo,
    RuntimeMode, SessionStartRequest, TokenUsage, TurnRequest,
};
use crate::error::{ProviderError, ProviderResult};

use super::process::{
    BinaryResolver, FrameContext, FrameParser, OPTION_LAUNCH_ARGS, SpawnSpec, StdioDriver,
    StdioProtocol, impl_direct_driver, json_id, json_string, json_string_at, json_u64,
    option_value, protocol_error, resolve_program_for, split_launch_args, str_args,
};

const CODEX_KIND: ProviderDriverKind = ProviderDriverKind::Codex;
const INITIALIZE_REQUEST_ID: u64 = 1;
const THREAD_REQUEST_ID: u64 = 2;

/// Construction options for the Codex app-server driver.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodexConfig {
    /// Explicit `codex` executable path (bypasses PATH lookup).
    pub binary_path: Option<PathBuf>,
    /// Extra CLI arguments appended after `app-server`.
    pub launch_args: Vec<String>,
}

impl CodexConfig {
    /// Pins an explicit executable path.
    pub fn with_binary_path(mut self, path: PathBuf) -> Self {
        self.binary_path = Some(path);
        self
    }

    /// Appends extra CLI arguments.
    pub fn with_launch_args(mut self, launch_args: Vec<String>) -> Self {
        self.launch_args = launch_args;
        self
    }
}

/// Maps a Romulus runtime mode to the Codex `approvalPolicy` value.
pub fn codex_approval_policy(runtime_mode: RuntimeMode) -> &'static str {
    match runtime_mode {
        RuntimeMode::ApprovalRequired => "untrusted",
        RuntimeMode::AutoAcceptEdits => "on-request",
        RuntimeMode::Auto => "on-failure",
        RuntimeMode::FullAccess => "never",
    }
}

/// Maps a Romulus runtime mode to the Codex sandbox policy value.
pub fn codex_sandbox(runtime_mode: RuntimeMode) -> &'static str {
    match runtime_mode {
        RuntimeMode::FullAccess => "danger-full-access",
        RuntimeMode::ApprovalRequired | RuntimeMode::AutoAcceptEdits | RuntimeMode::Auto => {
            "workspace-write"
        }
    }
}

/// Builds `thread/start` (or `thread/resume`) params for one session.
pub fn build_codex_thread_params(request: &SessionStartRequest) -> Value {
    let mut params = json!({
        "cwd": request.cwd.to_string_lossy(),
        "approvalPolicy": codex_approval_policy(request.runtime_mode),
        "sandbox": codex_sandbox(request.runtime_mode),
    });
    if let Some(object) = params.as_object_mut() {
        if let Some(model) = request
            .model
            .as_deref()
            .filter(|model| !model.trim().is_empty())
        {
            object.insert("model".to_string(), Value::from(model.to_string()));
        }
        if let Some(thread_id) = request.resume_provider_session_id.as_deref() {
            object.insert("threadId".to_string(), Value::from(thread_id.to_string()));
        }
        if !request.mcp_servers.is_empty() {
            let servers = request
                .mcp_servers
                .iter()
                .map(|server| {
                    json!({
                        "name": server.server_name,
                        "command": server.command,
                        "args": server.args,
                        "env": server.env,
                        "url": server.http_url,
                    })
                })
                .collect::<Vec<Value>>();
            object.insert("mcpServers".to_string(), Value::Array(servers));
        }
    }
    params
}

/// Builds `turn/start` params for one prompt turn.
pub fn build_codex_turn_params(request: &TurnRequest, thread_id: &str) -> Value {
    let mut input = vec![json!({ "type": "text", "text": request.prompt })];
    for attachment in &request.attachments {
        let text = match &attachment.local_path {
            Some(path) => format!(
                "[attachment: {} ({}) at {}]",
                attachment.name,
                attachment.mime_type,
                path.display()
            ),
            None => format!(
                "[attachment: {} ({})]",
                attachment.name, attachment.mime_type
            ),
        };
        input.push(json!({ "type": "text", "text": text }));
    }
    json!({
        "threadId": thread_id,
        "input": input,
    })
}

/// Filesystem identity of a watched Codex home directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryIdentity {
    pub created: Option<SystemTime>,
    pub is_dir: bool,
    pub platform_key: (u64, u64),
}

/// Event kind delivered by a parent-directory watcher for the Codex home directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexHomeEventKind {
    Change,
    Rename,
}

/// Probes the stable filesystem identity of `path`, returning `None` if absent or unreadable.
pub fn probe_directory_identity(path: &Path) -> Option<DirectoryIdentity> {
    let meta = std::fs::metadata(path).ok()?;
    let created = meta.created().ok();
    let is_dir = meta.is_dir();
    #[cfg(unix)]
    let platform_key = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    #[cfg(windows)]
    let platform_key = {
        use std::os::windows::fs::MetadataExt;
        (meta.creation_time(), u64::from(meta.file_attributes()))
    };
    #[cfg(not(any(unix, windows)))]
    let platform_key = (0u64, 0u64);
    Some(DirectoryIdentity {
        created,
        is_dir,
        platform_key,
    })
}

/// Tracks whether a directory-watcher event represents an actual replacement of the
/// watched Codex home directory rather than an unrelated write inside it (which Windows
/// reports as a `Change` event on the directory itself).
#[derive(Debug, Clone)]
pub struct CodexHomeWatcherState {
    path: PathBuf,
    watched_name: String,
    last_identity: Option<DirectoryIdentity>,
}

impl CodexHomeWatcherState {
    /// Captures the initial identity of `path`.
    pub fn new(path: PathBuf) -> Self {
        let watched_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let last_identity = probe_directory_identity(&path);
        Self {
            path,
            watched_name,
            last_identity,
        }
    }

    /// Returns `true` only when the watched directory was replaced, renamed, or the OS
    /// could not supply a filename, suppressing spurious Windows child-write reprobes.
    pub fn should_reprobe(&mut self, event: CodexHomeEventKind, filename: Option<&str>) -> bool {
        if let Some(name) = filename
            && name != self.watched_name
        {
            return false;
        }
        let current = probe_directory_identity(&self.path);
        let replaced = current != self.last_identity;
        self.last_identity = current;
        replaced || matches!(event, CodexHomeEventKind::Rename) || filename.is_none()
    }
}

/// Parsed Codex managed requirements policy rejection (`requirements.toml` / cloud policy).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexRequirementRejection {
    pub field: String,
    pub variant: String,
    pub raw_value: String,
}

/// Parses `codex_config::ConstraintError::InvalidValue` rejections for `approval_policy`
/// and `sandbox_mode`, including granular tuple (`Granular(...)`) and struct (`Granular { ... }`)
/// approval policy payloads.
pub fn parse_codex_requirement_rejection(message: &str) -> Option<CodexRequirementRejection> {
    const PREFIX: &str = "invalid value for `";
    const SUFFIX: &str = "` is not in the allowed set ";
    let mut search_from = 0;
    while let Some(rel) = message[search_from..].find(PREFIX) {
        let start = search_from + rel + PREFIX.len();
        let after_prefix = &message[start..];
        let (field, after_field) =
            if let Some(rest) = after_prefix.strip_prefix("approval_policy`: `") {
                ("approval_policy", rest)
            } else if let Some(rest) = after_prefix.strip_prefix("sandbox_mode`: `") {
                ("sandbox_mode", rest)
            } else {
                search_from = start;
                continue;
            };
        let Some(end_idx) = after_field.find(SUFFIX) else {
            search_from = start;
            continue;
        };
        let raw_value = &after_field[..end_idx];
        let variant_len = raw_value
            .bytes()
            .take_while(u8::is_ascii_alphabetic)
            .count();
        if !(1..=32).contains(&variant_len) {
            search_from = start;
            continue;
        }
        let variant = &raw_value[..variant_len];
        let tail = &raw_value[variant_len..];
        let tail_valid = if tail.is_empty() {
            true
        } else if let Some(inner) = tail.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
            inner.len() <= 512 && !inner.contains('`')
        } else if let Some(inner) = tail.strip_prefix(" {").and_then(|s| s.strip_suffix('}')) {
            inner.len() <= 512 && !inner.contains('`')
        } else {
            false
        };
        if tail_valid {
            return Some(CodexRequirementRejection {
                field: field.to_string(),
                variant: variant.to_string(),
                raw_value: raw_value.to_string(),
            });
        }
        search_from = start;
    }
    None
}

fn enrich_codex_error_message(message: String) -> String {
    if let Some(rejection) = parse_codex_requirement_rejection(&message) {
        format!(
            "Codex managed requirements rejected {} `{}`: {message}",
            rejection.field, rejection.variant
        )
    } else {
        message
    }
}

/// Builds the `codex app-server` argument list.
pub fn build_codex_launch_args(launch_args: &[String]) -> Vec<String> {
    let mut args = str_args(&["app-server"]);
    args.extend_from_slice(launch_args);
    args
}

fn is_approval_method(method: &str) -> bool {
    matches!(
        method,
        "item/commandExecution/requestApproval"
            | "item/fileChange/requestApproval"
            | "item/permissions/requestApproval"
            | "execCommandApproval"
            | "applyPatchApproval"
    )
}

fn is_tool_item(item_type: &str) -> bool {
    matches!(
        item_type,
        "commandExecution"
            | "fileChange"
            | "mcpToolCall"
            | "webSearch"
            | "customToolCall"
            | "patch"
    )
}

fn item_success(item: &Value) -> bool {
    !matches!(
        json_string(item, "status").as_deref(),
        Some("failed") | Some("declined") | Some("cancelled")
    )
}

fn turn_usage(frame: &Value) -> Option<TokenUsage> {
    let usage = frame.get("usage")?;
    Some(TokenUsage {
        input_tokens: json_u64(usage, "input_tokens")
            .or_else(|| json_u64(usage, "inputTokens"))
            .unwrap_or_default(),
        output_tokens: json_u64(usage, "output_tokens")
            .or_else(|| json_u64(usage, "outputTokens"))
            .unwrap_or_default(),
        cache_read_tokens: json_u64(usage, "cached_input_tokens")
            .or_else(|| json_u64(usage, "cachedInputTokens"))
            .unwrap_or_default(),
        cache_write_tokens: 0,
        cost_usd: None,
        reasoning_tokens: json_u64(usage, "reasoning_output_tokens")
            .or_else(|| json_u64(usage, "reasoningOutputTokens")),
    })
}

/// One `TokenUsageBreakdown` from a `thread/tokenUsage/updated` notification.
///
/// Codex follows the OpenAI convention: `inputTokens` already includes cached input and
/// `outputTokens` already includes reasoning.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CodexTokenBreakdown {
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub cache_write_input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_output_tokens: u64,
    pub total_tokens: u64,
}

impl CodexTokenBreakdown {
    /// Reads a breakdown object, treating missing counters as zero.
    pub fn from_value(value: &Value) -> Option<Self> {
        let input_tokens = json_u64(value, "inputTokens");
        let output_tokens = json_u64(value, "outputTokens");
        let total_tokens = json_u64(value, "totalTokens");
        if input_tokens.is_none() && output_tokens.is_none() && total_tokens.is_none() {
            return None;
        }
        let input_tokens = input_tokens.unwrap_or_default();
        let output_tokens = output_tokens.unwrap_or_default();
        Some(Self {
            input_tokens,
            cached_input_tokens: json_u64(value, "cachedInputTokens").unwrap_or_default(),
            cache_write_input_tokens: json_u64(value, "cacheWriteInputTokens").unwrap_or_default(),
            output_tokens,
            reasoning_output_tokens: json_u64(value, "reasoningOutputTokens").unwrap_or_default(),
            total_tokens: total_tokens.unwrap_or(input_tokens.saturating_add(output_tokens)),
        })
    }

    /// Counter-wise difference, clamped at zero.
    pub fn saturating_sub(self, earlier: Self) -> Self {
        Self {
            input_tokens: self.input_tokens.saturating_sub(earlier.input_tokens),
            cached_input_tokens: self
                .cached_input_tokens
                .saturating_sub(earlier.cached_input_tokens),
            cache_write_input_tokens: self
                .cache_write_input_tokens
                .saturating_sub(earlier.cache_write_input_tokens),
            output_tokens: self.output_tokens.saturating_sub(earlier.output_tokens),
            reasoning_output_tokens: self
                .reasoning_output_tokens
                .saturating_sub(earlier.reasoning_output_tokens),
            total_tokens: self.total_tokens.saturating_sub(earlier.total_tokens),
        }
    }

    /// The breakdown as normalized provider token usage.
    pub fn to_token_usage(self) -> TokenUsage {
        TokenUsage {
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cache_read_tokens: self.cached_input_tokens,
            cache_write_tokens: self.cache_write_input_tokens,
            cost_usd: None,
            reasoning_tokens: (self.reasoning_output_tokens > 0)
                .then_some(self.reasoning_output_tokens),
        }
    }
}

fn parse_item(item: &Value, turn_id: &str, completed: bool) -> Vec<ProviderEvent> {
    let item_type = json_string(item, "type").unwrap_or_default();
    let call_id = json_string(item, "id").unwrap_or_default();
    if is_tool_item(&item_type) {
        return if completed {
            vec![ProviderEvent::ToolCallCompleted {
                turn_id: turn_id.to_string(),
                call_id,
                success: item_success(item),
                output: item.clone(),
            }]
        } else {
            vec![ProviderEvent::ToolCallStarted {
                turn_id: turn_id.to_string(),
                call_id,
                tool_name: item_type,
                arguments: item.clone(),
            }]
        };
    }
    if completed && item_type == "error" {
        return vec![ProviderEvent::TurnFailed {
            turn_id: turn_id.to_string(),
            message: json_string(item, "message").unwrap_or_else(|| item.to_string()),
            recoverable: false,
        }];
    }
    Vec::new()
}

/// Pure JSON-RPC frame parser for the Codex app-server protocol.
#[derive(Debug, Default)]
pub struct CodexRpcParser {
    external_session_id: Option<String>,
    initialized: bool,
    thread_ready: bool,
    saw_agent_delta: bool,
    /// Thread totals before the running turn's first request, once a usage update arrived.
    turn_baseline: Option<CodexTokenBreakdown>,
    /// Latest cumulative thread totals Codex reported.
    latest_total: Option<CodexTokenBreakdown>,
}

impl CodexRpcParser {
    /// Creates an empty parser awaiting the connection handshake.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the codex thread id learned from `thread/start` or `thread/started`.
    pub fn thread_id(&self) -> Option<&str> {
        self.external_session_id.as_deref()
    }

    /// Maps `thread/tokenUsage/updated` into live context usage and records turn totals.
    fn parse_token_usage_update(&mut self, params: &Value, turn_id: &str) -> Vec<ProviderEvent> {
        let Some(token_usage) = params.get("tokenUsage") else {
            return Vec::new();
        };
        let last = token_usage
            .get("last")
            .and_then(CodexTokenBreakdown::from_value);
        if let Some(total) = token_usage
            .get("total")
            .and_then(CodexTokenBreakdown::from_value)
        {
            if self.turn_baseline.is_none() {
                // The totals before this turn: what Codex reported minus the request just made.
                self.turn_baseline = Some(total.saturating_sub(last.unwrap_or_default()));
            }
            self.latest_total = Some(total);
        }
        let Some(last) = last else {
            return Vec::new();
        };
        vec![ProviderEvent::ContextUsage {
            turn_id: turn_id.to_string(),
            used: last.total_tokens,
            size: json_u64(token_usage, "modelContextWindow").filter(|tokens| *tokens > 0),
            max_output: None,
        }]
    }

    /// Usage accumulated since the running turn began, resetting the turn baseline.
    fn take_turn_usage(&mut self) -> Option<TokenUsage> {
        let baseline = self.turn_baseline.take()?;
        let total = self.latest_total?;
        Some(total.saturating_sub(baseline).to_token_usage())
    }

    fn parse_response(
        &mut self,
        frame: &Value,
        context: &FrameContext<'_>,
    ) -> ProviderResult<Vec<ProviderEvent>> {
        let Some(id) = frame.get("id").and_then(Value::as_u64) else {
            return Ok(Vec::new());
        };
        let error_message = frame
            .get("error")
            .and_then(|error| json_string(error, "message").or_else(|| Some(error.to_string())));
        match id {
            INITIALIZE_REQUEST_ID => {
                if let Some(message) = error_message {
                    return Err(ProviderError::AuthRequired {
                        provider: CODEX_KIND.as_str().to_string(),
                        message,
                    });
                }
                self.initialized = true;
                Ok(Vec::new())
            }
            THREAD_REQUEST_ID => {
                if let Some(message) = error_message {
                    if let Some(rejection) = parse_codex_requirement_rejection(&message) {
                        return Err(ProviderError::PermissionDenied {
                            provider: CODEX_KIND.as_str().to_string(),
                            message: format!(
                                "Codex managed requirements rejected {} `{}`: {message}",
                                rejection.field, rejection.variant
                            ),
                        });
                    }
                    return Err(protocol_error(
                        CODEX_KIND,
                        format!("codex rejected the thread request: {message}"),
                    ));
                }
                self.thread_ready = true;
                if let Some(thread_id) = json_string_at(frame, &["result", "thread", "id"]) {
                    self.external_session_id = Some(thread_id);
                }
                Ok(Vec::new())
            }
            _ => {
                if let Some(message) = error_message {
                    return Ok(vec![ProviderEvent::TurnFailed {
                        turn_id: context.turn_id.to_string(),
                        message: enrich_codex_error_message(message),
                        recoverable: false,
                    }]);
                }
                Ok(Vec::new())
            }
        }
    }

    fn parse_server_request(
        &mut self,
        frame: &Value,
        context: &FrameContext<'_>,
    ) -> Vec<ProviderEvent> {
        let method = json_string(frame, "method").unwrap_or_default();
        if !is_approval_method(&method) {
            tracing::debug!(
                target: "rom_providers::drivers::codex",
                "ignoring unsupported codex server request {method}"
            );
            return Vec::new();
        }
        let params = frame.get("params").cloned().unwrap_or(Value::Null);
        let summary = json_string(&params, "command")
            .or_else(|| json_string(&params, "reason"))
            .or_else(|| json_string(&params, "justification"));
        vec![ProviderEvent::PermissionRequested {
            turn_id: context.turn_id.to_string(),
            request_id: match frame.get("id") {
                Some(Value::Number(number)) => number.to_string(),
                Some(Value::String(text)) => text.clone(),
                _ => String::new(),
            },
            action: method,
            summary,
            details: params,
        }]
    }

    fn parse_notification(
        &mut self,
        frame: &Value,
        context: &FrameContext<'_>,
    ) -> Vec<ProviderEvent> {
        let Some(method) = json_string(frame, "method") else {
            return Vec::new();
        };
        let params = frame.get("params").cloned().unwrap_or(Value::Null);
        match method.as_str() {
            "thread/started" | "thread/resumed" => {
                if let Some(thread_id) = json_string_at(&params, &["thread", "id"]) {
                    self.external_session_id = Some(thread_id);
                }
                self.thread_ready = true;
                Vec::new()
            }
            "turn/started" => vec![ProviderEvent::TurnStarted {
                turn_id: json_string_at(&params, &["turn", "id"])
                    .unwrap_or_else(|| context.turn_id.to_string()),
                model: json_string_at(&params, &["turn", "model"]),
            }],
            "turn/completed" => {
                let status = json_string_at(&params, &["turn", "status"]).unwrap_or_default();
                let accumulated = self.take_turn_usage();
                if status == "interrupted" || status == "cancelled" {
                    return vec![ProviderEvent::TurnInterrupted {
                        turn_id: context.turn_id.to_string(),
                    }];
                }
                vec![ProviderEvent::TurnCompleted {
                    turn_id: context.turn_id.to_string(),
                    stop_reason: Some(status),
                    usage: params.get("turn").and_then(turn_usage).or(accumulated),
                }]
            }
            "thread/tokenUsage/updated" => self.parse_token_usage_update(&params, context.turn_id),
            "turn/failed" | "error" => vec![ProviderEvent::TurnFailed {
                turn_id: context.turn_id.to_string(),
                message: enrich_codex_error_message(
                    json_string(&params, "message").unwrap_or_else(|| params.to_string()),
                ),
                recoverable: false,
            }],
            "item/started" => match params.get("item") {
                Some(item) => parse_item(item, context.turn_id, false),
                None => Vec::new(),
            },
            "item/completed" => match params.get("item") {
                Some(item) => {
                    let mut events = parse_item(item, context.turn_id, true);
                    let item_type = json_string(item, "type").unwrap_or_default();
                    let completed_text = if !self.saw_agent_delta && item_type == "agentMessage" {
                        json_string(item, "text")
                    } else {
                        None
                    };
                    if let Some(text) = completed_text {
                        events.push(ProviderEvent::TextDelta {
                            turn_id: context.turn_id.to_string(),
                            text,
                        });
                    }
                    events
                }
                None => Vec::new(),
            },
            "item/agentMessage/delta" => {
                self.saw_agent_delta = true;
                match json_string(&params, "delta") {
                    Some(text) => vec![ProviderEvent::TextDelta {
                        turn_id: context.turn_id.to_string(),
                        text,
                    }],
                    None => Vec::new(),
                }
            }
            "item/reasoning/textDelta" | "item/reasoning/summaryTextDelta" => {
                match json_string(&params, "delta") {
                    Some(text) => vec![ProviderEvent::ThinkingDelta {
                        turn_id: context.turn_id.to_string(),
                        text,
                    }],
                    None => Vec::new(),
                }
            }
            "item/commandExecution/outputDelta" => match json_string(&params, "delta") {
                Some(chunk) => vec![ProviderEvent::ToolCallUpdated {
                    turn_id: context.turn_id.to_string(),
                    call_id: json_string(&params, "itemId").unwrap_or_default(),
                    status: "running".to_string(),
                    output: Some(Value::from(chunk)),
                }],
                None => Vec::new(),
            },
            "codex/event" => self.parse_legacy_event(&params, context.turn_id),
            other => {
                tracing::debug!(
                    target: "rom_providers::drivers::codex",
                    "ignoring codex notification {other}"
                );
                Vec::new()
            }
        }
    }

    fn parse_legacy_event(&mut self, params: &Value, turn_id: &str) -> Vec<ProviderEvent> {
        let Some(message) = params.get("msg") else {
            return Vec::new();
        };
        let message_type = json_string(message, "type").unwrap_or_default();
        match message_type.as_str() {
            "agent_message" => match json_string(message, "message") {
                Some(text) => {
                    self.saw_agent_delta = true;
                    vec![ProviderEvent::TextDelta {
                        turn_id: turn_id.to_string(),
                        text,
                    }]
                }
                None => Vec::new(),
            },
            "agent_message_delta" => match json_string(message, "delta") {
                Some(text) => {
                    self.saw_agent_delta = true;
                    vec![ProviderEvent::TextDelta {
                        turn_id: turn_id.to_string(),
                        text,
                    }]
                }
                None => Vec::new(),
            },
            "agent_reasoning" | "agent_reasoning_delta" => {
                let text = json_string(message, "text").or_else(|| json_string(message, "delta"));
                match text {
                    Some(text) => vec![ProviderEvent::ThinkingDelta {
                        turn_id: turn_id.to_string(),
                        text,
                    }],
                    None => Vec::new(),
                }
            }
            "exec_command_begin" => vec![ProviderEvent::ToolCallStarted {
                turn_id: turn_id.to_string(),
                call_id: json_string(message, "call_id").unwrap_or_default(),
                tool_name: "exec_command".to_string(),
                arguments: message.clone(),
            }],
            "exec_command_end" => {
                let exit_code = message.get("exit_code").and_then(Value::as_i64);
                vec![ProviderEvent::ToolCallCompleted {
                    turn_id: turn_id.to_string(),
                    call_id: json_string(message, "call_id").unwrap_or_default(),
                    success: exit_code.unwrap_or(0) == 0,
                    output: message.clone(),
                }]
            }
            "task_complete" => vec![ProviderEvent::TurnCompleted {
                turn_id: turn_id.to_string(),
                stop_reason: Some("complete".to_string()),
                usage: self.take_turn_usage(),
            }],
            "error" => vec![ProviderEvent::TurnFailed {
                turn_id: turn_id.to_string(),
                message: enrich_codex_error_message(
                    json_string(message, "message").unwrap_or_else(|| message.to_string()),
                ),
                recoverable: false,
            }],
            _ => Vec::new(),
        }
    }
}

impl FrameParser for CodexRpcParser {
    fn parse_frame(
        &mut self,
        frame: &Value,
        context: &FrameContext<'_>,
    ) -> ProviderResult<Vec<ProviderEvent>> {
        let has_method = frame.get("method").is_some();
        let has_id = frame.get("id").is_some();
        if has_method && has_id {
            return Ok(self.parse_server_request(frame, context));
        }
        if has_method {
            return Ok(self.parse_notification(frame, context));
        }
        if has_id && (frame.get("result").is_some() || frame.get("error").is_some()) {
            return self.parse_response(frame, context);
        }
        Err(protocol_error(
            CODEX_KIND,
            "codex app-server frame is neither a request, a response, nor a notification",
        ))
    }

    fn external_session_id(&self) -> Option<String> {
        self.external_session_id.clone()
    }

    fn handshake_complete(&self) -> bool {
        self.initialized && self.thread_ready
    }
}

/// Codex app-server protocol implementation.
pub struct CodexProtocol {
    resolver: BinaryResolver,
    launch_args: Vec<String>,
    next_request_id: AtomicU64,
}

impl CodexProtocol {
    /// Creates a protocol from driver configuration.
    pub fn new(config: CodexConfig) -> Self {
        let mut resolver = BinaryResolver::new("codex");
        if let Some(path) = config.binary_path {
            resolver = resolver.with_explicit_path(path);
        }
        Self {
            resolver,
            launch_args: config.launch_args,
            next_request_id: AtomicU64::new(THREAD_REQUEST_ID + 1),
        }
    }

    fn next_id(&self) -> u64 {
        self.next_request_id.fetch_add(1, Ordering::Relaxed)
    }
}

impl StdioProtocol for CodexProtocol {
    fn driver_kind(&self) -> ProviderDriverKind {
        CODEX_KIND
    }

    fn display_name(&self) -> String {
        "Codex".to_string()
    }

    fn resolver(&self) -> &BinaryResolver {
        &self.resolver
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            streaming: true,
            tool_calls: true,
            mcp_stdio_bridge: true,
            session_resume: true,
            session_list: true,
            slash_commands: true,
            permission_arbitration: true,
            images: true,
            supports_acp_v2: false,
        }
    }

    fn runtime_modes(&self) -> Vec<RuntimeMode> {
        vec![
            RuntimeMode::ApprovalRequired,
            RuntimeMode::AutoAcceptEdits,
            RuntimeMode::Auto,
            RuntimeMode::FullAccess,
        ]
    }

    fn models(&self) -> Vec<ProviderModelInfo> {
        vec![ProviderModelInfo {
            id: "gpt-5-codex".to_string(),
            label: Some("GPT-5 Codex".to_string()),
            options: Vec::new(),
            supports_images: true,
            supports_streaming: true,
            ..ProviderModelInfo::default()
        }]
    }

    fn constraints(&self) -> Vec<String> {
        vec!["requires an authenticated `codex` CLI exposing `app-server`".to_string()]
    }

    fn spawn_spec(&self, request: &SessionStartRequest) -> ProviderResult<SpawnSpec> {
        let program = resolve_program_for(&self.resolver, &request.options)?;
        let launch_args = match option_value(&request.options, OPTION_LAUNCH_ARGS) {
            Some(raw) => split_launch_args(&raw),
            None => self.launch_args.clone(),
        };
        Ok(SpawnSpec::new(program)
            .args(build_codex_launch_args(&launch_args))
            .with_cwd(request.cwd.clone())
            .with_env(&request.env))
    }

    fn prelude_frames(&self, request: &SessionStartRequest) -> ProviderResult<Vec<Value>> {
        let initialize = json!({
            "jsonrpc": "2.0",
            "id": INITIALIZE_REQUEST_ID,
            "method": "initialize",
            "params": {
                "clientInfo": {
                    "name": "romulus",
                    "title": "Romulus",
                    "version": env!("CARGO_PKG_VERSION"),
                },
            },
        });
        let method = if request.resume_provider_session_id.is_some() {
            "thread/resume"
        } else {
            "thread/start"
        };
        let thread = json!({
            "jsonrpc": "2.0",
            "id": THREAD_REQUEST_ID,
            "method": method,
            "params": build_codex_thread_params(request),
        });
        Ok(vec![initialize, thread])
    }

    fn needs_handshake(&self) -> bool {
        true
    }

    fn prompt_frames(
        &self,
        request: &TurnRequest,
        external_session_id: Option<&str>,
    ) -> ProviderResult<Vec<Value>> {
        let thread_id = match external_session_id {
            Some(thread_id) => thread_id.to_string(),
            None => {
                return Err(protocol_error(
                    CODEX_KIND,
                    "codex turn requires a thread id from the app-server handshake",
                ));
            }
        };
        Ok(vec![json!({
            "jsonrpc": "2.0",
            "id": self.next_id(),
            "method": "turn/start",
            "params": build_codex_turn_params(request, &thread_id),
        })])
    }

    fn interrupt_frames(
        &self,
        turn_id: &str,
        external_session_id: Option<&str>,
    ) -> ProviderResult<Vec<Value>> {
        let Some(thread_id) = external_session_id else {
            return Ok(Vec::new());
        };
        Ok(vec![json!({
            "jsonrpc": "2.0",
            "id": self.next_id(),
            "method": "turn/interrupt",
            "params": { "threadId": thread_id, "turnId": turn_id },
        })])
    }

    fn permission_frame(
        &self,
        request_id: &str,
        decision: &PermissionDecision,
    ) -> ProviderResult<Value> {
        let result = if decision.allow {
            json!({ "decision": "approved" })
        } else {
            json!({
                "decision": "denied",
                "reason": decision
                    .reason
                    .clone()
                    .unwrap_or_else(|| "The user denied this request.".to_string()),
            })
        };
        Ok(json!({
            "jsonrpc": "2.0",
            "id": json_id(request_id),
            "result": result,
        }))
    }

    fn parser(&self) -> Box<dyn FrameParser> {
        Box::new(CodexRpcParser::new())
    }
}

/// Direct native Codex app-server driver.
pub struct CodexDriver {
    engine: StdioDriver,
}

impl CodexDriver {
    /// Creates a driver using PATH discovery for `codex`.
    pub fn new(provider_instance_id: impl Into<String>) -> Self {
        Self::with_config(provider_instance_id, CodexConfig::default())
    }

    /// Creates a driver from explicit configuration.
    pub fn with_config(provider_instance_id: impl Into<String>, config: CodexConfig) -> Self {
        Self {
            engine: StdioDriver::new(
                provider_instance_id,
                std::sync::Arc::new(CodexProtocol::new(config)),
            ),
        }
    }

    /// Returns the protocol for parser and argument assertions.
    pub fn protocol(config: CodexConfig) -> CodexProtocol {
        CodexProtocol::new(config)
    }

    /// Returns the underlying engine.
    pub fn engine(&self) -> &StdioDriver {
        &self.engine
    }
}

impl_direct_driver!(CodexDriver);

/// Aggregates the token usage reported by one `turn` payload.
pub fn codex_turn_usage(turn: &Value) -> Option<TokenUsage> {
    turn_usage(turn)
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn codex_home_watcher_ignores_inner_writes_but_detects_replacement() {
        let root = tempdir().expect("tempdir");
        let codex_home = root.path().join(".codex");
        std::fs::create_dir(&codex_home).expect("create codex home");
        let mut watcher = CodexHomeWatcherState::new(codex_home.clone());

        // Writing a file inside .codex triggers a Change event on Windows without replacing the dir.
        std::fs::write(codex_home.join("history.jsonl"), "{}\n").expect("write history");
        assert!(!watcher.should_reprobe(CodexHomeEventKind::Change, Some(".codex")));
        // Unrelated sibling entry events are ignored outright.
        assert!(!watcher.should_reprobe(CodexHomeEventKind::Rename, Some("other")));
        // Explicit rename or removal/replacement triggers reprobe.
        assert!(watcher.should_reprobe(CodexHomeEventKind::Rename, Some(".codex")));
        std::fs::remove_dir_all(&codex_home).expect("remove codex home");
        assert!(watcher.should_reprobe(CodexHomeEventKind::Change, Some(".codex")));
    }

    #[test]
    fn codex_parses_managed_requirement_rejections_including_granular_policies() {
        let simple = parse_codex_requirement_rejection(
            "invalid value for `approval_policy`: `Never` is not in the allowed set [OnRequest]",
        )
        .expect("simple rejection");
        assert_eq!(simple.field, "approval_policy");
        assert_eq!(simple.variant, "Never");

        let tuple_granular = parse_codex_requirement_rejection(
            "invalid value for `approval_policy`: `Granular(GranularApprovalConfig { sandbox_approval: true, rules: false })` is not in the allowed set [OnRequest]",
        )
        .expect("tuple granular rejection");
        assert_eq!(tuple_granular.field, "approval_policy");
        assert_eq!(tuple_granular.variant, "Granular");

        let struct_granular = parse_codex_requirement_rejection(
            "invalid value for `sandbox_mode`: `WorkspaceWrite { network_access: true }` is not in the allowed set [ReadOnly]",
        )
        .expect("struct granular rejection");
        assert_eq!(struct_granular.field, "sandbox_mode");
        assert_eq!(struct_granular.variant, "WorkspaceWrite");

        let mut parser = CodexRpcParser::new();
        let err = parser
            .parse_frame(
                &json!({
                    "jsonrpc": "2.0",
                    "id": THREAD_REQUEST_ID,
                    "error": {
                        "code": -32600,
                        "message": "invalid value for `approval_policy`: `Granular { rules: true }` is not in the allowed set [OnRequest]"
                    }
                }),
                &FrameContext {
                    session_id: "s-1",
                    turn_id: "t-1",
                },
            )
            .expect_err("granular policy rejection must surface PermissionDenied");
        assert!(matches!(err, ProviderError::PermissionDenied { .. }));
        assert!(err.to_string().contains("Granular"));
    }

    fn token_usage_frame(last: Value, total: Value, window: Value) -> Value {
        json!({
            "jsonrpc": "2.0",
            "method": "thread/tokenUsage/updated",
            "params": {
                "threadId": "th_1",
                "turnId": "turn-1",
                "tokenUsage": { "last": last, "total": total, "modelContextWindow": window }
            }
        })
    }

    fn breakdown(input: u64, cached: u64, output: u64, reasoning: u64) -> Value {
        json!({
            "inputTokens": input,
            "cachedInputTokens": cached,
            "outputTokens": output,
            "reasoningOutputTokens": reasoning,
            "totalTokens": input + output
        })
    }

    #[test]
    fn codex_token_usage_updates_report_live_context_and_turn_totals() {
        let context = FrameContext {
            session_id: "s-1",
            turn_id: "t-1",
        };
        let mut parser = CodexRpcParser::new();
        // A resumed thread already spent 1000 tokens before this turn's first request.
        let first = parser
            .parse_frame(
                &token_usage_frame(
                    breakdown(1200, 800, 100, 40),
                    breakdown(2000, 1200, 300, 60),
                    json!(272_000),
                ),
                &context,
            )
            .expect("first usage update");
        assert_eq!(
            first,
            vec![ProviderEvent::ContextUsage {
                turn_id: "t-1".to_string(),
                used: 1300,
                size: Some(272_000),
                max_output: None,
            }]
        );
        let second = parser
            .parse_frame(
                &token_usage_frame(
                    breakdown(1500, 1300, 200, 0),
                    breakdown(3500, 2500, 500, 60),
                    Value::Null,
                ),
                &context,
            )
            .expect("second usage update");
        assert!(matches!(
            second.first(),
            Some(ProviderEvent::ContextUsage {
                used: 1700,
                size: None,
                ..
            })
        ));

        let completed = parser
            .parse_frame(
                &json!({
                    "jsonrpc": "2.0",
                    "method": "turn/completed",
                    "params": { "turn": { "id": "turn-1", "status": "completed" } }
                }),
                &context,
            )
            .expect("turn completed");
        match completed.first() {
            Some(ProviderEvent::TurnCompleted { usage, .. }) => {
                let usage = usage.as_ref().expect("accumulated turn usage");
                // Both requests of the turn: totals minus the pre-turn baseline (800 in, 200 out).
                assert_eq!(usage.input_tokens, 2700);
                assert_eq!(usage.cache_read_tokens, 2100);
                assert_eq!(usage.output_tokens, 300);
                assert_eq!(usage.reasoning_tokens, Some(40));
            }
            other => panic!("unexpected completion: {other:?}"),
        }

        // The next turn starts from a fresh baseline, and no update means no invented usage.
        let idle = parser
            .parse_frame(
                &json!({
                    "jsonrpc": "2.0",
                    "method": "turn/completed",
                    "params": { "turn": { "id": "turn-2", "status": "completed" } }
                }),
                &context,
            )
            .expect("second completion");
        assert!(matches!(
            idle.first(),
            Some(ProviderEvent::TurnCompleted { usage: None, .. })
        ));
    }

    #[test]
    fn codex_explicit_turn_usage_wins_over_accumulated_totals() {
        let context = FrameContext {
            session_id: "s-1",
            turn_id: "t-1",
        };
        let mut parser = CodexRpcParser::new();
        parser
            .parse_frame(
                &token_usage_frame(
                    breakdown(10, 0, 5, 0),
                    breakdown(10, 0, 5, 0),
                    json!(500_000),
                ),
                &context,
            )
            .expect("usage update");
        let completed = parser
            .parse_frame(
                &json!({
                    "jsonrpc": "2.0",
                    "method": "turn/completed",
                    "params": {
                        "turn": {
                            "status": "completed",
                            "usage": { "input_tokens": 7, "output_tokens": 3, "reasoning_output_tokens": 1 }
                        }
                    }
                }),
                &context,
            )
            .expect("turn completed");
        match completed.first() {
            Some(ProviderEvent::TurnCompleted {
                usage: Some(usage), ..
            }) => {
                assert_eq!(usage.input_tokens, 7);
                assert_eq!(usage.reasoning_tokens, Some(1));
            }
            other => panic!("unexpected completion: {other:?}"),
        }
        assert_eq!(
            CodexTokenBreakdown::from_value(&json!({ "inputTokens": 4, "outputTokens": 2 })),
            Some(CodexTokenBreakdown {
                input_tokens: 4,
                output_tokens: 2,
                total_tokens: 6,
                ..CodexTokenBreakdown::default()
            })
        );
        assert_eq!(CodexTokenBreakdown::from_value(&json!({})), None);
    }
}
