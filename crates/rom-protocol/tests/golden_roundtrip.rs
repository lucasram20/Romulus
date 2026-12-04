//! Wire parity against recorded Effect-RPC frames.
//!
//! Every fixture in `fixtures/rpc-golden/` was recorded from the Milestone 1
//! Effect server. Each one must decode, re-encode, and still equal the recorded
//! JSON structurally, so a Rust server can answer the Astro, Tauri and React Native
//! clients that speak this protocol today.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use serde::Deserialize;
use serde_json::{Value, json};

use rom_protocol::codec::{
    decode_client_frame, decode_server_frame, encode_client_batch, encode_client_frame,
    encode_server_batch, encode_server_frame,
};
use rom_protocol::error::ProtocolError;
use rom_protocol::frames::{
    CauseItem, ExitEncoded, FromClientEncoded, FromServerEncoded, RequestId, validate_chunk_values,
};
use rom_protocol::handshake::{
    CLIENT_CAPABILITIES_QUERY_PARAM, HTTP_USAGE_LIMIT_SOURCES_CAPABILITY,
    ORCHESTRATION_PROTOCOL_QUERY_PARAM, ORCHESTRATION_PROTOCOL_VERSION,
    ORCHESTRATION_PROTOCOL_VERSION_TEXT, SETTINGS_SECRET_REFERENCES_CAPABILITY, WsHandshakeQuery,
    validate_protocol_header, validate_protocol_version,
};
use rom_protocol::http::{
    DpopFailureReason, EnvironmentAuthInvalidError, EnvironmentAuthInvalidReason,
    EnvironmentHttpErrorCode, EnvironmentInternalError, EnvironmentInternalErrorReason,
    EnvironmentMachineKind, EnvironmentOperationForbiddenError,
    EnvironmentOperationForbiddenReason, EnvironmentRequestInvalidError,
    EnvironmentRequestInvalidReason, EnvironmentScopeRequiredError, ExecutionEnvironmentPlatform,
    ExecutionEnvironmentPlatformArch, ExecutionEnvironmentPlatformOs,
};
use rom_protocol::scopes::{
    AuthEnvironmentScope, AuthMcpClientAccess, CLIENT_GUARDED_RPC_SCOPES, client_guarded_scope,
    client_rpc_required_scopes, mcp_client_scopes, methods,
};

/// The directory holding every recorded frame and catalog.
fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/rpc-golden")
}

/// Reads a fixture as text.
fn read_fixture(name: &str) -> String {
    let path = fixtures_dir().join(name);
    fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
}

/// Parses a fixture as JSON, which is the comparison form for every assertion here.
fn fixture_value(name: &str) -> Value {
    let text = read_fixture(name);
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("fixture {name} is not valid JSON: {error}"))
}

/// Every `.json` file under `fixtures/rpc-golden/`, sorted by name.
fn fixture_names() -> Vec<String> {
    let dir = fixtures_dir();
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap_or_else(|error| panic!("cannot list {}: {error}", dir.display()))
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                return None;
            }
            path.file_name()?.to_str().map(ToOwned::to_owned)
        })
        .collect();
    names.sort();
    names
}

/// The recorded client-to-server frames, by fixture name.
fn client_frame_fixtures() -> Vec<String> {
    fixture_names()
        .into_iter()
        .filter(|name| name.starts_with("client-"))
        .collect()
}

/// The recorded server-to-client frames, by fixture name.
fn server_frame_fixtures() -> Vec<String> {
    fixture_names()
        .into_iter()
        .filter(|name| name.starts_with("server-"))
        .collect()
}

/// Re-encodes decoded frames in the shape the fixture used: a batch stays a batch.
fn reencode_client(input: &Value, frames: &[FromClientEncoded]) -> Value {
    let encoded = if input.is_array() {
        encode_client_batch(frames).expect("client batch encodes")
    } else {
        encode_client_frame(&frames[0]).expect("client frame encodes")
    };
    serde_json::from_str(&encoded).expect("client encode produces JSON")
}

/// Re-encodes decoded frames in the shape the fixture used: a batch stays a batch.
fn reencode_server(input: &Value, frames: &[FromServerEncoded]) -> Value {
    let encoded = if input.is_array() {
        encode_server_batch(frames).expect("server batch encodes")
    } else {
        encode_server_frame(&frames[0]).expect("server frame encodes")
    };
    serde_json::from_str(&encoded).expect("server encode produces JSON")
}

#[test]
fn every_fixture_is_covered() {
    let names = fixture_names();
    assert_eq!(
        names.len(),
        17,
        "expected 15 frame fixtures plus two catalogs, found {names:?}"
    );
    assert_eq!(client_frame_fixtures().len(), 7, "{names:?}");
    assert_eq!(server_frame_fixtures().len(), 8, "{names:?}");

    let classified: BTreeSet<&str> = ["ws-rpc-catalog.json", "environment-http-catalog.json"]
        .into_iter()
        .collect();
    for name in &names {
        let is_frame = name.starts_with("client-") || name.starts_with("server-");
        assert!(
            is_frame || classified.contains(name.as_str()),
            "fixture {name} is neither a recorded frame nor a known catalog"
        );
    }
}

#[test]
fn client_frame_fixtures_roundtrip() {
    for name in client_frame_fixtures() {
        let recorded = fixture_value(&name);
        let frames = decode_client_frame(&read_fixture(&name))
            .unwrap_or_else(|error| panic!("{name} does not decode: {error}"));
        assert!(!frames.is_empty(), "{name} decoded to no frames");
        assert_eq!(reencode_client(&recorded, &frames), recorded, "{name}");
    }
}

#[test]
fn server_frame_fixtures_roundtrip() {
    for name in server_frame_fixtures() {
        let recorded = fixture_value(&name);
        let frames = decode_server_frame(&read_fixture(&name))
            .unwrap_or_else(|error| panic!("{name} does not decode: {error}"));
        assert!(!frames.is_empty(), "{name} decoded to no frames");
        assert_eq!(reencode_server(&recorded, &frames), recorded, "{name}");
    }
}

#[test]
fn batch_fixture_keeps_its_frame_order() {
    let frames = decode_client_frame(&read_fixture("client-request-batch.json")).expect("batch");
    let tags: Vec<&str> = frames.iter().map(FromClientEncoded::tag).collect();
    assert_eq!(tags, ["Request", "Ping", "Ack"]);
    assert_eq!(
        frames[0].request_id().map(RequestId::to_string),
        Some("batch-1".to_owned())
    );
}

#[test]
fn request_ids_are_untagged() {
    let numeric = decode_client_frame(&read_fixture("client-request-numeric-id.json"))
        .expect("numeric id decodes");
    assert_eq!(numeric[0].request_id(), Some(&RequestId::Number(42)));

    let text = decode_client_frame(r#"{"_tag":"Interrupt","requestId":"stream-7"}"#)
        .expect("string id decodes");
    assert_eq!(
        text[0].request_id(),
        Some(&RequestId::String("stream-7".to_owned()))
    );
}

#[test]
fn exit_failures_keep_their_cause() {
    let failing =
        decode_server_frame(&read_fixture("server-exit-failure-fail.json")).expect("fail");
    let FromServerEncoded::Exit { exit, .. } = &failing[0] else {
        panic!("expected an Exit frame");
    };
    let Some([CauseItem::Fail { error }]) = exit.cause().map(<[CauseItem]>::as_ref) else {
        panic!("expected a single Fail cause, got {:?}", exit.cause());
    };
    assert_eq!(error["_tag"], json!("EnvironmentAuthorizationError"));
    assert_eq!(error["requiredScope"], json!("settings:write"));

    let interrupted = decode_server_frame(&read_fixture("server-exit-failure-interrupt.json"))
        .expect("interrupt");
    let FromServerEncoded::Exit { exit, .. } = &interrupted[0] else {
        panic!("expected an Exit frame");
    };
    assert_eq!(
        exit.cause(),
        Some([CauseItem::Interrupt { fiber_id: 17 }].as_slice())
    );

    let success = decode_server_frame(&read_fixture("server-exit-success.json")).expect("success");
    let FromServerEncoded::Exit { exit, .. } = &success[0] else {
        panic!("expected an Exit frame");
    };
    assert!(matches!(exit, ExitEncoded::Success { .. }));
    assert_eq!(
        exit.value().and_then(|value| value.get("protocolVersion")),
        Some(&json!(2))
    );
}

#[test]
fn malformed_json_is_rejected() {
    for input in ["", "not json", "{", "{\"a\":"] {
        assert!(
            matches!(decode_client_frame(input), Err(ProtocolError::Json(_))),
            "{input:?} should fail as JSON"
        );
    }

    for input in ["\"a string\"", "42", "null", "true"] {
        assert!(
            matches!(
                decode_client_frame(input),
                Err(ProtocolError::UnexpectedFrameShape)
            ),
            "{input:?} should fail as an unexpected shape"
        );
    }

    // An empty batch is a valid message carrying no frames.
    assert!(matches!(decode_client_frame("[]"), Ok(ref frames) if frames.is_empty()));
    assert!(matches!(decode_server_frame(" [] "), Ok(ref frames) if frames.is_empty()));
}

#[test]
fn a_batch_with_one_bad_frame_is_rejected() {
    let outcome = decode_client_frame(r#"[{"_tag":"Ping"},{"nope":true}]"#);
    assert!(
        matches!(outcome, Err(ProtocolError::MissingFrameTag)),
        "got {outcome:?}"
    );
}

#[test]
fn missing_fields_are_rejected() {
    for input in [
        r#"{"_tag":"Request","id":"1","tag":"server.getConfig"}"#,
        r#"{"_tag":"Request","tag":"server.getConfig","payload":{}}"#,
        r#"{"_tag":"Ack"}"#,
        r#"{"_tag":"Interrupt"}"#,
    ] {
        assert!(
            matches!(decode_client_frame(input), Err(ProtocolError::Json(_))),
            "client frame {input} should fail as a schema error"
        );
    }

    for input in [
        r#"{"_tag":"Chunk","requestId":"1"}"#,
        r#"{"_tag":"Exit"}"#,
        r#"{"_tag":"Exit","requestId":"1"}"#,
        r#"{"_tag":"Exit","requestId":"1","exit":{"_tag":"Failure"}}"#,
        r#"{"_tag":"Defect"}"#,
    ] {
        assert!(
            matches!(decode_server_frame(input), Err(ProtocolError::Json(_))),
            "server frame {input} should fail as a schema error"
        );
    }
}

#[test]
fn frames_from_the_other_direction_are_rejected() {
    let server_as_client = decode_client_frame(&read_fixture("server-chunk.json"));
    assert!(
        matches!(
            server_as_client,
            Err(ProtocolError::WrongFrameDirection {
                actual: "server",
                expected: "client",
                ..
            })
        ),
        "got {server_as_client:?}"
    );

    let client_as_server = decode_server_frame(&read_fixture("client-ack.json"));
    assert!(
        matches!(
            client_as_server,
            Err(ProtocolError::WrongFrameDirection {
                actual: "client",
                expected: "server",
                ..
            })
        ),
        "got {client_as_server:?}"
    );

    // `Request` travels both ways, so a notification decodes from either side.
    assert!(decode_server_frame(&read_fixture("server-notification.json")).is_ok());
    assert!(decode_client_frame(&read_fixture("client-request.json")).is_ok());
}

#[test]
fn unknown_tags_are_rejected() {
    let outcome = decode_client_frame(r#"{"_tag":"Subscribe","requestId":"1"}"#);
    assert!(
        matches!(outcome, Err(ProtocolError::UnknownFrameTag { ref tag }) if tag == "Subscribe"),
        "got {outcome:?}"
    );
}

#[test]
fn empty_chunks_are_rejected_both_ways() {
    let decoded = decode_server_frame(r#"{"_tag":"Chunk","requestId":"stream-1","values":[]}"#);
    assert!(
        matches!(
            decoded,
            Err(ProtocolError::EmptyChunkValues { ref request_id })
                if request_id == &RequestId::String("stream-1".to_owned())
        ),
        "got {decoded:?}"
    );

    let frame = FromServerEncoded::Chunk {
        request_id: RequestId::Number(1),
        values: Vec::new(),
    };
    assert!(matches!(
        encode_server_frame(&frame),
        Err(ProtocolError::EmptyChunkValues { .. })
    ));
    assert!(matches!(
        encode_server_batch(std::slice::from_ref(&frame)),
        Err(ProtocolError::EmptyChunkValues { .. })
    ));
    assert!(validate_chunk_values(&RequestId::Number(1), &[]).is_err());
    assert!(validate_chunk_values(&RequestId::Number(1), &[json!({"ok": true})]).is_ok());
}

#[test]
fn server_frames_encode_compactly_like_effect() {
    assert_eq!(
        encode_server_frame(&FromServerEncoded::Pong).expect("pong encodes"),
        r#"{"_tag":"Pong"}"#
    );
    assert_eq!(
        encode_client_frame(&FromClientEncoded::Eof).expect("eof encodes"),
        r#"{"_tag":"Eof"}"#
    );
    assert_eq!(
        encode_client_frame(&FromClientEncoded::Request {
            id: RequestId::Number(7),
            tag: "server.getConfig".to_owned(),
            payload: json!({}),
            headers: Vec::new(),
            is_notification: None,
            discard: None,
            trace_id: None,
            span_id: None,
            sampled: None,
        })
        .expect("request encodes"),
        r#"{"_tag":"Request","id":7,"tag":"server.getConfig","payload":{},"headers":[]}"#
    );
}

/// The recorded catalog of `WsRpcGroup` methods.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WsRpcCatalog {
    count: usize,
    stream_count: usize,
    unary_count: usize,
    guarded_count: usize,
    methods: Vec<WsRpcMethod>,
}

/// One recorded catalog entry.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WsRpcMethod {
    tag: String,
    is_stream: bool,
    client_guarded_scope: Option<String>,
}

fn ws_rpc_catalog() -> WsRpcCatalog {
    serde_json::from_str(&read_fixture("ws-rpc-catalog.json")).expect("catalog parses")
}

#[test]
fn catalog_counts_are_consistent() {
    let catalog = ws_rpc_catalog();
    assert_eq!(catalog.count, catalog.methods.len());
    assert_eq!(catalog.count, 268);
    assert_eq!(catalog.stream_count, 34);
    assert_eq!(catalog.unary_count, 234);
    assert_eq!(catalog.stream_count + catalog.unary_count, catalog.count);

    let streams = catalog
        .methods
        .iter()
        .filter(|method| method.is_stream)
        .count();
    assert_eq!(streams, catalog.stream_count);
    assert_eq!(
        catalog.guarded_count,
        CLIENT_GUARDED_RPC_SCOPES.len(),
        "guardedCount must equal the Rust guard table"
    );
}

#[test]
fn every_client_guarded_scope_matches_the_table() {
    let catalog = ws_rpc_catalog();
    let mut mismatches = Vec::new();

    for method in &catalog.methods {
        let rust = client_guarded_scope(&method.tag).map(|scope| scope.as_str().to_owned());
        if rust != method.client_guarded_scope {
            mismatches.push(format!(
                "{}: catalog {:?} but scopes.rs {:?}",
                method.tag, method.client_guarded_scope, rust
            ));
        }
    }

    assert!(
        mismatches.is_empty(),
        "scope drift:\n{}",
        mismatches.join("\n")
    );

    let catalog_guarded: Vec<&str> = catalog
        .methods
        .iter()
        .filter(|method| method.client_guarded_scope.is_some())
        .map(|method| method.tag.as_str())
        .collect();
    assert_eq!(catalog_guarded.len(), catalog.guarded_count);
    let table_set: BTreeSet<&str> = CLIENT_GUARDED_RPC_SCOPES
        .iter()
        .map(|(tag, _)| *tag)
        .collect();
    let catalog_set: BTreeSet<&str> = catalog_guarded.iter().copied().collect();
    assert_eq!(
        table_set, catalog_set,
        "the table must name exactly the catalog's guarded methods"
    );
}

#[test]
fn the_guard_table_is_sorted_for_binary_search() {
    assert!(
        CLIENT_GUARDED_RPC_SCOPES
            .windows(2)
            .all(|pair| pair[0].0 < pair[1].0),
        "CLIENT_GUARDED_RPC_SCOPES must be sorted by tag"
    );
    let unique: BTreeSet<&str> = CLIENT_GUARDED_RPC_SCOPES
        .iter()
        .map(|(tag, _)| *tag)
        .collect();
    assert_eq!(
        unique.len(),
        CLIENT_GUARDED_RPC_SCOPES.len(),
        "duplicate tag"
    );
}

#[test]
fn the_guard_table_never_demands_a_conditional_scope_less_than_the_catalog() {
    for (tag, scope) in CLIENT_GUARDED_RPC_SCOPES {
        let required = client_rpc_required_scopes(tag, None);
        assert!(
            required.contains(scope),
            "{tag} requires {required:?} without naming the catalog scope {scope}"
        );
    }
}

#[test]
fn unguarded_methods_require_nothing() {
    for tag in [
        "server.getConfig",
        "orchestration.v2.getShellSnapshot",
        "device.list",
    ] {
        assert_eq!(client_rpc_required_scopes(tag, None), Vec::new(), "{tag}");
        assert_eq!(
            client_rpc_required_scopes(tag, Some(&json!({}))),
            Vec::new(),
            "{tag}"
        );
    }
    assert_eq!(client_guarded_scope("not.a.method"), None);
}

#[test]
fn git_prepare_pull_request_thread_escalates_in_a_worktree() {
    let base = vec![AuthEnvironmentScope::SourceControlWrite];
    let escalated = vec![
        AuthEnvironmentScope::SourceControlWrite,
        AuthEnvironmentScope::OrchestrationOperate,
    ];

    assert_eq!(
        client_rpc_required_scopes(methods::GIT_PREPARE_PULL_REQUEST_THREAD, None),
        base
    );
    assert_eq!(
        client_rpc_required_scopes(
            methods::GIT_PREPARE_PULL_REQUEST_THREAD,
            Some(&json!({"cwd": "/r", "reference": {}, "mode": "worktree"}))
        ),
        base,
        "a worktree without a thread starts no work of its own"
    );
    assert_eq!(
        client_rpc_required_scopes(
            methods::GIT_PREPARE_PULL_REQUEST_THREAD,
            Some(&json!({"cwd": "/r", "reference": {}, "mode": "local", "threadId": "t1"}))
        ),
        base
    );
    assert_eq!(
        client_rpc_required_scopes(
            methods::GIT_PREPARE_PULL_REQUEST_THREAD,
            Some(&json!({"cwd": "/r", "reference": {}, "mode": "worktree", "threadId": "t1"}))
        ),
        escalated
    );
    assert_eq!(
        client_rpc_required_scopes(
            methods::GIT_PREPARE_PULL_REQUEST_THREAD,
            Some(&json!({"cwd": "/r", "reference": {}, "mode": "worktree", "threadId": null}))
        ),
        base
    );
}

#[test]
fn git_run_stacked_action_escalates_when_it_opens_a_pull_request() {
    let base = vec![AuthEnvironmentScope::SourceControlWrite];
    let escalated = vec![
        AuthEnvironmentScope::SourceControlWrite,
        AuthEnvironmentScope::OrchestrationRead,
    ];

    for action in ["create_pr", "commit_push_pr"] {
        assert_eq!(
            client_rpc_required_scopes(
                methods::GIT_RUN_STACKED_ACTION,
                Some(&json!({"actionId": "a", "cwd": "/r", "action": action, "threadId": "t1"}))
            ),
            escalated,
            "{action}"
        );
        assert_eq!(
            client_rpc_required_scopes(
                methods::GIT_RUN_STACKED_ACTION,
                Some(&json!({"actionId": "a", "cwd": "/r", "action": action}))
            ),
            base,
            "{action} without a thread"
        );
    }

    for action in ["commit", "push", "commit_push"] {
        assert_eq!(
            client_rpc_required_scopes(
                methods::GIT_RUN_STACKED_ACTION,
                Some(&json!({"actionId": "a", "cwd": "/r", "action": action, "threadId": "t1"}))
            ),
            base,
            "{action}"
        );
    }
    assert_eq!(
        client_rpc_required_scopes(methods::GIT_RUN_STACKED_ACTION, None),
        base
    );
}

#[test]
fn peer_link_pairing_requires_holding_the_access_it_hands_out() {
    for access in AuthMcpClientAccess::ALL {
        let mut expected = vec![AuthEnvironmentScope::AccessWrite];
        expected.extend(mcp_client_scopes(access));
        assert_eq!(
            client_rpc_required_scopes(
                methods::PEER_LINKS_PAIR_LINK,
                Some(&json!({"environmentId": "env", "access": access.as_str()}))
            ),
            expected,
            "{access}"
        );
    }

    assert_eq!(
        client_rpc_required_scopes(
            methods::PEER_LINKS_PAIR_LINK,
            Some(&json!({"environmentId": "env", "access": "read-only"}))
        ),
        vec![
            AuthEnvironmentScope::AccessWrite,
            AuthEnvironmentScope::OrchestrationRead
        ]
    );

    // An access level this build does not know fails closed at the widest requirement.
    let unknown = client_rpc_required_scopes(
        methods::PEER_LINKS_PAIR_LINK,
        Some(&json!({"environmentId": "env", "access": "root-everything"})),
    );
    let mut widest = vec![AuthEnvironmentScope::AccessWrite];
    widest.extend(mcp_client_scopes(AuthMcpClientAccess::FullAccess));
    assert_eq!(unknown, widest);
    assert_eq!(
        client_rpc_required_scopes(methods::PEER_LINKS_PAIR_LINK, None),
        vec![AuthEnvironmentScope::AccessWrite]
    );
}

#[test]
fn unconditional_rules_always_add_their_second_scope() {
    let empty = json!({});
    let threaded = json!({"threadId": "t1"});
    for input in [None, Some(&empty), Some(&threaded)] {
        assert_eq!(
            client_rpc_required_scopes(methods::GUEST_SHARE_CREATE, input),
            vec![
                AuthEnvironmentScope::AccessWrite,
                AuthEnvironmentScope::OrchestrationRead
            ]
        );
        assert_eq!(
            client_rpc_required_scopes(methods::SERVER_CHECK_SECRET_SOURCE, input),
            vec![
                AuthEnvironmentScope::SettingsWrite,
                AuthEnvironmentScope::ProvidersManage
            ]
        );
    }
}

#[test]
fn mcp_client_scopes_match_the_contract() {
    assert_eq!(
        mcp_client_scopes(AuthMcpClientAccess::ReadOnly),
        vec![AuthEnvironmentScope::OrchestrationRead]
    );
    assert_eq!(
        mcp_client_scopes(AuthMcpClientAccess::FullAccess),
        vec![
            AuthEnvironmentScope::OrchestrationRead,
            AuthEnvironmentScope::OrchestrationOperate,
            AuthEnvironmentScope::SettingsWrite,
            AuthEnvironmentScope::SourceControlWrite,
        ]
    );
    for access in [
        AuthMcpClientAccess::ApprovalRequired,
        AuthMcpClientAccess::AutoAcceptEdits,
        AuthMcpClientAccess::Auto,
    ] {
        assert_eq!(
            mcp_client_scopes(access),
            vec![
                AuthEnvironmentScope::OrchestrationRead,
                AuthEnvironmentScope::OrchestrationOperate,
            ],
            "{access}"
        );
    }
    assert_eq!(AuthMcpClientAccess::ALL.len(), 5);
    assert_eq!(AuthMcpClientAccess::Auto.as_str(), "auto");
    assert_eq!(
        AuthMcpClientAccess::AutoAcceptEdits.as_str(),
        "auto-accept-edits"
    );
}

#[test]
fn scopes_use_their_exact_wire_strings() {
    assert_eq!(AuthEnvironmentScope::ALL.len(), 18);
    assert_eq!(AuthEnvironmentScope::GRANTABLE.len(), 17);
    assert!(!AuthEnvironmentScope::ReviewWrite.is_grantable());

    for scope in AuthEnvironmentScope::ALL {
        let encoded = serde_json::to_value(scope).expect("scope encodes");
        assert_eq!(encoded, json!(scope.as_str()));
        let decoded: AuthEnvironmentScope = serde_json::from_value(encoded).expect("scope decodes");
        assert_eq!(decoded, scope);
        assert_eq!(
            scope.as_str().parse::<AuthEnvironmentScope>().ok(),
            Some(scope)
        );
    }

    assert_eq!(
        AuthEnvironmentScope::SourceControlWrite.as_str(),
        "source-control:write"
    );
    assert_eq!(
        AuthEnvironmentScope::EnvironmentMaintain.as_str(),
        "environment:maintain"
    );
    assert!(
        "orchestration:everything"
            .parse::<AuthEnvironmentScope>()
            .is_err()
    );
}

#[test]
fn handshake_accepts_this_protocol_generation() {
    let query = WsHandshakeQuery::parse(
        "orchestrationProtocol=2&clientCapabilities=settingsSecretReferences,httpUsageLimitSources",
    )
    .expect("query parses");
    assert_eq!(query.protocol_version(), Some("2"));
    assert!(query.is_compatible_protocol());
    assert!(query.validate().is_ok());
    assert!(query.client_capabilities().settings_secret_references());
    assert!(query.client_capabilities().http_usage_limit_sources());
    assert_eq!(
        query.client_capabilities().advertised(),
        [
            SETTINGS_SECRET_REFERENCES_CAPABILITY.to_owned(),
            HTTP_USAGE_LIMIT_SOURCES_CAPABILITY.to_owned(),
        ]
    );

    assert_eq!(ORCHESTRATION_PROTOCOL_VERSION, 2);
    assert_eq!(ORCHESTRATION_PROTOCOL_VERSION_TEXT, "2");
    assert_eq!(ORCHESTRATION_PROTOCOL_QUERY_PARAM, "orchestrationProtocol");
    assert_eq!(CLIENT_CAPABILITIES_QUERY_PARAM, "clientCapabilities");
}

#[test]
fn handshake_rejects_another_protocol_generation() {
    let older = WsHandshakeQuery::parse("orchestrationProtocol=1").expect("query parses");
    assert!(!older.is_compatible_protocol());
    assert!(matches!(
        older.validate(),
        Err(ProtocolError::UnsupportedOrchestrationProtocol { ref found, ref expected })
            if found == "1" && expected == "2"
    ));

    let missing = WsHandshakeQuery::parse("").expect("query parses");
    assert!(
        !missing.is_compatible_protocol(),
        "a client that omits it speaks an older generation"
    );
    assert!(matches!(
        missing.validate(),
        Err(ProtocolError::UnsupportedOrchestrationProtocol { ref found, .. }) if found == "<missing>"
    ));

    assert!(validate_protocol_version(Some("2")).is_ok());
    assert!(validate_protocol_version(Some(" 2")).is_err());
    assert!(validate_protocol_version(None).is_err());
    assert!(validate_protocol_header(Some("2")).is_ok());
    assert!(validate_protocol_header(Some(" 2 ")).is_ok());
    assert!(validate_protocol_header(Some("1")).is_err());
    assert!(validate_protocol_header(None).is_err());
}

#[test]
fn handshake_reads_capabilities_exactly_like_the_server() {
    let query = WsHandshakeQuery::parse(
        "?orchestrationProtocol=2&clientCapabilities=settingsSecretReferences",
    )
    .expect("query parses");
    assert!(query.client_capabilities().settings_secret_references());
    assert!(!query.client_capabilities().http_usage_limit_sources());

    // `"a, b"` is two entries, the second having a leading space, so it matches nothing.
    let spaced = WsHandshakeQuery::parse("clientCapabilities=a, settingsSecretReferences")
        .expect("query parses");
    assert!(!spaced.client_capabilities().settings_secret_references());

    let encoded = WsHandshakeQuery::parse(
        "orchestrationProtocol=2&clientCapabilities=httpUsageLimitSources%2CsettingsSecretReferences",
    )
    .expect("query parses");
    assert!(encoded.client_capabilities().http_usage_limit_sources());
    assert!(encoded.client_capabilities().settings_secret_references());

    let none = WsHandshakeQuery::parse("orchestrationProtocol=2").expect("query parses");
    assert!(none.client_capabilities().is_empty());

    let first_wins = WsHandshakeQuery::parse("orchestrationProtocol=1&orchestrationProtocol=2")
        .expect("query parses");
    assert_eq!(first_wins.protocol_version(), Some("1"));
}

#[test]
fn handshake_rejects_a_query_that_is_not_utf8() {
    let outcome = WsHandshakeQuery::parse("clientCapabilities=%FF");
    assert!(
        matches!(outcome, Err(ProtocolError::InvalidQueryEncoding { ref param }) if param == "clientCapabilities"),
        "got {outcome:?}"
    );
}

#[test]
fn http_error_envelopes_match_the_wire() {
    let request_invalid = EnvironmentRequestInvalidError::new(
        EnvironmentRequestInvalidReason::InvalidHistoryCursor,
        "trace-1",
    );
    assert_eq!(
        serde_json::to_value(&request_invalid).expect("encodes"),
        json!({
            "_tag": "EnvironmentRequestInvalidError",
            "code": "invalid_request",
            "reason": "invalid_history_cursor",
            "traceId": "trace-1",
        })
    );
    assert_eq!(request_invalid.status(), 400);
    assert_eq!(
        request_invalid.message(),
        "The environment rejected the request (invalid_history_cursor)."
    );

    let auth_invalid = EnvironmentAuthInvalidError::new(
        EnvironmentAuthInvalidReason::InvalidCredential,
        "trace-2",
    )
    .with_dpop_failure(DpopFailureReason::Replay);
    assert_eq!(
        serde_json::to_value(&auth_invalid).expect("encodes"),
        json!({
            "_tag": "EnvironmentAuthInvalidError",
            "code": "auth_invalid",
            "reason": "invalid_credential",
            "dpopFailureReason": "replay",
            "traceId": "trace-2",
        })
    );
    assert_eq!(auth_invalid.status(), 401);

    let scope_required =
        EnvironmentScopeRequiredError::new(AuthEnvironmentScope::SettingsWrite, "trace-3");
    assert_eq!(
        serde_json::to_value(&scope_required).expect("encodes"),
        json!({
            "_tag": "EnvironmentScopeRequiredError",
            "code": "insufficient_scope",
            "requiredScope": "settings:write",
            "traceId": "trace-3",
        })
    );
    assert_eq!(
        scope_required.message(),
        "This request needs the settings:write scope, which this client does not have."
    );
    assert_eq!(scope_required.status(), 403);
    assert_eq!(
        scope_required
            .clone()
            .with_required_permission("Settings")
            .message(),
        "This request needs the Settings scope, which this client does not have."
    );

    let forbidden = EnvironmentOperationForbiddenError::new(
        EnvironmentOperationForbiddenReason::CurrentSessionRevokeNotAllowed,
        "trace-4",
    );
    assert_eq!(
        serde_json::to_value(&forbidden).expect("encodes"),
        json!({
            "_tag": "EnvironmentOperationForbiddenError",
            "code": "operation_forbidden",
            "reason": "current_session_revoke_not_allowed",
            "traceId": "trace-4",
        })
    );
    assert_eq!(forbidden.status(), 403);

    let internal = EnvironmentInternalError::new(
        EnvironmentInternalErrorReason::OrchestrationThreadBoundedSnapshotFailed,
        "trace-5",
    )
    .with_detail("out of order");
    assert_eq!(
        serde_json::to_value(&internal).expect("encodes"),
        json!({
            "_tag": "EnvironmentInternalError",
            "code": "internal_error",
            "reason": "orchestration_thread_bounded_snapshot_failed",
            "detail": "out of order",
            "traceId": "trace-5",
        })
    );
    assert_eq!(internal.status(), 500);
}

#[test]
fn http_error_envelopes_decode_again() {
    let encoded = serde_json::to_value(EnvironmentScopeRequiredError::new(
        AuthEnvironmentScope::AccessWrite,
        "trace-9",
    ))
    .expect("encodes");
    let decoded: EnvironmentScopeRequiredError =
        serde_json::from_value(encoded.clone()).expect("decodes");
    assert_eq!(
        decoded,
        EnvironmentScopeRequiredError::new(AuthEnvironmentScope::AccessWrite, "trace-9")
    );
    assert_eq!(serde_json::to_value(&decoded).expect("encodes"), encoded);

    // A wrong code for the tag is still an error envelope: it decodes, and the
    // caller reports the status the code names.
    let mismatched: EnvironmentRequestInvalidError = serde_json::from_value(json!({
        "_tag": "EnvironmentRequestInvalidError",
        "code": "auth_invalid",
        "reason": "invalid_scope",
        "traceId": "t",
    }))
    .expect("decodes");
    assert_eq!(mismatched.code, EnvironmentHttpErrorCode::AuthInvalid);
    assert_eq!(mismatched.code.as_str(), "auth_invalid");

    assert!(
        serde_json::from_value::<EnvironmentRequestInvalidError>(json!({
            "_tag": "EnvironmentRequestInvalidError",
            "code": "invalid_request",
            "reason": "not_a_reason",
            "traceId": "t",
        }))
        .is_err()
    );
}

#[test]
fn every_http_reason_round_trips() {
    for reason in EnvironmentRequestInvalidReason::ALL {
        let value = serde_json::to_value(reason).expect("encodes");
        assert_eq!(value, json!(reason.as_str()));
        assert_eq!(
            serde_json::from_value::<EnvironmentRequestInvalidReason>(value).expect("decodes"),
            *reason
        );
    }
    for reason in EnvironmentInternalErrorReason::ALL {
        let value = serde_json::to_value(reason).expect("encodes");
        assert_eq!(value, json!(reason.as_str()));
    }
    assert_eq!(EnvironmentRequestInvalidReason::ALL.len(), 8);
    assert_eq!(DpopFailureReason::ALL.len(), 6);
    assert_eq!(EnvironmentInternalErrorReason::ALL.len(), 19);
    assert_eq!(EnvironmentOperationForbiddenReason::ALL.len(), 1);
    assert_eq!(EnvironmentAuthInvalidReason::ALL.len(), 2);
    assert_eq!(EnvironmentHttpErrorCode::InternalError.status(), 500);
}

#[test]
fn platform_and_capabilities_match_the_descriptor() {
    let platform: ExecutionEnvironmentPlatform = serde_json::from_value(json!({
        "os": "linux",
        "arch": "arm64",
        "machine": "mac-mini",
    }))
    .expect("platform decodes");
    assert_eq!(platform.os, ExecutionEnvironmentPlatformOs::Linux);
    assert_eq!(platform.arch, ExecutionEnvironmentPlatformArch::Arm64);
    assert_eq!(platform.machine, Some(EnvironmentMachineKind::MacMini));
    assert_eq!(
        serde_json::to_value(&platform).expect("encodes"),
        json!({"os": "linux", "arch": "arm64", "machine": "mac-mini"})
    );

    // A machine kind from a newer server drops the key instead of failing the parse.
    let forward: ExecutionEnvironmentPlatform = serde_json::from_value(json!({
        "os": "windows",
        "arch": "x64",
        "machine": "quantum-toaster",
    }))
    .expect("platform decodes");
    assert_eq!(forward.machine, None);
    assert_eq!(
        serde_json::to_value(&forward).expect("encodes"),
        json!({"os": "windows", "arch": "x64"})
    );

    let capabilities: rom_protocol::http::ExecutionEnvironmentCapabilities =
        serde_json::from_value(json!({
            "connectionProbe": true,
            "threadForceStop": false,
            "fileAttachments": {"maxUploadBytes": 25_000_000},
            "serverSelfUpdate": "respawn",
            "serverInstallation": {"kind": "t3-launcher", "launcher": "/l", "baseDir": "/b"},
            "someFutureCapability": {"nested": true},
        }))
        .expect("capabilities decode");
    assert!(
        !capabilities.repository_identity,
        "repositoryIdentity defaults to false"
    );
    assert_eq!(capabilities.connection_probe, Some(true));
    assert_eq!(capabilities.thread_force_stop, Some(false));
    assert_eq!(
        capabilities
            .file_attachments
            .map(|limits| limits.max_upload_bytes),
        Some(25_000_000)
    );

    // Absent stays absent, and an unknown capability survives a round trip.
    let encoded = serde_json::to_value(&capabilities).expect("encodes");
    let again: rom_protocol::http::ExecutionEnvironmentCapabilities =
        serde_json::from_value(encoded.clone()).expect("decodes");
    assert_eq!(serde_json::to_value(&again).expect("encodes"), encoded);
    assert_eq!(
        again.extra.get("someFutureCapability"),
        Some(&json!({"nested": true}))
    );
    assert_eq!(again.thread_force_stop, Some(false));
}

#[test]
fn http_catalog_is_still_readable() {
    // Owned by the catalog track, but this suite must not leave it unclassified.
    let catalog = fixture_value("environment-http-catalog.json");
    assert_eq!(catalog["count"], json!(60));
    for endpoint in catalog["endpoints"]
        .as_array()
        .expect("endpoints is an array")
    {
        for field in ["group", "name", "method", "path"] {
            assert!(
                endpoint[field]
                    .as_str()
                    .is_some_and(|value| !value.is_empty()),
                "endpoint {endpoint} lacks {field}"
            );
        }
    }
}
