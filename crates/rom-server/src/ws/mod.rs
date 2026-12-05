//! WebSocket `/ws` upgrade handler, pre-upgrade authentication/audience/protocol enforcement, and
//! Effect-RPC JSON dispatcher over all 268 `WsRpcMethod`s.

mod codec_loop;
pub mod dispatch;
pub(crate) mod git_terminal;
pub(crate) mod orchestration;
pub(crate) mod providers_runtime;
mod streams;

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::extract::ws::WebSocketUpgrade;
use axum::http::header::{AUTHORIZATION, COOKIE, HOST};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use chrono::Utc;
use rom_protocol::handshake::{ORCHESTRATION_PROTOCOL_VERSION, WsHandshakeQuery};
use rom_protocol::http::{
    ENVIRONMENT_AUTH_INVALID_TAG, ENVIRONMENT_OPERATION_FORBIDDEN_TAG,
    ENVIRONMENT_REQUEST_INVALID_TAG, EnvironmentHttpErrorCode,
};
use rom_runtime::auth::service::WS_TICKET_QUERY_PARAM;
use rom_runtime::auth::{
    AuthRequest, AuthenticatedSession, DPOP_HEADER_NAME, DpopProofInput, SESSION_COOKIE_NAME,
};
use serde_json::json;

use crate::state::ServerState;

/// Builds the `/ws` WebSocket sub-router mounted by `http::build_router`.
pub fn ws_router() -> Router<ServerState> {
    Router::new().route("/ws", get(ws_upgrade))
}

async fn ws_upgrade(
    State(state): State<ServerState>,
    headers: HeaderMap,
    uri: Uri,
    ws: WebSocketUpgrade,
) -> Response {
    let raw_query = uri.query().unwrap_or("");
    let handshake = match WsHandshakeQuery::parse(raw_query) {
        Ok(parsed) => parsed,
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "_tag": ENVIRONMENT_REQUEST_INVALID_TAG,
                    "code": EnvironmentHttpErrorCode::InvalidRequest.as_str(),
                    "message": error.to_string(),
                })),
            )
                .into_response();
        }
    };

    let session = match authenticate_ws_upgrade(&state, &headers, &uri, raw_query) {
        Ok(session) => session,
        Err(response) => return response,
    };

    if session.is_mcp_client() {
        return forbidden_response("mcp-client tokens may only access /mcp and cannot open /ws");
    }

    if let Err(error) = handshake.validate() {
        return (
            StatusCode::UPGRADE_REQUIRED,
            Json(json!({
                "code": "orchestration_protocol_incompatible",
                "message": error.to_string(),
                "orchestrationProtocolVersion": ORCHESTRATION_PROTOCOL_VERSION,
            })),
        )
            .into_response();
    }

    let capabilities = handshake.client_capabilities().clone();
    ws.on_upgrade(move |socket| codec_loop::run_connection(socket, state, session, capabilities))
}

#[allow(clippy::result_large_err)]
fn authenticate_ws_upgrade(
    state: &ServerState,
    headers: &HeaderMap,
    uri: &Uri,
    raw_query: &str,
) -> Result<AuthenticatedSession, Response> {
    let services = state.services();
    let now = Utc::now();
    let absolute_url = ws_absolute_url(&headers_origin(headers, state), uri);
    let dpop_proof = header_str(headers, DPOP_HEADER_NAME);

    if let Some(ticket) = extract_query_param(raw_query, WS_TICKET_QUERY_PARAM) {
        let thumbprint = if let Some(proof) = dpop_proof {
            let input = DpopProofInput::new(Some(proof), "GET", &absolute_url);
            match services.auth.dpop_verifier().verify(&input, now) {
                Ok(verified) => Some(verified.thumbprint),
                Err(failure) => return Err(unauthorized_response(&failure.to_string())),
            }
        } else {
            None
        };
        return services
            .auth
            .consume_ws_ticket(&ticket, thumbprint.as_deref(), now)
            .map_err(|error| unauthorized_response(&error.to_string()));
    }

    let bearer = extract_bearer_or_dpop_token(headers);
    if let Some(token) = bearer
        && services.mcp_oauth.verify_access_token(token, now).is_ok()
    {
        return Err(forbidden_response(
            "mcp-client tokens may only access /mcp and cannot open /ws",
        ));
    }

    let session_cookie = extract_cookie(headers, SESSION_COOKIE_NAME);
    let mut auth_req = AuthRequest::new("GET", &absolute_url);
    if let Some(token) = bearer {
        auth_req = auth_req.with_bearer(token);
    }
    if let Some(cookie) = session_cookie {
        auth_req = auth_req.with_session_cookie(cookie);
    }
    if let Some(proof) = dpop_proof {
        auth_req = auth_req.with_dpop_proof(proof);
    }

    services
        .auth
        .authenticate(&auth_req, now)
        .map_err(|error| unauthorized_response(&error.to_string()))
}

fn unauthorized_response(message: &str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "_tag": ENVIRONMENT_AUTH_INVALID_TAG,
            "code": EnvironmentHttpErrorCode::AuthInvalid.as_str(),
            "message": message,
        })),
    )
        .into_response()
}

fn forbidden_response(message: &str) -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "_tag": ENVIRONMENT_OPERATION_FORBIDDEN_TAG,
            "code": EnvironmentHttpErrorCode::OperationForbidden.as_str(),
            "message": message,
        })),
    )
        .into_response()
}

fn extract_query_param(raw_query: &str, name: &str) -> Option<String> {
    if raw_query.is_empty() {
        return None;
    }
    let parsed = url::Url::parse(&format!("http://localhost/ws?{raw_query}")).ok()?;
    parsed
        .query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
        .filter(|value| !value.trim().is_empty())
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn extract_bearer_or_dpop_token(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get(AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, token) = raw.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("dpop") {
        let token = token.trim();
        if !token.is_empty() {
            return Some(token);
        }
    }
    None
}

fn extract_cookie<'a>(headers: &'a HeaderMap, cookie_name: &str) -> Option<&'a str> {
    for header in headers.get_all(COOKIE) {
        let Ok(raw) = header.to_str() else {
            continue;
        };
        for pair in raw.split(';') {
            let Some((name, value)) = pair.trim().split_once('=') else {
                continue;
            };
            if name.trim() == cookie_name {
                let value = value.trim();
                if !value.is_empty() {
                    return Some(value);
                }
            }
        }
    }
    None
}

fn headers_origin(headers: &HeaderMap, state: &ServerState) -> String {
    let scheme = header_str(headers, "x-forwarded-proto")
        .and_then(|raw| raw.split(',').next())
        .map(str::trim)
        .filter(|proto| matches!(*proto, "http" | "https"))
        .unwrap_or("http");
    let host = header_str(headers, "x-forwarded-host")
        .or_else(|| headers.get(HOST).and_then(|value| value.to_str().ok()))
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

fn ws_absolute_url(origin: &str, uri: &Uri) -> String {
    format!("{origin}{}", uri.path())
}
