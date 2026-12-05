//! The MCP resources this server serves: the tool catalog, the scope list, and server identity.
//!
//! Resources are read-only JSON views of the registry. A caller only sees the ones its grant
//! covers, and reading one is authorized exactly like a tool call.

use rom_protocol::scopes::AuthEnvironmentScope;
use serde::Serialize;
use serde_json::json;

use crate::{
    error::{McpError, McpResult},
    protocol::{MCP_PROTOCOL_VERSION, McpResourceContents, SERVER_NAME},
    toolkits::{READ, ToolRegistry},
};

/// The registered tool catalog.
pub const TOOLKITS_RESOURCE_URI: &str = "romulus://mcp/toolkits";

/// The scopes a grant can carry.
pub const SCOPES_RESOURCE_URI: &str = "romulus://mcp/scopes";

/// This server's identity and protocol version.
pub const SERVER_RESOURCE_URI: &str = "romulus://mcp/server";

/// One resource as `resources/list` advertises it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpResourceDefinition {
    /// The URI a `resources/read` names.
    pub uri: &'static str,
    /// A short display name.
    pub name: &'static str,
    /// What the resource holds.
    pub description: &'static str,
    /// The MIME type of its body.
    pub mime_type: &'static str,
    /// The scopes a caller needs before the body is served.
    #[serde(skip)]
    pub required_scopes: &'static [AuthEnvironmentScope],
}

/// Every resource this server serves, in advertisement order.
pub const MCP_RESOURCES: &[McpResourceDefinition] = &[
    McpResourceDefinition {
        uri: TOOLKITS_RESOURCE_URI,
        name: "Romulus toolkits",
        description: "Every registered tool with its toolkit, input schema, and required scopes.",
        mime_type: "application/json",
        required_scopes: READ,
    },
    McpResourceDefinition {
        uri: SCOPES_RESOURCE_URI,
        name: "Romulus scopes",
        description: "The auth scopes a credential can carry on this environment.",
        mime_type: "application/json",
        required_scopes: READ,
    },
    McpResourceDefinition {
        uri: SERVER_RESOURCE_URI,
        name: "Romulus MCP server",
        description: "Server name, version, protocol revision, and enabled toolkits.",
        mime_type: "application/json",
        required_scopes: READ,
    },
];

/// The resource named `uri`, if this server serves it.
pub fn find(uri: &str) -> Option<&'static McpResourceDefinition> {
    MCP_RESOURCES.iter().find(|resource| resource.uri == uri)
}

/// Reads one resource body.
pub fn read(uri: &str, registry: &ToolRegistry) -> McpResult<McpResourceContents> {
    let body = match uri {
        TOOLKITS_RESOURCE_URI => json!({
            "toolCount": registry.len(),
            "toolkits": registry.toolkits(),
            "tools": registry.tools(),
        }),
        SCOPES_RESOURCE_URI => json!({
            "grantable": AuthEnvironmentScope::GRANTABLE
                .into_iter()
                .map(AuthEnvironmentScope::as_str)
                .collect::<Vec<&str>>(),
            "all": AuthEnvironmentScope::ALL
                .into_iter()
                .map(AuthEnvironmentScope::as_str)
                .collect::<Vec<&str>>(),
        }),
        SERVER_RESOURCE_URI => json!({
            "name": SERVER_NAME,
            "version": env!("CARGO_PKG_VERSION"),
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "toolkits": crate::toolkits::Toolkit::ENABLED
                .into_iter()
                .map(crate::toolkits::Toolkit::as_str)
                .collect::<Vec<&str>>(),
        }),
        other => {
            return Err(McpError::ResourceNotFound {
                uri: other.to_owned(),
            });
        }
    };
    Ok(McpResourceContents::json(uri, &body))
}
