//! Offline argument-parsing and end-to-end integration tests for the native `rom` CLI.
//!
//! Every test runs against an isolated `tempfile::tempdir()` home directory and never touches
//! `~/.rom/userdata` or `~/.t3/userdata`.

use anyhow::{Context, Result};
use clap::CommandFactory;
use rom_cli::cli::{
    AuthCommand, AuthPairingCommand, AuthSessionCommand, Commands, EnvironmentCommand,
    ReleaseChannel, ServiceCommand, TraceCommand, WorkflowCommand,
};
use rom_cli::{
    Cli, ROMULUS_ISSUES_URL, ROMULUS_RELEASES_URL, ROMULUS_REPO_URL, build_pairing_url,
    parse_cli_from, parse_duration_seconds, run_cli,
};
use rom_runtime::traces::{DEFAULT_TRACE_MAX_BYTES, LocalTraceWriter, TraceEvent};
use serde_json::{Value, json};
use url::Url;

fn parse_json_output(output: &rom_cli::CommandOutput) -> Result<Value> {
    let rendered = output.render(true);
    serde_json::from_str(&rendered).context("CLI `--json` output was not valid JSON")
}

#[test]
fn clap_command_tree_passes_debug_assert() {
    Cli::command().debug_assert();
}

#[test]
fn parses_all_major_subcommands_and_global_flags() -> Result<()> {
    // Default (no subcommand)
    let cli = parse_cli_from(["rom", "--host", "0.0.0.0", "--port", "4777", "--json"])?;
    assert_eq!(cli.host.as_deref(), Some("0.0.0.0"));
    assert_eq!(cli.port, Some(4777));
    assert!(cli.json);
    assert!(cli.command.is_none());

    // start / serve
    let cli = parse_cli_from(["rom", "start", "--lan", "--bootstrap-pair", "--no-browser"])?;
    assert!(matches!(
        cli.command,
        Some(Commands::Start(ref args)) if args.lan && args.bootstrap_pair && args.no_browser
    ));

    let cli = parse_cli_from(["rom", "serve", "--bootstrap-session", "--tailscale-serve"])?;
    assert!(matches!(
        cli.command,
        Some(Commands::Serve(ref args)) if args.bootstrap_session && args.tailscale_serve
    ));

    // auth session issue / list / revoke
    let cli = parse_cli_from([
        "rom",
        "auth",
        "session",
        "issue",
        "--scope",
        "orchestration:read,access:read",
        "--ttl",
        "15m",
        "--subject",
        "ci-bot",
        "--json",
    ])?;
    assert!(cli.json);
    assert!(matches!(
        cli.command,
        Some(Commands::Auth(ref auth))
            if matches!(
                auth.command,
                AuthCommand::Session(ref session)
                    if matches!(
                        session.command,
                        AuthSessionCommand::Issue(ref issue)
                            if issue.scopes.len() == 2
                                && issue.ttl.as_deref() == Some("15m")
                                && issue.subject.as_deref() == Some("ci-bot")
                    )
            )
    ));

    let cli = parse_cli_from(["rom", "auth", "session", "list", "--json"])?;
    assert!(matches!(
        cli.command,
        Some(Commands::Auth(ref auth))
            if matches!(
                auth.command,
                AuthCommand::Session(ref session)
                    if matches!(session.command, AuthSessionCommand::List)
            )
    ));

    let cli = parse_cli_from(["rom", "auth", "session", "revoke", "sess-123"])?;
    assert!(matches!(
        cli.command,
        Some(Commands::Auth(ref auth))
            if matches!(
                auth.command,
                AuthCommand::Session(ref session)
                    if matches!(
                        session.command,
                        AuthSessionCommand::Revoke { ref session_id } if session_id == "sess-123"
                    )
            )
    ));

    // auth pairing create / list / revoke
    let cli = parse_cli_from([
        "rom",
        "auth",
        "pairing",
        "create",
        "--base-url",
        "http://127.0.0.1:3773",
        "--ttl",
        "10m",
        "--json",
    ])?;
    assert!(matches!(
        cli.command,
        Some(Commands::Auth(ref auth))
            if matches!(
                auth.command,
                AuthCommand::Pairing(ref pairing)
                    if matches!(pairing.command, AuthPairingCommand::Create(_))
            )
    ));

    // pair
    let cli = parse_cli_from(["rom", "pair", "--label", "Phone", "--tailscale", "--json"])?;
    assert!(matches!(
        cli.command,
        Some(Commands::Pair(ref args)) if args.tailscale && args.label.as_deref() == Some("Phone")
    ));

    // environment info / id / list / unlink
    let cli = parse_cli_from(["rom", "environment", "info", "--json"])?;
    assert!(matches!(
        cli.command,
        Some(Commands::Environment(ref env)) if matches!(env.command, EnvironmentCommand::Info)
    ));
    let cli = parse_cli_from(["rom", "environment", "id"])?;
    assert!(matches!(
        cli.command,
        Some(Commands::Environment(ref env)) if matches!(env.command, EnvironmentCommand::Id)
    ));

    // acp-mcp-bridge & acp-mcp-call
    let cli = parse_cli_from([
        "rom",
        "acp-mcp-bridge",
        "--server-url",
        "http://127.0.0.1:3773",
    ])?;
    assert!(matches!(
        cli.command,
        Some(Commands::AcpMcpBridge(ref args))
            if args.server_url.as_deref() == Some("http://127.0.0.1:3773")
    ));

    let cli = parse_cli_from(["rom", "acp-mcp-call", "tool_search", "-"])?;
    assert!(matches!(
        cli.command,
        Some(Commands::AcpMcpCall(ref args))
            if args.tool == "tool_search" && args.arguments.as_deref() == Some("-")
    ));

    // trace query / tail / summary
    let cli = parse_cli_from([
        "rom",
        "trace",
        "query",
        "--level",
        "warn",
        "--target",
        "rom_server",
        "--limit",
        "20",
        "--json",
    ])?;
    assert!(matches!(
        cli.command,
        Some(Commands::Trace(ref trace))
            if matches!(
                trace.command,
                TraceCommand::Query {
                    limit: 20,
                    level: Some(ref lvl),
                    target: Some(ref tgt),
                    ..
                } if lvl == "warn" && tgt == "rom_server"
            )
    ));

    // doctor, status, up, workflow validate, service preflight, update, feedback
    let cli = parse_cli_from(["rom", "doctor", "--dry-run", "--json"])?;
    assert!(matches!(
        cli.command,
        Some(Commands::Doctor(ref args)) if args.dry_run
    ));

    let cli = parse_cli_from(["rom", "status", "--json"])?;
    assert!(matches!(cli.command, Some(Commands::Status(_))));

    let cli = parse_cli_from(["rom", "up", "--lan", "--json"])?;
    assert!(matches!(cli.command, Some(Commands::Up(ref args)) if args.lan));

    let cli = parse_cli_from(["rom", "workflow", "validate", "dag.json", "--json"])?;
    assert!(matches!(
        cli.command,
        Some(Commands::Workflow(ref wf))
            if matches!(wf.command, WorkflowCommand::Validate { ref file } if file == "dag.json")
    ));

    let cli = parse_cli_from(["rom", "service", "preflight", "--json"])?;
    assert!(matches!(
        cli.command,
        Some(Commands::Service(ref svc)) if matches!(svc.command, ServiceCommand::Preflight)
    ));

    let cli = parse_cli_from(["rom", "update", "--channel", "nightly", "--offline"])?;
    assert!(matches!(
        cli.command,
        Some(Commands::Update(ref args))
            if args.channel == ReleaseChannel::Nightly && args.offline
    ));

    let cli = parse_cli_from(["rom", "feedback", "--kind", "bug", "--subject", "cli"])?;
    assert!(matches!(cli.command, Some(Commands::Feedback(_))));

    Ok(())
}

#[test]
fn duration_and_pairing_url_helpers_keep_secrets_in_fragment() -> Result<()> {
    assert_eq!(parse_duration_seconds("45")?, 45);
    assert_eq!(parse_duration_seconds("5m")?, 300);
    assert_eq!(parse_duration_seconds("2h")?, 7_200);
    assert_eq!(parse_duration_seconds("30d")?, 2_592_000);
    assert!(parse_duration_seconds("0").is_err());
    assert!(parse_duration_seconds("abc").is_err());

    let url_str = build_pairing_url("http://127.0.0.1:3773", "secret-pairing-token-xyz")?;
    let parsed = Url::parse(&url_str)?;
    assert_eq!(parsed.path(), "/pair");
    assert_eq!(parsed.fragment(), Some("token=secret-pairing-token-xyz"));
    let query = parsed.query().unwrap_or("");
    assert!(query.contains("target="));
    assert!(
        !query.contains("secret-pairing-token-xyz"),
        "pairing token must never appear in URL query string: {url_str}"
    );
    Ok(())
}

#[tokio::test]
async fn environment_info_initializes_stable_environment_id() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path().to_string_lossy().into_owned();

    let first = run_cli(parse_cli_from([
        "rom",
        "--home",
        &home,
        "environment",
        "info",
        "--json",
    ])?)
    .await?;
    assert_eq!(first.exit_code, 0);
    let first_json = parse_json_output(&first)?;
    let env_id_1 = first_json["environmentId"]
        .as_str()
        .context("missing environmentId")?
        .to_owned();
    assert!(!env_id_1.is_empty());
    assert_eq!(
        first_json["schemaVersion"].as_u64(),
        Some(u64::from(rom_storage::MIGRATION_HEAD))
    );
    assert_eq!(first_json["telemetryDisabled"].as_bool(), Some(true));

    let second = run_cli(parse_cli_from([
        "rom",
        "--home",
        &home,
        "environment",
        "id",
        "--json",
    ])?)
    .await?;
    let second_json = parse_json_output(&second)?;
    assert_eq!(
        second_json["environmentId"].as_str(),
        Some(env_id_1.as_str())
    );

    Ok(())
}

#[tokio::test]
async fn auth_session_issue_list_revoke_roundtrip() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path().to_string_lossy().into_owned();

    let issued = run_cli(parse_cli_from([
        "rom",
        "--home",
        &home,
        "auth",
        "session",
        "issue",
        "--subject",
        "cli-test-user",
        "--scope",
        "orchestration:read,access:read",
        "--ttl",
        "1h",
        "--json",
    ])?)
    .await?;
    assert_eq!(issued.exit_code, 0);
    let issued_json = parse_json_output(&issued)?;
    let session_id = issued_json["sessionId"]
        .as_str()
        .context("missing sessionId")?
        .to_owned();
    assert_eq!(issued_json["subject"].as_str(), Some("cli-test-user"));
    assert_eq!(issued_json["method"].as_str(), Some("cli"));

    let listed = run_cli(parse_cli_from([
        "rom", "--home", &home, "auth", "session", "list", "--json",
    ])?)
    .await?;
    let listed_json = parse_json_output(&listed)?;
    let sessions = listed_json["sessions"]
        .as_array()
        .context("missing sessions array")?;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0]["sessionId"].as_str(), Some(session_id.as_str()));

    let revoked = run_cli(parse_cli_from([
        "rom",
        "--home",
        &home,
        "auth",
        "session",
        "revoke",
        &session_id,
        "--json",
    ])?)
    .await?;
    let revoked_json = parse_json_output(&revoked)?;
    assert_eq!(revoked_json["revoked"].as_bool(), Some(true));

    let after_revoke = run_cli(parse_cli_from([
        "rom", "--home", &home, "auth", "session", "list", "--json",
    ])?)
    .await?;
    let after_json = parse_json_output(&after_revoke)?;
    assert_eq!(after_json["count"].as_u64(), Some(0));

    Ok(())
}

#[tokio::test]
async fn auth_pairing_create_and_pair_place_token_only_in_fragment() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path().to_string_lossy().into_owned();

    let created = run_cli(parse_cli_from([
        "rom",
        "--home",
        &home,
        "auth",
        "pairing",
        "create",
        "--base-url",
        "http://127.0.0.1:3773",
        "--label",
        "Laptop",
        "--json",
    ])?)
    .await?;
    let created_json = parse_json_output(&created)?;
    let link_id = created_json["linkId"]
        .as_str()
        .context("missing linkId")?
        .to_owned();
    let token_1 = created_json["token"]
        .as_str()
        .context("missing token")?
        .to_owned();
    let pairing_url_1 = created_json["pairingUrl"]
        .as_str()
        .context("missing pairingUrl")?;

    let parsed_1 = Url::parse(pairing_url_1)?;
    let expected_fragment_1 = format!("token={token_1}");
    assert_eq!(parsed_1.fragment(), Some(expected_fragment_1.as_str()));
    assert!(!parsed_1.query().unwrap_or("").contains(&token_1));

    // Listing pairing links must never reveal raw credentials.
    let listed = run_cli(parse_cli_from([
        "rom", "--home", &home, "auth", "pairing", "list", "--json",
    ])?)
    .await?;
    let listed_rendered = listed.render(true);
    assert!(listed_rendered.contains(&link_id));
    assert!(
        !listed_rendered.contains(&token_1),
        "pairing list must never leak raw pairing credential"
    );

    // `rom pair` convenience wrapper also places token strictly in fragment.
    let paired = run_cli(parse_cli_from([
        "rom",
        "--home",
        &home,
        "pair",
        "--base-url",
        "https://host.example.ts.net",
        "--json",
    ])?)
    .await?;
    let paired_json = parse_json_output(&paired)?;
    let token_2 = paired_json["token"]
        .as_str()
        .context("missing pair token")?
        .to_owned();
    let pairing_url_2 = paired_json["pairingUrl"]
        .as_str()
        .context("missing pair pairingUrl")?;
    let parsed_2 = Url::parse(pairing_url_2)?;
    let expected_fragment_2 = format!("token={token_2}");
    assert_eq!(parsed_2.fragment(), Some(expected_fragment_2.as_str()));
    assert!(!parsed_2.query().unwrap_or("").contains(&token_2));

    let revoked = run_cli(parse_cli_from([
        "rom", "--home", &home, "auth", "pairing", "revoke", &link_id, "--json",
    ])?)
    .await?;
    let revoked_json = parse_json_output(&revoked)?;
    assert_eq!(revoked_json["revoked"].as_bool(), Some(true));

    Ok(())
}

#[tokio::test]
async fn trace_query_reads_and_redacts_local_ndjson_traces() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let state_dir = dir.path().join("userdata");
    let writer = LocalTraceWriter::in_state_dir(&state_dir, DEFAULT_TRACE_MAX_BYTES)?;

    writer.write_event(
        &TraceEvent::info(
            "rom_server::http",
            "handled request with Authorization: Bearer super-secret-token-12345",
        )
        .with_field("api_key", json!("sk-test-secret-9999")),
    )?;
    writer.write_event(&TraceEvent::warn(
        "rom_server::ws",
        "client disconnected cleanly",
    ))?;

    let home = dir.path().to_string_lossy().into_owned();
    let queried = run_cli(parse_cli_from([
        "rom",
        "--home",
        &home,
        "trace",
        "query",
        "--target",
        "rom_server",
        "--json",
    ])?)
    .await?;
    assert_eq!(queried.exit_code, 0);
    let rendered = queried.render(true);
    assert!(!rendered.contains("super-secret-token-12345"));
    assert!(!rendered.contains("sk-test-secret-9999"));

    let queried_json = parse_json_output(&queried)?;
    assert_eq!(queried_json["count"].as_u64(), Some(2));
    assert_eq!(queried_json["redacted"].as_bool(), Some(true));

    let warn_only = run_cli(parse_cli_from([
        "rom", "--home", &home, "trace", "query", "--level", "warn", "--json",
    ])?)
    .await?;
    let warn_json = parse_json_output(&warn_only)?;
    assert_eq!(warn_json["count"].as_u64(), Some(1));

    Ok(())
}

#[tokio::test]
async fn doctor_runs_offline_and_reports_telemetry_disabled() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path().to_string_lossy().into_owned();

    let output = run_cli(parse_cli_from([
        "rom", "--home", &home, "doctor", "--json",
    ])?)
    .await?;
    assert_eq!(output.exit_code, 0);
    let body = parse_json_output(&output)?;
    assert_eq!(body["ok"].as_bool(), Some(true));
    assert_eq!(body["telemetryDisabled"].as_bool(), Some(true));
    assert_eq!(body["privacy"]["telemetryDisabled"].as_bool(), Some(true));
    assert_eq!(body["privacy"]["analyticsEnabled"].as_bool(), Some(false));
    assert_eq!(
        body["privacy"]["remoteFeedbackEnabled"].as_bool(),
        Some(false)
    );
    assert_eq!(
        body["privacy"]["nodeRuntimeRequired"].as_bool(),
        Some(false)
    );
    assert_eq!(body["database"]["ok"].as_bool(), Some(true));
    assert!(body["providers"]["total"].as_u64().unwrap_or(0) > 0);

    Ok(())
}

#[tokio::test]
async fn feedback_refuses_outbound_telemetry_without_network_calls() -> Result<()> {
    let output = run_cli(parse_cli_from([
        "rom",
        "feedback",
        "--kind",
        "bug",
        "--subject",
        "test",
        "--json",
    ])?)
    .await?;
    assert_ne!(output.exit_code, 0);
    let body = parse_json_output(&output)?;
    assert_eq!(body["enabled"].as_bool(), Some(false));
    assert_eq!(body["telemetryDisabled"].as_bool(), Some(true));
    assert_eq!(body["issuesUrl"].as_str(), Some(ROMULUS_ISSUES_URL));
    Ok(())
}

#[tokio::test]
async fn workflow_validate_project_crud_and_update_offline_work() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path().to_string_lossy().into_owned();

    // Valid workflow DAG
    let valid_dag = dir.path().join("valid-workflow.json");
    std::fs::write(
        &valid_dag,
        serde_json::to_string_pretty(&json!({
            "id": "wf-ci",
            "name": "CI Pipeline",
            "version": 1,
            "steps": [
                { "id": "lint", "name": "Lint", "kind": "step", "depends_on": [] },
                { "id": "test", "name": "Test", "kind": "step", "depends_on": ["lint"] }
            ],
            "enabled": true
        }))?,
    )?;
    let valid_path = valid_dag.to_string_lossy().into_owned();
    let validated = run_cli(parse_cli_from([
        "rom",
        "--home",
        &home,
        "workflow",
        "validate",
        &valid_path,
        "--json",
    ])?)
    .await?;
    let validated_json = parse_json_output(&validated)?;
    assert_eq!(validated_json["valid"].as_bool(), Some(true));
    assert_eq!(validated_json["executionOrder"], json!(["lint", "test"]));

    // Cyclic workflow DAG fails validation cleanly.
    let cyclic_dag = dir.path().join("cyclic-workflow.json");
    std::fs::write(
        &cyclic_dag,
        serde_json::to_string_pretty(&json!({
            "id": "wf-cycle",
            "name": "Cyclic",
            "steps": [
                { "id": "a", "name": "A", "depends_on": ["b"] },
                { "id": "b", "name": "B", "depends_on": ["a"] }
            ]
        }))?,
    )?;
    let cyclic_path = cyclic_dag.to_string_lossy().into_owned();
    let cyclic_result = run_cli(parse_cli_from([
        "rom",
        "--home",
        &home,
        "workflow",
        "validate",
        &cyclic_path,
    ])?)
    .await;
    assert!(cyclic_result.is_err());

    // Project create -> list -> remove roundtrip
    let workspace = dir.path().join("sample-repo");
    std::fs::create_dir_all(&workspace)?;
    let workspace_str = workspace.to_string_lossy().into_owned();
    let created = run_cli(parse_cli_from([
        "rom",
        "--home",
        &home,
        "project",
        "create",
        &workspace_str,
        "--title",
        "Sample Repo",
        "--json",
    ])?)
    .await?;
    let created_json = parse_json_output(&created)?;
    let project_id = created_json["projectId"]
        .as_str()
        .context("missing projectId")?
        .to_owned();
    assert_eq!(created_json["title"].as_str(), Some("Sample Repo"));

    let listed = run_cli(parse_cli_from([
        "rom", "--home", &home, "project", "list", "--json",
    ])?)
    .await?;
    let listed_json = parse_json_output(&listed)?;
    assert_eq!(listed_json["count"].as_u64(), Some(1));

    let removed = run_cli(parse_cli_from([
        "rom",
        "--home",
        &home,
        "project",
        "remove",
        &project_id,
        "--json",
    ])?)
    .await?;
    let removed_json = parse_json_output(&removed)?;
    assert_eq!(removed_json["removed"].as_bool(), Some(true));

    // Update offline points strictly to lucasram20/Romulus
    let update = run_cli(parse_cli_from(["rom", "update", "--offline", "--json"])?).await?;
    let update_json = parse_json_output(&update)?;
    assert_eq!(update_json["repoUrl"].as_str(), Some(ROMULUS_REPO_URL));
    assert_eq!(
        update_json["releasesUrl"].as_str(),
        Some(ROMULUS_RELEASES_URL)
    );

    // Offline in-process MCP tool call (`tool_search`)
    let mcp_call = run_cli(parse_cli_from([
        "rom",
        "--home",
        &home,
        "acp-mcp-call",
        "tool_search",
        "{\"query\":\"thread\"}",
        "--json",
    ])?)
    .await?;
    assert_eq!(mcp_call.exit_code, 0);
    let mcp_json = parse_json_output(&mcp_call)?;
    assert_eq!(mcp_json["isError"].as_bool(), Some(false));
    assert!(
        mcp_json["structuredContent"]["toolCount"]
            .as_u64()
            .unwrap_or(0)
            > 0
    );

    Ok(())
}
