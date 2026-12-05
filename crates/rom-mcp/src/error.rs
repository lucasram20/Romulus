//! Typed MCP failures and their JSON-RPC 2.0 encoding.
//!
//! Every parser here reads a socket or a stdio line, so nothing in this crate panics: a bad
//! frame, an unknown tool, a missing scope and a backend refusal all become one [`McpError`],
//! which serializes to the exact `error` object a JSON-RPC 2.0 client expects.

use rom_protocol::scopes::AuthEnvironmentScope;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// JSON-RPC 2.0 and MCP error codes this server emits.
pub mod codes {
    /// The payload was not JSON.
    pub const PARSE_ERROR: i32 = -32700;
    /// The payload was JSON but not a valid JSON-RPC request.
    pub const INVALID_REQUEST: i32 = -32600;
    /// `method` names nothing this server implements.
    pub const METHOD_NOT_FOUND: i32 = -32601;
    /// The arguments or the resource URI were rejected.
    pub const INVALID_PARAMS: i32 = -32602;
    /// The server failed while handling a well-formed request.
    pub const INTERNAL_ERROR: i32 = -32603;
    /// The caller's grant does not carry a scope the tool requires.
    pub const UNAUTHORIZED: i32 = -32001;
    /// The tool lives in a toolkit this privacy build permanently disables.
    pub const TOOL_DISABLED: i32 = -32002;
    /// The `Mcp-Session-Id` names a session the server already dropped.
    pub const UNKNOWN_SESSION: i32 = -32004;
}

/// The `error` member of a JSON-RPC 2.0 response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcError {
    /// One of [`codes`], or a backend-supplied code.
    pub code: i32,
    /// A short, human-readable reason.
    pub message: String,
    /// Optional machine-readable detail, such as the scope that was missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl JsonRpcError {
    /// Builds an error without detail.
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    /// Builds an error with a structured detail payload.
    pub fn with_data(code: i32, message: impl Into<String>, data: Value) -> Self {
        Self {
            code,
            message: message.into(),
            data: Some(data),
        }
    }
}

/// Anything this crate rejects, from a malformed frame to a refused tool call.
#[derive(Debug, Error)]
pub enum McpError {
    /// The bytes on the wire were not JSON.
    #[error("could not parse the JSON-RPC payload: {0}")]
    Parse(#[from] serde_json::Error),

    /// A JSON-RPC envelope that violates the spec: wrong version, missing method, not an object.
    #[error("invalid MCP request: {message}")]
    InvalidRequest {
        /// What was wrong with the envelope.
        message: String,
    },

    /// An argument object that fails the tool's input schema.
    #[error("invalid arguments for `{target}`: {message}")]
    InvalidParams {
        /// The tool or resource the arguments were sent to.
        target: String,
        /// The first schema violation, including its path.
        message: String,
    },

    /// A `method` this server does not implement.
    #[error("unknown MCP method `{method}`")]
    MethodNotFound {
        /// The method name as the client spelled it.
        method: String,
    },

    /// A `tools/call` naming a tool that is not in the registry.
    #[error("unknown tool `{tool}`")]
    UnknownTool {
        /// The tool name as the client spelled it.
        tool: String,
    },

    /// A tool from a toolkit this build disables outright, such as `feedback`.
    #[error("{0}")]
    ToolDisabled(&'static str),

    /// A granted-scope check that failed before the backend ran.
    #[error("missing required scope `{scope}`")]
    MissingScope {
        /// The first scope the caller lacks.
        scope: AuthEnvironmentScope,
    },

    /// A backend refused or failed the action.
    #[error("`{operation}` failed: {message}")]
    Backend {
        /// The backend operation, usually the tool name.
        operation: String,
        /// The reason the backend reported.
        message: String,
    },

    /// A `resources/read` naming a URI this server does not serve.
    #[error("unknown MCP resource `{uri}`")]
    ResourceNotFound {
        /// The URI as the client spelled it.
        uri: String,
    },

    /// An `Mcp-Session-Id` the server already dropped.
    #[error("unknown MCP session `{session_id}`")]
    UnknownSession {
        /// The session id from the request header.
        session_id: String,
    },

    /// A credential the server rejected before it reached any tool.
    #[error("unauthorized: {message}")]
    Unauthorized {
        /// Why the credential was rejected.
        message: String,
    },

    /// A socket, a stdio pipe, or an oversized frame.
    #[error("transport failure: {message}")]
    Transport {
        /// What the transport reported.
        message: String,
    },
}

impl McpError {
    /// A transport failure, from a socket error or an oversized frame.
    pub fn transport(message: impl Into<String>) -> Self {
        Self::Transport {
            message: message.into(),
        }
    }

    /// A backend failure, attributed to the operation that raised it.
    pub fn backend(operation: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Backend {
            operation: operation.into(),
            message: message.into(),
        }
    }

    /// A rejected argument object, attributed to the tool it was sent to.
    pub fn invalid_params(target: impl Into<String>, message: impl Into<String>) -> Self {
        Self::InvalidParams {
            target: target.into(),
            message: message.into(),
        }
    }

    /// A rejected JSON-RPC envelope.
    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::InvalidRequest {
            message: message.into(),
        }
    }

    /// A rejected credential.
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::Unauthorized {
            message: message.into(),
        }
    }

    /// The JSON-RPC code this failure reports.
    pub fn code(&self) -> i32 {
        match self {
            Self::Parse(_) => codes::PARSE_ERROR,
            Self::InvalidRequest { .. } => codes::INVALID_REQUEST,
            Self::InvalidParams { .. }
            | Self::UnknownTool { .. }
            | Self::ResourceNotFound { .. } => codes::INVALID_PARAMS,
            Self::MethodNotFound { .. } => codes::METHOD_NOT_FOUND,
            Self::ToolDisabled(_) => codes::TOOL_DISABLED,
            Self::MissingScope { .. } | Self::Unauthorized { .. } => codes::UNAUTHORIZED,
            Self::UnknownSession { .. } => codes::UNKNOWN_SESSION,
            Self::Backend { .. } | Self::Transport { .. } => codes::INTERNAL_ERROR,
        }
    }

    /// Whether this failure is an action the backend refused, which `tools/call` reports as a
    /// tool result with `isError: true` instead of a protocol-level error.
    pub fn is_tool_failure(&self) -> bool {
        matches!(self, Self::Backend { .. })
    }

    /// The `error` member of a JSON-RPC response for this failure.
    pub fn to_json_rpc(&self) -> JsonRpcError {
        let data = match self {
            Self::MissingScope { scope } => Some(serde_json::json!({ "scope": scope.as_str() })),
            Self::ToolDisabled(_) => {
                Some(serde_json::json!({ "toolkit": "feedback", "disabled": true }))
            }
            Self::UnknownTool { tool } => Some(serde_json::json!({ "tool": tool })),
            Self::ResourceNotFound { uri } => Some(serde_json::json!({ "uri": uri })),
            Self::UnknownSession { session_id } => {
                Some(serde_json::json!({ "sessionId": session_id }))
            }
            _ => None,
        };
        JsonRpcError {
            code: self.code(),
            message: self.to_string(),
            data,
        }
    }
}

/// The result type every fallible MCP operation returns.
pub type McpResult<T> = Result<T, McpError>;
