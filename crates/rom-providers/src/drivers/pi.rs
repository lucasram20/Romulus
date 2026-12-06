//! Pi driver: drives the `pi` CLI over its typed JSON stdio protocol.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::adapter::{
    PermissionDecision, ProviderCapabilities, ProviderDriverKind, ProviderEvent, ProviderModelInfo,
    RuntimeMode, SessionStartRequest, TokenUsage, TurnRequest,
};
use crate::error::ProviderResult;

use super::process::{
    BinaryResolver, FrameContext, FrameParser, SpawnSpec, StdioDriver, StdioProtocol,
    effective_launch_args, impl_direct_driver, json_string, json_u64, resolve_program_for,
    str_args,
};

const PI_KIND: ProviderDriverKind = ProviderDriverKind::Pi;

/// Construction options for the Pi CLI driver.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PiConfig {
    /// Explicit `pi` executable path (bypasses PATH lookup).
    pub binary_path: Option<PathBuf>,
    /// Extra CLI arguments appended to the protocol arguments.
    pub launch_args: Vec<String>,
}

impl PiConfig {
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

/// Maps a runtime mode to the Pi approval flag.
pub fn pi_approval_flag(runtime_mode: RuntimeMode) -> &'static str {
    match runtime_mode {
        RuntimeMode::ApprovalRequired => "always",
        RuntimeMode::AutoAcceptEdits => "edits",
        RuntimeMode::Auto => "auto",
        RuntimeMode::FullAccess => "never",
    }
}

/// Builds the `pi` argument list for one session.
pub fn build_pi_session_args(request: &SessionStartRequest, launch_args: &[String]) -> Vec<String> {
    let mut args = str_args(&["--json", "--input-format", "json"]);
    args.push("--approval".to_string());
    args.push(pi_approval_flag(request.runtime_mode).to_string());
    if let Some(model) = request
        .model
        .as_deref()
        .filter(|model| !model.trim().is_empty())
    {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    if let Some(resume) = request.resume_provider_session_id.as_deref() {
        args.push("--session".to_string());
        args.push(resume.to_string());
    }
    args.extend_from_slice(launch_args);
    args
}

fn pi_usage(frame: &Value) -> Option<TokenUsage> {
    let usage = frame.get("usage")?;
    Some(TokenUsage {
        input_tokens: json_u64(usage, "inputTokens")
            .or_else(|| json_u64(usage, "input_tokens"))
            .unwrap_or_default(),
        output_tokens: json_u64(usage, "outputTokens")
            .or_else(|| json_u64(usage, "output_tokens"))
            .unwrap_or_default(),
        cache_read_tokens: json_u64(usage, "cacheReadTokens").unwrap_or_default(),
        cache_write_tokens: json_u64(usage, "cacheWriteTokens").unwrap_or_default(),
        cost_usd: frame.get("costUsd").and_then(Value::as_f64),
        reasoning_tokens: None,
    })
}

/// Pure JSON stdio frame parser for the Pi CLI.
#[derive(Debug, Default)]
pub struct PiStreamParser {
    external_session_id: Option<String>,
}

impl PiStreamParser {
    /// Creates an empty parser.
    pub fn new() -> Self {
        Self::default()
    }
}

impl FrameParser for PiStreamParser {
    fn parse_frame(
        &mut self,
        frame: &Value,
        context: &FrameContext<'_>,
    ) -> ProviderResult<Vec<ProviderEvent>> {
        let turn_id = context.turn_id.to_string();
        match json_string(frame, "type").unwrap_or_default().as_str() {
            "state" | "get_state" => {
                if let Some(session_id) = json_string_at(frame, &["data", "sessionId"])
                    .or_else(|| json_string(frame, "sessionId"))
                {
                    self.external_session_id = Some(session_id);
                }
                Ok(Vec::new())
            }
            "get_commands" | "commands" => {
                let commands = frame
                    .get("data")
                    .and_then(|data| data.get("commands"))
                    .and_then(Value::as_array)
                    .or_else(|| frame.get("commands").and_then(Value::as_array))
                    .map(|entries| {
                        entries
                            .iter()
                            .filter_map(|entry| {
                                json_string(entry, "name")
                                    .or_else(|| entry.as_str().map(ToString::to_string))
                            })
                            .collect::<Vec<String>>()
                    })
                    .unwrap_or_default();
                if commands.is_empty() {
                    Ok(Vec::new())
                } else {
                    Ok(vec![ProviderEvent::SlashCommandsDiscovered { commands }])
                }
            }
            "text" | "text_delta" | "message" => match json_string(frame, "text") {
                Some(text) => Ok(vec![ProviderEvent::TextDelta { turn_id, text }]),
                None => Ok(Vec::new()),
            },
            "thinking" | "reasoning" => match json_string(frame, "text") {
                Some(text) => Ok(vec![ProviderEvent::ThinkingDelta { turn_id, text }]),
                None => Ok(Vec::new()),
            },
            "tool_call" | "tool_call_started" => Ok(vec![ProviderEvent::ToolCallStarted {
                turn_id,
                call_id: json_string(frame, "callId")
                    .or_else(|| json_string(frame, "id"))
                    .unwrap_or_default(),
                tool_name: json_string(frame, "toolName")
                    .or_else(|| json_string(frame, "tool"))
                    .unwrap_or_default(),
                arguments: frame.get("input").cloned().unwrap_or(Value::Null),
            }]),
            "tool_call_completed" | "tool_result" => Ok(vec![ProviderEvent::ToolCallCompleted {
                turn_id,
                call_id: json_string(frame, "callId")
                    .or_else(|| json_string(frame, "id"))
                    .unwrap_or_default(),
                success: !frame
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                output: frame.get("output").cloned().unwrap_or(Value::Null),
            }]),
            "permission_request" | "approval_request" => {
                Ok(vec![ProviderEvent::PermissionRequested {
                    turn_id,
                    request_id: json_string(frame, "requestId")
                        .or_else(|| json_string(frame, "id"))
                        .unwrap_or_default(),
                    action: json_string(frame, "toolName")
                        .or_else(|| json_string(frame, "tool"))
                        .unwrap_or_else(|| "tool_call".to_string()),
                    summary: json_string(frame, "summary"),
                    details: frame.get("input").cloned().unwrap_or(Value::Null),
                }])
            }
            "turn_complete" | "turn_completed" | "result" => {
                if let Some(session_id) = json_string(frame, "sessionId") {
                    self.external_session_id = Some(session_id);
                }
                Ok(vec![ProviderEvent::TurnCompleted {
                    turn_id,
                    stop_reason: json_string(frame, "stopReason"),
                    usage: pi_usage(frame),
                }])
            }
            "turn_cancelled" => Ok(vec![ProviderEvent::TurnInterrupted { turn_id }]),
            "error" | "turn_failed" => Ok(vec![ProviderEvent::TurnFailed {
                turn_id,
                message: json_string(frame, "message")
                    .unwrap_or_else(|| "pi reported a turn error".to_string()),
                recoverable: false,
            }]),
            other => {
                tracing::debug!(
                    target: "rom_providers::drivers::pi",
                    "ignoring pi stream frame {other}"
                );
                Ok(Vec::new())
            }
        }
    }

    fn external_session_id(&self) -> Option<String> {
        self.external_session_id.clone()
    }
}

fn json_string_at(value: &Value, path: &[&str]) -> Option<String> {
    let mut cursor = value;
    for key in path {
        cursor = cursor.get(*key)?;
    }
    cursor.as_str().map(ToString::to_string)
}

/// Pi CLI protocol implementation.
pub struct PiProtocol {
    resolver: BinaryResolver,
    launch_args: Vec<String>,
}

impl PiProtocol {
    /// Creates a protocol from driver configuration.
    pub fn new(config: PiConfig) -> Self {
        let mut resolver = BinaryResolver::new("pi");
        if let Some(path) = config.binary_path {
            resolver = resolver.with_explicit_path(path);
        }
        Self {
            resolver,
            launch_args: config.launch_args,
        }
    }
}

impl StdioProtocol for PiProtocol {
    fn driver_kind(&self) -> ProviderDriverKind {
        PI_KIND
    }

    fn display_name(&self) -> String {
        "Pi".to_string()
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
            id: "default".to_string(),
            label: Some("Pi default".to_string()),
            options: Vec::new(),
            supports_images: true,
            supports_streaming: true,
            ..ProviderModelInfo::default()
        }]
    }

    fn constraints(&self) -> Vec<String> {
        vec!["requires an authenticated `pi` CLI on PATH".to_string()]
    }

    fn spawn_spec(&self, request: &SessionStartRequest) -> ProviderResult<SpawnSpec> {
        let program = resolve_program_for(&self.resolver, &request.options)?;
        let launch_args = effective_launch_args(&self.launch_args, &request.options);
        Ok(SpawnSpec::new(program)
            .args(build_pi_session_args(request, &launch_args))
            .with_cwd(request.cwd.clone())
            .with_env(&request.env))
    }

    fn prelude_frames(&self, _request: &SessionStartRequest) -> ProviderResult<Vec<Value>> {
        Ok(vec![
            json!({ "type": "get_state" }),
            json!({ "type": "get_commands" }),
        ])
    }

    fn prompt_frames(
        &self,
        request: &TurnRequest,
        _external_session_id: Option<&str>,
    ) -> ProviderResult<Vec<Value>> {
        Ok(vec![json!({ "type": "prompt", "text": request.prompt })])
    }

    fn interrupt_frames(
        &self,
        _turn_id: &str,
        _external_session_id: Option<&str>,
    ) -> ProviderResult<Vec<Value>> {
        Ok(vec![json!({ "type": "interrupt" })])
    }

    fn permission_frame(
        &self,
        request_id: &str,
        decision: &PermissionDecision,
    ) -> ProviderResult<Value> {
        Ok(json!({
            "type": "permission_response",
            "requestId": request_id,
            "allow": decision.allow,
            "reason": decision.reason,
        }))
    }

    fn parser(&self) -> Box<dyn FrameParser> {
        Box::new(PiStreamParser::new())
    }

    fn can_resume_after_restart(&self) -> bool {
        true
    }
}

/// Direct native Pi driver.
pub struct PiDriver {
    engine: StdioDriver,
}

impl PiDriver {
    /// Creates a driver using PATH discovery for `pi`.
    pub fn new(provider_instance_id: impl Into<String>) -> Self {
        Self::with_config(provider_instance_id, PiConfig::default())
    }

    /// Creates a driver from explicit configuration.
    pub fn with_config(provider_instance_id: impl Into<String>, config: PiConfig) -> Self {
        Self {
            engine: StdioDriver::new(
                provider_instance_id,
                std::sync::Arc::new(PiProtocol::new(config)),
            ),
        }
    }

    /// Returns the protocol for parser and argument assertions.
    pub fn protocol(config: PiConfig) -> PiProtocol {
        PiProtocol::new(config)
    }

    /// Returns the underlying engine.
    pub fn engine(&self) -> &StdioDriver {
        &self.engine
    }
}

impl_direct_driver!(PiDriver);
