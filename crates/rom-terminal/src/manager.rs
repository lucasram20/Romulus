//! Terminal session manager: registry, PTY lifecycle, and public API.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::error::TerminalError;
use crate::protocol::{TerminalDimensions, TerminalEvent, TerminalSnapshot};
use crate::pty::{SessionCore, SpawnRequest};
use crate::ring_buffer::DEFAULT_SCROLLBACK_CAPACITY;

/// Identifies one terminal: client-chosen thread id plus terminal id.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalId {
    /// Owning thread id.
    pub thread_id: String,
    /// Terminal id within the thread.
    pub terminal_id: String,
}

impl TerminalId {
    /// Creates a terminal id pair.
    #[must_use]
    pub fn new(thread_id: impl Into<String>, terminal_id: impl Into<String>) -> Self {
        Self {
            thread_id: thread_id.into(),
            terminal_id: terminal_id.into(),
        }
    }
}

impl std::fmt::Display for TerminalId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "thread {}, terminal {}",
            self.thread_id, self.terminal_id
        )
    }
}

/// Request to open a new terminal session.
#[derive(Debug, Clone)]
pub struct OpenTerminalRequest {
    /// Client-chosen thread/terminal id.
    pub id: TerminalId,
    /// Working directory for the shell (must exist and be a directory).
    pub cwd: PathBuf,
    /// Shell override; when omitted the platform default shell is used.
    pub shell: Option<String>,
    /// Arguments for the shell override; ignored when `shell` is omitted.
    pub args: Option<Vec<String>>,
    /// Initial grid size; defaults to the manager configuration.
    pub dimensions: Option<TerminalDimensions>,
    /// Environment variable overrides applied on top of the inherited environment.
    pub env: HashMap<String, String>,
    /// Command typed into the shell right after startup (a carriage return is appended).
    pub initial_command: Option<String>,
}

impl OpenTerminalRequest {
    /// Creates a request with default options for the given id and working directory.
    #[must_use]
    pub fn new(id: TerminalId, cwd: impl Into<PathBuf>) -> Self {
        Self {
            id,
            cwd: cwd.into(),
            shell: None,
            args: None,
            dimensions: None,
            env: HashMap::new(),
            initial_command: None,
        }
    }
}

/// Tuning knobs for [`TerminalManager`].
#[derive(Debug, Clone)]
pub struct TerminalManagerConfig {
    /// Scrollback bytes retained per session.
    pub scrollback_capacity: usize,
    /// Default column count for sessions opened without explicit dimensions.
    pub default_cols: u16,
    /// Default row count for sessions opened without explicit dimensions.
    pub default_rows: u16,
    /// How long a close waits for a voluntary shell exit before terminating
    /// the exact spawned child.
    pub close_grace: Duration,
    /// Broadcast channel capacity per session; slow subscribers lag instead of
    /// blocking the PTY reader.
    pub broadcast_capacity: usize,
}

impl Default for TerminalManagerConfig {
    fn default() -> Self {
        Self {
            scrollback_capacity: DEFAULT_SCROLLBACK_CAPACITY,
            default_cols: 120,
            default_rows: 30,
            close_grace: Duration::from_secs(1),
            broadcast_capacity: 256,
        }
    }
}

/// Registry of live PTY sessions.
///
/// Dropping the manager closes every session: each PTY master is detached and
/// the exact spawned child handle is terminated, so no orphan shells survive.
pub struct TerminalManager {
    config: TerminalManagerConfig,
    sessions: Mutex<HashMap<TerminalId, std::sync::Arc<SessionCore>>>,
}

impl std::fmt::Debug for TerminalManager {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TerminalManager")
            .field("sessions", &self.sessions.lock().len())
            .finish()
    }
}

impl Drop for TerminalManager {
    fn drop(&mut self) {
        self.close_all();
    }
}

impl Default for TerminalManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalManager {
    /// Creates a manager with the default configuration.
    #[must_use]
    pub fn new() -> Self {
        Self::with_config(TerminalManagerConfig::default())
    }

    /// Creates a manager with an explicit configuration.
    #[must_use]
    pub fn with_config(config: TerminalManagerConfig) -> Self {
        Self {
            config,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Ids of all registered sessions (including exited ones not yet closed).
    #[must_use]
    pub fn ids(&self) -> Vec<TerminalId> {
        self.sessions.lock().keys().cloned().collect()
    }

    /// Opens a new terminal session and returns its initial snapshot.
    ///
    /// # Errors
    /// Fails on invalid ids or dimensions, an inaccessible working directory,
    /// an already-open terminal id, or PTY spawn failures.
    pub fn open(&self, request: OpenTerminalRequest) -> Result<TerminalSnapshot, TerminalError> {
        let id = request.id;
        validate_id(&id)?;
        let dimensions = match request.dimensions {
            Some(dimensions) => dimensions.validated()?,
            None => TerminalDimensions {
                cols: self.config.default_cols,
                rows: self.config.default_rows,
            },
        };
        validate_cwd(&request.cwd)?;

        {
            let sessions = self.sessions.lock();
            if sessions.contains_key(&id) {
                return Err(TerminalError::AlreadyOpen {
                    thread_id: id.thread_id.clone(),
                    terminal_id: id.terminal_id.clone(),
                });
            }
        }

        let (program, args) = resolve_shell(request.shell.as_deref(), request.args.as_deref());
        let core = crate::pty::spawn_session(
            id.clone(),
            SpawnRequest {
                cwd: request.cwd.clone(),
                program,
                args,
                dimensions,
                env: request.env,
                capacity: self.config.scrollback_capacity,
                close_grace: self.config.close_grace,
                broadcast_capacity: self.config.broadcast_capacity,
            },
        )?;
        // The pre-check above is not atomic with the spawn, so re-check under
        // the registry lock: a concurrent open of the same id would otherwise
        // leak a second shell that no map entry owns.
        let duplicate = {
            let mut sessions = self.sessions.lock();
            if sessions.contains_key(&id) {
                true
            } else {
                sessions.insert(id.clone(), std::sync::Arc::clone(&core));
                false
            }
        };
        if duplicate {
            core.close();
            return Err(TerminalError::AlreadyOpen {
                thread_id: id.thread_id.clone(),
                terminal_id: id.terminal_id.clone(),
            });
        }

        let snapshot = core.snapshot();
        core.broadcast(TerminalEvent::Started {
            snapshot: snapshot.clone(),
        });

        if let Some(initial_command) = request
            .initial_command
            .as_deref()
            .map(str::trim)
            .filter(|command| !command.is_empty())
        {
            let mut keystrokes = String::from(initial_command);
            keystrokes.push('\r');
            if let Err(error) = core.write(keystrokes.as_bytes()) {
                tracing::warn!(terminal = %id, "failed to send initial command: {error}");
            }
        }
        Ok(snapshot)
    }

    /// Writes raw bytes (keystrokes) to the terminal's stdin.
    ///
    /// # Errors
    /// Fails when the terminal is unknown or not running.
    pub fn write(&self, id: &TerminalId, data: &[u8]) -> Result<(), TerminalError> {
        self.core(id)?.write(data)
    }

    /// Resizes the terminal grid.
    ///
    /// # Errors
    /// Fails on unknown terminals, invalid dimensions, or a PTY resize failure.
    pub fn resize(
        &self,
        id: &TerminalId,
        dimensions: TerminalDimensions,
    ) -> Result<(), TerminalError> {
        let dimensions = dimensions.validated()?;
        let core = self.core(id)?;
        core.resize_master(portable_pty::PtySize {
            rows: dimensions.rows,
            cols: dimensions.cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|message| TerminalError::Resize {
            terminal_id: id.terminal_id.clone(),
            cols: dimensions.cols,
            rows: dimensions.rows,
            message,
        })?;
        core.set_dimensions(dimensions.cols, dimensions.rows);
        core.broadcast(TerminalEvent::Resized {
            cols: dimensions.cols,
            rows: dimensions.rows,
        });
        Ok(())
    }

    /// Clears the terminal scrollback.
    ///
    /// # Errors
    /// Fails when the terminal is unknown.
    pub fn clear(&self, id: &TerminalId) -> Result<(), TerminalError> {
        let core = self.core(id)?;
        core.clear();
        Ok(())
    }

    /// Returns a point-in-time snapshot (status, dimensions, scrollback, offsets).
    ///
    /// # Errors
    /// Fails when the terminal is unknown.
    pub fn snapshot(&self, id: &TerminalId) -> Result<TerminalSnapshot, TerminalError> {
        Ok(self.core(id)?.snapshot())
    }

    /// Subscribes to a terminal: the current snapshot plus all live events.
    ///
    /// # Errors
    /// Fails when the terminal is unknown.
    pub fn subscribe(
        &self,
        id: &TerminalId,
    ) -> Result<(TerminalSnapshot, broadcast::Receiver<TerminalEvent>), TerminalError> {
        let core = self.core(id)?;
        Ok((core.snapshot(), core.subscribe()))
    }

    /// Closes one terminal, terminating its exact spawned child. Closing an
    /// already-closed or unknown terminal is a no-op.
    pub fn close(&self, id: &TerminalId) {
        if let Some(core) = self.sessions.lock().remove(id) {
            core.close();
        }
    }

    /// Closes every terminal held by this manager.
    pub fn close_all(&self) {
        let drained: Vec<std::sync::Arc<SessionCore>> = {
            let mut sessions = self.sessions.lock();
            sessions.drain().map(|(_, core)| core).collect()
        };
        for core in drained {
            core.close();
        }
    }

    fn core(&self, id: &TerminalId) -> Result<std::sync::Arc<SessionCore>, TerminalError> {
        self.sessions
            .lock()
            .get(id)
            .cloned()
            .ok_or_else(|| TerminalError::Unknown {
                thread_id: id.thread_id.clone(),
                terminal_id: id.terminal_id.clone(),
            })
    }
}

fn validate_id(id: &TerminalId) -> Result<(), TerminalError> {
    for part in [&id.thread_id, &id.terminal_id] {
        if part.trim().is_empty() || part.len() > 128 {
            return Err(TerminalError::InvalidId {
                thread_id: id.thread_id.clone(),
                terminal_id: id.terminal_id.clone(),
            });
        }
    }
    Ok(())
}

fn validate_cwd(cwd: &Path) -> Result<(), TerminalError> {
    let metadata = std::fs::metadata(cwd).map_err(|error| TerminalError::Io {
        terminal_id: cwd.to_string_lossy().into_owned(),
        source: error,
    })?;
    if metadata.is_dir() {
        Ok(())
    } else {
        Err(TerminalError::CwdInvalid {
            cwd: cwd.to_string_lossy().into_owned(),
        })
    }
}

/// Resolves the shell program and its arguments: the explicit override when
/// given, otherwise the platform default.
fn resolve_shell(shell: Option<&str>, args: Option<&[String]>) -> (String, Vec<String>) {
    if let Some(shell) = shell.map(str::trim).filter(|shell| !shell.is_empty()) {
        return (
            shell.to_owned(),
            args.map_or_else(Vec::new, <[String]>::to_vec),
        );
    }
    default_shell()
}

/// Platform default shell: PowerShell when available on Windows, `$SHELL` or a
/// fallback chain on Unix.
fn default_shell() -> (String, Vec<String>) {
    #[cfg(windows)]
    {
        for candidate in ["pwsh.exe", "powershell.exe"] {
            if find_on_path(candidate).is_some() {
                return (candidate.to_owned(), vec!["-NoLogo".to_owned()]);
            }
        }
        let comspec = std::env::var_os("ComSpec")
            .filter(|comspec| !comspec.is_empty())
            .map_or_else(|| PathBuf::from("cmd.exe"), PathBuf::from);
        (comspec.to_string_lossy().into_owned(), Vec::new())
    }
    #[cfg(not(windows))]
    {
        if let Some(shell) = std::env::var_os("SHELL").filter(|shell| !shell.is_empty()) {
            return (shell.to_string_lossy().into_owned(), Vec::new());
        }
        for candidate in ["/bin/bash", "/bin/sh"] {
            if is_executable_file(Path::new(candidate)) {
                return (candidate.to_owned(), Vec::new());
            }
        }
        ("sh".to_owned(), Vec::new())
    }
}

#[cfg(windows)]
fn find_on_path(program: &str) -> Option<PathBuf> {
    let search_path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&search_path) {
        let candidate = directory.join(program);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

#[cfg(windows)]
fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    std::fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}
