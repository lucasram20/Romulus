//! Built-in MCP Streamable HTTP (/mcp) and stdio bridge exposing Romulus toolkits.
//!
//! Romulus is its own MCP server: every capability a client can trigger through the UI is a tool
//! an agent can call here, under the same name Milestone 1 served, with the same JSON schemas and
//! the same auth scopes. Both transports share one dispatcher:
//!
//! - [`http`] serves `/mcp` for POST frames, the SSE GET, and session DELETE.
//! - [`stdio`] serves newline-delimited JSON the way an ACP agent's child process expects.
//! - [`toolkits`] owns names, schemas, scopes, and the permanent `feedback` disable.
//! - [`backend`] is the seam `rom-server` fills with `rom-orchestrator`, `rom-vcs`, and
//!   `rom-runtime` in Phase 3.

pub mod backend;
pub mod error;
pub mod http;
pub mod protocol;
pub mod resources;
mod schema;
pub mod server;
pub mod stdio;
pub mod toolkits;

pub use backend::{McpBackend, MockMcpBackend, RecordedToolCall};
pub use error::{JsonRpcError, McpError, McpResult, codes};
pub use http::{
    BearerScopeResolver, LocalFullAccessResolver, MCP_ENDPOINT, MCP_SESSION_HEADER, McpHttpState,
    McpScopeResolver, SessionRecord, SessionStore, router, serve,
};
pub use protocol::{
    JSONRPC_VERSION, MCP_PROTOCOL_VERSION, McpCallerContext, McpContentBlock, McpImplementation,
    McpInitializeParams, McpInitializeResult, McpResourceContents, McpServerCapabilities,
    McpToolDefinition, McpToolResult, SERVER_NAME, SUPPORTED_PROTOCOL_VERSIONS,
};
pub use resources::{MCP_RESOURCES, McpResourceDefinition};
pub use server::McpServer;
pub use stdio::{AcpMcpStdioBridge, MAX_STDIO_FRAME_BYTES};
pub use toolkits::{
    FEEDBACK_DISABLED_REASON, ToolRegistry, ToolSpec, Toolkit, tool_search::TOOL_SEARCH_TOOL,
};
