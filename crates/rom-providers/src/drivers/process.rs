//! Shared subprocess spawning, NDJSON framing, and the direct-driver engine.
//!
//! Every direct driver in this module tree talks to a locally installed CLI over
//! line-delimited JSON on stdio, so the transport, the framing, and the session
//! bookkeeping live here while each driver keeps its own explicit protocol mapping
//! in its own file. Nothing here depends on `crate::acp`: the ACP-lite framing
//! helpers at the bottom are a local subset used only by drivers whose upstream
//! binary exposes an ACP stdio interface.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::{Mutex, mpsc};

use crate::adapter::{
    McpBridgeInjection, PermissionDecision, ProviderAdapter, ProviderCapabilities,
    ProviderDescriptor, ProviderDriverKind, ProviderEvent, ProviderModelInfo,
    ProviderSessionHandle, RuntimeMode, SessionStartRequest, TurnRequest,
};
use crate::error::{ProviderError, ProviderResult};

const TERMINATE_TIMEOUT: Duration = Duration::from_secs(5);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_VERSION_CHARS: usize = 120;

/// Suppresses console window allocation on Windows for background CLI child processes.
#[cfg(windows)]
pub(crate) fn configure_no_window(command: &mut tokio::process::Command) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

/// No-op on non-Windows platforms.
#[cfg(not(windows))]
pub(crate) fn configure_no_window(_command: &mut tokio::process::Command) {}

/// Driver option key carrying an explicit absolute path to the CLI binary.
pub const OPTION_BINARY_PATH: &str = "binaryPath";
/// Driver option key carrying extra CLI arguments, whitespace separated.
pub const OPTION_LAUNCH_ARGS: &str = "launchArgs";
/// Driver option key carrying a custom HTTP base URL (OpenCode, Grok).
pub const OPTION_BASE_URL: &str = "baseUrl";

/// Builds the typed protocol error for one driver.
pub fn protocol_error(kind: ProviderDriverKind, message: impl Into<String>) -> ProviderError {
    ProviderError::Protocol {
        provider: kind.as_str().to_string(),
        message: message.into(),
    }
}

/// Builds the typed process error for one driver.
pub fn process_error(kind: ProviderDriverKind, message: impl Into<String>) -> ProviderError {
    ProviderError::Process {
        provider: kind.as_str().to_string(),
        message: message.into(),
    }
}

/// Parses one NDJSON line, treating blank lines as keep-alive padding.
pub fn parse_ndjson_line(line: &str) -> ProviderResult<Option<Value>> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let frame = serde_json::from_str::<Value>(trimmed)?;
    Ok(Some(frame))
}

/// Reads an optional string field without panicking on unexpected shapes.
pub fn json_string(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// Reads a nested optional string field without panicking on unexpected shapes.
pub fn json_string_at(value: &Value, path: &[&str]) -> Option<String> {
    let mut cursor = value;
    for key in path {
        cursor = cursor.get(*key)?;
    }
    cursor.as_str().map(ToString::to_string)
}

/// Reads an optional unsigned integer field without panicking on unexpected shapes.
pub fn json_u64(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

/// Serializes a JSON-RPC id string back into the numeric id the peer sent.
pub fn json_id(request_id: &str) -> Value {
    match request_id.parse::<u64>() {
        Ok(number) => Value::from(number),
        Err(_) => Value::from(request_id.to_string()),
    }
}

fn first_line(text: &str) -> String {
    match text.lines().next() {
        Some(line) => line.trim().chars().take(MAX_VERSION_CHARS).collect(),
        None => String::new(),
    }
}

/// Splits a whitespace separated launch-argument option into individual arguments.
pub fn split_launch_args(raw: &str) -> Vec<String> {
    raw.split_whitespace().map(ToString::to_string).collect()
}

/// Materializes a static argument slice into owned CLI arguments.
pub fn str_args(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_string()).collect()
}

/// Reads a driver option from a session request, ignoring blank values.
pub fn option_value(options: &BTreeMap<String, String>, key: &str) -> Option<String> {
    options
        .get(key)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Resolves the launch arguments, preferring a per-request override.
pub fn effective_launch_args(
    defaults: &[String],
    options: &BTreeMap<String, String>,
) -> Vec<String> {
    match option_value(options, OPTION_LAUNCH_ARGS) {
        Some(raw) => split_launch_args(&raw),
        None => defaults.to_vec(),
    }
}

/// Resolves the CLI binary for one request, honouring a per-request override.
pub fn resolve_program_for(
    resolver: &BinaryResolver,
    options: &BTreeMap<String, String>,
) -> ProviderResult<PathBuf> {
    match option_value(options, OPTION_BINARY_PATH) {
        Some(path) => BinaryResolver::new(resolver.program())
            .with_explicit_path(PathBuf::from(path))
            .resolve(),
        None => resolver.resolve(),
    }
}

/// Resolves a CLI binary from an explicit path, managed Romulus/T3 tool paths, or PATH.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryResolver {
    program: String,
    candidates: Vec<String>,
    managed_paths: Vec<PathBuf>,
    explicit_path: Option<PathBuf>,
}

impl BinaryResolver {
    /// Creates a resolver for the primary program name.
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            candidates: Vec::new(),
            managed_paths: Vec::new(),
            explicit_path: None,
        }
    }

    /// Adds a fallback executable name that is probed after the primary program.
    pub fn with_candidate(mut self, candidate: impl Into<String>) -> Self {
        self.candidates.push(candidate.into());
        self
    }

    /// Adds a Romulus-managed binary path probed after `explicit_path` and before PATH lookups.
    pub fn with_managed_path(mut self, path: PathBuf) -> Self {
        if !self.managed_paths.contains(&path) {
            self.managed_paths.push(path);
        }
        self
    }

    /// Adds multiple Romulus-managed binary paths probed before PATH lookups.
    pub fn with_managed_paths(mut self, paths: impl IntoIterator<Item = PathBuf>) -> Self {
        for path in paths {
            self = self.with_managed_path(path);
        }
        self
    }

    /// Pins the resolver to one explicit path, bypassing PATH lookups.
    pub fn with_explicit_path(mut self, path: PathBuf) -> Self {
        self.explicit_path = Some(path);
        self
    }

    /// Returns the primary program name.
    pub fn program(&self) -> &str {
        &self.program
    }

    /// Returns the pinned path, when configured.
    pub fn explicit_path(&self) -> Option<&Path> {
        self.explicit_path.as_deref()
    }

    /// Returns the probed executable path or a typed unavailability error.
    pub fn resolve(&self) -> ProviderResult<PathBuf> {
        if let Some(path) = &self.explicit_path {
            if path.is_file() {
                return Ok(path.clone());
            }
            return Err(ProviderError::Unavailable {
                provider: self.program.clone(),
                reason: format!("configured binary path does not exist: {}", path.display()),
            });
        }
        for path in &self.managed_paths {
            if path.is_file() {
                return Ok(path.clone());
            }
        }
        if let Ok(found) = which::which(&self.program) {
            return Ok(found);
        }
        for candidate in &self.candidates {
            if let Ok(found) = which::which(candidate) {
                return Ok(found);
            }
        }
        Err(ProviderError::Unavailable {
            provider: self.program.clone(),
            reason: format!("no `{}` executable found on PATH", self.program),
        })
    }
}

/// Returns ordered Romulus home roots (`$ROM_HOME`, `$T3CODE_HOME`, `~/.rom`, `~/.t3`).
pub fn default_rom_home_dirs() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut push_unique = |path: PathBuf| {
        if !path.as_os_str().is_empty() && !roots.contains(&path) {
            roots.push(path);
        }
    };
    for var in ["ROM_HOME", "T3CODE_HOME"] {
        if let Ok(raw) = std::env::var(var) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                push_unique(PathBuf::from(trimmed));
            }
        }
    }
    if let Some(home) = dirs::home_dir() {
        push_unique(home.join(".rom"));
        push_unique(home.join(".t3"));
    }
    roots
}

fn platform_tool_dir_candidates() -> &'static [&'static str] {
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        &["win32-arm64", "windows-aarch64", "windows-arm64"]
    }
    #[cfg(all(target_os = "windows", not(target_arch = "aarch64")))]
    {
        &["win32-x64", "windows-x86_64", "windows-x64"]
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        &["darwin-arm64", "macos-aarch64", "darwin-aarch64"]
    }
    #[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
    {
        &["darwin-x64", "macos-x86_64", "darwin-x86_64"]
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        &["linux-arm64", "linux-aarch64"]
    }
    #[cfg(all(target_os = "linux", not(target_arch = "aarch64")))]
    {
        &["linux-x64", "linux-x86_64"]
    }
}

fn find_executable_in_dir(dir: &Path, candidate_names: &[&str]) -> Option<PathBuf> {
    for raw_name in candidate_names {
        let name = raw_name.trim();
        if name.is_empty() {
            continue;
        }
        #[cfg(windows)]
        {
            if !name.ends_with(".exe") {
                let exe = dir.join(format!("{name}.exe"));
                if exe.is_file() {
                    return Some(exe);
                }
            }
        }
        let exact = dir.join(name);
        if exact.is_file() {
            return Some(exact);
        }
    }
    None
}

/// Resolves the managed Antigravity ACP binary under `<root>/tools/antigravity-acp/<platform>/`.
pub fn resolve_managed_antigravity_binary_in(roots: &[PathBuf]) -> Option<PathBuf> {
    const NAMES: &[&str] = &["agy", "antigravity", "agy_acp_server"];
    for root in roots {
        let base = root.join("tools").join("antigravity-acp");
        for platform in platform_tool_dir_candidates() {
            let platform_dir = base.join(platform);
            if !platform_dir.is_dir() {
                continue;
            }
            let active_path = platform_dir.join("active.json");
            if let Ok(raw) = std::fs::read_to_string(&active_path)
                && let Ok(parsed) = serde_json::from_str::<Value>(&raw)
                && let Some(release_id) = parsed
                    .get("releaseId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                let version_dir = platform_dir.join("versions").join(release_id);
                if let Some(found) = find_executable_in_dir(&version_dir, NAMES) {
                    return Some(found);
                }
            }
            let versions_dir = platform_dir.join("versions");
            if let Ok(entries) = std::fs::read_dir(&versions_dir) {
                let mut version_dirs: Vec<PathBuf> = entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.is_dir())
                    .collect();
                version_dirs.sort();
                for dir in version_dirs.into_iter().rev() {
                    if let Some(found) = find_executable_in_dir(&dir, NAMES) {
                        return Some(found);
                    }
                }
            }
            if let Some(found) = find_executable_in_dir(&platform_dir, NAMES) {
                return Some(found);
            }
        }
    }
    None
}

/// Resolves the managed Antigravity ACP binary across default Romulus/T3 home roots.
pub fn resolve_managed_antigravity_binary() -> Option<PathBuf> {
    resolve_managed_antigravity_binary_in(&default_rom_home_dirs())
}

fn parse_version_sort_key(name: &str) -> (Vec<u64>, String) {
    let trimmed = name.trim().trim_start_matches('v');
    let nums: Vec<u64> = trimmed
        .split('.')
        .map(|part| {
            part.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
                .parse::<u64>()
                .unwrap_or(0)
        })
        .collect();
    (nums, name.to_owned())
}

/// Resolves a managed ACP/CLI tool binary under `<root>/tools/<agent_id>/<version>/<platform>/`.
pub fn resolve_managed_tool_binary_in(
    roots: &[PathBuf],
    agent_id: &str,
    candidate_names: &[&str],
) -> Option<PathBuf> {
    let trimmed_agent = agent_id.trim();
    if trimmed_agent.is_empty() || candidate_names.is_empty() {
        return None;
    }
    for root in roots {
        let tool_root = root.join("tools").join(trimmed_agent);
        if !tool_root.is_dir() {
            continue;
        }
        let mut version_dirs: Vec<PathBuf> = std::fs::read_dir(&tool_root)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        version_dirs.sort_by(|left, right| {
            let l_key = left
                .file_name()
                .and_then(|n| n.to_str())
                .map(parse_version_sort_key);
            let r_key = right
                .file_name()
                .and_then(|n| n.to_str())
                .map(parse_version_sort_key);
            r_key.cmp(&l_key)
        });
        for version_dir in version_dirs {
            for platform in platform_tool_dir_candidates() {
                let plat_dir = version_dir.join(platform);
                if plat_dir.is_dir()
                    && let Some(found) = find_executable_in_dir(&plat_dir, candidate_names)
                {
                    return Some(found);
                }
            }
            if let Some(found) = find_executable_in_dir(&version_dir, candidate_names) {
                return Some(found);
            }
            if let Ok(sub_entries) = std::fs::read_dir(&version_dir) {
                for entry in sub_entries.flatten() {
                    let path = entry.path();
                    if path.is_dir()
                        && let Some(found) = find_executable_in_dir(&path, candidate_names)
                    {
                        return Some(found);
                    }
                }
            }
        }
        if let Some(found) = find_executable_in_dir(&tool_root, candidate_names) {
            return Some(found);
        }
    }
    None
}

/// Resolves a managed ACP/CLI tool binary across default Romulus/T3 home roots.
pub fn resolve_managed_tool_binary(agent_id: &str, candidate_names: &[&str]) -> Option<PathBuf> {
    resolve_managed_tool_binary_in(&default_rom_home_dirs(), agent_id, candidate_names)
}

/// One fully resolved child process invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnSpec {
    /// Resolved executable path.
    pub program: PathBuf,
    /// Ordered CLI arguments.
    pub args: Vec<String>,
    /// Working directory for the child.
    pub cwd: Option<PathBuf>,
    /// Extra environment variables for the child.
    pub env: BTreeMap<String, String>,
}

impl SpawnSpec {
    /// Creates a spec for a resolved executable.
    pub fn new(program: PathBuf) -> Self {
        Self {
            program,
            args: Vec::new(),
            cwd: None,
            env: BTreeMap::new(),
        }
    }

    /// Appends one CLI argument.
    pub fn arg(mut self, argument: impl Into<String>) -> Self {
        self.args.push(argument.into());
        self
    }

    /// Appends several CLI arguments.
    pub fn args<I, S>(mut self, arguments: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(arguments.into_iter().map(Into::into));
        self
    }

    /// Sets the child working directory.
    pub fn with_cwd(mut self, cwd: PathBuf) -> Self {
        self.cwd = Some(cwd);
        self
    }

    /// Merges extra environment variables into the child environment.
    pub fn with_env(mut self, env: &BTreeMap<String, String>) -> Self {
        for (key, value) in env {
            self.env.insert(key.clone(), value.clone());
        }
        self
    }

    /// Builds the tokio command for this spec.
    pub fn command(&self) -> tokio::process::Command {
        let mut command = tokio::process::Command::new(&self.program);
        configure_no_window(&mut command);
        command.args(&self.args);
        if let Some(cwd) = &self.cwd {
            command.current_dir(cwd);
        }
        for (key, value) in &self.env {
            command.env(key, value);
        }
        command
    }
}

/// Bidirectional line-delimited JSON transport for one exact child process.
pub struct StdioTransport {
    kind: ProviderDriverKind,
    stdin: Mutex<Option<ChildStdin>>,
    stdout: Mutex<Option<Lines<BufReader<ChildStdout>>>>,
    child: Mutex<Child>,
    pid: Option<u32>,
}

impl StdioTransport {
    /// Spawns the configured CLI with piped stdio and a self-killing child guard.
    pub async fn spawn(kind: ProviderDriverKind, spec: &SpawnSpec) -> ProviderResult<Arc<Self>> {
        let mut command = spec.command();
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|error| {
            process_error(
                kind,
                format!("failed to spawn {}: {error}", spec.program.display()),
            )
        })?;
        let pid = child.id();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let Some(stdout) = stdout else {
            if let Err(error) = child.start_kill() {
                tracing::debug!(
                    target: "rom_providers::drivers",
                    "failed to signal a child without stdout: {error}"
                );
            }
            return Err(process_error(kind, "child process stdout is unavailable"));
        };
        if let Some(stderr) = stderr {
            let label = kind.as_str().to_string();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::debug!(
                        target: "rom_providers::drivers",
                        driver = %label,
                        "{line}"
                    );
                }
            });
        }
        Ok(Arc::new(Self {
            kind,
            stdin: Mutex::new(stdin),
            stdout: Mutex::new(Some(BufReader::new(stdout).lines())),
            child: Mutex::new(child),
            pid,
        }))
    }

    /// Returns the OS process id of the spawned child, when the platform reports one.
    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Writes one JSON frame followed by a newline and flushes the pipe.
    pub async fn write_frame(&self, frame: &Value) -> ProviderResult<()> {
        let line = serde_json::to_string(frame)?;
        self.write_line(&line).await
    }

    /// Writes one raw line followed by a newline and flushes the pipe.
    pub async fn write_line(&self, line: &str) -> ProviderResult<()> {
        let mut guard = self.stdin.lock().await;
        let Some(stdin) = guard.as_mut() else {
            return Err(process_error(self.kind, "child stdin is already closed"));
        };
        stdin.write_all(line.as_bytes()).await?;
        stdin.write_all(b"\n").await?;
        stdin.flush().await?;
        Ok(())
    }

    /// Reads the next JSON frame, returning `None` once the child closes stdout.
    pub async fn read_frame(&self) -> ProviderResult<Option<Value>> {
        let mut guard = self.stdout.lock().await;
        let outcome = match guard.as_mut() {
            Some(lines) => lines.next_line().await,
            None => return Ok(None),
        };
        match outcome {
            Ok(Some(line)) => parse_ndjson_line(&line),
            Ok(None) => {
                *guard = None;
                Ok(None)
            }
            Err(error) => {
                *guard = None;
                Err(ProviderError::Io(error))
            }
        }
    }

    /// Closes stdin, drops the reader, and reaps only this exact child process.
    pub async fn terminate(&self) -> ProviderResult<()> {
        {
            let mut stdin = self.stdin.lock().await;
            *stdin = None;
        }
        {
            let mut stdout = self.stdout.lock().await;
            *stdout = None;
        }
        let mut child = self.child.lock().await;
        let still_running = match child.try_wait() {
            Ok(status) => status.is_none(),
            Err(_) => true,
        };
        if still_running {
            match child.start_kill() {
                Ok(()) => {}
                Err(error) => {
                    tracing::debug!(
                        target: "rom_providers::drivers",
                        driver = self.kind.as_str(),
                        "failed to signal the child for termination: {error}"
                    );
                }
            }
        }
        match tokio::time::timeout(TERMINATE_TIMEOUT, child.wait()).await {
            Ok(Ok(_status)) => Ok(()),
            Ok(Err(error)) => Err(ProviderError::Io(error)),
            Err(_elapsed) => Err(ProviderError::Timeout(format!(
                "timed out terminating the {} child process",
                self.kind.as_str()
            ))),
        }
    }
}

impl Drop for StdioTransport {
    fn drop(&mut self) {
        if let Some(stdin) = self.stdin.get_mut().take() {
            drop(stdin);
        }
        let child = self.child.get_mut();
        if let Err(error) = child.start_kill() {
            tracing::debug!(
                target: "rom_providers::drivers",
                "failed to signal the child on drop: {error}"
            );
        }
    }
}

/// Session context passed to pure frame parsers.
#[derive(Debug, Clone, Copy)]
pub struct FrameContext<'a> {
    /// Romulus session id owning the stream.
    pub session_id: &'a str,
    /// Active turn id, or an empty string while a handshake is streaming.
    pub turn_id: &'a str,
}

/// Pure, deterministic protocol parser: one JSON frame in, zero or more events out.
pub trait FrameParser: Send {
    /// Maps one inbound frame to normalized provider events.
    fn parse_frame(
        &mut self,
        frame: &Value,
        context: &FrameContext<'_>,
    ) -> ProviderResult<Vec<ProviderEvent>>;

    /// Returns the provider's own session id discovered on the stream, if any.
    fn external_session_id(&self) -> Option<String> {
        None
    }

    /// Reports whether a connection handshake has seen every frame it requires.
    fn handshake_complete(&self) -> bool {
        true
    }
}

/// One live direct-driver session: transport, parser, and turn bookkeeping.
pub struct StdioSession {
    handle: ProviderSessionHandle,
    transport: Mutex<Option<Arc<StdioTransport>>>,
    parser: Mutex<Box<dyn FrameParser>>,
    active_turn: Mutex<Option<String>>,
    external_session_id: Mutex<Option<String>>,
    last_activity: Mutex<Instant>,
}

impl StdioSession {
    /// Returns the handle issued when the session was opened.
    pub fn handle(&self) -> &ProviderSessionHandle {
        &self.handle
    }

    /// Returns the instant this session was last active.
    pub async fn last_activity(&self) -> Instant {
        *self.last_activity.lock().await
    }

    /// Updates the last-activity timestamp for idle TTL accounting.
    pub async fn touch(&self, at: Instant) {
        *self.last_activity.lock().await = at;
    }

    /// Returns the live transport, when a child process is attached.
    pub async fn transport(&self) -> Option<Arc<StdioTransport>> {
        self.transport.lock().await.clone()
    }

    /// Attaches (or detaches) the child process backing this session.
    pub async fn set_transport(&self, transport: Option<Arc<StdioTransport>>) {
        *self.transport.lock().await = transport;
    }

    /// Returns the attached transport or a typed request error.
    pub async fn require_transport(&self) -> ProviderResult<Arc<StdioTransport>> {
        match self.transport().await {
            Some(transport) => Ok(transport),
            None => Err(ProviderError::InvalidRequest(
                "session has no attached child process".to_string(),
            )),
        }
    }

    /// Returns the current provider-side session id.
    pub async fn external_session_id(&self) -> Option<String> {
        self.external_session_id.lock().await.clone()
    }

    /// Records a newly discovered provider-side session id.
    pub async fn sync_external_session_id(&self, candidate: Option<String>) {
        let Some(candidate) = candidate else {
            return;
        };
        let mut guard = self.external_session_id.lock().await;
        if guard.as_deref() != Some(candidate.as_str()) {
            *guard = Some(candidate);
        }
    }

    /// Returns the active turn id, when a turn is running.
    pub async fn active_turn(&self) -> Option<String> {
        self.active_turn.lock().await.clone()
    }

    /// Replaces the active turn id.
    pub async fn set_active_turn(&self, turn_id: Option<String>) {
        let mut guard = self.active_turn.lock().await;
        *guard = turn_id;
    }
}

/// Protocol contract every direct stdio driver implements explicitly.
pub trait StdioProtocol: Send + Sync {
    /// Driver kind reported to the registry.
    fn driver_kind(&self) -> ProviderDriverKind;

    /// Human readable provider name.
    fn display_name(&self) -> String;

    /// Binary resolver used by `probe` and by default session launches.
    fn resolver(&self) -> &BinaryResolver;

    /// Capability flags mirroring the provider's Milestone 1 contract.
    fn capabilities(&self) -> ProviderCapabilities;

    /// Runtime modes the driver can honour.
    fn runtime_modes(&self) -> Vec<RuntimeMode>;

    /// Models advertised without a network round trip.
    fn models(&self) -> Vec<ProviderModelInfo> {
        Vec::new()
    }

    /// Static constraints surfaced to the UI.
    fn constraints(&self) -> Vec<String> {
        Vec::new()
    }

    /// Arguments used for the version probe.
    fn version_args(&self) -> Vec<String> {
        vec!["--version".to_string()]
    }

    /// Builds the exact spawn specification for one session.
    fn spawn_spec(&self, request: &SessionStartRequest) -> ProviderResult<SpawnSpec>;

    /// Frames written before the first turn (connection handshake).
    fn prelude_frames(&self, _request: &SessionStartRequest) -> ProviderResult<Vec<Value>> {
        Ok(Vec::new())
    }

    /// Whether `start_session` must wait for `FrameParser::handshake_complete`.
    fn needs_handshake(&self) -> bool {
        false
    }

    /// Whether each turn needs a fresh child process with the prompt in argv.
    fn per_turn_process(&self) -> bool {
        false
    }

    /// Builds the spawn specification for one prompt turn of a per-turn driver.
    fn turn_spawn_spec(
        &self,
        _request: &TurnRequest,
        _external_session_id: Option<&str>,
    ) -> ProviderResult<SpawnSpec> {
        Err(protocol_error(
            self.driver_kind(),
            "per-turn driver did not implement `turn_spawn_spec`",
        ))
    }

    /// Builds the frames that submit one prompt turn.
    fn prompt_frames(
        &self,
        request: &TurnRequest,
        external_session_id: Option<&str>,
    ) -> ProviderResult<Vec<Value>>;

    /// Builds the frames that interrupt the running turn.
    fn interrupt_frames(
        &self,
        _turn_id: &str,
        _external_session_id: Option<&str>,
    ) -> ProviderResult<Vec<Value>> {
        Ok(Vec::new())
    }

    /// Builds the frame that answers one permission request.
    fn permission_frame(
        &self,
        request_id: &str,
        decision: &PermissionDecision,
    ) -> ProviderResult<Value>;

    /// Creates the pure parser for one session stream.
    fn parser(&self) -> Box<dyn FrameParser>;

    /// Whether a released session can be restored natively after restart.
    fn can_resume_after_restart(&self) -> bool {
        self.capabilities().session_resume
    }
}

fn session_not_found(session_id: &str) -> ProviderError {
    ProviderError::SessionNotFound(session_id.to_string())
}

fn is_terminal(event: &ProviderEvent) -> bool {
    matches!(
        event,
        ProviderEvent::TurnCompleted { .. }
            | ProviderEvent::TurnFailed { .. }
            | ProviderEvent::TurnInterrupted { .. }
    )
}

/// Engine shared by every stdio-based direct driver.
pub struct StdioDriver {
    provider_instance_id: String,
    protocol: Arc<dyn StdioProtocol>,
    sessions: Mutex<HashMap<String, Arc<StdioSession>>>,
}

impl StdioDriver {
    /// Creates an engine driving one CLI protocol.
    pub fn new(provider_instance_id: impl Into<String>, protocol: Arc<dyn StdioProtocol>) -> Self {
        Self {
            provider_instance_id: provider_instance_id.into(),
            protocol,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Returns the provider instance id this engine serves.
    pub fn instance_id(&self) -> &str {
        &self.provider_instance_id
    }

    /// Returns the protocol implementation behind this engine.
    pub fn protocol(&self) -> &Arc<dyn StdioProtocol> {
        &self.protocol
    }

    /// Looks up one live session or fails with `SessionNotFound`.
    pub async fn session(&self, session_id: &str) -> ProviderResult<Arc<StdioSession>> {
        let session = self.sessions.lock().await.get(session_id).cloned();
        session.ok_or_else(|| session_not_found(session_id))
    }

    /// Evicts idle sessions whose elapsed idle time meets or exceeds `ttl`, skipping active turns.
    pub async fn evict_idle_sessions(&self, now: Instant, ttl: Duration) -> Vec<String> {
        let candidates: Vec<(String, Arc<StdioSession>)> = {
            let guard = self.sessions.lock().await;
            guard
                .iter()
                .map(|(id, session)| (id.clone(), Arc::clone(session)))
                .collect()
        };
        let mut evicted = Vec::new();
        for (session_id, session) in candidates {
            if session.active_turn().await.is_some() {
                continue;
            }
            let last = session.last_activity().await;
            if now.saturating_duration_since(last) < ttl {
                continue;
            }
            let removed = self.sessions.lock().await.remove(&session_id);
            if let Some(removed) = removed {
                if let Some(transport) = removed.transport().await {
                    let _ = transport.terminate().await;
                    removed.set_transport(None).await;
                }
                evicted.push(session_id);
            }
        }
        evicted
    }

    async fn emit(events: &mpsc::Sender<ProviderEvent>, event: ProviderEvent) -> bool {
        events.send(event).await.is_ok()
    }

    /// Registers a session whose child process is spawned per turn.
    async fn open_per_turn_session(
        &self,
        request: SessionStartRequest,
        events: mpsc::Sender<ProviderEvent>,
    ) -> ProviderResult<ProviderSessionHandle> {
        let external_session_id = request.resume_provider_session_id.clone();
        let handle = ProviderSessionHandle {
            session_id: request.session_id.clone(),
            provider_instance_id: self.provider_instance_id.clone(),
            external_session_id: external_session_id.clone(),
            active_model: request.model.clone(),
        };
        let session = Arc::new(StdioSession {
            handle: handle.clone(),
            transport: Mutex::new(None),
            parser: Mutex::new(self.protocol.parser()),
            active_turn: Mutex::new(None),
            external_session_id: Mutex::new(external_session_id.clone()),
            last_activity: Mutex::new(Instant::now()),
        });
        self.sessions
            .lock()
            .await
            .insert(request.session_id.clone(), session);
        Self::emit(
            &events,
            ProviderEvent::SessionStarted {
                session_id: request.session_id.clone(),
                external_session_id,
                protocol_version: None,
            },
        )
        .await;
        Ok(handle)
    }

    /// Drives one turn to its terminal frame on the session's parser.
    async fn execute_turn(
        &self,
        session: Arc<StdioSession>,
        request: TurnRequest,
        events: mpsc::Sender<ProviderEvent>,
    ) -> ProviderResult<()> {
        let kind = self.protocol.driver_kind();
        let turn_id = request.turn_id.clone();
        let context = FrameContext {
            session_id: &request.session_id,
            turn_id: &turn_id,
        };
        if !Self::emit(
            &events,
            ProviderEvent::TurnStarted {
                turn_id: turn_id.clone(),
                model: request.model.clone(),
            },
        )
        .await
        {
            return Ok(());
        }
        let per_turn = self.protocol.per_turn_process();
        let transport = if per_turn {
            let external_session_id = session.external_session_id().await;
            let spec = self
                .protocol
                .turn_spawn_spec(&request, external_session_id.as_deref())?;
            let transport = StdioTransport::spawn(kind, &spec).await?;
            session.set_transport(Some(Arc::clone(&transport))).await;
            transport
        } else {
            session.require_transport().await?
        };
        let external_session_id = session.external_session_id().await;
        let frames = self
            .protocol
            .prompt_frames(&request, external_session_id.as_deref())?;
        let outcome = self
            .stream_events(&session, &transport, &context, frames, &events, kind)
            .await;
        if per_turn {
            if let Err(error) = transport.terminate().await {
                tracing::debug!(
                    target: "rom_providers::drivers",
                    driver = kind.as_str(),
                    "failed to terminate the per-turn child process: {error}"
                );
            }
            session.set_transport(None).await;
        }
        outcome
    }

    /// Writes the turn frames, then forwards parsed events until a terminal frame.
    async fn stream_events(
        &self,
        session: &Arc<StdioSession>,
        transport: &Arc<StdioTransport>,
        context: &FrameContext<'_>,
        frames: Vec<Value>,
        events: &mpsc::Sender<ProviderEvent>,
        kind: ProviderDriverKind,
    ) -> ProviderResult<()> {
        for frame in frames {
            transport.write_frame(&frame).await?;
        }
        loop {
            let frame = match transport.read_frame().await {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(ProviderError::Json(error)) => {
                    tracing::debug!(
                        target: "rom_providers::drivers",
                        driver = kind.as_str(),
                        "skipping unparsable frame: {error}"
                    );
                    continue;
                }
                Err(error) => return Err(error),
            };
            let (parsed, discovered) = {
                let mut parser = session.parser.lock().await;
                let parsed = parser.parse_frame(&frame, context)?;
                let discovered = parser.external_session_id();
                (parsed, discovered)
            };
            session.sync_external_session_id(discovered).await;
            for event in parsed {
                let finished = is_terminal(&event);
                if !Self::emit(events, event).await {
                    return Ok(());
                }
                if finished {
                    return Ok(());
                }
            }
        }
        let message = format!(
            "{} closed the turn stream without a terminal frame",
            kind.as_str()
        );
        Self::emit(
            events,
            ProviderEvent::TurnFailed {
                turn_id: context.turn_id.to_string(),
                message: message.clone(),
                recoverable: false,
            },
        )
        .await;
        Err(protocol_error(kind, message))
    }
}

/// Reads the CLI version string, returning `None` on any failure (probe stays graceful).
pub async fn read_version(
    kind: ProviderDriverKind,
    program: &Path,
    args: &[String],
) -> Option<String> {
    let mut command = tokio::process::Command::new(program);
    configure_no_window(&mut command);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    match tokio::time::timeout(VERSION_PROBE_TIMEOUT, command.output()).await {
        Ok(Ok(output)) => {
            let text = String::from_utf8_lossy(&output.stdout);
            let version = first_line(&text);
            if version.is_empty() {
                None
            } else {
                Some(version)
            }
        }
        Ok(Err(error)) => {
            tracing::debug!(
                target: "rom_providers::drivers",
                driver = kind.as_str(),
                "version probe failed: {error}"
            );
            None
        }
        Err(_elapsed) => None,
    }
}

#[async_trait]
impl ProviderAdapter for StdioDriver {
    fn provider_instance_id(&self) -> &str {
        &self.provider_instance_id
    }

    fn driver_kind(&self) -> ProviderDriverKind {
        self.protocol.driver_kind()
    }

    async fn probe(&self) -> ProviderResult<ProviderDescriptor> {
        let kind = self.protocol.driver_kind();
        let mut descriptor = ProviderDescriptor {
            provider_instance_id: self.provider_instance_id.clone(),
            driver_kind: kind,
            display_name: self.protocol.display_name(),
            available: false,
            executable_path: None,
            version: None,
            capabilities: self.protocol.capabilities(),
            runtime_modes: self.protocol.runtime_modes(),
            models: self.protocol.models(),
            constraints: self.protocol.constraints(),
        };
        match self.protocol.resolver().resolve() {
            Ok(path) => {
                let version = read_version(kind, &path, &self.protocol.version_args()).await;
                let is_grok_agent_collision = kind == ProviderDriverKind::Cursor
                    && path
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .is_some_and(|stem| stem.eq_ignore_ascii_case("agent"))
                    && version
                        .as_deref()
                        .is_some_and(|ver| ver.to_ascii_lowercase().starts_with("grok "));
                if is_grok_agent_collision {
                    descriptor.constraints.push(
                        "unavailable: resolved `agent` binary belongs to Grok, not cursor-agent"
                            .to_string(),
                    );
                } else {
                    descriptor.version = version;
                    descriptor.executable_path = Some(path);
                    descriptor.available = true;
                }
            }
            Err(error) => {
                descriptor.constraints.push(format!("unavailable: {error}"));
            }
        }
        Ok(descriptor)
    }

    async fn start_session(
        &self,
        request: SessionStartRequest,
        events: mpsc::Sender<ProviderEvent>,
    ) -> ProviderResult<ProviderSessionHandle> {
        let kind = self.protocol.driver_kind();
        if self.protocol.per_turn_process() {
            return self.open_per_turn_session(request, events).await;
        }
        let spec = self.protocol.spawn_spec(&request)?;
        let transport = StdioTransport::spawn(kind, &spec).await?;
        let mut parser = self.protocol.parser();
        let handshake_context = FrameContext {
            session_id: &request.session_id,
            turn_id: "",
        };
        for frame in self.protocol.prelude_frames(&request)? {
            transport.write_frame(&frame).await?;
        }
        if self.protocol.needs_handshake() {
            let deadline = tokio::time::Instant::now() + HANDSHAKE_TIMEOUT;
            while !parser.handshake_complete() {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    return Err(ProviderError::Timeout(format!(
                        "{} handshake timed out",
                        kind.as_str()
                    )));
                }
                let frame = match tokio::time::timeout(remaining, transport.read_frame()).await {
                    Ok(Ok(Some(frame))) => frame,
                    Ok(Ok(None)) => {
                        return Err(protocol_error(
                            kind,
                            "child process exited during the protocol handshake",
                        ));
                    }
                    Ok(Err(error)) => return Err(error),
                    Err(_elapsed) => {
                        return Err(ProviderError::Timeout(format!(
                            "{} handshake timed out",
                            kind.as_str()
                        )));
                    }
                };
                let parsed = parser.parse_frame(&frame, &handshake_context)?;
                for event in parsed {
                    if !Self::emit(&events, event).await {
                        break;
                    }
                }
            }
        }
        let external_session_id = parser
            .external_session_id()
            .or_else(|| request.resume_provider_session_id.clone());
        let handle = ProviderSessionHandle {
            session_id: request.session_id.clone(),
            provider_instance_id: self.provider_instance_id.clone(),
            external_session_id: external_session_id.clone(),
            active_model: request.model.clone(),
        };
        let session = Arc::new(StdioSession {
            handle: handle.clone(),
            transport: Mutex::new(Some(Arc::clone(&transport))),
            parser: Mutex::new(parser),
            active_turn: Mutex::new(None),
            external_session_id: Mutex::new(external_session_id.clone()),
            last_activity: Mutex::new(Instant::now()),
        });
        self.sessions
            .lock()
            .await
            .insert(request.session_id.clone(), Arc::clone(&session));
        Self::emit(
            &events,
            ProviderEvent::SessionStarted {
                session_id: request.session_id.clone(),
                external_session_id,
                protocol_version: None,
            },
        )
        .await;
        Ok(handle)
    }

    async fn run_turn(
        &self,
        request: TurnRequest,
        events: mpsc::Sender<ProviderEvent>,
    ) -> ProviderResult<()> {
        let session = self.session(&request.session_id).await?;
        let turn_id = request.turn_id.clone();
        session.touch(Instant::now()).await;
        session.set_active_turn(Some(turn_id)).await;
        let outcome = self
            .execute_turn(Arc::clone(&session), request, events)
            .await;
        session.set_active_turn(None).await;
        session.touch(Instant::now()).await;
        outcome
    }

    async fn respond_permission(
        &self,
        session_id: &str,
        decision: PermissionDecision,
    ) -> ProviderResult<()> {
        let session = self.session(session_id).await?;
        let transport = session.require_transport().await?;
        let frame = self
            .protocol
            .permission_frame(&decision.request_id, &decision)?;
        transport.write_frame(&frame).await
    }

    async fn interrupt_turn(&self, session_id: &str, turn_id: &str) -> ProviderResult<()> {
        let session = self.session(session_id).await?;
        if self.protocol.per_turn_process() {
            if let Some(transport) = session.transport().await {
                let outcome = transport.terminate().await;
                session.set_transport(None).await;
                session.set_active_turn(None).await;
                return outcome;
            }
            session.set_active_turn(None).await;
            return Ok(());
        }
        let external_session_id = session.external_session_id().await;
        let frames = self
            .protocol
            .interrupt_frames(turn_id, external_session_id.as_deref())?;
        if let Some(transport) = session.transport().await {
            for frame in frames {
                transport.write_frame(&frame).await?;
            }
        }
        session.set_active_turn(None).await;
        Ok(())
    }

    async fn close_session(&self, session_id: &str) -> ProviderResult<()> {
        let removed = self.sessions.lock().await.remove(session_id);
        let Some(session) = removed else {
            return Err(session_not_found(session_id));
        };
        if let Some(transport) = session.transport().await {
            let outcome = transport.terminate().await;
            session.set_transport(None).await;
            return outcome;
        }
        Ok(())
    }
}

/// Declares `ProviderAdapter` for a driver struct whose engine field is `engine`.
macro_rules! impl_direct_driver {
    ($driver:ident) => {
        #[async_trait::async_trait]
        impl $crate::adapter::ProviderAdapter for $driver {
            fn provider_instance_id(&self) -> &str {
                $crate::adapter::ProviderAdapter::provider_instance_id(&self.engine)
            }

            fn driver_kind(&self) -> $crate::adapter::ProviderDriverKind {
                $crate::adapter::ProviderAdapter::driver_kind(&self.engine)
            }

            async fn probe(
                &self,
            ) -> $crate::error::ProviderResult<$crate::adapter::ProviderDescriptor> {
                $crate::adapter::ProviderAdapter::probe(&self.engine).await
            }

            async fn start_session(
                &self,
                request: $crate::adapter::SessionStartRequest,
                events: tokio::sync::mpsc::Sender<$crate::adapter::ProviderEvent>,
            ) -> $crate::error::ProviderResult<$crate::adapter::ProviderSessionHandle> {
                $crate::adapter::ProviderAdapter::start_session(&self.engine, request, events).await
            }

            async fn run_turn(
                &self,
                request: $crate::adapter::TurnRequest,
                events: tokio::sync::mpsc::Sender<$crate::adapter::ProviderEvent>,
            ) -> $crate::error::ProviderResult<()> {
                $crate::adapter::ProviderAdapter::run_turn(&self.engine, request, events).await
            }

            async fn respond_permission(
                &self,
                session_id: &str,
                decision: $crate::adapter::PermissionDecision,
            ) -> $crate::error::ProviderResult<()> {
                $crate::adapter::ProviderAdapter::respond_permission(
                    &self.engine,
                    session_id,
                    decision,
                )
                .await
            }

            async fn interrupt_turn(
                &self,
                session_id: &str,
                turn_id: &str,
            ) -> $crate::error::ProviderResult<()> {
                $crate::adapter::ProviderAdapter::interrupt_turn(&self.engine, session_id, turn_id)
                    .await
            }

            async fn close_session(&self, session_id: &str) -> $crate::error::ProviderResult<()> {
                $crate::adapter::ProviderAdapter::close_session(&self.engine, session_id).await
            }
        }
    };
}

pub(crate) use impl_direct_driver;

/// JSON-RPC id of the ACP-lite `initialize` request written by every ACP driver.
pub const ACP_INITIALIZE_REQUEST_ID: u64 = 1;
/// JSON-RPC id of the ACP-lite `session/new` request written by every ACP driver.
pub const ACP_SESSION_REQUEST_ID: u64 = 2;

/// Pure ACP-lite frame parser shared by the CLI drivers that speak ACP stdio.
#[derive(Debug)]
pub struct AcpLiteParser {
    kind: ProviderDriverKind,
    external_session_id: Option<String>,
    initialized: bool,
    session_ready: bool,
}

impl AcpLiteParser {
    /// Creates a parser awaiting the `initialize` and `session/new` handshake.
    pub fn new(kind: ProviderDriverKind) -> Self {
        Self {
            kind,
            external_session_id: None,
            initialized: false,
            session_ready: false,
        }
    }
}

impl FrameParser for AcpLiteParser {
    fn parse_frame(
        &mut self,
        frame: &Value,
        context: &FrameContext<'_>,
    ) -> ProviderResult<Vec<ProviderEvent>> {
        if let Some(event) = acp_permission_event(frame, context.turn_id) {
            return Ok(vec![event]);
        }
        if json_string(frame, "method").as_deref() == Some("session/update") {
            return acp_update_events(self.kind, frame, context.turn_id);
        }
        let Some(id) = frame.get("id").and_then(Value::as_u64) else {
            return Ok(Vec::new());
        };
        if let Some(error) = frame.get("error") {
            let message = json_string(error, "message").unwrap_or_else(|| error.to_string());
            return match id {
                ACP_INITIALIZE_REQUEST_ID | ACP_SESSION_REQUEST_ID => Err(protocol_error(
                    self.kind,
                    format!("ACP handshake rejected: {message}"),
                )),
                _ => Ok(vec![ProviderEvent::TurnFailed {
                    turn_id: context.turn_id.to_string(),
                    message,
                    recoverable: false,
                }]),
            };
        }
        match id {
            ACP_INITIALIZE_REQUEST_ID => {
                self.initialized = true;
                Ok(Vec::new())
            }
            ACP_SESSION_REQUEST_ID => {
                self.session_ready = true;
                if let Some(session_id) = json_string_at(frame, &["result", "sessionId"]) {
                    self.external_session_id = Some(session_id);
                }
                Ok(Vec::new())
            }
            _ => match acp_turn_completion(frame, context.turn_id) {
                Some(event) => Ok(vec![event]),
                None => Ok(Vec::new()),
            },
        }
    }

    fn external_session_id(&self) -> Option<String> {
        self.external_session_id.clone()
    }

    fn handshake_complete(&self) -> bool {
        self.initialized && self.session_ready
    }
}

/// Builds an ACP-lite `initialize` request frame for ACP stdio binaries.
pub fn acp_initialize_frame(id: u64, client_name: &str, client_version: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "initialize",
        "params": {
            "protocolVersion": 1,
            "clientCapabilities": {
                "fs": { "readTextFile": true, "writeTextFile": true },
                "terminal": true,
            },
            "clientInfo": { "name": client_name, "version": client_version },
        },
    })
}

/// Builds an ACP-lite `session/new` request frame with MCP bridge injections.
pub fn acp_session_new_frame(id: u64, cwd: &Path, mcp_servers: &[McpBridgeInjection]) -> Value {
    let servers = mcp_servers
        .iter()
        .map(|server| {
            let mut entry = json!({
                "name": server.server_name,
                "command": server.command,
                "args": server.args,
                "env": server.env,
            });
            if let Some(url) = &server.http_url
                && let Some(object) = entry.as_object_mut()
            {
                object.insert("url".to_string(), Value::from(url.clone()));
            }
            entry
        })
        .collect::<Vec<Value>>();
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/new",
        "params": {
            "cwd": cwd.to_string_lossy(),
            "mcpServers": servers,
        },
    })
}

/// Builds an ACP-lite `session/prompt` request frame.
pub fn acp_prompt_frame(id: u64, session_id: &str, text: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/prompt",
        "params": {
            "sessionId": session_id,
            "prompt": [{ "type": "text", "text": text }],
        },
    })
}

/// Builds an ACP-lite `session/cancel` notification frame.
pub fn acp_cancel_frame(session_id: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "session/cancel",
        "params": { "sessionId": session_id },
    })
}

/// Builds an ACP-lite `session/request_permission` response frame.
pub fn acp_permission_response_frame(request_id: &str, allow: bool, reason: Option<&str>) -> Value {
    let mut outcome = json!({ "outcome": if allow { "selected" } else { "cancelled" } });
    if allow {
        if let Some(object) = outcome.as_object_mut() {
            object.insert("optionId".to_string(), Value::from("allow_once"));
        }
    } else if let Some(reason) = reason
        && let Some(object) = outcome.as_object_mut()
    {
        object.insert("reason".to_string(), Value::from(reason.to_string()));
    }
    json!({
        "jsonrpc": "2.0",
        "id": json_id(request_id),
        "result": { "outcome": outcome },
    })
}

/// Builds the ACP-lite handshake frames for one session request.
pub fn acp_prelude_frames(request: &SessionStartRequest) -> ProviderResult<Vec<Value>> {
    Ok(vec![
        acp_initialize_frame(
            ACP_INITIALIZE_REQUEST_ID,
            "romulus",
            env!("CARGO_PKG_VERSION"),
        ),
        acp_session_new_frame(ACP_SESSION_REQUEST_ID, &request.cwd, &request.mcp_servers),
    ])
}

/// Builds the ACP-lite prompt frame, requiring the negotiated session id.
pub fn acp_prompt_frames(
    kind: ProviderDriverKind,
    request: &TurnRequest,
    external_session_id: Option<&str>,
) -> ProviderResult<Vec<Value>> {
    let Some(session_id) = external_session_id else {
        return Err(protocol_error(
            kind,
            "ACP prompt requires a negotiated session id",
        ));
    };
    Ok(vec![acp_prompt_frame(
        ACP_SESSION_REQUEST_ID + 1,
        session_id,
        &request.prompt,
    )])
}

/// Builds the ACP-lite cancel notification for the negotiated session.
pub fn acp_cancel_frames(external_session_id: Option<&str>) -> Vec<Value> {
    match external_session_id {
        Some(session_id) => vec![acp_cancel_frame(session_id)],
        None => Vec::new(),
    }
}

/// Builds the ACP-lite permission response for one request.
pub fn acp_permission_reply(request_id: &str, decision: &PermissionDecision) -> Value {
    acp_permission_response_frame(request_id, decision.allow, decision.reason.as_deref())
}

/// Maps a Romulus runtime mode into the ACP permission posture name.
pub fn acp_permission_posture(runtime_mode: RuntimeMode) -> &'static str {
    match runtime_mode {
        RuntimeMode::ApprovalRequired => "supervised",
        RuntimeMode::AutoAcceptEdits => "auto-accept-edits",
        RuntimeMode::Auto => "auto",
        RuntimeMode::FullAccess => "full-access",
    }
}

/// Maps an ACP `session/update` notification into normalized provider events.
pub fn acp_update_events(
    kind: ProviderDriverKind,
    frame: &Value,
    turn_id: &str,
) -> ProviderResult<Vec<ProviderEvent>> {
    let update = match frame.get("params").and_then(|params| params.get("update")) {
        Some(update) => update,
        None => return Ok(Vec::new()),
    };
    let session_update = json_string(update, "sessionUpdate").unwrap_or_default();
    let mut events = Vec::new();
    match session_update.as_str() {
        "agent_message_chunk" => {
            if let Some(text) = json_string_at(update, &["content", "text"]) {
                events.push(ProviderEvent::TextDelta {
                    turn_id: turn_id.to_string(),
                    text,
                });
            }
        }
        "agent_thought_chunk" => {
            if let Some(text) = json_string_at(update, &["content", "text"]) {
                events.push(ProviderEvent::ThinkingDelta {
                    turn_id: turn_id.to_string(),
                    text,
                });
            }
        }
        "tool_call" => {
            events.push(ProviderEvent::ToolCallStarted {
                turn_id: turn_id.to_string(),
                call_id: json_string(update, "toolCallId").unwrap_or_default(),
                tool_name: json_string(update, "title").unwrap_or_default(),
                arguments: update
                    .get("rawInput")
                    .cloned()
                    .unwrap_or(Value::Object(serde_json::Map::new())),
            });
        }
        "tool_call_update" => {
            events.push(ProviderEvent::ToolCallUpdated {
                turn_id: turn_id.to_string(),
                call_id: json_string(update, "toolCallId").unwrap_or_default(),
                status: json_string(update, "status").unwrap_or_else(|| "completed".to_string()),
                output: update.get("rawOutput").cloned(),
            });
        }
        "available_commands_update" => {
            let commands = update
                .get("availableCommands")
                .and_then(Value::as_array)
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(|entry| json_string(entry, "name"))
                        .collect::<Vec<String>>()
                })
                .unwrap_or_default();
            if !commands.is_empty() {
                events.push(ProviderEvent::SlashCommandsDiscovered { commands });
            }
        }
        "usage_update" => {
            if let Some(event) = acp_usage_update_event(update, turn_id) {
                events.push(event);
            }
        }
        _ => {
            tracing::debug!(
                target: "rom_providers::drivers",
                driver = kind.as_str(),
                "ignoring ACP session update {session_update}"
            );
        }
    }
    Ok(events)
}

/// Maps an ACP `usage_update` session update (`{ used, size }`) into a context-usage event.
///
/// `used` is required; an update without it carries nothing a context meter can show.
pub fn acp_usage_update_event(update: &Value, turn_id: &str) -> Option<ProviderEvent> {
    let used = json_u64(update, "used")?;
    Some(ProviderEvent::ContextUsage {
        turn_id: turn_id.to_string(),
        used,
        size: json_u64(update, "size").filter(|size| *size > 0),
        max_output: json_u64(update, "maxOutputTokens").filter(|max| *max > 0),
    })
}

/// Maps an ACP `session/request_permission` request into a permission event.
pub fn acp_permission_event(frame: &Value, turn_id: &str) -> Option<ProviderEvent> {
    if json_string(frame, "method").as_deref() != Some("session/request_permission") {
        return None;
    }
    let params = frame.get("params")?;
    let request_id = match frame.get("id") {
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    };
    Some(ProviderEvent::PermissionRequested {
        turn_id: turn_id.to_string(),
        request_id,
        action: json_string_at(params, &["toolCall", "title"])
            .or_else(|| json_string(params, "title"))
            .unwrap_or_else(|| "tool_call".to_string()),
        summary: json_string(params, "reason")
            .or_else(|| json_string_at(params, &["toolCall", "title"])),
        details: params.clone(),
    })
}

/// Interprets an ACP `session/prompt` response as the turn terminal event.
pub fn acp_turn_completion(frame: &Value, turn_id: &str) -> Option<ProviderEvent> {
    let result = frame.get("result")?;
    Some(ProviderEvent::TurnCompleted {
        turn_id: turn_id.to_string(),
        stop_reason: json_string(result, "stopReason"),
        usage: None,
    })
}

/// Builds a JSON-RPC 2.0 request frame.
pub fn rpc_request(id: u64, method: &str, params: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    })
}

/// Builds a JSON-RPC 2.0 notification frame.
pub fn rpc_notification(method: &str, params: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params,
    })
}
