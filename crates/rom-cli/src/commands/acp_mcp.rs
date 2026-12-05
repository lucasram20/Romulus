//! Native `rom acp-mcp-bridge` and `rom acp-mcp-call` commands (zero Node.js).
//!
//! When `--server-url` (or `ROM_ACP_MCP_ENDPOINT` / `T3_ACP_MCP_ENDPOINT`) is configured, frames
//! are proxied over Streamable HTTP (`/mcp`) via `reqwest`. Otherwise, both commands dispatch
//! directly against an in-process `rom_mcp::McpServer` backed by `rom_server::RomServer::build_state`.

use std::sync::Arc;

use anyhow::{Context, Result, bail};
use rom_mcp::{
    AcpMcpStdioBridge, JSONRPC_VERSION, MAX_STDIO_FRAME_BYTES, MCP_ENDPOINT, MCP_PROTOCOL_VERSION,
    MCP_SESSION_HEADER, McpCallerContext,
};
use rom_server::{RomServer, ServerConfig};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::cli::{AcpMcpBridgeArgs, AcpMcpCallArgs};
use crate::context::{ResolvedCliConfig, non_empty_env};
use crate::output::CommandOutput;

const MCP_PROTOCOL_VERSION_HEADER: &str = "mcp-protocol-version";
const MCP_TOOL_EXPOSURE_HEADER: &str = "x-t3-mcp-tool-exposure";

/// Stateful HTTP Streamable MCP transport tracking session id and negotiated protocol version.
struct McpHttpSession<'a> {
    client: reqwest::Client,
    endpoint: &'a str,
    authorization: Option<&'a str>,
    tool_exposure: Option<&'a str>,
    session_id: Option<String>,
    protocol_version: Option<String>,
}

impl<'a> McpHttpSession<'a> {
    fn new(
        endpoint: &'a str,
        authorization: Option<&'a str>,
        tool_exposure: Option<&'a str>,
    ) -> Result<Self> {
        let client = reqwest::Client::builder()
            .build()
            .context("failed to build HTTP client for MCP transport")?;
        Ok(Self {
            client,
            endpoint,
            authorization,
            tool_exposure,
            session_id: None,
            protocol_version: None,
        })
    }

    async fn send(&mut self, payload: &Value) -> Result<Vec<Value>> {
        let mut request = self
            .client
            .post(self.endpoint)
            .header(
                reqwest::header::ACCEPT,
                "application/json, text/event-stream",
            )
            .json(payload);
        if let Some(auth) = self.authorization {
            request = request.header(reqwest::header::AUTHORIZATION, auth);
        }
        if let Some(sid) = self.session_id.as_deref() {
            request = request.header(MCP_SESSION_HEADER, sid);
        }
        if let Some(version) = self.protocol_version.as_deref() {
            request = request.header(MCP_PROTOCOL_VERSION_HEADER, version);
        }
        if let Some(exposure) = self.tool_exposure {
            request = request.header(MCP_TOOL_EXPOSURE_HEADER, exposure);
        }

        let response = request
            .send()
            .await
            .with_context(|| format!("failed to reach MCP endpoint {}", self.endpoint))?;

        if let Some(next_session) = response
            .headers()
            .get(MCP_SESSION_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
        {
            self.session_id = Some(next_session);
        }

        let status = response.status();
        if !status.is_success() {
            bail!(
                "Romulus MCP endpoint responded with HTTP {}",
                status.as_u16()
            );
        }

        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let body = response
            .text()
            .await
            .context("failed reading MCP response body")?;

        let payloads = parse_mcp_http_body(&content_type, &body);
        if let Some(next_version) = payloads.iter().find_map(|entry| {
            entry
                .get("result")
                .and_then(|result| result.get("protocolVersion"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        }) {
            self.protocol_version = Some(next_version);
        }

        Ok(payloads)
    }

    async fn close(&self) {
        if let Some(sid) = self.session_id.as_deref() {
            let mut req = self
                .client
                .delete(self.endpoint)
                .header(MCP_SESSION_HEADER, sid);
            if let Some(auth) = self.authorization {
                req = req.header(reqwest::header::AUTHORIZATION, auth);
            }
            let _ = req.send().await;
        }
    }
}

/// Runs `rom acp-mcp-bridge` over stdin/stdout until EOF.
pub async fn run_bridge(
    config: &ResolvedCliConfig,
    args: AcpMcpBridgeArgs,
) -> Result<CommandOutput> {
    let remote_endpoint = resolve_mcp_endpoint(args.server_url.as_deref());
    let authorization = resolve_mcp_authorization(args.authorization.as_deref());
    let tool_exposure = args
        .tool_exposure
        .or_else(|| non_empty_env("T3_ACP_MCP_TOOL_EXPOSURE"));

    if let Some(endpoint) = remote_endpoint {
        let answered = proxy_stdio_to_http(
            &endpoint,
            authorization.as_deref(),
            tool_exposure.as_deref(),
        )
        .await?;
        tracing::debug!(endpoint = %endpoint, answered, "acp-mcp-bridge proxy finished");
        return Ok(CommandOutput::text(String::new()));
    }

    let server_config = ServerConfig::in_state_dir(config.state_dir.clone());
    let state = RomServer::build_state(server_config)
        .context("failed to initialize in-process Romulus MCP server")?;
    let bridge = AcpMcpStdioBridge::new(Arc::clone(state.mcp_server()));
    let answered = bridge
        .serve_stdio()
        .await
        .context("in-process ACP MCP stdio bridge failed")?;
    tracing::debug!(answered, "in-process acp-mcp-bridge finished");
    Ok(CommandOutput::text(String::new()))
}

/// Runs one MCP tool call (`rom acp-mcp-call <tool> [arguments_json_or_dash]`).
pub async fn run_call(config: &ResolvedCliConfig, args: AcpMcpCallArgs) -> Result<CommandOutput> {
    let tool = args.tool.trim();
    if tool.is_empty() {
        bail!("tool name must not be empty");
    }

    let raw_arguments = match args.arguments.as_deref() {
        None => "{}".to_owned(),
        Some("-") => {
            let mut buffer = String::new();
            tokio::io::stdin()
                .read_to_string(&mut buffer)
                .await
                .context("failed to read JSON arguments from stdin")?;
            buffer
        }
        Some(inline) => inline.to_owned(),
    };

    let parsed_arguments: Value = serde_json::from_str(&raw_arguments)
        .context("acp-mcp-call arguments must be valid JSON")?;
    if !parsed_arguments.is_object() {
        bail!("acp-mcp-call arguments must be a JSON object");
    }

    let remote_endpoint = resolve_mcp_endpoint(args.server_url.as_deref());
    let authorization = resolve_mcp_authorization(args.authorization.as_deref());

    let result = if let Some(endpoint) = remote_endpoint {
        call_tool_over_http(&endpoint, authorization.as_deref(), tool, parsed_arguments).await?
    } else {
        let server_config = ServerConfig::in_state_dir(config.state_dir.clone());
        let state = RomServer::build_state(server_config)
            .context("failed to initialize in-process Romulus MCP server")?;
        call_tool_in_process(state.mcp_server(), tool, parsed_arguments).await?
    };

    let encoded = serde_json::to_string(&result)?;
    Ok(CommandOutput::with_json(encoded, result))
}

async fn call_tool_in_process(
    server: &rom_mcp::McpServer,
    tool: &str,
    arguments: Value,
) -> Result<Value> {
    let request = json!({
        "jsonrpc": JSONRPC_VERSION,
        "id": "rom-cli-call-1",
        "method": "tools/call",
        "params": {
            "name": tool,
            "arguments": arguments,
        }
    });
    let caller = McpCallerContext::grant_all().with_client_label("rom-cli");
    let Some(response) = server.handle_value(request, &caller).await else {
        bail!("in-process MCP server returned no response for `{tool}`");
    };
    if let Some(error) = response.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("MCP tool call failed");
        bail!("{message}");
    }
    response
        .get("result")
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("MCP response for `{tool}` was missing `result`"))
}

async fn call_tool_over_http(
    endpoint: &str,
    authorization: Option<&str>,
    tool: &str,
    arguments: Value,
) -> Result<Value> {
    let mut session = McpHttpSession::new(endpoint, authorization, None)?;

    let init_request = json!({
        "jsonrpc": JSONRPC_VERSION,
        "id": "rom-cli-init",
        "method": "initialize",
        "params": {
            "protocolVersion": MCP_PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {
                "name": "rom-cli",
                "version": env!("CARGO_PKG_VERSION"),
            }
        }
    });
    let init_payloads = session.send(&init_request).await?;
    if let Some(init_error) = init_payloads.iter().find_map(|entry| entry.get("error")) {
        session.close().await;
        bail!("MCP initialize failed: {init_error}");
    }

    let initialized_notification = json!({
        "jsonrpc": JSONRPC_VERSION,
        "method": "notifications/initialized",
    });
    let _ = session.send(&initialized_notification).await;

    let call_id = "rom-cli-call";
    let call_request = json!({
        "jsonrpc": JSONRPC_VERSION,
        "id": call_id,
        "method": "tools/call",
        "params": {
            "name": tool,
            "arguments": arguments,
        }
    });
    let call_outcome = session.send(&call_request).await;
    session.close().await;

    let payloads = call_outcome?;
    let envelope = payloads
        .into_iter()
        .find(|entry| entry.get("id").and_then(Value::as_str) == Some(call_id))
        .ok_or_else(|| anyhow::anyhow!("MCP endpoint returned no response for `{tool}`"))?;

    if let Some(error) = envelope.get("error") {
        bail!("MCP tool `{tool}` failed: {error}");
    }
    envelope
        .get("result")
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("MCP tool `{tool}` response lacked `result`"))
}

async fn proxy_stdio_to_http(
    endpoint: &str,
    authorization: Option<&str>,
    tool_exposure: Option<&str>,
) -> Result<usize> {
    let mut session = McpHttpSession::new(endpoint, authorization, tool_exposure)?;
    let mut reader = BufReader::new(tokio::io::stdin());
    let mut writer = tokio::io::stdout();
    let mut raw_line = Vec::new();
    let mut answered = 0_usize;

    loop {
        raw_line.clear();
        let bytes_read = reader
            .read_until(b'\n', &mut raw_line)
            .await
            .context("failed reading stdio frame")?;
        if bytes_read == 0 {
            break;
        }
        if raw_line.len() > MAX_STDIO_FRAME_BYTES {
            bail!("stdio frame exceeded {MAX_STDIO_FRAME_BYTES} bytes");
        }
        let trimmed = std::str::from_utf8(&raw_line)
            .context("stdio frame was not valid UTF-8")?
            .trim();
        if trimmed.is_empty() {
            continue;
        }

        let parsed: Value = match serde_json::from_str(trimmed) {
            Ok(value) => value,
            Err(_) => {
                let err_frame = json!({
                    "jsonrpc": JSONRPC_VERSION,
                    "id": Value::Null,
                    "error": { "code": -32700, "message": "Parse error" },
                });
                write_json_line(&mut writer, &err_frame).await?;
                answered += 1;
                continue;
            }
        };

        let request_id = parsed.get("id").cloned();
        match session.send(&parsed).await {
            Ok(payloads) => {
                for payload in payloads {
                    write_json_line(&mut writer, &payload).await?;
                    answered += 1;
                }
            }
            Err(error) => {
                if let Some(id) = request_id {
                    let err_frame = json!({
                        "jsonrpc": JSONRPC_VERSION,
                        "id": id,
                        "error": { "code": -32603, "message": error.to_string() },
                    });
                    write_json_line(&mut writer, &err_frame).await?;
                    answered += 1;
                }
            }
        }
    }

    session.close().await;
    Ok(answered)
}

fn parse_mcp_http_body(content_type: &str, body: &str) -> Vec<Value> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if content_type.contains("text/event-stream") {
        let mut results = Vec::new();
        for line in trimmed.lines() {
            if let Some(data) = line.strip_prefix("data:") {
                let candidate = data.trim();
                if candidate.is_empty() || candidate == "[DONE]" {
                    continue;
                }
                if let Ok(value) = serde_json::from_str::<Value>(candidate) {
                    push_payload_entries(value, &mut results);
                }
            }
        }
        return results;
    }

    let mut results = Vec::new();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        push_payload_entries(value, &mut results);
    }
    results
}

fn push_payload_entries(value: Value, out: &mut Vec<Value>) {
    match value {
        Value::Array(items) => out.extend(items),
        other => out.push(other),
    }
}

async fn write_json_line(writer: &mut tokio::io::Stdout, value: &Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

fn resolve_mcp_endpoint(explicit: Option<&str>) -> Option<String> {
    if let Some(raw) = explicit.map(str::trim).filter(|val| !val.is_empty()) {
        return Some(normalize_mcp_endpoint(raw));
    }
    non_empty_env("ROM_ACP_MCP_ENDPOINT")
        .or_else(|| non_empty_env("T3_ACP_MCP_ENDPOINT"))
        .map(|raw| normalize_mcp_endpoint(&raw))
}

fn normalize_mcp_endpoint(raw: &str) -> String {
    if let Ok(parsed) = url::Url::parse(raw)
        && matches!(parsed.path(), "" | "/")
    {
        return format!("{}{}", raw.trim_end_matches('/'), MCP_ENDPOINT);
    }
    raw.to_owned()
}

fn resolve_mcp_authorization(explicit: Option<&str>) -> Option<String> {
    explicit
        .map(str::trim)
        .filter(|val| !val.is_empty())
        .map(str::to_owned)
        .or_else(|| non_empty_env("ROM_ACP_MCP_AUTHORIZATION"))
        .or_else(|| non_empty_env("T3_ACP_MCP_AUTHORIZATION"))
}
