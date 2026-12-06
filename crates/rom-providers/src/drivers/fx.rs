//! fx driver: drives `fx acp` over its ACP JSON-RPC stdio transport.

use std::path::PathBuf;

use serde_json::Value;

use crate::adapter::{
    PermissionDecision, ProviderCapabilities, ProviderDriverKind, ProviderEvent, ProviderModelInfo,
    RuntimeMode, SessionStartRequest, TurnRequest,
};
use crate::error::ProviderResult;

use super::process::{
    AcpLiteParser, BinaryResolver, FrameContext, FrameParser, SpawnSpec, StdioDriver,
    StdioProtocol, acp_cancel_frames, acp_permission_reply, acp_prelude_frames, acp_prompt_frames,
    effective_launch_args, impl_direct_driver, resolve_program_for, str_args,
};

const FX_KIND: ProviderDriverKind = ProviderDriverKind::Fx;

/// Construction options for the fx driver.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FxConfig {
    /// Explicit `fx` executable path (bypasses PATH lookup).
    pub binary_path: Option<PathBuf>,
    /// Extra CLI arguments appended to the ACP arguments.
    pub launch_args: Vec<String>,
}

impl FxConfig {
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

/// Maps a runtime mode to the fx session mode id.
///
/// fx calls automatic review `auto` since vercel-labs/fx#1189 and `code` before
/// it; the driver always asks for the current name.
pub fn fx_session_mode(runtime_mode: RuntimeMode) -> &'static str {
    match runtime_mode {
        RuntimeMode::ApprovalRequired => "ask",
        RuntimeMode::AutoAcceptEdits => "code",
        RuntimeMode::Auto => "auto",
        RuntimeMode::FullAccess => "full-access",
    }
}

/// Builds the `fx` ACP argument list for one session.
pub fn build_fx_session_args(runtime_mode: RuntimeMode, launch_args: &[String]) -> Vec<String> {
    let mut args = str_args(&["acp"]);
    args.push("--mode".to_string());
    args.push(fx_session_mode(runtime_mode).to_string());
    args.extend_from_slice(launch_args);
    args
}

/// fx ACP protocol implementation.
pub struct FxProtocol {
    resolver: BinaryResolver,
    launch_args: Vec<String>,
}

impl FxProtocol {
    /// Creates a protocol from driver configuration.
    pub fn new(config: FxConfig) -> Self {
        let mut resolver = BinaryResolver::new("fx");
        if let Some(path) = config.binary_path {
            resolver = resolver.with_explicit_path(path);
        }
        Self {
            resolver,
            launch_args: config.launch_args,
        }
    }
}

impl StdioProtocol for FxProtocol {
    fn driver_kind(&self) -> ProviderDriverKind {
        FX_KIND
    }

    fn display_name(&self) -> String {
        "fx".to_string()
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
            supports_acp_v2: true,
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
            label: Some("fx default".to_string()),
            options: Vec::new(),
            supports_images: true,
            supports_streaming: true,
            ..ProviderModelInfo::default()
        }]
    }

    fn constraints(&self) -> Vec<String> {
        vec!["requires an authenticated `fx` CLI exposing `acp`".to_string()]
    }

    fn spawn_spec(&self, request: &SessionStartRequest) -> ProviderResult<SpawnSpec> {
        let program = resolve_program_for(&self.resolver, &request.options)?;
        let launch_args = effective_launch_args(&self.launch_args, &request.options);
        Ok(SpawnSpec::new(program)
            .args(build_fx_session_args(request.runtime_mode, &launch_args))
            .with_cwd(request.cwd.clone())
            .with_env(&request.env))
    }

    fn prelude_frames(&self, request: &SessionStartRequest) -> ProviderResult<Vec<Value>> {
        acp_prelude_frames(request)
    }

    fn needs_handshake(&self) -> bool {
        true
    }

    fn prompt_frames(
        &self,
        request: &TurnRequest,
        external_session_id: Option<&str>,
    ) -> ProviderResult<Vec<Value>> {
        acp_prompt_frames(FX_KIND, request, external_session_id)
    }

    fn interrupt_frames(
        &self,
        _turn_id: &str,
        external_session_id: Option<&str>,
    ) -> ProviderResult<Vec<Value>> {
        Ok(acp_cancel_frames(external_session_id))
    }

    fn permission_frame(
        &self,
        request_id: &str,
        decision: &PermissionDecision,
    ) -> ProviderResult<Value> {
        Ok(acp_permission_reply(request_id, decision))
    }

    fn parser(&self) -> Box<dyn FrameParser> {
        Box::new(AcpLiteParser::new(FX_KIND))
    }
}

/// Direct native fx driver.
pub struct FxDriver {
    engine: StdioDriver,
}

impl FxDriver {
    /// Creates a driver using PATH discovery for `fx`.
    pub fn new(provider_instance_id: impl Into<String>) -> Self {
        Self::with_config(provider_instance_id, FxConfig::default())
    }

    /// Creates a driver from explicit configuration.
    pub fn with_config(provider_instance_id: impl Into<String>, config: FxConfig) -> Self {
        Self {
            engine: StdioDriver::new(
                provider_instance_id,
                std::sync::Arc::new(FxProtocol::new(config)),
            ),
        }
    }

    /// Returns the protocol for parser and argument assertions.
    pub fn protocol(config: FxConfig) -> FxProtocol {
        FxProtocol::new(config)
    }

    /// Returns the underlying engine.
    pub fn engine(&self) -> &StdioDriver {
        &self.engine
    }
}

impl_direct_driver!(FxDriver);

/// Parses one ACP-shaped fx frame, exposed for protocol tests.
pub fn parse_fx_frame(frame: &Value, turn_id: &str) -> ProviderResult<Vec<ProviderEvent>> {
    let mut parser = AcpLiteParser::new(FX_KIND);
    parser.parse_frame(
        frame,
        &FrameContext {
            session_id: "fx-test-session",
            turn_id,
        },
    )
}
