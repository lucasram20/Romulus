//! MCP Streamable HTTP: the one `/mcp` endpoint, served by `axum` 0.8.
//!
//! A POST carries one JSON-RPC frame and answers with JSON, plus an `Mcp-Session-Id` header the
//! client echoes afterwards; an unknown session is a 404 the client recovers from with a fresh
//! `initialize`. A GET opens the SSE stream the spec allows, and a DELETE closes the session.
//!
//! Romulus has no server-initiated MCP messages, so the SSE stream reports it is connected and
//! ends: a client that expects to stay subscribed simply reconnects, and no frame is ever
//! invented to keep a socket warm.

use std::{collections::HashMap, sync::Arc};

use axum::{
    Json, Router,
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use chrono::{DateTime, Utc};
use rom_protocol::scopes::AuthEnvironmentScope;
use serde_json::Value;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::{
    error::{McpError, McpResult},
    protocol::{JsonRpcResponse, MCP_PROTOCOL_VERSION, McpCallerContext},
    server::McpServer,
};

/// The path the Streamable HTTP transport lives at.
pub const MCP_ENDPOINT: &str = "/mcp";

/// The header that binds a request to an initialized session.
pub const MCP_SESSION_HEADER: &str = "mcp-session-id";

/// The largest request body the endpoint accepts, in bytes.
pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

/// What a freshly opened SSE stream says before it closes.
const SSE_PREAMBLE: &str = ": romulus mcp stream connected\n\nretry: 3000\n\n";

/// Decides which scopes a caller's credential carries.
///
/// `rom-mcp` never verifies a token itself: `rom-server` owns credentials, so it supplies the
/// resolver that maps a verified grant onto [`McpCallerContext`].
pub trait McpScopeResolver: Send + Sync {
    /// Resolves the `Authorization` header value into a caller context.
    fn resolve(&self, authorization: Option<&str>) -> McpResult<McpCallerContext>;
}

/// Grants every scope, for an in-process or loopback caller that already authenticated.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalFullAccessResolver;

impl LocalFullAccessResolver {
    /// The one useful value of this type.
    pub fn new() -> Self {
        Self
    }
}

impl McpScopeResolver for LocalFullAccessResolver {
    fn resolve(&self, _authorization: Option<&str>) -> McpResult<McpCallerContext> {
        Ok(McpCallerContext::grant_all())
    }
}

/// Maps bearer tokens onto the scopes the environment granted them.
#[derive(Debug, Clone, Default)]
pub struct BearerScopeResolver {
    grants: HashMap<String, Vec<AuthEnvironmentScope>>,
}

impl BearerScopeResolver {
    /// A resolver with no tokens yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Grants `scopes` to `token`, replacing any earlier grant for it.
    pub fn with_grant<I>(mut self, token: impl Into<String>, scopes: I) -> Self
    where
        I: IntoIterator<Item = AuthEnvironmentScope>,
    {
        self.grants
            .insert(token.into(), scopes.into_iter().collect());
        self
    }
}

impl McpScopeResolver for BearerScopeResolver {
    fn resolve(&self, authorization: Option<&str>) -> McpResult<McpCallerContext> {
        let header = authorization.ok_or_else(|| {
            McpError::unauthorized("an `Authorization: Bearer <token>` header is required")
        })?;
        let token = header
            .strip_prefix("Bearer ")
            .or_else(|| header.strip_prefix("bearer "))
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .ok_or_else(|| {
                McpError::unauthorized("the `Authorization` header must use the Bearer scheme")
            })?;
        let scopes = self.grants.get(token).ok_or_else(|| {
            McpError::unauthorized("the bearer token is not authorized on this environment")
        })?;
        Ok(McpCallerContext::with_scopes(scopes.iter().copied()))
    }
}

/// One initialized MCP session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRecord {
    /// The id the client echoes in `Mcp-Session-Id`.
    pub id: String,
    /// The protocol revision agreed during `initialize`.
    pub protocol_version: String,
    /// When the session was opened.
    pub created_at: DateTime<Utc>,
}

/// The sessions this endpoint has opened and not yet closed.
#[derive(Debug, Default)]
pub struct SessionStore {
    sessions: Mutex<HashMap<String, SessionRecord>>,
}

impl SessionStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens one session for `protocol_version`.
    pub async fn create(&self, protocol_version: impl Into<String>) -> SessionRecord {
        let record = SessionRecord {
            id: Uuid::new_v4().to_string(),
            protocol_version: protocol_version.into(),
            created_at: Utc::now(),
        };
        self.sessions
            .lock()
            .await
            .insert(record.id.clone(), record.clone());
        record
    }

    /// The session named `session_id`, if it is still open.
    pub async fn get(&self, session_id: &str) -> Option<SessionRecord> {
        self.sessions.lock().await.get(session_id).cloned()
    }

    /// Closes `session_id`, answering whether it was open.
    pub async fn close(&self, session_id: &str) -> bool {
        self.sessions.lock().await.remove(session_id).is_some()
    }

    /// The number of open sessions.
    pub async fn len(&self) -> usize {
        self.sessions.lock().await.len()
    }

    /// Whether no session is open.
    pub async fn is_empty(&self) -> bool {
        self.sessions.lock().await.is_empty()
    }
}

/// Everything the `/mcp` handlers need.
#[derive(Clone)]
pub struct McpHttpState {
    server: Arc<McpServer>,
    sessions: Arc<SessionStore>,
    scopes: Arc<dyn McpScopeResolver>,
}

impl McpHttpState {
    /// Builds state over a fresh session store.
    pub fn new(server: Arc<McpServer>, scopes: Arc<dyn McpScopeResolver>) -> Self {
        Self {
            server,
            sessions: Arc::new(SessionStore::new()),
            scopes,
        }
    }

    /// Builds state over an existing session store.
    pub fn with_sessions(
        server: Arc<McpServer>,
        scopes: Arc<dyn McpScopeResolver>,
        sessions: Arc<SessionStore>,
    ) -> Self {
        Self {
            server,
            sessions,
            scopes,
        }
    }

    /// The server this state routes against.
    pub fn server(&self) -> &Arc<McpServer> {
        &self.server
    }

    /// The session store this state shares.
    pub fn sessions(&self) -> &Arc<SessionStore> {
        &self.sessions
    }
}

impl std::fmt::Debug for McpHttpState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpHttpState")
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

/// The `/mcp` router: POST for frames, GET for the SSE stream, DELETE to close a session.
pub fn router(state: McpHttpState) -> Router {
    Router::new()
        .route(MCP_ENDPOINT, post(rpc_post).get(rpc_get).delete(rpc_delete))
        .with_state(state)
}

/// Serves the `/mcp` router on `listener` until the task is cancelled.
pub async fn serve(listener: tokio::net::TcpListener, state: McpHttpState) -> McpResult<()> {
    axum::serve(listener, router(state))
        .await
        .map_err(|error| McpError::transport(error.to_string()))
}

/// POST: one JSON-RPC frame in, one response out.
async fn rpc_post(State(state): State<McpHttpState>, headers: HeaderMap, body: Body) -> Response {
    let bytes = match axum::body::to_bytes(body, MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(error) => {
            return json_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                &error_payload(&McpError::transport(error.to_string())),
            );
        }
    };

    let value: Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(error) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                &error_payload(&McpError::Parse(error)),
            );
        }
    };

    let mut caller = match state.scopes.resolve(authorization(&headers)) {
        Ok(caller) => caller,
        Err(error) => {
            return json_response(StatusCode::UNAUTHORIZED, &error_payload(&error));
        }
    };

    let method = value
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut issued_session: Option<String> = None;

    if method == "initialize" {
        let requested = value
            .get("params")
            .and_then(|params| params.get("protocolVersion"))
            .and_then(Value::as_str)
            .unwrap_or(MCP_PROTOCOL_VERSION);
        let record = state.sessions.create(requested).await;
        issued_session = Some(record.id.clone());
        caller = caller.with_session(record.id);
    } else if let Some(session_id) = header_str(&headers, MCP_SESSION_HEADER) {
        if state.sessions.get(session_id).await.is_none() {
            return json_response(
                StatusCode::NOT_FOUND,
                &error_payload(&McpError::UnknownSession {
                    session_id: session_id.to_owned(),
                }),
            );
        }
        issued_session = Some(session_id.to_owned());
        caller = caller.with_session(session_id);
    }

    match state.server.handle_value(value, &caller).await {
        Some(response) => {
            let mut http = json_response(StatusCode::OK, &response);
            if let Some(session_id) = issued_session.as_deref() {
                set_session_header(&mut http, session_id);
            }
            http
        }
        None => {
            let mut http = StatusCode::ACCEPTED.into_response();
            if let Some(session_id) = issued_session.as_deref() {
                set_session_header(&mut http, session_id);
            }
            http
        }
    }
}

/// GET: the SSE stream this endpoint offers.
async fn rpc_get(State(state): State<McpHttpState>, headers: HeaderMap) -> Response {
    if let Err(error) = state.scopes.resolve(authorization(&headers)) {
        return json_response(StatusCode::UNAUTHORIZED, &error_payload(&error));
    }
    if let Some(session_id) = header_str(&headers, MCP_SESSION_HEADER)
        && state.sessions.get(session_id).await.is_none()
    {
        return json_response(
            StatusCode::NOT_FOUND,
            &error_payload(&McpError::UnknownSession {
                session_id: session_id.to_owned(),
            }),
        );
    }

    match Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::CONNECTION, "keep-alive")
        .body(Body::from(SSE_PREAMBLE.to_owned()))
    {
        Ok(response) => response,
        Err(error) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &error_payload(&McpError::transport(error.to_string())),
        ),
    }
}

/// DELETE: close the session the header names.
async fn rpc_delete(State(state): State<McpHttpState>, headers: HeaderMap) -> Response {
    if let Err(error) = state.scopes.resolve(authorization(&headers)) {
        return json_response(StatusCode::UNAUTHORIZED, &error_payload(&error));
    }
    let Some(session_id) = header_str(&headers, MCP_SESSION_HEADER) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            &error_payload(&McpError::invalid_request(
                "a DELETE must name the session in the `Mcp-Session-Id` header",
            )),
        );
    };
    if state.sessions.close(session_id).await {
        return StatusCode::NO_CONTENT.into_response();
    }
    json_response(
        StatusCode::NOT_FOUND,
        &error_payload(&McpError::UnknownSession {
            session_id: session_id.to_owned(),
        }),
    )
}

/// The `Authorization` header value, when it is valid UTF-8.
fn authorization(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
}

/// One named header value, when it is valid UTF-8.
fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

/// A JSON body with an explicit status.
fn json_response(status: StatusCode, value: &Value) -> Response {
    let mut response = Json(value).into_response();
    *response.status_mut() = status;
    response
}

/// A JSON-RPC error body, used when the transport itself refuses a request.
fn error_payload(error: &McpError) -> Value {
    JsonRpcResponse::error(Value::Null, error).to_value()
}

/// Echoes the session id without panicking on a malformed one.
fn set_session_header(response: &mut Response, session_id: &str) {
    let Ok(name) = HeaderName::from_bytes(MCP_SESSION_HEADER.as_bytes()) else {
        return;
    };
    let Ok(value) = HeaderValue::from_str(session_id) else {
        return;
    };
    response.headers_mut().insert(name, value);
}
