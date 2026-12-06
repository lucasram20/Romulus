//! Kiro driver: drives `kiro-cli acp` over its ACP JSON-RPC stdio transport.

use std::path::PathBuf;

use serde_json::Value;

use crate::adapter::{
    PermissionDecision, ProviderCapabilities, ProviderDriverKind, ProviderEvent, ProviderModelInfo,
    RuntimeMode, SessionStartRequest, TurnRequest,
};
use crate::error::ProviderResult;

use super::process::{
    AcpLiteParser, BinaryResolver, FrameContext, FrameParser, SpawnSpec, StdioDriver,
    StdioProtocol, acp_cancel_frames, acp_permission_posture, acp_permission_reply,
    acp_prelude_frames, acp_prompt_frames, effective_launch_args, impl_direct_driver,
    resolve_program_for, str_args,
};

const KIRO_KIND: ProviderDriverKind = ProviderDriverKind::Kiro;

/// Construction options for the Kiro driver.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KiroConfig {
    /// Explicit `kiro-cli` executable path (bypasses PATH lookup).
    pub binary_path: Option<PathBuf>,
    /// Extra CLI arguments appended to the ACP arguments.
    pub launch_args: Vec<String>,
}

impl KiroConfig {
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

/// Returns the Kiro autopilot switch value for a runtime mode.
///
/// Autopilot is enabled only for an explicit full-access posture, so every tool
/// prompt keeps reaching Romulus permission arbitration otherwise.
pub fn kiro_autopilot_value(runtime_mode: RuntimeMode) -> &'static str {
    match runtime_mode {
        RuntimeMode::FullAccess => "on",
        _ => "off",
    }
}

/// Builds the `kiro-cli` ACP argument list for one session.
pub fn build_kiro_session_args(runtime_mode: RuntimeMode, launch_args: &[String]) -> Vec<String> {
    let mut args = str_args(&["acp", "--agent-engine=v3", "--auth-method=cli"]);
    args.push("--autopilot".to_string());
    args.push(kiro_autopilot_value(runtime_mode).to_string());
    args.extend_from_slice(launch_args);
    args
}

/// Kiro ACP protocol implementation.
pub struct KiroProtocol {
    resolver: BinaryResolver,
    launch_args: Vec<String>,
}

impl KiroProtocol {
    /// Creates a protocol from driver configuration.
    pub fn new(config: KiroConfig) -> Self {
        let mut resolver = BinaryResolver::new("kiro-cli").with_candidate("kiro");
        if let Some(path) = config.binary_path {
            resolver = resolver.with_explicit_path(path);
        }
        Self {
            resolver,
            launch_args: config.launch_args,
        }
    }
}

impl StdioProtocol for KiroProtocol {
    fn driver_kind(&self) -> ProviderDriverKind {
        KIRO_KIND
    }

    fn display_name(&self) -> String {
        "Kiro".to_string()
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
            id: "auto".to_string(),
            label: Some("Kiro auto".to_string()),
            options: Vec::new(),
            supports_images: true,
            supports_streaming: true,
            ..ProviderModelInfo::default()
        }]
    }

    fn constraints(&self) -> Vec<String> {
        vec!["requires an authenticated `kiro-cli` on PATH".to_string()]
    }

    fn spawn_spec(&self, request: &SessionStartRequest) -> ProviderResult<SpawnSpec> {
        let program = resolve_program_for(&self.resolver, &request.options)?;
        let launch_args = effective_launch_args(&self.launch_args, &request.options);
        Ok(SpawnSpec::new(program)
            .args(build_kiro_session_args(request.runtime_mode, &launch_args))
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
        acp_prompt_frames(KIRO_KIND, request, external_session_id)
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
        Box::new(AcpLiteParser::new(KIRO_KIND))
    }
}

/// Direct native Kiro driver.
pub struct KiroDriver {
    engine: StdioDriver,
}

impl KiroDriver {
    /// Creates a driver using PATH discovery for `kiro-cli`.
    pub fn new(provider_instance_id: impl Into<String>) -> Self {
        Self::with_config(provider_instance_id, KiroConfig::default())
    }

    /// Creates a driver from explicit configuration.
    pub fn with_config(provider_instance_id: impl Into<String>, config: KiroConfig) -> Self {
        Self {
            engine: StdioDriver::new(
                provider_instance_id,
                std::sync::Arc::new(KiroProtocol::new(config)),
            ),
        }
    }

    /// Returns the protocol for parser and argument assertions.
    pub fn protocol(config: KiroConfig) -> KiroProtocol {
        KiroProtocol::new(config)
    }

    /// Returns the underlying engine.
    pub fn engine(&self) -> &StdioDriver {
        &self.engine
    }
}

impl_direct_driver!(KiroDriver);

/// Reports the ACP permission posture Kiro sessions are launched with.
pub fn kiro_permission_posture(runtime_mode: RuntimeMode) -> &'static str {
    acp_permission_posture(runtime_mode)
}

/// Parses one ACP-shaped Kiro frame, exposed for protocol tests.
pub fn parse_kiro_frame(frame: &Value, turn_id: &str) -> ProviderResult<Vec<ProviderEvent>> {
    let mut parser = AcpLiteParser::new(KIRO_KIND);
    parser.parse_frame(
        frame,
        &FrameContext {
            session_id: "kiro-test-session",
            turn_id,
        },
    )
}
