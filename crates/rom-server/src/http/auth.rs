//! Authentication, pairing, OAuth token exchange, MCP OAuth 2.1, and guest share HTTP routes.

use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE, HOST, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::{DateTime, Utc};
use rom_protocol::http::{
    DpopFailureReason as WireDpopFailureReason, EnvironmentAuthInvalidReason,
    EnvironmentOperationForbiddenReason, EnvironmentRequestInvalidReason,
};
use rom_protocol::scopes::mcp_client_scopes;
use rom_protocol::{AuthEnvironmentScope, AuthMcpClientAccess};
use rom_runtime::auth::{
    AuthRequest, AuthenticatedSession, AuthorizationRequest, ClientMetadata, CreatePairingLink,
    CredentialKind, DPOP_HEADER_NAME, DpopProofInput, ExchangePairingCredential, GuestShareClaim,
    HttpRoute, PEER_LINK_SOFTWARE_ID, PairingClientMetadata, SESSION_COOKIE_NAME, ScopeSet,
    ServerMode, TokenRequest, format_scope_list, iso8601, public_session_id,
};
use rom_storage::stores::auth as auth_store;
use rom_storage::stores::projections;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::http::{
    HttpError, HttpResult, absolute_request_url, header_by_name, header_str, is_https_request,
    request_origin, set_no_store_headers,
};
use crate::state::ServerState;

const AUTH_TOKEN_EXCHANGE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const AUTH_ACCESS_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:access_token";
const AUTH_BOOTSTRAP_TOKEN_TYPE: &str = "urn:t3:params:oauth:token-type:environment-bootstrap";
const MCP_APPROVAL_CSRF_DOMAIN: &str = "mcp-approval-csrf:";

/// Resolved caller for routes that accept either an environment session or an MCP client token
/// (such as `/api/links/thread/*` and `/api/peer-link/client-pairing`).
#[derive(Clone)]
pub(crate) struct PeerOrEnvSession {
    pub(crate) session_id: String,
    pub(crate) subject: String,
    pub(crate) scopes: ScopeSet,
    pub(crate) is_mcp_client: bool,
    pub(crate) is_peer_link: bool,
    pub(crate) mcp_access: Option<AuthMcpClientAccess>,
    pub(crate) expires_at: DateTime<Utc>,
}

impl fmt::Debug for PeerOrEnvSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeerOrEnvSession")
            .field("session_id", &"[REDACTED]")
            .field("subject", &self.subject)
            .field("scopes", &self.scopes)
            .field("is_mcp_client", &self.is_mcp_client)
            .field("is_peer_link", &self.is_peer_link)
            .field("mcp_access", &self.mcp_access)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

impl PeerOrEnvSession {
    pub(crate) fn holds(&self, scope: AuthEnvironmentScope) -> bool {
        self.scopes.contains(&scope)
    }

    pub(crate) fn is_full_access(&self) -> bool {
        if let Some(access) = self.mcp_access {
            return access == AuthMcpClientAccess::FullAccess;
        }
        if !self.is_mcp_client {
            return true;
        }
        mcp_client_scopes(AuthMcpClientAccess::FullAccess)
            .into_iter()
            .all(|scope| self.scopes.contains(&scope))
    }
}

/// Builds the router for all 11 `auth.*` `EnvironmentHttpApi` endpoints.
pub fn auth_router() -> Router<ServerState> {
    Router::new()
        .route("/api/auth/session", get(auth_session_handler))
        .route(
            "/api/auth/browser-session",
            post(auth_browser_session_handler),
        )
        .route(
            "/api/auth/pairing-token",
            post(auth_pairing_credential_handler),
        )
        .route("/api/auth/clients/revoke", post(auth_revoke_client_handler))
        .route(
            "/api/auth/clients/revoke-others",
            post(auth_revoke_other_clients_handler),
        )
        .route(
            "/api/auth/pairing-links/revoke",
            post(auth_revoke_pairing_link_handler),
        )
        .route(
            "/api/auth/connect-devices/approve",
            post(auth_approve_connect_device_handler),
        )
        .route(
            "/api/auth/connect-devices/revoke",
            post(auth_revoke_connect_device_handler),
        )
        .route("/oauth/token", post(auth_token_handler))
        .route("/api/auth/websocket-ticket", post(auth_ws_ticket_handler))
        .route(
            "/api/auth/websocket-ticket/{use}",
            post(auth_ws_ticket_for_handler),
        )
}

/// Builds the router for all 9 `mcpOAuth.*` `EnvironmentHttpApi` endpoints.
pub fn mcp_oauth_router() -> Router<ServerState> {
    Router::new()
        .route(
            "/.well-known/oauth-protected-resource",
            get(mcp_oauth_protected_resource_handler),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(mcp_oauth_protected_resource_handler),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(mcp_oauth_authorization_server_handler),
        )
        .route("/oauth/mcp/register", post(mcp_oauth_register_handler))
        .route("/oauth/mcp/authorize", get(mcp_oauth_authorize_handler))
        .route("/oauth/mcp/approval", post(mcp_oauth_approval_handler))
        .route("/oauth/mcp/decision", post(mcp_oauth_decision_handler))
        .route("/oauth/mcp/token", post(mcp_oauth_token_handler))
        .route("/oauth/mcp/revoke", post(mcp_oauth_revoke_handler))
}

/// Builds the router for read-only guest share endpoints (`/api/guest/*`).
///
/// Guest tokens are verified strictly against `GuestShareTokens` + live `GuestShareState::Active`
/// + configured `served_hostnames`, and are never accepted as environment sessions.
pub fn guest_router() -> Router<ServerState> {
    Router::new()
        .route("/api/guest", get(guest_thread_handler))
        .route("/api/guest/thread", get(guest_thread_handler))
        .route("/api/guest/history", get(guest_history_handler))
        .route("/api/guest/item", get(guest_item_handler))
}

// -----------------------------------------------------------------------------
// Credential extraction & route authorization
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct ExtractedCredentials<'a> {
    bearer: Option<&'a str>,
    is_dpop_scheme: bool,
    session_cookie: Option<&'a str>,
    dpop_proof: Option<&'a str>,
}

impl ExtractedCredentials<'_> {
    fn has_any(self) -> bool {
        self.bearer.is_some() || self.session_cookie.is_some()
    }
}

fn extract_credentials<'a>(
    headers: &'a HeaderMap,
    state: &ServerState,
) -> ExtractedCredentials<'a> {
    let (bearer, is_dpop_scheme) = extract_authorization_token(headers);
    let dpop_proof = header_by_name(headers, DPOP_HEADER_NAME);
    let session_cookie = extract_cookie(headers, SESSION_COOKIE_NAME).or_else(|| {
        state
            .services()
            .auth
            .dev_credential()
            .and_then(|dev| extract_cookie(headers, dev.cookie_name()))
    });

    ExtractedCredentials {
        bearer,
        is_dpop_scheme,
        session_cookie,
        dpop_proof,
    }
}

fn extract_authorization_token(headers: &HeaderMap) -> (Option<&str>, bool) {
    let Some(raw) = header_str(headers, &AUTHORIZATION) else {
        return (None, false);
    };
    let Some((scheme, rest)) = raw.split_once(' ') else {
        return (None, false);
    };
    let token = rest.trim();
    if token.is_empty() {
        return (None, false);
    }
    if scheme.eq_ignore_ascii_case("bearer") {
        (Some(token), false)
    } else if scheme.eq_ignore_ascii_case("dpop") {
        (Some(token), true)
    } else {
        (None, false)
    }
}

pub(crate) fn extract_cookie<'a>(headers: &'a HeaderMap, cookie_name: &str) -> Option<&'a str> {
    for raw_header in headers.get_all(COOKIE) {
        let Ok(header_text) = raw_header.to_str() else {
            continue;
        };
        for pair in header_text.split(';') {
            let Some((name, value)) = pair.trim().split_once('=') else {
                continue;
            };
            if name.trim() == cookie_name {
                let trimmed = value.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed);
                }
            }
        }
    }
    None
}

/// Authenticates an ordinary environment HTTP route, rejecting `mcp-client` sessions (403),
/// invalid/revoked/missing credentials (401), and insufficient scopes (403).
pub(crate) fn authenticate_environment(
    state: &ServerState,
    method: &str,
    uri: &Uri,
    headers: &HeaderMap,
    required_scopes: &[AuthEnvironmentScope],
) -> HttpResult<AuthenticatedSession> {
    let creds = extract_credentials(headers, state);
    if !creds.has_any() {
        return Err(HttpError::auth_invalid(
            EnvironmentAuthInvalidReason::MissingCredential,
            None,
            "missing authentication credential",
            creds.is_dpop_scheme,
        ));
    }
    if creds.is_dpop_scheme && creds.dpop_proof.is_none() {
        return Err(HttpError::auth_invalid(
            EnvironmentAuthInvalidReason::InvalidCredential,
            Some(WireDpopFailureReason::InvalidProof),
            "DPoP authorization scheme requires a DPoP proof header",
            true,
        ));
    }

    let services = state.services();
    let now = Utc::now();

    // Stateless MCP OAuth tokens carry the `mcp-client` audience and are rejected on every
    // non-`/mcp`, non-peer-relay route.
    if let Some(token) = creds.bearer
        && services.mcp_oauth.verify_access_token(token, now).is_ok()
    {
        return Err(HttpError::forbidden(
            None,
            "an mcp-client session cannot reach environment routes",
        ));
    }

    let full_url = absolute_request_url(headers, uri, state);
    let auth_request = AuthRequest {
        method,
        url: &full_url,
        bearer: creds.bearer,
        session_cookie: creds.session_cookie,
        dpop_proof: creds.dpop_proof,
    };
    let session = services
        .auth
        .authenticate(&auth_request, now)
        .map_err(|error| {
            map_auth_error(error, creds.is_dpop_scheme || creds.dpop_proof.is_some())
        })?;

    if session.is_mcp_client() {
        return Err(HttpError::forbidden(
            None,
            "an mcp-client session cannot reach environment routes",
        ));
    }

    for &scope in required_scopes {
        if !session.holds(scope) {
            return Err(HttpError::scope_required(
                scope,
                format!("the session needs `{}` for this request", scope.as_str()),
            ));
        }
    }

    services
        .auth
        .authorize_http(&session, &HttpRoute::Environment(required_scopes.to_vec()))?;

    Ok(session)
}

/// Authenticates routes that intentionally accept `mcp-client` / peer link credentials in addition
/// to environment sessions (`/api/links/thread/*` and `/api/peer-link/client-pairing`).
pub(crate) fn authenticate_peer_or_env(
    state: &ServerState,
    method: &str,
    uri: &Uri,
    headers: &HeaderMap,
    required_scopes: &[AuthEnvironmentScope],
) -> HttpResult<PeerOrEnvSession> {
    let creds = extract_credentials(headers, state);
    if !creds.has_any() {
        return Err(HttpError::auth_invalid(
            EnvironmentAuthInvalidReason::MissingCredential,
            None,
            "missing authentication credential",
            creds.is_dpop_scheme,
        ));
    }
    if creds.is_dpop_scheme && creds.dpop_proof.is_none() {
        return Err(HttpError::auth_invalid(
            EnvironmentAuthInvalidReason::InvalidCredential,
            Some(WireDpopFailureReason::InvalidProof),
            "DPoP authorization scheme requires a DPoP proof header",
            true,
        ));
    }

    let services = state.services();
    let now = Utc::now();

    if let Some(token) = creds.bearer
        && let Ok(claims) = services.mcp_oauth.verify_access_token(token, now)
    {
        if creds.is_dpop_scheme || creds.dpop_proof.is_some() {
            let full_url = absolute_request_url(headers, uri, state);
            let input =
                DpopProofInput::new(creds.dpop_proof, method, &full_url).with_access_token(token);
            if let Err(failure) = services.auth.dpop_verifier().verify(&input, now) {
                let wire_reason = parse_dpop_reason(&failure.to_string());
                return Err(HttpError::auth_invalid(
                    EnvironmentAuthInvalidReason::InvalidCredential,
                    Some(wire_reason),
                    failure.to_string(),
                    true,
                ));
            }
            return Err(HttpError::auth_invalid(
                EnvironmentAuthInvalidReason::InvalidCredential,
                Some(WireDpopFailureReason::InvalidProof),
                "MCP OAuth tokens are not bound to a DPoP proof key",
                true,
            ));
        }
        for &scope in required_scopes {
            if !claims.scopes.contains(&scope) {
                return Err(HttpError::scope_required(
                    scope,
                    format!("the peer link token needs `{}`", scope.as_str()),
                ));
            }
        }
        let is_peer_link =
            claims.peer_link || claims.client_name.as_deref() == Some(PEER_LINK_SOFTWARE_ID);
        return Ok(PeerOrEnvSession {
            session_id: claims.token_id,
            subject: claims.subject,
            scopes: claims.scopes,
            is_mcp_client: true,
            is_peer_link,
            mcp_access: Some(claims.access),
            expires_at: claims.expires_at,
        });
    }

    let full_url = absolute_request_url(headers, uri, state);
    let auth_request = AuthRequest {
        method,
        url: &full_url,
        bearer: creds.bearer,
        session_cookie: creds.session_cookie,
        dpop_proof: creds.dpop_proof,
    };
    let session = services
        .auth
        .authenticate(&auth_request, now)
        .map_err(|error| {
            map_auth_error(error, creds.is_dpop_scheme || creds.dpop_proof.is_some())
        })?;

    for &scope in required_scopes {
        if !session.holds(scope) {
            return Err(HttpError::scope_required(
                scope,
                format!("the session needs `{}` for this request", scope.as_str()),
            ));
        }
    }

    Ok(PeerOrEnvSession {
        is_mcp_client: session.is_mcp_client(),
        is_peer_link: false,
        session_id: session.session_id,
        subject: session.subject,
        scopes: session.scopes,
        mcp_access: None,
        expires_at: session.expires_at,
    })
}

fn map_auth_error(error: rom_runtime::RuntimeError, uses_dpop: bool) -> HttpError {
    match error {
        rom_runtime::RuntimeError::Unauthorized(detail) => {
            let dpop_reason = if detail.starts_with("dpop ") {
                Some(parse_dpop_reason(&detail))
            } else {
                None
            };
            HttpError::auth_invalid(
                EnvironmentAuthInvalidReason::InvalidCredential,
                dpop_reason,
                detail,
                uses_dpop || dpop_reason.is_some(),
            )
        }
        other => HttpError::from(other),
    }
}

fn parse_dpop_reason(detail: &str) -> WireDpopFailureReason {
    if detail.contains("time_window") {
        WireDpopFailureReason::TimeWindow
    } else if detail.contains("key_mismatch") {
        WireDpopFailureReason::KeyMismatch
    } else if detail.contains("request_mismatch") {
        WireDpopFailureReason::RequestMismatch
    } else if detail.contains("token_mismatch") {
        WireDpopFailureReason::TokenMismatch
    } else if detail.contains("replay") {
        WireDpopFailureReason::Replay
    } else {
        WireDpopFailureReason::InvalidProof
    }
}

// -----------------------------------------------------------------------------
// Wire descriptors & helpers
// -----------------------------------------------------------------------------

pub(crate) fn server_auth_descriptor(state: &ServerState) -> Value {
    server_auth_descriptor_from_config(&state.services().config)
}

pub(crate) fn server_auth_descriptor_from_config(config: &crate::config::ServerConfig) -> Value {
    let policy = match config.mode {
        ServerMode::Desktop => "desktop-managed-local",
        ServerMode::Web => "loopback-browser",
        ServerMode::Production => {
            if matches!(config.host.as_str(), "127.0.0.1" | "::1" | "localhost") {
                "loopback-browser"
            } else {
                "remote-reachable"
            }
        }
    };
    json!({
        "policy": policy,
        "bootstrapMethods": ["desktop-bootstrap", "one-time-token"],
        "sessionMethods": [
            "browser-session-cookie",
            "bearer-access-token",
            "dpop-access-token"
        ],
        "sessionCookieName": SESSION_COOKIE_NAME,
        "serverUpdateScope": AuthEnvironmentScope::EnvironmentMaintain.as_str(),
    })
}

fn is_legacy_scope(scope: AuthEnvironmentScope) -> bool {
    matches!(
        scope,
        AuthEnvironmentScope::OrchestrationRead
            | AuthEnvironmentScope::OrchestrationOperate
            | AuthEnvironmentScope::TerminalOperate
            | AuthEnvironmentScope::ReviewWrite
            | AuthEnvironmentScope::AccessRead
            | AuthEnvironmentScope::AccessWrite
            | AuthEnvironmentScope::RelayRead
            | AuthEnvironmentScope::RelayWrite
    )
}

pub(crate) fn wire_scope_lists(scopes: &ScopeSet) -> (Vec<&'static str>, Vec<&'static str>) {
    let legacy = scopes
        .iter()
        .copied()
        .filter(|scope| is_legacy_scope(*scope))
        .map(AuthEnvironmentScope::as_str)
        .collect();
    let permissions = scopes
        .iter()
        .copied()
        .map(AuthEnvironmentScope::as_str)
        .collect();
    (legacy, permissions)
}

fn wire_session_method(kind: CredentialKind) -> &'static str {
    match kind {
        CredentialKind::BrowserSessionCookie => "browser-session-cookie",
        CredentialKind::DpopAccessToken => "dpop-access-token",
        CredentialKind::BearerAccessToken | CredentialKind::ReusableDevCredential => {
            "bearer-access-token"
        }
    }
}

fn build_session_cookie_header(
    cookie_name: &str,
    session_id: &str,
    expires_at: DateTime<Utc>,
    now: DateTime<Utc>,
    secure: bool,
) -> Option<HeaderValue> {
    let max_age = (expires_at - now).num_seconds().max(0);
    let secure_attr = if secure { "; Secure" } else { "" };
    let value = format!(
        "{cookie_name}={session_id}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}{secure_attr}"
    );
    HeaderValue::from_str(&value).ok()
}

fn client_metadata_from_headers(
    headers: &HeaderMap,
    label: Option<String>,
    device_type: Option<String>,
) -> PairingClientMetadata {
    PairingClientMetadata {
        label,
        device_type,
        ip_address: header_by_name(headers, "x-forwarded-for")
            .and_then(|raw| raw.split(',').next())
            .map(|ip| ip.trim().to_owned()),
        user_agent: header_by_name(headers, "user-agent").map(str::to_owned),
        surface: None,
        app_version: None,
    }
}

fn parse_form_or_json(headers: &HeaderMap, body: &Bytes) -> HttpResult<HashMap<String, String>> {
    let content_type = header_str(headers, &CONTENT_TYPE)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let trimmed = body
        .iter()
        .copied()
        .find(|byte| !byte.is_ascii_whitespace());

    if content_type.contains("application/json") || trimmed == Some(b'{') {
        let value: Value = serde_json::from_slice(body).map_err(|error| {
            HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidCommand,
                format!("malformed JSON request body: {error}"),
            )
        })?;
        let Some(object) = value.as_object() else {
            return Err(HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidCommand,
                "expected a JSON object body",
            ));
        };
        let mut fields = HashMap::with_capacity(object.len());
        for (key, val) in object {
            if let Some(text) = val.as_str() {
                fields.insert(key.clone(), text.to_owned());
            } else if !val.is_null() {
                fields.insert(key.clone(), val.to_string());
            }
        }
        return Ok(fields);
    }

    let mut fields = HashMap::new();
    for (key, value) in url::form_urlencoded::parse(body) {
        fields.insert(key.into_owned(), value.into_owned());
    }
    Ok(fields)
}

// -----------------------------------------------------------------------------
// `auth.*` handlers (11 endpoints)
// -----------------------------------------------------------------------------

async fn auth_session_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Response> {
    let creds = extract_credentials(&headers, &state);
    if !creds.has_any() {
        let mut response = Json(json!({
            "authenticated": false,
            "auth": server_auth_descriptor(&state),
        }))
        .into_response();
        set_no_store_headers(response.headers_mut());
        return Ok(response);
    }

    let session = authenticate_environment(&state, "GET", &uri, &headers, &[])?;
    let (legacy_scopes, permissions) = wire_scope_lists(&session.scopes);

    let mut response = Json(json!({
        "authenticated": true,
        "auth": server_auth_descriptor(&state),
        "scopes": legacy_scopes,
        "permissions": permissions,
        "sessionMethod": wire_session_method(session.credential),
        "sessionId": public_session_id(&session.session_id),
        "expiresAt": iso8601(session.expires_at),
    }))
    .into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BrowserSessionRequest {
    credential: String,
}

impl fmt::Debug for BrowserSessionRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowserSessionRequest")
            .field("credential", &"[REDACTED]")
            .finish()
    }
}

async fn auth_browser_session_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<BrowserSessionRequest>,
) -> HttpResult<Response> {
    let credential = payload.credential.trim();
    if credential.is_empty() {
        return Err(HttpError::auth_invalid(
            EnvironmentAuthInvalidReason::MissingCredential,
            None,
            "a browser session credential is required",
            false,
        ));
    }

    let services = state.services();
    let now = Utc::now();

    if services
        .mcp_oauth
        .verify_access_token(credential, now)
        .is_ok()
    {
        return Err(HttpError::forbidden(
            None,
            "an mcp-client token cannot establish a browser session",
        ));
    }

    let client_meta = client_metadata_from_headers(&headers, None, Some("web".to_owned()));
    let exchange_req = ExchangePairingCredential::new(credential).with_client(client_meta);

    let (session_id, scopes, expires_at, cookie_name) = match services
        .auth
        .exchange_pairing_credential(&exchange_req, now)
    {
        Ok(issued) => (
            issued.session_id,
            issued.scopes,
            issued.expires_at,
            SESSION_COOKIE_NAME.to_owned(),
        ),
        Err(_) => {
            let full_url = absolute_request_url(&headers, &uri, &state);
            let auth_req = AuthRequest::new("POST", &full_url).with_bearer(credential);
            let session = services
                .auth
                .authenticate(&auth_req, now)
                .map_err(|error| map_auth_error(error, false))?;
            if session.is_mcp_client() {
                return Err(HttpError::forbidden(
                    None,
                    "an mcp-client session cannot establish a browser session",
                ));
            }
            let cookie_name = if session.credential == CredentialKind::ReusableDevCredential {
                services.auth.dev_credential().map_or_else(
                    || SESSION_COOKIE_NAME.to_owned(),
                    |dev| dev.cookie_name().to_owned(),
                )
            } else {
                SESSION_COOKIE_NAME.to_owned()
            };
            (
                session.session_id,
                session.scopes,
                session.expires_at,
                cookie_name,
            )
        }
    };

    let (legacy_scopes, permissions) = wire_scope_lists(&scopes);
    let mut response = Json(json!({
        "authenticated": true,
        "scopes": legacy_scopes,
        "permissions": permissions,
        "sessionMethod": "browser-session-cookie",
        "expiresAt": iso8601(expires_at),
    }))
    .into_response();

    if let Some(cookie) = build_session_cookie_header(
        &cookie_name,
        &session_id,
        expires_at,
        now,
        is_https_request(&uri),
    ) {
        response.headers_mut().append(SET_COOKIE, cookie);
    }
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairingCredentialRequest {
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    scopes: Option<Vec<String>>,
    #[serde(default)]
    access: Option<AuthMcpClientAccess>,
    #[serde(default)]
    purpose: Option<String>,
    #[serde(default)]
    ttl_seconds: Option<i64>,
    #[serde(default)]
    proof_key_thumbprint: Option<String>,
    #[serde(default)]
    requires_connect_approval: Option<bool>,
}

async fn auth_pairing_credential_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<PairingCredentialRequest>,
) -> HttpResult<Response> {
    let session = authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::AccessWrite],
    )?;

    let scopes = if let Some(raw_scopes) = payload.scopes {
        let mut parsed = Vec::with_capacity(raw_scopes.len());
        for raw in raw_scopes {
            let scope = AuthEnvironmentScope::from_str(raw.trim()).map_err(|_| {
                HttpError::invalid_request(
                    EnvironmentRequestInvalidReason::InvalidScope,
                    format!("unknown scope `{raw}`"),
                )
            })?;
            parsed.push(scope);
        }
        parsed
    } else if let Some(access) = payload.access {
        mcp_client_scopes(access)
    } else {
        session
            .scopes
            .iter()
            .copied()
            .filter(|scope| scope.is_grantable())
            .collect()
    };

    let mut request = CreatePairingLink::new(scopes);
    request.label = payload.label.clone();
    request.ttl_seconds = payload.ttl_seconds;
    request.proof_key_thumbprint = payload.proof_key_thumbprint;
    request.requires_connect_approval = payload.requires_connect_approval.unwrap_or(false);

    let now = Utc::now();
    let issued = state
        .services()
        .auth
        .create_pairing_link(&session, &request, now)?;

    let mut body = json!({
        "id": issued.link_id,
        "credential": issued.credential.expose(),
        "expiresAt": iso8601(issued.expires_at),
    });
    if let Some(map) = body.as_object_mut() {
        if let Some(label) = payload.label {
            map.insert("label".to_owned(), json!(label));
        }
        if let Some(purpose) = payload.purpose {
            map.insert("purpose".to_owned(), json!(purpose));
        }
        if let Some(access) = payload.access {
            map.insert("access".to_owned(), json!(access.as_str()));
        }
    }

    let mut response = Json(body).into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

async fn auth_token_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> HttpResult<Response> {
    let fields = parse_form_or_json(&headers, &body)?;
    let grant_type = fields
        .get("grant_type")
        .map(String::as_str)
        .unwrap_or(AUTH_TOKEN_EXCHANGE_GRANT_TYPE);

    // Support MCP OAuth PKCE authorization_code exchange on `/oauth/token` as well as `/oauth/mcp/token`.
    if grant_type == "authorization_code" {
        return exchange_mcp_oauth_code(&state, &fields);
    }

    if grant_type != AUTH_TOKEN_EXCHANGE_GRANT_TYPE {
        return Err(HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidCommand,
            format!("unsupported grant_type `{grant_type}`"),
        ));
    }

    let subject_token = fields
        .get("subject_token")
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            HttpError::auth_invalid(
                EnvironmentAuthInvalidReason::MissingCredential,
                None,
                "subject_token is required",
                false,
            )
        })?;

    let subject_token_type = fields
        .get("subject_token_type")
        .map(String::as_str)
        .unwrap_or(AUTH_BOOTSTRAP_TOKEN_TYPE);
    let requested_token_type = fields
        .get("requested_token_type")
        .map(String::as_str)
        .unwrap_or(AUTH_ACCESS_TOKEN_TYPE);
    if requested_token_type != AUTH_ACCESS_TOKEN_TYPE {
        return Err(HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidCommand,
            "requested_token_type must be urn:ietf:params:oauth:token-type:access_token",
        ));
    }

    let requested_scopes = match fields.get("scope").map(String::as_str) {
        None => None,
        Some(raw) => {
            let parts: Vec<String> = raw
                .split_ascii_whitespace()
                .filter(|item| !item.is_empty())
                .map(str::to_owned)
                .collect();
            if parts.is_empty() {
                return Err(HttpError::invalid_request(
                    EnvironmentRequestInvalidReason::InvalidScope,
                    "scope parameter must not be empty",
                ));
            }
            for part in &parts {
                let parsed = AuthEnvironmentScope::from_str(part).map_err(|_| {
                    HttpError::invalid_request(
                        EnvironmentRequestInvalidReason::InvalidScope,
                        format!("unknown scope `{part}`"),
                    )
                })?;
                if !parsed.is_grantable() {
                    return Err(HttpError::invalid_request(
                        EnvironmentRequestInvalidReason::InvalidScope,
                        format!("scope `{part}` cannot be granted"),
                    ));
                }
            }
            Some(parts)
        }
    };

    let services = state.services();
    let now = Utc::now();
    let full_url = absolute_request_url(&headers, &uri, &state);
    let dpop_header = header_by_name(&headers, DPOP_HEADER_NAME);

    // Access token renewal path.
    if subject_token_type == AUTH_ACCESS_TOKEN_TYPE {
        if requested_scopes.is_some() {
            return Err(HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidScope,
                "access token renewal cannot change scopes",
            ));
        }
        let Some(dpop_proof) = dpop_header else {
            return Err(HttpError::auth_invalid(
                EnvironmentAuthInvalidReason::InvalidCredential,
                Some(WireDpopFailureReason::InvalidProof),
                "access token renewal requires a DPoP proof",
                true,
            ));
        };
        let auth_req = AuthRequest::new("POST", &full_url)
            .with_bearer(subject_token)
            .with_dpop_proof(dpop_proof);
        let current = services
            .auth
            .authenticate(&auth_req, now)
            .map_err(|error| map_auth_error(error, true))?;
        let renewed = services.auth.renew_session(&current, now)?;
        let expires_in = (renewed.expires_at - now).num_seconds().max(0);
        let mut response = Json(json!({
            "access_token": renewed.session_id,
            "issued_token_type": AUTH_ACCESS_TOKEN_TYPE,
            "token_type": "DPoP",
            "expires_in": expires_in,
            "scope": format_scope_list(&renewed.scopes),
        }))
        .into_response();
        set_no_store_headers(response.headers_mut());
        return Ok(response);
    }

    if subject_token_type != AUTH_BOOTSTRAP_TOKEN_TYPE {
        return Err(HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidCommand,
            format!("unsupported subject_token_type `{subject_token_type}`"),
        ));
    }

    let dpop_thumbprint = match dpop_header {
        Some(proof) => {
            let input = DpopProofInput::new(Some(proof), "POST", &full_url);
            let verified =
                services
                    .auth
                    .dpop_verifier()
                    .verify(&input, now)
                    .map_err(|failure| {
                        let wire_reason = parse_dpop_reason(&failure.to_string());
                        HttpError::auth_invalid(
                            EnvironmentAuthInvalidReason::InvalidCredential,
                            Some(wire_reason),
                            failure.to_string(),
                            true,
                        )
                    })?;
            Some(verified.thumbprint)
        }
        None => None,
    };

    let client_meta = client_metadata_from_headers(
        &headers,
        fields.get("client_label").cloned(),
        fields.get("client_device_type").cloned(),
    );

    let mut exchange = ExchangePairingCredential::new(subject_token).with_client(client_meta);
    if let Some(ref scopes) = requested_scopes {
        exchange = exchange.with_requested_scopes(scopes);
    }
    if let Some(ref thumbprint) = dpop_thumbprint {
        exchange = exchange.with_proof_key_thumbprint(thumbprint);
    }

    let issued = services
        .auth
        .exchange_pairing_credential(&exchange, now)
        .map_err(|error| map_auth_error(error, dpop_header.is_some()))?;
    let token_type = if issued.proof_key_thumbprint.is_some() {
        "DPoP"
    } else {
        "Bearer"
    };
    let expires_in = (issued.expires_at - now).num_seconds().max(0);

    let mut response = Json(json!({
        "access_token": issued.session_id,
        "issued_token_type": AUTH_ACCESS_TOKEN_TYPE,
        "token_type": token_type,
        "expires_in": expires_in,
        "scope": format_scope_list(&issued.scopes),
    }))
    .into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

async fn auth_ws_ticket_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Response> {
    let session = authenticate_environment(&state, "POST", &uri, &headers, &[])?;
    let ticket = state
        .services()
        .auth
        .issue_ws_ticket(&session, Utc::now())?;
    let mut response = Json(json!({
        "ticket": ticket.ticket.expose(),
        "expiresAt": iso8601(ticket.expires_at),
    }))
    .into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

async fn auth_ws_ticket_for_handler(
    State(state): State<ServerState>,
    axum::extract::Path(ticket_use): axum::extract::Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Response> {
    if !matches!(ticket_use.as_str(), "rpc" | "media") {
        return Err(HttpError::invalid_request(
            EnvironmentRequestInvalidReason::InvalidCommand,
            format!("invalid websocket ticket use `{ticket_use}` (expected `rpc` or `media`)"),
        ));
    }
    let session = authenticate_environment(&state, "POST", &uri, &headers, &[])?;
    let ticket = state
        .services()
        .auth
        .issue_ws_ticket(&session, Utc::now())?;
    let mut response = Json(json!({
        "ticket": ticket.ticket.expose(),
        "expiresAt": iso8601(ticket.expires_at),
    }))
    .into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevokeClientRequest {
    session_id: String,
}

async fn auth_revoke_client_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<RevokeClientRequest>,
) -> HttpResult<Json<Value>> {
    let session = authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::AccessWrite],
    )?;
    if payload.session_id == session.session_id
        || payload.session_id == public_session_id(&session.session_id)
    {
        return Err(HttpError::forbidden(
            Some(EnvironmentOperationForbiddenReason::CurrentSessionRevokeNotAllowed),
            "a session cannot revoke itself",
        ));
    }
    let revoked = match state
        .services()
        .auth
        .revoke_session(&payload.session_id, Utc::now())
    {
        Ok(()) => true,
        Err(rom_runtime::RuntimeError::NotFound(_)) => false,
        Err(error) => return Err(HttpError::from(error)),
    };
    Ok(Json(json!({ "revoked": revoked })))
}

async fn auth_revoke_other_clients_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
) -> HttpResult<Json<Value>> {
    let session = authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::AccessWrite],
    )?;
    let now = Utc::now();
    let active = state.services().auth.list_sessions(now)?;
    let mut revoked_count: usize = 0;
    for item in active {
        if item.session_id != session.session_id
            && state
                .services()
                .auth
                .revoke_session(&item.session_id, now)
                .is_ok()
        {
            revoked_count += 1;
        }
    }
    Ok(Json(json!({ "revokedCount": revoked_count })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevokePairingLinkRequest {
    id: String,
}

async fn auth_revoke_pairing_link_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<RevokePairingLinkRequest>,
) -> HttpResult<Json<Value>> {
    let _session = authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::AccessWrite],
    )?;
    let revoked = match state
        .services()
        .auth
        .revoke_pairing_link(&payload.id, Utc::now())
    {
        Ok(()) => true,
        Err(rom_runtime::RuntimeError::NotFound(_)) => false,
        Err(error) => return Err(HttpError::from(error)),
    };
    Ok(Json(json!({ "revoked": revoked })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApproveConnectDeviceRequest {
    pairing_link_id: String,
}

async fn auth_approve_connect_device_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<ApproveConnectDeviceRequest>,
) -> HttpResult<Json<Value>> {
    let _session = authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::AccessWrite],
    )?;
    let services = state.services();
    let link_id = payload.pairing_link_id.trim().to_owned();
    let link = services
        .storage
        .read(|conn| auth_store::find_pairing_link(conn, &link_id))?;

    let approved = if let Some(link) = link
        && link.revoked_at.is_none()
        && let Some(thumbprint) = link.proof_key_thumbprint
    {
        let device = auth_store::ConnectDevice {
            proof_key_thumbprint: thumbprint,
            client_json: link.requested_client_json,
            approved_at: iso8601(Utc::now()),
        };
        services
            .storage
            .write(|conn| auth_store::upsert_connect_device(conn, &device))?;
        true
    } else {
        false
    };
    Ok(Json(json!({ "approved": approved })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RevokeConnectDeviceRequest {
    proof_key_thumbprint: String,
}

async fn auth_revoke_connect_device_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<RevokeConnectDeviceRequest>,
) -> HttpResult<Json<Value>> {
    let _session = authenticate_environment(
        &state,
        "POST",
        &uri,
        &headers,
        &[AuthEnvironmentScope::AccessWrite],
    )?;
    let services = state.services();
    let thumbprint = payload.proof_key_thumbprint.trim().to_owned();
    let deleted = services
        .storage
        .write(|conn| auth_store::delete_connect_device(conn, &thumbprint))?;

    let now = Utc::now();
    if let Ok(active) = services.auth.list_sessions(now) {
        for item in active {
            if item.proof_key_thumbprint.as_deref() == Some(thumbprint.as_str()) {
                let _ = services.auth.revoke_session(&item.session_id, now);
            }
        }
    }

    Ok(Json(json!({ "revoked": deleted })))
}

// -----------------------------------------------------------------------------
// `mcpOAuth.*` handlers (9 endpoints)
// -----------------------------------------------------------------------------

fn supported_oauth_scopes() -> Vec<&'static str> {
    AuthEnvironmentScope::GRANTABLE
        .iter()
        .copied()
        .map(AuthEnvironmentScope::as_str)
        .collect()
}

async fn mcp_oauth_protected_resource_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> Json<Value> {
    let origin = request_origin(&headers, &state);
    Json(json!({
        "resource": format!("{origin}{}", rom_mcp::MCP_ENDPOINT),
        "authorization_servers": [origin],
        "scopes_supported": supported_oauth_scopes(),
        "bearer_methods_supported": ["header"],
        "resource_name": "Romulus MCP",
    }))
}

async fn mcp_oauth_authorization_server_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
) -> Json<Value> {
    let origin = request_origin(&headers, &state);
    Json(json!({
        "issuer": origin,
        "authorization_endpoint": format!("{origin}/oauth/mcp/authorize"),
        "token_endpoint": format!("{origin}/oauth/mcp/token"),
        "registration_endpoint": format!("{origin}/oauth/mcp/register"),
        "revocation_endpoint": format!("{origin}/oauth/mcp/revoke"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "scopes_supported": supported_oauth_scopes(),
        "authorization_response_iss_parameter_supported": true,
    }))
}

#[derive(Debug, Default, Deserialize)]
struct McpRegisterBody {
    #[serde(default)]
    client_name: Option<String>,
    #[serde(default)]
    software_id: Option<String>,
    #[serde(default)]
    redirect_uris: Vec<String>,
    #[serde(default)]
    token_endpoint_auth_method: Option<String>,
}

async fn mcp_oauth_register_handler(
    State(state): State<ServerState>,
    Json(payload): Json<McpRegisterBody>,
) -> HttpResult<Response> {
    if let Some(method) = payload.token_endpoint_auth_method.as_deref()
        && method != "none"
    {
        return Err(HttpError::json(
            StatusCode::BAD_REQUEST,
            json!({
                "error": "invalid_client_metadata",
                "error_description": "only token_endpoint_auth_method=none is supported",
            }),
        ));
    }

    let metadata = ClientMetadata {
        client_name: payload.client_name,
        redirect_uris: payload.redirect_uris,
        software_id: payload.software_id,
    };
    let registered = state
        .services()
        .mcp_oauth
        .register_client(&metadata)
        .map_err(|error| {
            let code = if error.to_string().contains("redirect URI") {
                "invalid_redirect_uri"
            } else {
                "invalid_client_metadata"
            };
            HttpError::json(
                StatusCode::BAD_REQUEST,
                json!({
                    "error": code,
                    "error_description": error.to_string(),
                }),
            )
        })?;

    let mut response = (
        StatusCode::CREATED,
        Json(json!({
            "client_id": registered.client_id.expose(),
            "client_name": registered.name,
            "redirect_uris": registered.redirect_uris,
            "grant_types": ["authorization_code"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        })),
    )
        .into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

#[derive(Debug, Default, Deserialize)]
struct McpAuthorizeRequestPayload {
    #[serde(default)]
    response_type: Option<String>,
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    redirect_uri: Option<String>,
    #[serde(default)]
    code_challenge: Option<String>,
    #[serde(default)]
    code_challenge_method: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    resource: Option<String>,
}

fn validate_mcp_authorize_payload(
    state: &ServerState,
    headers: &HeaderMap,
    payload: &McpAuthorizeRequestPayload,
) -> HttpResult<rom_runtime::auth::VerifiedAuthorization> {
    if payload.response_type.as_deref() != Some("code") {
        return Err(mcp_approval_error("response_type must be `code`"));
    }
    let client_id = payload
        .client_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| mcp_approval_error("client_id is required"))?;
    let redirect_uri = payload
        .redirect_uri
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| mcp_approval_error("redirect_uri is required"))?;
    let code_challenge = payload
        .code_challenge
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| mcp_approval_error("code_challenge is required"))?;

    let request = AuthorizationRequest {
        client_id: client_id.to_owned(),
        redirect_uri: redirect_uri.to_owned(),
        code_challenge: code_challenge.to_owned(),
        code_challenge_method: payload.code_challenge_method.clone(),
        state: payload.state.clone(),
        scope: payload.scope.clone(),
        resource: payload.resource.clone(),
    };
    let expected_resource = format!(
        "{}{}",
        request_origin(headers, state),
        rom_mcp::MCP_ENDPOINT
    );
    state
        .services()
        .mcp_oauth
        .validate_authorization(&request, Some(&expected_resource))
        .map_err(|error| mcp_approval_error(error.to_string()))
}

fn mcp_approval_error(message: impl Into<String>) -> HttpError {
    HttpError::json(
        StatusCode::BAD_REQUEST,
        json!({
            "_tag": "AuthMcpApprovalError",
            "message": message.into(),
        }),
    )
}

fn approval_csrf_token(state: &ServerState, session_id: &str) -> HttpResult<String> {
    let mut message = Vec::with_capacity(MCP_APPROVAL_CSRF_DOMAIN.len() + session_id.len());
    message.extend_from_slice(MCP_APPROVAL_CSRF_DOMAIN.as_bytes());
    message.extend_from_slice(session_id.as_bytes());
    Ok(state
        .services()
        .auth
        .signing_key()
        .sign_base64url(&message)?)
}

fn verify_approval_csrf_token(state: &ServerState, session_id: &str, token: &str) -> bool {
    let mut message = Vec::with_capacity(MCP_APPROVAL_CSRF_DOMAIN.len() + session_id.len());
    message.extend_from_slice(MCP_APPROVAL_CSRF_DOMAIN.as_bytes());
    message.extend_from_slice(session_id.as_bytes());
    state
        .services()
        .auth
        .signing_key()
        .verify_base64url(&message, token)
        .unwrap_or(false)
}

fn host_of_url(raw: &str) -> String {
    url::Url::parse(raw)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_owned))
        .unwrap_or_default()
}

fn build_approval_details_json(
    state: &ServerState,
    headers: &HeaderMap,
    verified: &rom_runtime::auth::VerifiedAuthorization,
    session: Option<&AuthenticatedSession>,
) -> HttpResult<Value> {
    let origin = request_origin(headers, state);
    let mut body = json!({
        "clientName": verified.client.name,
        "redirectHost": host_of_url(&verified.redirect_uri),
        "environmentHost": host_of_url(&origin),
    });

    if let Some(session) = session
        && session.holds(AuthEnvironmentScope::AccessWrite)
    {
        let one_click: Vec<&'static str> = AuthMcpClientAccess::ALL
            .iter()
            .copied()
            .filter(|access| {
                mcp_client_scopes(*access)
                    .into_iter()
                    .all(|scope| session.holds(scope))
            })
            .map(AuthMcpClientAccess::as_str)
            .collect();
        let csrf = approval_csrf_token(state, &session.session_id)?;
        if let Some(map) = body.as_object_mut() {
            map.insert("csrfToken".to_owned(), json!(csrf));
            map.insert("oneClickAccess".to_owned(), json!(one_click));
        }
    }

    Ok(body)
}

async fn mcp_oauth_authorize_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<McpAuthorizeRequestPayload>,
) -> HttpResult<Response> {
    let verified = validate_mcp_authorize_payload(&state, &headers, &query)?;
    let session = authenticate_environment(&state, "GET", &uri, &headers, &[]).ok();
    let details = build_approval_details_json(&state, &headers, &verified, session.as_ref())?;
    let mut response = Json(details).into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

async fn mcp_oauth_approval_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<McpAuthorizeRequestPayload>,
) -> HttpResult<Response> {
    let verified = validate_mcp_authorize_payload(&state, &headers, &payload)?;
    let session = authenticate_environment(&state, "POST", &uri, &headers, &[]).ok();
    let details = build_approval_details_json(&state, &headers, &verified, session.as_ref())?;
    let mut response = Json(details).into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

#[derive(Debug, Deserialize)]
#[serde(tag = "_tag")]
enum McpApprovalDecisionPayload {
    #[serde(rename = "deny")]
    Deny,
    #[serde(rename = "pairing-code")]
    PairingCode {
        access: AuthMcpClientAccess,
        code: String,
    },
    #[serde(rename = "browser-session")]
    BrowserSession {
        access: AuthMcpClientAccess,
        #[serde(rename = "csrfToken")]
        csrf_token: String,
    },
}

#[derive(Debug, Deserialize)]
struct McpApprovalDecisionRequest {
    authorization: McpAuthorizeRequestPayload,
    decision: McpApprovalDecisionPayload,
}

fn append_redirect_params(base_uri: &str, params: &[(&str, &str)]) -> HttpResult<String> {
    let mut parsed = url::Url::parse(base_uri)
        .map_err(|_| mcp_approval_error("redirect_uri is not a valid URL"))?;
    {
        let mut pairs = parsed.query_pairs_mut();
        for (key, value) in params {
            pairs.append_pair(key, value);
        }
    }
    Ok(parsed.to_string())
}

async fn mcp_oauth_decision_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    Json(payload): Json<McpApprovalDecisionRequest>,
) -> HttpResult<Response> {
    let verified = validate_mcp_authorize_payload(&state, &headers, &payload.authorization)?;
    let issuer = request_origin(&headers, &state);
    let now = Utc::now();

    let redirect_to = match payload.decision {
        McpApprovalDecisionPayload::Deny => {
            let mut params = vec![("error", "access_denied"), ("iss", issuer.as_str())];
            if let Some(ref st) = verified.state {
                params.push(("state", st.as_str()));
            }
            append_redirect_params(&verified.redirect_uri, &params)?
        }
        McpApprovalDecisionPayload::BrowserSession { access, csrf_token } => {
            let session = authenticate_environment(
                &state,
                "POST",
                &uri,
                &headers,
                &[AuthEnvironmentScope::AccessWrite],
            )?;
            if !verify_approval_csrf_token(&state, &session.session_id, &csrf_token) {
                return Err(mcp_approval_error("invalid CSRF token for MCP approval"));
            }
            for scope in mcp_client_scopes(access) {
                if !session.holds(scope) {
                    return Err(HttpError::scope_required(
                        scope,
                        format!(
                            "cannot grant `{access}` without holding `{}`",
                            scope.as_str()
                        ),
                    ));
                }
            }
            let approved = state.services().mcp_oauth.approve(&verified, access, now)?;
            let mut params = vec![("code", approved.code.expose()), ("iss", issuer.as_str())];
            if let Some(ref st) = approved.state {
                params.push(("state", st.as_str()));
            }
            append_redirect_params(&approved.redirect_uri, &params)?
        }
        McpApprovalDecisionPayload::PairingCode { access, code } => {
            let required = mcp_client_scopes(access);
            let required_names: Vec<String> = required
                .iter()
                .map(|scope| scope.as_str().to_owned())
                .collect();
            let exchange =
                ExchangePairingCredential::new(code.trim()).with_requested_scopes(&required_names);
            let issued = state
                .services()
                .auth
                .exchange_pairing_credential(&exchange, now)
                .map_err(|error| mcp_approval_error(error.to_string()))?;
            // Immediately revoke the transient session; the pairing code was only spent for approval.
            let _ = state
                .services()
                .auth
                .revoke_session(&issued.session_id, now);
            for scope in &required {
                if !issued.scopes.contains(scope) {
                    return Err(mcp_approval_error(format!(
                        "pairing code does not cover required scope `{}`",
                        scope.as_str()
                    )));
                }
            }
            let approved = state.services().mcp_oauth.approve(&verified, access, now)?;
            let mut params = vec![("code", approved.code.expose()), ("iss", issuer.as_str())];
            if let Some(ref st) = approved.state {
                params.push(("state", st.as_str()));
            }
            append_redirect_params(&approved.redirect_uri, &params)?
        }
    };

    let mut response = Json(json!({ "redirectTo": redirect_to })).into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

async fn mcp_oauth_token_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    body: Bytes,
) -> HttpResult<Response> {
    let fields = parse_form_or_json(&headers, &body)?;
    exchange_mcp_oauth_code(&state, &fields)
}

fn exchange_mcp_oauth_code(
    state: &ServerState,
    fields: &HashMap<String, String>,
) -> HttpResult<Response> {
    let grant_type = fields.get("grant_type").map(String::as_str).unwrap_or("");
    let code = fields.get("code").map(String::as_str).unwrap_or("");
    let redirect_uri = fields.get("redirect_uri").map(String::as_str).unwrap_or("");
    let client_id = fields.get("client_id").map(String::as_str).unwrap_or("");
    let code_verifier = fields
        .get("code_verifier")
        .map(String::as_str)
        .unwrap_or("");
    let resource = fields
        .get("resource")
        .map(String::as_str)
        .filter(|value| !value.trim().is_empty());

    let request = TokenRequest {
        grant_type,
        code,
        redirect_uri,
        client_id,
        code_verifier,
        resource,
    };

    let grant = state
        .services()
        .mcp_oauth
        .exchange_code(&request, Utc::now())
        .map_err(|error| {
            let text = error.to_string();
            let oauth_code = if text.contains("unsupported_grant_type") {
                "unsupported_grant_type"
            } else if text.contains("client id") {
                "invalid_client"
            } else if text.contains("invalid_grant") {
                "invalid_grant"
            } else {
                "invalid_request"
            };
            HttpError::json(
                StatusCode::BAD_REQUEST,
                json!({
                    "error": oauth_code,
                    "error_description": text,
                }),
            )
        })?;

    let mut response = Json(json!({
        "access_token": grant.access_token.expose(),
        "token_type": grant.token_type,
        "expires_in": grant.expires_in,
        "scope": grant.scope,
    }))
    .into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

async fn mcp_oauth_revoke_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    body: Bytes,
) -> HttpResult<Response> {
    let fields = parse_form_or_json(&headers, &body)?;
    if let Some(token) = fields
        .get("token")
        .map(String::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let now = Utc::now();
        let _ = state.services().mcp_oauth.revoke_token(token, now);
        let _ = state.services().auth.revoke_session(token, now);
    }
    let mut response = StatusCode::OK.into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

// -----------------------------------------------------------------------------
// Guest share read-only routes (`/api/guest/*`)
// -----------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct GuestQuery {
    #[serde(default)]
    share: Option<String>,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    item: Option<String>,
}

fn verify_guest_request(
    state: &ServerState,
    headers: &HeaderMap,
    query: &GuestQuery,
) -> HttpResult<GuestShareClaim> {
    let share_id = query
        .share
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            HttpError::auth_invalid(
                EnvironmentAuthInvalidReason::MissingCredential,
                None,
                "guest share id is required",
                false,
            )
        })?;

    let guest_cookie_name = format!("t3_guest_{share_id}");
    let presented_token = query
        .token
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| header_by_name(headers, "x-guest-token"))
        .or_else(|| {
            header_str(headers, &AUTHORIZATION).and_then(|raw| {
                raw.strip_prefix("Guest ")
                    .or_else(|| raw.strip_prefix("guest "))
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
            })
        })
        .or_else(|| extract_cookie(headers, &guest_cookie_name))
        .ok_or_else(|| {
            HttpError::auth_invalid(
                EnvironmentAuthInvalidReason::MissingCredential,
                None,
                "guest token is required",
                false,
            )
        })?;

    let presented_host = header_str(headers, &HOST).unwrap_or_default();

    let services = state.services();
    let Some(share_state) = services
        .guest_shares
        .get(share_id)
        .map(|entry| entry.value().clone())
    else {
        return Err(HttpError::auth_invalid(
            EnvironmentAuthInvalidReason::InvalidCredential,
            None,
            "the guest share is no longer active",
            false,
        ));
    };

    let claim = services.guest_tokens.verify(
        presented_token,
        presented_host,
        &share_state,
        &services.config.served_hostnames,
        Utc::now(),
    )?;
    Ok(claim)
}

async fn guest_thread_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<GuestQuery>,
) -> HttpResult<Response> {
    let claim = verify_guest_request(&state, &headers, &query)?;
    let services = state.services();
    let thread_id = claim.thread_id.clone();

    let (thread_json, turns, items) = services.storage.read(|conn| {
        let v2 = projections::get_v2_thread(conn, &thread_id)?;
        let v1 = if v2.is_none() {
            projections::get_thread(conn, &thread_id)?
        } else {
            None
        };
        let thread_val = if let Some(thread) = v2 {
            Some(json!({
                "id": thread.thread_id,
                "projectId": thread.project_id,
                "title": thread.title,
                "createdAt": thread.created_at,
                "updatedAt": thread.updated_at,
            }))
        } else {
            v1.map(|thread| {
                json!({
                    "id": thread.thread_id,
                    "projectId": thread.project_id,
                    "title": thread.title,
                    "createdAt": thread.created_at,
                    "updatedAt": thread.updated_at,
                })
            })
        };
        let turns = projections::list_turns(conn, &thread_id)?;
        let items = projections::list_turn_items(conn, &thread_id)?;
        Ok((thread_val, turns, items))
    })?;

    let turn_values: Vec<Value> = turns
        .into_iter()
        .map(|turn| {
            json!({
                "id": turn.run_id,
                "ordinal": turn.ordinal,
                "status": turn.status,
                "requestedAt": turn.requested_at,
                "completedAt": turn.completed_at,
            })
        })
        .collect();
    let item_values: Vec<Value> = items
        .into_iter()
        .map(|item| {
            let payload: Value =
                serde_json::from_str(&item.payload_json).unwrap_or_else(|_| json!({}));
            json!({
                "id": item.turn_item_id,
                "type": item.item_type,
                "ordinal": item.ordinal,
                "status": item.status,
                "updatedAt": item.updated_at,
                "payload": payload,
            })
        })
        .collect();

    let mut response = Json(json!({
        "shareId": claim.share_id,
        "threadId": claim.thread_id,
        "generation": claim.generation,
        "readOnly": true,
        "thread": thread_json,
        "turns": turn_values,
        "items": item_values,
    }))
    .into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

async fn guest_history_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<GuestQuery>,
) -> HttpResult<Response> {
    let claim = verify_guest_request(&state, &headers, &query)?;
    let cursor: i64 = match query.cursor.as_deref() {
        Some(raw) => raw.trim().parse::<i64>().map_err(|_| {
            HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidHistoryCursor,
                "invalid guest history cursor",
            )
        })?,
        None => i64::MAX,
    };

    let thread_id = claim.thread_id.clone();
    let items = state
        .services()
        .storage
        .read(|conn| projections::list_turn_items(conn, &thread_id))?;

    let page: Vec<Value> = items
        .into_iter()
        .filter(|item| item.ordinal < cursor)
        .map(|item| {
            let payload: Value =
                serde_json::from_str(&item.payload_json).unwrap_or_else(|_| json!({}));
            json!({
                "id": item.turn_item_id,
                "type": item.item_type,
                "ordinal": item.ordinal,
                "status": item.status,
                "updatedAt": item.updated_at,
                "payload": payload,
            })
        })
        .collect();

    let mut response = Json(json!({
        "shareId": claim.share_id,
        "threadId": claim.thread_id,
        "items": page,
        "hasMore": false,
    }))
    .into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}

async fn guest_item_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Query(query): Query<GuestQuery>,
) -> HttpResult<Response> {
    let claim = verify_guest_request(&state, &headers, &query)?;
    let item_id = query
        .item
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            HttpError::invalid_request(
                EnvironmentRequestInvalidReason::InvalidCommand,
                "guest item query parameter `item` is required",
            )
        })?
        .to_owned();

    let item = state
        .services()
        .storage
        .read(|conn| projections::get_turn_item(conn, &item_id))?;

    let Some(item) = item.filter(|row| row.thread_id == claim.thread_id) else {
        return Err(HttpError::not_found("turn item not found in shared thread"));
    };

    let payload: Value = serde_json::from_str(&item.payload_json).unwrap_or_else(|_| json!({}));
    let mut response = Json(json!({
        "id": item.turn_item_id,
        "threadId": item.thread_id,
        "type": item.item_type,
        "ordinal": item.ordinal,
        "status": item.status,
        "updatedAt": item.updated_at,
        "payload": payload,
    }))
    .into_response();
    set_no_store_headers(response.headers_mut());
    Ok(response)
}
