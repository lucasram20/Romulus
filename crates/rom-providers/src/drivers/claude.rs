//! Claude Code driver: drives the `claude` CLI over its bidirectional `stream-json`
//! NDJSON protocol, with zero Node.js and zero `@anthropic-ai/claude-agent-sdk`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::adapter::{
    McpBridgeInjection, PermissionDecision, ProviderCapabilities, ProviderDriverKind,
    ProviderEvent, ProviderModelInfo, RuntimeMode, SessionStartRequest, TokenUsage, TurnRequest,
};
use crate::error::ProviderResult;

use super::process::{
    BinaryResolver, FrameContext, FrameParser, OPTION_LAUNCH_ARGS, SpawnSpec, StdioDriver,
    StdioProtocol, impl_direct_driver, json_string, json_u64, option_value, protocol_error,
    resolve_program_for, split_launch_args, str_args,
};

const CLAUDE_KIND: ProviderDriverKind = ProviderDriverKind::Claude;

/// Construction options for the Claude Code CLI driver.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaudeConfig {
    /// Explicit `claude` executable path (bypasses PATH lookup).
    pub binary_path: Option<PathBuf>,
    /// Extra CLI arguments appended after the protocol arguments.
    pub launch_args: Vec<String>,
}

impl ClaudeConfig {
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

/// Maps a Romulus runtime mode to the matching `claude --permission-mode` flag value.
///
/// Claude exposes `default`, `acceptEdits`, `bypassPermissions`, and `plan`. Romulus
/// `auto` stays on `acceptEdits` because Claude has no distinct supervised-auto mode
/// between edit auto-accept and a full permission bypass.
pub fn claude_permission_mode(runtime_mode: RuntimeMode) -> &'static str {
    match runtime_mode {
        RuntimeMode::ApprovalRequired => "default",
        RuntimeMode::AutoAcceptEdits => "acceptEdits",
        RuntimeMode::Auto => "acceptEdits",
        RuntimeMode::FullAccess => "bypassPermissions",
    }
}

/// Serializes the MCP bridge injection list into the `--mcp-config` payload.
pub fn claude_mcp_config(servers: &[McpBridgeInjection]) -> Option<String> {
    if servers.is_empty() {
        return None;
    }
    let mut entries = serde_json::Map::new();
    for server in servers {
        let entry = match &server.http_url {
            Some(url) => json!({ "type": "http", "url": url }),
            None => json!({
                "command": server.command,
                "args": server.args,
                "env": server.env,
            }),
        };
        entries.insert(server.server_name.clone(), entry);
    }
    serde_json::to_string(&json!({ "mcpServers": Value::Object(entries) })).ok()
}

/// Builds the exact `claude` argument list for one session.
pub fn build_claude_session_args(
    request: &SessionStartRequest,
    launch_args: &[String],
) -> Vec<String> {
    let mut args = str_args(&[
        "--print",
        "--verbose",
        "--output-format",
        "stream-json",
        "--input-format",
        "stream-json",
    ]);
    args.push("--permission-mode".to_string());
    args.push(claude_permission_mode(request.runtime_mode).to_string());
    if let Some(model) = request
        .model
        .as_deref()
        .filter(|model| !model.trim().is_empty())
    {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    if let Some(resume) = request.resume_provider_session_id.as_deref() {
        args.push("--resume".to_string());
        args.push(resume.to_string());
    }
    if let Some(config) = claude_mcp_config(&request.mcp_servers) {
        args.push("--mcp-config".to_string());
        args.push(config);
    }
    args.extend_from_slice(launch_args);
    args
}

fn prompt_content(request: &TurnRequest) -> Value {
    let mut blocks = vec![json!({ "type": "text", "text": request.prompt })];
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
        blocks.push(json!({ "type": "text", "text": text }));
    }
    Value::Array(blocks)
}

fn parse_usage(frame: &Value) -> Option<TokenUsage> {
    let usage = frame.get("usage")?;
    let cache_read = json_u64(usage, "cache_read_input_tokens").unwrap_or_default();
    let cache_write = json_u64(usage, "cache_creation_input_tokens")
        .or_else(|| json_u64(usage, "cache_write_input_tokens"))
        .unwrap_or_default();
    let uncached_input = json_u64(usage, "input_tokens").unwrap_or_default();
    Some(TokenUsage {
        // Anthropic counts cache reads and writes apart from `input_tokens`; fold them in.
        input_tokens: uncached_input
            .saturating_add(cache_read)
            .saturating_add(cache_write),
        output_tokens: json_u64(usage, "output_tokens").unwrap_or_default(),
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
        cost_usd: frame.get("total_cost_usd").and_then(Value::as_f64),
        reasoning_tokens: None,
    })
}

/// Tokens one Anthropic request occupies in the context window: the prompt, cached or not,
/// plus the reply.
fn context_tokens(usage: &Value) -> Option<u64> {
    let input = json_u64(usage, "input_tokens")?;
    Some(
        [
            json_u64(usage, "cache_read_input_tokens"),
            json_u64(usage, "cache_creation_input_tokens"),
            json_u64(usage, "output_tokens"),
        ]
        .into_iter()
        .flatten()
        .fold(input, u64::saturating_add),
    )
}

/// Context window and output cap from a `result` frame's `modelUsage`, preferring `model`.
fn model_usage_limits(frame: &Value, model: Option<&str>) -> (Option<u64>, Option<u64>) {
    let Some(entries) = frame.get("modelUsage").and_then(Value::as_object) else {
        return (None, None);
    };
    let entry = model.and_then(|model| entries.get(model)).or_else(|| {
        entries
            .values()
            .max_by_key(|entry| json_u64(entry, "contextWindow").unwrap_or_default())
    });
    let Some(entry) = entry else {
        return (None, None);
    };
    (
        json_u64(entry, "contextWindow").filter(|tokens| *tokens > 0),
        json_u64(entry, "maxOutputTokens").filter(|tokens| *tokens > 0),
    )
}

fn parse_content_blocks(content: &Value, turn_id: &str) -> Vec<ProviderEvent> {
    let mut events = Vec::new();
    let Some(blocks) = content.as_array() else {
        return events;
    };
    for block in blocks {
        let block_type = json_string(block, "type").unwrap_or_default();
        match block_type.as_str() {
            "text" => {
                if let Some(text) = json_string(block, "text") {
                    events.push(ProviderEvent::TextDelta {
                        turn_id: turn_id.to_string(),
                        text,
                    });
                }
            }
            "thinking" => {
                if let Some(text) = json_string(block, "thinking") {
                    events.push(ProviderEvent::ThinkingDelta {
                        turn_id: turn_id.to_string(),
                        text,
                    });
                }
            }
            "tool_use" => {
                events.push(ProviderEvent::ToolCallStarted {
                    turn_id: turn_id.to_string(),
                    call_id: json_string(block, "id").unwrap_or_default(),
                    tool_name: json_string(block, "name").unwrap_or_default(),
                    arguments: block.get("input").cloned().unwrap_or(Value::Null),
                });
            }
            "tool_result" => {
                let is_error = block
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                events.push(ProviderEvent::ToolCallCompleted {
                    turn_id: turn_id.to_string(),
                    call_id: json_string(block, "tool_use_id").unwrap_or_default(),
                    success: !is_error,
                    output: block.get("content").cloned().unwrap_or(Value::Null),
                });
            }
            other => {
                tracing::debug!(
                    target: "rom_providers::drivers::claude",
                    "ignoring assistant content block {other}"
                );
            }
        }
    }
    events
}

fn parse_stream_event(frame: &Value, turn_id: &str) -> Vec<ProviderEvent> {
    let mut events = Vec::new();
    let Some(event) = frame.get("event") else {
        return events;
    };
    if json_string(event, "type").as_deref() != Some("content_block_delta") {
        return events;
    }
    let Some(delta) = event.get("delta") else {
        return events;
    };
    match json_string(delta, "type").unwrap_or_default().as_str() {
        "text_delta" => {
            if let Some(text) = json_string(delta, "text") {
                events.push(ProviderEvent::TextDelta {
                    turn_id: turn_id.to_string(),
                    text,
                });
            }
        }
        "thinking_delta" => {
            if let Some(text) = json_string(delta, "thinking") {
                events.push(ProviderEvent::ThinkingDelta {
                    turn_id: turn_id.to_string(),
                    text,
                });
            }
        }
        _ => {}
    }
    events
}

fn parse_control_request(frame: &Value, turn_id: &str) -> Vec<ProviderEvent> {
    let Some(request) = frame.get("request") else {
        return Vec::new();
    };
    let subtype = json_string(request, "subtype").unwrap_or_default();
    if subtype != "can_use_tool" {
        tracing::debug!(
            target: "rom_providers::drivers::claude",
            "ignoring control_request subtype {subtype}"
        );
        return Vec::new();
    }
    let action = json_string(request, "tool_name").unwrap_or_else(|| subtype.clone());
    let summary = json_string(request, "display_name").or_else(|| {
        request
            .get("input")
            .map(|input| input.to_string())
            .filter(|rendered| rendered.len() <= 240)
    });
    vec![ProviderEvent::PermissionRequested {
        turn_id: turn_id.to_string(),
        request_id: json_string(frame, "request_id").unwrap_or_default(),
        action,
        summary,
        details: request.get("input").cloned().unwrap_or(Value::Null),
    }]
}

fn parse_result(
    frame: &Value,
    turn_id: &str,
    context: Option<(u64, Option<&str>)>,
) -> ProviderResult<Vec<ProviderEvent>> {
    let subtype = json_string(frame, "subtype").unwrap_or_default();
    let is_error = frame
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let usage = parse_usage(frame);
    if is_error || subtype.starts_with("error") {
        let message = json_string(frame, "result").unwrap_or_else(|| {
            if subtype.is_empty() {
                "claude reported an unspecified turn failure".to_string()
            } else {
                subtype.clone()
            }
        });
        return Ok(vec![ProviderEvent::TurnFailed {
            turn_id: turn_id.to_string(),
            message,
            recoverable: subtype == "error_max_turns",
        }]);
    }
    let mut events = Vec::with_capacity(2);
    if let Some((used, model)) = context {
        let (size, max_output) = model_usage_limits(frame, model);
        events.push(ProviderEvent::ContextUsage {
            turn_id: turn_id.to_string(),
            used,
            size,
            max_output,
        });
    }
    events.push(ProviderEvent::TurnCompleted {
        turn_id: turn_id.to_string(),
        stop_reason: json_string(frame, "stop_reason").or(Some(subtype)),
        usage,
    });
    Ok(events)
}

/// Pure `stream-json` frame parser for the Claude Code CLI.
#[derive(Debug, Default)]
pub struct ClaudeStreamParser {
    external_session_id: Option<String>,
    /// Context tokens of the latest main-agent request, reported when the turn ends.
    last_context_tokens: Option<u64>,
    /// Model of the latest main-agent request, used to pick its `modelUsage` entry.
    last_model: Option<String>,
}

impl ClaudeStreamParser {
    /// Creates an empty parser.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the provider session id learned from `system/init`.
    pub fn session_id(&self) -> Option<&str> {
        self.external_session_id.as_deref()
    }
}

impl FrameParser for ClaudeStreamParser {
    fn parse_frame(
        &mut self,
        frame: &Value,
        context: &FrameContext<'_>,
    ) -> ProviderResult<Vec<ProviderEvent>> {
        let Some(frame_type) = json_string(frame, "type") else {
            return Err(protocol_error(
                CLAUDE_KIND,
                "stream-json frame is missing a string `type` field",
            ));
        };
        match frame_type.as_str() {
            "system" => {
                let mut events = Vec::new();
                if json_string(frame, "subtype").as_deref() != Some("init") {
                    return Ok(events);
                }
                if let Some(session_id) = json_string(frame, "session_id") {
                    self.external_session_id = Some(session_id.clone());
                    events.push(ProviderEvent::SessionStarted {
                        session_id: context.session_id.to_string(),
                        external_session_id: Some(session_id),
                        protocol_version: json_string(frame, "protocol_version"),
                    });
                }
                let commands = frame
                    .get("slash_commands")
                    .and_then(Value::as_array)
                    .map(|entries| {
                        entries
                            .iter()
                            .filter_map(|entry| entry.as_str().map(ToString::to_string))
                            .collect::<Vec<String>>()
                    })
                    .unwrap_or_default();
                if !commands.is_empty() {
                    events.push(ProviderEvent::SlashCommandsDiscovered { commands });
                }
                Ok(events)
            }
            "assistant" => {
                let message = frame.get("message");
                // Subagent messages carry a `parent_tool_use_id`; only the main agent fills
                // the thread's context window.
                let main_agent = frame.get("parent_tool_use_id").is_none_or(Value::is_null);
                if main_agent && let Some(message) = message {
                    if let Some(tokens) = message.get("usage").and_then(context_tokens) {
                        self.last_context_tokens = Some(tokens);
                    }
                    if let Some(model) = json_string(message, "model") {
                        self.last_model = Some(model);
                    }
                }
                let content = message
                    .and_then(|message| message.get("content"))
                    .cloned()
                    .unwrap_or(Value::Null);
                match content {
                    Value::String(text) => Ok(vec![ProviderEvent::TextDelta {
                        turn_id: context.turn_id.to_string(),
                        text,
                    }]),
                    other => Ok(parse_content_blocks(&other, context.turn_id)),
                }
            }
            "user" => {
                let content = frame
                    .get("message")
                    .and_then(|message| message.get("content"))
                    .cloned()
                    .unwrap_or(Value::Null);
                Ok(parse_content_blocks(&content, context.turn_id))
            }
            "control_request" => Ok(parse_control_request(frame, context.turn_id)),
            "control_response" => Ok(Vec::new()),
            "stream_event" => Ok(parse_stream_event(frame, context.turn_id)),
            "result" => {
                let main_context = self
                    .last_context_tokens
                    .take()
                    .map(|used| (used, self.last_model.as_deref()));
                parse_result(frame, context.turn_id, main_context)
            }
            other => {
                tracing::debug!(
                    target: "rom_providers::drivers::claude",
                    "ignoring stream-json frame type {other}"
                );
                Ok(Vec::new())
            }
        }
    }

    fn external_session_id(&self) -> Option<String> {
        self.external_session_id.clone()
    }
}

/// Claude Code CLI protocol implementation.
pub struct ClaudeProtocol {
    resolver: BinaryResolver,
    launch_args: Vec<String>,
}

impl ClaudeProtocol {
    /// Creates a protocol from driver configuration.
    pub fn new(config: ClaudeConfig) -> Self {
        let mut resolver = BinaryResolver::new("claude");
        if let Some(path) = config.binary_path {
            resolver = resolver.with_explicit_path(path);
        }
        Self {
            resolver,
            launch_args: config.launch_args,
        }
    }

    /// Returns the launch arguments applied to every session.
    pub fn launch_args(&self) -> &[String] {
        &self.launch_args
    }
}

impl StdioProtocol for ClaudeProtocol {
    fn driver_kind(&self) -> ProviderDriverKind {
        CLAUDE_KIND
    }

    fn display_name(&self) -> String {
        "Claude Code".to_string()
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
            session_list: false,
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
            id: "claude-sonnet-4-6".to_string(),
            label: Some("Claude Sonnet 4.6".to_string()),
            options: Vec::new(),
            supports_images: true,
            supports_streaming: true,
            ..ProviderModelInfo::default()
        }]
    }

    fn constraints(&self) -> Vec<String> {
        vec!["requires an authenticated `claude` CLI on PATH".to_string()]
    }

    fn spawn_spec(&self, request: &SessionStartRequest) -> ProviderResult<SpawnSpec> {
        let program = resolve_program_for(&self.resolver, &request.options)?;
        let launch_args = match option_value(&request.options, OPTION_LAUNCH_ARGS) {
            Some(raw) => split_launch_args(&raw),
            None => self.launch_args.clone(),
        };
        Ok(SpawnSpec::new(program)
            .args(build_claude_session_args(request, &launch_args))
            .with_cwd(request.cwd.clone())
            .with_env(&request.env))
    }

    fn prompt_frames(
        &self,
        request: &TurnRequest,
        external_session_id: Option<&str>,
    ) -> ProviderResult<Vec<Value>> {
        let mut frame = json!({
            "type": "user",
            "message": { "role": "user", "content": prompt_content(request) },
            "parent_tool_use_id": Value::Null,
        });
        if let (Some(session_id), Some(object)) = (external_session_id, frame.as_object_mut()) {
            object.insert(
                "session_id".to_string(),
                Value::from(session_id.to_string()),
            );
        }
        Ok(vec![frame])
    }

    fn interrupt_frames(
        &self,
        turn_id: &str,
        _external_session_id: Option<&str>,
    ) -> ProviderResult<Vec<Value>> {
        Ok(vec![json!({
            "type": "control_request",
            "request_id": format!("interrupt-{turn_id}"),
            "request": { "subtype": "interrupt" },
        })])
    }

    fn permission_frame(
        &self,
        request_id: &str,
        decision: &PermissionDecision,
    ) -> ProviderResult<Value> {
        let response = if decision.allow {
            let mut object = serde_json::Map::new();
            object.insert("behavior".to_string(), Value::from("allow"));
            object.insert(
                "updatedInput".to_string(),
                Value::Object(serde_json::Map::new()),
            );
            if let Some(scope) = &decision.scope {
                object.insert("scope".to_string(), Value::from(scope.clone()));
            }
            Value::Object(object)
        } else {
            let mut object = serde_json::Map::new();
            object.insert("behavior".to_string(), Value::from("deny"));
            object.insert(
                "message".to_string(),
                Value::from(
                    decision
                        .reason
                        .clone()
                        .unwrap_or_else(|| "The user denied this request.".to_string()),
                ),
            );
            Value::Object(object)
        };
        Ok(json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": response,
            },
        }))
    }

    fn parser(&self) -> Box<dyn FrameParser> {
        Box::new(ClaudeStreamParser::new())
    }
}

/// Direct native Claude Code driver.
pub struct ClaudeDriver {
    engine: StdioDriver,
}

impl ClaudeDriver {
    /// Creates a driver using PATH discovery for `claude`.
    pub fn new(provider_instance_id: impl Into<String>) -> Self {
        Self::with_config(provider_instance_id, ClaudeConfig::default())
    }

    /// Creates a driver from explicit configuration.
    pub fn with_config(provider_instance_id: impl Into<String>, config: ClaudeConfig) -> Self {
        Self {
            engine: StdioDriver::new(
                provider_instance_id,
                std::sync::Arc::new(ClaudeProtocol::new(config)),
            ),
        }
    }

    /// Returns the protocol for parser and argument assertions.
    pub fn protocol(config: ClaudeConfig) -> ClaudeProtocol {
        ClaudeProtocol::new(config)
    }

    /// Returns the underlying engine.
    pub fn engine(&self) -> &StdioDriver {
        &self.engine
    }
}

impl_direct_driver!(ClaudeDriver);

/// Effective launch policy for a live Claude process, separating core runtime
/// settings from the workspace repository list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeQueryPolicy {
    pub runtime_mode: RuntimeMode,
    pub model: Option<String>,
    pub mcp_server_names: Vec<String>,
    pub launch_args: Vec<String>,
    pub workspace_folders: Vec<PathBuf>,
}

impl ClaudeQueryPolicy {
    /// Stable key capturing all policy settings except workspace folders.
    pub fn policy_key_without_workspace(&self) -> String {
        let mut servers = self.mcp_server_names.clone();
        servers.sort();
        servers.dedup();
        json!({
            "runtimeMode": claude_permission_mode(self.runtime_mode),
            "model": self.model.as_deref().unwrap_or(""),
            "mcpServers": servers,
            "launchArgs": self.launch_args,
        })
        .to_string()
    }

    /// Stable key capturing all policy settings including workspace folders.
    pub fn policy_key(&self) -> String {
        let mut folders: Vec<String> = self
            .workspace_folders
            .iter()
            .map(|folder| folder.to_string_lossy().into_owned())
            .collect();
        folders.sort();
        folders.dedup();
        json!({
            "base": self.policy_key_without_workspace(),
            "workspaceFolders": folders,
        })
        .to_string()
    }
}

/// Decision for handling an incoming send against an existing live Claude process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaudeProcessAction {
    /// Policy is unchanged; keep sending on the live process.
    ReuseLiveProcess,
    /// Only the repository/workspace folder list changed while background work is active;
    /// keep sending on the live process so background work is not disrupted or blocked.
    DeferWorkspaceChangeForBackgroundWork,
    /// Core policy changed or no background work prevents replacing the process.
    ReplaceProcess,
}

/// Decides whether an incoming Claude send can continue on the existing live process.
///
/// A changed repository list alone must not block or restart a Claude process that is
/// currently executing background work; a subsequent process picks up the new folder list.
pub fn decide_claude_process_action(
    existing_policy: &ClaudeQueryPolicy,
    incoming_policy: &ClaudeQueryPolicy,
    same_native_thread: bool,
    stopping: bool,
    has_background_work: bool,
) -> ClaudeProcessAction {
    if !same_native_thread || stopping {
        return ClaudeProcessAction::ReplaceProcess;
    }
    let existing_full = existing_policy.policy_key();
    let incoming_full = incoming_policy.policy_key();
    if existing_full == incoming_full {
        return ClaudeProcessAction::ReuseLiveProcess;
    }
    if has_background_work
        && existing_policy.policy_key_without_workspace()
            == incoming_policy.policy_key_without_workspace()
    {
        return ClaudeProcessAction::DeferWorkspaceChangeForBackgroundWork;
    }
    ClaudeProcessAction::ReplaceProcess
}

/// Applies session-request launch-argument overrides on top of driver configuration.
pub fn claude_effective_launch_args(
    config: &ClaudeConfig,
    options: &BTreeMap<String, String>,
) -> Vec<String> {
    match option_value(options, OPTION_LAUNCH_ARGS) {
        Some(raw) => split_launch_args(&raw),
        None => config.launch_args.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_policy(folders: &[&str], runtime_mode: RuntimeMode) -> ClaudeQueryPolicy {
        ClaudeQueryPolicy {
            runtime_mode,
            model: Some("claude-opus-5-5".to_string()),
            mcp_server_names: vec!["romulus".to_string()],
            launch_args: Vec::new(),
            workspace_folders: folders.iter().map(PathBuf::from).collect(),
        }
    }

    #[test]
    fn changed_repository_list_does_not_block_claude_sends_during_background_work() {
        let existing = sample_policy(&["/repo-a"], RuntimeMode::AutoAcceptEdits);
        let updated_repos = sample_policy(&["/repo-a", "/repo-b"], RuntimeMode::AutoAcceptEdits);
        let updated_mode = sample_policy(&["/repo-a", "/repo-b"], RuntimeMode::FullAccess);

        assert_eq!(
            decide_claude_process_action(&existing, &updated_repos, true, false, true),
            ClaudeProcessAction::DeferWorkspaceChangeForBackgroundWork
        );
        // Without active background work, the new repository list replaces the process normally.
        assert_eq!(
            decide_claude_process_action(&existing, &updated_repos, true, false, false),
            ClaudeProcessAction::ReplaceProcess
        );
        // Core policy changes still replace even when background work is running.
        assert_eq!(
            decide_claude_process_action(&existing, &updated_mode, true, false, true),
            ClaudeProcessAction::ReplaceProcess
        );
    }

    fn context() -> FrameContext<'static> {
        FrameContext {
            session_id: "s-1",
            turn_id: "t-1",
        }
    }

    #[test]
    fn claude_usage_folds_cache_reads_and_writes_into_input() {
        let usage = parse_usage(&json!({
            "total_cost_usd": 0.5,
            "usage": {
                "input_tokens": 10,
                "cache_read_input_tokens": 900,
                "cache_creation_input_tokens": 90,
                "output_tokens": 40
            }
        }))
        .expect("usage");
        assert_eq!(usage.input_tokens, 1000);
        assert_eq!(usage.cache_read_tokens, 900);
        assert_eq!(usage.cache_write_tokens, 90);
        assert_eq!(usage.output_tokens, 40);
        assert_eq!(usage.cost_usd, Some(0.5));
        assert!(parse_usage(&json!({})).is_none());

        let wire = usage.to_turn_token_usage();
        assert_eq!(wire.input_tokens, 1000);
        assert_eq!(wire.cached_input_tokens, Some(900));
        assert_eq!(wire.cache_creation_tokens, Some(90));
    }

    #[test]
    fn claude_result_reports_main_agent_context_and_model_limits() {
        let mut parser = ClaudeStreamParser::new();
        let assistant = json!({
            "type": "assistant",
            "parent_tool_use_id": null,
            "message": {
                "model": "claude-opus-5-5",
                "content": [{ "type": "text", "text": "done" }],
                "usage": {
                    "input_tokens": 5,
                    "cache_read_input_tokens": 50_000,
                    "cache_creation_input_tokens": 2_000,
                    "output_tokens": 995
                }
            }
        });
        parser
            .parse_frame(&assistant, &context())
            .expect("assistant");
        // A subagent request never replaces the main agent's context occupancy.
        let subagent = json!({
            "type": "assistant",
            "parent_tool_use_id": "toolu_task",
            "message": {
                "model": "claude-haiku-5-5",
                "content": [],
                "usage": { "input_tokens": 1, "output_tokens": 1 }
            }
        });
        parser.parse_frame(&subagent, &context()).expect("subagent");

        let result = json!({
            "type": "result",
            "subtype": "success",
            "usage": { "input_tokens": 5, "output_tokens": 995 },
            "modelUsage": {
                "claude-haiku-5-5": { "contextWindow": 200_000, "maxOutputTokens": 64_000 },
                "claude-opus-5-5": { "contextWindow": 1_000_000, "maxOutputTokens": 128_000 }
            }
        });
        let events = parser.parse_frame(&result, &context()).expect("result");
        assert_eq!(
            events.first(),
            Some(&ProviderEvent::ContextUsage {
                turn_id: "t-1".to_string(),
                used: 53_000,
                size: Some(1_000_000),
                max_output: Some(128_000),
            })
        );
        assert!(matches!(
            events.get(1),
            Some(ProviderEvent::TurnCompleted { .. })
        ));

        // The occupancy is consumed by the result, so a bare result reports no context.
        let bare = parser
            .parse_frame(&result, &context())
            .expect("bare result");
        assert_eq!(bare.len(), 1);
        assert!(matches!(
            bare.first(),
            Some(ProviderEvent::TurnCompleted { .. })
        ));
    }
}
