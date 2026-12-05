//! Shared typed error surface for the `rom-desktop` Tauri v2 shell.

use serde::{Serialize, Serializer};
use thiserror::Error;

/// Unified result alias for Tauri commands and desktop subsystems.
pub type DesktopResult<T> = Result<T, DesktopError>;

/// Errors surfaced by `rom-desktop` subsystems and IPC commands.
#[derive(Debug, Error)]
pub enum DesktopError {
    /// Embedded `rom-server` failure.
    #[error("server error: {0}")]
    Server(#[from] rom_server::ServerError),

    /// Runtime subsystem failure.
    #[error("runtime error: {0}")]
    Runtime(#[from] rom_runtime::RuntimeError),

    /// Storage failure.
    #[error("storage error: {0}")]
    Storage(#[from] rom_storage::StorageError),

    /// Version control failure.
    #[error("vcs error: {0}")]
    Vcs(#[from] rom_vcs::VcsError),

    /// Tauri runtime error.
    #[error("tauri error: {0}")]
    Tauri(#[from] tauri::Error),

    /// Filesystem / process I/O error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// JSON serialization error.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    /// Invalid user/IPC input.
    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// Missing resource or tab/session id.
    #[error("not found: {0}")]
    NotFound(String),

    /// Platform capability or optional helper unavailable.
    #[error("unavailable: {0}")]
    Unavailable(String),

    /// Policy or permission denial.
    #[error("forbidden: {0}")]
    Forbidden(String),

    /// Generic internal failure.
    #[error("internal desktop error: {0}")]
    Internal(String),
}

impl Serialize for DesktopError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}
