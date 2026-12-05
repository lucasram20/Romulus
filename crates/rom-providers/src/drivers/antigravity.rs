//! Antigravity driver: drives the `antigravity` CLI in its `acp` mode over the
//! ACP JSON-RPC stdio transport.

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

const ANTIGRAVITY_KIND: ProviderDriverKind = ProviderDriverKind::Antigravity;

/// Construction options for the Antigravity driver.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AntigravityConfig {
    /// Explicit `antigravity` executable path (bypasses PATH lookup).
    pub binary_path: Option<PathBuf>,
    /// Extra CLI arguments appended to the `acp` arguments.
    pub launch_args: Vec<String>,
    /// Optional `--app-data-dir` profile directory.
    pub app_data_dir: Option<PathBuf>,
}

impl AntigravityConfig {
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

    /// Pins the ACP profile directory.
    pub fn with_app_data_dir(mut self, dir: PathBuf) -> Self {
        self.app_data_dir = Some(dir);
        self
    }
}

/// Builds the `antigravity acp` argument list for one session.
pub fn build_antigravity_session_args(
    config: &AntigravityConfig,
    launch_args: &[String],
) -> Vec<String> {
    let mut args = str_args(&["acp"]);
    if let Some(dir) = &config.app_data_dir {
        args.push("--app-data-dir".to_string());
        args.push(dir.to_string_lossy().to_string());
    }
    args.extend_from_slice(launch_args);
    args
}

/// Antigravity ACP protocol implementation.
pub struct AntigravityProtocol {
    resolver: BinaryResolver,
    config: AntigravityConfig,
}

impl AntigravityProtocol {
    /// Creates a protocol from driver configuration.
    pub fn new(config: AntigravityConfig) -> Self {
        let mut resolver = BinaryResolver::new("antigravity");
        if let Some(path) = config.binary_path.clone() {
            resolver = resolver.with_explicit_path(path);
        }
        Self { resolver, config }
    }
}

impl StdioProtocol for AntigravityProtocol {
    fn driver_kind(&self) -> ProviderDriverKind {
        ANTIGRAVITY_KIND
    }

    fn display_name(&self) -> String {
        "Antigravity".to_string()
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
            id: "gemini-3-pro".to_string(),
            label: Some("Gemini 3 Pro".to_string()),
            options: Vec::new(),
            supports_images: true,
            supports_streaming: true,
            context_window: None,
        }]
    }

    fn constraints(&self) -> Vec<String> {
        vec!["requires the `antigravity` CLI with ACP support and a completed sign-in".to_string()]
    }

    fn spawn_spec(&self, request: &SessionStartRequest) -> ProviderResult<SpawnSpec> {
        let program = resolve_program_for(&self.resolver, &request.options)?;
        let launch_args = effective_launch_args(&self.config.launch_args, &request.options);
        let mut env = std::collections::BTreeMap::new();
        env.insert(
            "AGY_CLI_DISABLE_AUTO_UPDATE".to_string(),
            "true".to_string(),
        );
        Ok(SpawnSpec::new(program)
            .args(build_antigravity_session_args(&self.config, &launch_args))
            .with_cwd(request.cwd.clone())
            .with_env(&env)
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
        acp_prompt_frames(ANTIGRAVITY_KIND, request, external_session_id)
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
        Box::new(AcpLiteParser::new(ANTIGRAVITY_KIND))
    }
}

/// Direct native Antigravity driver.
pub struct AntigravityDriver {
    engine: StdioDriver,
}

impl AntigravityDriver {
    /// Creates a driver using PATH discovery for `antigravity`.
    pub fn new(provider_instance_id: impl Into<String>) -> Self {
        Self::with_config(provider_instance_id, AntigravityConfig::default())
    }

    /// Creates a driver from explicit configuration.
    pub fn with_config(provider_instance_id: impl Into<String>, config: AntigravityConfig) -> Self {
        Self {
            engine: StdioDriver::new(
                provider_instance_id,
                std::sync::Arc::new(AntigravityProtocol::new(config)),
            ),
        }
    }

    /// Returns the protocol for parser and argument assertions.
    pub fn protocol(config: AntigravityConfig) -> AntigravityProtocol {
        AntigravityProtocol::new(config)
    }

    /// Returns the underlying engine.
    pub fn engine(&self) -> &StdioDriver {
        &self.engine
    }
}

impl_direct_driver!(AntigravityDriver);

/// Parses one ACP-shaped Antigravity frame, exposed for protocol tests.
pub fn parse_antigravity_frame(frame: &Value, turn_id: &str) -> ProviderResult<Vec<ProviderEvent>> {
    let mut parser = AcpLiteParser::new(ANTIGRAVITY_KIND);
    parser.parse_frame(
        frame,
        &FrameContext {
            session_id: "antigravity-test-session",
            turn_id,
        },
    )
}
