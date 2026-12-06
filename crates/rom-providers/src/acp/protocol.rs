//! JSON-RPC 2.0 NDJSON framing and typed ACP payloads.
//!
//! Frames travel in both directions over one stdio connection: the client sends
//! requests and notifications to the agent, while the agent streams
//! `session/update` notifications back and issues its own requests
//! (`session/request_permission`, filesystem, terminal) that the client answers.
//!
//! Every `encode_*` helper returns one NDJSON line *without* a trailing newline,
//! ready for a line-oriented writer; [`classify_frame`] tolerates trailing
//! whitespace so round-tripping either form is safe.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::adapter::{
    McpBridgeInjection, ProviderDriverKind, ProviderEvent, ProviderModelInfo, RuntimeMode,
    TokenUsage,
};
use crate::error::{ProviderError, ProviderResult};

/// Highest ACP protocol generation this adapter negotiates.
pub const SUPPORTED_PROTOCOL_VERSION: u32 = 2;

/// ACP protocol generation used as the automatic fallback.
pub const PROTOCOL_VERSION_V1: u32 = 1;

/// JSON-RPC protocol version string written on every outgoing frame.
pub const JSONRPC_VERSION: &str = "2.0";

/// JSON-RPC `method not found` error code.
pub const METHOD_NOT_FOUND: i64 = -32601;

/// JSON-RPC `internal error` error code.
pub const INTERNAL_ERROR: i64 = -32603;

/// ACP agent→client permission request method.
pub const REQUEST_PERMISSION_METHOD: &str = "session/request_permission";

/// ACP agent→client session update notification method.
pub const SESSION_UPDATE_METHOD: &str = "session/update";

/// ACP agent→client upstream retry notification method (e.g. Mistral Vibe `_session/retrying`).
pub const SESSION_RETRYING_METHOD: &str = "_session/retrying";

/// ACP `initialize` request method.
pub const METHOD_INITIALIZE: &str = "initialize";

/// ACP `session/new` request method.
pub const METHOD_SESSION_NEW: &str = "session/new";

/// ACP `session/load` request method.
pub const METHOD_SESSION_LOAD: &str = "session/load";

/// ACP `session/prompt` request method.
pub const METHOD_SESSION_PROMPT: &str = "session/prompt";

/// ACP `session/cancel` notification method.
pub const METHOD_SESSION_CANCEL: &str = "session/cancel";

/// ACP `session/list` request method.
pub const METHOD_SESSION_LIST: &str = "session/list";

/// ACP `session/close` notification method.
pub const METHOD_SESSION_CLOSE: &str = "session/close";

/// JSON-RPC identifier: number or string per the JSON-RPC 2.0 specification.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(untagged)]
pub enum JsonRpcId {
    Number(i64),
    Text(String),
}

impl JsonRpcId {
    /// Stable correlation key that keeps `1` distinct from `"1"`.
    pub fn key(&self) -> String {
        match self {
            Self::Number(number) => format!("n:{number}"),
            Self::Text(text) => format!("s:{text}"),
        }
    }
}

/// JSON-RPC 2.0 request carrying an `id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonRpcRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jsonrpc: Option<String>,
    pub id: JsonRpcId,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

/// JSON-RPC 2.0 notification: a method invocation without an `id`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonRpcNotification {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jsonrpc: Option<String>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

/// JSON-RPC 2.0 error object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonRpcErrorObject {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// Alias for [`JsonRpcErrorObject`], matching the JSON-RPC specification name.
pub type JsonRpcError = JsonRpcErrorObject;

/// JSON-RPC 2.0 response carrying exactly one of `result` or `error`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonRpcResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jsonrpc: Option<String>,
    pub id: JsonRpcId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcErrorObject>,
}

impl JsonRpcResponse {
    /// Builds a successful response frame.
    pub fn success(id: JsonRpcId, result: Value) -> Self {
        Self {
            jsonrpc: Some(JSONRPC_VERSION.to_string()),
            id,
            result: Some(result),
            error: None,
        }
    }

    /// Builds an error response frame.
    pub fn failure(id: JsonRpcId, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: Some(JSONRPC_VERSION.to_string()),
            id,
            result: None,
            error: Some(JsonRpcErrorObject {
                code,
                message: message.into(),
                data: None,
            }),
        }
    }

    /// True when this response carries a JSON-RPC error object.
    pub fn is_error(&self) -> bool {
        self.error.is_some()
    }
}

/// One classified NDJSON frame.
#[derive(Debug, Clone, PartialEq)]
pub enum JsonRpcMessage {
    Request(JsonRpcRequest),
    Notification(JsonRpcNotification),
    Response(JsonRpcResponse),
}

impl JsonRpcMessage {
    /// Borrows the method name for requests and notifications.
    pub fn method(&self) -> Option<&str> {
        match self {
            Self::Request(request) => Some(request.method.as_str()),
            Self::Notification(notification) => Some(notification.method.as_str()),
            Self::Response(_) => None,
        }
    }
}

/// Classifies one already-parsed JSON value by key presence.
///
/// - `method` + `id` → agent→client request
/// - `method` alone → notification
/// - `id` + (`result` or `error`) → response
pub fn classify_value(value: &Value) -> Option<JsonRpcMessage> {
    let object = value.as_object()?;
    let method = object.get("method").and_then(Value::as_str);
    let id_value = object.get("id").filter(|id| !id.is_null());
    let jsonrpc = object
        .get("jsonrpc")
        .and_then(Value::as_str)
        .map(str::to_string);
    let params = || object.get("params").cloned().unwrap_or(Value::Null);
    match (method, id_value) {
        (Some(method), Some(id_value)) => {
            let id: JsonRpcId = serde_json::from_value(id_value.clone()).ok()?;
            Some(JsonRpcMessage::Request(JsonRpcRequest {
                jsonrpc,
                id,
                method: method.to_string(),
                params: params(),
            }))
        }
        (Some(method), None) => Some(JsonRpcMessage::Notification(JsonRpcNotification {
            jsonrpc,
            method: method.to_string(),
            params: params(),
        })),
        (None, Some(id_value)) => {
            let id: JsonRpcId = serde_json::from_value(id_value.clone()).ok()?;
            let result = object.get("result").filter(|result| !result.is_null());
            let error = object.get("error").filter(|error| !error.is_null());
            if result.is_none() && error.is_none() {
                return None;
            }
            let error = error
                .cloned()
                .and_then(|error| serde_json::from_value::<JsonRpcErrorObject>(error).ok());
            Some(JsonRpcMessage::Response(JsonRpcResponse {
                jsonrpc,
                id,
                result: result.cloned(),
                error,
            }))
        }
        (None, None) => None,
    }
}

/// Parses one NDJSON line and classifies it.
pub fn classify_frame(line: &str) -> Option<JsonRpcMessage> {
    let value: Value = serde_json::from_str(line.trim()).ok()?;
    classify_value(&value)
}

/// Unwraps the `result` of a response, converting JSON-RPC errors to `Protocol`.
pub fn expect_result(
    response: &JsonRpcResponse,
    provider: &str,
    method: &str,
) -> ProviderResult<Value> {
    if let Some(error) = response.error.as_ref() {
        return Err(ProviderError::Protocol {
            provider: provider.to_string(),
            message: format!("{method} failed ({}): {}", error.code, error.message),
        });
    }
    Ok(response.result.clone().unwrap_or(Value::Null))
}

/// Serializes one JSON-RPC request line.
pub fn encode_request(id: &JsonRpcId, method: &str, params: Value) -> ProviderResult<String> {
    serde_json::to_string(&JsonRpcRequest {
        jsonrpc: Some(JSONRPC_VERSION.to_string()),
        id: id.clone(),
        method: method.to_string(),
        params,
    })
    .map_err(ProviderError::Json)
}

/// Serializes one JSON-RPC notification line.
pub fn encode_notification(method: &str, params: Value) -> ProviderResult<String> {
    serde_json::to_string(&JsonRpcNotification {
        jsonrpc: Some(JSONRPC_VERSION.to_string()),
        method: method.to_string(),
        params,
    })
    .map_err(ProviderError::Json)
}

/// Serializes one successful response line.
pub fn encode_response(id: &JsonRpcId, result: Value) -> ProviderResult<String> {
    serde_json::to_string(&JsonRpcResponse::success(id.clone(), result))
        .map_err(ProviderError::Json)
}

/// Serializes one error response line.
pub fn encode_error(id: &JsonRpcId, code: i64, message: &str) -> ProviderResult<String> {
    serde_json::to_string(&JsonRpcResponse::failure(id.clone(), code, message))
        .map_err(ProviderError::Json)
}

/// Client identity advertised during ACP initialization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpClientInfo {
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Filesystem capabilities granted to the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpFsCapabilities {
    #[serde(default)]
    pub read_text_file: bool,
    #[serde(default)]
    pub write_text_file: bool,
}

/// Client capabilities block sent with `initialize`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpClientCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fs: Option<AcpFsCapabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<bool>,
}

/// v2 agent identity block inside an `initialize` response.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpAgentInfo {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// `initialize` response tolerant of v1 and v2 agent shapes.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpInitializeResponse {
    /// Generation reported by the agent; absent on hand-rolled v1 agents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<u32>,
    /// v2 `info` block; absent on v1 agents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<AcpAgentInfo>,
    /// v1 `agentCapabilities` block, captured verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_capabilities: Option<Value>,
    /// Extension keys captured verbatim so nothing from the agent is dropped.
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, Value>,
}

impl AcpInitializeResponse {
    /// Tolerantly parses an `initialize` result, defaulting unknown shapes.
    pub fn from_value(value: &Value) -> Self {
        serde_json::from_value(value.clone()).unwrap_or_default()
    }
}

/// Every ACP generation this adapter can speak, highest first.
pub fn supported_protocol_versions() -> [u32; 2] {
    [SUPPORTED_PROTOCOL_VERSION, PROTOCOL_VERSION_V1]
}

/// Next generation to attempt after `attempted` fails, or `None` at the floor.
pub fn next_protocol_version(attempted: u32) -> Option<u32> {
    match attempted {
        SUPPORTED_PROTOCOL_VERSION => Some(PROTOCOL_VERSION_V1),
        _ => None,
    }
}

/// True when this adapter can speak the requested generation.
pub fn is_supported_protocol_version(version: u32) -> bool {
    (PROTOCOL_VERSION_V1..=SUPPORTED_PROTOCOL_VERSION).contains(&version)
}

/// Resolves the generation an agent will actually speak after `initialize`.
///
/// A v2 request answered by a v1 agent immediately downgrades to v1; a reply
/// without `protocolVersion` is treated as accepting the requested generation.
pub fn negotiate_protocol_version(attempted: u32, response: &Value) -> u32 {
    let reported = response
        .get("protocolVersion")
        .and_then(|version| {
            version
                .as_u64()
                .or_else(|| version.as_str().and_then(|text| text.parse::<u64>().ok()))
        })
        .and_then(|version| u32::try_from(version).ok());
    match reported {
        Some(version) if version >= PROTOCOL_VERSION_V1 => version.min(attempted),
        _ => attempted,
    }
}

/// Builds the `initialize` params for one protocol generation.
pub fn initialize_params(version: u32, client_name: &str, client_version: &str) -> Value {
    json!({
        "protocolVersion": version,
        "clientCapabilities": {
            "fs": { "readTextFile": false, "writeTextFile": false },
            "terminal": false,
        },
        "clientInfo": { "name": client_name, "version": client_version },
    })
}

/// ACP agent→client permission option kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpPermissionOptionKind {
    AllowOnce,
    AllowAlways,
    RejectOnce,
    RejectAlways,
    Other,
}

impl AcpPermissionOptionKind {
    /// Classifies an option `kind` string from `session/request_permission`.
    pub fn from_wire(kind: &str) -> Self {
        match kind {
            "allow_once" => Self::AllowOnce,
            "allow_always" => Self::AllowAlways,
            "reject_once" => Self::RejectOnce,
            "reject_always" => Self::RejectAlways,
            _ => Self::Other,
        }
    }

    /// True for options that grant the request.
    pub fn is_allow(self) -> bool {
        matches!(self, Self::AllowOnce | Self::AllowAlways)
    }

    /// True for options that grant the request beyond this one occurrence.
    pub fn is_always(self) -> bool {
        matches!(self, Self::AllowAlways | Self::RejectAlways)
    }
}

/// Chooses the option id to select for the given decision.
pub fn select_permission_option(
    options: &Value,
    allow: bool,
    prefer_always: bool,
) -> Option<String> {
    let candidates = options
        .as_array()?
        .iter()
        .filter_map(|entry| {
            let id = entry.get("optionId").and_then(Value::as_str)?;
            let kind = AcpPermissionOptionKind::from_wire(
                entry
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            (kind.is_allow() == allow).then_some((kind, id))
        })
        .collect::<Vec<(AcpPermissionOptionKind, &str)>>();
    let preference = |kind: AcpPermissionOptionKind| kind.is_always() == prefer_always;
    candidates
        .iter()
        .find(|(kind, _)| preference(*kind))
        .or_else(|| candidates.first())
        .map(|(_, id)| (*id).to_string())
}

/// Builds the JSON-RPC `result` body answering `session/request_permission`.
pub fn permission_outcome(allow: bool, option_id: Option<&str>, reason: Option<&str>) -> Value {
    if allow {
        json!({
            "outcome": {
                "outcome": "selected",
                "optionId": option_id.unwrap_or("allow_once"),
            }
        })
    } else {
        json!({
            "outcome": {
                "outcome": "cancelled",
                "reason": reason.unwrap_or("denied by romulus policy"),
            }
        })
    }
}

/// True when `action` looks like a file edit the auto-edit posture may approve.
pub fn action_is_edit(action: &str) -> bool {
    let action = action.to_ascii_lowercase();
    ["edit", "write", "create", "patch", "apply", "format"]
        .iter()
        .any(|needle| action.contains(*needle))
}

/// True when `runtime_mode` resolves this action without asking the user.
pub fn auto_approves(runtime_mode: RuntimeMode, action: &str) -> bool {
    match runtime_mode {
        RuntimeMode::FullAccess | RuntimeMode::Auto => true,
        RuntimeMode::AutoAcceptEdits => action_is_edit(action),
        RuntimeMode::ApprovalRequired => false,
    }
}

/// Serializes Romulus MCP bridge injections into the ACP `mcpServers` shape.
pub fn mcp_servers_payload(servers: &[McpBridgeInjection]) -> Value {
    Value::Array(
        servers
            .iter()
            .map(|server| {
                let mut entry = json!({
                    "name": server.server_name,
                    "command": server.command,
                    "args": server.args,
                    "env": server.env,
                });
                if let Some(url) = server.http_url.as_ref()
                    && let Some(object) = entry.as_object_mut()
                {
                    object.insert("url".to_string(), Value::from(url.clone()));
                }
                entry
            })
            .collect(),
    )
}

/// Builds `session/new` params, injecting MCP stdio bridge servers.
pub fn session_new_params(cwd: &Path, mcp_servers: &[McpBridgeInjection]) -> Value {
    json!({
        "cwd": cwd.to_string_lossy(),
        "mcpServers": mcp_servers_payload(mcp_servers),
    })
}

/// Builds `session/load` params for resuming an existing provider session.
pub fn session_load_params(
    external_session_id: &str,
    cwd: &Path,
    mcp_servers: &[McpBridgeInjection],
) -> Value {
    json!({
        "sessionId": external_session_id,
        "cwd": cwd.to_string_lossy(),
        "mcpServers": mcp_servers_payload(mcp_servers),
    })
}

/// Builds `session/prompt` params for one text turn.
pub fn session_prompt_params(session_id: &str, prompt: &str) -> Value {
    json!({
        "sessionId": session_id,
        "prompt": [{ "type": "text", "text": prompt }],
    })
}

/// Builds `session/cancel` params.
pub fn session_cancel_params(session_id: &str) -> Value {
    json!({ "sessionId": session_id })
}

/// Builds `session/list` params, optionally scoped to one working directory.
pub fn session_list_params(cwd: Option<&Path>) -> Value {
    match cwd {
        Some(cwd) => json!({ "cwd": cwd.to_string_lossy() }),
        None => json!({}),
    }
}

/// Extracts token usage from a `session/prompt` result when reported.
pub fn token_usage_from(value: &Value) -> Option<TokenUsage> {
    let usage = value.get("usage")?;
    let counter = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
    Some(TokenUsage {
        input_tokens: counter("inputTokens"),
        output_tokens: counter("outputTokens"),
        cache_read_tokens: counter("cacheReadTokens"),
        cache_write_tokens: counter("cacheWriteTokens"),
        cost_usd: usage.get("costUsd").and_then(Value::as_f64),
        reasoning_tokens: usage.get("thoughtTokens").and_then(Value::as_u64),
    })
}

/// Extracts the slash-command names advertised by an ACP payload.
pub fn available_commands_from(value: &Value) -> Vec<String> {
    value
        .get("availableCommands")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.get("name").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Models advertised by an ACP `initialize` or `session/new` payload.
pub fn models_from(value: &Value) -> Vec<ProviderModelInfo> {
    let Some(entries) = value
        .get("models")
        .and_then(|models| models.get("availableModels"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let id = entry
                .get("modelId")
                .and_then(Value::as_str)
                .or_else(|| entry.get("id").and_then(Value::as_str))?;
            Some(ProviderModelInfo {
                id: id.to_string(),
                label: entry
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                options: Vec::new(),
                supports_images: false,
                supports_streaming: true,
                context_window: entry.get("contextWindow").and_then(Value::as_u64),
                max_output_tokens: entry.get("maxOutputTokens").and_then(Value::as_u64),
                ..ProviderModelInfo::default()
            })
        })
        .collect()
}

/// Model id an ACP payload reports as currently selected.
pub fn current_model_id_from(value: &Value) -> Option<String> {
    value
        .get("models")
        .and_then(|models| models.get("currentModelId"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Mode ids advertised by an ACP `session/new` payload.
pub fn modes_from(value: &Value) -> Vec<String> {
    value
        .get("modes")
        .and_then(|modes| modes.get("availableModes"))
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry.get("id").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Maps one `session/update` notification into normalized provider events.
///
/// A `usage_update` (`{ "used": 53000, "size": 200000 }`) becomes
/// [`ProviderEvent::ContextUsage`], so live context-window occupancy reaches the server.
pub fn session_update_events(
    driver_kind: ProviderDriverKind,
    frame: &Value,
    turn_id: &str,
) -> ProviderResult<Vec<ProviderEvent>> {
    crate::drivers::process::acp_update_events(driver_kind, frame, turn_id)
}

/// Strips raw HTML error pages (such as Cloudflare 520/522/524 responses) from
/// upstream provider error strings while preserving the concise prefix and `<title>`.
pub fn sanitize_acp_error_message(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let html_start = lower.find("<!doctype html").or_else(|| lower.find("<html"));
    let Some(start) = html_start else {
        return raw.trim().to_string();
    };
    let prefix = raw[..start].trim().trim_end_matches("Body:").trim();
    let title = lower[start..].find("<title>").and_then(|open| {
        let content_start = start + open + "<title>".len();
        let close = lower[content_start..].find("</title>")?;
        let text = raw[content_start..content_start + close]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        (!text.is_empty()).then_some(text)
    });
    match (prefix.is_empty(), title) {
        (false, Some(title)) => format!("{prefix} ({title})"),
        (true, Some(title)) => title,
        (false, None) => format!("{prefix} (upstream HTML error page omitted)"),
        (true, None) => "upstream provider returned an HTML error page".to_string(),
    }
}

/// Returns `true` when an ACP turn failure looks like a transient upstream error
/// (timeouts, HTTP 5xx / Cloudflare 520–524, 429 rate limits, or connection resets).
pub fn is_transient_acp_error(error: &ProviderError) -> bool {
    if matches!(error, ProviderError::Timeout(_)) {
        return true;
    }
    let lower = error.to_string().to_ascii_lowercase();
    const TRANSIENT_MARKERS: &[&str] = &[
        "status 408",
        "status 429",
        "status 500",
        "status 502",
        "status 503",
        "status 504",
        "status 520",
        "status 521",
        "status 522",
        "status 523",
        "status 524",
        "http 429",
        "http 500",
        "http 502",
        "http 503",
        "http 504",
        "http 520",
        "http 522",
        "http 524",
        "error code 520",
        "error code 522",
        "error code 524",
        "web server is returning an unknown error",
        "rate limit",
        "too many requests",
        "temporarily unavailable",
        "service unavailable",
        "bad gateway",
        "gateway timeout",
        "overloaded",
        "connection reset",
    ];
    TRANSIENT_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
}

/// Classifies an ACP turn error into a sanitized display message and `recoverable` flag.
pub fn classify_acp_error(error: &ProviderError) -> (String, bool) {
    (
        sanitize_acp_error_message(&error.to_string()),
        is_transient_acp_error(error),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage_update(update: Value) -> Value {
        json!({
            "jsonrpc": "2.0",
            "method": SESSION_UPDATE_METHOD,
            "params": { "sessionId": "acp-1", "update": update }
        })
    }

    #[test]
    fn usage_update_notifications_become_context_usage_events() {
        let events = session_update_events(
            ProviderDriverKind::AcpLocal,
            &usage_update(json!({
                "sessionUpdate": "usage_update",
                "used": 53_000,
                "size": 1_048_576
            })),
            "turn-1",
        )
        .expect("usage update maps");
        assert_eq!(
            events,
            vec![ProviderEvent::ContextUsage {
                turn_id: "turn-1".to_string(),
                used: 53_000,
                size: Some(1_048_576),
                max_output: None,
            }]
        );

        // A zero size is unknown, not a full window.
        let unsized_update = session_update_events(
            ProviderDriverKind::Antigravity,
            &usage_update(json!({ "sessionUpdate": "usage_update", "used": 12, "size": 0 })),
            "turn-2",
        )
        .expect("unsized usage update maps");
        assert!(matches!(
            unsized_update.first(),
            Some(ProviderEvent::ContextUsage {
                used: 12,
                size: None,
                ..
            })
        ));

        // Without `used`, there is nothing a context meter can show.
        let empty = session_update_events(
            ProviderDriverKind::AcpLocal,
            &usage_update(json!({ "sessionUpdate": "usage_update", "size": 200_000 })),
            "turn-3",
        )
        .expect("empty usage update maps");
        assert!(empty.is_empty());
    }

    #[test]
    fn advertised_models_carry_live_limits_and_prompt_usage_keeps_reasoning() {
        let models = models_from(&json!({
            "models": {
                "currentModelId": "gemini-4-neon",
                "availableModels": [
                    {
                        "modelId": "gemini-4-neon",
                        "name": "Gemini 4 Neon",
                        "contextWindow": 1_048_576,
                        "maxOutputTokens": 65_536
                    },
                    { "modelId": "plain" }
                ]
            }
        }));
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].context_window, Some(1_048_576));
        assert_eq!(models[0].max_output_tokens, Some(65_536));
        assert_eq!(models[1].context_window, None);

        let usage = token_usage_from(&json!({
            "usage": { "inputTokens": 3, "outputTokens": 4, "thoughtTokens": 2 }
        }))
        .expect("usage");
        assert_eq!(usage.reasoning_tokens, Some(2));
    }
}
