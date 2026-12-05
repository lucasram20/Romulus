//! MCP JSON-RPC 2.0 protocol core: envelopes, MCP payloads, and the caller scope guard.
//!
//! The wire shapes follow the MCP `2025-06-18` revision, so payload members are camelCase
//! (`protocolVersion`, `inputSchema`, `isError`) while Rust stays snake_case. A tool advertises
//! the [`AuthEnvironmentScope`] set it needs, and [`McpCallerContext::require_scopes`] refuses
//! the call before any backend work happens.

use std::collections::BTreeSet;

use rom_protocol::scopes::AuthEnvironmentScope;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{JsonRpcError, McpError, McpResult};

/// The newest MCP revision this server speaks.
pub const MCP_PROTOCOL_VERSION: &str = "2025-06-18";

/// Revisions accepted in `initialize`, newest first.
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] =
    [MCP_PROTOCOL_VERSION, "2025-03-26", "2024-11-05"];

/// The `serverInfo.name` this server reports.
pub const SERVER_NAME: &str = "romulus-mcp";

/// The JSON-RPC envelope version, spelled exactly as the spec requires.
pub const JSONRPC_VERSION: &str = "2.0";

/// A JSON-RPC 2.0 request or notification.
#[derive(Debug, Clone, Deserialize)]
pub struct JsonRpcRequest {
    /// Always [`JSONRPC_VERSION`]; a different value is an invalid request.
    pub jsonrpc: String,
    /// The request id, absent on a notification. JSON-RPC null is treated as a notification.
    #[serde(default)]
    pub id: Option<Value>,
    /// The method name, such as `tools/call`.
    #[serde(default)]
    pub method: String,
    /// Method arguments, if the method takes any.
    #[serde(default)]
    pub params: Option<Value>,
}

impl JsonRpcRequest {
    /// Validates a decoded JSON value into a request.
    pub fn from_value(value: Value) -> McpResult<Self> {
        let request: Self = serde_json::from_value(value)
            .map_err(|error| McpError::invalid_request(error.to_string()))?;
        if request.jsonrpc != JSONRPC_VERSION {
            return Err(McpError::invalid_request(format!(
                "expected JSON-RPC version `{JSONRPC_VERSION}`, received `{}`",
                request.jsonrpc
            )));
        }
        if request.method.trim().is_empty() {
            return Err(McpError::invalid_request(
                "`method` must be a non-empty string",
            ));
        }
        Ok(request)
    }

    /// Whether the sender expects no response.
    pub fn is_notification(&self) -> bool {
        self.id.is_none()
    }
}

/// A JSON-RPC 2.0 response: exactly one of `result` or `error` is present.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    /// Always [`JSONRPC_VERSION`].
    pub jsonrpc: String,
    /// The id of the request this answers.
    pub id: Value,
    /// The successful result, when the call succeeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// The failure, when the call did not succeed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

impl JsonRpcResponse {
    /// A successful response.
    pub fn success(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id,
            result: Some(result),
            error: None,
        }
    }

    /// A failed response.
    pub fn error(id: Value, error: &McpError) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_owned(),
            id,
            result: None,
            error: Some(error.to_json_rpc()),
        }
    }

    /// Encodes the response, falling back to a minimal internal error if encoding fails.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| {
            serde_json::json!({
                "jsonrpc": JSONRPC_VERSION,
                "id": Value::Null,
                "error": { "code": crate::error::codes::INTERNAL_ERROR, "message": "the server could not encode its JSON-RPC response" },
            })
        })
    }
}

/// A client or server name/version pair, as MCP spells it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpImplementation {
    /// The program name.
    pub name: String,
    /// The program version.
    pub version: String,
}

/// The `initialize` parameters a client sends.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpInitializeParams {
    /// The revision the client wants; the server answers with one it supports.
    #[serde(default = "default_protocol_version")]
    pub protocol_version: String,
    /// The client capabilities this server ignores.
    #[serde(default)]
    pub capabilities: Value,
    /// The client's name and version.
    #[serde(default)]
    pub client_info: Option<McpImplementation>,
}

/// The version a client gets when it omits `protocolVersion`.
fn default_protocol_version() -> String {
    MCP_PROTOCOL_VERSION.to_owned()
}

/// What the server offers under `capabilities.tools`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolsCapability {
    /// This server never changes its tool list mid-session.
    #[serde(default)]
    pub list_changed: bool,
}

/// What the server offers under `capabilities.resources`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpResourcesCapability {
    /// Resource subscriptions are not offered.
    #[serde(default)]
    pub subscribe: bool,
    /// This server never changes its resource list mid-session.
    #[serde(default)]
    pub list_changed: bool,
}

/// The `capabilities` member of an `initialize` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerCapabilities {
    /// Tool support, always present.
    pub tools: McpToolsCapability,
    /// Resource support, always present.
    pub resources: McpResourcesCapability,
}

impl Default for McpServerCapabilities {
    fn default() -> Self {
        Self {
            tools: McpToolsCapability {
                list_changed: false,
            },
            resources: McpResourcesCapability {
                subscribe: false,
                list_changed: false,
            },
        }
    }
}

/// The `initialize` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpInitializeResult {
    /// The revision the server will speak for this session.
    pub protocol_version: String,
    /// What the server offers.
    pub capabilities: McpServerCapabilities,
    /// The server's name and version.
    pub server_info: McpImplementation,
    /// A short orientation note for the agent on the other end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

impl McpInitializeResult {
    /// Builds the result for a client that requested `protocol_version`.
    pub fn negotiate(protocol_version: Option<&str>) -> Self {
        let negotiated = match protocol_version {
            Some(requested) => SUPPORTED_PROTOCOL_VERSIONS
                .into_iter()
                .find(|supported| *supported == requested)
                .unwrap_or(MCP_PROTOCOL_VERSION),
            None => MCP_PROTOCOL_VERSION,
        };
        Self {
            protocol_version: negotiated.to_owned(),
            capabilities: McpServerCapabilities::default(),
            server_info: McpImplementation {
                name: SERVER_NAME.to_owned(),
                version: env!("CARGO_PKG_VERSION").to_owned(),
            },
            instructions: Some(
                "Romulus exposes its own toolkits here: orchestration, threads, environments, \
                 scheduled tasks, secrets, worktrees, projects, pull requests, issues, preview, \
                 device, attachments, HTML, workflows, themes, and tool search. Every call is \
                 authorized against the scope the caller was granted."
                    .to_owned(),
            ),
        }
    }
}

/// One tool as `tools/list` advertises it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolDefinition {
    /// The tool name a `tools/call` uses.
    pub name: String,
    /// What the tool does, in one or two sentences.
    pub description: String,
    /// A JSON Schema object describing the arguments.
    pub input_schema: Value,
    /// The Romulus toolkit that owns the tool.
    pub toolkit: crate::toolkits::Toolkit,
    /// The scopes a caller needs before the backend runs.
    #[serde(default)]
    pub required_scopes: Vec<AuthEnvironmentScope>,
}

/// One block of a tool result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum McpContentBlock {
    /// Plain text the agent reads directly.
    Text {
        /// The text body.
        text: String,
    },
    /// A base64-encoded image.
    Image {
        /// Base64 payload.
        data: String,
        /// The image MIME type.
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
    /// A base64-encoded audio clip.
    Audio {
        /// Base64 payload.
        data: String,
        /// The audio MIME type.
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
    /// A pointer to a resource the client may read itself.
    ResourceLink {
        /// The resource URI.
        uri: String,
        /// A display name.
        name: String,
        /// What the resource holds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        /// The resource MIME type.
        #[serde(rename = "mimeType", default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
    },
    /// Inline resource contents.
    Resource {
        /// The contents, in the shape `resources/read` returns.
        resource: McpResourceContents,
    },
}

impl McpContentBlock {
    /// A text block.
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    /// A text block holding pretty-printed JSON.
    pub fn json(value: &Value) -> Self {
        Self::Text {
            text: serde_json::to_string_pretty(value)
                .unwrap_or_else(|_| "the server could not encode this payload".to_owned()),
        }
    }
}

/// The contents of one resource, as `resources/read` returns them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpResourceContents {
    /// The resource URI.
    pub uri: String,
    /// The MIME type, when the server knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// The text body, for text resources.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl McpResourceContents {
    /// A JSON resource body.
    pub fn json(uri: impl Into<String>, value: &Value) -> Self {
        Self {
            uri: uri.into(),
            mime_type: Some("application/json".to_owned()),
            text: serde_json::to_string_pretty(value).ok(),
        }
    }
}

/// A `tools/call` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolResult {
    /// The blocks the agent reads, in order.
    #[serde(default)]
    pub content: Vec<McpContentBlock>,
    /// Whether the tool failed, as opposed to the protocol failing.
    #[serde(default)]
    pub is_error: bool,
    /// The machine-readable twin of `content`, for clients that prefer it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_content: Option<Value>,
}

impl McpToolResult {
    /// A text-only success.
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![McpContentBlock::text(text)],
            is_error: false,
            structured_content: None,
        }
    }

    /// A success carrying both readable JSON and `structuredContent`.
    pub fn json(value: Value) -> Self {
        Self {
            content: vec![McpContentBlock::json(&value)],
            is_error: false,
            structured_content: Some(value),
        }
    }

    /// A failure the agent should see as the tool's own answer.
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            content: vec![McpContentBlock::text(message)],
            is_error: true,
            structured_content: None,
        }
    }

    /// Whether the tool succeeded.
    pub fn is_ok(&self) -> bool {
        !self.is_error
    }
}

/// Who is calling, and what their credential was granted.
///
/// The stdio bridge runs as a child of a trusted local process and grants every scope; the HTTP
/// endpoint fills this in from the `Authorization` header through its scope resolver.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpCallerContext {
    /// The client name from `initialize`, when the caller reported one.
    pub client_label: Option<String>,
    /// The `Mcp-Session-Id` this request belongs to.
    pub session_id: Option<String>,
    /// The scopes the caller's credential carries.
    pub scopes: BTreeSet<AuthEnvironmentScope>,
}

impl McpCallerContext {
    /// A caller with no scopes and no session.
    pub fn new() -> Self {
        Self::default()
    }

    /// A caller that may use every grantable scope, as in-process and stdio callers do.
    pub fn grant_all() -> Self {
        Self::with_scopes(AuthEnvironmentScope::GRANTABLE)
    }

    /// A caller granted exactly these scopes.
    pub fn with_scopes<I>(scopes: I) -> Self
    where
        I: IntoIterator<Item = AuthEnvironmentScope>,
    {
        Self {
            scopes: scopes.into_iter().collect(),
            ..Self::default()
        }
    }

    /// Adds one scope to a builder chain.
    pub fn grant(mut self, scope: AuthEnvironmentScope) -> Self {
        self.scopes.insert(scope);
        self
    }

    /// Records the client label this caller reported.
    pub fn with_client_label(mut self, client_label: impl Into<String>) -> Self {
        self.client_label = Some(client_label.into());
        self
    }

    /// Records the session this caller is bound to.
    pub fn with_session(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    /// The scopes this caller holds, in stable order.
    pub fn scopes(&self) -> impl Iterator<Item = AuthEnvironmentScope> + '_ {
        self.scopes.iter().copied()
    }

    /// Whether the caller holds `scope`.
    pub fn has_scope(&self, scope: AuthEnvironmentScope) -> bool {
        self.scopes.contains(&scope)
    }

    /// Whether the caller holds every entry of `required`.
    pub fn has_scopes(&self, required: &[AuthEnvironmentScope]) -> bool {
        required.iter().all(|scope| self.scopes.contains(scope))
    }

    /// Refuses with [`McpError::MissingScope`] unless every required scope is held.
    pub fn require_scopes(&self, required: &[AuthEnvironmentScope]) -> McpResult<()> {
        match required.iter().find(|scope| !self.scopes.contains(scope)) {
            Some(scope) => Err(McpError::MissingScope { scope: *scope }),
            None => Ok(()),
        }
    }

    /// The scope guard every tool call and resource read runs through.
    pub fn require_tool(&self, definition: &McpToolDefinition) -> McpResult<()> {
        self.require_scopes(&definition.required_scopes)
    }
}
