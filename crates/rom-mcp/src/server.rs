//! The JSON-RPC dispatcher both transports share.
//!
//! [`McpServer::handle_bytes`] turns one frame into one optional response: `initialize`, `ping`,
//! `tools/list`, `tools/call`, `resources/list`, and `resources/read`. Notifications answer
//! nothing, and a malformed frame still answers with a typed error instead of panicking.

use std::sync::Arc;

use rom_protocol::scopes::AuthEnvironmentScope;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::{
    backend::McpBackend,
    error::{McpError, McpResult},
    protocol::{
        JsonRpcRequest, JsonRpcResponse, McpCallerContext, McpInitializeResult, McpToolDefinition,
        McpToolResult,
    },
    resources,
    schema::validate_arguments,
    toolkits::{FEEDBACK_DISABLED_REASON, ToolRegistry},
};

/// How many `tool_search` matches a caller gets when it sets no limit.
const DEFAULT_SEARCH_LIMIT: usize = 20;

/// The most `tool_search` matches a caller can ask for.
const MAX_SEARCH_LIMIT: usize = 100;

/// A server built from a backend and a registry.
pub struct McpServer {
    backend: Arc<dyn McpBackend>,
    registry: Arc<ToolRegistry>,
}

impl McpServer {
    /// A server serving every Romulus toolkit.
    pub fn new(backend: Arc<dyn McpBackend>) -> Self {
        Self::with_registry(backend, Arc::new(ToolRegistry::romulus()))
    }

    /// A server serving exactly `registry`, as tests do.
    pub fn with_registry(backend: Arc<dyn McpBackend>, registry: Arc<ToolRegistry>) -> Self {
        Self { backend, registry }
    }

    /// The registry this server routes against.
    pub fn registry(&self) -> &ToolRegistry {
        &self.registry
    }

    /// The backend every tool call crosses.
    pub fn backend(&self) -> &Arc<dyn McpBackend> {
        &self.backend
    }

    /// Handles one raw frame, answering `None` for a notification.
    pub async fn handle_bytes(&self, raw: &[u8], caller: &McpCallerContext) -> Option<Value> {
        let value: Value = match serde_json::from_slice(raw) {
            Ok(value) => value,
            Err(error) => {
                let failure = McpError::Parse(error);
                return Some(JsonRpcResponse::error(Value::Null, &failure).to_value());
            }
        };
        self.handle_value(value, caller).await
    }

    /// Handles one decoded frame, answering `None` for a notification.
    pub async fn handle_value(&self, value: Value, caller: &McpCallerContext) -> Option<Value> {
        let request = match JsonRpcRequest::from_value(value) {
            Ok(request) => request,
            Err(error) => return Some(JsonRpcResponse::error(Value::Null, &error).to_value()),
        };
        self.dispatch(request, caller).await
    }

    /// Routes one validated request.
    pub async fn dispatch(
        &self,
        request: JsonRpcRequest,
        caller: &McpCallerContext,
    ) -> Option<Value> {
        let JsonRpcRequest {
            id, method, params, ..
        } = request;

        let result = match method.as_str() {
            "initialize" => Ok(initialize_result(params.as_ref())),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(self.tool_list()),
            "tools/call" => self.call_tool(params, caller).await,
            "resources/list" => Ok(self.resource_list(caller)),
            "resources/read" => self.read_resource(params.as_ref(), caller),
            "resources/templates/list" => Ok(json!({ "resourceTemplates": [] })),
            other if other.starts_with("notifications/") => return None,
            other => Err(McpError::MethodNotFound {
                method: other.to_owned(),
            }),
        };

        respond(id, result)
    }

    /// The `tools/list` payload, with every disabled toolkit filtered out.
    fn tool_list(&self) -> Value {
        let tools: Vec<&McpToolDefinition> = self
            .registry
            .tools()
            .iter()
            .filter(|definition| definition.toolkit.is_enabled())
            .collect();
        json!({ "tools": tools })
    }

    /// The `tools/call` payload: hard-disable check, registry lookup, scope guard, schema check,
    /// then the backend.
    async fn call_tool(
        &self,
        params: Option<Value>,
        caller: &McpCallerContext,
    ) -> McpResult<Value> {
        let params = params.ok_or_else(|| {
            McpError::invalid_params("tools/call", "`params` must be an object with a `name`")
        })?;
        let call: ToolCallParams = serde_json::from_value(params)
            .map_err(|error| McpError::invalid_params("tools/call", error.to_string()))?;
        if call.name.trim().is_empty() {
            return Err(McpError::invalid_params(
                "tools/call",
                "`name` must be a non-empty string",
            ));
        }
        if let Some(error) = ToolRegistry::disabled_error(&call.name) {
            return Err(error);
        }

        let definition = self
            .registry
            .get(&call.name)
            .ok_or_else(|| McpError::UnknownTool {
                tool: call.name.clone(),
            })?;
        if !definition.toolkit.is_enabled() {
            return Err(McpError::ToolDisabled(FEEDBACK_DISABLED_REASON));
        }
        caller.require_tool(definition)?;

        let arguments = call.arguments.unwrap_or_else(|| Value::Object(Map::new()));
        validate_arguments(definition, &arguments)?;
        let tool = definition.name.clone();

        if tool == crate::toolkits::tool_search::TOOL_SEARCH_TOOL {
            let result = self.search_tools(&arguments)?;
            return serde_json::to_value(result).map_err(McpError::from);
        }

        match self.backend.invoke(&tool, arguments).await {
            Ok(result) => serde_json::to_value(result).map_err(McpError::from),
            Err(error) if error.is_tool_failure() => {
                serde_json::to_value(McpToolResult::error(error.to_string()))
                    .map_err(McpError::from)
            }
            Err(error) => Err(error),
        }
    }

    /// Answers `tool_search` from the registry, which is the one tool this crate implements.
    fn search_tools(&self, arguments: &Value) -> McpResult<McpToolResult> {
        let query = arguments
            .get("query")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let limit = arguments
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(DEFAULT_SEARCH_LIMIT, |limit| {
                usize::try_from(limit).unwrap_or(MAX_SEARCH_LIMIT)
            })
            .clamp(1, MAX_SEARCH_LIMIT);

        let matches: Vec<Value> = self
            .registry
            .search(query, limit)
            .into_iter()
            .map(|definition| {
                json!({
                    "name": definition.name,
                    "toolkit": definition.toolkit.as_str(),
                    "description": definition.description,
                    "requiredScopes": definition
                        .required_scopes
                        .iter()
                        .copied()
                        .map(AuthEnvironmentScope::as_str)
                        .collect::<Vec<&str>>(),
                })
            })
            .collect();

        Ok(McpToolResult::json(json!({
            "query": query,
            "toolCount": matches.len(),
            "tools": matches,
        })))
    }

    /// The `resources/list` payload, filtered to what the caller's grant covers.
    fn resource_list(&self, caller: &McpCallerContext) -> Value {
        let resources: Vec<Value> = resources::MCP_RESOURCES
            .iter()
            .filter(|resource| caller.has_scopes(resource.required_scopes))
            .map(|resource| {
                json!({
                    "uri": resource.uri,
                    "name": resource.name,
                    "description": resource.description,
                    "mimeType": resource.mime_type,
                })
            })
            .collect();
        json!({ "resources": resources })
    }

    /// The `resources/read` payload.
    fn read_resource(&self, params: Option<&Value>, caller: &McpCallerContext) -> McpResult<Value> {
        let uri = params
            .and_then(|params| params.get("uri"))
            .and_then(Value::as_str)
            .ok_or_else(|| McpError::invalid_params("resources/read", "`uri` is required"))?;
        let definition = resources::find(uri).ok_or_else(|| McpError::ResourceNotFound {
            uri: uri.to_owned(),
        })?;
        caller.require_scopes(definition.required_scopes)?;
        let contents = resources::read(uri, &self.registry)?;
        Ok(json!({ "contents": [contents] }))
    }
}

impl std::fmt::Debug for McpServer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpServer")
            .field("tools", &self.registry.len())
            .finish_non_exhaustive()
    }
}

/// The `tools/call` parameters.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToolCallParams {
    #[serde(default)]
    name: String,
    #[serde(default)]
    arguments: Option<Value>,
}

/// The `initialize` payload, negotiated against the revision the client asked for.
fn initialize_result(params: Option<&Value>) -> Value {
    let requested = params
        .and_then(|params| params.get("protocolVersion"))
        .and_then(Value::as_str);
    serde_json::to_value(McpInitializeResult::negotiate(requested))
        .unwrap_or_else(|_| json!({ "protocolVersion": crate::protocol::MCP_PROTOCOL_VERSION }))
}

/// Answers a request, or nothing when it was a notification.
fn respond(id: Option<Value>, result: McpResult<Value>) -> Option<Value> {
    let id = id?;
    Some(match result {
        Ok(value) => JsonRpcResponse::success(id, value).to_value(),
        Err(error) => JsonRpcResponse::error(id, &error).to_value(),
    })
}
