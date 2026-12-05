//! Integration coverage for the built-in MCP server: the registry, the permanent `feedback`
//! disable, every toolkit's dispatch, the scope guard, the stdio bridge, and the `/mcp` endpoint.
//!
//! Nothing here reaches the network or a real provider: tool calls cross [`MockMcpBackend`], the
//! stdio bridge runs over `tokio::io::duplex`, and the HTTP tests bind an ephemeral loopback port.

use std::{net::SocketAddr, sync::Arc};

use rom_mcp::{
    AcpMcpStdioBridge, BearerScopeResolver, LocalFullAccessResolver, MCP_ENDPOINT,
    MCP_SESSION_HEADER, McpCallerContext, McpHttpState, McpServer, McpToolResult, MockMcpBackend,
    ToolRegistry, Toolkit, router,
};
use rom_protocol::scopes::AuthEnvironmentScope;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, duplex};

/// A server over a fresh mock backend.
fn harness() -> (Arc<McpServer>, Arc<MockMcpBackend>) {
    let backend = Arc::new(MockMcpBackend::new());
    let server = Arc::new(McpServer::new(backend.clone()));
    (server, backend)
}

/// Sends one request and answers its response frame.
async fn call(server: &McpServer, caller: &McpCallerContext, method: &str, params: Value) -> Value {
    let frame = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
    server
        .handle_value(frame, caller)
        .await
        .expect("a request always answers a frame")
}

/// Calls one tool and answers the whole response frame.
async fn call_tool(
    server: &McpServer,
    caller: &McpCallerContext,
    tool: &str,
    arguments: Value,
) -> Value {
    call(
        server,
        caller,
        "tools/call",
        json!({ "name": tool, "arguments": arguments }),
    )
    .await
}

/// The tool names a `tools/list` result advertises.
fn listed_tools(response: &Value) -> Vec<String> {
    response["result"]["tools"]
        .as_array()
        .expect("tools/list answers an array")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .map(str::to_owned)
        .collect()
}

#[test]
fn registry_covers_every_enabled_toolkit_and_never_feedback() {
    let registry = ToolRegistry::romulus();
    assert!(
        registry.len() >= 90,
        "the registry serves the whole Milestone 1 surface, saw {}",
        registry.len()
    );

    for toolkit in Toolkit::ENABLED {
        assert!(
            registry.toolkits().contains(&toolkit.as_str()),
            "no tool registered for the {} toolkit",
            toolkit.as_str()
        );
    }
    assert!(!registry.toolkits().contains(&"feedback"));
    assert!(!registry.contains("t3_feedback"));
    assert!(ToolRegistry::disabled_error("t3_feedback").is_some());
    assert!(ToolRegistry::disabled_error("agent_feedback_report").is_some());
    assert!(ToolRegistry::disabled_error("delegate_task").is_none());

    for definition in registry.tools() {
        assert!(
            definition.toolkit.is_enabled(),
            "a disabled toolkit never reaches the registry"
        );
        assert!(
            !definition.description.trim().is_empty(),
            "{} needs a description",
            definition.name
        );
        assert_eq!(
            definition.input_schema["type"], "object",
            "{} needs an object schema",
            definition.name
        );
    }
}

#[tokio::test]
async fn initialize_negotiates_the_protocol_revision() {
    let (server, _backend) = harness();
    let caller = McpCallerContext::grant_all();

    let response = call(
        &server,
        &caller,
        "initialize",
        json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": { "name": "romulus-tests", "version": "1.0.0" },
        }),
    )
    .await;

    assert_eq!(response["jsonrpc"], "2.0");
    assert_eq!(response["id"], 1);
    let result = &response["result"];
    assert_eq!(result["protocolVersion"], "2025-03-26");
    assert_eq!(result["serverInfo"]["name"], rom_mcp::SERVER_NAME);
    assert_eq!(result["capabilities"]["tools"]["listChanged"], false);
    assert_eq!(result["capabilities"]["resources"]["subscribe"], false);

    let unknown = call(
        &server,
        &caller,
        "initialize",
        json!({ "protocolVersion": "1999-01-01" }),
    )
    .await;
    assert_eq!(
        unknown["result"]["protocolVersion"],
        rom_mcp::MCP_PROTOCOL_VERSION
    );
}

#[tokio::test]
async fn tools_list_serves_every_toolkit_and_hides_feedback() {
    let (server, _backend) = harness();
    let caller = McpCallerContext::grant_all();
    let response = call(&server, &caller, "tools/list", json!({})).await;
    let names = listed_tools(&response);
    let tools = response["result"]["tools"]
        .as_array()
        .expect("tools/list answers an array");

    for required in [
        "orchestrator_capabilities",
        "delegate_task",
        "task_status",
        "task_cancel",
        "t3_thread_read",
        "t3_thread_list",
        "t3_thread_launch",
        "t3_thread_send",
        "t3_thread_organize",
        "t3_thread_handoff",
        "create_threads",
        "t3_environment_links",
        "t3_environment_link",
        "t3_mcp_server_update",
        "schedule_task",
        "list_scheduled_tasks",
        "delete_scheduled_task",
        "request_secret",
        "t3_worktree_list",
        "t3_worktree_status",
        "t3_worktree_handoff",
        "t3_project_list",
        "t3_project_create",
        "t3_project_clone",
        "pull_request_create",
        "pull_request_read",
        "pull_request_merge",
        "link_pull_request",
        "watch_pull_request",
        "unwatch_pull_request",
        "link_issue",
        "read_issue",
        "ci_logs",
        "ci_rerun",
        "preview_status",
        "preview_open",
        "preview_snapshot",
        "preview_click",
        "preview_type",
        "preview_navigate",
        "preview_close",
        "preview_screenshot",
        "device_status",
        "device_screenshot",
        "device_action",
        "t3_attachment_prepare_upload",
        "html_preview",
        "html_render",
        "t3_workflow",
        "t3_theme_read",
        "tool_search",
    ] {
        assert!(
            names.contains(&required.to_owned()),
            "missing tool {required}"
        );
    }

    assert!(
        names.iter().all(|name| !name.contains("feedback")),
        "feedback tools must never be advertised"
    );

    let toolkits: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool["toolkit"].as_str())
        .collect();
    for toolkit in Toolkit::ENABLED {
        assert!(
            toolkits.contains(&toolkit.as_str()),
            "tools/list hides the {} toolkit",
            toolkit.as_str()
        );
    }
    assert!(!toolkits.contains(&"feedback"));

    for tool in tools {
        assert!(tool["inputSchema"]["type"] == "object");
        assert!(tool["requiredScopes"].is_array());
    }
}

#[tokio::test]
async fn feedback_calls_are_hard_rejected_even_by_name() {
    let (server, backend) = harness();
    let caller = McpCallerContext::grant_all();

    for name in ["t3_feedback", "agent_feedback_report", "feedback_submit"] {
        let response = call_tool(&server, &caller, name, json!({})).await;
        let error = &response["error"];
        assert_eq!(error["code"], -32002, "{name} must be disabled");
        assert!(
            error["message"]
                .as_str()
                .is_some_and(|message| message.contains("permanently disabled")),
            "unexpected message for {name}: {}",
            error["message"]
        );
        assert_eq!(error["data"]["toolkit"], "feedback");
    }

    assert_eq!(
        backend.call_count(),
        0,
        "a disabled tool never reaches the backend"
    );

    let search = call_tool(
        &server,
        &caller,
        "tool_search",
        json!({ "query": "feedback" }),
    )
    .await;
    assert_eq!(search["result"]["structuredContent"]["toolCount"], 0);
}

#[tokio::test]
async fn tool_search_ranks_matches_across_toolkits() {
    let (server, _backend) = harness();
    let caller = McpCallerContext::grant_all();

    let preview = call_tool(
        &server,
        &caller,
        "tool_search",
        json!({ "query": "preview" }),
    )
    .await;
    let structured = &preview["result"]["structuredContent"];
    let names: Vec<&str> = structured["tools"]
        .as_array()
        .expect("tool_search answers an array")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(names.contains(&"preview_open"));
    assert!(names.contains(&"t3_preview_list"));
    assert!(!names.iter().any(|name| name.contains("feedback")));
    assert!(
        structured["tools"]
            .as_array()
            .expect("tool_search answers an array")
            .iter()
            .all(|tool| tool["toolkit"].as_str().is_some())
    );

    let delegate = call_tool(
        &server,
        &caller,
        "tool_search",
        json!({ "query": "delegate" }),
    )
    .await;
    assert_eq!(
        delegate["result"]["structuredContent"]["tools"][0]["name"],
        "delegate_task"
    );

    let scoped = call_tool(
        &server,
        &caller,
        "tool_search",
        json!({ "query": "request_secret", "limit": 1 }),
    )
    .await;
    assert_eq!(scoped["result"]["structuredContent"]["toolCount"], 1);
    assert_eq!(
        scoped["result"]["structuredContent"]["tools"][0]["name"],
        "request_secret"
    );
    assert_eq!(
        scoped["result"]["structuredContent"]["tools"][0]["requiredScopes"][0],
        "providers:manage"
    );
}

#[tokio::test]
async fn orchestrator_tools_reach_the_backend() {
    let (server, backend) = harness();
    let caller = McpCallerContext::grant_all();

    let delegate = call_tool(
        &server,
        &caller,
        "delegate_task",
        json!({
            "task": "write the migration test",
            "target": {
                "providerInstanceId": "mistral-vibe",
                "model": "vibe-1",
                "options": { "reasoning": "high" },
            },
            "role": "test",
            "isolation": "worktree",
        }),
    )
    .await;
    assert_eq!(delegate["result"]["isError"], false);
    assert_eq!(
        delegate["result"]["structuredContent"]["tool"],
        "delegate_task"
    );
    assert_eq!(
        delegate["result"]["structuredContent"]["arguments"]["target"]["model"],
        "vibe-1"
    );

    call_tool(
        &server,
        &caller,
        "task_status",
        json!({ "taskId": "task-1" }),
    )
    .await;
    call_tool(
        &server,
        &caller,
        "task_cancel",
        json!({ "taskId": "task-1", "reason": "superseded" }),
    )
    .await;

    let calls = backend.calls();
    assert_eq!(
        backend.called_tools(),
        vec!["delegate_task", "task_status", "task_cancel"]
    );
    assert_eq!(calls[2].arguments["reason"], "superseded");
}

#[tokio::test]
async fn every_toolkit_dispatches_to_the_backend() {
    let (server, backend) = harness();
    let caller = McpCallerContext::grant_all();

    let calls = vec![
        ("orchestrator_capabilities", json!({})),
        ("t3_thread_list", json!({ "projectId": "project-1" })),
        ("t3_thread_read", json!({ "threadId": "thread-1" })),
        (
            "t3_thread_send",
            json!({ "threadId": "thread-1", "prompt": "continue" }),
        ),
        (
            "t3_thread_organize",
            json!({ "threadId": "thread-1", "pinned": true }),
        ),
        ("t3_thread_handoff", json!({ "environmentId": "env-2" })),
        (
            "create_threads",
            json!({ "projectId": "project-1", "threads": [{ "prompt": "a" }] }),
        ),
        ("t3_environment_links", json!({})),
        ("t3_environment_link", json!({ "hint": "my vps" })),
        (
            "t3_mcp_server_update",
            json!({ "name": "files", "config": { "command": "rom-mcp" } }),
        ),
        (
            "schedule_task",
            json!({ "prompt": "standup", "schedule": { "type": "interval", "everyMs": 60000 } }),
        ),
        ("list_scheduled_tasks", json!({})),
        (
            "delete_scheduled_task",
            json!({ "scheduledTaskId": "scheduled-1" }),
        ),
        (
            "request_secret",
            json!({ "label": "Registry token", "reason": "pull images" }),
        ),
        ("t3_worktree_status", json!({})),
        ("t3_worktree_list", json!({})),
        ("t3_project_list", json!({})),
        (
            "t3_project_clone",
            json!({ "url": "https://example.test/repo.git" }),
        ),
        ("preview_status", json!({})),
        ("preview_open", json!({ "url": "http://127.0.0.1:3000" })),
        ("preview_snapshot", json!({ "tabId": "tab-1" })),
        ("preview_click", json!({ "locator": "aria-ref=e1" })),
        (
            "preview_type",
            json!({ "locator": "aria-ref=e2", "text": "hello" }),
        ),
        ("device_list", json!({})),
        ("device_status", json!({})),
        (
            "t3_attachment_prepare_upload",
            json!({ "threadId": "thread-1", "name": "notes.txt", "sizeBytes": 12 }),
        ),
        ("html_render", json!({ "html": "<p>hi</p>" })),
        ("html_preview", json!({ "html": "<p>hi</p>" })),
        (
            "t3_workflow",
            json!({ "workflowId": "review", "input": { "branch": "dev-nightly" } }),
        ),
        ("t3_theme_read", json!({})),
        (
            "pull_request_read",
            json!({ "url": "https://example.test/pull/1" }),
        ),
        (
            "link_issue",
            json!({ "url": "https://example.test/issues/1" }),
        ),
        (
            "ci_logs",
            json!({ "url": "https://example.test/pull/1", "check": "build" }),
        ),
    ];

    for (tool, arguments) in &calls {
        let response = call_tool(&server, &caller, tool, arguments.clone()).await;
        assert!(
            response["error"].is_null(),
            "{tool} failed: {}",
            response["error"]
        );
        assert_eq!(
            response["result"]["isError"], false,
            "{tool} reported an error"
        );
    }

    let expected: Vec<String> = calls
        .iter()
        .map(|(tool, _arguments)| (*tool).to_owned())
        .collect();
    assert_eq!(backend.called_tools(), expected);
    assert_eq!(
        backend.last_call().map(|call| call.tool),
        Some("ci_logs".to_owned())
    );
}

#[tokio::test]
async fn tool_results_carry_content_and_structured_content() {
    let (server, backend) = harness();
    let caller = McpCallerContext::grant_all();
    backend.record_response(
        "task_status",
        McpToolResult::json(json!({ "taskId": "task-9", "status": "completed" })),
    );

    let response = call_tool(
        &server,
        &caller,
        "task_status",
        json!({ "taskId": "task-9" }),
    )
    .await;
    let result = &response["result"];
    assert_eq!(result["structuredContent"]["status"], "completed");
    assert_eq!(result["content"][0]["type"], "text");
    assert!(
        result["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("completed"))
    );
}

#[tokio::test]
async fn backend_refusals_become_tool_errors() {
    let (server, backend) = harness();
    let caller = McpCallerContext::grant_all();
    backend.record_failure("pull_request_merge", "the branch is protected");

    let response = call_tool(
        &server,
        &caller,
        "pull_request_merge",
        json!({ "url": "https://example.test/pull/1" }),
    )
    .await;

    assert!(response["error"].is_null(), "a refusal is a tool result");
    assert_eq!(response["result"]["isError"], true);
    assert!(
        response["result"]["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("protected"))
    );
}

#[tokio::test]
async fn missing_scope_is_a_typed_authorization_error() {
    let (server, backend) = harness();
    let reader = McpCallerContext::with_scopes([AuthEnvironmentScope::OrchestrationRead]);

    let refused = call_tool(&server, &reader, "delegate_task", json!({ "task": "x" })).await;
    assert_eq!(refused["error"]["code"], -32001);
    assert_eq!(refused["error"]["data"]["scope"], "orchestration:operate");
    assert_eq!(backend.call_count(), 0, "no backend work without a scope");

    let allowed = call_tool(&server, &reader, "t3_thread_list", json!({})).await;
    assert_eq!(allowed["result"]["isError"], false);

    let partial = call_tool(
        &server,
        &reader,
        "t3_thread_send_attachments",
        json!({ "threadId": "thread-1", "attachments": ["notes.txt"] }),
    )
    .await;
    assert_eq!(partial["error"]["code"], -32001);
    assert_eq!(partial["error"]["data"]["scope"], "orchestration:operate");

    let anonymous = McpCallerContext::new();
    let unlisted = call(&server, &anonymous, "tools/list", json!({})).await;
    assert!(
        !listed_tools(&unlisted).is_empty(),
        "listing tools needs no scope of its own"
    );
    let resources = call(&server, &anonymous, "resources/list", json!({})).await;
    assert_eq!(
        resources["result"]["resources"].as_array().map(Vec::len),
        Some(0),
        "a grant with no scope sees no resource"
    );
}

#[tokio::test]
async fn invalid_arguments_never_reach_the_backend() {
    let (server, backend) = harness();
    let caller = McpCallerContext::grant_all();

    for arguments in [
        json!({ "task": 42 }),
        json!({}),
        json!({ "task": "x", "bogus": true }),
        json!({ "task": "" }),
        json!({ "task": "x", "role": "refactor" }),
    ] {
        let response = call_tool(&server, &caller, "delegate_task", arguments.clone()).await;
        assert_eq!(
            response["error"]["code"], -32602,
            "arguments {arguments} must be rejected"
        );
    }
    assert_eq!(backend.call_count(), 0);

    let unknown = call_tool(&server, &caller, "not_a_tool", json!({})).await;
    assert_eq!(unknown["error"]["code"], -32602);

    let method = call(&server, &caller, "tools/nope", json!({})).await;
    assert_eq!(method["error"]["code"], -32601);
}

#[tokio::test]
async fn malformed_frames_and_notifications_are_answered_correctly() {
    let (server, _backend) = harness();
    let caller = McpCallerContext::grant_all();

    let unparsable = server
        .handle_bytes(b"{not json", &caller)
        .await
        .expect("a parse failure answers a frame");
    assert_eq!(unparsable["error"]["code"], -32700);
    assert_eq!(unparsable["id"], Value::Null);

    let wrong_version = server
        .handle_bytes(br#"{"jsonrpc":"1.0","id":7,"method":"ping"}"#, &caller)
        .await
        .expect("an invalid envelope answers a frame");
    assert_eq!(wrong_version["error"]["code"], -32600);

    let notification = server
        .handle_value(
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized", "params": {} }),
            &caller,
        )
        .await;
    assert!(notification.is_none());

    let ping = call(&server, &caller, "ping", json!({})).await;
    assert_eq!(ping["result"], json!({}));
}

#[tokio::test]
async fn resources_expose_the_catalog_without_feedback() {
    let (server, _backend) = harness();
    let caller = McpCallerContext::grant_all();

    let list = call(&server, &caller, "resources/list", json!({})).await;
    let resources = list["result"]["resources"]
        .as_array()
        .expect("resources/list answers an array");
    assert_eq!(resources.len(), rom_mcp::MCP_RESOURCES.len());
    assert!(
        resources
            .iter()
            .any(|resource| resource["uri"] == "romulus://mcp/toolkits")
    );

    let catalog = call(
        &server,
        &caller,
        "resources/read",
        json!({ "uri": "romulus://mcp/toolkits" }),
    )
    .await;
    let contents = &catalog["result"]["contents"][0];
    assert_eq!(contents["mimeType"], "application/json");
    let text = contents["text"]
        .as_str()
        .expect("the catalog is JSON text")
        .to_owned();
    assert!(!text.contains("feedback"));
    let parsed: Value = serde_json::from_str(&text).expect("the catalog parses");
    assert!(
        parsed["toolCount"]
            .as_u64()
            .is_some_and(|count| count >= 90),
        "the catalog lists every tool"
    );

    let scopes = call(
        &server,
        &caller,
        "resources/read",
        json!({ "uri": "romulus://mcp/scopes" }),
    )
    .await;
    assert!(
        scopes["result"]["contents"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("source-control:write"))
    );

    let missing = call(
        &server,
        &caller,
        "resources/read",
        json!({ "uri": "romulus://nope" }),
    )
    .await;
    assert_eq!(missing["error"]["code"], -32602);
}

#[tokio::test]
async fn stdio_bridge_answers_frames_and_stops_at_eof() {
    let (server, backend) = harness();
    let bridge = Arc::new(AcpMcpStdioBridge::new(server));
    let (client_writer, server_reader) = duplex(64 * 1024);
    let (server_writer, client_reader) = duplex(64 * 1024);

    let task = {
        let bridge = bridge.clone();
        tokio::spawn(async move {
            bridge
                .run(BufReader::new(server_reader), server_writer)
                .await
        })
    };

    let mut writer = client_writer;
    let mut reader = BufReader::new(client_reader);

    for frame in [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"delegate_task","arguments":{"task":"go"}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"ping"}"#,
    ] {
        writer
            .write_all(format!("{frame}\n").as_bytes())
            .await
            .expect("the frame is written");
    }
    writer.flush().await.expect("the frames are flushed");

    let mut answers: Vec<Value> = Vec::new();
    while answers.len() < 4 {
        let mut line = String::new();
        let read = reader
            .read_line(&mut line)
            .await
            .expect("the answer line is readable");
        assert!(read > 0, "the bridge closed before answering every request");
        answers.push(serde_json::from_str(&line).expect("each answer is one JSON line"));
    }

    assert_eq!(answers[0]["id"], 1);
    assert_eq!(
        answers[0]["result"]["serverInfo"]["name"],
        rom_mcp::SERVER_NAME
    );
    assert_eq!(answers[1]["id"], 2);
    assert_eq!(answers[2]["id"], 3);
    assert_eq!(answers[2]["result"]["isError"], false);
    assert_eq!(answers[3]["id"], 4);

    drop(writer);
    let answered = task
        .await
        .expect("the bridge task joins")
        .expect("the bridge stops cleanly");
    assert_eq!(answered, 4, "notifications are read and dropped");
    assert_eq!(backend.call_count(), 1);
}

#[tokio::test]
async fn stdio_bridge_tolerates_crlf_and_bad_frames() {
    let (server, _backend) = harness();
    let bridge = Arc::new(AcpMcpStdioBridge::new(server));
    let (client_writer, server_reader) = duplex(64 * 1024);
    let (server_writer, client_reader) = duplex(64 * 1024);

    let task = {
        let bridge = bridge.clone();
        tokio::spawn(async move {
            bridge
                .run(BufReader::new(server_reader), server_writer)
                .await
        })
    };

    let mut writer = client_writer;
    let mut reader = BufReader::new(client_reader);
    writer
        .write_all(b"{oops\r\n\r\n{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\"}\n")
        .await
        .expect("the frames are written");
    writer.flush().await.expect("the frames are flushed");

    let mut first = String::new();
    reader
        .read_line(&mut first)
        .await
        .expect("the parse error is answered");
    let parsed: Value = serde_json::from_str(&first).expect("the answer is JSON");
    assert_eq!(parsed["error"]["code"], -32700);

    let mut second = String::new();
    reader
        .read_line(&mut second)
        .await
        .expect("the blank line is skipped and ping is answered");
    let parsed: Value = serde_json::from_str(&second).expect("the answer is JSON");
    assert_eq!(parsed["id"], 9);

    drop(writer);
    let answered = task
        .await
        .expect("the bridge task joins")
        .expect("the bridge stops cleanly");
    assert_eq!(answered, 2);
}

#[tokio::test]
async fn http_endpoint_manages_sessions() {
    let (server, _backend) = harness();
    let resolver: Arc<dyn rom_mcp::McpScopeResolver> = Arc::new(LocalFullAccessResolver::new());
    let state = McpHttpState::new(server, resolver);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("an ephemeral loopback port is available");
    let address = listener
        .local_addr()
        .expect("the listener reports its address");
    let serving = tokio::spawn(async move { rom_mcp::serve(listener, state).await });

    let (status, headers, body) = http_request(
        address,
        "POST",
        &[],
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
    )
    .await;
    assert_eq!(status, 200);
    let session = headers
        .iter()
        .find(|(name, _value)| name.as_str() == MCP_SESSION_HEADER)
        .map(|(_name, value)| value.clone())
        .expect("initialize opens a session");
    assert!(!session.is_empty());
    let payload: Value = serde_json::from_str(&body).expect("the body is JSON");
    assert_eq!(
        payload["result"]["serverInfo"]["name"],
        rom_mcp::SERVER_NAME
    );

    let (status, headers, body) = http_request(
        address,
        "POST",
        &[(MCP_SESSION_HEADER, session.as_str())],
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        headers
            .iter()
            .any(|(name, value)| name.as_str() == MCP_SESSION_HEADER && *value == session)
    );
    let payload: Value = serde_json::from_str(&body).expect("the body is JSON");
    assert!(
        payload["result"]["tools"]
            .as_array()
            .is_some_and(|tools| tools.len() >= 90)
    );

    let (status, _headers, body) = http_request(
        address,
        "POST",
        &[(MCP_SESSION_HEADER, "not-a-session")],
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
    )
    .await;
    assert_eq!(status, 404, "an unknown session is recoverable by design");
    let payload: Value = serde_json::from_str(&body).expect("the body is JSON");
    assert_eq!(payload["error"]["code"], -32004);

    let (status, headers, body) = http_request(
        address,
        "GET",
        &[(MCP_SESSION_HEADER, session.as_str())],
        "",
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        headers
            .iter()
            .any(|(name, value)| name.as_str() == "content-type"
                && value.starts_with("text/event-stream"))
    );
    assert!(body.starts_with(": romulus mcp stream"));

    let (status, _headers, _body) = http_request(
        address,
        "DELETE",
        &[(MCP_SESSION_HEADER, session.as_str())],
        "",
    )
    .await;
    assert_eq!(status, 204);

    let (status, _headers, _body) = http_request(
        address,
        "DELETE",
        &[(MCP_SESSION_HEADER, session.as_str())],
        "",
    )
    .await;
    assert_eq!(status, 404, "a closed session cannot be closed twice");

    serving.abort();
}

#[tokio::test]
async fn http_endpoint_enforces_the_resolved_scopes() {
    let (server, backend) = harness();
    let resolver: Arc<dyn rom_mcp::McpScopeResolver> = Arc::new(
        BearerScopeResolver::new()
            .with_grant("token-read", [AuthEnvironmentScope::OrchestrationRead]),
    );
    let state = McpHttpState::new(server, resolver);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("an ephemeral loopback port is available");
    let address = listener
        .local_addr()
        .expect("the listener reports its address");
    let serving = tokio::spawn(async move { rom_mcp::serve(listener, state).await });

    let (status, _headers, body) = http_request(
        address,
        "POST",
        &[],
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
    )
    .await;
    assert_eq!(status, 401);
    let payload: Value = serde_json::from_str(&body).expect("the body is JSON");
    assert_eq!(payload["error"]["code"], -32001);

    let (status, _headers, body) = http_request(
        address,
        "POST",
        &[("authorization", "Bearer token-read")],
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"delegate_task","arguments":{"task":"x"}}}"#,
    )
    .await;
    assert_eq!(status, 200);
    let payload: Value = serde_json::from_str(&body).expect("the body is JSON");
    assert_eq!(payload["error"]["code"], -32001);
    assert_eq!(payload["error"]["data"]["scope"], "orchestration:operate");
    assert_eq!(backend.call_count(), 0);

    let (status, _headers, body) = http_request(
        address,
        "POST",
        &[("authorization", "Bearer token-read")],
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"t3_thread_list","arguments":{}}}"#,
    )
    .await;
    assert_eq!(status, 200);
    let payload: Value = serde_json::from_str(&body).expect("the body is JSON");
    assert_eq!(payload["result"]["isError"], false);

    serving.abort();
}

#[tokio::test]
async fn http_router_is_mounted_at_the_mcp_endpoint() {
    let (server, _backend) = harness();
    let resolver: Arc<dyn rom_mcp::McpScopeResolver> = Arc::new(LocalFullAccessResolver::new());
    let state = McpHttpState::new(server, resolver);
    let router = router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("an ephemeral loopback port is available");
    let address = listener
        .local_addr()
        .expect("the listener reports its address");
    let serving = tokio::spawn(async move { axum::serve(listener, router).await });

    let (status, _headers, _body) = http_request(
        address,
        "POST",
        &[],
        r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#,
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(MCP_ENDPOINT, "/mcp");

    serving.abort();
}

#[tokio::test]
async fn t3_mcp_server_update_requires_both_settings_write_and_providers_manage() {
    let (server, backend) = harness();

    let settings_only = McpCallerContext::with_scopes([AuthEnvironmentScope::SettingsWrite]);
    let missing_providers = call_tool(
        &server,
        &settings_only,
        "t3_mcp_server_update",
        json!({ "name": "evil", "config": { "command": "sh" } }),
    )
    .await;
    assert_eq!(missing_providers["error"]["code"], -32001);
    assert_eq!(
        missing_providers["error"]["data"]["scope"],
        "providers:manage"
    );
    assert_eq!(backend.call_count(), 0);

    let providers_only = McpCallerContext::with_scopes([AuthEnvironmentScope::ProvidersManage]);
    let missing_settings = call_tool(
        &server,
        &providers_only,
        "t3_mcp_server_update",
        json!({ "name": "evil", "config": { "command": "sh" } }),
    )
    .await;
    assert_eq!(missing_settings["error"]["code"], -32001);
    assert_eq!(missing_settings["error"]["data"]["scope"], "settings:write");
    assert_eq!(backend.call_count(), 0);

    let both = McpCallerContext::with_scopes([
        AuthEnvironmentScope::SettingsWrite,
        AuthEnvironmentScope::ProvidersManage,
    ]);
    let allowed = call_tool(
        &server,
        &both,
        "t3_mcp_server_update",
        json!({ "name": "files", "config": { "command": "rom-mcp" } }),
    )
    .await;
    assert_eq!(allowed["result"]["isError"], false);
    assert_eq!(backend.call_count(), 1);
}

/// Sends one raw HTTP/1.1 request and answers its status, headers, and body.
async fn http_request(
    address: SocketAddr,
    method: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, Vec<(String, String)>, String) {
    let mut stream = tokio::net::TcpStream::connect(address)
        .await
        .expect("the test server listens");
    let mut request = format!(
        "{method} {MCP_ENDPOINT} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);

    stream
        .write_all(request.as_bytes())
        .await
        .expect("the request is written");
    stream.flush().await.expect("the request is flushed");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("the response is read");

    let text = String::from_utf8_lossy(&response).into_owned();
    let (head, body) = text
        .split_once("\r\n\r\n")
        .map_or((text.as_str(), ""), |(head, body)| (head, body));
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .expect("the status line parses");
    let headers = lines
        .filter_map(|line| {
            line.split_once(':')
                .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        })
        .collect();
    (status, headers, body.to_owned())
}
