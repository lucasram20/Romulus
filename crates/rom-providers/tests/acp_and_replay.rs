//! Offline conformance tests for the ACP v1/v2 core, the bundled model manifest,
//! the SHA-256 verified registry installer, the Replay provider, and the
//! `ProviderRegistry`.
//!
//! Nothing here spawns a provider CLI or touches the network: every assertion
//! runs against in-memory frames, bundled assets, or a temporary directory.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use tempfile::tempdir;
use tokio::sync::mpsc;

use rom_providers::acp::{
    AcpAdapterConfig, AcpInitializeResponse, AcpProviderAdapter, JsonRpcId, JsonRpcMessage,
    METHOD_NOT_FOUND, PROTOCOL_VERSION_V1, SESSION_RETRYING_METHOD, SUPPORTED_PROTOCOL_VERSION,
    auto_approves, available_commands_from, classify_acp_error, classify_frame,
    current_model_id_from, encode_error, encode_notification, encode_request, encode_response,
    initialize_params, is_supported_protocol_version, is_transient_acp_error, mcp_servers_payload,
    models_from, modes_from, negotiate_protocol_version, next_protocol_version, permission_outcome,
    sanitize_acp_error_message, select_permission_option, session_cancel_params,
    session_list_params, session_new_params, session_prompt_params, supported_protocol_versions,
    token_usage_from,
};
use rom_providers::acp::{
    ManagedInstallLayout, install_bytes, platform_target, sha256_hex, uninstall_version,
    verify_file_sha256,
};
use rom_providers::adapter::{
    McpBridgeInjection, PermissionDecision, ProviderAdapter, ProviderDescriptor,
    ProviderDriverKind, ProviderEvent, ProviderSessionHandle, RuntimeMode, SessionStartRequest,
    TurnRequest,
};
use rom_providers::error::{ProviderError, ProviderResult};
use rom_providers::manifest::{
    ModelManifest, REMOTE_MODEL_MANIFEST_URL, ensure_remote_refresh_allowed,
    remote_refresh_enabled, validate_manifest_url,
};
use rom_providers::registry::{ProviderRegistry, manifest_key_for_kind};
use rom_providers::replay::{ReplayProviderAdapter, ReplayScenario, ReplayStep};

fn session_request(session_id: &str) -> SessionStartRequest {
    SessionStartRequest {
        session_id: session_id.to_string(),
        thread_id: "thread-1".to_string(),
        cwd: PathBuf::from("/work"),
        model: None,
        runtime_mode: RuntimeMode::ApprovalRequired,
        options: BTreeMap::new(),
        env: BTreeMap::new(),
        mcp_servers: Vec::new(),
        resume_provider_session_id: None,
    }
}

fn turn_request(session_id: &str, turn_id: &str, prompt: &str) -> TurnRequest {
    TurnRequest {
        session_id: session_id.to_string(),
        turn_id: turn_id.to_string(),
        prompt: prompt.to_string(),
        model: None,
        options: BTreeMap::new(),
        attachments: Vec::new(),
    }
}

fn drain(receiver: &mut mpsc::Receiver<ProviderEvent>) -> Vec<ProviderEvent> {
    let mut events = Vec::new();
    while let Ok(event) = receiver.try_recv() {
        events.push(event);
    }
    events
}

fn text_chunks(events: &[ProviderEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Bundled offline model manifest
// ---------------------------------------------------------------------------

#[test]
fn bundled_manifest_parses_and_validates() {
    let manifest = ModelManifest::bundled().expect("bundled manifest must parse");
    assert_eq!(manifest.version, 1);
    assert!(manifest.provider_keys().contains(&"claudeAgent"));
    assert!(manifest.provider_keys().contains(&"codex"));
    assert!(!manifest.models_for_provider("claudeAgent").is_empty());
    assert!(!manifest.current_models_for_provider("codex").is_empty());
    // The bundled copy is embedded, so validation must pass without any network.
    assert!(manifest.validate().is_ok());
}

#[test]
fn manifest_lookup_helpers_resolve_models_and_aliases() {
    let manifest = ModelManifest::bundled().expect("bundled manifest must parse");
    assert_eq!(
        manifest.default_chat_model("claudeAgent"),
        Some("claude-opus-5-5")
    );
    assert_eq!(manifest.default_chat_model("codex"), None);
    assert_eq!(manifest.default_chat_model("unknown-provider"), None);

    let by_slug = manifest
        .resolve_model_alias("claudeAgent", "claude-opus-5-5")
        .expect("slug resolves");
    assert_eq!(by_slug.name, "Claude Opus 5.5");
    let by_alias = manifest
        .resolve_model_alias("claudeAgent", "opus")
        .expect("alias resolves");
    assert_eq!(by_alias.slug, "claude-opus-5-5");
    assert!(
        manifest
            .resolve_model_alias("claudeAgent", "not-a-model")
            .is_none()
    );
    assert!(manifest.resolve_model_alias("codex", "opus").is_none());
    assert!(manifest.models_for_provider("nope").is_empty());
}

#[test]
fn manifest_rejects_duplicate_slugs_and_dangling_references() {
    let duplicate = json!({
        "version": 1,
        "providers": {
            "codex": {
                "models": [
                    { "slug": "gpt-6", "name": "GPT-6" },
                    { "slug": "gpt-6", "name": "GPT-6 duplicate" }
                ]
            }
        }
    });
    let error = ModelManifest::parse_str(&duplicate.to_string()).expect_err("duplicate slugs");
    assert!(matches!(error, ProviderError::Manifest(_)));

    let unknown_profile = json!({
        "version": 1,
        "providers": {
            "codex": {
                "models": [{ "slug": "gpt-6", "name": "GPT-6", "profile": "missing" }]
            }
        }
    });
    let error = ModelManifest::parse_str(&unknown_profile.to_string()).expect_err("bad profile");
    assert!(matches!(error, ProviderError::Manifest(_)));

    let unknown_default = json!({
        "version": 1,
        "providers": {
            "codex": {
                "defaults": { "chat": "gpt-9" },
                "models": [{ "slug": "gpt-6", "name": "GPT-6" }]
            }
        }
    });
    let error = ModelManifest::parse_str(&unknown_default.to_string()).expect_err("bad default");
    assert!(matches!(error, ProviderError::Manifest(_)));

    assert!(ModelManifest::parse_str("{").is_err());
}

#[test]
fn manifest_remote_refresh_is_disabled_by_default() {
    assert!(!remote_refresh_enabled(None));
    assert!(!remote_refresh_enabled(Some("")));
    assert!(!remote_refresh_enabled(Some("0")));
    assert!(!remote_refresh_enabled(Some("false")));
    assert!(!remote_refresh_enabled(Some("yes")));
    assert!(remote_refresh_enabled(Some("true")));
    assert!(remote_refresh_enabled(Some(" 1 ")));

    // Off by default means the pure gate refuses before any HTTP client exists.
    let error = ensure_remote_refresh_allowed(None).expect_err("refresh is opt-in");
    assert!(matches!(error, ProviderError::Manifest(_)));
    assert!(ensure_remote_refresh_allowed(Some("0")).is_err());
    assert_eq!(
        ensure_remote_refresh_allowed(Some("1")).expect("opted in"),
        REMOTE_MODEL_MANIFEST_URL
    );

    // Only the exact upstream is allow-listed, so no other origin can be fetched.
    assert!(validate_manifest_url(REMOTE_MODEL_MANIFEST_URL).is_ok());
    assert!(validate_manifest_url("https://example.invalid/manifest.json").is_err());
    assert!(
        validate_manifest_url(
            "https://raw.githubusercontent.com/lucasram20/Romulus/dev-nightly/crates/rom-providers/assets/model-manifest.json"
        )
        .is_err()
    );
    // The legacy upstream is rejected by the same exact-match allow-list.
    assert!(
        validate_manifest_url(&format!(
            "https://raw.githubusercontent.com/{}/{}/main/manifest.json",
            "pingdotgg", "t3code"
        ))
        .is_err()
    );
}

#[test]
fn manifest_hydrates_provider_models_with_profile_options() {
    let manifest = ModelManifest::bundled().expect("bundled manifest must parse");

    let options = manifest.model_options("claudeAgent", "claude-opus-5-5");
    let effort = options
        .iter()
        .find(|option| option.id == "effort")
        .expect("effort option");
    assert!(effort.values.contains(&"ultrathink".to_string()));
    assert_eq!(effort.default.as_deref(), Some("medium"));
    let fast_mode = options
        .iter()
        .find(|option| option.id == "fastMode")
        .expect("fastMode option");
    assert_eq!(
        fast_mode.values,
        vec!["true".to_string(), "false".to_string()]
    );
    assert!(manifest.model_options("codex", "gpt-6.1-sol").is_empty());

    let models = manifest.provider_models("claudeAgent");
    let opus = models
        .iter()
        .find(|model| model.id == "claude-opus-5-5")
        .expect("hydrated model");
    assert_eq!(opus.label.as_deref(), Some("Claude Opus 5.5"));
    assert_eq!(opus.context_window, Some(1_000_000));
    assert!(opus.supports_streaming);
    assert!(manifest.provider_models("nope").is_empty());
}

// ---------------------------------------------------------------------------
// JSON-RPC 2.0 NDJSON framing
// ---------------------------------------------------------------------------

#[test]
fn jsonrpc_ndjson_frames_round_trip() {
    let line = encode_request(
        &JsonRpcId::Number(7),
        "session/new",
        json!({ "cwd": "/work" }),
    )
    .expect("encode request");
    assert!(line.contains("\"jsonrpc\":\"2.0\""));
    match classify_frame(&line).expect("request frame") {
        JsonRpcMessage::Request(request) => {
            assert_eq!(request.id, JsonRpcId::Number(7));
            assert_eq!(request.method, "session/new");
            assert_eq!(request.params, json!({ "cwd": "/work" }));
        }
        other => panic!("expected a request frame, got {other:?}"),
    }
    // A line written to a pipe carries a trailing newline; classification trims it.
    assert!(classify_frame(&format!("{line}\n")).is_some());
    assert!(classify_frame("not json at all").is_none());
    assert!(classify_frame("{}").is_none());

    let notification = encode_notification("session/cancel", json!({ "sessionId": "s-1" }))
        .expect("encode notification");
    match classify_frame(&notification).expect("notification frame") {
        JsonRpcMessage::Notification(notification) => {
            assert_eq!(notification.method, "session/cancel");
            assert_eq!(notification.params, json!({ "sessionId": "s-1" }));
        }
        other => panic!("expected a notification frame, got {other:?}"),
    }

    let response = encode_response(
        &JsonRpcId::Text("perm-1".to_string()),
        json!({ "ok": true }),
    )
    .expect("encode response");
    match classify_frame(&response).expect("response frame") {
        JsonRpcMessage::Response(response) => {
            assert_eq!(response.id, JsonRpcId::Text("perm-1".to_string()));
            assert_eq!(response.result, Some(json!({ "ok": true })));
            assert!(!response.is_error());
        }
        other => panic!("expected a response frame, got {other:?}"),
    }

    let error = encode_error(
        &JsonRpcId::Number(3),
        METHOD_NOT_FOUND,
        "unsupported method",
    )
    .expect("encode error");
    match classify_frame(&error).expect("error frame") {
        JsonRpcMessage::Response(response) => {
            assert!(response.is_error());
            assert_eq!(
                response.error.as_ref().map(|error| error.code),
                Some(METHOD_NOT_FOUND)
            );
        }
        other => panic!("expected an error response frame, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// ACP v2 negotiation with automatic v1 fallback
// ---------------------------------------------------------------------------

#[test]
fn acp_v2_initialize_falls_back_to_v1() {
    assert_eq!(
        supported_protocol_versions(),
        [SUPPORTED_PROTOCOL_VERSION, PROTOCOL_VERSION_V1]
    );
    assert_eq!(
        next_protocol_version(SUPPORTED_PROTOCOL_VERSION),
        Some(PROTOCOL_VERSION_V1)
    );
    assert_eq!(next_protocol_version(PROTOCOL_VERSION_V1), None);
    assert!(!is_supported_protocol_version(0));
    assert!(is_supported_protocol_version(PROTOCOL_VERSION_V1));
    assert!(is_supported_protocol_version(SUPPORTED_PROTOCOL_VERSION));

    let params = initialize_params(SUPPORTED_PROTOCOL_VERSION, "romulus", "0.2.0");
    assert_eq!(params["protocolVersion"], json!(2));
    assert_eq!(params["clientInfo"]["name"], json!("romulus"));

    // A v2 agent answers v2.
    assert_eq!(
        negotiate_protocol_version(SUPPORTED_PROTOCOL_VERSION, &json!({ "protocolVersion": 2 })),
        2
    );
    // A v1 agent answering a v2 request downgrades automatically.
    assert_eq!(
        negotiate_protocol_version(SUPPORTED_PROTOCOL_VERSION, &json!({ "protocolVersion": 1 })),
        1
    );
    // A v1 agent that omits the field keeps the requested generation.
    assert_eq!(
        negotiate_protocol_version(SUPPORTED_PROTOCOL_VERSION, &json!({})),
        SUPPORTED_PROTOCOL_VERSION
    );
    // A string-typed generation is still understood.
    assert_eq!(
        negotiate_protocol_version(
            SUPPORTED_PROTOCOL_VERSION,
            &json!({ "protocolVersion": "1" })
        ),
        1
    );

    let parsed = AcpInitializeResponse::from_value(&json!({
        "protocolVersion": 1,
        "agentCapabilities": { "loadSession": true },
    }));
    assert_eq!(parsed.protocol_version, Some(1));
    assert!(parsed.agent_capabilities.is_some());
    assert!(
        AcpInitializeResponse::from_value(&json!({}))
            .protocol_version
            .is_none()
    );
}

// ---------------------------------------------------------------------------
// Permission arbitration
// ---------------------------------------------------------------------------

#[test]
fn acp_permission_options_are_arbitrated_by_runtime_mode() {
    let options: Value = json!([
        { "optionId": "allow_once", "kind": "allow_once", "name": "Allow once" },
        { "optionId": "allow_always", "kind": "allow_always", "name": "Always allow" },
        { "optionId": "reject_once", "kind": "reject_once", "name": "Reject" },
        { "optionId": "reject_always", "kind": "reject_always", "name": "Always reject" }
    ]);
    assert_eq!(
        select_permission_option(&options, true, false).as_deref(),
        Some("allow_once")
    );
    assert_eq!(
        select_permission_option(&options, true, true).as_deref(),
        Some("allow_always")
    );
    assert_eq!(
        select_permission_option(&options, false, false).as_deref(),
        Some("reject_once")
    );
    assert_eq!(
        select_permission_option(&options, false, true).as_deref(),
        Some("reject_always")
    );
    assert_eq!(select_permission_option(&json!([]), true, false), None);

    assert!(auto_approves(RuntimeMode::Auto, "run command"));
    assert!(auto_approves(RuntimeMode::FullAccess, "run command"));
    assert!(!auto_approves(
        RuntimeMode::ApprovalRequired,
        "edit src/main.rs"
    ));
    assert!(auto_approves(
        RuntimeMode::AutoAcceptEdits,
        "edit src/main.rs"
    ));
    assert!(!auto_approves(RuntimeMode::AutoAcceptEdits, "run command"));

    let allowed = permission_outcome(true, Some("allow_once"), None);
    assert_eq!(allowed["outcome"]["outcome"], json!("selected"));
    assert_eq!(allowed["outcome"]["optionId"], json!("allow_once"));
    let denied = permission_outcome(false, None, Some("blocked by policy"));
    assert_eq!(denied["outcome"]["outcome"], json!("cancelled"));
    assert_eq!(denied["outcome"]["reason"], json!("blocked by policy"));
}

// ---------------------------------------------------------------------------
// MCP stdio bridge injection
// ---------------------------------------------------------------------------

#[test]
fn acp_mcp_stdio_bridge_injection_serializes() {
    let stdio_server = McpBridgeInjection {
        server_name: "romulus".to_string(),
        command: "/usr/local/bin/rom-mcp".to_string(),
        args: vec!["--stdio".to_string()],
        env: BTreeMap::from([("ROM_MCP_TOKEN".to_string(), "secret".to_string())]),
        http_url: None,
    };
    let http_server = McpBridgeInjection {
        server_name: "romulus-http".to_string(),
        command: "rom-mcp".to_string(),
        args: Vec::new(),
        env: BTreeMap::new(),
        http_url: Some("http://127.0.0.1:7411/mcp".to_string()),
    };
    let payload = mcp_servers_payload(&[stdio_server.clone(), http_server]);
    assert_eq!(
        payload,
        json!([
            {
                "name": "romulus",
                "command": "/usr/local/bin/rom-mcp",
                "args": ["--stdio"],
                "env": { "ROM_MCP_TOKEN": "secret" }
            },
            {
                "name": "romulus-http",
                "command": "rom-mcp",
                "args": [],
                "env": {},
                "url": "http://127.0.0.1:7411/mcp"
            }
        ])
    );

    let params = session_new_params(Path::new("/work"), &[stdio_server]);
    assert_eq!(params["cwd"], json!("/work"));
    assert_eq!(params["mcpServers"][0]["name"], json!("romulus"));
    assert_eq!(
        params["mcpServers"][0]["env"]["ROM_MCP_TOKEN"],
        json!("secret")
    );
}

#[test]
fn acp_session_payloads_match_the_wire_contract() {
    assert_eq!(
        session_prompt_params("ext-1", "hello"),
        json!({ "sessionId": "ext-1", "prompt": [{ "type": "text", "text": "hello" }] })
    );
    assert_eq!(
        session_cancel_params("ext-1"),
        json!({ "sessionId": "ext-1" })
    );
    assert_eq!(session_list_params(None), json!({}));
    assert_eq!(
        session_list_params(Some(Path::new("/work"))),
        json!({ "cwd": "/work" })
    );

    let usage = token_usage_from(&json!({
        "stopReason": "end_turn",
        "usage": {
            "inputTokens": 11,
            "outputTokens": 7,
            "cacheReadTokens": 2,
            "costUsd": 0.25
        }
    }))
    .expect("usage is reported");
    assert_eq!(usage.input_tokens, 11);
    assert_eq!(usage.output_tokens, 7);
    assert_eq!(usage.cache_read_tokens, 2);
    assert_eq!(usage.cost_usd, Some(0.25));
    assert!(token_usage_from(&json!({})).is_none());

    assert_eq!(
        available_commands_from(&json!({
            "availableCommands": [{ "name": "review" }, { "name": "test" }]
        })),
        vec!["review".to_string(), "test".to_string()]
    );
    let models = models_from(&json!({
        "models": {
            "currentModelId": "sonnet",
            "availableModels": [{ "modelId": "sonnet", "name": "Sonnet" }]
        }
    }));
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "sonnet");
    assert_eq!(models[0].label.as_deref(), Some("Sonnet"));
    assert_eq!(
        current_model_id_from(&json!({ "models": { "currentModelId": "sonnet" } })).as_deref(),
        Some("sonnet")
    );
    assert_eq!(
        modes_from(&json!({
            "modes": { "availableModes": [{ "id": "ask" }, { "id": "code" }] }
        })),
        vec!["ask".to_string(), "code".to_string()]
    );
}

#[test]
fn acp_adapter_config_selects_the_negotiation_start() {
    let registry_config =
        AcpAdapterConfig::acp_registry("acp:mistral-vibe", PathBuf::from("/opt/vibe/acp"));
    assert_eq!(
        registry_config.initial_protocol_version(),
        SUPPORTED_PROTOCOL_VERSION
    );
    assert_eq!(
        registry_config
            .clone()
            .with_acp_v2(false)
            .initial_protocol_version(),
        PROTOCOL_VERSION_V1
    );
    let adapter = AcpProviderAdapter::new(registry_config.with_display_name("Mistral Vibe"));
    assert_eq!(adapter.provider_instance_id(), "acp:mistral-vibe");
    assert_eq!(adapter.driver_kind(), ProviderDriverKind::AcpRegistry);
    assert_eq!(adapter.config().display_name, "Mistral Vibe");

    let local = AcpAdapterConfig::acp_local("acp:local", PathBuf::from("/opt/agent"));
    assert_eq!(local.driver_kind, ProviderDriverKind::AcpLocal);
    assert_eq!(
        AcpProviderAdapter::new(local).driver_kind(),
        ProviderDriverKind::AcpLocal
    );
}

#[tokio::test]
async fn acp_adapter_reports_no_connection_before_spawning() {
    let adapter = AcpProviderAdapter::new(AcpAdapterConfig::acp_local(
        "acp:offline",
        PathBuf::from("/nonexistent/agent"),
    ));
    assert!(adapter.protocol_version().await.is_none());
    assert!(adapter.session_models("s-1").await.is_empty());
    assert!(adapter.session_modes("s-1").await.is_empty());
    adapter
        .close_session("s-1")
        .await
        .expect("closing with no live child is a no-op");
}

// ---------------------------------------------------------------------------
// ACP Registry managed install with mandatory SHA-256 verification
// ---------------------------------------------------------------------------

#[test]
fn acp_registry_install_verifies_sha256_and_rejects_tampering() {
    let home = tempdir().expect("temporary rom home");
    let layout =
        ManagedInstallLayout::new(home.path(), "zed-agent", "1.2.3").expect("managed layout");
    let segments = vec!["bin".to_string(), "zed-agent".to_string()];
    let bytes: &[u8] = b"romulus-agent-binary";
    let digest = sha256_hex(bytes);
    assert_eq!(
        sha256_hex(b"romulus"),
        "c78725c73c3d515cee3f98098aa71e3b757372d951f8962287e8c7a211b6cc8d"
    );

    let installed = install_bytes(&layout, &segments, bytes, &digest).expect("verified install");
    assert!(installed.exists());
    assert!(installed.starts_with(layout.install_root()));
    assert_eq!(std::fs::read(&installed).expect("read installed"), bytes);
    assert!(verify_file_sha256(&installed, &digest.to_uppercase()).is_ok());

    // Tampered bytes are rejected before anything reaches the install tree.
    let error = install_bytes(&layout, &segments, b"tampered payload", &digest)
        .expect_err("tampered artifact must fail");
    match error {
        ProviderError::ChecksumMismatch {
            artifact,
            expected,
            actual,
        } => {
            assert_eq!(expected, digest);
            assert_ne!(actual, digest);
            assert!(artifact.contains("zed-agent"));
        }
        other => panic!("expected a checksum mismatch, got {other:?}"),
    }
    assert_eq!(
        std::fs::read(&installed).expect("read installed"),
        bytes,
        "a rejected install must leave the previous artifact untouched"
    );

    let error = install_bytes(&layout, &segments, bytes, "not-a-digest")
        .expect_err("malformed digests are refused");
    assert!(matches!(error, ProviderError::InvalidRequest(_)));
}

#[test]
fn acp_registry_layout_rejects_unsafe_segments() {
    let home = tempdir().expect("temporary rom home");
    assert!(ManagedInstallLayout::new(home.path(), "..", "1.0.0").is_err());
    assert!(ManagedInstallLayout::new(home.path(), "zed", "1/0").is_err());
    assert!(ManagedInstallLayout::new(home.path(), "", "1.0.0").is_err());

    let layout =
        ManagedInstallLayout::new(home.path(), "zed-agent", "1.0.0").expect("managed layout");
    assert_eq!(layout.platform_target(), platform_target());
    assert!(!platform_target().is_empty());
    assert!(
        layout
            .install_root()
            .ends_with(Path::new(platform_target()))
    );
    assert_eq!(layout.agent_id(), "zed-agent");
    assert_eq!(layout.version(), "1.0.0");

    assert!(layout.executable_path(&[]).is_err());
    assert!(layout.executable_path(&["..".to_string()]).is_err());
    assert!(layout.executable_path(&["bin/zed".to_string()]).is_err());
    assert!(
        layout
            .executable_path(&["bin".to_string(), "zed".to_string()])
            .is_ok()
    );
}

#[test]
fn acp_registry_uninstall_removes_only_the_targeted_version() {
    let home = tempdir().expect("temporary rom home");
    let first = ManagedInstallLayout::new(home.path(), "zed-agent", "1.0.0").expect("v1 layout");
    let second = ManagedInstallLayout::new(home.path(), "zed-agent", "2.0.0").expect("v2 layout");
    let segments = vec!["zed-agent".to_string()];
    let bytes = b"agent";
    let digest = sha256_hex(bytes);
    install_bytes(&first, &segments, bytes, &digest).expect("v1 install");
    install_bytes(&second, &segments, bytes, &digest).expect("v2 install");
    assert!(first.install_root().exists());
    assert!(second.install_root().exists());

    uninstall_version(&first).expect("uninstall v1");
    assert!(!first.install_root().exists());
    assert!(!first.version_root().exists());
    assert!(second.install_root().exists());
}

// ---------------------------------------------------------------------------
// Replay provider
// ---------------------------------------------------------------------------

#[tokio::test]
async fn replay_echo_streams_deterministic_chunks() {
    let adapter = ReplayProviderAdapter::new("replay:echo");
    let (sender, mut receiver) = mpsc::channel(64);
    let handle = adapter
        .start_session(session_request("s-echo"), sender.clone())
        .await
        .expect("session starts");
    assert_eq!(handle.external_session_id.as_deref(), Some("replay:s-echo"));
    assert_eq!(handle.provider_instance_id, "replay:echo");

    adapter
        .run_turn(turn_request("s-echo", "t-1", "abcdefghij"), sender)
        .await
        .expect("turn runs");

    let events = drain(&mut receiver);
    assert!(matches!(
        events.first(),
        Some(ProviderEvent::SessionStarted { .. })
    ));
    assert!(matches!(
        events.get(1),
        Some(ProviderEvent::TurnStarted { .. })
    ));
    assert_eq!(text_chunks(&events), vec!["abcdefgh", "ij"]);
    match events.last() {
        Some(ProviderEvent::TurnCompleted {
            stop_reason, usage, ..
        }) => {
            assert_eq!(stop_reason.as_deref(), Some("end_turn"));
            let usage = usage.as_ref().expect("usage is reported");
            assert_eq!(usage.input_tokens, 10);
            assert_eq!(usage.output_tokens, 10);
        }
        other => panic!("expected turn completion, got {other:?}"),
    }
}

#[tokio::test]
async fn replay_scripted_scenario_streams_tool_calls() {
    let scenario = ReplayScenario::scripted(vec![
        ReplayStep::thinking("planning the call"),
        ReplayStep::text("reading Cargo.toml"),
        ReplayStep::tool_call("call-1", "read_file", json!({ "path": "Cargo.toml" })),
        ReplayStep::tool_result("call-1", true, json!({ "bytes": 42 })),
        ReplayStep::completed("end_turn"),
    ]);
    let adapter = ReplayProviderAdapter::new("replay:tools").with_default_scenario(scenario);
    let (sender, mut receiver) = mpsc::channel(64);
    adapter
        .start_session(session_request("s-tools"), sender.clone())
        .await
        .expect("session starts");
    adapter
        .run_turn(turn_request("s-tools", "t-1", "read the manifest"), sender)
        .await
        .expect("turn runs");

    let events = drain(&mut receiver);
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::ThinkingDelta { text, .. } if text == "planning the call"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::ToolCallStarted { call_id, tool_name, arguments, .. }
            if call_id == "call-1"
                && tool_name == "read_file"
                && arguments["path"] == json!("Cargo.toml")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::ToolCallCompleted { call_id, success, output, .. }
            if call_id == "call-1" && *success && output["bytes"] == json!(42)
    )));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ProviderEvent::TurnCompleted { .. }))
            .count(),
        1
    );
    // The script only ran once; no echo chunks leak into a scripted scenario.
    assert_eq!(text_chunks(&events), vec!["reading Cargo.toml"]);
}

#[tokio::test]
async fn replay_permission_allow_completes_the_turn() {
    let scenario = ReplayScenario::scripted(vec![
        ReplayStep::text("about to edit"),
        ReplayStep::permission("perm-1", "edit src/lib.rs", json!({ "path": "src/lib.rs" })),
        ReplayStep::completed("end_turn"),
    ]);
    let adapter =
        Arc::new(ReplayProviderAdapter::new("replay:allow").with_default_scenario(scenario));
    let (sender, mut receiver) = mpsc::channel(16);
    adapter
        .start_session(session_request("s-allow"), sender.clone())
        .await
        .expect("session starts");
    let task = tokio::spawn({
        let adapter = Arc::clone(&adapter);
        async move {
            adapter
                .run_turn(turn_request("s-allow", "t-1", "please edit"), sender)
                .await
        }
    });

    let request_id = wait_for_permission(&mut receiver, "edit src/lib.rs").await;
    adapter
        .respond_permission(
            "s-allow",
            PermissionDecision {
                request_id,
                allow: true,
                scope: None,
                reason: None,
            },
        )
        .await
        .expect("decision is delivered");
    task.await.expect("turn joins").expect("turn succeeds");

    let events = drain(&mut receiver);
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::TurnCompleted { stop_reason, .. } if stop_reason.as_deref() == Some("end_turn")
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ProviderEvent::TurnFailed { .. }))
    );
}

#[tokio::test]
async fn replay_permission_denial_fails_the_turn() {
    let scenario = ReplayScenario::scripted(vec![
        ReplayStep::text("about to edit"),
        ReplayStep::permission("perm-2", "edit Cargo.toml", json!({ "path": "Cargo.toml" })),
        ReplayStep::completed("end_turn"),
    ]);
    let adapter =
        Arc::new(ReplayProviderAdapter::new("replay:deny").with_default_scenario(scenario));
    let (sender, mut receiver) = mpsc::channel(16);
    adapter
        .start_session(session_request("s-deny"), sender.clone())
        .await
        .expect("session starts");
    let task = tokio::spawn({
        let adapter = Arc::clone(&adapter);
        async move {
            adapter
                .run_turn(turn_request("s-deny", "t-1", "please edit"), sender)
                .await
        }
    });

    let request_id = wait_for_permission(&mut receiver, "edit Cargo.toml").await;
    adapter
        .respond_permission(
            "s-deny",
            PermissionDecision {
                request_id,
                allow: false,
                scope: None,
                reason: Some("blocked in test".to_string()),
            },
        )
        .await
        .expect("decision is delivered");
    task.await.expect("turn joins").expect("turn returns");

    let events = drain(&mut receiver);
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::TurnFailed { message, recoverable, .. }
            if message.contains("permission denied") && *recoverable
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ProviderEvent::TurnCompleted { .. }))
    );
}

#[tokio::test]
async fn replay_interrupt_stops_a_running_turn() {
    let steps = (0..200)
        .map(|index| ReplayStep::text(format!("chunk-{index}")))
        .collect::<Vec<ReplayStep>>();
    let adapter = Arc::new(
        ReplayProviderAdapter::new("replay:interrupt")
            .with_default_scenario(ReplayScenario::scripted(steps)),
    );
    let (sender, mut receiver) = mpsc::channel(8);
    adapter
        .start_session(session_request("s-int"), sender.clone())
        .await
        .expect("session starts");
    let task = tokio::spawn({
        let adapter = Arc::clone(&adapter);
        async move {
            adapter
                .run_turn(turn_request("s-int", "t-1", ""), sender)
                .await
        }
    });

    assert!(matches!(
        receiver.recv().await,
        Some(ProviderEvent::SessionStarted { .. })
    ));
    assert!(matches!(
        receiver.recv().await,
        Some(ProviderEvent::TurnStarted { .. })
    ));
    assert!(matches!(
        receiver.recv().await,
        Some(ProviderEvent::TextDelta { .. })
    ));
    // Interrupt from its own task: the scripted stream fills the channel, so the
    // interrupt notification itself needs a drained slot to be delivered.
    let interrupt = tokio::spawn({
        let adapter = Arc::clone(&adapter);
        async move { adapter.interrupt_turn("s-int", "t-1").await }
    });

    let mut saw_interrupt = false;
    let mut saw_completion = false;
    while let Some(event) = receiver.recv().await {
        match event {
            ProviderEvent::TurnInterrupted { .. } => {
                saw_interrupt = true;
                break;
            }
            ProviderEvent::TurnCompleted { .. } => {
                saw_completion = true;
                break;
            }
            _ => {}
        }
    }
    assert!(saw_interrupt, "expected a turn-interrupted event");
    assert!(!saw_completion, "an interrupted turn must not complete");
    interrupt
        .await
        .expect("interrupt joins")
        .expect("interrupt is delivered");
    task.await.expect("turn joins").expect("turn returns");
}

async fn wait_for_permission(receiver: &mut mpsc::Receiver<ProviderEvent>, action: &str) -> String {
    while let Some(event) = receiver.recv().await {
        if let ProviderEvent::PermissionRequested {
            request_id,
            action: requested_action,
            ..
        } = event
        {
            assert_eq!(requested_action, action);
            return request_id;
        }
    }
    panic!("no permission request arrived for {action}");
}

// ---------------------------------------------------------------------------
// ProviderRegistry
// ---------------------------------------------------------------------------

#[tokio::test]
async fn registry_registers_lists_and_probes_adapters() {
    let registry = ProviderRegistry::new();
    assert!(registry.is_empty());
    assert_eq!(registry.len(), 0);

    registry.register_replay("replay:test").expect("register");
    assert_eq!(registry.len(), 1);
    assert_eq!(registry.ids(), vec!["replay:test".to_string()]);
    assert_eq!(registry.kinds(), vec![ProviderDriverKind::Replay]);
    let adapter = registry.get("replay:test").expect("registered adapter");
    assert_eq!(adapter.provider_instance_id(), "replay:test");
    assert!(registry.get("missing").is_none());

    let descriptors = registry.probe_all().await;
    assert_eq!(descriptors.len(), 1);
    assert!(descriptors[0].available);
    assert_eq!(descriptors[0].driver_kind, ProviderDriverKind::Replay);
    assert_eq!(descriptors[0].models.len(), 1);
    assert_eq!(
        registry
            .probe("replay:test")
            .await
            .expect("probe")
            .provider_instance_id,
        "replay:test"
    );
    assert!(matches!(
        registry.probe("missing").await,
        Err(ProviderError::NotFound(_))
    ));

    assert!(
        registry
            .register(Arc::new(ReplayProviderAdapter::new("")))
            .is_err()
    );
    assert!(registry.unregister("replay:test").is_some());
    assert!(registry.unregister("replay:test").is_none());
    assert!(registry.is_empty());
}

#[test]
fn registry_hydrates_models_from_the_bundled_manifest() {
    let manifest = ModelManifest::bundled().expect("bundled manifest must parse");
    let registry = ProviderRegistry::with_manifest(manifest);
    assert!(registry.manifest().is_some());
    assert_eq!(
        manifest_key_for_kind(ProviderDriverKind::Claude),
        "claudeAgent"
    );
    assert_eq!(
        manifest_key_for_kind(ProviderDriverKind::AcpRegistry),
        "acp"
    );
    assert_eq!(manifest_key_for_kind(ProviderDriverKind::Codex), "codex");

    let claude_models = registry.manifest_models_for(ProviderDriverKind::Claude);
    assert!(
        claude_models
            .iter()
            .any(|model| model.id == "claude-opus-5-5")
    );
    assert!(
        registry
            .manifest_models_for(ProviderDriverKind::Codex)
            .iter()
            .any(|model| model.id == "gpt-6.1-sol")
    );
    assert!(
        registry
            .manifest_models_for(ProviderDriverKind::Replay)
            .is_empty()
    );

    let default_registry = ProviderRegistry::new_default().expect("default registry");
    assert!(default_registry.get("replay:default").is_some());
    // One Replay adapter plus every direct driver.
    assert_eq!(default_registry.len(), 11);
    assert!(
        default_registry
            .kinds()
            .contains(&ProviderDriverKind::Claude)
    );
}

#[tokio::test]
async fn registry_reports_failed_probes_as_unavailable() {
    let manifest = ModelManifest::bundled().expect("bundled manifest must parse");
    let registry = ProviderRegistry::with_manifest(manifest);
    registry
        .register(Arc::new(BrokenAdapter))
        .expect("register");

    let descriptors = registry.probe_all_with_models().await;
    assert_eq!(descriptors.len(), 1);
    assert!(!descriptors[0].available);
    assert_eq!(descriptors[0].driver_kind, ProviderDriverKind::Claude);
    assert!(
        descriptors[0]
            .models
            .iter()
            .any(|model| model.id == "claude-opus-5-5")
    );
    assert!(
        descriptors[0]
            .constraints
            .iter()
            .any(|constraint| constraint.contains("binary missing"))
    );
}

#[test]
fn acp_transient_520_html_errors_are_sanitized_and_marked_recoverable() {
    let raw = "API error occurred: Status 520 Content-Type \"text/html; charset=UTF-8\". Body: <!DOCTYPE html><html><head><title>mistral.ai | 520: Web server is returning an unknown error</title></head><body>huge html</body></html>";
    let error = ProviderError::Protocol {
        provider: "acpRegistry_mistral_vibe".to_string(),
        message: raw.to_string(),
    };
    let (message, recoverable) = classify_acp_error(&error);
    assert!(recoverable);
    assert!(is_transient_acp_error(&error));
    assert!(!message.contains("<!DOCTYPE"));
    assert!(message.contains("mistral.ai | 520: Web server is returning an unknown error"));

    let cleaned =
        sanitize_acp_error_message("prefix <!doctype html><html><body>no title</body></html>");
    assert_eq!(cleaned, "prefix (upstream HTML error page omitted)");

    let permanent = ProviderError::Protocol {
        provider: "acpRegistry_mistral_vibe".to_string(),
        message: "HTTP 401 unauthorized: invalid API key".to_string(),
    };
    let (_, perm_recoverable) = classify_acp_error(&permanent);
    assert!(!perm_recoverable);

    assert_eq!(SESSION_RETRYING_METHOD, "_session/retrying");
}

/// Adapter whose probe always fails, used to verify unavailable descriptors.
struct BrokenAdapter;

#[async_trait]
impl ProviderAdapter for BrokenAdapter {
    fn provider_instance_id(&self) -> &str {
        "claude:broken"
    }

    fn driver_kind(&self) -> ProviderDriverKind {
        ProviderDriverKind::Claude
    }

    async fn probe(&self) -> ProviderResult<ProviderDescriptor> {
        Err(ProviderError::Unavailable {
            provider: "claude:broken".to_string(),
            reason: "binary missing".to_string(),
        })
    }

    async fn start_session(
        &self,
        _request: SessionStartRequest,
        _events: mpsc::Sender<ProviderEvent>,
    ) -> ProviderResult<ProviderSessionHandle> {
        Err(ProviderError::Unavailable {
            provider: "claude:broken".to_string(),
            reason: "binary missing".to_string(),
        })
    }

    async fn run_turn(
        &self,
        _request: TurnRequest,
        _events: mpsc::Sender<ProviderEvent>,
    ) -> ProviderResult<()> {
        Ok(())
    }

    async fn respond_permission(
        &self,
        _session_id: &str,
        _decision: PermissionDecision,
    ) -> ProviderResult<()> {
        Ok(())
    }

    async fn interrupt_turn(&self, _session_id: &str, _turn_id: &str) -> ProviderResult<()> {
        Ok(())
    }

    async fn close_session(&self, _session_id: &str) -> ProviderResult<()> {
        Ok(())
    }
}
