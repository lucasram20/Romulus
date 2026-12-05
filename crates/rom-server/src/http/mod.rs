//! HTTP router wiring all 60 `EnvironmentHttpApi` routes, `/ws`, `/mcp`, `/api/health`,
//! `/.well-known/t3/desktop-readiness`, `/api/assets`, `/api/attachments`, `/api/guest`,
//! `/api/links/thread/*`, local-only `/api/observability/v1/traces`, and static Astro `dist/`
//! hosting with single-origin security headers.

pub mod assets;
pub mod auth;
pub mod endpoints;
pub mod static_files;

use std::collections::HashMap;

use axum::Json;
use axum::Router;
use axum::extract::{Query, Request, State};
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_CREDENTIALS, ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS,
    ACCESS_CONTROL_ALLOW_ORIGIN, ACCESS_CONTROL_MAX_AGE, CACHE_CONTROL, CONTENT_SECURITY_POLICY,
    CONTENT_TYPE, ORIGIN, PRAGMA, VARY, WWW_AUTHENTICATE, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::Utc;
use rom_protocol::AuthEnvironmentScope;
use rom_protocol::catalog::HttpEndpointId;
use rom_protocol::http::{
    DpopFailureReason as WireDpopFailureReason, ENVIRONMENT_AUTH_INVALID_TAG,
    ENVIRONMENT_OPERATION_FORBIDDEN_TAG, ENVIRONMENT_REQUEST_INVALID_TAG,
    ENVIRONMENT_SCOPE_REQUIRED_TAG, EnvironmentAuthInvalidReason, EnvironmentHttpErrorCode,
    EnvironmentOperationForbiddenReason, EnvironmentRequestInvalidReason,
};
use rom_runtime::auth::iso8601;
use rom_runtime::traces::TraceEvent;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::ServerError;
use crate::state::ServerState;

/// Path proving a launched backend matches the desktop app that spawned it.
pub const DESKTOP_READINESS_PROOF_PATH: &str = "/.well-known/t3/desktop-readiness";

/// Query parameter carrying the desktop readiness challenge.
pub const DESKTOP_READINESS_CHALLENGE_PARAM: &str = "challenge";

/// Maximum accepted length of a desktop readiness challenge.
pub const DESKTOP_READINESS_CHALLENGE_MAX_LENGTH: usize = 128;

/// Local-only browser trace ingestion route (writes strictly to `server.trace.ndjson`).
pub const LOCAL_OBSERVABILITY_TRACES_PATH: &str = "/api/observability/v1/traces";

const CORS_ALLOWED_METHODS: &str = "GET, POST, PUT, PATCH, DELETE, OPTIONS";
const CORS_ALLOWED_HEADERS: &str =
    "authorization, b3, traceparent, content-type, dpop, x-t3-orchestration-protocol";
const DESKTOP_RENDERER_ORIGINS: &[&str] = &[
    "t3code://app",
    "t3code-dev://app",
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
];

/// Complete inventory of all 60 `EnvironmentHttpApi` endpoints wired into [`build_router`].
const REGISTERED_HTTP_ENDPOINTS: &[HttpEndpointId] = &[
    HttpEndpointId::AuthApproveConnectDevice,
    HttpEndpointId::AuthBrowserSession,
    HttpEndpointId::AuthPairingCredential,
    HttpEndpointId::AuthRevokeClient,
    HttpEndpointId::AuthRevokeConnectDevice,
    HttpEndpointId::AuthRevokeOtherClients,
    HttpEndpointId::AuthRevokePairingLink,
    HttpEndpointId::AuthSession,
    HttpEndpointId::AuthToken,
    HttpEndpointId::AuthWebSocketTicket,
    HttpEndpointId::AuthWebSocketTicketFor,
    HttpEndpointId::ConnectCheckReachability,
    HttpEndpointId::ConnectHealth,
    HttpEndpointId::ConnectLinkProof,
    HttpEndpointId::ConnectLinkState,
    HttpEndpointId::ConnectLiveActivityPreference,
    HttpEndpointId::ConnectPreferences,
    HttpEndpointId::ConnectRelayConfig,
    HttpEndpointId::ConnectT3MintCredential,
    HttpEndpointId::ConnectUnlink,
    HttpEndpointId::McpOAuthApproval,
    HttpEndpointId::McpOAuthAuthorizationServer,
    HttpEndpointId::McpOAuthAuthorize,
    HttpEndpointId::McpOAuthDecision,
    HttpEndpointId::McpOAuthMcpProtectedResource,
    HttpEndpointId::McpOAuthProtectedResource,
    HttpEndpointId::McpOAuthRegister,
    HttpEndpointId::McpOAuthRevoke,
    HttpEndpointId::McpOAuthToken,
    HttpEndpointId::MetadataDescriptor,
    HttpEndpointId::OrchestrationShellSnapshot,
    HttpEndpointId::OrchestrationThreadBoundedSnapshot,
    HttpEndpointId::OrchestrationThreadHistoryPage,
    HttpEndpointId::OrchestrationThreadSnapshot,
    HttpEndpointId::OrchestrationThreadTranscript,
    HttpEndpointId::PeerLinkClientPairing,
    HttpEndpointId::ProjectsMutate,
    HttpEndpointId::ProjectsSnapshot,
    HttpEndpointId::PullRequestsDiff,
    HttpEndpointId::VoiceCancelModelDownload,
    HttpEndpointId::VoiceCloudKeys,
    HttpEndpointId::VoiceCloudModels,
    HttpEndpointId::VoiceDownloadModel,
    HttpEndpointId::VoiceLinkModels,
    HttpEndpointId::VoiceModels,
    HttpEndpointId::VoicePostProcess,
    HttpEndpointId::VoicePrepareModel,
    HttpEndpointId::VoiceRemoveModel,
    HttpEndpointId::VoiceSelectModel,
    HttpEndpointId::VoiceSetCloudKey,
    HttpEndpointId::VoiceStatus,
    HttpEndpointId::VoiceTranscribe,
    HttpEndpointId::VoiceTranscribeCloud,
    HttpEndpointId::VoiceUnloadModel,
    HttpEndpointId::VoiceUpdateAcceleration,
    HttpEndpointId::VoiceUpdateModelUnloadTimeout,
    HttpEndpointId::WebhooksWebhookGet,
    HttpEndpointId::WebhooksWebhookPatch,
    HttpEndpointId::WebhooksWebhookPost,
    HttpEndpointId::WebhooksWebhookPut,
];

/// Returns every `EnvironmentHttpApi` endpoint registered on [`build_router`].
#[must_use]
pub fn registered_http_endpoints() -> &'static [HttpEndpointId] {
    REGISTERED_HTTP_ENDPOINTS
}

/// Compact HTTP error response wrapper keeping `Result<_, HttpError>` small on the stack.
#[derive(Debug)]
pub(crate) struct HttpError(Box<Response>);

impl HttpError {
    pub(crate) fn from_response(response: Response) -> Self {
        Self(Box::new(response))
    }

    pub(crate) fn json(status: StatusCode, body: Value) -> Self {
        Self::from_response((status, Json(body)).into_response())
    }

    pub(crate) fn invalid_request(
        reason: EnvironmentRequestInvalidReason,
        message: impl Into<String>,
    ) -> Self {
        let trace_id = Uuid::new_v4().to_string();
        Self::json(
            StatusCode::BAD_REQUEST,
            json!({
                "_tag": ENVIRONMENT_REQUEST_INVALID_TAG,
                "code": EnvironmentHttpErrorCode::InvalidRequest.as_str(),
                "reason": reason.as_str(),
                "traceId": trace_id,
                "message": message.into(),
            }),
        )
    }

    pub(crate) fn auth_invalid(
        reason: EnvironmentAuthInvalidReason,
        dpop_failure: Option<WireDpopFailureReason>,
        message: impl Into<String>,
        challenge_dpop: bool,
    ) -> Self {
        let trace_id = Uuid::new_v4().to_string();
        let mut body = json!({
            "_tag": ENVIRONMENT_AUTH_INVALID_TAG,
            "code": EnvironmentHttpErrorCode::AuthInvalid.as_str(),
            "reason": reason.as_str(),
            "traceId": trace_id,
            "message": message.into(),
        });
        if let Some(dpop_reason) = dpop_failure
            && let Some(map) = body.as_object_mut()
        {
            map.insert("dpopFailureReason".to_owned(), json!(dpop_reason.as_str()));
        }
        let mut response = (StatusCode::UNAUTHORIZED, Json(body)).into_response();
        if challenge_dpop {
            response
                .headers_mut()
                .insert(WWW_AUTHENTICATE, HeaderValue::from_static("DPoP"));
        }
        Self::from_response(response)
    }

    pub(crate) fn scope_required(scope: AuthEnvironmentScope, detail: impl Into<String>) -> Self {
        let trace_id = Uuid::new_v4().to_string();
        Self::json(
            StatusCode::FORBIDDEN,
            json!({
                "_tag": ENVIRONMENT_SCOPE_REQUIRED_TAG,
                "code": EnvironmentHttpErrorCode::InsufficientScope.as_str(),
                "requiredScope": scope.as_str(),
                "requiredPermission": scope.as_str(),
                "traceId": trace_id,
                "message": detail.into(),
            }),
        )
    }

    pub(crate) fn forbidden(
        reason: Option<EnvironmentOperationForbiddenReason>,
        message: impl Into<String>,
    ) -> Self {
        let trace_id = Uuid::new_v4().to_string();
        let mut body = json!({
            "_tag": ENVIRONMENT_OPERATION_FORBIDDEN_TAG,
            "code": EnvironmentHttpErrorCode::OperationForbidden.as_str(),
            "traceId": trace_id,
            "message": message.into(),
        });
        if let Some(reason_code) = reason
            && let Some(map) = body.as_object_mut()
        {
            map.insert("reason".to_owned(), json!(reason_code.as_str()));
        }
        Self::json(StatusCode::FORBIDDEN, body)
    }

    pub(crate) fn not_found_thread() -> Self {
        let trace_id = Uuid::new_v4().to_string();
        Self::json(
            StatusCode::NOT_FOUND,
            json!({
                "_tag": "EnvironmentResourceNotFoundError",
                "code": "not_found",
                "reason": "thread_not_found",
                "traceId": trace_id,
                "message": "The environment could not find what this request named (thread_not_found).",
            }),
        )
    }

    pub(crate) fn not_found(message: impl Into<String>) -> Self {
        Self::from_response(ServerError::NotFound(message.into()).into_response())
    }
}

impl IntoResponse for HttpError {
    fn into_response(self) -> Response {
        *self.0
    }
}

impl From<ServerError> for HttpError {
    fn from(error: ServerError) -> Self {
        Self::from_response(error.into_response())
    }
}

impl From<rom_runtime::RuntimeError> for HttpError {
    fn from(error: rom_runtime::RuntimeError) -> Self {
        match error {
            rom_runtime::RuntimeError::Unauthorized(detail) => {
                let dpop_failure = infer_dpop_failure_reason(&detail);
                let challenge_dpop = dpop_failure.is_some();
                Self::auth_invalid(
                    EnvironmentAuthInvalidReason::InvalidCredential,
                    dpop_failure,
                    detail,
                    challenge_dpop,
                )
            }
            other => Self::from_response(ServerError::Runtime(other).into_response()),
        }
    }
}

impl From<rom_storage::StorageError> for HttpError {
    fn from(error: rom_storage::StorageError) -> Self {
        Self::from_response(ServerError::Storage(error).into_response())
    }
}

impl From<rom_orchestrator::OrchestratorError> for HttpError {
    fn from(error: rom_orchestrator::OrchestratorError) -> Self {
        Self::from_response(ServerError::Orchestrator(error).into_response())
    }
}

impl From<rom_protocol::ProtocolError> for HttpError {
    fn from(error: rom_protocol::ProtocolError) -> Self {
        Self::from_response(ServerError::Protocol(error).into_response())
    }
}

impl From<std::io::Error> for HttpError {
    fn from(error: std::io::Error) -> Self {
        Self::from_response(ServerError::Io(error).into_response())
    }
}

pub(crate) type HttpResult<T> = Result<T, HttpError>;

fn infer_dpop_failure_reason(detail: &str) -> Option<WireDpopFailureReason> {
    if !detail.starts_with("dpop ") {
        return None;
    }
    if detail.contains("time_window") {
        Some(WireDpopFailureReason::TimeWindow)
    } else if detail.contains("key_mismatch") {
        Some(WireDpopFailureReason::KeyMismatch)
    } else if detail.contains("request_mismatch") {
        Some(WireDpopFailureReason::RequestMismatch)
    } else if detail.contains("token_mismatch") {
        Some(WireDpopFailureReason::TokenMismatch)
    } else if detail.contains("replay") {
        Some(WireDpopFailureReason::Replay)
    } else {
        Some(WireDpopFailureReason::InvalidProof)
    }
}

/// Builds the complete Axum router for `state` (all 60 `EnvironmentHttpApi` routes + `/ws`
/// + `/mcp` + `/api/health` + desktop readiness proof + `/api/assets` + `/api/attachments`
/// + `/api/guest` + `/api/links/thread/*` + local-only traces + static Astro `dist/` hosting).
pub fn build_router(state: ServerState) -> Router {
    let mcp_router = rom_mcp::router(state.mcp_http().clone());

    let app = Router::new()
        .route("/api/health", get(health_handler))
        .route(DESKTOP_READINESS_PROOF_PATH, get(desktop_readiness_handler))
        .route(
            LOCAL_OBSERVABILITY_TRACES_PATH,
            post(local_observability_traces_handler),
        )
        .merge(auth::auth_router())
        .merge(auth::mcp_oauth_router())
        .merge(auth::guest_router())
        .merge(assets::assets_router())
        .merge(endpoints::endpoints_router())
        .merge(crate::ws::ws_router())
        .fallback(static_files::fallback_handler)
        .with_state(state.clone())
        .merge(mcp_router);

    app.layer(middleware::from_fn_with_state(
        state,
        security_and_cors_middleware,
    ))
}

async fn health_handler(State(state): State<ServerState>) -> Json<Value> {
    let services = state.services();
    let now = Utc::now();
    let uptime_seconds = (now - services.started_at).num_seconds().max(0);
    Json(json!({
        "ok": true,
        "environmentId": services.identity.environment_id(),
        "version": env!("CARGO_PKG_VERSION"),
        "startedAt": iso8601(services.started_at),
        "uptimeSeconds": uptime_seconds,
    }))
}

async fn desktop_readiness_handler(
    State(state): State<ServerState>,
    Query(params): Query<HashMap<String, String>>,
) -> HttpResult<Response> {
    let challenge = params
        .get(DESKTOP_READINESS_CHALLENGE_PARAM)
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && value.len() <= DESKTOP_READINESS_CHALLENGE_MAX_LENGTH)
        .ok_or_else(|| {
            HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidCommand,
                "a non-empty readiness challenge of at most 128 characters is required",
            )
        })?;

    let proof = state.services().auth.desktop_readiness_proof(challenge)?;
    let mut response = (StatusCode::OK, proof).into_response();
    response.headers_mut().insert(
        CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

async fn local_observability_traces_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    Json(payload): Json<Value>,
) -> HttpResult<StatusCode> {
    let _session = auth::authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::OrchestrationOperate],
    )?;
    // Strictly local persistence to `<state_dir>/server.trace.ndjson`; zero outbound forwarding.
    let event = TraceEvent::info("rom_server::observability", "browser trace batch")
        .with_field("otlp", payload);
    let _ = state.services().traces.write_event(&event);
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) fn set_no_store_headers(headers: &mut HeaderMap) {
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
}

async fn security_and_cors_middleware(
    State(state): State<ServerState>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path().to_owned();
    let method = request.method().clone();
    let request_origin = request
        .headers()
        .get(ORIGIN)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);

    // `/mcp` refuses every browser Origin with 403; non-browser MCP clients send no Origin.
    if path == rom_mcp::MCP_ENDPOINT {
        if request_origin.is_some() {
            return HttpError::forbidden(
                None,
                "browser cross-origin requests to /mcp are not permitted",
            )
            .into_response();
        }
        let mut response = next.run(request).await;
        apply_baseline_security_headers(&path, response.headers_mut());
        return response;
    }

    let dev_origin_allowed = request_origin
        .as_deref()
        .is_some_and(|origin| is_allowed_dev_origin(&state, origin));

    if method == Method::OPTIONS {
        let mut response = StatusCode::NO_CONTENT.into_response();
        apply_cors_headers(
            response.headers_mut(),
            request_origin.as_deref(),
            dev_origin_allowed,
            state.services().config.dev_url.is_some(),
        );
        apply_baseline_security_headers(&path, response.headers_mut());
        return response;
    }

    let mut response = next.run(request).await;
    apply_cors_headers(
        response.headers_mut(),
        request_origin.as_deref(),
        dev_origin_allowed,
        state.services().config.dev_url.is_some(),
    );
    apply_baseline_security_headers(&path, response.headers_mut());
    response
}

fn is_allowed_dev_origin(state: &ServerState, origin: &str) -> bool {
    if DESKTOP_RENDERER_ORIGINS.contains(&origin) {
        return true;
    }
    let Some(dev_url) = state.services().config.dev_url.as_deref() else {
        return false;
    };
    let Ok(parsed) = url::Url::parse(dev_url) else {
        return false;
    };
    parsed.origin().ascii_serialization() == origin
}

fn apply_cors_headers(
    headers: &mut HeaderMap,
    request_origin: Option<&str>,
    dev_origin_allowed: bool,
    has_dev_url: bool,
) {
    if dev_origin_allowed
        && let Some(origin) = request_origin
        && let Ok(origin_header) = HeaderValue::from_str(origin)
    {
        headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, origin_header);
        headers.insert(
            ACCESS_CONTROL_ALLOW_CREDENTIALS,
            HeaderValue::from_static("true"),
        );
        append_vary_origin(headers);
    } else if !has_dev_url {
        headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    } else {
        append_vary_origin(headers);
    }
    headers.insert(
        ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static(CORS_ALLOWED_METHODS),
    );
    headers.insert(
        ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(CORS_ALLOWED_HEADERS),
    );
    headers.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
}

fn append_vary_origin(headers: &mut HeaderMap) {
    match headers.get(VARY).and_then(|value| value.to_str().ok()) {
        Some(existing)
            if existing
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("origin")) => {}
        Some(existing) => {
            if let Ok(value) = HeaderValue::from_str(&format!("{existing}, Origin")) {
                headers.insert(VARY, value);
            }
        }
        None => {
            headers.insert(VARY, HeaderValue::from_static("Origin"));
        }
    }
}

fn apply_baseline_security_headers(path: &str, headers: &mut HeaderMap) {
    headers
        .entry(X_CONTENT_TYPE_OPTIONS)
        .or_insert_with(|| HeaderValue::from_static("nosniff"));

    // Preserve sandboxed `/api/assets/*` and `/api/attachments/*` CSP headers verbatim.
    let is_sandboxed_asset_route =
        path.starts_with("/api/assets") || path.starts_with("/api/attachments");
    if is_sandboxed_asset_route {
        return;
    }

    let is_api_or_auth = path.starts_with("/api/")
        || path == "/api"
        || path.starts_with("/oauth/")
        || path.starts_with("/.well-known/")
        || path == rom_mcp::MCP_ENDPOINT;
    let is_html = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("text/html"));

    if is_api_or_auth || is_html {
        headers
            .entry(X_FRAME_OPTIONS)
            .or_insert_with(|| HeaderValue::from_static("DENY"));
        headers
            .entry(CONTENT_SECURITY_POLICY)
            .or_insert_with(|| HeaderValue::from_static("frame-ancestors 'none'"));
    }

    if path.starts_with("/api/auth/") || path.starts_with("/oauth/") {
        headers
            .entry(CACHE_CONTROL)
            .or_insert_with(|| HeaderValue::from_static("no-store"));
        headers
            .entry(PRAGMA)
            .or_insert_with(|| HeaderValue::from_static("no-cache"));
    }
}

/// Derives the single-origin base URL (`scheme://host[:port]`) for metadata and DPoP checks.
pub(crate) fn request_origin(headers: &HeaderMap, state: &ServerState) -> String {
    let scheme = headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .and_then(|raw| raw.split(',').next())
        .map(str::trim)
        .filter(|proto| matches!(*proto, "http" | "https"))
        .unwrap_or("http");

    let host = headers
        .get("x-forwarded-host")
        .or_else(|| headers.get(axum::http::header::HOST))
        .and_then(|value| value.to_str().ok())
        .and_then(|raw| raw.split(',').next())
        .map(str::trim)
        .filter(|value| !value.is_empty());

    match host {
        Some(host) => format!("{scheme}://{host}"),
        None => {
            let config = &state.services().config;
            format!("{scheme}://{}:{}", config.host, config.port)
        }
    }
}

/// Builds the absolute request URL for DPoP `htu` validation.
pub(crate) fn absolute_request_url(
    headers: &HeaderMap,
    uri: &axum::http::Uri,
    state: &ServerState,
) -> String {
    let origin = request_origin(headers, state);
    let path_and_query = uri.path_and_query().map_or("/", |pq| pq.as_str());
    format!("{origin}{path_and_query}")
}

/// Returns whether the request arrived over HTTPS (directly or via `X-Forwarded-Proto: https`).
pub(crate) fn is_https_request(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .and_then(|raw| raw.split(',').next())
        .is_some_and(|proto| proto.trim().eq_ignore_ascii_case("https"))
}

/// Reads an ASCII header value trimmed, returning `None` when absent or empty.
pub(crate) fn header_str<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// Reads a named header (by lowercase ASCII string) trimmed.
pub(crate) fn header_by_name<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
}
