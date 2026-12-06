//! Phase 5 end-to-end Milestone 1 `statev2.sqlite` upgrade & single-origin hosting verification.
//!
//! Copies `crates/rom-storage/fixtures/statev2-baseline.sqlite` into a temporary directory
//! (never touching `~/.rom/userdata` or `~/.t3/userdata`), seeds authentic Milestone 1 project,
//! thread, message, and settings records, boots a real disk-backed `RomServer`, verifies lossless
//! HTTP/WebSocket queries + mutations + restart persistence, and verifies single-origin static
//! Astro asset hosting alongside `/api/*` and `/ws`.

use std::path::PathBuf;
use std::time::Duration;

use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use rom_protocol::codec::{decode_server_frame, encode_client_frame};
use rom_protocol::frames::{ExitEncoded, FromClientEncoded, FromServerEncoded, RequestId};
use rom_protocol::handshake::{
    ORCHESTRATION_PROTOCOL_QUERY_PARAM, ORCHESTRATION_PROTOCOL_VERSION_TEXT,
};
use rom_runtime::auth::{ServerMode, all_grantable_scopes, session_methods};
use rom_server::{RomServer, ServerConfig, ServerHandle};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::timeout;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, HeaderValue};

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

fn baseline_fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../rom-storage/fixtures/statev2-baseline.sqlite")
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

async fn rpc_unary_ok(ws: &mut WsStream, id: i64, tag: &str, payload: Value) -> Value {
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
                return match exit {
                    ExitEncoded::Success { value } => value,
                    other => panic!("RPC `{tag}` failed unexpectedly: {other:?}"),
                };
            }
        }
    }
}

fn issue_full_token(handle: &ServerHandle) -> String {
    let issued = handle
        .state()
        .services()
        .auth
        .issue_local_session(
            "upgrade-test-user",
            session_methods::LOCAL,
            all_grantable_scopes(),
            None,
            Utc::now(),
        )
        .expect("issue full local session");
    issued.session_id
}

#[tokio::test]
async fn milestone1_statev2_upgrades_losslessly_and_serves_single_origin_astro() {
    let temp = TempDir::new().expect("create temp dir");
    let state_dir = temp.path().join("userdata");
    let workspace_dir = temp.path().join("legacy-workspace");
    let static_dir = temp.path().join("astro-dist");

    std::fs::create_dir_all(&state_dir).expect("create temp state dir");
    std::fs::create_dir_all(&workspace_dir).expect("create temp workspace dir");
    std::fs::create_dir_all(static_dir.join("privacy")).expect("create static privacy dir");
    std::fs::create_dir_all(static_dir.join("licenses")).expect("create static licenses dir");

    std::fs::write(
        static_dir.join("index.html"),
        "<!doctype html><html><body><div id=\"rom-root\">Romulus Astro</div></body></html>",
    )
    .expect("write index.html");
    std::fs::write(
        static_dir.join("privacy/index.html"),
        "<!doctype html><html><body><h1>Romulus Privacy</h1></body></html>",
    )
    .expect("write privacy/index.html");
    std::fs::write(
        static_dir.join("licenses/index.html"),
        "<!doctype html><html><body><h1>MIT License</h1></body></html>",
    )
    .expect("write licenses/index.html");

    // 1. Copy Milestone 1 baseline SQLite fixture into temp state_dir (never ~/.rom/userdata).
    let db_path = state_dir.join("statev2.sqlite");
    std::fs::copy(baseline_fixture_path(), &db_path).expect("copy statev2-baseline.sqlite fixture");

    // 2. Seed authentic Milestone 1 historical rows directly via rusqlite BEFORE RomServer boots.
    let ts = "2026-12-01T09:30:00.000Z";
    let workspace_root = workspace_dir.to_string_lossy().into_owned();
    let baseline_migration_count: i64 = {
        let conn = rusqlite::Connection::open(&db_path).expect("open copied M1 sqlite");
        let migration_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM effect_sql_migrations", [], |row| {
                row.get(0)
            })
            .expect("count baseline migrations");
        assert!(
            migration_count >= 120,
            "expected Milestone 1 migration ledger (>=120 rows), got {migration_count}"
        );

        conn.execute(
            "INSERT INTO projection_projects (
                project_id, title, workspace_root, scripts_json, created_at, updated_at, deleted_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)",
            rusqlite::params![
                "proj-m1-legacy",
                "Legacy M1 Repo",
                workspace_root,
                "[]",
                ts,
                ts
            ],
        )
        .expect("insert legacy M1 project");

        conn.execute(
            "INSERT INTO orchestration_v2_projection_threads (
                thread_id, project_id, title, default_provider, runtime_mode, interaction_mode,
                active_provider_thread_id, created_at, updated_at, archived_at, deleted_at, payload_json
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, ?8, NULL, NULL, ?9)",
            rusqlite::params![
                "thr-m1-legacy",
                "proj-m1-legacy",
                "Historical Milestone 1 Thread",
                "claudeAgent",
                "auto-accept-edits",
                "default",
                ts,
                ts,
                r#"{"branch":"main","worktreePath":null}"#
            ],
        )
        .expect("insert legacy M1 v2 thread");

        conn.execute(
            "INSERT INTO projection_thread_messages (
                message_id, thread_id, turn_id, role, text, is_streaming, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7)",
            rusqlite::params![
                "msg-m1-user",
                "thr-m1-legacy",
                "turn-m1-1",
                "user",
                "Preserve my Milestone 1 history across the Rust upgrade.",
                ts,
                ts
            ],
        )
        .expect("insert legacy user message");

        conn.execute(
            "INSERT INTO projection_thread_messages (
                message_id, thread_id, turn_id, role, text, is_streaming, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7)",
            rusqlite::params![
                "msg-m1-assistant",
                "thr-m1-legacy",
                "turn-m1-1",
                "assistant",
                "Milestone 1 history preserved losslessly.",
                ts,
                ts
            ],
        )
        .expect("insert legacy assistant message");

        migration_count
    };

    // Seed Milestone 1 settings.json alongside statev2.sqlite.
    std::fs::write(
        state_dir.join("settings.json"),
        serde_json::to_string_pretty(&json!({
            "theme": "dark",
            "locale": "en",
            "customFlag": "m1-preserved"
        }))
        .expect("serialize M1 settings"),
    )
    .expect("write M1 settings.json");

    // 3. Boot disk-backed RomServer against the upgraded Milestone 1 state_dir.
    let build_config = || {
        let mut config = ServerConfig::in_state_dir(&state_dir);
        config.port = 0;
        config.in_memory = false;
        config.mode = ServerMode::Production;
        config.static_dir = Some(static_dir.clone());
        config.served_hostnames = vec!["localhost".to_owned(), "127.0.0.1".to_owned()];
        config
    };

    let handle = RomServer::start(build_config())
        .await
        .expect("boot RomServer against Milestone 1 statev2.sqlite");

    // 4. Verify single-origin static Astro hosting + SPA fallback + API boundary.
    let http = reqwest::Client::new();
    let root_resp = http
        .get(format!("{}/", handle.base_url()))
        .send()
        .await
        .expect("GET /");
    assert_eq!(root_resp.status(), 200);
    assert!(
        root_resp
            .text()
            .await
            .expect("root body")
            .contains("Romulus Astro")
    );

    let privacy_resp = http
        .get(format!("{}/privacy", handle.base_url()))
        .send()
        .await
        .expect("GET /privacy");
    assert_eq!(privacy_resp.status(), 200);
    assert!(
        privacy_resp
            .text()
            .await
            .expect("privacy body")
            .contains("Romulus Privacy")
    );

    let spa_resp = http
        .get(format!("{}/threads/thr-m1-legacy", handle.base_url()))
        .send()
        .await
        .expect("GET deep SPA route");
    assert_eq!(spa_resp.status(), 200);
    assert!(
        spa_resp
            .text()
            .await
            .expect("spa body")
            .contains("Romulus Astro")
    );

    let missing_api = http
        .get(format!("{}/api/nonexistent-endpoint", handle.base_url()))
        .send()
        .await
        .expect("GET missing /api path");
    assert_eq!(missing_api.status(), 404);

    // 5. Connect over WebSocket Effect-RPC and verify Milestone 1 data loads losslessly.
    let token = issue_full_token(&handle);
    let mut ws = connect_ws_bearer(&handle, &token).await;

    // 5a. Shell snapshot contains legacy project + thread.
    let stream_id = RequestId::Number(1);
    send_frame(
        &mut ws,
        &FromClientEncoded::request(stream_id.clone(), "orchestration.subscribeShell", json!({})),
    )
    .await;
    let first_frames = recv_next_frames(&mut ws).await;
    let stream_item = first_frames
        .iter()
        .find_map(|frame| match frame {
            FromServerEncoded::Chunk { request_id, values } if request_id == &stream_id => {
                values.first()
            }
            _ => None,
        })
        .expect("initial shell snapshot chunk");
    assert_eq!(
        stream_item.get("kind").and_then(Value::as_str),
        Some("snapshot")
    );
    let snapshot = stream_item.get("snapshot").expect("nested snapshot object");
    assert_eq!(
        snapshot.get("schemaVersion").and_then(Value::as_u64),
        Some(2)
    );

    let projects = snapshot
        .get("projects")
        .and_then(Value::as_array)
        .expect("snapshot projects array");
    assert!(
        projects.iter().any(|p| {
            p.get("id").and_then(Value::as_str) == Some("proj-m1-legacy")
                && p.get("title").and_then(Value::as_str) == Some("Legacy M1 Repo")
        }),
        "expected legacy project in snapshot: {projects:?}"
    );

    let threads = snapshot
        .get("threads")
        .and_then(Value::as_array)
        .expect("snapshot threads array");
    assert!(
        threads.iter().any(|t| {
            t.get("id").and_then(Value::as_str) == Some("thr-m1-legacy")
                && t.get("title").and_then(Value::as_str) == Some("Historical Milestone 1 Thread")
        }),
        "expected legacy thread in snapshot: {threads:?}"
    );
    send_frame(
        &mut ws,
        &FromClientEncoded::Interrupt {
            request_id: stream_id,
        },
    )
    .await;

    // 5b. Thread projection preserves historical messages losslessly.
    let projection = rpc_unary_ok(
        &mut ws,
        2,
        "orchestration.getThreadProjection",
        json!({ "threadId": "thr-m1-legacy" }),
    )
    .await;
    let messages = projection
        .get("messages")
        .and_then(Value::as_array)
        .expect("thread projection messages");
    assert_eq!(messages.len(), 2);
    assert!(messages.iter().any(|m| {
        m.get("messageId").and_then(Value::as_str) == Some("msg-m1-user")
            && m.get("text").and_then(Value::as_str)
                == Some("Preserve my Milestone 1 history across the Rust upgrade.")
    }));
    assert!(messages.iter().any(|m| {
        m.get("messageId").and_then(Value::as_str) == Some("msg-m1-assistant")
            && m.get("text").and_then(Value::as_str)
                == Some("Milestone 1 history preserved losslessly.")
    }));

    // 5c. Milestone 1 settings.json and zero-telemetry server config load cleanly.
    let settings_val = rpc_unary_ok(&mut ws, 3, "server.getSettings", json!({})).await;
    assert_eq!(
        settings_val.get("customFlag").and_then(Value::as_str),
        Some("m1-preserved")
    );
    assert_eq!(
        settings_val.get("theme").and_then(Value::as_str),
        Some("dark")
    );

    let config_val = rpc_unary_ok(&mut ws, 4, "server.getConfig", json!({})).await;
    assert_eq!(
        config_val
            .get("telemetry")
            .and_then(|t| t.get("enabled"))
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        config_val
            .get("telemetry")
            .and_then(|t| t.get("localTracesOnly"))
            .and_then(Value::as_bool),
        Some(true)
    );

    // 6. Dispatch a new Milestone 2 thread on top of the upgraded M1 database.
    let created = rpc_unary_ok(
        &mut ws,
        5,
        "orchestration.dispatchCommand",
        json!({
            "command": {
                "type": "thread.create",
                "threadId": "thr-m2-post-upgrade",
                "projectId": "proj-m1-legacy",
                "title": "Milestone 2 Post-Upgrade Thread",
                "provider": "replay"
            }
        }),
    )
    .await;
    assert!(
        created.get("sequence").and_then(Value::as_i64).is_some(),
        "expected sequence in dispatch receipt: {created:?}"
    );

    drop(ws);
    handle.shutdown().await.expect("shut down first server");

    // 7. Reboot a second RomServer against the same state_dir and confirm zero data loss.
    let handle2 = RomServer::start(build_config())
        .await
        .expect("reboot RomServer against upgraded statev2.sqlite");
    let token2 = issue_full_token(&handle2);
    let mut ws2 = connect_ws_bearer(&handle2, &token2).await;

    let legacy_after_reboot = rpc_unary_ok(
        &mut ws2,
        10,
        "orchestration.getThreadProjection",
        json!({ "threadId": "thr-m1-legacy" }),
    )
    .await;
    assert_eq!(
        legacy_after_reboot
            .get("messages")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(2)
    );

    let m2_after_reboot = rpc_unary_ok(
        &mut ws2,
        11,
        "orchestration.getThreadProjection",
        json!({ "threadId": "thr-m2-post-upgrade" }),
    )
    .await;
    assert_eq!(
        m2_after_reboot
            .get("thread")
            .and_then(|t| t.get("title"))
            .and_then(Value::as_str),
        Some("Milestone 2 Post-Upgrade Thread")
    );

    drop(ws2);
    handle2.shutdown().await.expect("shut down second server");

    // 8. Verify Milestone 1 migration ledger remained untouched and intact.
    let conn = rusqlite::Connection::open(&db_path).expect("reopen sqlite");
    let final_migration_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM effect_sql_migrations", [], |row| {
            row.get(0)
        })
        .expect("count final migrations");
    assert_eq!(final_migration_count, baseline_migration_count);
}
