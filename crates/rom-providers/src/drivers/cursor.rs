//! Cursor driver: drives the `cursor-agent` CLI directly over its NDJSON
//! `stream-json` output. Prompts travel through argv, so each turn owns one exact
//! child process that is killed as soon as the turn reaches a terminal frame.

use std::path::PathBuf;

use serde_json::Value;

use crate::adapter::{
    PermissionDecision, ProviderCapabilities, ProviderDriverKind, ProviderEvent, ProviderModelInfo,
    RuntimeMode, SessionStartRequest, TokenUsage, TurnRequest,
};
use crate::error::{ProviderError, ProviderResult};

use super::process::{
    BinaryResolver, FrameContext, FrameParser, SpawnSpec, StdioDriver, StdioProtocol,
    effective_launch_args, impl_direct_driver, json_string, json_u64, resolve_program_for,
    str_args,
};

const CURSOR_KIND: ProviderDriverKind = ProviderDriverKind::Cursor;

/// Default Cursor text-generation model (Composer 2.5 replaces retired Composer 2).
pub const CURSOR_DEFAULT_TEXT_GENERATION_MODEL: &str = "composer-2.5";

/// Resolves legacy Cursor Composer aliases to current model slugs.
pub fn resolve_cursor_model_alias(slug: &str) -> &str {
    match slug {
        "composer" | "composer-2" => CURSOR_DEFAULT_TEXT_GENERATION_MODEL,
        "composer-1" => "composer-1.5",
        other => other,
    }
}

/// Construction options for the Cursor CLI driver.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CursorConfig {
    /// Explicit `cursor-agent` executable path (bypasses PATH lookup).
    pub binary_path: Option<PathBuf>,
    /// Extra CLI arguments prepended to the prompt argument.
    pub launch_args: Vec<String>,
}

impl CursorConfig {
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

/// Returns the `--force` flag set matching a runtime mode (Cursor has no policy channel).
pub fn cursor_runtime_flags(runtime_mode: RuntimeMode) -> Vec<String> {
    match runtime_mode {
        RuntimeMode::ApprovalRequired => Vec::new(),
        RuntimeMode::AutoAcceptEdits | RuntimeMode::Auto | RuntimeMode::FullAccess => {
            str_args(&["--force"])
        }
    }
}

/// Builds the full `cursor-agent` argv for one turn.
pub fn build_cursor_turn_args(
    request: &TurnRequest,
    runtime_mode: RuntimeMode,
    resume: Option<&str>,
    launch_args: &[String],
) -> Vec<String> {
    let mut args = str_args(&["--print", "--output-format", "stream-json"]);
    args.extend(cursor_runtime_flags(runtime_mode));
    if let Some(model) = request
        .model
        .as_deref()
        .map(str::trim)
        .filter(|model| !model.is_empty())
    {
        args.push("--model".to_string());
        args.push(resolve_cursor_model_alias(model).to_string());
    }
    if let Some(session_id) = resume {
        args.push("--resume".to_string());
        args.push(session_id.to_string());
    }
    args.extend_from_slice(launch_args);
    args.push(request.prompt.clone());
    args
}

fn parse_assistant(frame: &Value, turn_id: &str) -> Vec<ProviderEvent> {
    let mut events = Vec::new();
    let Some(blocks) = frame
        .get("message")
        .and_then(|message| message.get("content"))
        .and_then(Value::as_array)
    else {
        if let Some(text) = json_string_at(frame, &["message", "content", "text"])
            .or_else(|| json_string(frame, "text"))
        {
            events.push(ProviderEvent::TextDelta {
                turn_id: turn_id.to_string(),
                text,
            });
        }
        return events;
    };
    for block in blocks {
        match json_string(block, "type").unwrap_or_default().as_str() {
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
            "tool_use" => events.push(ProviderEvent::ToolCallStarted {
                turn_id: turn_id.to_string(),
                call_id: json_string(block, "id").unwrap_or_default(),
                tool_name: json_string(block, "name").unwrap_or_default(),
                arguments: block.get("input").cloned().unwrap_or(Value::Null),
            }),
            _ => {}
        }
    }
    events
}

fn json_string_at(value: &Value, path: &[&str]) -> Option<String> {
    let mut cursor = value;
    for key in path {
        cursor = cursor.get(*key)?;
    }
    cursor.as_str().map(ToString::to_string)
}

fn cursor_usage(frame: &Value) -> Option<TokenUsage> {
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
        cost_usd: frame.get("total_cost_usd").and_then(Value::as_f64),
        reasoning_tokens: None,
    })
}

/// Pure NDJSON frame parser for the Cursor CLI stream.
#[derive(Debug, Default)]
pub struct CursorStreamParser {
    external_session_id: Option<String>,
}

impl CursorStreamParser {
    /// Creates an empty parser.
    pub fn new() -> Self {
        Self::default()
    }
}

impl FrameParser for CursorStreamParser {
    fn parse_frame(
        &mut self,
        frame: &Value,
        context: &FrameContext<'_>,
    ) -> ProviderResult<Vec<ProviderEvent>> {
        match json_string(frame, "type").unwrap_or_default().as_str() {
            "system" => {
                let is_init = json_string(frame, "subtype").as_deref() == Some("init");
                let session_id = if is_init {
                    json_string(frame, "session_id")
                } else {
                    None
                };
                match session_id {
                    Some(session_id) => {
                        self.external_session_id = Some(session_id.clone());
                        Ok(vec![ProviderEvent::SessionStarted {
                            session_id: context.session_id.to_string(),
                            external_session_id: Some(session_id),
                            protocol_version: None,
                        }])
                    }
                    None => Ok(Vec::new()),
                }
            }
            "assistant" => Ok(parse_assistant(frame, context.turn_id)),
            "tool_call" => Ok(vec![ProviderEvent::ToolCallStarted {
                turn_id: context.turn_id.to_string(),
                call_id: json_string(frame, "call_id").unwrap_or_default(),
                tool_name: json_string(frame, "tool_name").unwrap_or_default(),
                arguments: frame.get("input").cloned().unwrap_or(Value::Null),
            }]),
            "tool_result" => Ok(vec![ProviderEvent::ToolCallCompleted {
                turn_id: context.turn_id.to_string(),
                call_id: json_string(frame, "call_id").unwrap_or_default(),
                success: !frame
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                output: frame.get("output").cloned().unwrap_or(Value::Null),
            }]),
            "error" => Ok(vec![ProviderEvent::TurnFailed {
                turn_id: context.turn_id.to_string(),
                message: json_string(frame, "message")
                    .unwrap_or_else(|| "cursor-agent reported a turn error".to_string()),
                recoverable: false,
            }]),
            "result" => {
                let subtype = json_string(frame, "subtype").unwrap_or_default();
                if let Some(session_id) = json_string(frame, "session_id") {
                    self.external_session_id = Some(session_id);
                }
                let is_error = frame
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if subtype.contains("error") || is_error {
                    return Ok(vec![ProviderEvent::TurnFailed {
                        turn_id: context.turn_id.to_string(),
                        message: json_string(frame, "result").unwrap_or(subtype),
                        recoverable: false,
                    }]);
                }
                Ok(vec![ProviderEvent::TurnCompleted {
                    turn_id: context.turn_id.to_string(),
                    stop_reason: Some(subtype),
                    usage: cursor_usage(frame),
                }])
            }
            other => {
                tracing::debug!(
                    target: "rom_providers::drivers::cursor",
                    "ignoring cursor stream frame {other}"
                );
                Ok(Vec::new())
            }
        }
    }

    fn external_session_id(&self) -> Option<String> {
        self.external_session_id.clone()
    }
}

/// Cursor CLI protocol implementation.
pub struct CursorProtocol {
    resolver: BinaryResolver,
    launch_args: Vec<String>,
}

impl CursorProtocol {
    /// Creates a protocol from driver configuration.
    pub fn new(config: CursorConfig) -> Self {
        let mut resolver = BinaryResolver::new("cursor-agent").with_candidate("agent");
        if let Some(path) = config.binary_path {
            resolver = resolver.with_explicit_path(path);
        }
        Self {
            resolver,
            launch_args: config.launch_args,
        }
    }
}

impl StdioProtocol for CursorProtocol {
    fn driver_kind(&self) -> ProviderDriverKind {
        CURSOR_KIND
    }

    fn display_name(&self) -> String {
        "Cursor".to_string()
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
            slash_commands: false,
            permission_arbitration: false,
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
        vec![
            ProviderModelInfo {
                id: "auto".to_string(),
                label: Some("Cursor auto".to_string()),
                options: Vec::new(),
                supports_images: true,
                supports_streaming: true,
                ..ProviderModelInfo::default()
            },
            ProviderModelInfo {
                id: CURSOR_DEFAULT_TEXT_GENERATION_MODEL.to_string(),
                label: Some("Composer 2.5".to_string()),
                options: Vec::new(),
                supports_images: true,
                supports_streaming: true,
                ..ProviderModelInfo::default()
            },
        ]
    }

    fn constraints(&self) -> Vec<String> {
        vec!["requires an authenticated `cursor-agent` CLI on PATH".to_string()]
    }

    fn spawn_spec(&self, request: &SessionStartRequest) -> ProviderResult<SpawnSpec> {
        let program = resolve_program_for(&self.resolver, &request.options)?;
        Ok(SpawnSpec::new(program)
            .with_cwd(request.cwd.clone())
            .with_env(&request.env))
    }

    fn per_turn_process(&self) -> bool {
        true
    }

    fn turn_spawn_spec(
        &self,
        request: &TurnRequest,
        external_session_id: Option<&str>,
    ) -> ProviderResult<SpawnSpec> {
        let program = resolve_program_for(&self.resolver, &request.options)?;
        let launch_args = effective_launch_args(&self.launch_args, &request.options);
        let runtime_mode = request
            .options
            .get("runtimeMode")
            .and_then(|value| {
                serde_json::from_value::<RuntimeMode>(Value::from(value.clone())).ok()
            })
            .unwrap_or_default();
        Ok(SpawnSpec::new(program).args(build_cursor_turn_args(
            request,
            runtime_mode,
            external_session_id,
            &launch_args,
        )))
    }

    fn prompt_frames(
        &self,
        _request: &TurnRequest,
        _external_session_id: Option<&str>,
    ) -> ProviderResult<Vec<Value>> {
        Ok(Vec::new())
    }

    fn permission_frame(
        &self,
        _request_id: &str,
        _decision: &PermissionDecision,
    ) -> ProviderResult<Value> {
        Err(ProviderError::InvalidRequest(
            "cursor-agent arbitrates permissions in-process and accepts no stdio response"
                .to_string(),
        ))
    }

    fn parser(&self) -> Box<dyn FrameParser> {
        Box::new(CursorStreamParser::new())
    }
}

/// Direct native Cursor driver.
pub struct CursorDriver {
    engine: StdioDriver,
}

impl CursorDriver {
    /// Creates a driver using PATH discovery for `cursor-agent`.
    pub fn new(provider_instance_id: impl Into<String>) -> Self {
        Self::with_config(provider_instance_id, CursorConfig::default())
    }

    /// Creates a driver from explicit configuration.
    pub fn with_config(provider_instance_id: impl Into<String>, config: CursorConfig) -> Self {
        Self {
            engine: StdioDriver::new(
                provider_instance_id,
                std::sync::Arc::new(CursorProtocol::new(config)),
            ),
        }
    }

    /// Returns the protocol for parser and argument assertions.
    pub fn protocol(config: CursorConfig) -> CursorProtocol {
        CursorProtocol::new(config)
    }

    /// Returns the underlying engine.
    pub fn engine(&self) -> &StdioDriver {
        &self.engine
    }
}

impl_direct_driver!(CursorDriver);

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn cursor_defaults_and_aliases_resolve_to_composer_2_5() {
        assert_eq!(CURSOR_DEFAULT_TEXT_GENERATION_MODEL, "composer-2.5");
        assert_eq!(resolve_cursor_model_alias("composer"), "composer-2.5");
        assert_eq!(resolve_cursor_model_alias("composer-2"), "composer-2.5");
        assert_eq!(resolve_cursor_model_alias("composer-1"), "composer-1.5");
        assert_eq!(resolve_cursor_model_alias("composer-2.5"), "composer-2.5");

        let request = TurnRequest {
            session_id: "s-1".to_string(),
            turn_id: "t-1".to_string(),
            prompt: "summarize".to_string(),
            model: Some("composer".to_string()),
            options: BTreeMap::new(),
            attachments: Vec::new(),
        };
        let args = build_cursor_turn_args(&request, RuntimeMode::Auto, None, &[]);
        assert!(args.windows(2).any(|w| w == ["--model", "composer-2.5"]));
    }
}
