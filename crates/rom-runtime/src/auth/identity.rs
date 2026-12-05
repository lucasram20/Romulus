//! The environment's stable identity.
//!
//! The ID survives restarts and endpoint changes, so a client reconnecting over LAN, Tailscale, SSH,
//! or a relay still recognizes the same environment. It is published atomically: a completed file
//! is linked into place without ever replacing one another process created first, so concurrent
//! initializers converge on one winner instead of overwriting each other. The recovery file that
//! loses the race is deliberately left behind, because a delayed initializer reads it to publish the
//! same winner; do not sweep it as temporary cleanup.
//!
//! The caller names the state directory. This module never looks at `~/.rom/userdata` on its own.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::error::{RuntimeError, RuntimeResult};

/// File name of the persisted environment id.
pub const ENVIRONMENT_ID_FILE: &str = "environment-id";

/// Suffix of the file a concurrent initializer reads to learn the winner.
pub const ENVIRONMENT_ID_RECOVERY_FILE: &str = "environment-id.recovery";

/// Prefix of the scratch file the id is written to before it is published.
const TEMPORARY_PREFIX: &str = ".environment-id-";

/// Longest id this build accepts, in bytes. UUIDs are 36.
const MAX_ENVIRONMENT_ID_LENGTH: usize = 128;

/// How an id is published.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PublishMode {
    /// Create the id, keeping whatever another process published first.
    Create,
    /// Publish to the recovery file, then replace the live id with it.
    Recover,
}

/// The environment id and where it lives.
#[derive(Debug, Clone)]
pub struct EnvironmentIdentity {
    environment_id: String,
    state_dir: PathBuf,
    path: PathBuf,
}

impl EnvironmentIdentity {
    /// Reads the id in `state_dir`, creating it when the directory holds none yet.
    ///
    /// The directory is created when missing. A file that holds whitespace only counts as missing,
    /// which is what a crash between create and write leaves behind.
    pub fn initialize(state_dir: impl Into<PathBuf>) -> RuntimeResult<Self> {
        let state_dir = state_dir.into();
        if state_dir.as_os_str().is_empty() {
            return Err(RuntimeError::InvalidInput(
                "an environment needs a state directory for its id".to_owned(),
            ));
        }
        std::fs::create_dir_all(&state_dir)?;
        let path = state_dir.join(ENVIRONMENT_ID_FILE);

        if let Some(existing) = read_environment_id(&path)? {
            return Ok(Self::new(existing, state_dir, path));
        }

        let generated = uuid::Uuid::new_v4().to_string();
        publish(&state_dir, &path, &generated, PublishMode::Create)?;

        let winner = match read_environment_id(&path)? {
            Some(winner) => winner,
            None => {
                // Another initializer published between our link and this read; take its winner by
                // publishing the same value, then read the live id again.
                publish(&state_dir, &path, &generated, PublishMode::Recover)?;
                read_environment_id(&path)?.ok_or_else(|| {
                    RuntimeError::Internal(format!(
                        "the environment id at {} is still missing after initialization",
                        path.display()
                    ))
                })?
            }
        };

        Ok(Self::new(winner, state_dir, path))
    }

    fn new(environment_id: String, state_dir: PathBuf, path: PathBuf) -> Self {
        Self {
            environment_id,
            state_dir,
            path,
        }
    }

    /// The stable environment id.
    pub fn environment_id(&self) -> &str {
        &self.environment_id
    }

    /// The state directory the id lives in.
    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    /// The file the id is stored in.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The recovery file a concurrent initializer converges on.
    pub fn recovery_path(&self) -> PathBuf {
        self.state_dir.join(ENVIRONMENT_ID_RECOVERY_FILE)
    }
}

fn read_environment_id(path: &Path) -> RuntimeResult<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if trimmed.len() > MAX_ENVIRONMENT_ID_LENGTH {
                return Err(RuntimeError::InvalidInput(format!(
                    "the environment id at {} is longer than {MAX_ENVIRONMENT_ID_LENGTH} bytes",
                    path.display()
                )));
            }
            if !trimmed
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '-')
            {
                return Err(RuntimeError::InvalidInput(format!(
                    "the environment id at {} holds characters an id cannot carry",
                    path.display()
                )));
            }
            Ok(Some(trimmed.to_owned()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(RuntimeError::Io(error)),
    }
}

/// Publishes `value` without replacing an existing id (or, in recovery mode, replacing it only with
/// the value another initializer already published).
fn publish(state_dir: &Path, path: &Path, value: &str, mode: PublishMode) -> RuntimeResult<()> {
    let temporary = state_dir.join(format!("{TEMPORARY_PREFIX}{}.tmp", uuid::Uuid::new_v4()));
    write_and_sync(&temporary, value)?;

    let destination = match mode {
        PublishMode::Create => path.to_path_buf(),
        PublishMode::Recover => state_dir.join(ENVIRONMENT_ID_RECOVERY_FILE),
    };

    let published = match std::fs::hard_link(&temporary, &destination) {
        Ok(()) => Ok(()),
        // Another initializer published first; that winner is the answer, not an error.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        // Filesystems without hard links still publish exactly once through O_EXCL.
        Err(_) => create_exclusive(&destination, value),
    };
    let _ = std::fs::remove_file(&temporary);
    published?;

    if mode == PublishMode::Recover {
        // Keep the recovery file for delayed initializers, then publish its winner live.
        std::fs::copy(destination, &temporary)?;
        std::fs::rename(temporary, path)?;
    }
    Ok(())
}

fn write_and_sync(path: &Path, value: &str) -> RuntimeResult<()> {
    let mut file = std::fs::File::create(path)?;
    file.write_all(value.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}

fn create_exclusive(path: &Path, value: &str) -> std::io::Result<()> {
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut file) => {
            file.write_all(value.as_bytes())?;
            file.write_all(b"\n")?;
            file.sync_all()
        }
        // Someone else won the same race; their id is the one that stands.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}
