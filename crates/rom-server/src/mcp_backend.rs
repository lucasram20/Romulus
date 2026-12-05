//! Concrete `rom_mcp::McpBackend` wired to `rom-server` core services.
//!
//! Track 3C-2 fills out full toolkit dispatch over `ServerServices`.

use std::sync::Arc;

use async_trait::async_trait;
use rom_mcp::{McpBackend, McpError, McpResult, McpToolResult};
use serde_json::Value;

use crate::state::ServerServices;

/// Real backend serving built-in Romulus MCP toolkits over live workspace services.
pub struct ServerMcpBackend {
    services: Arc<ServerServices>,
}

impl ServerMcpBackend {
    /// Creates a backend backed by `services`.
    #[must_use]
    pub fn new(services: Arc<ServerServices>) -> Self {
        Self { services }
    }

    /// Borrows the underlying backend services.
    #[must_use]
    pub fn services(&self) -> &Arc<ServerServices> {
        &self.services
    }
}

#[async_trait]
impl McpBackend for ServerMcpBackend {
    async fn invoke(&self, tool: &str, _arguments: Value) -> McpResult<McpToolResult> {
        Err(McpError::backend(
            tool,
            format!(
                "MCP tool `{tool}` handler not yet wired for environment {}",
                self.services.identity.environment_id()
            ),
        ))
    }
}
