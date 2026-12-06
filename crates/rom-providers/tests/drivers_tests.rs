//! Offline protocol, argument, capability, and HTTP/SSE tests for the direct
//! provider drivers. Nothing here spawns a real provider CLI or touches the network
//! beyond a loopback `wiremock` server.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use rom_providers::adapter::{
    McpBridgeInjection, PermissionDecision, ProviderAdapter, ProviderDriverKind, ProviderEvent,
    RuntimeMode, SessionStartRequest, TurnAttachment, TurnRequest,
};
use rom_providers::drivers::antigravity::{
    AntigravityConfig, AntigravityDriver, build_antigravity_session_args, parse_antigravity_frame,
};
use rom_providers::drivers::claude::{
    ClaudeConfig, ClaudeDriver, ClaudeProtocol, ClaudeStreamParser, build_claude_session_args,
    claude_mcp_config, claude_permission_mode,
};
use rom_providers::drivers::codex::{
    CodexConfig, CodexDriver, CodexProtocol, CodexRpcParser, build_codex_launch_args,
    build_codex_thread_params, build_codex_turn_params, codex_approval_policy, codex_sandbox,
    codex_turn_usage,
};
use rom_providers::drivers::cursor::{
    CursorConfig, CursorDriver, CursorProtocol, CursorStreamParser, build_cursor_turn_args,
    cursor_runtime_flags,
};
use rom_providers::drivers::fx::{FxConfig, FxDriver, build_fx_session_args, parse_fx_frame};
use rom_providers::drivers::grok::{
    GrokConfig, GrokDriver, GrokProtocol, GrokStreamParser, build_grok_session_args,
    grok_permission_mode,
};
use rom_providers::drivers::kiro::{
    KiroConfig, KiroDriver, KiroProtocol, build_kiro_session_args, kiro_autopilot_value,
    parse_kiro_frame,
};
use rom_providers::drivers::muse::{
    MuseConfig, MuseDriver, MuseProtocol, build_muse_session_args, parse_muse_frame,
};
use rom_providers::drivers::opencode::{
    OpencodeConfig, OpencodeDriver, SseDecoder, build_opencode_run_args, build_opencode_serve_args,
    opencode_event,
};
use rom_providers::drivers::pi::{
    PiConfig, PiDriver, PiProtocol, PiStreamParser, build_pi_session_args, pi_approval_flag,
};
use rom_providers::drivers::process::{
    AcpLiteParser, BinaryResolver, FrameContext, FrameParser, StdioProtocol, acp_cancel_frame,
    acp_prompt_frame, parse_ndjson_line,
};
use rom_providers::drivers::{all_direct_driver_kinds, build_default_direct_drivers};

fn missing_binary() -> PathBuf {
    std::env::temp_dir().join("romulus-direct-driver-missing-binary")
}

fn session_request(binary: Option<PathBuf>) -> SessionStartRequest {
    let mut options = BTreeMap::new();
    if let Some(binary) = binary {
        options.insert(
            "binaryPath".to_string(),
            binary.to_string_lossy().to_string(),
        );
    }
    SessionStartRequest {
        session_id: "session-1".to_string(),
        thread_id: "thread-1".to_string(),
        cwd: PathBuf::from("/workspace"),
        model: Some("model-a".to_string()),
        runtime_mode: RuntimeMode::AutoAcceptEdits,
        options,
        env: BTreeMap::new(),
        mcp_servers: Vec::new(),
        resume_provider_session_id: None,
    }
}

fn turn_request(prompt: &str) -> TurnRequest {
    TurnRequest {
        session_id: "session-1".to_string(),
        turn_id: "turn-1".to_string(),
        prompt: prompt.to_string(),
        model: Some("model-a".to_string()),
        options: BTreeMap::new(),
        attachments: Vec::new(),
    }
}

fn has_pair(args: &[String], first: &str, second: &str) -> bool {
    args.windows(2)
        .any(|pair| pair[0] == first && pair[1] == second)
}

fn protocol_name(kind: ProviderDriverKind) -> &'static str {
    kind.as_str()
}

// ---------------------------------------------------------------------------
// Shared engine plumbing
// ---------------------------------------------------------------------------

#[test]
fn ndjson_framing_ignores_blank_lines_and_rejects_non_json() {
    assert!(parse_ndjson_line("").expect("blank").is_none());
    assert!(parse_ndjson_line("   \r\n").expect("whitespace").is_none());
    let frame = parse_ndjson_line("{\"type\":\"result\"}").expect("frame");
    assert_eq!(
        frame.and_then(|value| value.get("type").cloned()),
        Some(json!("result"))
    );
    assert!(parse_ndjson_line("not json").is_err());
}

#[test]
fn binary_resolver_reports_graceful_unavailability() {
    let resolver = BinaryResolver::new("romulus-missing-cli")
        .with_candidate("romulus-missing-cli-alias")
        .with_explicit_path(missing_binary());
    let error = resolver.resolve().expect_err("missing binary must fail");
    let rendered = error.to_string();
    assert!(
        rendered.contains("does not exist"),
        "unexpected error: {rendered}"
    );
}

#[test]
fn default_drivers_cover_every_direct_kind() {
    let drivers = build_default_direct_drivers();
    let kinds = drivers
        .iter()
        .map(|driver| driver.driver_kind())
        .collect::<Vec<_>>();
    assert_eq!(kinds, all_direct_driver_kinds());
    assert_eq!(kinds.len(), 10);
    for driver in &drivers {
        assert!(driver.provider_instance_id().ends_with(":default"));
    }
    assert_eq!(protocol_name(ProviderDriverKind::OpenCode), "opencode");
}

// ---------------------------------------------------------------------------
// Claude Code
// ---------------------------------------------------------------------------

fn claude_context() -> FrameContext<'static> {
    FrameContext {
        session_id: "session-1",
        turn_id: "turn-1",
    }
}

#[test]
fn claude_maps_runtime_modes_to_permission_flags() {
    assert_eq!(
        claude_permission_mode(RuntimeMode::ApprovalRequired),
        "default"
    );
    assert_eq!(
        claude_permission_mode(RuntimeMode::AutoAcceptEdits),
        "acceptEdits"
    );
    assert_eq!(claude_permission_mode(RuntimeMode::Auto), "acceptEdits");
    assert_eq!(
        claude_permission_mode(RuntimeMode::FullAccess),
        "bypassPermissions"
    );
}

#[test]
fn claude_session_args_use_bidirectional_stream_json() {
    let mut request = session_request(None);
    request.mcp_servers = vec![McpBridgeInjection {
        server_name: "romulus".to_string(),
        command: "rom-mcp".to_string(),
        args: vec!["stdio".to_string()],
        env: BTreeMap::new(),
        http_url: None,
    }];
    let args = build_claude_session_args(&request, &["--debug".to_string()]);
    assert!(args.contains(&"--print".to_string()));
    assert!(args.contains(&"--verbose".to_string()));
    assert!(has_pair(&args, "--output-format", "stream-json"));
    assert!(has_pair(&args, "--input-format", "stream-json"));
    assert!(has_pair(&args, "--permission-mode", "acceptEdits"));
    assert!(has_pair(&args, "--model", "model-a"));
    assert!(args.contains(&"--mcp-config".to_string()));
    assert_eq!(args.last().map(String::as_str), Some("--debug"));

    let rendered = claude_mcp_config(&request.mcp_servers).expect("mcp config");
    let parsed: Value = serde_json::from_str(&rendered).expect("json");
    assert_eq!(
        parsed
            .get("mcpServers")
            .and_then(|servers| servers.get("romulus"))
            .and_then(|server| server.get("command"))
            .and_then(Value::as_str),
        Some("rom-mcp")
    );
}

#[test]
fn claude_parser_reads_init_text_thinking_and_tools() {
    let mut parser = ClaudeStreamParser::new();
    let init = json!({
        "type": "system",
        "subtype": "init",
        "session_id": "claude-session-9",
        "slash_commands": ["/compact", "/clear"],
    });
    let events = parser.parse_frame(&init, &claude_context()).expect("init");
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::SessionStarted { external_session_id: Some(id), .. } if id == "claude-session-9"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::SlashCommandsDiscovered { commands } if commands.len() == 2
    )));
    assert_eq!(
        parser.external_session_id().as_deref(),
        Some("claude-session-9")
    );

    let assistant = json!({
        "type": "assistant",
        "message": {
            "role": "assistant",
            "content": [
                { "type": "thinking", "thinking": "plan" },
                { "type": "text", "text": "hello" },
                { "type": "tool_use", "id": "toolu_1", "name": "Bash", "input": { "command": "ls" } }
            ]
        }
    });
    let events = parser
        .parse_frame(&assistant, &claude_context())
        .expect("assistant");
    assert!(
        events.iter().any(
            |event| matches!(event, ProviderEvent::ThinkingDelta { text, .. } if text == "plan")
        )
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ProviderEvent::TextDelta { text, .. } if text == "hello"))
    );
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::ToolCallStarted { call_id, tool_name, .. } if call_id == "toolu_1" && tool_name == "Bash"
    )));

    let user = json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": [
                { "type": "tool_result", "tool_use_id": "toolu_1", "content": "file.txt" }
            ]
        }
    });
    let events = parser
        .parse_frame(&user, &claude_context())
        .expect("tool result");
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::ToolCallCompleted { call_id, success, .. } if call_id == "toolu_1" && *success
    )));
}

#[test]
fn claude_parser_reads_permission_requests_and_results() {
    let mut parser = ClaudeStreamParser::new();
    let permission = json!({
        "type": "control_request",
        "request_id": "req-7",
        "request": {
            "subtype": "can_use_tool",
            "tool_name": "Bash",
            "display_name": "Run a shell command",
            "input": { "command": "rm -rf build" }
        }
    });
    let events = parser
        .parse_frame(&permission, &claude_context())
        .expect("permission");
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::PermissionRequested { request_id, action, .. }
            if request_id == "req-7" && action == "Bash"
    )));

    let result = json!({
        "type": "result",
        "subtype": "success",
        "stop_reason": "end_turn",
        "total_cost_usd": 0.0123,
        "usage": {
            "input_tokens": 11,
            "output_tokens": 7,
            "cache_read_input_tokens": 3,
            "cache_write_input_tokens": 2
        }
    });
    let events = parser
        .parse_frame(&result, &claude_context())
        .expect("result");
    match events.first() {
        Some(ProviderEvent::TurnCompleted {
            stop_reason, usage, ..
        }) => {
            assert_eq!(stop_reason.as_deref(), Some("end_turn"));
            let usage = usage.as_ref().expect("usage");
            // Anthropic reports cache reads and writes apart; input folds them back in.
            assert_eq!(usage.input_tokens, 16);
            assert_eq!(usage.output_tokens, 7);
            assert_eq!(usage.cache_read_tokens, 3);
            assert_eq!(usage.cache_write_tokens, 2);
            assert_eq!(usage.cost_usd, Some(0.0123));
        }
        other => panic!("unexpected result event: {other:?}"),
    }

    let failure = json!({ "type": "result", "subtype": "error_max_turns", "is_error": true });
    let events = parser
        .parse_frame(&failure, &claude_context())
        .expect("failure");
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::TurnFailed { recoverable, .. } if *recoverable
    )));
}

#[test]
fn claude_permission_frames_allow_and_deny() {
    let protocol = ClaudeProtocol::new(ClaudeConfig::default());
    let allow = protocol
        .permission_frame(
            "req-7",
            &PermissionDecision {
                request_id: "req-7".to_string(),
                allow: true,
                scope: Some("session".to_string()),
                reason: None,
            },
        )
        .expect("allow frame");
    assert_eq!(
        allow.get("type").and_then(Value::as_str),
        Some("control_response")
    );
    assert_eq!(
        allow
            .get("response")
            .and_then(|response| response.get("response"))
            .and_then(|response| response.get("behavior"))
            .and_then(Value::as_str),
        Some("allow")
    );

    let deny = protocol
        .permission_frame(
            "req-7",
            &PermissionDecision {
                request_id: "req-7".to_string(),
                allow: false,
                scope: None,
                reason: Some("policy".to_string()),
            },
        )
        .expect("deny frame");
    assert_eq!(
        deny.get("response")
            .and_then(|response| response.get("response"))
            .and_then(|response| response.get("message"))
            .and_then(Value::as_str),
        Some("policy")
    );
}

// ---------------------------------------------------------------------------
// Codex app-server
// ---------------------------------------------------------------------------

fn codex_context() -> FrameContext<'static> {
    FrameContext {
        session_id: "session-1",
        turn_id: "turn-1",
    }
}

#[test]
fn codex_handshake_learns_the_thread_id() {
    let mut parser = CodexRpcParser::new();
    assert!(!parser.handshake_complete());
    parser
        .parse_frame(
            &json!({ "jsonrpc": "2.0", "id": 1, "result": {} }),
            &codex_context(),
        )
        .expect("initialize");
    assert!(!parser.handshake_complete());
    parser
        .parse_frame(
            &json!({ "jsonrpc": "2.0", "id": 2, "result": { "thread": { "id": "th_9" } } }),
            &codex_context(),
        )
        .expect("thread");
    assert!(parser.handshake_complete());
    assert_eq!(parser.external_session_id().as_deref(), Some("th_9"));
}

#[test]
fn codex_handshake_rejects_an_unauthenticated_initialize() {
    let mut parser = CodexRpcParser::new();
    let error = parser
        .parse_frame(
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "error": { "code": -32000, "message": "not logged in" }
            }),
            &codex_context(),
        )
        .expect_err("auth error");
    assert!(error.to_string().contains("not logged in"));
}

#[test]
fn codex_streams_turn_items_and_usage() {
    let mut parser = CodexRpcParser::new();
    let started = parser
        .parse_frame(
            &json!({
                "jsonrpc": "2.0",
                "method": "turn/started",
                "params": { "turn": { "id": "turn-9", "model": "gpt-5-codex" } }
            }),
            &codex_context(),
        )
        .expect("turn started");
    assert!(started.iter().any(|event| matches!(
        event,
        ProviderEvent::TurnStarted { turn_id, model } if turn_id == "turn-9" && model.as_deref() == Some("gpt-5-codex")
    )));

    let tool = parser
        .parse_frame(
            &json!({
                "jsonrpc": "2.0",
                "method": "item/started",
                "params": { "item": { "id": "item-1", "type": "commandExecution", "command": "ls" } }
            }),
            &codex_context(),
        )
        .expect("item started");
    assert!(tool.iter().any(|event| matches!(
        event,
        ProviderEvent::ToolCallStarted { call_id, tool_name, .. }
            if call_id == "item-1" && tool_name == "commandExecution"
    )));

    let completed = parser
        .parse_frame(
            &json!({
                "jsonrpc": "2.0",
                "method": "item/completed",
                "params": { "item": { "id": "item-1", "type": "commandExecution", "status": "failed" } }
            }),
            &codex_context(),
        )
        .expect("item completed");
    assert!(completed.iter().any(|event| matches!(
        event,
        ProviderEvent::ToolCallCompleted { success, .. } if !success
    )));

    let delta = parser
        .parse_frame(
            &json!({
                "jsonrpc": "2.0",
                "method": "item/agentMessage/delta",
                "params": { "delta": "hi" }
            }),
            &codex_context(),
        )
        .expect("delta");
    assert!(
        delta
            .iter()
            .any(|event| matches!(event, ProviderEvent::TextDelta { text, .. } if text == "hi"))
    );

    let finished = parser
        .parse_frame(
            &json!({
                "jsonrpc": "2.0",
                "method": "turn/completed",
                "params": {
                    "turn": {
                        "id": "turn-9",
                        "status": "completed",
                        "usage": { "input_tokens": 5, "cached_input_tokens": 2, "output_tokens": 3 }
                    }
                }
            }),
            &codex_context(),
        )
        .expect("turn completed");
    match finished.first() {
        Some(ProviderEvent::TurnCompleted { usage, .. }) => {
            let usage = usage.as_ref().expect("usage");
            assert_eq!(usage.input_tokens, 5);
            assert_eq!(usage.output_tokens, 3);
            assert_eq!(usage.cache_read_tokens, 2);
        }
        other => panic!("unexpected completion: {other:?}"),
    }
}

#[test]
fn codex_maps_approval_requests_and_responses() {
    let mut parser = CodexRpcParser::new();
    let events = parser
        .parse_frame(
            &json!({
                "jsonrpc": "2.0",
                "id": 42,
                "method": "item/commandExecution/requestApproval",
                "params": { "command": "rm -rf target" }
            }),
            &codex_context(),
        )
        .expect("approval");
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::PermissionRequested { request_id, action, .. }
            if request_id == "42" && action == "item/commandExecution/requestApproval"
    )));

    let protocol = CodexProtocol::new(CodexConfig::default());
    let frame = protocol
        .permission_frame(
            "42",
            &PermissionDecision {
                request_id: "42".to_string(),
                allow: true,
                scope: None,
                reason: None,
            },
        )
        .expect("permission frame");
    assert_eq!(frame.get("id"), Some(&json!(42)));
    assert_eq!(
        frame
            .get("result")
            .and_then(|result| result.get("decision"))
            .and_then(Value::as_str),
        Some("approved")
    );
}

#[test]
fn codex_thread_and_turn_params_follow_the_runtime_mode() {
    let mut request = session_request(None);
    request.runtime_mode = RuntimeMode::FullAccess;
    request.mcp_servers = vec![McpBridgeInjection {
        server_name: "romulus".to_string(),
        command: "rom-mcp".to_string(),
        args: Vec::new(),
        env: BTreeMap::new(),
        http_url: Some("http://127.0.0.1:43123/mcp".to_string()),
    }];
    let params = build_codex_thread_params(&request);
    assert_eq!(
        params.get("approvalPolicy").and_then(Value::as_str),
        Some(codex_approval_policy(RuntimeMode::FullAccess))
    );
    assert_eq!(
        params.get("sandbox").and_then(Value::as_str),
        Some(codex_sandbox(RuntimeMode::FullAccess))
    );
    assert_eq!(
        params
            .get("mcpServers")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(1)
    );

    let turn = build_codex_turn_params(&turn_request("list files"), "th_9");
    assert_eq!(turn.get("threadId").and_then(Value::as_str), Some("th_9"));
    assert_eq!(
        turn.get("input")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .and_then(|item| item.get("text"))
            .and_then(Value::as_str),
        Some("list files")
    );
    assert_eq!(
        build_codex_launch_args(&["--config".to_string()]),
        vec!["app-server".to_string(), "--config".to_string()]
    );

    let usage = codex_turn_usage(&json!({
        "usage": { "input_tokens": 1, "output_tokens": 2, "cached_input_tokens": 3 }
    }))
    .expect("usage");
    assert_eq!(usage.input_tokens, 1);
    assert_eq!(usage.output_tokens, 2);
}

// ---------------------------------------------------------------------------
// Cursor
// ---------------------------------------------------------------------------

#[test]
fn cursor_turn_args_carry_the_prompt_and_force_flag() {
    let request = turn_request("fix the build");
    let args = build_cursor_turn_args(
        &request,
        RuntimeMode::FullAccess,
        Some("cursor-session-1"),
        &["--approve-mcps".to_string()],
    );
    assert_eq!(args.last().map(String::as_str), Some("fix the build"));
    assert!(args.contains(&"--force".to_string()));
    assert!(has_pair(&args, "--output-format", "stream-json"));
    assert!(has_pair(&args, "--resume", "cursor-session-1"));
    assert!(cursor_runtime_flags(RuntimeMode::ApprovalRequired).is_empty());
}

#[test]
fn cursor_parser_reads_text_tools_and_results() {
    let mut parser = CursorStreamParser::new();
    let context = FrameContext {
        session_id: "session-1",
        turn_id: "turn-1",
    };
    let init = parser
        .parse_frame(
            &json!({ "type": "system", "subtype": "init", "session_id": "cursor-9" }),
            &context,
        )
        .expect("init");
    assert!(init.iter().any(|event| matches!(
        event,
        ProviderEvent::SessionStarted { external_session_id: Some(id), .. } if id == "cursor-9"
    )));
    let text = parser
        .parse_frame(
            &json!({
                "type": "assistant",
                "message": { "content": [{ "type": "text", "text": "done" }] }
            }),
            &context,
        )
        .expect("text");
    assert!(
        text.iter()
            .any(|event| matches!(event, ProviderEvent::TextDelta { text, .. } if text == "done"))
    );
    let result = parser
        .parse_frame(
            &json!({
                "type": "result",
                "subtype": "success",
                "usage": { "inputTokens": 4, "outputTokens": 6 }
            }),
            &context,
        )
        .expect("result");
    match result.first() {
        Some(ProviderEvent::TurnCompleted { usage, .. }) => {
            let usage = usage.as_ref().expect("usage");
            assert_eq!(usage.input_tokens, 4);
            assert_eq!(usage.output_tokens, 6);
        }
        other => panic!("unexpected cursor result: {other:?}"),
    }
}

#[tokio::test]
async fn cursor_command_is_built_without_a_persistent_session_process() {
    let binary = std::env::current_exe().expect("current exe");
    let protocol = CursorProtocol::new(CursorConfig::default().with_binary_path(binary));
    let mut request = turn_request("hello");
    request
        .options
        .insert("runtimeMode".to_string(), "full-access".to_string());
    let spec = protocol
        .turn_spawn_spec(&request, Some("cursor-session-1"))
        .expect("spawn spec");
    assert!(spec.args.contains(&"--force".to_string()));
    assert_eq!(spec.args.last().map(String::as_str), Some("hello"));
    assert!(protocol.per_turn_process());
}

// ---------------------------------------------------------------------------
// Grok
// ---------------------------------------------------------------------------

#[test]
fn grok_args_and_parser_follow_the_runtime_mode() {
    assert_eq!(grok_permission_mode(RuntimeMode::FullAccess), "full-access");
    let request = session_request(None);
    let args = build_grok_session_args(&request, &Vec::new());
    assert!(has_pair(&args, "--permission-mode", "auto-edit"));

    let mut parser = GrokStreamParser::new();
    let context = FrameContext {
        session_id: "session-1",
        turn_id: "turn-1",
    };
    let events = parser
        .parse_frame(&json!({ "type": "text_delta", "text": "hi" }), &context)
        .expect("text");
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ProviderEvent::TextDelta { text, .. } if text == "hi"))
    );
    let events = parser
        .parse_frame(
            &json!({ "type": "permission_request", "id": "p-1", "tool": "shell" }),
            &context,
        )
        .expect("permission");
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::PermissionRequested { request_id, action, .. } if request_id == "p-1" && action == "shell"
    )));
    let events = parser
        .parse_frame(
            &json!({ "type": "result", "stop_reason": "stop" }),
            &context,
        )
        .expect("result");
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ProviderEvent::TurnCompleted { .. }))
    );
}

#[test]
fn grok_permission_frame_records_the_decision() {
    let protocol = GrokProtocol::new(GrokConfig::default());
    let frame = protocol
        .permission_frame(
            "p-1",
            &PermissionDecision {
                request_id: "p-1".to_string(),
                allow: false,
                scope: None,
                reason: Some("denied".to_string()),
            },
        )
        .expect("permission frame");
    assert_eq!(frame.get("decision").and_then(Value::as_str), Some("deny"));
    assert_eq!(frame.get("request_id").and_then(Value::as_str), Some("p-1"));
}

// ---------------------------------------------------------------------------
// Pi
// ---------------------------------------------------------------------------

#[test]
fn pi_args_and_parser_cover_commands_and_turns() {
    assert_eq!(pi_approval_flag(RuntimeMode::ApprovalRequired), "always");
    let request = session_request(None);
    let args = build_pi_session_args(&request, &Vec::new());
    assert!(args.contains(&"--json".to_string()));
    assert!(has_pair(&args, "--approval", "edits"));

    let mut parser = PiStreamParser::new();
    let context = FrameContext {
        session_id: "session-1",
        turn_id: "turn-1",
    };
    let commands = parser
        .parse_frame(
            &json!({ "type": "get_commands", "data": { "commands": [{ "name": "/model" }] } }),
            &context,
        )
        .expect("commands");
    assert!(commands.iter().any(|event| matches!(
        event,
        ProviderEvent::SlashCommandsDiscovered { commands } if commands == &vec!["/model".to_string()]
    )));
    let text = parser
        .parse_frame(&json!({ "type": "text_delta", "text": "ok" }), &context)
        .expect("text");
    assert!(
        text.iter()
            .any(|event| matches!(event, ProviderEvent::TextDelta { text, .. } if text == "ok"))
    );
    let done = parser
        .parse_frame(
            &json!({ "type": "turn_complete", "stopReason": "end" }),
            &context,
        )
        .expect("turn complete");
    assert!(done.iter().any(|event| matches!(
        event,
        ProviderEvent::TurnCompleted { stop_reason, .. } if stop_reason.as_deref() == Some("end")
    )));
}

// ---------------------------------------------------------------------------
// ACP-family drivers: Antigravity, Kiro, fx, Muse
// ---------------------------------------------------------------------------

fn acp_session_update(session_update: &str, extra: Value) -> Value {
    let mut update = json!({ "sessionUpdate": session_update });
    if let (Some(target), Some(extra)) = (update.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            target.insert(key.clone(), value.clone());
        }
    }
    json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "update": update } })
}

#[test]
fn acp_lite_parser_handles_handshake_updates_permissions_and_completion() {
    let mut parser = AcpLiteParser::new(ProviderDriverKind::Kiro);
    let context = FrameContext {
        session_id: "session-1",
        turn_id: "turn-1",
    };
    assert!(!parser.handshake_complete());
    parser
        .parse_frame(
            &json!({ "jsonrpc": "2.0", "id": 1, "result": {} }),
            &context,
        )
        .expect("initialize");
    parser
        .parse_frame(
            &json!({ "jsonrpc": "2.0", "id": 2, "result": { "sessionId": "acp-9" } }),
            &context,
        )
        .expect("session");
    assert!(parser.handshake_complete());
    assert_eq!(parser.external_session_id().as_deref(), Some("acp-9"));

    let text = parser
        .parse_frame(
            &acp_session_update(
                "agent_message_chunk",
                json!({ "content": { "text": "hello" } }),
            ),
            &context,
        )
        .expect("message chunk");
    assert!(
        text.iter()
            .any(|event| matches!(event, ProviderEvent::TextDelta { text, .. } if text == "hello"))
    );

    let tool = parser
        .parse_frame(
            &acp_session_update(
                "tool_call",
                json!({ "toolCallId": "call-1", "title": "shell" }),
            ),
            &context,
        )
        .expect("tool call");
    assert!(tool.iter().any(|event| matches!(
        event,
        ProviderEvent::ToolCallStarted { call_id, tool_name, .. } if call_id == "call-1" && tool_name == "shell"
    )));

    let permission = parser
        .parse_frame(
            &json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "session/request_permission",
                "params": { "reason": "run tests", "toolCall": { "title": "shell" } }
            }),
            &context,
        )
        .expect("permission");
    assert!(permission.iter().any(|event| matches!(
        event,
        ProviderEvent::PermissionRequested { request_id, action, .. }
            if request_id == "7" && action == "shell"
    )));

    let completed = parser
        .parse_frame(
            &json!({ "jsonrpc": "2.0", "id": 3, "result": { "stopReason": "end_turn" } }),
            &context,
        )
        .expect("completion");
    assert!(completed.iter().any(|event| matches!(
        event,
        ProviderEvent::TurnCompleted { stop_reason, .. } if stop_reason.as_deref() == Some("end_turn")
    )));
}

#[test]
fn acp_helpers_build_prompt_cancel_and_permission_frames() {
    let prompt = acp_prompt_frame(3, "acp-9", "hello");
    assert_eq!(
        prompt.get("method").and_then(Value::as_str),
        Some("session/prompt")
    );
    assert_eq!(
        prompt
            .get("params")
            .and_then(|params| params.get("sessionId"))
            .and_then(Value::as_str),
        Some("acp-9")
    );
    let cancel = acp_cancel_frame("acp-9");
    assert_eq!(
        cancel.get("method").and_then(Value::as_str),
        Some("session/cancel")
    );
    assert!(cancel.get("id").is_none());
}

#[test]
fn kiro_args_enable_autopilot_only_for_full_access() {
    assert_eq!(kiro_autopilot_value(RuntimeMode::FullAccess), "on");
    assert_eq!(kiro_autopilot_value(RuntimeMode::Auto), "off");
    let args = build_kiro_session_args(RuntimeMode::FullAccess, &Vec::new());
    assert_eq!(args.first().map(String::as_str), Some("acp"));
    assert!(args.contains(&"--agent-engine=v3".to_string()));
    assert!(has_pair(&args, "--autopilot", "on"));

    let events = parse_kiro_frame(
        &acp_session_update(
            "agent_thought_chunk",
            json!({ "content": { "text": "hmm" } }),
        ),
        "turn-1",
    )
    .expect("thought");
    assert!(
        events.iter().any(
            |event| matches!(event, ProviderEvent::ThinkingDelta { text, .. } if text == "hmm")
        )
    );
}

#[test]
fn fx_args_and_parser_use_the_acp_mode_names() {
    let args = build_fx_session_args(RuntimeMode::Auto, &Vec::new());
    assert_eq!(
        args,
        vec!["acp".to_string(), "--mode".to_string(), "auto".to_string()]
    );
    let events = parse_fx_frame(
        &json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "update": {
            "sessionUpdate": "available_commands_update",
            "availableCommands": [{ "name": "/help" }]
        } } }),
        "turn-1",
    )
    .expect("commands");
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::SlashCommandsDiscovered { commands } if commands == &vec!["/help".to_string()]
    )));
}

#[test]
fn muse_args_cover_read_only_and_full_access_profiles() {
    let approval = build_muse_session_args(RuntimeMode::ApprovalRequired, &Vec::new());
    assert_eq!(approval.first().map(String::as_str), Some("serve"));
    assert!(approval.contains(&"--disable-shell".to_string()));
    assert!(approval.contains(&"--no-session-log".to_string()));
    let full = build_muse_session_args(RuntimeMode::FullAccess, &Vec::new());
    assert!(full.contains(&"--disable-sandbox".to_string()));
    assert!(!full.contains(&"--disable-shell".to_string()));

    let events = parse_muse_frame(
        &json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "update": {
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-2",
            "status": "completed"
        } } }),
        "turn-1",
    )
    .expect("tool update");
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::ToolCallUpdated { call_id, status, .. } if call_id == "call-2" && status == "completed"
    )));
}

#[test]
fn antigravity_args_include_the_profile_directory() {
    let config = AntigravityConfig::default().with_app_data_dir(PathBuf::from("/tmp/agy"));
    let args = build_antigravity_session_args(&config, &Vec::new());
    assert_eq!(args.first().map(String::as_str), Some("acp"));
    assert!(has_pair(&args, "--app-data-dir", "/tmp/agy"));
    let events = parse_antigravity_frame(
        &json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "update": {
            "sessionUpdate": "agent_message_chunk",
            "content": { "text": "hi" }
        } } }),
        "turn-1",
    )
    .expect("message");
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ProviderEvent::TextDelta { text, .. } if text == "hi"))
    );
}

// ---------------------------------------------------------------------------
// OpenCode: SSE decoding, event mapping, wiremock HTTP
// ---------------------------------------------------------------------------

#[test]
fn sse_decoder_handles_chunk_boundaries_and_comments() {
    let mut decoder = SseDecoder::new();
    let mut events = decoder.feed(": keep-alive\n\nevent: message\ndata: {\"a\":");
    assert!(events.is_empty(), "partial event must wait");
    events.extend(decoder.feed("1}\n\n"));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event.as_deref(), Some("message"));
    assert_eq!(events[0].data, "{\"a\":1}");
    assert_eq!(
        events[0].json().and_then(|value| value.get("a").cloned()),
        Some(json!(1))
    );
    assert!(decoder.flush().is_empty());
}

#[test]
fn opencode_events_map_to_provider_events() {
    let text = opencode_event(
        &json!({
            "type": "message.part.updated",
            "properties": { "part": { "type": "text", "text": "hello" } }
        }),
        "turn-1",
    );
    assert!(
        text.iter()
            .any(|event| matches!(event, ProviderEvent::TextDelta { text, .. } if text == "hello"))
    );

    let tool = opencode_event(
        &json!({
            "type": "message.part.updated",
            "properties": { "part": {
                "type": "tool",
                "callID": "call-1",
                "tool": "bash",
                "state": { "status": "running", "input": { "command": "ls" } }
            } }
        }),
        "turn-1",
    );
    assert!(tool.iter().any(|event| matches!(
        event,
        ProviderEvent::ToolCallStarted { call_id, tool_name, .. } if call_id == "call-1" && tool_name == "bash"
    )));

    let idle = opencode_event(
        &json!({ "type": "session.idle", "properties": { "sessionID": "ses_1" } }),
        "turn-1",
    );
    assert!(
        idle.iter()
            .any(|event| matches!(event, ProviderEvent::TurnCompleted { .. }))
    );

    let error = opencode_event(
        &json!({ "type": "session.error", "properties": { "error": { "message": "boom" } } }),
        "turn-1",
    );
    assert!(error.iter().any(|event| matches!(
        event,
        ProviderEvent::TurnFailed { message, .. } if message == "boom"
    )));
}

#[test]
fn opencode_cli_args_match_the_documented_surface() {
    assert_eq!(
        build_opencode_serve_args(4096, &Vec::new()),
        vec![
            "serve".to_string(),
            "--port".to_string(),
            "4096".to_string()
        ]
    );
    let run = build_opencode_run_args("hi", Some("m1"), Some("ses_1"), &Vec::new());
    assert_eq!(run.first().map(String::as_str), Some("run"));
    assert!(has_pair(&run, "--model", "m1"));
    assert!(has_pair(&run, "--session", "ses_1"));
    assert_eq!(run.last().map(String::as_str), Some("hi"));
}

#[tokio::test]
async fn opencode_driver_streams_a_wiremock_turn() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/session"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "ses_1" })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/session/ses_1/message"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(
                    "data: {\"type\":\"message.part.updated\",\"properties\":{\"part\":{\"type\":\"text\",\"text\":\"hi\"}}}\n\n\
                     data: {\"type\":\"session.idle\",\"properties\":{\"sessionID\":\"ses_1\"}}\n\n",
                ),
        )
        .mount(&server)
        .await;

    let driver = OpencodeDriver::with_config(
        "opencode:test",
        OpencodeConfig::default().with_base_url(server.uri()),
    );
    let (sender, mut receiver) = tokio::sync::mpsc::channel(64);
    let handle = driver
        .start_session(session_request(None), sender.clone())
        .await
        .expect("session");
    assert_eq!(handle.external_session_id.as_deref(), Some("ses_1"));

    driver
        .run_turn(turn_request("hello"), sender)
        .await
        .expect("turn");

    let mut events = Vec::new();
    while let Ok(event) = receiver.try_recv() {
        events.push(event);
    }
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ProviderEvent::SessionStarted { .. }))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ProviderEvent::TextDelta { text, .. } if text == "hi"))
    );
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ProviderEvent::TurnCompleted { .. }))
    );
    driver.close_session("session-1").await.expect("close");
}

#[tokio::test]
async fn opencode_probe_reports_server_and_binary_availability() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/config"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let reachable = OpencodeDriver::with_config(
        "opencode:reachable",
        OpencodeConfig::default().with_base_url(server.uri()),
    );
    let descriptor = reachable.probe().await.expect("probe");
    assert!(descriptor.available);
    assert_eq!(descriptor.driver_kind, ProviderDriverKind::OpenCode);

    let unreachable = OpencodeDriver::with_config(
        "opencode:unreachable",
        OpencodeConfig::default()
            .with_base_url("http://127.0.0.1:1")
            .with_binary_path(missing_binary()),
    );
    let descriptor = unreachable.probe().await.expect("probe");
    assert!(!descriptor.available);
    assert!(
        descriptor
            .constraints
            .iter()
            .any(|constraint| constraint.contains("unreachable")),
        "unexpected constraints: {:?}",
        descriptor.constraints
    );
}

// ---------------------------------------------------------------------------
// Capability flags and graceful probe behaviour for every stdio driver
// ---------------------------------------------------------------------------

#[tokio::test]
async fn stdio_drivers_report_capabilities_and_missing_binaries() {
    let claude = ClaudeDriver::with_config(
        "claude:test",
        ClaudeConfig::default().with_binary_path(missing_binary()),
    );
    let codex = CodexDriver::with_config(
        "codex:test",
        CodexConfig::default().with_binary_path(missing_binary()),
    );
    let cursor = CursorDriver::with_config(
        "cursor:test",
        CursorConfig::default().with_binary_path(missing_binary()),
    );
    let grok = GrokDriver::with_config(
        "grok:test",
        GrokConfig::default().with_binary_path(missing_binary()),
    );
    let pi = PiDriver::with_config(
        "pi:test",
        PiConfig::default().with_binary_path(missing_binary()),
    );
    let muse = MuseDriver::with_config(
        "muse:test",
        MuseConfig::default().with_binary_path(missing_binary()),
    );
    let kiro = KiroDriver::with_config(
        "kiro:test",
        KiroConfig::default().with_binary_path(missing_binary()),
    );
    let fx = FxDriver::with_config(
        "fx:test",
        FxConfig::default().with_binary_path(missing_binary()),
    );
    let antigravity = AntigravityDriver::with_config(
        "antigravity:test",
        AntigravityConfig::default().with_binary_path(missing_binary()),
    );

    let descriptors = vec![
        claude.probe().await.expect("claude"),
        codex.probe().await.expect("codex"),
        cursor.probe().await.expect("cursor"),
        grok.probe().await.expect("grok"),
        pi.probe().await.expect("pi"),
        muse.probe().await.expect("muse"),
        kiro.probe().await.expect("kiro"),
        fx.probe().await.expect("fx"),
        antigravity.probe().await.expect("antigravity"),
    ];
    for descriptor in &descriptors {
        assert!(
            !descriptor.available,
            "{} must be unavailable with a missing binary",
            descriptor.driver_kind.as_str()
        );
        assert!(
            descriptor
                .constraints
                .iter()
                .any(|constraint| constraint.contains("unavailable")),
            "{} must explain the unavailability",
            descriptor.driver_kind.as_str()
        );
    }

    let claude_descriptor = &descriptors[0];
    assert!(claude_descriptor.capabilities.streaming);
    assert!(claude_descriptor.capabilities.permission_arbitration);
    assert!(claude_descriptor.capabilities.mcp_stdio_bridge);
    assert!(!claude_descriptor.capabilities.supports_acp_v2);
    assert_eq!(claude_descriptor.runtime_modes.len(), 4);

    let cursor_descriptor = &descriptors[2];
    assert!(!cursor_descriptor.capabilities.permission_arbitration);
    let kiro_descriptor = &descriptors[6];
    assert!(kiro_descriptor.capabilities.supports_acp_v2);
    let fx_descriptor = &descriptors[7];
    assert!(fx_descriptor.capabilities.supports_acp_v2);
    assert!(fx_descriptor.capabilities.streaming);
}

#[tokio::test]
async fn stdio_driver_spawn_specs_carry_cwd_env_and_binary_override() {
    let protocol = ClaudeProtocol::new(ClaudeConfig::default());
    let request = session_request(Some(missing_binary()));
    let error = protocol.spawn_spec(&request).expect_err("missing binary");
    assert!(error.to_string().contains("does not exist"));

    let live = std::env::current_exe().expect("current exe");
    let request = session_request(Some(live.clone()));
    let spec = StdioProtocol::spawn_spec(&protocol, &request).expect("spawn spec");
    assert_eq!(spec.program, live);
    assert_eq!(spec.cwd, Some(PathBuf::from("/workspace")));

    let kiro = KiroProtocol::new(KiroConfig::default());
    let mut request = session_request(Some(std::env::current_exe().expect("current exe")));
    request
        .env
        .insert("KIRO_HOME".to_string(), "/tmp/kiro".to_string());
    let spec = kiro.spawn_spec(&request).expect("kiro spec");
    assert_eq!(
        spec.env.get("KIRO_HOME").map(String::as_str),
        Some("/tmp/kiro")
    );

    let pi = PiProtocol::new(PiConfig::default());
    let spec = pi
        .spawn_spec(&session_request(Some(
            std::env::current_exe().expect("current exe"),
        )))
        .expect("pi spec");
    assert!(spec.args.contains(&"--json".to_string()));

    let muse = MuseProtocol::new(MuseConfig::default());
    let spec = muse
        .spawn_spec(&session_request(Some(
            std::env::current_exe().expect("current exe"),
        )))
        .expect("muse spec");
    assert_eq!(spec.args.first().map(String::as_str), Some("serve"));
}

#[tokio::test]
async fn stdio_driver_session_requests_validate_before_spawning() {
    let driver = ClaudeDriver::new("claude:test");
    let (sender, _receiver) = tokio::sync::mpsc::channel(8);
    let error = driver
        .start_session(session_request(Some(missing_binary())), sender)
        .await
        .expect_err("missing binary must not spawn");
    assert!(error.to_string().contains("does not exist"));

    let close = driver
        .close_session("session-1")
        .await
        .expect_err("unknown session");
    assert!(close.to_string().contains("session-1"));
}

#[test]
fn turn_attachments_are_described_for_every_text_protocol() {
    let mut request = turn_request("review this");
    request.attachments = vec![TurnAttachment {
        id: "attachment-1".to_string(),
        name: "diagram.png".to_string(),
        mime_type: "image/png".to_string(),
        local_path: Some(PathBuf::from("/workspace/diagram.png")),
    }];
    let protocol = ClaudeProtocol::new(ClaudeConfig::default());
    let frames = protocol
        .prompt_frames(&request, Some("claude-9"))
        .expect("frames");
    let rendered = frames.first().cloned().unwrap_or(Value::Null).to_string();
    assert!(rendered.contains("diagram.png"));
    assert!(rendered.contains("claude-9"));
}

#[test]
fn provider_events_round_trip_through_json_for_ui_parity() {
    let event = ProviderEvent::PermissionRequested {
        turn_id: "turn-1".to_string(),
        request_id: "req-7".to_string(),
        action: "Bash".to_string(),
        summary: None,
        details: json!({ "command": "ls" }),
    };
    let encoded = serde_json::to_string(&event).expect("encode");
    let decoded: ProviderEvent = serde_json::from_str(&encoded).expect("decode");
    assert_eq!(decoded, event);
    assert!(encoded.contains("\"type\":\"permissionRequested\""));
}
