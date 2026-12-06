//! Grok Build driver: drives the `grok` CLI over its bidirectional NDJSON stream
//! protocol, with a configurable HTTP base URL reserved for the Build server mode.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::adapter::{
    PermissionDecision, ProviderCapabilities, ProviderDriverKind, ProviderEvent, ProviderModelInfo,
    RuntimeMode, SessionStartRequest, TokenUsage, TurnRequest,
};
use crate::error::ProviderResult;

use super::process::{
    BinaryResolver, FrameContext, FrameParser, OPTION_BASE_URL, SpawnSpec, StdioDriver,
    StdioProtocol, effective_launch_args, impl_direct_driver, json_string, json_u64, option_value,
    resolve_program_for, str_args,
};

const GROK_KIND: ProviderDriverKind = ProviderDriverKind::Grok;

/// Construction options for the Grok Build driver.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrokConfig {
    /// Explicit `grok` executable path (bypasses PATH lookup).
    pub binary_path: Option<PathBuf>,
    /// Extra CLI arguments appended to the protocol arguments.
    pub launch_args: Vec<String>,
    /// Build server base URL used when the CLI is pointed at a remote runtime.
    pub base_url: Option<String>,
}

impl GrokConfig {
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

    /// Points the driver at a Grok Build server URL.
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = Some(base_url.into());
        self
    }
}

/// Maps a runtime mode to the Grok CLI `--permission-mode` value.
pub fn grok_permission_mode(runtime_mode: RuntimeMode) -> &'static str {
    match runtime_mode {
        RuntimeMode::ApprovalRequired => "ask",
        RuntimeMode::AutoAcceptEdits => "auto-edit",
        RuntimeMode::Auto => "auto",
        RuntimeMode::FullAccess => "full-access",
    }
}

/// Builds the `grok` argument list for one session.
pub fn build_grok_session_args(
    request: &SessionStartRequest,
    launch_args: &[String],
) -> Vec<String> {
    let mut args = str_args(&[
        "--output-format",
        "stream-json",
        "--input-format",
        "stream-json",
    ]);
    args.push("--permission-mode".to_string());
    args.push(grok_permission_mode(request.runtime_mode).to_string());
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
    args.extend_from_slice(launch_args);
    args
}

fn grok_usage(frame: &Value) -> Option<TokenUsage> {
    let usage = frame.get("usage")?;
    Some(TokenUsage {
        input_tokens: json_u64(usage, "input_tokens").unwrap_or_default(),
        output_tokens: json_u64(usage, "output_tokens").unwrap_or_default(),
        cache_read_tokens: json_u64(usage, "cache_read_tokens").unwrap_or_default(),
        cache_write_tokens: json_u64(usage, "cache_write_tokens").unwrap_or_default(),
        cost_usd: frame
            .get("cost_usd")
            .and_then(Value::as_f64)
            .or_else(|| usage.get("cost_usd").and_then(Value::as_f64)),
        reasoning_tokens: None,
    })
}

/// Pure NDJSON frame parser for the Grok Build CLI stream.
#[derive(Debug, Default)]
pub struct GrokStreamParser {
    external_session_id: Option<String>,
}

impl GrokStreamParser {
    /// Creates an empty parser.
    pub fn new() -> Self {
        Self::default()
    }
}

impl FrameParser for GrokStreamParser {
    fn parse_frame(
        &mut self,
        frame: &Value,
        context: &FrameContext<'_>,
    ) -> ProviderResult<Vec<ProviderEvent>> {
        let turn_id = context.turn_id.to_string();
        match json_string(frame, "type").unwrap_or_default().as_str() {
            "system" => {
                if json_string(frame, "subtype").as_deref() != Some("init") {
                    return Ok(Vec::new());
                }
                let Some(session_id) = json_string(frame, "session_id") else {
                    return Ok(Vec::new());
                };
                self.external_session_id = Some(session_id.clone());
                Ok(vec![ProviderEvent::SessionStarted {
                    session_id: context.session_id.to_string(),
                    external_session_id: Some(session_id),
                    protocol_version: None,
                }])
            }
            "text" | "text_delta" => match json_string(frame, "text") {
                Some(text) => Ok(vec![ProviderEvent::TextDelta { turn_id, text }]),
                None => Ok(Vec::new()),
            },
            "thinking" | "thinking_delta" => {
                let text = json_string(frame, "text").or_else(|| json_string(frame, "thinking"));
                match text {
                    Some(text) => Ok(vec![ProviderEvent::ThinkingDelta { turn_id, text }]),
                    None => Ok(Vec::new()),
                }
            }
            "tool_use" | "tool_call" => Ok(vec![ProviderEvent::ToolCallStarted {
                turn_id,
                call_id: json_string(frame, "id")
                    .or_else(|| json_string(frame, "call_id"))
                    .unwrap_or_default(),
                tool_name: json_string(frame, "name")
                    .or_else(|| json_string(frame, "tool_name"))
                    .unwrap_or_default(),
                arguments: frame
                    .get("input")
                    .or_else(|| frame.get("arguments"))
                    .cloned()
                    .unwrap_or(Value::Null),
            }]),
            "tool_result" => Ok(vec![ProviderEvent::ToolCallCompleted {
                turn_id,
                call_id: json_string(frame, "id")
                    .or_else(|| json_string(frame, "call_id"))
                    .unwrap_or_default(),
                success: !frame
                    .get("is_error")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                output: frame.get("output").cloned().unwrap_or(Value::Null),
            }]),
            "permission_request" => Ok(vec![ProviderEvent::PermissionRequested {
                turn_id,
                request_id: json_string(frame, "id")
                    .or_else(|| json_string(frame, "request_id"))
                    .unwrap_or_default(),
                action: json_string(frame, "tool").unwrap_or_else(|| "tool_call".to_string()),
                summary: json_string(frame, "summary"),
                details: frame.get("input").cloned().unwrap_or(Value::Null),
            }]),
            "result" => Ok(vec![ProviderEvent::TurnCompleted {
                turn_id,
                stop_reason: json_string(frame, "stop_reason"),
                usage: grok_usage(frame),
            }]),
            "error" => Ok(vec![ProviderEvent::TurnFailed {
                turn_id,
                message: json_string(frame, "message")
                    .unwrap_or_else(|| "grok reported a turn error".to_string()),
                recoverable: false,
            }]),
            other => {
                tracing::debug!(
                    target: "rom_providers::drivers::grok",
                    "ignoring grok stream frame {other}"
                );
                Ok(Vec::new())
            }
        }
    }

    fn external_session_id(&self) -> Option<String> {
        self.external_session_id.clone()
    }
}

/// Grok Build CLI protocol implementation.
pub struct GrokProtocol {
    resolver: BinaryResolver,
    launch_args: Vec<String>,
    base_url: Option<String>,
}

impl GrokProtocol {
    /// Creates a protocol from driver configuration.
    pub fn new(config: GrokConfig) -> Self {
        let mut resolver = BinaryResolver::new("grok");
        if let Some(path) = config.binary_path {
            resolver = resolver.with_explicit_path(path);
        }
        Self {
            resolver,
            launch_args: config.launch_args,
            base_url: config.base_url,
        }
    }

    /// Returns the configured Build server URL, when set.
    pub fn base_url(&self) -> Option<&str> {
        self.base_url.as_deref()
    }
}

impl StdioProtocol for GrokProtocol {
    fn driver_kind(&self) -> ProviderDriverKind {
        GROK_KIND
    }

    fn display_name(&self) -> String {
        "Grok Build".to_string()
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
            id: "grok-code-fast-1".to_string(),
            label: Some("Grok Code Fast".to_string()),
            options: Vec::new(),
            supports_images: true,
            supports_streaming: true,
            ..ProviderModelInfo::default()
        }]
    }

    fn constraints(&self) -> Vec<String> {
        vec!["requires an authenticated `grok` CLI on PATH".to_string()]
    }

    fn spawn_spec(&self, request: &SessionStartRequest) -> ProviderResult<SpawnSpec> {
        let program = resolve_program_for(&self.resolver, &request.options)?;
        let launch_args = effective_launch_args(&self.launch_args, &request.options);
        let mut spec = SpawnSpec::new(program)
            .args(build_grok_session_args(request, &launch_args))
            .with_cwd(request.cwd.clone())
            .with_env(&request.env);
        let base_url =
            option_value(&request.options, OPTION_BASE_URL).or_else(|| self.base_url.clone());
        if let Some(base_url) = base_url {
            spec = spec.arg("--server-url").arg(base_url);
        }
        Ok(spec)
    }

    fn prompt_frames(
        &self,
        request: &TurnRequest,
        _external_session_id: Option<&str>,
    ) -> ProviderResult<Vec<Value>> {
        Ok(vec![json!({ "type": "user", "text": request.prompt })])
    }

    fn interrupt_frames(
        &self,
        turn_id: &str,
        _external_session_id: Option<&str>,
    ) -> ProviderResult<Vec<Value>> {
        Ok(vec![json!({
            "type": "interrupt",
            "request_id": format!("interrupt-{turn_id}"),
        })])
    }

    fn permission_frame(
        &self,
        request_id: &str,
        decision: &PermissionDecision,
    ) -> ProviderResult<Value> {
        if !decision.allow && decision.reason.is_none() {
            tracing::debug!(
                target: "rom_providers::drivers::grok",
                "denying grok permission request without a reason"
            );
        }
        Ok(json!({
            "type": "permission_response",
            "request_id": request_id,
            "decision": if decision.allow { "allow" } else { "deny" },
            "reason": decision.reason,
        }))
    }

    fn parser(&self) -> Box<dyn FrameParser> {
        Box::new(GrokStreamParser::new())
    }
}

/// Direct native Grok Build driver.
pub struct GrokDriver {
    engine: StdioDriver,
}

impl GrokDriver {
    /// Creates a driver using PATH discovery for `grok`.
    pub fn new(provider_instance_id: impl Into<String>) -> Self {
        Self::with_config(provider_instance_id, GrokConfig::default())
    }

    /// Creates a driver from explicit configuration.
    pub fn with_config(provider_instance_id: impl Into<String>, config: GrokConfig) -> Self {
        Self {
            engine: StdioDriver::new(
                provider_instance_id,
                std::sync::Arc::new(GrokProtocol::new(config)),
            ),
        }
    }

    /// Returns the protocol for parser and argument assertions.
    pub fn protocol(config: GrokConfig) -> GrokProtocol {
        GrokProtocol::new(config)
    }

    /// Returns the underlying engine.
    pub fn engine(&self) -> &StdioDriver {
        &self.engine
    }
}

impl_direct_driver!(GrokDriver);
