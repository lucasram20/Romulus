//! End-to-end HTTP router integration tests for `crates/rom-server`.

use std::collections::BTreeSet;
use std::fs;
use std::net::SocketAddr;

use chrono::{TimeDelta, Utc};
use reqwest::{Client, StatusCode};
use rom_orchestrator::{CommandEnvelope, OrchestrationActor, OrchestrationCommand};
use rom_protocol::catalog::ALL_HTTP_ENDPOINTS;
use rom_protocol::http::{
    ENVIRONMENT_AUTH_INVALID_TAG, ENVIRONMENT_OPERATION_FORBIDDEN_TAG, EnvironmentAuthInvalidError,
};
use rom_protocol::{
    AuthEnvironmentScope, AuthMcpClientAccess, ORCHESTRATION_PROTOCOL_HEADER,
    ORCHESTRATION_PROTOCOL_VERSION_TEXT,
};
use rom_runtime::assets::{
    ASSET_CACHE_CONTROL, DOWNLOAD_CONTENT_SECURITY_POLICY, HTML_CONTENT_SECURITY_POLICY,
    SVG_CONTENT_SECURITY_POLICY, SignAssetOptions,
};
use rom_runtime::auth::{
    AuthorizationRequest, ClientMetadata, GuestShareClaim, GuestShareState, GuestShareStatus,
    MCP_CLIENT_SUBJECT, PEER_LINK_SOFTWARE_ID, TokenRequest, all_grantable_scopes,
    pkce_challenge_s256, public_session_id, session_methods,
};
use rom_runtime::scheduler::{ScheduledTask, sign_webhook_body};
use rom_server::http::{
    DESKTOP_READINESS_CHALLENGE_PARAM, DESKTOP_READINESS_PROOF_PATH, registered_http_endpoints,
};
use rom_server::{RomServer, ServerConfig};
use serde_json::{Value, json};
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn test_client() -> Client {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("build reqwest client")
}

/// Sends a raw HTTP/1.1 GET without client-side URL normalization so encoded traversal paths
/// like `/%2e%2e/secret.txt` reach the server verbatim.
async fn raw_http_get_status(addr: SocketAddr, raw_path: &str) -> u16 {
    let mut stream = TcpStream::connect(addr)
        .await
        .expect("connect raw tcp stream");
    let request = format!("GET {raw_path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write raw request");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read raw response");
    let text = String::from_utf8_lossy(&response);
    let status_line = text.lines().next().unwrap_or_default();
    status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .expect("parse HTTP status code")
}

#[test]
fn http_endpoint_inventory_covers_all_60_contract_routes() {
    let registered = registered_http_endpoints();
    assert_eq!(
        registered.len(),
        ALL_HTTP_ENDPOINTS.len(),
        "registered endpoint count must match all 60 EnvironmentHttpApi endpoints"
    );
    assert_eq!(registered.len(), 60);

    let registered_set: BTreeSet<_> = registered.iter().copied().collect();
    assert_eq!(
        registered_set.len(),
        registered.len(),
        "registered_http_endpoints must not contain duplicates"
    );

    for spec in ALL_HTTP_ENDPOINTS {
        assert!(
            registered_set.contains(&spec.id),
            "missing EnvironmentHttpApi endpoint: {} ({} {})",
            spec.id,
            spec.method,
            spec.path
        );
    }
}

#[tokio::test]
async fn health_descriptor_and_desktop_readiness_proof() {
    let dir = tempdir().expect("create temp state dir");
    let handle = RomServer::start(ServerConfig::ephemeral_for_tests(dir.path()))
        .await
        .expect("start server");
    let client = test_client();
    let expected_env_id = handle
        .state()
        .services()
        .identity
        .environment_id()
        .to_owned();

    // GET /api/health (unauthenticated)
    let health_resp = client
        .get(format!("{}/api/health", handle.base_url()))
        .send()
        .await
        .expect("GET /api/health");
    assert_eq!(health_resp.status(), StatusCode::OK);
    assert_eq!(
        health_resp
            .headers()
            .get("x-frame-options")
            .and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    assert_eq!(
        health_resp
            .headers()
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    let health: Value = health_resp.json().await.expect("parse health JSON");
    assert_eq!(health["ok"], Value::Bool(true));
    assert_eq!(health["environmentId"], json!(expected_env_id));
    assert!(health["version"].as_str().is_some_and(|v| !v.is_empty()));
    assert!(health["startedAt"].as_str().is_some_and(|v| !v.is_empty()));
    assert!(health["uptimeSeconds"].is_u64());

    // GET /.well-known/t3/environment
    let descriptor_resp = client
        .get(format!("{}/.well-known/t3/environment", handle.base_url()))
        .send()
        .await
        .expect("GET /.well-known/t3/environment");
    assert_eq!(descriptor_resp.status(), StatusCode::OK);
    let descriptor: Value = descriptor_resp.json().await.expect("parse descriptor JSON");
    assert_eq!(descriptor["environmentId"], json!(expected_env_id));
    assert_eq!(descriptor["orchestrationProtocolVersion"], json!(2));

    // GET /.well-known/t3/desktop-readiness?challenge=...
    let challenge = "launch-challenge-2026-abc123";
    let proof_resp = client
        .get(format!(
            "{}{DESKTOP_READINESS_PROOF_PATH}?{DESKTOP_READINESS_CHALLENGE_PARAM}={challenge}",
            handle.base_url()
        ))
        .send()
        .await
        .expect("GET desktop readiness proof");
    assert_eq!(proof_resp.status(), StatusCode::OK);
    let proof = proof_resp.text().await.expect("read proof text");
    assert!(
        handle
            .state()
            .services()
            .auth
            .verify_desktop_readiness_proof(challenge, &proof)
            .is_ok(),
        "proof returned by HTTP route must verify via verify_desktop_readiness_proof"
    );
    assert!(
        handle
            .state()
            .services()
            .auth
            .verify_desktop_readiness_proof("different-challenge", &proof)
            .is_err()
    );

    // Missing or oversized challenge is rejected.
    let bad_resp = client
        .get(format!(
            "{}{DESKTOP_READINESS_PROOF_PATH}",
            handle.base_url()
        ))
        .send()
        .await
        .expect("GET missing challenge");
    assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

    handle.shutdown().await.expect("shutdown server");
}

#[tokio::test]
async fn full_auth_lifecycle_and_revocation() {
    let dir = tempdir().expect("create temp state dir");
    let handle = RomServer::start(ServerConfig::ephemeral_for_tests(dir.path()))
        .await
        .expect("start server");
    let client = test_client();

    // Unauthenticated session check reports authenticated: false.
    let unauth_resp = client
        .get(format!("{}/api/auth/session", handle.base_url()))
        .send()
        .await
        .expect("GET unauthenticated session");
    assert_eq!(unauth_resp.status(), StatusCode::OK);
    let unauth_body: Value = unauth_resp.json().await.expect("parse unauth session");
    assert_eq!(unauth_body["authenticated"], Value::Bool(false));

    // Issue local admin session.
    let admin = handle
        .state()
        .services()
        .auth
        .issue_local_session(
            "local-admin",
            session_methods::LOCAL,
            all_grantable_scopes(),
            None,
            Utc::now(),
        )
        .expect("issue local admin session");

    // Verify admin session via GET /api/auth/session.
    let admin_session_resp = client
        .get(format!("{}/api/auth/session", handle.base_url()))
        .bearer_auth(&admin.session_id)
        .send()
        .await
        .expect("GET admin session");
    assert_eq!(admin_session_resp.status(), StatusCode::OK);
    let admin_session: Value = admin_session_resp
        .json()
        .await
        .expect("parse admin session");
    assert_eq!(admin_session["authenticated"], Value::Bool(true));
    assert_eq!(
        admin_session["sessionId"],
        json!(public_session_id(&admin.session_id))
    );
    assert_ne!(admin_session["sessionId"], json!(admin.session_id));

    // Mint a narrowed pairing credential via POST /api/auth/pairing-token.
    let pairing_resp = client
        .post(format!("{}/api/auth/pairing-token", handle.base_url()))
        .bearer_auth(&admin.session_id)
        .json(&json!({
            "label": "Test Mobile Device",
            "scopes": ["orchestration:read", "diagnostics:read"]
        }))
        .send()
        .await
        .expect("POST /api/auth/pairing-token");
    assert_eq!(pairing_resp.status(), StatusCode::OK);
    let pairing_body: Value = pairing_resp.json().await.expect("parse pairing token");
    let pairing_credential = pairing_body["credential"]
        .as_str()
        .expect("pairing credential")
        .to_owned();
    assert!(!pairing_credential.is_empty());

    // Exchange pairing credential via POST /oauth/token.
    let token_resp = client
        .post(format!("{}/oauth/token", handle.base_url()))
        .form(&[
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:token-exchange",
            ),
            ("subject_token", pairing_credential.as_str()),
            (
                "subject_token_type",
                "urn:t3:params:oauth:token-type:environment-bootstrap",
            ),
            (
                "requested_token_type",
                "urn:ietf:params:oauth:token-type:access_token",
            ),
            ("client_label", "Mobile Client"),
            ("client_device_type", "mobile"),
        ])
        .send()
        .await
        .expect("POST /oauth/token");
    assert_eq!(token_resp.status(), StatusCode::OK);
    let token_body: Value = token_resp.json().await.expect("parse token exchange");
    let paired_token = token_body["access_token"]
        .as_str()
        .expect("paired access token")
        .to_owned();
    assert_eq!(token_body["token_type"], json!("Bearer"));

    // Reusing the single-use pairing credential must fail with 401.
    let replay_resp = client
        .post(format!("{}/oauth/token", handle.base_url()))
        .form(&[
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:token-exchange",
            ),
            ("subject_token", pairing_credential.as_str()),
            (
                "subject_token_type",
                "urn:t3:params:oauth:token-type:environment-bootstrap",
            ),
            (
                "requested_token_type",
                "urn:ietf:params:oauth:token-type:access_token",
            ),
        ])
        .send()
        .await
        .expect("replay pairing credential");
    assert_eq!(replay_resp.status(), StatusCode::UNAUTHORIZED);

    // Narrowed session lacks access:write and cannot mint pairing links (403).
    let widen_attempt = client
        .post(format!("{}/api/auth/pairing-token", handle.base_url()))
        .bearer_auth(&paired_token)
        .json(&json!({ "scopes": ["orchestration:read"] }))
        .send()
        .await
        .expect("narrowed session pairing attempt");
    assert_eq!(widen_attempt.status(), StatusCode::FORBIDDEN);

    // Mint a WebSocket ticket via POST /api/auth/websocket-ticket.
    let ws_ticket_resp = client
        .post(format!("{}/api/auth/websocket-ticket", handle.base_url()))
        .bearer_auth(&paired_token)
        .send()
        .await
        .expect("POST /api/auth/websocket-ticket");
    assert_eq!(ws_ticket_resp.status(), StatusCode::OK);
    let ws_ticket_body: Value = ws_ticket_resp.json().await.expect("parse ws ticket");
    let ws_ticket = ws_ticket_body["ticket"]
        .as_str()
        .expect("ws ticket")
        .to_owned();
    let consumed = handle
        .state()
        .services()
        .auth
        .consume_ws_ticket(&ws_ticket, None, Utc::now())
        .expect("consume minted ws ticket");
    assert_eq!(consumed.session_id, paired_token);

    // Browser session exchange sets HttpOnly; SameSite=Lax; Path=/ cookie.
    let browser_resp = client
        .post(format!("{}/api/auth/browser-session", handle.base_url()))
        .json(&json!({ "credential": paired_token }))
        .send()
        .await
        .expect("POST /api/auth/browser-session");
    assert_eq!(browser_resp.status(), StatusCode::OK);
    let set_cookie = browser_resp
        .headers()
        .get("set-cookie")
        .and_then(|v| v.to_str().ok())
        .expect("Set-Cookie header");
    assert!(set_cookie.contains("t3_session="));
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Lax"));
    assert!(set_cookie.contains("Path=/"));

    // Admin cannot self-revoke (either by raw sessionId or public sessionId -> 403).
    for self_id in [
        admin.session_id.clone(),
        public_session_id(&admin.session_id),
    ] {
        let self_revoke = client
            .post(format!("{}/api/auth/clients/revoke", handle.base_url()))
            .bearer_auth(&admin.session_id)
            .json(&json!({ "sessionId": self_id }))
            .send()
            .await
            .expect("self revoke attempt");
        assert_eq!(self_revoke.status(), StatusCode::FORBIDDEN);
        let self_revoke_body: Value = self_revoke.json().await.expect("parse self revoke error");
        assert_eq!(
            self_revoke_body["_tag"],
            json!(ENVIRONMENT_OPERATION_FORBIDDEN_TAG)
        );
    }

    // Revoke the paired session via POST /api/auth/clients/revoke using its public sessionId.
    let revoke_resp = client
        .post(format!("{}/api/auth/clients/revoke", handle.base_url()))
        .bearer_auth(&admin.session_id)
        .json(&json!({ "sessionId": public_session_id(&paired_token) }))
        .send()
        .await
        .expect("POST /api/auth/clients/revoke");
    assert_eq!(revoke_resp.status(), StatusCode::OK);
    let revoke_body: Value = revoke_resp.json().await.expect("parse revoke response");
    assert_eq!(revoke_body["revoked"], Value::Bool(true));

    // Revoked session is rejected with 401 EnvironmentAuthInvalidError on both session and protected routes.
    let revoked_session_resp = client
        .get(format!("{}/api/auth/session", handle.base_url()))
        .bearer_auth(&paired_token)
        .send()
        .await
        .expect("GET session with revoked token");
    assert_eq!(revoked_session_resp.status(), StatusCode::UNAUTHORIZED);
    let revoked_err_json: Value = revoked_session_resp
        .json()
        .await
        .expect("parse revoked error");
    assert_eq!(
        revoked_err_json["_tag"],
        json!(ENVIRONMENT_AUTH_INVALID_TAG)
    );
    let typed_err: EnvironmentAuthInvalidError =
        serde_json::from_value(revoked_err_json).expect("deserialize EnvironmentAuthInvalidError");
    assert_eq!(typed_err.code.as_str(), "auth_invalid");

    let revoked_ticket_resp = client
        .post(format!("{}/api/auth/websocket-ticket", handle.base_url()))
        .bearer_auth(&paired_token)
        .send()
        .await
        .expect("POST ws ticket with revoked token");
    assert_eq!(revoked_ticket_resp.status(), StatusCode::UNAUTHORIZED);

    handle.shutdown().await.expect("shutdown server");
}

#[tokio::test]
async fn mcp_client_audience_rejected_on_environment_routes_and_accepted_on_mcp() {
    let dir = tempdir().expect("create temp state dir");
    let handle = RomServer::start(ServerConfig::ephemeral_for_tests(dir.path()))
        .await
        .expect("start server");
    let client = test_client();

    let admin = handle
        .state()
        .services()
        .auth
        .issue_local_session(
            "local-admin",
            session_methods::LOCAL,
            all_grantable_scopes(),
            None,
            Utc::now(),
        )
        .expect("issue admin session");

    // 1. Stateless MCP client registration.
    let redirect_uri = "http://127.0.0.1:49999/callback";
    let reg_resp = client
        .post(format!("{}/oauth/mcp/register", handle.base_url()))
        .json(&json!({
            "client_name": "Test MCP Agent",
            "redirect_uris": [redirect_uri]
        }))
        .send()
        .await
        .expect("POST /oauth/mcp/register");
    assert_eq!(reg_resp.status(), StatusCode::CREATED);
    let reg_body: Value = reg_resp.json().await.expect("parse registered client");
    let client_id = reg_body["client_id"]
        .as_str()
        .expect("client_id")
        .to_owned();

    // 2. PKCE S256 challenge + approval + decision.
    let verifier = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~";
    let challenge = pkce_challenge_s256(verifier);
    let resource = format!("{}/mcp", handle.base_url());
    let auth_payload = json!({
        "response_type": "code",
        "client_id": client_id,
        "redirect_uri": redirect_uri,
        "code_challenge": challenge,
        "code_challenge_method": "S256",
        "state": "opaque-state-1",
        "resource": resource,
    });

    let approval_resp = client
        .post(format!("{}/oauth/mcp/approval", handle.base_url()))
        .bearer_auth(&admin.session_id)
        .json(&auth_payload)
        .send()
        .await
        .expect("POST /oauth/mcp/approval");
    assert_eq!(approval_resp.status(), StatusCode::OK);
    let approval_body: Value = approval_resp.json().await.expect("parse approval details");
    let csrf_token = approval_body["csrfToken"]
        .as_str()
        .expect("csrfToken")
        .to_owned();

    let decision_resp = client
        .post(format!("{}/oauth/mcp/decision", handle.base_url()))
        .bearer_auth(&admin.session_id)
        .json(&json!({
            "authorization": auth_payload,
            "decision": {
                "_tag": "browser-session",
                "access": "read-only",
                "csrfToken": csrf_token,
            }
        }))
        .send()
        .await
        .expect("POST /oauth/mcp/decision");
    assert_eq!(decision_resp.status(), StatusCode::OK);
    let decision_body: Value = decision_resp.json().await.expect("parse decision redirect");
    let redirect_to = decision_body["redirectTo"]
        .as_str()
        .expect("redirectTo")
        .to_owned();
    let parsed_redirect = url::Url::parse(&redirect_to).expect("parse redirect URL");
    let code = parsed_redirect
        .query_pairs()
        .find(|(k, _)| k == "code")
        .map(|(_, v)| v.into_owned())
        .expect("authorization code in redirect URL");

    // 3. Exchange authorization code for `mcp-client` access token.
    let token_resp = client
        .post(format!("{}/oauth/mcp/token", handle.base_url()))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", redirect_uri),
            ("client_id", client_id.as_str()),
            ("code_verifier", verifier),
            ("resource", resource.as_str()),
        ])
        .send()
        .await
        .expect("POST /oauth/mcp/token");
    assert_eq!(token_resp.status(), StatusCode::OK);
    let token_body: Value = token_resp.json().await.expect("parse MCP token");
    let mcp_token = token_body["access_token"]
        .as_str()
        .expect("mcp access token")
        .to_owned();

    // 4. `mcp-client` token MUST be rejected with 403 on `/api/auth/session` and `/api/projects`.
    let session_reject = client
        .get(format!("{}/api/auth/session", handle.base_url()))
        .bearer_auth(&mcp_token)
        .send()
        .await
        .expect("GET /api/auth/session with mcp token");
    assert_eq!(session_reject.status(), StatusCode::FORBIDDEN);

    let projects_reject = client
        .get(format!("{}/api/projects", handle.base_url()))
        .bearer_auth(&mcp_token)
        .send()
        .await
        .expect("GET /api/projects with mcp token");
    assert_eq!(projects_reject.status(), StatusCode::FORBIDDEN);

    // 5. Same `mcp-client` token MUST be accepted on `/mcp` Streamable HTTP POST `initialize`.
    let mcp_init_resp = client
        .post(format!("{}/mcp", handle.base_url()))
        .bearer_auth(&mcp_token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "test-mcp-client", "version": "1.0.0" }
            }
        }))
        .send()
        .await
        .expect("POST /mcp initialize");
    assert_eq!(mcp_init_resp.status(), StatusCode::OK);
    assert!(
        mcp_init_resp.headers().get("mcp-session-id").is_some(),
        "/mcp initialize must return Mcp-Session-Id header"
    );
    let mcp_body: Value = mcp_init_resp.json().await.expect("parse MCP initialize");
    assert!(mcp_body.get("result").is_some());

    // Browser Origin header on `/mcp` is unconditionally refused with 403.
    let mcp_origin_reject = client
        .post(format!("{}/mcp", handle.base_url()))
        .bearer_auth(&mcp_token)
        .header("origin", "https://evil.example")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "initialize",
            "params": {}
        }))
        .send()
        .await
        .expect("POST /mcp with browser Origin");
    assert_eq!(mcp_origin_reject.status(), StatusCode::FORBIDDEN);

    // 6. A DB session with subject `mcp-client` is also rejected on `/api/auth/session` (403).
    let mcp_db_session = handle
        .state()
        .services()
        .auth
        .issue_local_session(
            MCP_CLIENT_SUBJECT,
            session_methods::MCP_CLIENT,
            [AuthEnvironmentScope::OrchestrationRead]
                .into_iter()
                .collect(),
            None,
            Utc::now(),
        )
        .expect("issue mcp-client DB session");
    let db_reject = client
        .get(format!("{}/api/auth/session", handle.base_url()))
        .bearer_auth(&mcp_db_session.session_id)
        .send()
        .await
        .expect("GET /api/auth/session with mcp DB session");
    assert_eq!(db_reject.status(), StatusCode::FORBIDDEN);

    handle.shutdown().await.expect("shutdown server");
}

#[tokio::test]
async fn signed_assets_csp_headers_file_identity_and_path_traversal() {
    let dir = tempdir().expect("create temp state dir");
    let workspace = tempdir().expect("create temp asset dir");
    let handle = RomServer::start(ServerConfig::ephemeral_for_tests(dir.path()))
        .await
        .expect("start server");
    let client = test_client();
    let signer = &handle.state().services().asset_signer;
    let expires_at = Utc::now() + TimeDelta::seconds(3_600);

    // Prepare SVG, HTML, sibling CSS, hidden .env, and parent secret file.
    let parent_secret = workspace.path().join("secret.txt");
    fs::write(&parent_secret, "TOP_SECRET").expect("write parent secret");

    let preview_dir = workspace.path().join("preview");
    fs::create_dir_all(&preview_dir).expect("create preview dir");
    let svg_path = preview_dir.join("diagram.svg");
    let html_path = preview_dir.join("index.html");
    let css_path = preview_dir.join("styles.css");
    let hidden_env = preview_dir.join(".env");
    fs::write(&svg_path, "<svg xmlns=\"http://www.w3.org/2000/svg\"/>").expect("write svg");
    fs::write(&html_path, "<!doctype html><h1>Preview</h1>").expect("write html");
    fs::write(&css_path, "body { color: black; }").expect("write css");
    fs::write(&hidden_env, "API_KEY=secret").expect("write hidden .env");

    // 1. Inline SVG -> SVG_CONTENT_SECURITY_POLICY + nosniff + private, no-store.
    let signed_svg = signer
        .sign_path(&svg_path, expires_at, SignAssetOptions::default())
        .expect("sign svg");
    let svg_resp = client
        .get(format!("{}{}", handle.base_url(), signed_svg.relative_url))
        .send()
        .await
        .expect("GET signed svg");
    assert_eq!(svg_resp.status(), StatusCode::OK);
    assert_eq!(
        svg_resp
            .headers()
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok()),
        Some(SVG_CONTENT_SECURITY_POLICY)
    );
    assert_eq!(
        svg_resp
            .headers()
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        svg_resp
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some(ASSET_CACHE_CONTROL)
    );
    assert_eq!(
        svg_resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("image/svg+xml")
    );

    // Non-HTML grant cannot access sibling files.
    let svg_sibling = client
        .get(format!(
            "{}{}/styles.css",
            handle.base_url(),
            signed_svg.relative_url
        ))
        .send()
        .await
        .expect("GET sibling via svg grant");
    assert_eq!(svg_sibling.status(), StatusCode::FORBIDDEN);

    // 2. Inline HTML -> HTML_CONTENT_SECURITY_POLICY + text/html; charset=utf-8.
    let signed_html = signer
        .sign_path(&html_path, expires_at, SignAssetOptions::default())
        .expect("sign html");
    let html_resp = client
        .get(format!("{}{}", handle.base_url(), signed_html.relative_url))
        .send()
        .await
        .expect("GET signed html");
    assert_eq!(html_resp.status(), StatusCode::OK);
    assert_eq!(
        html_resp
            .headers()
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok()),
        Some(HTML_CONTENT_SECURITY_POLICY)
    );
    assert_eq!(
        html_resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("text/html; charset=utf-8")
    );

    // HTML sub-resource inside subtree works.
    let css_resp = client
        .get(format!(
            "{}{}/styles.css",
            handle.base_url(),
            signed_html.relative_url
        ))
        .send()
        .await
        .expect("GET HTML subresource");
    assert_eq!(css_resp.status(), StatusCode::OK);
    assert_eq!(
        css_resp.text().await.expect("read css"),
        "body { color: black; }"
    );

    // Hidden segment (.env) and parent path traversal (%2e%2e/secret.txt) are rejected with 403.
    let hidden_resp = client
        .get(format!(
            "{}{}/.env",
            handle.base_url(),
            signed_html.relative_url
        ))
        .send()
        .await
        .expect("GET hidden .env via html grant");
    assert_eq!(hidden_resp.status(), StatusCode::FORBIDDEN);

    let traversal_status = raw_http_get_status(
        handle.addr(),
        &format!("{}/%2e%2e/secret.txt", signed_html.relative_url),
    )
    .await;
    assert_eq!(traversal_status, 403);

    // 3. HTML download is forced to application/octet-stream + DOWNLOAD_CONTENT_SECURITY_POLICY.
    let signed_download = signer
        .sign_path(
            &html_path,
            expires_at,
            SignAssetOptions {
                download: true,
                file_name: Some("report.html".to_owned()),
                mime_type: Some("text/html".to_owned()),
            },
        )
        .expect("sign html download");
    let dl_resp = client
        .get(format!(
            "{}{}",
            handle.base_url(),
            signed_download.relative_url
        ))
        .send()
        .await
        .expect("GET signed html download");
    assert_eq!(dl_resp.status(), StatusCode::OK);
    assert_eq!(
        dl_resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("application/octet-stream")
    );
    assert_eq!(
        dl_resp
            .headers()
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok()),
        Some(DOWNLOAD_CONTENT_SECURITY_POLICY)
    );
    assert!(
        dl_resp
            .headers()
            .get("content-disposition")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|cd| cd.starts_with("attachment; filename=\"report.html\""))
    );

    // 4. Modifying / swapping the signed file on disk invalidates the signed URL (403).
    fs::write(
        &svg_path,
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><g>swapped</g></svg>",
    )
    .expect("overwrite signed svg");
    let swapped_resp = client
        .get(format!("{}{}", handle.base_url(), signed_svg.relative_url))
        .send()
        .await
        .expect("GET swapped svg");
    assert_eq!(swapped_resp.status(), StatusCode::FORBIDDEN);

    // 5. Attachment upload assigns safe extension (.exe -> .bin) and enforces retrieval auth.
    let admin = handle
        .state()
        .services()
        .auth
        .issue_local_session(
            "local-admin",
            session_methods::LOCAL,
            all_grantable_scopes(),
            None,
            Utc::now(),
        )
        .expect("issue admin session");
    let upload_resp = client
        .post(format!(
            "{}/api/attachments/upload?fileName=installer.exe",
            handle.base_url()
        ))
        .bearer_auth(&admin.session_id)
        .body("binary-payload".as_bytes().to_vec())
        .send()
        .await
        .expect("POST /api/attachments/upload");
    assert_eq!(upload_resp.status(), StatusCode::CREATED);
    let upload_body: Value = upload_resp.json().await.expect("parse upload response");
    assert_eq!(upload_body["extension"], json!(".bin"));
    let stored_file_name = upload_body["fileName"]
        .as_str()
        .expect("stored fileName")
        .to_owned();
    let get_attachment = client
        .get(format!(
            "{}/api/attachments/{stored_file_name}",
            handle.base_url()
        ))
        .bearer_auth(&admin.session_id)
        .send()
        .await
        .expect("GET uploaded attachment");
    assert_eq!(get_attachment.status(), StatusCode::OK);
    assert_eq!(
        get_attachment
            .bytes()
            .await
            .expect("read attachment")
            .as_ref(),
        b"binary-payload"
    );

    handle.shutdown().await.expect("shutdown server");
}

#[tokio::test]
async fn guest_share_webhook_and_orchestration_routes() {
    let dir = tempdir().expect("create temp state dir");
    let handle = RomServer::start(ServerConfig::ephemeral_for_tests(dir.path()))
        .await
        .expect("start server");
    let client = test_client();
    let services = handle.state().services();

    let admin = services
        .auth
        .issue_local_session(
            "local-admin",
            session_methods::LOCAL,
            all_grantable_scopes(),
            None,
            Utc::now(),
        )
        .expect("issue admin session");

    // Seed a project and thread through the orchestrator.
    let now = Utc::now();
    services
        .orchestrator
        .dispatch(&CommandEnvelope::from_client(
            "cmd-proj-1",
            OrchestrationActor::User,
            now,
            OrchestrationCommand::ProjectCreate {
                project_id: "proj-1".to_owned(),
                title: "Romulus".to_owned(),
                workspace_root: dir.path().display().to_string(),
            },
        ))
        .expect("create project");
    services
        .orchestrator
        .dispatch(&CommandEnvelope::from_client(
            "cmd-thread-1",
            OrchestrationActor::User,
            now,
            OrchestrationCommand::ThreadCreate {
                thread_id: "thread-1".to_owned(),
                project_id: "proj-1".to_owned(),
                title: "Shared Thread".to_owned(),
                provider: "replay".to_owned(),
                provider_instance_id: None,
                runtime_mode: "full-access".to_owned(),
                interaction_mode: "default".to_owned(),
            },
        ))
        .expect("create thread");

    // Orchestration HTTP route requires x-t3-orchestration-protocol: 2.
    let missing_proto = client
        .get(format!("{}/api/orchestration/shell", handle.base_url()))
        .bearer_auth(&admin.session_id)
        .send()
        .await
        .expect("GET shell without protocol header");
    assert_eq!(missing_proto.status(), StatusCode::BAD_REQUEST);

    // Desktop WebView CORS preflight from http://tauri.localhost must permit x-rom-client
    // alongside authorization and x-t3-orchestration-protocol.
    let preflight = client
        .request(
            reqwest::Method::OPTIONS,
            format!("{}/api/orchestration/shell", handle.base_url()),
        )
        .header("Origin", "http://tauri.localhost")
        .header(
            "Access-Control-Request-Headers",
            "authorization, x-rom-client, x-t3-orchestration-protocol",
        )
        .send()
        .await
        .expect("OPTIONS /api/orchestration/shell");
    assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        preflight
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("http://tauri.localhost")
    );
    let allow_headers = preflight
        .headers()
        .get("access-control-allow-headers")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(allow_headers.contains("x-rom-client"));
    assert!(allow_headers.contains("x-t3-orchestration-protocol"));

    let shell_ok = client
        .get(format!("{}/api/orchestration/shell", handle.base_url()))
        .bearer_auth(&admin.session_id)
        .header(
            ORCHESTRATION_PROTOCOL_HEADER,
            ORCHESTRATION_PROTOCOL_VERSION_TEXT,
        )
        .send()
        .await
        .expect("GET shell with protocol header");
    assert_eq!(shell_ok.status(), StatusCode::OK);
    let shell_body: Value = shell_ok.json().await.expect("parse shell JSON");
    assert_eq!(shell_body["threads"].as_array().map(Vec::len), Some(1));
    assert_eq!(shell_body["threads"][0]["status"], json!("idle"));

    // Guest share: valid HMAC token + active share serves read-only thread, never acts as session.
    let share_state = GuestShareState::active("thread-1", "share-1", 1, "127.0.0.1");
    services
        .guest_shares
        .insert("share-1".to_owned(), share_state.clone());
    let guest_token = services
        .guest_tokens
        .issue(
            &GuestShareClaim {
                thread_id: "thread-1".to_owned(),
                share_id: "share-1".to_owned(),
                generation: 1,
                hostname: "127.0.0.1".to_owned(),
            },
            now,
        )
        .expect("issue guest token");

    let guest_resp = client
        .get(format!(
            "{}/api/guest/thread?share=share-1&token={}",
            handle.base_url(),
            guest_token.expose()
        ))
        .send()
        .await
        .expect("GET /api/guest/thread");
    assert_eq!(guest_resp.status(), StatusCode::OK);
    let guest_body: Value = guest_resp.json().await.expect("parse guest thread");
    assert_eq!(guest_body["readOnly"], Value::Bool(true));
    assert_eq!(guest_body["threadId"], json!("thread-1"));

    // Guest token must NEVER work as a normal session token.
    let guest_as_session = client
        .get(format!("{}/api/auth/session", handle.base_url()))
        .bearer_auth(guest_token.expose())
        .send()
        .await
        .expect("GET /api/auth/session with guest token");
    assert_eq!(guest_as_session.status(), StatusCode::UNAUTHORIZED);

    // Closing the share immediately invalidates the guest token.
    services.guest_shares.insert(
        "share-1".to_owned(),
        share_state.with_status(GuestShareStatus::Closed),
    );
    let closed_resp = client
        .get(format!(
            "{}/api/guest/thread?share=share-1&token={}",
            handle.base_url(),
            guest_token.expose()
        ))
        .send()
        .await
        .expect("GET closed guest share");
    assert_eq!(closed_resp.status(), StatusCode::UNAUTHORIZED);

    // Scheduled task webhook ingress: HMAC-SHA256 verification + atomic replay deduplication.
    let task = ScheduledTask {
        task_id: "hook-ci".to_owned(),
        title: "CI Hook".to_owned(),
        prompt: "Check build".to_owned(),
        enabled: true,
        schedule_json: r#"{"type":"webhook"}"#.to_owned(),
        project_id: "proj-1".to_owned(),
        workspace_strategy_json: "{}".to_owned(),
        model_selection_json: "{}".to_owned(),
        runtime_mode: "full-access".to_owned(),
        interaction_mode: "default".to_owned(),
        created_by: "user".to_owned(),
        creation_source: "web".to_owned(),
        webhook_token: Some("hook-secret-path-token".to_owned()),
        webhook_secret: Some("hmac-secret-key".to_owned()),
        ..ScheduledTask::default()
    };
    services
        .scheduler
        .create_task(task, now)
        .expect("create webhook task");

    let webhook_body = br#"{"event":"push","branch":"dev-nightly"}"#;
    let sig = sign_webhook_body("hmac-secret-key", webhook_body).expect("sign webhook body");

    let bad_sig_resp = client
        .post(format!(
            "{}/api/hooks/hook-ci/hook-secret-path-token",
            handle.base_url()
        ))
        .header("x-hub-signature-256", "sha256=0000")
        .header("x-delivery-id", "delivery-1")
        .body(webhook_body.to_vec())
        .send()
        .await
        .expect("POST webhook with bad signature");
    assert_eq!(bad_sig_resp.status(), StatusCode::UNAUTHORIZED);

    let accepted_resp = client
        .post(format!(
            "{}/api/hooks/hook-ci/hook-secret-path-token",
            handle.base_url()
        ))
        .header("x-hub-signature-256", format!("sha256={sig}"))
        .header("x-delivery-id", "delivery-1")
        .body(webhook_body.to_vec())
        .send()
        .await
        .expect("POST webhook with valid signature");
    assert_eq!(accepted_resp.status(), StatusCode::ACCEPTED);
    let accepted_body: Value = accepted_resp.json().await.expect("parse webhook response");
    assert!(
        accepted_body["deliveryId"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    );
    assert!(accepted_body.get("duplicate").is_none());

    let dup_resp = client
        .post(format!(
            "{}/api/hooks/hook-ci/hook-secret-path-token",
            handle.base_url()
        ))
        .header("x-hub-signature-256", format!("sha256={sig}"))
        .header("x-delivery-id", "delivery-1")
        .body(webhook_body.to_vec())
        .send()
        .await
        .expect("POST duplicate webhook delivery");
    assert_eq!(dup_resp.status(), StatusCode::ACCEPTED);
    let dup_body: Value = dup_resp.json().await.expect("parse duplicate response");
    assert_eq!(dup_body["duplicate"], Value::Bool(true));

    handle.shutdown().await.expect("shutdown server");
}

#[tokio::test]
async fn static_astro_dist_hosting_and_spa_fallback() {
    let state_dir = tempdir().expect("create temp state dir");
    let dist_dir = tempdir().expect("create temp astro dist dir");

    fs::write(
        dist_dir.path().join("index.html"),
        "<!doctype html><html><body>Romulus SPA</body></html>",
    )
    .expect("write index.html");
    fs::create_dir_all(dist_dir.path().join("privacy")).expect("create privacy dir");
    fs::write(
        dist_dir.path().join("privacy").join("index.html"),
        "<!doctype html><html><body>Privacy Policy</body></html>",
    )
    .expect("write privacy/index.html");
    fs::create_dir_all(dist_dir.path().join("_astro")).expect("create _astro dir");
    fs::write(
        dist_dir.path().join("_astro").join("app.1234abcd.js"),
        "console.log('romulus');",
    )
    .expect("write astro bundle");

    let config =
        ServerConfig::ephemeral_for_tests(state_dir.path()).with_static_dir(dist_dir.path());
    let handle = RomServer::start(config)
        .await
        .expect("start server with static_dir");
    let client = test_client();

    // Root index.html with frame-ancestors security headers.
    let root_resp = client
        .get(format!("{}/", handle.base_url()))
        .send()
        .await
        .expect("GET /");
    assert_eq!(root_resp.status(), StatusCode::OK);
    assert_eq!(
        root_resp
            .headers()
            .get("x-frame-options")
            .and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    assert_eq!(
        root_resp
            .headers()
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok()),
        Some("frame-ancestors 'none'")
    );
    assert!(
        root_resp
            .text()
            .await
            .expect("read index.html")
            .contains("Romulus SPA")
    );

    // Multi-page Astro route `/privacy/` and `/privacy`.
    let privacy_resp = client
        .get(format!("{}/privacy/", handle.base_url()))
        .send()
        .await
        .expect("GET /privacy/");
    assert_eq!(privacy_resp.status(), StatusCode::OK);
    assert!(
        privacy_resp
            .text()
            .await
            .expect("read privacy/index.html")
            .contains("Privacy Policy")
    );

    // Hashed Astro asset gets immutable cache control.
    let astro_js = client
        .get(format!("{}/_astro/app.1234abcd.js", handle.base_url()))
        .send()
        .await
        .expect("GET /_astro/app.1234abcd.js");
    assert_eq!(astro_js.status(), StatusCode::OK);
    assert_eq!(
        astro_js
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("public, max-age=31536000, immutable")
    );

    // Non-API SPA route falls back to index.html.
    let spa_resp = client
        .get(format!("{}/threads/thread-42", handle.base_url()))
        .send()
        .await
        .expect("GET SPA route");
    assert_eq!(spa_resp.status(), StatusCode::OK);
    assert!(
        spa_resp
            .text()
            .await
            .expect("read SPA fallback")
            .contains("Romulus SPA")
    );

    // Unknown `/api/*` MUST NOT fall back to index.html — returns JSON 404.
    let api_404 = client
        .get(format!("{}/api/does-not-exist", handle.base_url()))
        .send()
        .await
        .expect("GET unknown /api/*");
    assert_eq!(api_404.status(), StatusCode::NOT_FOUND);
    let api_404_ct = api_404
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert!(
        api_404_ct.contains("application/json"),
        "expected JSON 404 for unknown /api/* route, got {api_404_ct}"
    );

    // Encoded path traversal out of static_dir is rejected with 400.
    let traversal_status = raw_http_get_status(handle.addr(), "/%2e%2e/secret.txt").await;
    assert_eq!(traversal_status, 400);

    handle.shutdown().await.expect("shutdown server");
}

async fn raw_http_exchange(addr: SocketAddr, request_bytes: &[u8]) -> (u16, String) {
    let mut stream = TcpStream::connect(addr)
        .await
        .expect("connect raw tcp stream");
    stream
        .write_all(request_bytes)
        .await
        .expect("write raw request");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read raw response");
    let text = String::from_utf8_lossy(&response).into_owned();
    let status = text
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    (status, text)
}

#[tokio::test]
async fn security_audit_http_regressions_cover_c4_h2_h3_h4_h5_m1_m2_m4_l1_l3() {
    let state_dir = tempdir().expect("create temp state dir");
    let dist_dir = tempdir().expect("create temp dist dir");
    let workspace = tempdir().expect("create temp workspace dir");
    fs::write(
        dist_dir.path().join("index.html"),
        "<!doctype html><html><body>Romulus SPA</body></html>",
    )
    .expect("write index.html");

    // M-2: ServerConfig Debug output must redact dev_auth_token.
    let mut cfg_for_debug = ServerConfig::ephemeral_for_tests(state_dir.path());
    cfg_for_debug.dev_auth_token = Some("super-secret-dev-token-999".to_owned());
    let cfg_dbg = format!("{cfg_for_debug:?}");
    assert!(!cfg_dbg.contains("super-secret-dev-token-999"));
    assert!(cfg_dbg.contains("[REDACTED]"));

    let config =
        ServerConfig::ephemeral_for_tests(state_dir.path()).with_static_dir(dist_dir.path());
    let handle = RomServer::start(config)
        .await
        .expect("start server for security audit http tests");
    let client = test_client();
    let services = handle.state().services();
    let now = Utc::now();

    let admin = services
        .auth
        .issue_local_session(
            "local-admin",
            session_methods::LOCAL,
            all_grantable_scopes(),
            None,
            now,
        )
        .expect("issue admin session");
    let ro = services
        .auth
        .issue_local_session(
            "read-only",
            session_methods::LOCAL,
            BTreeSet::from([AuthEnvironmentScope::OrchestrationRead]),
            None,
            now,
        )
        .expect("issue read-only session");
    let ops = services
        .auth
        .issue_local_session(
            "operator",
            session_methods::LOCAL,
            BTreeSet::from([
                AuthEnvironmentScope::OrchestrationRead,
                AuthEnvironmentScope::OrchestrationOperate,
            ]),
            None,
            now,
        )
        .expect("issue operator session");
    let providers_only = services
        .auth
        .issue_local_session(
            "providers-only",
            session_methods::LOCAL,
            BTreeSet::from([
                AuthEnvironmentScope::OrchestrationRead,
                AuthEnvironmentScope::ProvidersManage,
            ]),
            None,
            now,
        )
        .expect("issue providers-only session");
    let narrow_access_writer = services
        .auth
        .issue_local_session(
            "access-writer",
            session_methods::LOCAL,
            BTreeSet::from([
                AuthEnvironmentScope::OrchestrationRead,
                AuthEnvironmentScope::AccessWrite,
            ]),
            None,
            now,
        )
        .expect("issue access-writer session");

    // Issue both a third-party FullAccess MCP OAuth token AND an official peer-link FullAccess token.
    let verifier = "romulus-http-audit-pkce-verifier-0123456789abcdefghijklmnopqrstuvwxyz";
    let challenge = pkce_challenge_s256(verifier);

    let regular_client = services
        .mcp_oauth
        .register_client(&ClientMetadata {
            client_name: Some("Third Party MCP".to_owned()),
            redirect_uris: vec!["http://127.0.0.1:4201/callback".to_owned()],
            software_id: None,
        })
        .expect("register regular mcp client");
    let regular_auth = services
        .mcp_oauth
        .validate_authorization(
            &AuthorizationRequest {
                client_id: regular_client.client_id.expose().to_owned(),
                redirect_uri: "http://127.0.0.1:4201/callback".to_owned(),
                code_challenge: challenge.clone(),
                code_challenge_method: Some("S256".to_owned()),
                state: None,
                scope: None,
                resource: None,
            },
            None,
        )
        .expect("validate regular auth");
    let regular_approved = services
        .mcp_oauth
        .approve(&regular_auth, AuthMcpClientAccess::FullAccess, now)
        .expect("approve regular");
    let regular_mcp_token = services
        .mcp_oauth
        .exchange_code(
            &TokenRequest::new(
                regular_approved.code.expose(),
                "http://127.0.0.1:4201/callback",
                regular_client.client_id.expose(),
                verifier,
            ),
            now,
        )
        .expect("exchange regular mcp code")
        .access_token
        .expose()
        .to_owned();

    let peer_client = services
        .mcp_oauth
        .register_client(&ClientMetadata {
            client_name: Some(PEER_LINK_SOFTWARE_ID.to_owned()),
            redirect_uris: vec!["http://127.0.0.1:4202/callback".to_owned()],
            software_id: Some(PEER_LINK_SOFTWARE_ID.to_owned()),
        })
        .expect("register peer mcp client");
    let peer_auth = services
        .mcp_oauth
        .validate_authorization(
            &AuthorizationRequest {
                client_id: peer_client.client_id.expose().to_owned(),
                redirect_uri: "http://127.0.0.1:4202/callback".to_owned(),
                code_challenge: challenge,
                code_challenge_method: Some("S256".to_owned()),
                state: None,
                scope: None,
                resource: None,
            },
            None,
        )
        .expect("validate peer auth");
    let peer_approved = services
        .mcp_oauth
        .approve(&peer_auth, AuthMcpClientAccess::FullAccess, now)
        .expect("approve peer");
    let peer_mcp_token = services
        .mcp_oauth
        .exchange_code(
            &TokenRequest::new(
                peer_approved.code.expose(),
                "http://127.0.0.1:4202/callback",
                peer_client.client_id.expose(),
                verifier,
            ),
            now,
        )
        .expect("exchange peer mcp code")
        .access_token
        .expose()
        .to_owned();

    // C-4: POST /api/peer-link/client-pairing rejects Origin, third-party MCP tokens, and scope widening.
    let origin_rejected = client
        .post(format!(
            "{}/api/peer-link/client-pairing",
            handle.base_url()
        ))
        .bearer_auth(&admin.session_id)
        .header("origin", "https://evil.example")
        .json(&json!({
            "clientLabel": "Browser Attack",
            "scopes": ["orchestration:read"]
        }))
        .send()
        .await
        .expect("POST peer-link pairing with Origin");
    assert_eq!(origin_rejected.status(), StatusCode::FORBIDDEN);

    let third_party_rejected = client
        .post(format!(
            "{}/api/peer-link/client-pairing",
            handle.base_url()
        ))
        .bearer_auth(&regular_mcp_token)
        .json(&json!({
            "clientLabel": "Escalation Attempt",
            "scopes": ["orchestration:read"]
        }))
        .send()
        .await
        .expect("POST peer-link pairing with regular mcp token");
    assert_eq!(third_party_rejected.status(), StatusCode::FORBIDDEN);

    let widen_rejected = client
        .post(format!(
            "{}/api/peer-link/client-pairing",
            handle.base_url()
        ))
        .bearer_auth(&narrow_access_writer.session_id)
        .json(&json!({
            "clientLabel": "Widening Attempt",
            "scopes": ["providers:manage"]
        }))
        .send()
        .await
        .expect("POST peer-link pairing widening scope");
    assert_eq!(widen_rejected.status(), StatusCode::FORBIDDEN);

    let peer_link_ok = client
        .post(format!(
            "{}/api/peer-link/client-pairing",
            handle.base_url()
        ))
        .bearer_auth(&peer_mcp_token)
        .json(&json!({
            "clientLabel": "Peer Client",
            "scopes": ["orchestration:read"]
        }))
        .send()
        .await
        .expect("POST peer-link pairing with official peer token");
    assert_eq!(peer_link_ok.status(), StatusCode::OK);

    // H-2: POST /api/projects/mutate with `scripts` requires settings:write in addition to orchestration:operate.
    let project_payload = json!({
        "type": "project.create",
        "projectId": "proj-scripts-h2",
        "title": "Scripts Project",
        "workspaceRoot": workspace.path().display().to_string(),
        "scripts": [{ "name": "build", "command": "echo hi" }]
    });
    let scripts_denied = client
        .post(format!("{}/api/projects/mutate", handle.base_url()))
        .bearer_auth(&ops.session_id)
        .json(&project_payload)
        .send()
        .await
        .expect("POST projects/mutate scripts without settings:write");
    assert_eq!(scripts_denied.status(), StatusCode::FORBIDDEN);

    let scripts_allowed = client
        .post(format!("{}/api/projects/mutate", handle.base_url()))
        .bearer_auth(&admin.session_id)
        .json(&project_payload)
        .send()
        .await
        .expect("POST projects/mutate scripts with admin");
    assert_eq!(scripts_allowed.status(), StatusCode::OK);

    // H-2: Voice cloud endpoints enforce orchestration:operate and providers:manage + settings:write.
    for (method_kind, path) in [
        ("GET", "/api/voice/cloud/keys"),
        ("GET", "/api/voice/cloud/openrouter/models"),
        ("POST", "/api/voice/cloud/openai/transcribe"),
    ] {
        let ro_req = if method_kind == "GET" {
            client.get(format!("{}{path}", handle.base_url()))
        } else {
            client
                .post(format!("{}{path}", handle.base_url()))
                .body(b"audio-bytes".to_vec())
        };
        let ro_resp = ro_req
            .bearer_auth(&ro.session_id)
            .send()
            .await
            .expect("voice request with ro");
        assert_eq!(ro_resp.status(), StatusCode::FORBIDDEN, "path={path}");
    }
    let voice_keys_ops = client
        .get(format!("{}/api/voice/cloud/keys", handle.base_url()))
        .bearer_auth(&ops.session_id)
        .send()
        .await
        .expect("voice keys with ops");
    assert_eq!(voice_keys_ops.status(), StatusCode::OK);

    let voice_set_denied = client
        .post(format!("{}/api/voice/cloud/openai/key", handle.base_url()))
        .bearer_auth(&providers_only.session_id)
        .json(&json!({ "key": "sk-test-voice-key" }))
        .send()
        .await
        .expect("voice set key missing settings:write");
    assert_eq!(voice_set_denied.status(), StatusCode::FORBIDDEN);

    let voice_set_ok = client
        .post(format!("{}/api/voice/cloud/openai/key", handle.base_url()))
        .bearer_auth(&admin.session_id)
        .json(&json!({ "key": "sk-test-voice-key" }))
        .send()
        .await
        .expect("voice set key with admin");
    assert_eq!(voice_set_ok.status(), StatusCode::NO_CONTENT);

    // H-3: POST /oauth/mcp/revoke immediately invalidates stateless MCP OAuth tokens on /mcp.
    let mcp_before = client
        .post(format!("{}/mcp", handle.base_url()))
        .bearer_auth(&regular_mcp_token)
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .send()
        .await
        .expect("POST /mcp before revoke");
    assert_eq!(mcp_before.status(), StatusCode::OK);

    let revoke_mcp = client
        .post(format!("{}/oauth/mcp/revoke", handle.base_url()))
        .form(&[("token", regular_mcp_token.as_str())])
        .send()
        .await
        .expect("POST /oauth/mcp/revoke");
    assert_eq!(revoke_mcp.status(), StatusCode::OK);

    let mcp_after = client
        .post(format!("{}/mcp", handle.base_url()))
        .bearer_auth(&regular_mcp_token)
        .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }))
        .send()
        .await
        .expect("POST /mcp after revoke");
    assert_eq!(mcp_after.status(), StatusCode::UNAUTHORIZED);

    // H-4: Spoofed X-Forwarded-Host must NEVER bypass guest hostname validation.
    let share_state = GuestShareState::active("thread-h4", "share-h4", 1, "127.0.0.1");
    services
        .guest_shares
        .insert("share-h4".to_owned(), share_state);
    let guest_token = services
        .guest_tokens
        .issue(
            &GuestShareClaim {
                thread_id: "thread-h4".to_owned(),
                share_id: "share-h4".to_owned(),
                generation: 1,
                hostname: "127.0.0.1".to_owned(),
            },
            now,
        )
        .expect("issue guest token");
    let spoofed_guest_req = format!(
        "GET /api/guest/thread?share=share-h4&token={} HTTP/1.1\r\nHost: evil.example:1234\r\nX-Forwarded-Host: 127.0.0.1\r\nConnection: close\r\n\r\n",
        guest_token.expose()
    );
    let (spoofed_status, _) = raw_http_exchange(handle.addr(), spoofed_guest_req.as_bytes()).await;
    assert_eq!(spoofed_status, 401);

    // H-5: `Authorization: DPoP <mcp_token>` without a `DPoP` proof header returns 401 (no bearer fallback).
    let dpop_missing_proof = client
        .get(format!("{}/api/links/thread/history", handle.base_url()))
        .header("authorization", format!("DPoP {peer_mcp_token}"))
        .send()
        .await
        .expect("GET peer history with DPoP scheme and no proof");
    assert_eq!(dpop_missing_proof.status(), StatusCode::UNAUTHORIZED);

    // M-1: HTML subresource serving rejects non-preview extensions (.rs, .toml) with 403.
    let preview_dir = workspace.path().join("preview-m1");
    fs::create_dir_all(&preview_dir).expect("create preview-m1 dir");
    let html_path = preview_dir.join("index.html");
    fs::write(&html_path, "<!doctype html><h1>M1</h1>").expect("write html");
    fs::write(preview_dir.join("secret.rs"), "fn secret() {}").expect("write rs");
    fs::write(preview_dir.join("Cargo.toml"), "[package]").expect("write toml");
    let signed_html = services
        .asset_signer
        .sign_path(
            &html_path,
            now + TimeDelta::seconds(3_600),
            SignAssetOptions::default(),
        )
        .expect("sign html");
    for disallowed in ["secret.rs", "Cargo.toml"] {
        let resp = client
            .get(format!(
                "{}{}/{disallowed}",
                handle.base_url(),
                signed_html.relative_url
            ))
            .send()
            .await
            .expect("GET disallowed html subresource");
        assert_eq!(resp.status(), StatusCode::FORBIDDEN, "file={disallowed}");
    }

    // M-4: Forged unsigned attachment upload token is rejected with 401.
    let forged_upload = client
        .post(format!(
            "{}/api/attachments/upload/forged-unsigned-token",
            handle.base_url()
        ))
        .bearer_auth(&admin.session_id)
        .body(b"bad-upload".to_vec())
        .send()
        .await
        .expect("POST forged attachment upload token");
    assert_eq!(forged_upload.status(), StatusCode::UNAUTHORIZED);

    // L-1: Non-UTF-8 Origin header on /mcp is rejected with 403.
    let mut non_utf8_origin = b"POST /mcp HTTP/1.1\r\nHost: ".to_vec();
    non_utf8_origin.extend_from_slice(handle.addr().to_string().as_bytes());
    non_utf8_origin.extend_from_slice(b"\r\nOrigin: ");
    non_utf8_origin.extend_from_slice(&[0xff, 0xfe]);
    non_utf8_origin.extend_from_slice(
        b"\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    );
    let (non_utf8_status, _) = raw_http_exchange(handle.addr(), &non_utf8_origin).await;
    assert_eq!(non_utf8_status, 403);

    // L-3: Percent-encoded reserved backend prefix `/%61pi/does-not-exist` returns JSON 404 (not SPA index.html).
    let encoded_api_req = format!(
        "GET /%61pi/does-not-exist HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        handle.addr()
    );
    let (encoded_api_status, encoded_api_raw) =
        raw_http_exchange(handle.addr(), encoded_api_req.as_bytes()).await;
    assert_eq!(encoded_api_status, 404);
    assert!(!encoded_api_raw.contains("Romulus SPA"));

    handle.shutdown().await.expect("shutdown server");
}
