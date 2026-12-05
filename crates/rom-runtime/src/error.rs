//! Shared error types for `rom-runtime` services.

use thiserror::Error;

/// Unified result alias for runtime services.
pub type RuntimeResult<T> = Result<T, RuntimeError>;

/// Errors surfaced across `rom-runtime` subsystems.
#[derive(Debug, Error)]
pub enum RuntimeError {
    /// Underlying SQLite storage failure.
    #[error("storage error: {0}")]
    Storage(#[from] rom_storage::StorageError),

    /// Protocol framing or scope failure.
    #[error("protocol error: {0}")]
    Protocol(#[from] rom_protocol::ProtocolError),

    /// Orchestration failure.
    #[error("orchestrator error: {0}")]
    Orchestrator(#[from] rom_orchestrator::OrchestratorError),

    /// Version control failure.
    #[error("vcs error: {0}")]
    Vcs(#[from] rom_vcs::VcsError),

    /// Authentication rejected (invalid, expired, revoked, or DPoP mismatch).
    #[error("unauthorized: {0}")]
    Unauthorized(String),

    /// Authenticated caller lacks a required scope or mode ceiling.
    #[error("forbidden: {0}")]
    Forbidden(String),

    /// Requested resource does not exist.
    #[error("not found: {0}")]
    NotFound(String),

    /// Malformed input or invariant violation.
    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// Resource conflict or duplicate replay.
    #[error("conflict: {0}")]
    Conflict(String),

    /// Cryptographic, signing, or keyring backend error.
    #[error("crypto/keyring error: {0}")]
    Crypto(String),

    /// Filesystem or process I/O error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// JSON serialization/deserialization error.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    /// Outbound HTTP or peer communication error.
    #[error("http error: {0}")]
    Http(String),

    /// External tool or platform capability unavailable.
    #[error("unavailable: {0}")]
    Unavailable(String),

    /// Catch-all internal runtime failure.
    #[error("internal runtime error: {0}")]
    Internal(String),
}
