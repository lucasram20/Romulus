use thiserror::Error;

/// Typed error surface shared by all `rom-providers` adapters, ACP sessions, and registries.
#[derive(Debug, Error)]
pub enum ProviderError {
    #[error("provider not found: {0}")]
    NotFound(String),

    #[error("provider {provider} is unavailable: {reason}")]
    Unavailable { provider: String, reason: String },

    #[error("provider session not found: {0}")]
    SessionNotFound(String),

    #[error("invalid provider request: {0}")]
    InvalidRequest(String),

    #[error("provider protocol error ({provider}): {message}")]
    Protocol { provider: String, message: String },

    #[error("provider authentication required ({provider}): {message}")]
    AuthRequired { provider: String, message: String },

    #[error("provider permission denied ({provider}): {message}")]
    PermissionDenied { provider: String, message: String },

    #[error("provider process error ({provider}): {message}")]
    Process { provider: String, message: String },

    #[error("provider manifest error: {0}")]
    Manifest(String),

    #[error("checksum verification failed for {artifact}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        artifact: String,
        expected: String,
        actual: String,
    },

    #[error("provider I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("provider JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("provider HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("operation timed out: {0}")]
    Timeout(String),

    #[error("operation cancelled")]
    Cancelled,
}

pub type ProviderResult<T> = Result<T, ProviderError>;
