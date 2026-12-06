//! OpenCode driver: talks to a locally running `opencode serve` instance over HTTP
//! and Server-Sent Events, with `reqwest` + rustls (no OpenSSL, no Node SDK).

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::adapter::{
    ExternalSessionSummary, PermissionDecision, ProviderAdapter, ProviderCapabilities,
    ProviderDescriptor, ProviderDriverKind, ProviderEvent, ProviderModelInfo,
    ProviderSessionHandle, RuntimeMode, SessionStartRequest, TurnRequest,
};
use crate::error::{ProviderError, ProviderResult};

use super::process::{
    BinaryResolver, OPTION_BASE_URL, json_string, json_string_at, option_value, process_error,
    protocol_error, read_version, str_args,
};

const OPENCODE_KIND: ProviderDriverKind = ProviderDriverKind::OpenCode;
const DEFAULT_BASE_URL: &str = "http://127.0.0.1:4096";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const STATUS_CHECK_TIMEOUT: Duration = Duration::from_secs(5);
const TURN_TIMEOUT: Duration = Duration::from_secs(600);

/// Construction options for the OpenCode driver.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpencodeConfig {
    /// Explicit `opencode` executable path (bypasses PATH lookup).
    pub binary_path: Option<PathBuf>,
    /// Server base URL; defaults to `http://127.0.0.1:4096`.
    pub base_url: Option<String>,
    /// Extra CLI arguments for the `opencode serve` bootstrap command.
    pub launch_args: Vec<String>,
}

impl OpencodeConfig {
    /// Pins an explicit executable path.
    pub fn with_binary_path(mut self, path: PathBuf) -> Self {
        self.binary_path = Some(path);
        self
    }

    /// Points the driver at a specific server URL.
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = Some(base_url.into());
        self
    }

    /// Appends extra CLI arguments for the server bootstrap command.
    pub fn with_launch_args(mut self, launch_args: Vec<String>) -> Self {
        self.launch_args = launch_args;
        self
    }
}

fn trim_base_url(base_url: &str) -> String {
    base_url.trim().trim_end_matches('/').to_string()
}

/// Builds the `opencode serve` bootstrap argument list.
pub fn build_opencode_serve_args(port: u16, launch_args: &[String]) -> Vec<String> {
    let mut args = str_args(&["serve", "--port"]);
    args.push(port.to_string());
    args.extend_from_slice(launch_args);
    args
}

/// Builds the `opencode run` CLI argument list for one prompt.
pub fn build_opencode_run_args(
    prompt: &str,
    model: Option<&str>,
    session: Option<&str>,
    launch_args: &[String],
) -> Vec<String> {
    let mut args = str_args(&["run", "--print-logs"]);
    if let Some(model) = model.filter(|model| !model.trim().is_empty()) {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    if let Some(session) = session {
        args.push("--session".to_string());
        args.push(session.to_string());
    }
    args.extend_from_slice(launch_args);
    args.push(prompt.to_string());
    args
}

/// One decoded Server-Sent Event.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SseEvent {
    /// Value of the `event:` field, when present.
    pub event: Option<String>,
    /// Joined `data:` payload.
    pub data: String,
}

impl SseEvent {
    /// Parses the payload as JSON, returning `None` for non-JSON keep-alives.
    pub fn json(&self) -> Option<Value> {
        serde_json::from_str::<Value>(&self.data).ok()
    }
}

/// Incremental Server-Sent Events decoder.
#[derive(Debug, Default)]
pub struct SseDecoder {
    buffer: String,
    event: Option<String>,
    data: Vec<String>,
}

impl SseDecoder {
    /// Creates an empty decoder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one text chunk and returns every event it completed.
    pub fn feed(&mut self, chunk: &str) -> Vec<SseEvent> {
        let mut events = Vec::new();
        self.buffer.push_str(chunk);
        while let Some(index) = self.buffer.find('\n') {
            let line: String = self.buffer.drain(..=index).collect();
            let trimmed = line.trim_end_matches(['\n', '\r']).to_string();
            self.consume(&trimmed, &mut events);
        }
        events
    }

    /// Flushes a trailing event that never received its blank terminator.
    pub fn flush(&mut self) -> Vec<SseEvent> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let pending = self.buffer.clone();
            self.buffer.clear();
            for line in pending.split('\n') {
                let trimmed = line.trim_end_matches(['\r']).to_string();
                self.consume(&trimmed, &mut events);
            }
        }
        self.dispatch(&mut events);
        events
    }

    fn consume(&mut self, line: &str, events: &mut Vec<SseEvent>) {
        if line.is_empty() {
            self.dispatch(events);
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = Some(value.to_string()),
            "data" => self.data.push(value.to_string()),
            _ => {}
        }
    }

    fn dispatch(&mut self, events: &mut Vec<SseEvent>) {
        if self.data.is_empty() && self.event.is_none() {
            return;
        }
        events.push(SseEvent {
            event: self.event.take(),
            data: self.data.join("\n"),
        });
        self.data.clear();
    }
}

fn permission_action(properties: &Value) -> String {
    json_string(properties, "title")
        .or_else(|| json_string_at(properties, &["metadata", "tool"]))
        .unwrap_or_else(|| "tool_call".to_string())
}

/// Maps one OpenCode server event into normalized provider events.
pub fn opencode_event(frame: &Value, turn_id: &str) -> Vec<ProviderEvent> {
    let event_type = json_string(frame, "type").unwrap_or_default();
    let properties = frame.get("properties").cloned().unwrap_or(Value::Null);
    match event_type.as_str() {
        "message.part.updated" => {
            let Some(part) = properties.get("part") else {
                return Vec::new();
            };
            match json_string(part, "type").unwrap_or_default().as_str() {
                "text" => match json_string(part, "text") {
                    Some(text) => vec![ProviderEvent::TextDelta {
                        turn_id: turn_id.to_string(),
                        text,
                    }],
                    None => Vec::new(),
                },
                "reasoning" => match json_string(part, "text") {
                    Some(text) => vec![ProviderEvent::ThinkingDelta {
                        turn_id: turn_id.to_string(),
                        text,
                    }],
                    None => Vec::new(),
                },
                "tool" => {
                    let call_id = json_string(part, "callID")
                        .or_else(|| json_string(part, "id"))
                        .unwrap_or_default();
                    let state = part.get("state").cloned().unwrap_or(Value::Null);
                    let status = json_string(&state, "status").unwrap_or_default();
                    let tool_name = json_string(part, "tool").unwrap_or_default();
                    if status == "completed" || status == "error" {
                        return vec![ProviderEvent::ToolCallCompleted {
                            turn_id: turn_id.to_string(),
                            call_id,
                            success: status == "completed",
                            output: state.get("output").cloned().unwrap_or(state),
                        }];
                    }
                    vec![ProviderEvent::ToolCallStarted {
                        turn_id: turn_id.to_string(),
                        call_id,
                        tool_name,
                        arguments: state.get("input").cloned().unwrap_or(Value::Null),
                    }]
                }
                _ => Vec::new(),
            }
        }
        "permission.asked" | "permission.updated" => vec![ProviderEvent::PermissionRequested {
            turn_id: turn_id.to_string(),
            request_id: json_string(&properties, "id")
                .or_else(|| json_string(&properties, "permissionID"))
                .unwrap_or_default(),
            action: permission_action(&properties),
            summary: json_string(&properties, "reason"),
            details: properties,
        }],
        "session.idle" | "session.completed" => vec![ProviderEvent::TurnCompleted {
            turn_id: turn_id.to_string(),
            stop_reason: Some("stop".to_string()),
            usage: None,
        }],
        "session.error" => {
            let message = json_string_at(&properties, &["error", "message"])
                .or_else(|| json_string(&properties, "message"))
                .unwrap_or_else(|| "opencode reported a session error".to_string());
            vec![ProviderEvent::TurnFailed {
                turn_id: turn_id.to_string(),
                message,
                recoverable: false,
            }]
        }
        other => {
            tracing::debug!(
                target: "rom_providers::drivers::opencode",
                "ignoring opencode event {other}"
            );
            Vec::new()
        }
    }
}

fn is_terminal(event: &ProviderEvent) -> bool {
    matches!(
        event,
        ProviderEvent::TurnCompleted { .. }
            | ProviderEvent::TurnFailed { .. }
            | ProviderEvent::TurnInterrupted { .. }
    )
}

struct OpencodeSession {
    handle: ProviderSessionHandle,
    external_session_id: Option<String>,
}

/// Direct native OpenCode driver (HTTP + SSE).
pub struct OpencodeDriver {
    provider_instance_id: String,
    config: OpencodeConfig,
    resolver: BinaryResolver,
    client: Option<reqwest::Client>,
    sessions: Mutex<HashMap<String, OpencodeSession>>,
}

impl OpencodeDriver {
    /// Creates a driver with the default local server URL.
    pub fn new(provider_instance_id: impl Into<String>) -> Self {
        Self::with_config(provider_instance_id, OpencodeConfig::default())
    }

    /// Creates a driver from explicit configuration.
    pub fn with_config(provider_instance_id: impl Into<String>, config: OpencodeConfig) -> Self {
        let mut resolver = BinaryResolver::new("opencode");
        if let Some(path) = config.binary_path.clone() {
            resolver = resolver.with_explicit_path(path);
        }
        let client = reqwest::Client::builder().build().ok();
        Self {
            provider_instance_id: provider_instance_id.into(),
            config,
            resolver,
            client,
            sessions: Mutex::new(HashMap::new()),
        }
    }

    fn base_url(&self, options: &BTreeMap<String, String>) -> String {
        option_value(options, OPTION_BASE_URL)
            .or_else(|| self.config.base_url.clone())
            .map_or_else(|| DEFAULT_BASE_URL.to_string(), |url| trim_base_url(&url))
    }

    fn client(&self) -> ProviderResult<&reqwest::Client> {
        self.client.as_ref().ok_or_else(|| {
            process_error(
                OPENCODE_KIND,
                "the HTTP client for opencode could not be constructed",
            )
        })
    }

    fn external_session_id(session: &OpencodeSession) -> ProviderResult<String> {
        session.external_session_id.clone().ok_or_else(|| {
            protocol_error(OPENCODE_KIND, "opencode session has no server session id")
        })
    }

    async fn abort_remote_session(&self, base_url: &str, external_session_id: &str) {
        let Some(client) = self.client.as_ref() else {
            return;
        };
        if let Err(error) = client
            .post(format!("{base_url}/session/{external_session_id}/abort"))
            .timeout(STATUS_CHECK_TIMEOUT)
            .send()
            .await
        {
            tracing::debug!(
                target: "rom_providers::drivers::opencode",
                "failed to abort opencode session {external_session_id}: {error}"
            );
        }
    }

    /// Probes `/session/status` to determine whether an OpenCode command is still running.
    async fn check_session_active(
        &self,
        base_url: &str,
        external_session_id: &str,
    ) -> ProviderResult<bool> {
        let client = self.client()?;
        let response = client
            .get(format!("{base_url}/session/status"))
            .timeout(STATUS_CHECK_TIMEOUT)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(protocol_error(
                OPENCODE_KIND,
                format!(
                    "opencode status check returned status {}",
                    response.status().as_u16()
                ),
            ));
        }
        let body = response.json::<Value>().await?;
        Ok(body
            .as_object()
            .is_some_and(|map| map.contains_key(external_session_id)))
    }
}

#[async_trait]
impl ProviderAdapter for OpencodeDriver {
    fn provider_instance_id(&self) -> &str {
        &self.provider_instance_id
    }

    fn driver_kind(&self) -> ProviderDriverKind {
        OPENCODE_KIND
    }

    async fn probe(&self) -> ProviderResult<ProviderDescriptor> {
        let mut descriptor = ProviderDescriptor {
            provider_instance_id: self.provider_instance_id.clone(),
            driver_kind: OPENCODE_KIND,
            display_name: "OpenCode".to_string(),
            available: false,
            executable_path: None,
            version: None,
            capabilities: ProviderCapabilities {
                streaming: true,
                tool_calls: true,
                mcp_stdio_bridge: false,
                session_resume: true,
                session_list: true,
                slash_commands: true,
                permission_arbitration: true,
                images: true,
                supports_acp_v2: false,
            },
            runtime_modes: vec![
                RuntimeMode::ApprovalRequired,
                RuntimeMode::AutoAcceptEdits,
                RuntimeMode::Auto,
                RuntimeMode::FullAccess,
            ],
            models: vec![ProviderModelInfo {
                id: "default".to_string(),
                label: Some("OpenCode default".to_string()),
                options: Vec::new(),
                supports_images: true,
                supports_streaming: true,
                ..ProviderModelInfo::default()
            }],
            constraints: vec![
                "requires a running `opencode serve` HTTP endpoint (set `baseUrl`)".to_string(),
            ],
        };
        if let Ok(path) = self.resolver.resolve() {
            descriptor.version =
                read_version(OPENCODE_KIND, &path, &str_args(&["--version"])).await;
            descriptor.executable_path = Some(path);
            descriptor.available = true;
        } else {
            descriptor
                .constraints
                .push("unavailable: no `opencode` executable found on PATH".to_string());
        }
        let base_url = self.base_url(&BTreeMap::new());
        if let Some(client) = self.client.as_ref() {
            let url = format!("{base_url}/config");
            let probe_timeout = Duration::from_millis(600);
            match client.get(&url).timeout(probe_timeout).send().await {
                Ok(response) if response.status().is_success() => {
                    descriptor.available = true;
                }
                Ok(response) => {
                    descriptor.constraints.push(format!(
                        "server at {base_url} answered {}",
                        response.status().as_u16()
                    ));
                }
                Err(error) => {
                    descriptor
                        .constraints
                        .push(format!("server at {base_url} is unreachable: {error}"));
                }
            }
        }
        Ok(descriptor)
    }

    async fn start_session(
        &self,
        request: SessionStartRequest,
        events: tokio::sync::mpsc::Sender<ProviderEvent>,
    ) -> ProviderResult<ProviderSessionHandle> {
        let base_url = self.base_url(&request.options);
        let client = self.client()?;
        let response = client
            .post(format!("{base_url}/session"))
            .timeout(REQUEST_TIMEOUT)
            .json(&json!({ "title": request.thread_id }))
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(ProviderError::Unavailable {
                provider: OPENCODE_KIND.as_str().to_string(),
                reason: format!(
                    "opencode server rejected the session request with status {}",
                    response.status().as_u16()
                ),
            });
        }
        let body = response.json::<Value>().await?;
        let external_session_id =
            json_string(&body, "id").or_else(|| json_string_at(&body, &["session", "id"]));
        let handle = ProviderSessionHandle {
            session_id: request.session_id.clone(),
            provider_instance_id: self.provider_instance_id.clone(),
            external_session_id: external_session_id.clone(),
            active_model: request.model.clone(),
        };
        self.sessions.lock().await.insert(
            request.session_id.clone(),
            OpencodeSession {
                handle: handle.clone(),
                external_session_id,
            },
        );
        let _sent = events
            .send(ProviderEvent::SessionStarted {
                session_id: request.session_id,
                external_session_id: handle.external_session_id.clone(),
                protocol_version: None,
            })
            .await;
        Ok(handle)
    }

    async fn run_turn(
        &self,
        request: TurnRequest,
        events: tokio::sync::mpsc::Sender<ProviderEvent>,
    ) -> ProviderResult<()> {
        let (base_url, session_id, external_session_id) = {
            let guard = self.sessions.lock().await;
            let session = guard
                .get(&request.session_id)
                .ok_or_else(|| ProviderError::SessionNotFound(request.session_id.clone()))?;
            let external = Self::external_session_id(session)?;
            (
                self.base_url(&request.options),
                session.handle.session_id.clone(),
                external,
            )
        };
        let client = self.client()?;
        let turn_id = request.turn_id.clone();
        let sent = events
            .send(ProviderEvent::TurnStarted {
                turn_id: turn_id.clone(),
                model: request.model.clone(),
            })
            .await;
        if sent.is_err() {
            return Ok(());
        }
        let mut payload = json!({
            "parts": [{ "type": "text", "text": request.prompt }],
        });
        let selected_model = request
            .model
            .as_deref()
            .filter(|model| !model.trim().is_empty())
            .map(ToString::to_string);
        if let (Some(model), Some(object)) = (selected_model, payload.as_object_mut()) {
            object.insert(
                "model".to_string(),
                json!({ "providerID": "opencode", "modelID": model }),
            );
        }
        let response = client
            .post(format!("{base_url}/session/{external_session_id}/message"))
            .header("accept", "text/event-stream")
            .json(&payload)
            .send()
            .await?;
        if !response.status().is_success() {
            let message = format!(
                "opencode server rejected the prompt with status {}",
                response.status().as_u16()
            );
            let _failed = events
                .send(ProviderEvent::TurnFailed {
                    turn_id,
                    message: message.clone(),
                    recoverable: true,
                })
                .await;
            return Err(protocol_error(OPENCODE_KIND, message));
        }
        let mut decoder = SseDecoder::new();
        let mut stream = response.bytes_stream();
        let deadline = tokio::time::Instant::now() + TURN_TIMEOUT;
        loop {
            let next = tokio::time::timeout_at(deadline, stream.next()).await;
            let chunk = match next {
                Ok(Some(Ok(chunk))) => chunk,
                Ok(Some(Err(error))) => {
                    self.abort_remote_session(&base_url, &external_session_id)
                        .await;
                    let _failed = events
                        .send(ProviderEvent::TurnFailed {
                            turn_id,
                            message: format!("opencode event stream failed: {error}"),
                            recoverable: false,
                        })
                        .await;
                    return Err(ProviderError::Http(error));
                }
                Ok(None) => break,
                Err(_elapsed) => {
                    self.abort_remote_session(&base_url, &external_session_id)
                        .await;
                    let message = format!("opencode turn {session_id} exceeded the turn timeout");
                    let _failed = events
                        .send(ProviderEvent::TurnFailed {
                            turn_id,
                            message: message.clone(),
                            recoverable: false,
                        })
                        .await;
                    return Err(ProviderError::Timeout(message));
                }
            };
            let text = String::from_utf8_lossy(&chunk);
            for frame in decoder.feed(&text) {
                let Some(value) = frame.json() else {
                    continue;
                };
                for event in opencode_event(&value, &turn_id) {
                    let finished = is_terminal(&event);
                    if events.send(event).await.is_err() {
                        return Ok(());
                    }
                    if finished {
                        return Ok(());
                    }
                }
            }
        }
        let failure_message = match self
            .check_session_active(&base_url, &external_session_id)
            .await
        {
            Ok(false) => "opencode closed the event stream without a terminal event".to_string(),
            Ok(true) => {
                self.abort_remote_session(&base_url, &external_session_id)
                    .await;
                "opencode closed the event stream while the command was still running".to_string()
            }
            Err(error) => {
                tracing::warn!(
                    target: "rom_providers::drivers::opencode",
                    "could not verify opencode command status after stream close: {error}"
                );
                self.abort_remote_session(&base_url, &external_session_id)
                    .await;
                "Romulus couldn't confirm how the OpenCode command ended.".to_string()
            }
        };
        let _failed = events
            .send(ProviderEvent::TurnFailed {
                turn_id,
                message: failure_message,
                recoverable: false,
            })
            .await;
        Ok(())
    }

    async fn respond_permission(
        &self,
        session_id: &str,
        decision: PermissionDecision,
    ) -> ProviderResult<()> {
        let (base_url, external_session_id) = {
            let guard = self.sessions.lock().await;
            let session = guard
                .get(session_id)
                .ok_or_else(|| ProviderError::SessionNotFound(session_id.to_string()))?;
            (
                self.base_url(&BTreeMap::new()),
                Self::external_session_id(session)?,
            )
        };
        let client = self.client()?;
        let response = client
            .post(format!(
                "{base_url}/session/{external_session_id}/permissions/{}",
                decision.request_id
            ))
            .timeout(REQUEST_TIMEOUT)
            .json(&json!({ "response": if decision.allow { "once" } else { "reject" } }))
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(ProviderError::PermissionDenied {
                provider: OPENCODE_KIND.as_str().to_string(),
                message: format!(
                    "opencode rejected the permission response with status {}",
                    response.status().as_u16()
                ),
            });
        }
        Ok(())
    }

    async fn interrupt_turn(&self, session_id: &str, _turn_id: &str) -> ProviderResult<()> {
        let (base_url, external_session_id) = {
            let guard = self.sessions.lock().await;
            let session = guard
                .get(session_id)
                .ok_or_else(|| ProviderError::SessionNotFound(session_id.to_string()))?;
            (
                self.base_url(&BTreeMap::new()),
                Self::external_session_id(session)?,
            )
        };
        let client = self.client()?;
        let _response = client
            .post(format!("{base_url}/session/{external_session_id}/abort"))
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        Ok(())
    }

    async fn close_session(&self, session_id: &str) -> ProviderResult<()> {
        let removed = self.sessions.lock().await.remove(session_id);
        let Some(session) = removed else {
            return Err(ProviderError::SessionNotFound(session_id.to_string()));
        };
        if let (Some(client), Some(external)) = (self.client.as_ref(), session.external_session_id)
        {
            let base_url = self.base_url(&BTreeMap::new());
            if let Err(error) = client
                .delete(format!("{base_url}/session/{external}"))
                .timeout(REQUEST_TIMEOUT)
                .send()
                .await
            {
                tracing::debug!(
                    target: "rom_providers::drivers::opencode",
                    "failed to close the server session: {error}"
                );
            }
        }
        Ok(())
    }

    async fn list_sessions(
        &self,
        _cwd: Option<&PathBuf>,
    ) -> ProviderResult<Vec<ExternalSessionSummary>> {
        let Some(client) = self.client.as_ref() else {
            return Ok(Vec::new());
        };
        let base_url = self.base_url(&BTreeMap::new());
        let response = client
            .get(format!("{base_url}/session"))
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        if !response.status().is_success() {
            return Ok(Vec::new());
        }
        let body = response.json::<Value>().await?;
        let entries = match body.as_array() {
            Some(entries) => entries,
            None => return Ok(Vec::new()),
        };
        Ok(entries
            .iter()
            .filter_map(|entry| {
                let external_session_id = json_string(entry, "id")?;
                Some(ExternalSessionSummary {
                    external_session_id,
                    title: json_string(entry, "title"),
                    cwd: json_string(entry, "directory").map(PathBuf::from),
                    updated_at: json_string(entry, "time"),
                })
            })
            .collect())
    }
}

/// Reads the raw text frame of an SSE event, exposed for protocol tests.
pub fn opencode_sse_frames(payload: &str) -> Vec<Value> {
    let mut decoder = SseDecoder::new();
    let mut events = decoder.feed(payload);
    events.extend(decoder.flush());
    events
        .iter()
        .filter_map(SseEvent::json)
        .collect::<Vec<Value>>()
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn opencode_aborts_and_fails_visibly_when_status_check_fails() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/session"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "ses_fail" })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/session/ses_fail/message"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(
                        "data: {\"type\":\"message.part.updated\",\"properties\":{\"part\":{\"type\":\"text\",\"text\":\"working\"}}}\n\n",
                    ),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/session/status"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/session/ses_fail/abort"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "aborted": true })))
            .expect(1)
            .mount(&server)
            .await;

        let driver = OpencodeDriver::with_config(
            "opencode:status-fail",
            OpencodeConfig::default().with_base_url(server.uri()),
        );
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        driver
            .start_session(
                SessionStartRequest {
                    session_id: "s-1".to_string(),
                    thread_id: "t-1".to_string(),
                    cwd: PathBuf::from("/workspace"),
                    model: None,
                    runtime_mode: RuntimeMode::AutoAcceptEdits,
                    options: BTreeMap::new(),
                    env: BTreeMap::new(),
                    mcp_servers: Vec::new(),
                    resume_provider_session_id: None,
                },
                tx.clone(),
            )
            .await
            .expect("start session");
        driver
            .run_turn(
                TurnRequest {
                    session_id: "s-1".to_string(),
                    turn_id: "turn-1".to_string(),
                    prompt: "run check".to_string(),
                    model: None,
                    options: BTreeMap::new(),
                    attachments: Vec::new(),
                },
                tx,
            )
            .await
            .expect("run turn settles");

        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            events.push(event);
        }
        assert!(events.iter().any(|event| matches!(
            event,
            ProviderEvent::TurnFailed { message, .. }
                if message.contains("Romulus couldn't confirm how the OpenCode command ended.")
        )));
    }
}
