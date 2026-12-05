//! Shared error type and `EnvironmentHttpApi` HTTP error response mapping for `rom-server`.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use rom_protocol::http::{
    ENVIRONMENT_AUTH_INVALID_TAG, ENVIRONMENT_INTERNAL_TAG, ENVIRONMENT_OPERATION_FORBIDDEN_TAG,
    ENVIRONMENT_REQUEST_INVALID_TAG, ENVIRONMENT_SCOPE_REQUIRED_TAG, EnvironmentHttpErrorCode,
};
use serde_json::json;
use thiserror::Error;

/// Unified result alias for `rom-server`.
pub type ServerResult<T> = Result<T, ServerError>;

/// Errors surfaced across HTTP routes, WebSocket RPC handlers, and server startup.
#[derive(Debug, Error)]
pub enum ServerError {
    /// Underlying SQLite storage failure.
    #[error("storage error: {0}")]
    Storage(#[from] rom_storage::StorageError),

    /// Protocol framing or wire schema failure.
    #[error("protocol error: {0}")]
    Protocol(#[from] rom_protocol::ProtocolError),

    /// Orchestration failure.
    #[error("orchestrator error: {0}")]
    Orchestrator(#[from] rom_orchestrator::OrchestratorError),

    /// Provider adapter failure.
    #[error("provider error: {0}")]
    Provider(#[from] rom_providers::ProviderError),

    /// Runtime subsystem failure.
    #[error("runtime error: {0}")]
    Runtime(#[from] rom_runtime::RuntimeError),

    /// Terminal subsystem failure.
    #[error("terminal error: {0}")]
    Terminal(#[from] rom_terminal::TerminalError),

    /// Version control failure.
    #[error("vcs error: {0}")]
    Vcs(#[from] rom_vcs::VcsError),

    /// MCP protocol or dispatch failure.
    #[error("mcp error: {0}")]
    Mcp(#[from] rom_mcp::McpError),

    /// Authentication missing, expired, revoked, or invalid.
    #[error("unauthorized: {0}")]
    Unauthorized(String),

    /// Authenticated caller lacks a required scope.
    #[error("insufficient scope `{scope}`: {detail}")]
    InsufficientScope { scope: String, detail: String },

    /// Operation is refused outright by policy or audience.
    #[error("forbidden: {0}")]
    Forbidden(String),

    /// Malformed request or invalid parameters.
    #[error("invalid request: {0}")]
    InvalidRequest(String),

    /// Requested resource does not exist.
    #[error("not found: {0}")]
    NotFound(String),

    /// Filesystem or network bind I/O error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// JSON serialization/deserialization error.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    /// Internal server error.
    #[error("internal server error: {0}")]
    Internal(String),
}

impl ServerError {
    /// Maps this error to its HTTP status code, `_tag`, and `EnvironmentHttpErrorCode`.
    #[must_use]
    pub fn http_classification(&self) -> (StatusCode, &'static str, EnvironmentHttpErrorCode) {
        match self {
            Self::InvalidRequest(_) | Self::Protocol(_) | Self::Json(_) => (
                StatusCode::BAD_REQUEST,
                ENVIRONMENT_REQUEST_INVALID_TAG,
                EnvironmentHttpErrorCode::InvalidRequest,
            ),
            Self::Unauthorized(_) => (
                StatusCode::UNAUTHORIZED,
                ENVIRONMENT_AUTH_INVALID_TAG,
                EnvironmentHttpErrorCode::AuthInvalid,
            ),
            Self::InsufficientScope { .. } => (
                StatusCode::FORBIDDEN,
                ENVIRONMENT_SCOPE_REQUIRED_TAG,
                EnvironmentHttpErrorCode::InsufficientScope,
            ),
            Self::Forbidden(_) => (
                StatusCode::FORBIDDEN,
                ENVIRONMENT_OPERATION_FORBIDDEN_TAG,
                EnvironmentHttpErrorCode::OperationForbidden,
            ),
            Self::NotFound(_) => (
                StatusCode::NOT_FOUND,
                ENVIRONMENT_REQUEST_INVALID_TAG,
                EnvironmentHttpErrorCode::InvalidRequest,
            ),
            Self::Runtime(runtime_err) => match runtime_err {
                rom_runtime::RuntimeError::Unauthorized(_) => (
                    StatusCode::UNAUTHORIZED,
                    ENVIRONMENT_AUTH_INVALID_TAG,
                    EnvironmentHttpErrorCode::AuthInvalid,
                ),
                rom_runtime::RuntimeError::Forbidden(_) => (
                    StatusCode::FORBIDDEN,
                    ENVIRONMENT_OPERATION_FORBIDDEN_TAG,
                    EnvironmentHttpErrorCode::OperationForbidden,
                ),
                rom_runtime::RuntimeError::InvalidInput(_)
                | rom_runtime::RuntimeError::Conflict(_) => (
                    StatusCode::BAD_REQUEST,
                    ENVIRONMENT_REQUEST_INVALID_TAG,
                    EnvironmentHttpErrorCode::InvalidRequest,
                ),
                rom_runtime::RuntimeError::NotFound(_) => (
                    StatusCode::NOT_FOUND,
                    ENVIRONMENT_REQUEST_INVALID_TAG,
                    EnvironmentHttpErrorCode::InvalidRequest,
                ),
                _ => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    ENVIRONMENT_INTERNAL_TAG,
                    EnvironmentHttpErrorCode::InternalError,
                ),
            },
            _ => (
                StatusCode::INTERNAL_SERVER_ERROR,
                ENVIRONMENT_INTERNAL_TAG,
                EnvironmentHttpErrorCode::InternalError,
            ),
        }
    }
}

impl IntoResponse for ServerError {
    fn into_response(self) -> Response {
        let (status, tag, code) = self.http_classification();
        let message = self.to_string();
        let mut body = json!({
            "_tag": tag,
            "code": code.as_str(),
            "message": message,
        });
        if let Self::InsufficientScope { ref scope, .. } = self
            && let Some(object) = body.as_object_mut()
        {
            object.insert("requiredScope".to_owned(), json!(scope));
        }
        (status, Json(body)).into_response()
    }
}
