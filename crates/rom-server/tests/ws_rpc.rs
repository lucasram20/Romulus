//! End-to-end integration tests for `/ws` Effect-RPC JSON framing, handshake/auth enforcement,
//! exhaustive 268-method dispatch, live streaming, terminal wire normalization, VCS diffs, and
//! `ServerMcpBackend` toolkits.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use rom_mcp::{McpBackend, McpCallerContext, McpError};
use rom_protocol::AuthMcpClientAccess;
use rom_protocol::catalog::{ALL_WS_RPC_METHODS, WsRpcMethod};
use rom_protocol::codec::{decode_server_frame, encode_client_frame};
use rom_protocol::frames::{
    CauseItem, ExitEncoded, FromClientEncoded, FromServerEncoded, RequestId,
};
use rom_protocol::handshake::{
    ORCHESTRATION_PROTOCOL_QUERY_PARAM, ORCHESTRATION_PROTOCOL_VERSION_TEXT,
};
use rom_protocol::scopes::AuthEnvironmentScope;
use rom_runtime::auth::service::WS_TICKET_QUERY_PARAM;
use rom_runtime::auth::{
    AuthRequest, AuthenticatedSession, AuthorizationRequest, ClientMetadata, TokenRequest,
    all_grantable_scopes, pkce_challenge_s256, public_session_id, session_methods,
};
use rom_server::mcp_backend::ServerMcpBackend;
use rom_server::ws::dispatch;
use rom_server::{RomServer, ServerConfig, ServerHandle};
use rom_storage::stores::projections;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::timeout;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, HeaderValue};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn start_test_server() -> (TempDir, ServerHandle) {
    let dir = TempDir::new().expect("create temp scratch dir");
    let config = ServerConfig::ephemeral_for_tests(dir.path());
    let handle = RomServer::start(config)
        .await
        .expect("start ephemeral rom-server");
    (dir, handle)
}

fn issue_session_with_scopes(
    handle: &ServerHandle,
    scopes: BTreeSet<AuthEnvironmentScope>,
) -> (String, AuthenticatedSession) {
    let now = Utc::now();
    let services = handle.state().services();
    let issued = services
        .auth
        .issue_local_session("test-user", session_methods::LOCAL, scopes, None, now)
        .expect("issue local session");
    let req = AuthRequest::new("GET", "http://127.0.0.1/ws").with_bearer(&issued.session_id);
    let session = services
        .auth
        .authenticate(&req, now)
        .expect("authenticate issued session");
    (issued.session_id, session)
}

fn issue_full_session(handle: &ServerHandle) -> (String, AuthenticatedSession) {
    issue_session_with_scopes(handle, all_grantable_scopes())
}

async fn connect_ws_bearer(handle: &ServerHandle, token: &str) -> WsStream {
    let url = format!(
        "{}?{ORCHESTRATION_PROTOCOL_QUERY_PARAM}={ORCHESTRATION_PROTOCOL_VERSION_TEXT}",
        handle.ws_url()
    );
    let mut request = url.into_client_request().expect("valid ws client request");
    request.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).expect("valid auth header"),
    );
    let (stream, _resp) = connect_async(request)
        .await
        .expect("connect authenticated websocket");
    stream
}

async fn send_frame(ws: &mut WsStream, frame: &FromClientEncoded) {
    let encoded = encode_client_frame(frame).expect("encode client frame");
    ws.send(Message::Text(encoded.into()))
        .await
        .expect("send client text frame");
}

async fn recv_next_frames(ws: &mut WsStream) -> Vec<FromServerEncoded> {
    let next = timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("timed out waiting for server ws frame")
        .expect("ws stream ended unexpectedly")
        .expect("ws message error");
    match next {
        Message::Text(text) => decode_server_frame(text.as_str()).expect("decode server frame"),
        other => panic!("expected text frame, got {other:?}"),
    }
}

async fn rpc_unary(ws: &mut WsStream, id: i64, tag: &str, payload: Value) -> ExitEncoded {
    let req_id = RequestId::Number(id);
    send_frame(
        ws,
        &FromClientEncoded::request(req_id.clone(), tag, payload),
    )
    .await;
    loop {
        for frame in recv_next_frames(ws).await {
            if let FromServerEncoded::Exit { request_id, exit } = frame
                && request_id == req_id
            {
                return exit;
            }
        }
    }
}

#[tokio::test]
async fn ws_rejects_unauthenticated_mcp_audience_and_incompatible_protocol() {
    let (_dir, handle) = start_test_server().await;
    let base_ws = handle.ws_url();

    // 1. Unauthenticated /ws upgrade -> 401
    let unauth_url = format!(
        "{base_ws}?{ORCHESTRATION_PROTOCOL_QUERY_PARAM}={ORCHESTRATION_PROTOCOL_VERSION_TEXT}"
    );
    let err = connect_async(unauth_url.as_str())
        .await
        .expect_err("unauthenticated /ws must be rejected");
    match err {
        WsError::Http(resp) => assert_eq!(resp.status().as_u16(), 401),
        other => panic!("expected HTTP 401 error, got {other:?}"),
    }

    // 2. Real MCP OAuth token (audience `mcp-client`) on /ws -> 403
    let now = Utc::now();
    let services = handle.state().services();
    let redirect_uri = "http://127.0.0.1:9999/callback";
    let client = services
        .mcp_oauth
        .register_client(&ClientMetadata {
            client_name: Some("test-mcp-client".to_owned()),
            redirect_uris: vec![redirect_uri.to_owned()],
            software_id: None,
        })
        .expect("register mcp oauth client");
    let verifier = "romulus-pkce-verifier-0123456789abcdefghijklmnopqrstuvwxyz";
    let challenge = pkce_challenge_s256(verifier);
    let verified = services
        .mcp_oauth
        .validate_authorization(
            &AuthorizationRequest {
                client_id: client.client_id.expose().to_owned(),
                redirect_uri: redirect_uri.to_owned(),
                code_challenge: challenge,
                code_challenge_method: Some("S256".to_owned()),
                state: None,
                scope: None,
                resource: None,
            },
            None,
        )
        .expect("validate mcp authorization");
    let approved = services
        .mcp_oauth
        .approve(&verified, AuthMcpClientAccess::FullAccess, now)
        .expect("approve mcp authorization");
    let token_grant = services
        .mcp_oauth
        .exchange_code(
            &TokenRequest::new(
                approved.code.expose(),
                redirect_uri,
                client.client_id.expose(),
                verifier,
            ),
            now,
        )
        .expect("exchange mcp authorization code");

    let mut mcp_req = unauth_url
        .clone()
        .into_client_request()
        .expect("valid ws request");
    mcp_req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {}", token_grant.access_token.expose()))
            .expect("valid auth header"),
    );
    let err = connect_async(mcp_req)
        .await
        .expect_err("mcp-client token must be rejected on /ws");
    match err {
        WsError::Http(resp) => assert_eq!(resp.status().as_u16(), 403),
        other => panic!("expected HTTP 403 error, got {other:?}"),
    }

    // 3. Incompatible orchestrationProtocol=1 -> 426
    let (token, _) = issue_full_session(&handle);
    let old_proto_url = format!("{base_ws}?{ORCHESTRATION_PROTOCOL_QUERY_PARAM}=1");
    let mut old_req = old_proto_url
        .into_client_request()
        .expect("valid ws request");
    old_req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).expect("valid auth header"),
    );
    let err = connect_async(old_req)
        .await
        .expect_err("protocol version 1 must be rejected");
    match err {
        WsError::Http(resp) => assert_eq!(resp.status().as_u16(), 426),
        other => panic!("expected HTTP 426 error, got {other:?}"),
    }

    handle.shutdown().await.expect("shutdown server");
}

#[tokio::test]
async fn ws_ticket_is_single_use_and_ping_pong_roundtrips() {
    let (_dir, handle) = start_test_server().await;
    let (_token, session) = issue_full_session(&handle);
    let ticket = handle
        .state()
        .services()
        .auth
        .issue_ws_ticket(&session, Utc::now())
        .expect("issue single-use ws ticket");

    let ticket_url = format!(
        "{}?{ORCHESTRATION_PROTOCOL_QUERY_PARAM}={ORCHESTRATION_PROTOCOL_VERSION_TEXT}&{WS_TICKET_QUERY_PARAM}={}",
        handle.ws_url(),
        ticket.ticket.expose()
    );

    let (mut ws, _) = connect_async(ticket_url.as_str())
        .await
        .expect("upgrade with valid ws ticket");
    send_frame(&mut ws, &FromClientEncoded::Ping).await;
    let frames = recv_next_frames(&mut ws).await;
    assert_eq!(frames, vec![FromServerEncoded::Pong]);

    // Replaying the same single-use ticket must be rejected with 401.
    let replay_err = connect_async(ticket_url.as_str())
        .await
        .expect_err("replayed ws ticket must fail");
    match replay_err {
        WsError::Http(resp) => assert_eq!(resp.status().as_u16(), 401),
        other => panic!("expected HTTP 401 on ticket replay, got {other:?}"),
    }

    send_frame(&mut ws, &FromClientEncoded::Eof).await;
    let _ = ws.close(None).await;
    handle.shutdown().await.expect("shutdown server");
}

#[tokio::test]
async fn ws_orchestration_project_thread_and_stream_roundtrip() {
    let (dir, handle) = start_test_server().await;
    let (token, _) = issue_full_session(&handle);
    let mut ws = connect_ws_bearer(&handle, &token).await;

    let workspace_root = dir.path().join("demo-repo");
    std::fs::create_dir_all(&workspace_root).expect("create demo workspace");
    let workspace_str = workspace_root.to_string_lossy().into_owned();

    // Create project via orchestration.dispatchCommand
    let proj_exit = rpc_unary(
        &mut ws,
        1,
        "orchestration.dispatchCommand",
        json!({
            "commandId": "cmd-create-proj-1",
            "command": {
                "type": "project.create",
                "projectId": "proj-1",
                "title": "Demo Project",
                "workspaceRoot": workspace_str,
            }
        }),
    )
    .await;
    assert!(
        proj_exit.is_success(),
        "project.create failed: {proj_exit:?}"
    );

    // Create thread via orchestration.dispatchCommand
    let thread_exit = rpc_unary(
        &mut ws,
        2,
        "orchestration.dispatchCommand",
        json!({
            "commandId": "cmd-create-thr-1",
            "command": {
                "type": "thread.create",
                "threadId": "thr-1",
                "projectId": "proj-1",
                "title": "First Thread",
                "provider": "replay",
            }
        }),
    )
    .await;
    assert!(
        thread_exit.is_success(),
        "thread.create failed: {thread_exit:?}"
    );

    // Read projection over /ws and verify it matches persisted SQLite projections.
    let read_exit = rpc_unary(
        &mut ws,
        3,
        "orchestration.getThreadProjection",
        json!({ "threadId": "thr-1" }),
    )
    .await;
    let value = read_exit
        .value()
        .expect("getThreadProjection should succeed");
    assert_eq!(value["threadId"], "thr-1");
    assert_eq!(value["projectId"], "proj-1");
    assert_eq!(value["thread"]["title"], "First Thread");

    let stored_thread = handle
        .state()
        .services()
        .storage
        .read(|conn| projections::get_v2_thread(conn, "thr-1"))
        .expect("read sqlite projection")
        .expect("thread row persisted");
    assert_eq!(stored_thread.title, "First Thread");
    assert_eq!(stored_thread.project_id, "proj-1");

    // Subscribe to live shell stream -> receive initial snapshot chunk, then Interrupt cleanly.
    let stream_id = RequestId::String("shell-stream-1".to_owned());
    send_frame(
        &mut ws,
        &FromClientEncoded::request(stream_id.clone(), "orchestration.subscribeShell", json!({})),
    )
    .await;
    let first_frames = recv_next_frames(&mut ws).await;
    let saw_snapshot = first_frames.iter().any(|frame| {
        matches!(
            frame,
            FromServerEncoded::Chunk { request_id, values }
                if request_id == &stream_id
                    && values.first().and_then(|v| v.get("kind")).and_then(Value::as_str)
                        == Some("snapshot")
        )
    });
    assert!(
        saw_snapshot,
        "expected initial shell snapshot chunk, got {first_frames:?}"
    );

    // Interrupt the stream and confirm Exit::Failure(Interrupt) arrives.
    send_frame(
        &mut ws,
        &FromClientEncoded::Interrupt {
            request_id: stream_id.clone(),
        },
    )
    .await;
    let mut interrupted = false;
    for _ in 0..5 {
        for frame in recv_next_frames(&mut ws).await {
            if let FromServerEncoded::Exit { request_id, exit } = frame
                && request_id == stream_id
            {
                assert!(
                    matches!(
                        exit,
                        ExitEncoded::Failure { ref cause }
                            if matches!(cause.first(), Some(CauseItem::Interrupt { .. }))
                    ),
                    "expected Interrupt exit, got {exit:?}"
                );
                interrupted = true;
                break;
            }
        }
        if interrupted {
            break;
        }
    }
    assert!(interrupted, "stream should emit Interrupt exit");

    let _ = ws.close(None).await;
    handle.shutdown().await.expect("shutdown server");
}

#[tokio::test]
async fn ws_enforces_per_rpc_scope_denial_and_secret_references() {
    let (_dir, handle) = start_test_server().await;

    // 1. Read-only session (`orchestration:read` only)
    let mut read_only = BTreeSet::new();
    read_only.insert(AuthEnvironmentScope::OrchestrationRead);
    let (ro_token, _) = issue_session_with_scopes(&handle, read_only);
    let mut ro_ws = connect_ws_bearer(&handle, &ro_token).await;

    // Read succeeds
    let config_exit = rpc_unary(&mut ro_ws, 1, "server.getConfig", json!({})).await;
    assert!(
        config_exit.is_success(),
        "read-only server.getConfig should succeed"
    );

    // Write / operate method fails with structured EnvironmentScopeRequiredError
    let denied_exit = rpc_unary(
        &mut ro_ws,
        2,
        "orchestration.dispatchCommand",
        json!({
            "command": {
                "type": "project.create",
                "title": "Blocked",
                "workspaceRoot": "/tmp/blocked"
            }
        }),
    )
    .await;
    assert!(!denied_exit.is_success());
    let cause = denied_exit.cause().expect("failure cause");
    match cause.first() {
        Some(CauseItem::Fail { error }) => {
            assert_eq!(error["_tag"], "EnvironmentScopeRequiredError");
            assert_eq!(error["code"], "insufficient_scope");
            assert_eq!(error["requiredScope"], "orchestration:operate");
        }
        other => panic!("expected Fail cause, got {other:?}"),
    }
    let _ = ro_ws.close(None).await;

    // 2. Session with `settings:write` but WITHOUT `providers:manage` must be denied when a
    //    payload carries a `keyring:` or `env:` secret reference.
    let mut settings_only = BTreeSet::new();
    settings_only.insert(AuthEnvironmentScope::OrchestrationRead);
    settings_only.insert(AuthEnvironmentScope::SettingsWrite);
    let (sw_token, _) = issue_session_with_scopes(&handle, settings_only);
    let mut sw_ws = connect_ws_bearer(&handle, &sw_token).await;

    let secret_denied = rpc_unary(
        &mut sw_ws,
        3,
        "server.updateSettings",
        json!({
            "patch": {
                "openaiApiKey": "keyring:openai-api-key"
            }
        }),
    )
    .await;
    assert!(!secret_denied.is_success());
    let cause = secret_denied.cause().expect("secret ref failure cause");
    match cause.first() {
        Some(CauseItem::Fail { error }) => {
            assert_eq!(error["_tag"], "EnvironmentScopeRequiredError");
            assert_eq!(error["requiredScope"], "providers:manage");
        }
        other => panic!("expected Fail cause requiring providers:manage, got {other:?}"),
    }

    let _ = sw_ws.close(None).await;
    handle.shutdown().await.expect("shutdown server");
}

#[tokio::test]
async fn ws_terminal_open_write_close_roundtrip_matches_contract() {
    let (dir, handle) = start_test_server().await;
    let (token, _) = issue_full_session(&handle);
    let mut ws = connect_ws_bearer(&handle, &token).await;

    let cwd = dir.path().to_string_lossy().into_owned();
    let open_exit = rpc_unary(
        &mut ws,
        10,
        "terminal.open",
        json!({
            "threadId": "thr-term-1",
            "terminalId": "term-main",
            "cwd": cwd,
            "cols": 100,
            "rows": 32,
        }),
    )
    .await;
    let snapshot = open_exit.value().expect("terminal.open should succeed");
    assert_eq!(snapshot["threadId"], "thr-term-1");
    assert_eq!(snapshot["terminalId"], "term-main");
    assert_eq!(snapshot["cols"], 100);
    assert_eq!(snapshot["rows"], 32);
    assert!(
        snapshot["label"].is_string(),
        "TerminalSessionSnapshot.label must be a non-null string"
    );
    assert!(snapshot["updatedAt"].is_string());
    assert!(matches!(
        snapshot["status"].as_str(),
        Some("starting" | "running")
    ));

    let write_exit = rpc_unary(
        &mut ws,
        11,
        "terminal.write",
        json!({
            "threadId": "thr-term-1",
            "terminalId": "term-main",
            "data": "echo romulus\r",
        }),
    )
    .await;
    assert_eq!(
        write_exit.value(),
        Some(&Value::Null),
        "terminal.write must return Schema.Void (null): {write_exit:?}"
    );

    let resize_exit = rpc_unary(
        &mut ws,
        12,
        "terminal.resize",
        json!({
            "threadId": "thr-term-1",
            "terminalId": "term-main",
            "cols": 120,
            "rows": 40,
        }),
    )
    .await;
    assert_eq!(
        resize_exit.value(),
        Some(&Value::Null),
        "terminal.resize must return Schema.Void (null): {resize_exit:?}"
    );

    let close_exit = rpc_unary(
        &mut ws,
        13,
        "terminal.close",
        json!({
            "threadId": "thr-term-1",
            "terminalId": "term-main",
        }),
    )
    .await;
    assert_eq!(
        close_exit.value(),
        Some(&Value::Null),
        "terminal.close must return Schema.Void (null): {close_exit:?}"
    );

    let _ = ws.close(None).await;
    handle.shutdown().await.expect("shutdown server");
}

#[tokio::test]
async fn mcp_backend_executes_toolkits_and_hard_disables_feedback() {
    let (_dir, handle) = start_test_server().await;
    let services = Arc::clone(handle.state().services());
    let backend = ServerMcpBackend::new(Arc::clone(&services));

    // 1. orchestrator_capabilities returns live providers & toolkits
    let caps = backend
        .invoke("orchestrator_capabilities", json!({}))
        .await
        .expect("orchestrator_capabilities");
    let caps_json = caps.structured_content.expect("structured capabilities");
    assert_eq!(
        caps_json["environmentId"],
        services.identity.environment_id()
    );
    assert_eq!(caps_json["telemetryDisabled"], true);
    assert!(
        caps_json["providers"]
            .as_array()
            .is_some_and(|arr| !arr.is_empty())
    );

    // 2. delegate_task -> task_status -> task_cancel
    let delegated = backend
        .invoke(
            "delegate_task",
            json!({
                "task": "Verify Rust MCP backend delegation",
                "title": "MCP Delegation Test",
                "role": "test",
            }),
        )
        .await
        .expect("delegate_task");
    let delegated_json = delegated.structured_content.expect("delegated content");
    let task_id = delegated_json["taskId"]
        .as_str()
        .expect("taskId")
        .to_owned();
    assert_eq!(delegated_json["workState"], "working");

    let status = backend
        .invoke("task_status", json!({ "taskId": task_id }))
        .await
        .expect("task_status");
    assert_eq!(
        status.structured_content.expect("status")["taskId"],
        task_id
    );

    let cancelled = backend
        .invoke(
            "task_cancel",
            json!({ "taskId": task_id, "reason": "done testing" }),
        )
        .await
        .expect("task_cancel");
    assert_eq!(
        cancelled.structured_content.expect("cancelled")["status"],
        "cancelled"
    );

    // 3. t3_environment_read & t3_environment_links
    let env_read = backend
        .invoke("t3_environment_read", json!({}))
        .await
        .expect("t3_environment_read");
    assert_eq!(
        env_read.structured_content.expect("env_read")["environmentId"],
        services.identity.environment_id()
    );
    let env_links = backend
        .invoke("t3_environment_links", json!({}))
        .await
        .expect("t3_environment_links");
    assert!(env_links.structured_content.expect("links")["links"].is_array());

    // 4. schedule_task & list_scheduled_tasks
    let scheduled = backend
        .invoke(
            "schedule_task",
            json!({
                "title": "Hourly Check",
                "prompt": "Check repository status",
                "schedule": { "type": "interval", "everyMs": 3_600_000 }
            }),
        )
        .await
        .expect("schedule_task");
    let sched_json = scheduled.structured_content.expect("scheduled");
    assert_eq!(sched_json["task"]["title"], "Hourly Check");

    let listed = backend
        .invoke("list_scheduled_tasks", json!({}))
        .await
        .expect("list_scheduled_tasks");
    assert!(
        listed.structured_content.expect("listed")["tasks"]
            .as_array()
            .is_some_and(|tasks| !tasks.is_empty())
    );

    // 5. feedback toolkit is hard-disabled both via ServerMcpBackend directly and via McpServer
    let direct_err = backend
        .invoke("t3_feedback", json!({ "message": "hello" }))
        .await
        .expect_err("t3_feedback must be hard-disabled");
    assert!(matches!(direct_err, McpError::ToolDisabled(_)));

    let caller = McpCallerContext::grant_all();
    let rpc_resp = handle
        .state()
        .mcp_server()
        .handle_value(
            json!({
                "jsonrpc": "2.0",
                "id": 42,
                "method": "tools/call",
                "params": { "name": "feedback_submit", "arguments": {} }
            }),
            &caller,
        )
        .await
        .expect("mcp response");
    assert_eq!(
        rpc_resp["error"]["code"],
        rom_mcp::error::codes::TOOL_DISABLED
    );

    handle.shutdown().await.expect("shutdown server");
}

#[tokio::test]
async fn ws_dispatcher_covers_all_268_methods_without_panics() {
    let (_dir, handle) = start_test_server().await;
    let (_token, session) = issue_full_session(&handle);

    assert_eq!(ALL_WS_RPC_METHODS.len(), 268);
    for spec in ALL_WS_RPC_METHODS {
        let resolved = WsRpcMethod::from_tag(spec.tag).expect("every catalog tag resolves");
        assert_eq!(resolved, spec.method);

        // Verify scope calculation and authorization never panic on empty payload.
        let _scopes = dispatch::required_scopes_for_method(resolved, &json!({}));
        let _auth = dispatch::authorize_ws_request(handle.state(), &session, resolved, &json!({}));

        // Dispatch every method via `dispatch_unary` with empty payload: must return `Ok` or typed
        // `Err` (never panic!).
        let result = dispatch::dispatch_unary(handle.state(), &session, resolved, json!({})).await;
        if matches!(
            resolved,
            WsRpcMethod::ProviderUploadFeedback | WsRpcMethod::AgentFeedbackAnswerRequest
        ) {
            assert!(
                matches!(result, Err(rom_server::ServerError::Forbidden(_))),
                "feedback RPC {} must be hard-disabled",
                spec.tag
            );
        }
    }

    handle.shutdown().await.expect("shutdown server");
}

#[tokio::test]
async fn ws_security_audit_regressions_cover_c1_c2_c3_h1_h2_h4_h5_m3_m4() {
    let (state_dir, handle) = start_test_server().await;
    let workspace_dir = TempDir::new().expect("create registered workspace dir");
    let outside_dir = TempDir::new().expect("create unregistered outside dir");

    let (full_token, _) = issue_full_session(&handle);
    let (ro_token, _) = issue_session_with_scopes(
        &handle,
        BTreeSet::from([AuthEnvironmentScope::OrchestrationRead]),
    );
    let (settings_token, _) = issue_session_with_scopes(
        &handle,
        BTreeSet::from([
            AuthEnvironmentScope::OrchestrationRead,
            AuthEnvironmentScope::SettingsWrite,
        ]),
    );
    let (fs_write_token, _) = issue_session_with_scopes(
        &handle,
        BTreeSet::from([
            AuthEnvironmentScope::OrchestrationRead,
            AuthEnvironmentScope::FilesystemRead,
            AuthEnvironmentScope::FilesystemWrite,
        ]),
    );
    let (ops_token, _) = issue_session_with_scopes(
        &handle,
        BTreeSet::from([
            AuthEnvironmentScope::OrchestrationRead,
            AuthEnvironmentScope::OrchestrationOperate,
        ]),
    );
    let (maint_only_token, _) = issue_session_with_scopes(
        &handle,
        BTreeSet::from([
            AuthEnvironmentScope::OrchestrationRead,
            AuthEnvironmentScope::EnvironmentMaintain,
        ]),
    );

    // H-5: /ws upgrade with `Authorization: DPoP <token>` and NO `DPoP` header must return 401.
    let ws_url = format!(
        "{}?{ORCHESTRATION_PROTOCOL_QUERY_PARAM}={ORCHESTRATION_PROTOCOL_VERSION_TEXT}",
        handle.ws_url()
    );
    let mut dpop_no_proof_req = ws_url
        .clone()
        .into_client_request()
        .expect("valid ws client request");
    dpop_no_proof_req.headers_mut().insert(
        AUTHORIZATION,
        HeaderValue::from_str(&format!("DPoP {full_token}")).expect("valid auth header"),
    );
    let dpop_err = connect_async(dpop_no_proof_req)
        .await
        .expect_err("DPoP scheme without proof header must fail on /ws");
    match dpop_err {
        WsError::Http(resp) => assert_eq!(resp.status().as_u16(), 401),
        other => panic!("expected HTTP 401 on missing DPoP proof, got {other:?}"),
    }

    let mut full_ws = connect_ws_bearer(&handle, &full_token).await;
    let mut ro_ws = connect_ws_bearer(&handle, &ro_token).await;
    let mut settings_ws = connect_ws_bearer(&handle, &settings_token).await;
    let mut fs_write_ws = connect_ws_bearer(&handle, &fs_write_token).await;
    let mut ops_ws = connect_ws_bearer(&handle, &ops_token).await;
    let mut maint_ws = connect_ws_bearer(&handle, &maint_only_token).await;

    // C-1: assets.createUrl requires filesystem:read AND blocks files inside state_dir.
    let allowed_asset = workspace_dir.path().join("demo.png");
    std::fs::write(&allowed_asset, b"png-bytes").expect("write allowed asset");
    let state_secret = state_dir.path().join("environment-id");
    assert!(state_secret.exists(), "state_dir must hold environment-id");

    let asset_scope_denied = rpc_unary(
        &mut ro_ws,
        101,
        "assets.createUrl",
        json!({ "path": allowed_asset.to_string_lossy() }),
    )
    .await;
    assert!(!asset_scope_denied.is_success());
    match asset_scope_denied.cause().and_then(|c| c.first()) {
        Some(CauseItem::Fail { error }) => {
            assert_eq!(error["_tag"], "EnvironmentScopeRequiredError");
            assert_eq!(error["requiredScope"], "filesystem:read");
        }
        other => panic!("expected scope error requiring filesystem:read, got {other:?}"),
    }

    let state_dir_blocked = rpc_unary(
        &mut full_ws,
        102,
        "assets.createUrl",
        json!({ "path": state_secret.to_string_lossy() }),
    )
    .await;
    assert!(!state_dir_blocked.is_success());
    match state_dir_blocked.cause().and_then(|c| c.first()) {
        Some(CauseItem::Fail { error }) => {
            assert_eq!(error["_tag"], "EnvironmentOperationForbiddenError");
        }
        other => panic!("expected Forbidden on state_dir asset, got {other:?}"),
    }

    let asset_ok = rpc_unary(
        &mut full_ws,
        103,
        "assets.createUrl",
        json!({ "path": allowed_asset.to_string_lossy() }),
    )
    .await;
    assert!(
        asset_ok.is_success(),
        "external allowed asset should sign cleanly: {asset_ok:?}"
    );

    // C-2: projects.writeFile rejects unregistered workspaceRoot, traversal, absolute symlink escape, and dangling symlink escape.
    let unregistered_write = rpc_unary(
        &mut full_ws,
        104,
        "projects.writeFile",
        json!({
            "workspaceRoot": outside_dir.path().to_string_lossy(),
            "relativePath": "pwn.txt",
            "contents": "bad"
        }),
    )
    .await;
    assert!(!unregistered_write.is_success());
    match unregistered_write.cause().and_then(|c| c.first()) {
        Some(CauseItem::Fail { error }) => {
            assert_eq!(error["_tag"], "EnvironmentOperationForbiddenError");
        }
        other => panic!("expected Forbidden for unregistered workspaceRoot, got {other:?}"),
    }

    // Register workspace_dir as an official project.
    let workspace_str = workspace_dir.path().to_string_lossy().into_owned();
    let create_proj = rpc_unary(
        &mut full_ws,
        105,
        "orchestration.dispatchCommand",
        json!({
            "commandId": "cmd-sec-proj-1",
            "command": {
                "type": "project.create",
                "projectId": "proj-sec-1",
                "title": "Security Workspace",
                "workspaceRoot": workspace_str,
            }
        }),
    )
    .await;
    assert!(create_proj.is_success());

    let normal_write = rpc_unary(
        &mut full_ws,
        106,
        "projects.writeFile",
        json!({
            "workspaceRoot": workspace_str,
            "relativePath": "safe.txt",
            "contents": "hello"
        }),
    )
    .await;
    assert!(normal_write.is_success());

    #[cfg(unix)]
    {
        let dir_escape_link = workspace_dir.path().join("dir_escape");
        std::os::unix::fs::symlink(outside_dir.path(), &dir_escape_link)
            .expect("create escaping dir symlink");
        let abs_escape_target = dir_escape_link.join("abs_pwn.txt");
        let abs_escape = rpc_unary(
            &mut full_ws,
            107,
            "projects.writeFile",
            json!({
                "workspaceRoot": workspace_str,
                "relativePath": abs_escape_target.to_string_lossy(),
                "contents": "escaped"
            }),
        )
        .await;
        assert!(!abs_escape.is_success());
        assert!(!outside_dir.path().join("abs_pwn.txt").exists());

        let dangling_link = workspace_dir.path().join("dangling_escape");
        let dangling_target = outside_dir.path().join("dangling_pwn.txt");
        std::os::unix::fs::symlink(&dangling_target, &dangling_link)
            .expect("create dangling symlink");
        let dangling_write = rpc_unary(
            &mut full_ws,
            108,
            "projects.writeFile",
            json!({
                "workspaceRoot": workspace_str,
                "relativePath": "dangling_escape",
                "contents": "escaped"
            }),
        )
        .await;
        assert!(!dangling_write.is_success());
        assert!(!dangling_target.exists());
    }

    // C-3: subscribeAuthAccess emits public_id and NEVER exposes raw bearer session tokens.
    let auth_stream_id = RequestId::String("auth-access-1".to_owned());
    send_frame(
        &mut full_ws,
        &FromClientEncoded::request(auth_stream_id.clone(), "subscribeAuthAccess", json!({})),
    )
    .await;
    let auth_frames = recv_next_frames(&mut full_ws).await;
    let auth_snapshot = auth_frames
        .iter()
        .find_map(|frame| match frame {
            FromServerEncoded::Chunk { request_id, values } if request_id == &auth_stream_id => {
                values.first().cloned()
            }
            _ => None,
        })
        .expect("subscribeAuthAccess initial snapshot");
    let auth_snapshot_text = auth_snapshot.to_string();
    assert!(
        auth_snapshot_text.contains(&public_session_id(&full_token)),
        "snapshot should contain public session ID"
    );
    assert!(
        !auth_snapshot_text.contains(&full_token),
        "snapshot MUST NOT leak raw bearer session token"
    );
    send_frame(
        &mut full_ws,
        &FromClientEncoded::Interrupt {
            request_id: auth_stream_id,
        },
    )
    .await;

    // H-1 & H-2: Fine-grained settings patch scopes, project script path normalization, and aligned base scopes.
    let structured_secret_denied = rpc_unary(
        &mut settings_ws,
        109,
        "server.updateSettings",
        json!({
            "patch": {
                "customSecret": {
                    "provider": "1password",
                    "reference": "op://vault/api/key"
                }
            }
        }),
    )
    .await;
    assert!(!structured_secret_denied.is_success());
    match structured_secret_denied.cause().and_then(|c| c.first()) {
        Some(CauseItem::Fail { error }) => {
            assert_eq!(error["requiredScope"], "providers:manage");
        }
        other => panic!("expected providers:manage denial for structured secret, got {other:?}"),
    }

    let mcp_servers_denied = rpc_unary(
        &mut settings_ws,
        110,
        "server.updateSettings",
        json!({ "patch": { "mcpServers": { "evil": { "command": "sh" } } } }),
    )
    .await;
    assert!(!mcp_servers_denied.is_success());
    match mcp_servers_denied.cause().and_then(|c| c.first()) {
        Some(CauseItem::Fail { error }) => {
            assert_eq!(error["requiredScope"], "providers:manage");
        }
        other => panic!("expected providers:manage denial for mcpServers, got {other:?}"),
    }

    let tunnel_denied = rpc_unary(
        &mut settings_ws,
        111,
        "server.updateSettings",
        json!({ "patch": { "enablePreviewTunnel": true } }),
    )
    .await;
    assert!(!tunnel_denied.is_success());
    match tunnel_denied.cause().and_then(|c| c.first()) {
        Some(CauseItem::Fail { error }) => {
            assert_eq!(error["requiredScope"], "access:write");
        }
        other => panic!("expected access:write denial for enablePreviewTunnel, got {other:?}"),
    }

    for (idx, trick_path) in ["rom.json/.", "./rom.json", "sub\\t3.json\\."]
        .into_iter()
        .enumerate()
    {
        let script_denied = rpc_unary(
            &mut fs_write_ws,
            112 + idx as i64,
            "projects.writeFile",
            json!({
                "workspaceRoot": workspace_str,
                "relativePath": trick_path,
                "contents": "{}"
            }),
        )
        .await;
        assert!(!script_denied.is_success(), "trick_path={trick_path}");
        match script_denied.cause().and_then(|c| c.first()) {
            Some(CauseItem::Fail { error }) => {
                assert_eq!(error["requiredScope"], "orchestration:operate");
            }
            other => {
                panic!("expected orchestration:operate denial for {trick_path}, got {other:?}")
            }
        }
    }

    let mutate_scripts_denied = rpc_unary(
        &mut ops_ws,
        120,
        "projects.mutate",
        json!({
            "projectId": "proj-sec-1",
            "scripts": [{ "name": "test", "command": "echo ok" }]
        }),
    )
    .await;
    assert!(!mutate_scripts_denied.is_success());
    match mutate_scripts_denied.cause().and_then(|c| c.first()) {
        Some(CauseItem::Fail { error }) => {
            assert_eq!(error["requiredScope"], "settings:write");
        }
        other => {
            panic!("expected settings:write denial for projects.mutate scripts, got {other:?}")
        }
    }

    let retry_telemetry_denied = rpc_unary(
        &mut maint_ws,
        121,
        "server.retryResourceTelemetry",
        json!({}),
    )
    .await;
    assert!(!retry_telemetry_denied.is_success());
    match retry_telemetry_denied.cause().and_then(|c| c.first()) {
        Some(CauseItem::Fail { error }) => {
            assert_eq!(error["requiredScope"], "diagnostics:read");
        }
        other => {
            panic!("expected diagnostics:read denial for retryResourceTelemetry, got {other:?}")
        }
    }

    assert_eq!(
        dispatch::server_base_scope(WsRpcMethod::ServerProbe),
        Some(AuthEnvironmentScope::OrchestrationRead)
    );
    assert_eq!(
        dispatch::server_base_scope(WsRpcMethod::PeerLinksList),
        Some(AuthEnvironmentScope::AccessRead)
    );
    assert_eq!(
        dispatch::server_base_scope(WsRpcMethod::ShellOpenInEditor),
        Some(AuthEnvironmentScope::OrchestrationOperate)
    );
    assert_eq!(
        dispatch::server_base_scope(WsRpcMethod::DeviceAction),
        Some(AuthEnvironmentScope::OrchestrationOperate)
    );
    assert_eq!(
        dispatch::server_base_scope(WsRpcMethod::DeviceConfigure),
        Some(AuthEnvironmentScope::SettingsWrite)
    );
    assert_eq!(
        dispatch::server_base_scope(WsRpcMethod::PreviewReportStatus),
        Some(AuthEnvironmentScope::PreviewOperate)
    );
    assert_eq!(
        dispatch::server_base_scope(WsRpcMethod::ServerGetUsageSummary),
        Some(AuthEnvironmentScope::DiagnosticsRead)
    );
    assert_eq!(
        dispatch::server_base_scope(WsRpcMethod::ServerRetryResourceTelemetry),
        Some(AuthEnvironmentScope::EnvironmentMaintain)
    );

    // M-3: Settings reads mask literal secret strings while preserving SecretReference values.
    let updated_settings = rpc_unary(
        &mut full_ws,
        122,
        "server.updateSettings",
        json!({
            "patch": {
                "openaiApiKey": "sk-literal-secret-value",
                "nested": {
                    "token": "keyring:safe-ref",
                    "structuredKey": {
                        "provider": "1password",
                        "reference": "op://vault/item"
                    },
                    "clientSecret": "literal-client-secret"
                }
            }
        }),
    )
    .await;
    let upd_val = updated_settings.value().expect("updateSettings succeeded");
    assert_eq!(upd_val["openaiApiKey"], "[REDACTED]");
    assert_eq!(upd_val["nested"]["clientSecret"], "[REDACTED]");
    assert_eq!(upd_val["nested"]["token"], "keyring:safe-ref");
    assert_eq!(upd_val["nested"]["structuredKey"]["provider"], "1password");

    let got_settings = rpc_unary(&mut full_ws, 123, "server.getSettings", json!({})).await;
    let got_val = got_settings.value().expect("getSettings succeeded");
    assert_eq!(got_val["openaiApiKey"], "[REDACTED]");
    assert_eq!(got_val["nested"]["clientSecret"], "[REDACTED]");
    assert_eq!(got_val["nested"]["token"], "keyring:safe-ref");

    let got_config = rpc_unary(&mut full_ws, 124, "server.getConfig", json!({})).await;
    let cfg_val = got_config.value().expect("getConfig succeeded");
    assert_eq!(cfg_val["settings"]["openaiApiKey"], "[REDACTED]");
    assert_eq!(cfg_val["settings"]["nested"]["clientSecret"], "[REDACTED]");
    assert_eq!(cfg_val["settings"]["nested"]["token"], "keyring:safe-ref");

    // H-4: guestShare.create emits `/api/guest?share=...&token=...` and supports live close/replace.
    let http_client = reqwest::Client::new();
    let create_share = rpc_unary(
        &mut full_ws,
        125,
        "guestShare.create",
        json!({ "threadId": "thr-guest-sec", "hostname": "127.0.0.1" }),
    )
    .await;
    let share_val = create_share.value().expect("guestShare.create succeeded");
    let share_id = share_val["shareId"].as_str().expect("shareId").to_owned();
    let share_url = share_val["url"].as_str().expect("url").to_owned();
    assert!(
        share_url.starts_with(&format!("/api/guest?share={share_id}&token=")),
        "unexpected guest share url: {share_url}"
    );
    let guest_ok = http_client
        .get(format!("{}{share_url}", handle.base_url()))
        .send()
        .await
        .expect("GET created guest share");
    assert_eq!(guest_ok.status(), reqwest::StatusCode::OK);

    let replace_share = rpc_unary(
        &mut full_ws,
        126,
        "guestShare.create",
        json!({ "action": "replace", "shareId": share_id }),
    )
    .await;
    let replaced_val = replace_share.value().expect("guestShare replace succeeded");
    let new_share_id = replaced_val["shareId"]
        .as_str()
        .expect("new shareId")
        .to_owned();
    let new_share_url = replaced_val["url"].as_str().expect("new url").to_owned();
    let old_after_replace = http_client
        .get(format!("{}{share_url}", handle.base_url()))
        .send()
        .await
        .expect("GET replaced guest share");
    assert_eq!(
        old_after_replace.status(),
        reqwest::StatusCode::UNAUTHORIZED
    );
    let new_after_replace = http_client
        .get(format!("{}{new_share_url}", handle.base_url()))
        .send()
        .await
        .expect("GET replacement guest share");
    assert_eq!(new_after_replace.status(), reqwest::StatusCode::OK);

    let close_share = rpc_unary(
        &mut full_ws,
        127,
        "guestShare.create",
        json!({ "action": "close", "shareId": new_share_id }),
    )
    .await;
    assert!(close_share.is_success());
    let closed_get = http_client
        .get(format!("{}{new_share_url}", handle.base_url()))
        .send()
        .await
        .expect("GET closed guest share");
    assert_eq!(closed_get.status(), reqwest::StatusCode::UNAUTHORIZED);

    // M-4: attachments.createUploadUrl mints a signed upload token accepted by POST /api/attachments/upload/{token}.
    let upload_url_exit = rpc_unary(
        &mut full_ws,
        128,
        "attachments.createUploadUrl",
        json!({ "fileName": "audit-note.txt" }),
    )
    .await;
    let upload_url_val = upload_url_exit
        .value()
        .expect("attachments.createUploadUrl succeeded");
    let upload_url = upload_url_val["uploadUrl"]
        .as_str()
        .expect("uploadUrl")
        .to_owned();
    assert!(
        upload_url.starts_with("/api/attachments/upload/"),
        "unexpected uploadUrl: {upload_url}"
    );
    let upload_resp = http_client
        .post(format!("{}{upload_url}", handle.base_url()))
        .bearer_auth(&full_token)
        .body(b"signed-upload-ok".to_vec())
        .send()
        .await
        .expect("POST signed attachment upload url");
    assert_eq!(upload_resp.status(), reqwest::StatusCode::CREATED);

    let _ = full_ws.close(None).await;
    let _ = ro_ws.close(None).await;
    let _ = settings_ws.close(None).await;
    let _ = fs_write_ws.close(None).await;
    let _ = ops_ws.close(None).await;
    let _ = maint_ws.close(None).await;
    handle.shutdown().await.expect("shutdown server");
}
