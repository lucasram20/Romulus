//! Muse Code driver: drives `muse serve` over its JSON-RPC stdio transport.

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

const MUSE_KIND: ProviderDriverKind = ProviderDriverKind::Muse;

/// Construction options for the Muse Code driver.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MuseConfig {
    /// Explicit `muse` executable path (bypasses PATH lookup).
    pub binary_path: Option<PathBuf>,
    /// Extra CLI arguments appended to the `serve` arguments.
    pub launch_args: Vec<String>,
}

impl MuseConfig {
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

/// Builds the `muse serve` arguments for one runtime posture.
///
/// `ApprovalRequired` runs the read-only server profile so the workspace can be
/// inspected without shell or write access; `FullAccess` drops the sandbox.
pub fn build_muse_session_args(runtime_mode: RuntimeMode, launch_args: &[String]) -> Vec<String> {
    let mut args = str_args(&["serve"]);
    match runtime_mode {
        RuntimeMode::ApprovalRequired => {
            args.extend(str_args(&[
                "--disable-shell",
                "--disable-write",
                "--no-session-log",
            ]));
        }
        RuntimeMode::AutoAcceptEdits | RuntimeMode::Auto => {
            args.extend(str_args(&["--trust-workspace"]));
        }
        RuntimeMode::FullAccess => {
            args.extend(str_args(&["--trust-workspace", "--disable-sandbox"]));
        }
    }
    args.extend_from_slice(launch_args);
    args
}

/// Muse Code protocol implementation.
pub struct MuseProtocol {
    resolver: BinaryResolver,
    launch_args: Vec<String>,
}

impl MuseProtocol {
    /// Creates a protocol from driver configuration.
    pub fn new(config: MuseConfig) -> Self {
        let mut resolver = BinaryResolver::new("muse");
        if let Some(path) = config.binary_path {
            resolver = resolver.with_explicit_path(path);
        }
        Self {
            resolver,
            launch_args: config.launch_args,
        }
    }
}

impl StdioProtocol for MuseProtocol {
    fn driver_kind(&self) -> ProviderDriverKind {
        MUSE_KIND
    }

    fn display_name(&self) -> String {
        "Muse Code".to_string()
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
            label: Some("Muse default".to_string()),
            options: Vec::new(),
            supports_images: true,
            supports_streaming: true,
            ..ProviderModelInfo::default()
        }]
    }

    fn constraints(&self) -> Vec<String> {
        vec!["requires an authenticated `muse` CLI exposing `serve`".to_string()]
    }

    fn spawn_spec(&self, request: &SessionStartRequest) -> ProviderResult<SpawnSpec> {
        let program = resolve_program_for(&self.resolver, &request.options)?;
        let launch_args = effective_launch_args(&self.launch_args, &request.options);
        Ok(SpawnSpec::new(program)
            .args(build_muse_session_args(request.runtime_mode, &launch_args))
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
        acp_prompt_frames(MUSE_KIND, request, external_session_id)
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
        Box::new(AcpLiteParser::new(MUSE_KIND))
    }
}

/// Direct native Muse Code driver.
pub struct MuseDriver {
    engine: StdioDriver,
}

impl MuseDriver {
    /// Creates a driver using PATH discovery for `muse`.
    pub fn new(provider_instance_id: impl Into<String>) -> Self {
        Self::with_config(provider_instance_id, MuseConfig::default())
    }

    /// Creates a driver from explicit configuration.
    pub fn with_config(provider_instance_id: impl Into<String>, config: MuseConfig) -> Self {
        Self {
            engine: StdioDriver::new(
                provider_instance_id,
                std::sync::Arc::new(MuseProtocol::new(config)),
            ),
        }
    }

    /// Returns the protocol for parser and argument assertions.
    pub fn protocol(config: MuseConfig) -> MuseProtocol {
        MuseProtocol::new(config)
    }

    /// Returns the underlying engine.
    pub fn engine(&self) -> &StdioDriver {
        &self.engine
    }
}

impl_direct_driver!(MuseDriver);

/// Parses one ACP-shaped Muse frame, exposed for protocol tests.
pub fn parse_muse_frame(frame: &Value, turn_id: &str) -> ProviderResult<Vec<ProviderEvent>> {
    let mut parser = AcpLiteParser::new(MUSE_KIND);
    parser.parse_frame(
        frame,
        &FrameContext {
            session_id: "muse-test-session",
            turn_id,
        },
    )
}
