//! Antigravity driver: drives the `antigravity` CLI in its `acp` mode over the
//! ACP JSON-RPC stdio transport.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

use crate::adapter::{
    PermissionDecision, ProviderCapabilities, ProviderDriverKind, ProviderEvent, ProviderModelInfo,
    RuntimeMode, SessionStartRequest, TurnRequest,
};
use crate::error::{ProviderError, ProviderResult};

use super::process::{
    AcpLiteParser, BinaryResolver, FrameContext, FrameParser, SpawnSpec, StdioDriver,
    StdioProtocol, acp_cancel_frames, acp_permission_reply, acp_prelude_frames, acp_prompt_frames,
    effective_launch_args, impl_direct_driver, resolve_managed_antigravity_binary,
    resolve_program_for, str_args,
};

const ANTIGRAVITY_KIND: ProviderDriverKind = ProviderDriverKind::Antigravity;

/// Driver option key carrying added workspace folders (JSON array or newline-separated paths).
pub const OPTION_EXTRA_WORKSPACE_FOLDERS: &str = "extraWorkspaceFolders";

/// Construction options for the Antigravity driver.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AntigravityConfig {
    /// Explicit `antigravity` executable path (bypasses PATH lookup).
    pub binary_path: Option<PathBuf>,
    /// Extra CLI arguments appended to the `acp` arguments.
    pub launch_args: Vec<String>,
    /// Optional `--app-data-dir` profile directory.
    pub app_data_dir: Option<PathBuf>,
    /// Additional workspace folders the session is allowed to read.
    pub extra_workspace_folders: Vec<PathBuf>,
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

    /// Sets additional workspace folders granted to Antigravity sessions.
    pub fn with_extra_workspace_folders(mut self, folders: Vec<PathBuf>) -> Self {
        self.extra_workspace_folders = folders;
        self
    }
}

/// Parses added workspace folder paths from `SessionStartRequest::options`.
pub fn parse_extra_workspace_folders(options: &BTreeMap<String, String>) -> Vec<PathBuf> {
    let Some(raw) = options.get(OPTION_EXTRA_WORKSPACE_FOLDERS) else {
        return Vec::new();
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.starts_with('[')
        && let Ok(parsed) = serde_json::from_str::<Vec<String>>(trimmed)
    {
        return parsed
            .into_iter()
            .map(|entry| entry.trim().to_string())
            .filter(|entry| !entry.is_empty())
            .map(PathBuf::from)
            .collect();
    }
    trimmed
        .lines()
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// Computes the ordered, deduplicated file-read roots granted to Antigravity:
/// primary `cwd`, any added workspace folders, and the attachments directory.
pub fn antigravity_client_file_roots(
    cwd: Option<&Path>,
    extra_roots: &[PathBuf],
    attachments_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut push_unique = |candidate: PathBuf| {
        if !candidate.as_os_str().is_empty() && !roots.contains(&candidate) {
            roots.push(candidate);
        }
    };
    if let Some(cwd) = cwd {
        push_unique(cwd.to_path_buf());
    }
    for extra in extra_roots {
        push_unique(extra.clone());
    }
    if let Some(attachments) = attachments_dir {
        push_unique(attachments.to_path_buf());
    }
    roots
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(component.as_os_str());
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn canonical_or_lexical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| normalize_lexical(path))
}

/// Resolves and verifies that a client read target stays inside `allowed_roots`.
pub fn resolve_antigravity_client_read_path(
    requested: &Path,
    cwd: Option<&Path>,
    allowed_roots: &[PathBuf],
) -> ProviderResult<PathBuf> {
    let joined = if requested.is_absolute() {
        requested.to_path_buf()
    } else if let Some(cwd) = cwd {
        cwd.join(requested)
    } else {
        return Err(ProviderError::PermissionDenied {
            provider: ANTIGRAVITY_KIND.as_str().to_string(),
            message: format!(
                "relative path {} requires a session working directory",
                requested.display()
            ),
        });
    };
    let resolved = canonical_or_lexical(&joined);
    let allowed = allowed_roots
        .iter()
        .any(|root| resolved.starts_with(canonical_or_lexical(root)));
    if !allowed {
        return Err(ProviderError::PermissionDenied {
            provider: ANTIGRAVITY_KIND.as_str().to_string(),
            message: format!(
                "path {} is outside the allowed workspace folders",
                requested.display()
            ),
        });
    }
    Ok(resolved)
}

/// Reads a UTF-8 text file for Antigravity if it stays inside `cwd`, added workspace folders,
/// or the attachments directory.
pub fn read_antigravity_client_text_file(
    requested: &Path,
    cwd: Option<&Path>,
    extra_roots: &[PathBuf],
    attachments_dir: Option<&Path>,
) -> ProviderResult<String> {
    let allowed_roots = antigravity_client_file_roots(cwd, extra_roots, attachments_dir);
    let resolved = resolve_antigravity_client_read_path(requested, cwd, &allowed_roots)?;
    Ok(std::fs::read_to_string(resolved)?)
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
        let mut resolver = BinaryResolver::new("antigravity").with_candidate("agy");
        if let Some(path) = config.binary_path.clone() {
            resolver = resolver.with_explicit_path(path);
        } else if let Some(managed) = resolve_managed_antigravity_binary() {
            resolver = resolver.with_managed_path(managed);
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
            ..ProviderModelInfo::default()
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
        let mut frames = acp_prelude_frames(request)?;
        let mut extra_folders = self.config.extra_workspace_folders.clone();
        extra_folders.extend(parse_extra_workspace_folders(&request.options));
        let roots = antigravity_client_file_roots(Some(&request.cwd), &extra_folders, None);
        if roots.len() > 1
            && let Some(session_frame) = frames.get_mut(1)
            && let Some(params) = session_frame
                .get_mut("params")
                .and_then(Value::as_object_mut)
        {
            let folder_values = roots
                .iter()
                .map(|root| json!(root.to_string_lossy()))
                .collect::<Vec<Value>>();
            params.insert("workspaceFolders".to_string(), Value::Array(folder_values));
        }
        Ok(frames)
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

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn antigravity_reads_files_in_added_workspace_folders_and_rejects_outside_paths() {
        let primary = tempdir().expect("primary workspace");
        let added = tempdir().expect("added workspace");
        let outside = tempdir().expect("outside dir");
        let added_file = added.path().join("notes.txt");
        let outside_file = outside.path().join("secret.txt");
        std::fs::write(&added_file, "from added folder").expect("write added");
        std::fs::write(&outside_file, "forbidden").expect("write outside");

        let extra_roots = vec![added.path().to_path_buf()];
        let contents = read_antigravity_client_text_file(
            &added_file,
            Some(primary.path()),
            &extra_roots,
            None,
        )
        .expect("read added workspace file");
        assert_eq!(contents, "from added folder");

        let denied = read_antigravity_client_text_file(
            &outside_file,
            Some(primary.path()),
            &extra_roots,
            None,
        );
        assert!(matches!(
            denied,
            Err(ProviderError::PermissionDenied { .. })
        ));
    }

    #[test]
    fn antigravity_prelude_passes_added_workspace_folders() {
        let protocol = AntigravityProtocol::new(AntigravityConfig::default());
        let mut options = BTreeMap::new();
        options.insert(
            OPTION_EXTRA_WORKSPACE_FOLDERS.to_string(),
            json!(["/workspace/extra-a", "/workspace/extra-b"]).to_string(),
        );
        let request = SessionStartRequest {
            session_id: "s-1".to_string(),
            thread_id: "t-1".to_string(),
            cwd: PathBuf::from("/workspace/main"),
            model: None,
            runtime_mode: RuntimeMode::AutoAcceptEdits,
            options,
            env: BTreeMap::new(),
            mcp_servers: Vec::new(),
            resume_provider_session_id: None,
        };
        let frames = protocol.prelude_frames(&request).expect("prelude frames");
        let folders = frames[1]
            .get("params")
            .and_then(|p| p.get("workspaceFolders"))
            .and_then(Value::as_array)
            .expect("workspaceFolders array");
        assert_eq!(
            folders,
            &vec![
                json!("/workspace/main"),
                json!("/workspace/extra-a"),
                json!("/workspace/extra-b"),
            ]
        );
    }
}
