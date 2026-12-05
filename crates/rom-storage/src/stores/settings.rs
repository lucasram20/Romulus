//! Atomic JSON file settings and runtime metadata.
//!
//! Romulus keeps user settings and workspace state in JSON files, not in SQLite, so a corrupt
//! settings file never takes the database down with it. Three rules make those files safe:
//!
//! 1. Writes go to a uniquely named sibling and are `fsync`ed before the rename, so a crash leaves
//!    either the old file or the new one, never a truncated one.
//! 2. A missing file is `None`, not an error.
//! 3. A present but malformed file is [`StorageError::InvalidSettings`] naming the path, so the
//!    caller can move it aside instead of silently resetting the user's preferences.

use std::io::Write as _;
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::{StorageError, StorageResult};

/// File name of the metadata written next to the database.
pub const RUNTIME_METADATA_FILE: &str = "runtime-metadata.json";

/// What the runtime records about the database it last opened.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RuntimeMetadata {
    /// Migration head this build wrote.
    pub schema_head: i64,
    /// App version that wrote it.
    pub app_version: String,
    /// ISO-8601 write time.
    pub updated_at: String,
}

/// Reads a JSON settings file, returning `None` when it does not exist or holds only whitespace.
///
/// A malformed file is an error rather than a silent reset: overwriting it would destroy settings
/// the user can still recover by hand.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> StorageResult<Option<T>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(StorageError::Io {
                operation: "read settings file",
                source,
            });
        }
    };
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|source| StorageError::InvalidSettings {
            path: path.display().to_string(),
            source,
        })
}

/// Reads a JSON settings file, falling back to `T::default()` when it does not exist.
pub fn read_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> StorageResult<T> {
    Ok(read_json(path)?.unwrap_or_default())
}

/// Writes `value` as pretty-printed JSON, replacing `path` atomically.
///
/// The temporary file lives in the same directory as `path`, so the rename is a same-filesystem
/// operation that either fully succeeds or leaves the previous contents untouched.
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> StorageResult<()> {
    let directory = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(directory).map_err(|source| StorageError::Io {
        operation: "create settings directory",
        source,
    })?;

    let mut json = serde_json::to_vec_pretty(value).map_err(|source| StorageError::Json {
        operation: "encode settings",
        source,
    })?;
    json.push(b'\n');

    let temporary = temporary_path(path);
    let result = write_and_fsync(&temporary, &json)
        .and_then(|()| rename_checked(&temporary, path))
        .and_then(|()| fsync_directory(directory));
    if result.is_err() {
        // Best effort: a leftover temp file is harmless, a half-written settings file is not.
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// Reads the runtime metadata file next to a database.
pub fn read_runtime_metadata(directory: &Path) -> StorageResult<Option<RuntimeMetadata>> {
    read_json(&directory.join(RUNTIME_METADATA_FILE))
}

/// Writes the runtime metadata file next to a database.
pub fn write_runtime_metadata(directory: &Path, metadata: &RuntimeMetadata) -> StorageResult<()> {
    write_json_atomic(&directory.join(RUNTIME_METADATA_FILE), metadata)
}

fn write_and_fsync(path: &Path, bytes: &[u8]) -> StorageResult<()> {
    let mut file = std::fs::File::create(path).map_err(|source| StorageError::Io {
        operation: "create settings file",
        source,
    })?;
    file.write_all(bytes).map_err(|source| StorageError::Io {
        operation: "write settings file",
        source,
    })?;
    file.sync_all().map_err(|source| StorageError::Io {
        operation: "sync settings file",
        source,
    })
}

fn rename_checked(from: &Path, to: &Path) -> StorageResult<()> {
    std::fs::rename(from, to).map_err(|source| StorageError::Io {
        operation: "replace settings file",
        source,
    })
}

fn fsync_directory(directory: &Path) -> StorageResult<()> {
    // Directory fsync is what makes the rename durable, and it only exists on Unix. Windows
    // renames are durable once MoveFileEx returns.
    #[cfg(unix)]
    {
        let directory_file = std::fs::File::open(directory).map_err(|source| StorageError::Io {
            operation: "open settings directory",
            source,
        })?;
        directory_file
            .sync_all()
            .map_err(|source| StorageError::Io {
                operation: "sync settings directory",
                source,
            })?;
    }
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

/// A unique sibling of `path`, so two concurrent writers never share a temp file.
fn temporary_path(path: &Path) -> std::path::PathBuf {
    let file_name = path.file_name().map_or_else(
        || std::borrow::Cow::Borrowed("settings.json"),
        |name| name.to_string_lossy(),
    );
    path.with_file_name(format!("{file_name}.{}.tmp", uuid::Uuid::new_v4()))
}
