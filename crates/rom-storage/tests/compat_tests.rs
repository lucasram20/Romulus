//! Compatibility and persistence tests for `rom-storage`.
//!
//! Every test works on a temporary copy of `fixtures/statev2-baseline.sqlite` or on a fresh database
//! inside a `TempDir`. Nothing here touches the developer's live `~/.rom/userdata`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use pretty_assertions::assert_eq;
use rom_storage::migrations::{self, InitOutcome, MIGRATION_HEAD as MIGRATION_HEAD_ID};
use rom_storage::stores::{
    auth, events, peer_links, projections, receipts, scheduled_tasks, settings,
};
use rom_storage::{MIGRATION_HEAD, StorageEngine, StorageError};

/// Timestamp every fixture row starts at.
const TS: &str = "2026-12-05T10:00:00.000Z";
/// One minute after [`TS`].
const TS_LATER: &str = "2026-12-05T10:01:00.000Z";
/// One hour after [`TS`].
const TS_LATER_STILL: &str = "2026-12-05T11:00:00.000Z";

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures")
}

/// Copies the Milestone 1 baseline database into `directory` and returns its path.
fn baseline_copy(directory: &Path) -> PathBuf {
    let path = directory.join("statev2.sqlite");
    std::fs::copy(fixtures().join("statev2-baseline.sqlite"), &path)
        .expect("copy statev2-baseline.sqlite into the temp directory");
    path
}

fn open_copy(directory: &Path) -> (PathBuf, StorageEngine) {
    let path = baseline_copy(directory);
    let engine = StorageEngine::open(&path).expect("open the baseline copy");
    (path, engine)
}

/// The schema objects and migration ledger of a database, read without the engine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Snapshot {
    tables: BTreeSet<String>,
    indexes: BTreeSet<String>,
    triggers: BTreeSet<String>,
    migrations: Vec<(i64, String)>,
}

impl Snapshot {
    fn read(connection: &rusqlite::Connection) -> Self {
        let mut snapshot = Self::default();
        let mut statement = connection
            .prepare("SELECT type, name FROM sqlite_schema")
            .expect("read sqlite_schema");
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .expect("query sqlite_schema");
        for row in rows {
            let (kind, name) = row.expect("decode sqlite_schema row");
            match kind.as_str() {
                "table" => snapshot.tables.insert(name),
                "index" => snapshot.indexes.insert(name),
                "trigger" => snapshot.triggers.insert(name),
                _ => continue,
            };
        }
        let mut ledger = connection
            .prepare("SELECT migration_id, name FROM effect_sql_migrations ORDER BY migration_id")
            .expect("read migration ledger");
        let rows = ledger
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .expect("query migration ledger");
        for row in rows {
            snapshot.migrations.push(row.expect("decode migration row"));
        }
        snapshot
    }
}

fn snapshot_of(engine: &StorageEngine) -> Snapshot {
    engine
        .read(|connection| Ok(Snapshot::read(connection)))
        .expect("read the schema snapshot")
}

fn snapshot_at(path: &Path) -> Snapshot {
    let connection = rusqlite::Connection::open(path).expect("open the database directly");
    Snapshot::read(&connection)
}

/// Row counts per user table, for asserting a failed open did not lose data.
fn table_counts(path: &Path) -> BTreeMap<String, i64> {
    let connection = rusqlite::Connection::open(path).expect("open the database directly");
    let mut statement = connection
        .prepare(
            "SELECT name FROM sqlite_schema
             WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
        )
        .expect("list user tables");
    let names: Vec<String> = statement
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query user tables")
        .collect::<Result<_, _>>()
        .expect("decode user table names");
    let mut counts = BTreeMap::new();
    for name in names {
        let count: i64 = connection
            .query_row(&format!("SELECT COUNT(*) FROM \"{name}\""), [], |row| {
                row.get(0)
            })
            .expect("count rows in a user table");
        counts.insert(name, count);
    }
    counts
}

fn exec_batch(path: &Path, sql: &str) {
    let connection = rusqlite::Connection::open(path).expect("open the database directly");
    connection
        .execute_batch(sql)
        .expect("apply the fixture mutation");
}

fn scalar_i64(engine: &StorageEngine, sql: &str) -> i64 {
    engine
        .read(|connection| {
            connection
                .query_row(sql, [], |row| row.get::<_, i64>(0))
                .map_err(|error| StorageError::sql("read a scalar in a test", error))
        })
        .expect("read a scalar")
}

// ---------------------------------------------------------------- fixture rows

fn sample_project() -> projections::Project {
    projections::Project {
        project_id: "project-1".to_owned(),
        title: "Romulus".to_owned(),
        workspace_root: "/work/romulus".to_owned(),
        scripts_json: r#"{"test":"vitest","build":"vp build"}"#.to_owned(),
        created_at: TS.to_owned(),
        updated_at: TS.to_owned(),
        deleted_at: None,
        default_model_selection_json: Some(r#"{"provider":"mistral","model":"vibe"}"#.to_owned()),
        default_thread_env_mode: Some("worktree".to_owned()),
        favicon_path: Some(".rom/favicon.png".to_owned()),
        auto_pull: true,
        project_icon_json: Some(r#"{"kind":"emoji","value":"🌱"}"#.to_owned()),
        pinned_at: Some(TS.to_owned()),
        archived_at: None,
        has_custom_title: true,
        tracked_folders_json: r#"["crates","apps"]"#.to_owned(),
    }
}

fn sample_thread() -> projections::Thread {
    projections::Thread {
        thread_id: "thread-1".to_owned(),
        project_id: "project-1".to_owned(),
        title: "Implement rom-storage".to_owned(),
        branch: Some("t3/rom-storage".to_owned()),
        worktree_path: Some("/work/romulus/.rom/worktrees/rom-storage".to_owned()),
        latest_turn_id: Some("turn-1".to_owned()),
        created_at: TS.to_owned(),
        updated_at: TS_LATER.to_owned(),
        deleted_at: None,
        runtime_mode: "full-access".to_owned(),
        interaction_mode: "default".to_owned(),
        model_selection_json: Some(r#"{"provider":"mistral","model":"vibe"}"#.to_owned()),
        archived_at: None,
        latest_user_message_at: Some(TS.to_owned()),
        pending_approval_count: 1,
        pending_user_input_count: 0,
        has_actionable_proposed_plan: true,
        settled_override: Some("unsettled".to_owned()),
        settled_at: Some(TS_LATER.to_owned()),
        snoozed_until: Some(TS_LATER_STILL.to_owned()),
        snoozed_at: Some(TS.to_owned()),
        title_regeneration_request_id: Some("title-request-1".to_owned()),
        title_regeneration_started_at: Some(TS.to_owned()),
        pinned_at: Some(TS.to_owned()),
        pin_order_key: Some("0001".to_owned()),
        linked_pull_request_json: Some(r#"{"number":42}"#.to_owned()),
        unsettled_at: Some(TS_LATER.to_owned()),
        branch_pull_request_json: Some(r#"{"number":43}"#.to_owned()),
        active_order_key: Some("0002".to_owned()),
        title_state_json: Some(r#"{"status":"generated"}"#.to_owned()),
        auto_settle_disabled_at: None,
    }
}

fn sample_v2_thread() -> projections::V2Thread {
    projections::V2Thread {
        thread_id: "thread-1".to_owned(),
        project_id: "project-1".to_owned(),
        title: "Implement rom-storage".to_owned(),
        default_provider: "mistral".to_owned(),
        runtime_mode: "full-access".to_owned(),
        interaction_mode: "default".to_owned(),
        active_provider_thread_id: Some("provider-thread-1".to_owned()),
        created_at: TS.to_owned(),
        updated_at: TS_LATER.to_owned(),
        archived_at: None,
        deleted_at: None,
        payload_json: r#"{"lineage":{"relationshipToParent":"root"}}"#.to_owned(),
        provider_instance_id: Some("instance-1".to_owned()),
        fork_run_ids_json: Some("[]".to_owned()),
    }
}

fn sample_turn() -> projections::Turn {
    projections::Turn {
        run_id: "turn-1".to_owned(),
        thread_id: "thread-1".to_owned(),
        ordinal: 1,
        provider: "mistral".to_owned(),
        provider_thread_id: Some("provider-thread-1".to_owned()),
        status: "running".to_owned(),
        requested_at: TS.to_owned(),
        completed_at: None,
        payload_json: r#"{"userMessageId":"message-1"}"#.to_owned(),
        provider_instance_id: Some("instance-1".to_owned()),
    }
}

fn sample_turn_items() -> Vec<projections::TurnItem> {
    vec![
        projections::TurnItem {
            turn_item_id: "item-1".to_owned(),
            thread_id: "thread-1".to_owned(),
            run_id: Some("turn-1".to_owned()),
            node_id: Some("node-1".to_owned()),
            provider_thread_id: Some("provider-thread-1".to_owned()),
            provider_turn_id: None,
            parent_item_id: None,
            ordinal: 1,
            item_type: "user_message".to_owned(),
            status: "completed".to_owned(),
            updated_at: TS.to_owned(),
            payload_json: r#"{"text":"Implement the storage crate"}"#.to_owned(),
            inline_work_output: false,
        },
        projections::TurnItem {
            turn_item_id: "item-2".to_owned(),
            thread_id: "thread-1".to_owned(),
            run_id: Some("turn-1".to_owned()),
            node_id: Some("node-1".to_owned()),
            provider_thread_id: None,
            provider_turn_id: None,
            parent_item_id: Some("item-1".to_owned()),
            ordinal: 2,
            item_type: "link_request".to_owned(),
            status: "waiting".to_owned(),
            updated_at: TS_LATER.to_owned(),
            payload_json: r#"{"target":"https://peer.example"}"#.to_owned(),
            inline_work_output: true,
        },
    ]
}

fn sample_checkpoint() -> projections::Checkpoint {
    projections::Checkpoint {
        checkpoint_id: "checkpoint-1".to_owned(),
        thread_id: "thread-1".to_owned(),
        scope_id: "scope-1".to_owned(),
        run_id: Some("turn-1".to_owned()),
        node_id: "node-1".to_owned(),
        parent_checkpoint_id: None,
        ordinal_within_scope: 1,
        app_run_ordinal: Some(1),
        status: "captured".to_owned(),
        captured_at: TS_LATER.to_owned(),
        payload_json: r#"{"commit":"deadbeef"}"#.to_owned(),
    }
}

fn sample_message() -> projections::ThreadMessage {
    projections::ThreadMessage {
        message_id: "message-1".to_owned(),
        thread_id: "thread-1".to_owned(),
        turn_id: Some("turn-1".to_owned()),
        role: "user".to_owned(),
        text: "Implement the storage crate".to_owned(),
        is_streaming: false,
        created_at: TS.to_owned(),
        updated_at: TS.to_owned(),
        attachments_json: Some("[]".to_owned()),
        context_json: None,
    }
}

fn sample_metadata() -> projections::ProjectionMetadata {
    projections::ProjectionMetadata {
        projection_name: "rom-storage-test".to_owned(),
        schema_version: 3,
        last_sequence: 7,
        updated_at: TS.to_owned(),
    }
}

fn sample_event() -> events::NewEvent<'static> {
    events::NewEvent {
        command_id: Some("command-1"),
        run_id: Some("turn-1"),
        node_id: Some("node-1"),
        provider: Some("mistral"),
        raw_event_id: Some("raw-1"),
        driver: Some("acp"),
        provider_instance_id: Some("instance-1"),
        ..events::NewEvent::new(
            "event-1",
            "thread-1",
            "turn.started",
            TS,
            r#"{"runId":"turn-1"}"#,
        )
    }
}

fn sample_receipt() -> receipts::CommandReceipt {
    receipts::CommandReceipt {
        command_id: "command-1".to_owned(),
        thread_id: "thread-1".to_owned(),
        command_type: "thread.send_message".to_owned(),
        accepted_at: TS.to_owned(),
        result_sequence: 1,
        status: "accepted".to_owned(),
        error: None,
    }
}

fn sample_legacy_receipt() -> receipts::LegacyCommandReceipt {
    receipts::LegacyCommandReceipt {
        command_id: "legacy-command-1".to_owned(),
        aggregate_kind: "thread".to_owned(),
        aggregate_id: "thread-1".to_owned(),
        accepted_at: TS.to_owned(),
        result_sequence: 1,
        status: "accepted".to_owned(),
        error: None,
        command_type: "legacy".to_owned(),
    }
}

fn sample_session() -> auth::AuthSession {
    auth::AuthSession {
        session_id: "session-1".to_owned(),
        subject: "user-local".to_owned(),
        scopes: "read write".to_owned(),
        method: "pairing".to_owned(),
        client_label: Some("Manue's laptop".to_owned()),
        client_ip_address: Some("192.0.2.10".to_owned()),
        client_user_agent: Some("Romulus/0.2.0".to_owned()),
        client_device_type: "desktop".to_owned(),
        client_os: Some("Windows".to_owned()),
        client_browser: None,
        issued_at: TS.to_owned(),
        expires_at: TS_LATER_STILL.to_owned(),
        last_connected_at: Some(TS_LATER.to_owned()),
        revoked_at: None,
        client_surface: Some("desktop".to_owned()),
        client_app_version: Some("0.2.0-nightly.0".to_owned()),
        proof_key_thumbprint: Some("thumbprint-1".to_owned()),
    }
}

fn sample_pairing_link() -> auth::PairingLink {
    auth::PairingLink {
        id: "pairing-1".to_owned(),
        credential: "credential-1".to_owned(),
        method: "qr".to_owned(),
        scopes: "read write".to_owned(),
        subject: "user-local".to_owned(),
        label: Some("Pixel".to_owned()),
        created_at: TS.to_owned(),
        expires_at: TS_LATER_STILL.to_owned(),
        consumed_at: None,
        revoked_at: None,
        proof_key_thumbprint: Some("thumbprint-2".to_owned()),
        requires_connect_approval: true,
        requested_client_json: Some(r#"{"os":"Android"}"#.to_owned()),
        connect_denied: false,
    }
}

fn sample_connect_device() -> auth::ConnectDevice {
    auth::ConnectDevice {
        proof_key_thumbprint: "thumbprint-2".to_owned(),
        client_json: Some(r#"{"os":"Android","surface":"mobile"}"#.to_owned()),
        approved_at: TS_LATER.to_owned(),
    }
}

fn sample_peer_link() -> peer_links::PeerLink {
    peer_links::PeerLink {
        environment_id: "environment-1".to_owned(),
        secret_name: "peer-environment-1".to_owned(),
        label: "Build box".to_owned(),
        urls_json: r#"["http://192.0.2.20:3773"]"#.to_owned(),
        access: "write".to_owned(),
        linked_at: TS.to_owned(),
        expires_at: TS_LATER_STILL.to_owned(),
        last_reached_at: Some(TS_LATER.to_owned()),
        last_error: None,
        fenced: false,
    }
}

fn sample_task() -> scheduled_tasks::ScheduledTask {
    scheduled_tasks::ScheduledTask {
        task_id: "task-1".to_owned(),
        title: "Nightly audit".to_owned(),
        prompt: "Run the privacy audit".to_owned(),
        enabled: true,
        schedule_json: r#"{"kind":"cron","expression":"0 3 * * *"}"#.to_owned(),
        project_id: "project-1".to_owned(),
        thread_id: None,
        workspace_strategy_json: r#"{"kind":"new_worktree"}"#.to_owned(),
        model_selection_json: r#"{"provider":"mistral","model":"vibe"}"#.to_owned(),
        runtime_mode: "full-access".to_owned(),
        interaction_mode: "default".to_owned(),
        created_by: "user-local".to_owned(),
        creation_source: "settings".to_owned(),
        created_at: TS.to_owned(),
        updated_at: TS.to_owned(),
        next_run_at: Some(TS.to_owned()),
        last_run_at: None,
        last_run_status: "never".to_owned(),
        last_run_error: None,
        run_count: 0,
        webhook_token: Some("webhook-token-1".to_owned()),
        webhook_secret: Some("webhook-secret-1".to_owned()),
        last_run_webhook_delivery_id: None,
        thread_mode: "new_thread".to_owned(),
        pending_outcome_thread_id: None,
        pending_outcome_message_id: None,
    }
}

fn sample_delivery() -> scheduled_tasks::WebhookDelivery {
    scheduled_tasks::WebhookDelivery {
        delivery_id: "delivery-1".to_owned(),
        task_id: "task-1".to_owned(),
        received_at: TS.to_owned(),
        method: "POST".to_owned(),
        query: String::new(),
        headers_json: r#"{"content-type":"application/json"}"#.to_owned(),
        body: r#"{"event":"push"}"#.to_owned(),
        body_bytes: 16,
        body_truncated: false,
        outcome: "queued".to_owned(),
        signature_verified: true,
        missing_fields_json: "[]".to_owned(),
        rendered_prompt: Some("Run the privacy audit".to_owned()),
        error: None,
    }
}

fn sample_pending() -> scheduled_tasks::PendingWebhook {
    scheduled_tasks::PendingWebhook {
        delivery_id: "pending-1".to_owned(),
        task_id: "task-1".to_owned(),
        coalesce_key: "push".to_owned(),
        due_at: 1_764_000_000_000,
        state: "pending".to_owned(),
        task_json: "{}".to_owned(),
        request_json: "{}".to_owned(),
        delivery_ids_json: r#"["delivery-1"]"#.to_owned(),
    }
}

fn sample_effect() -> projections::Effect {
    projections::Effect {
        effect_id: "effect-1".to_owned(),
        command_id: "command-1".to_owned(),
        thread_id: "thread-1".to_owned(),
        effect_type: "worktree.create".to_owned(),
        payload_json: r#"{"branch":"t3/rom-storage"}"#.to_owned(),
        status: "pending".to_owned(),
        attempt_count: 0,
        available_at: TS.to_owned(),
        lease_owner: None,
        lease_expires_at: None,
        created_at: TS.to_owned(),
        updated_at: TS.to_owned(),
        completed_at: None,
        last_error: None,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct TestSettings {
    theme: String,
    reduce_motion: bool,
    recent_workspaces: Vec<String>,
}

// ---------------------------------------------------------------- schema compatibility

#[test]
fn migration_head_matches_the_manifest_and_lib_constant() {
    assert_eq!(MIGRATION_HEAD, 127);
    assert_eq!(MIGRATION_HEAD_ID, 127);
    assert_eq!(migrations::MIGRATION_MANIFEST.len(), 127);
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(fixtures().join("migrations-manifest.json"))
            .expect("read migrations-manifest.json"),
    )
    .expect("parse migrations-manifest.json");
    assert_eq!(manifest["count"].as_u64(), Some(127));
    assert_eq!(manifest["head"].as_u64(), Some(127));
    let recorded: Vec<(i64, String)> = migrations::MIGRATION_MANIFEST
        .iter()
        .map(|(id, name)| (*id, (*name).to_owned()))
        .collect();
    let declared: Vec<(i64, String)> = manifest["migrations"]
        .as_array()
        .expect("migrations array")
        .iter()
        .map(|entry| {
            (
                entry["id"].as_i64().expect("migration id"),
                entry["name"].as_str().expect("migration name").to_owned(),
            )
        })
        .collect();
    assert_eq!(recorded, declared);
}

#[test]
fn baseline_opens_and_verifies_every_expected_object() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (_, engine) = open_copy(temp.path());

    let report = engine
        .read(migrations::verify_schema_compatibility)
        .expect("the baseline fixture must verify");
    assert_eq!(report.migration_head, 127);
    assert_eq!(report.recorded_migrations, 127);
    assert_eq!(report.expected_objects, 226);
    assert_eq!(report.triggers, 11);
    assert!(report.future_migrations.is_empty());
    assert!(report.divergent_migrations.is_empty());

    match engine.initialization() {
        InitOutcome::Verified(opened) => assert_eq!(opened, &report),
        other @ InitOutcome::Bootstrapped { .. } => {
            panic!("the baseline fixture exists, so it must verify, not bootstrap: {other:?}")
        }
    }

    let expected = migrations::expected_schema_objects();
    assert_eq!(expected.total(), 226);
    assert_eq!(expected.tables().len(), 69);
    assert_eq!(expected.indexes().len(), 146);
    assert_eq!(expected.triggers().len(), 11);

    let snapshot = snapshot_of(&engine);
    for name in expected.tables() {
        assert!(snapshot.tables.contains(name), "missing table {name}");
    }
    for name in expected.indexes() {
        assert!(snapshot.indexes.contains(name), "missing index {name}");
    }
    for name in expected.triggers() {
        assert!(snapshot.triggers.contains(name), "missing trigger {name}");
    }
}

#[test]
fn baseline_keeps_the_milestone_one_rows() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (_, engine) = open_copy(temp.path());

    let metadata = engine
        .read(|connection| projections::read_projection_metadata(connection, "thread-projections"))
        .expect("read the Milestone 1 projection watermark")
        .expect("the baseline records a thread-projections watermark");
    assert_eq!(metadata.schema_version, 1);
    assert_eq!(metadata.last_sequence, 0);
    assert_eq!(metadata.updated_at, "2026-12-04T14:44:59.052Z");

    assert_eq!(
        scalar_i64(&engine, "SELECT COUNT(*) FROM effect_sql_migrations"),
        127,
        "the baseline ledger must keep all 127 rows"
    );
    assert_eq!(
        scalar_i64(
            &engine,
            "SELECT MAX(migration_id) FROM effect_sql_migrations"
        ),
        127
    );
}

#[test]
fn fresh_database_bootstraps_the_same_schema_as_the_baseline() {
    let temp = tempfile::tempdir().expect("temp dir");
    let fresh_path = temp
        .path()
        .join("nested")
        .join("fresh")
        .join("statev2.sqlite");
    let fresh = StorageEngine::open(&fresh_path).expect("bootstrap a fresh database");

    match fresh.initialization() {
        InitOutcome::Bootstrapped { migration_head } => assert_eq!(*migration_head, 127),
        other => panic!("an empty database must bootstrap, got {other:?}"),
    }
    let fresh_snapshot = snapshot_of(&fresh);

    let (_, baseline) = open_copy(temp.path());
    let baseline_snapshot = snapshot_of(&baseline);

    assert_eq!(fresh_snapshot.migrations, baseline_snapshot.migrations);
    assert_eq!(fresh_snapshot.tables, baseline_snapshot.tables);
    assert_eq!(fresh_snapshot.indexes, baseline_snapshot.indexes);
    assert_eq!(fresh_snapshot.triggers, baseline_snapshot.triggers);
    assert_eq!(fresh_snapshot.migrations.len(), 127);
    assert_eq!(
        fresh_snapshot.migrations.first().map(|(id, _)| *id),
        Some(1)
    );
    assert_eq!(
        fresh_snapshot.migrations.last().map(|(id, _)| *id),
        Some(127)
    );
    assert_eq!(
        fresh_snapshot
            .migrations
            .last()
            .map(|(_, name)| name.as_str()),
        Some("ScheduledRunPromptIndex")
    );

    let report = fresh
        .read(migrations::verify_schema_compatibility)
        .expect("a bootstrapped database must verify");
    assert_eq!(report.expected_objects, 226);
    assert_eq!(report.migration_head, 127);
}

#[test]
fn pragmas_match_milestone_one() {
    let temp = tempfile::tempdir().expect("temp dir");
    let path = temp.path().join("pragmas").join("statev2.sqlite");
    let engine = StorageEngine::open(&path).expect("bootstrap a fresh database");

    let (
        journal_mode,
        auto_vacuum,
        synchronous,
        temp_store,
        journal_size_limit,
        fullfsync,
        busy,
        foreign_keys,
    ) = engine
        .write(|connection| {
            let read = |pragma: &str| -> rom_storage::StorageResult<i64> {
                connection
                    .query_row(&format!("PRAGMA {pragma}"), [], |row| row.get(0))
                    .map_err(|error| StorageError::sql("read a pragma", error))
            };
            let journal_mode: String = connection
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .map_err(|error| StorageError::sql("read journal_mode", error))?;
            Ok((
                journal_mode,
                read("auto_vacuum")?,
                read("synchronous")?,
                read("temp_store")?,
                read("journal_size_limit")?,
                read("checkpoint_fullfsync")?,
                read("busy_timeout")?,
                read("foreign_keys")?,
            ))
        })
        .expect("read the writer pragmas");

    assert_eq!(journal_mode, "wal");
    assert_eq!(auto_vacuum, 2, "auto_vacuum must be INCREMENTAL");
    assert_eq!(synchronous, 1, "synchronous must be NORMAL");
    assert_eq!(temp_store, 2, "temp_store must be MEMORY");
    assert_eq!(journal_size_limit, 134_217_728);
    assert_eq!(fullfsync, 1, "checkpoint_fullfsync must be ON");
    assert_eq!(busy, 5000, "busy_timeout must be 5000 ms");
    assert_eq!(foreign_keys, 1, "foreign_keys must be ON");

    // Reads go through separate read-only connections, which must also enforce foreign keys.
    let reader_foreign_keys: i64 = engine
        .read(|connection| {
            connection
                .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
                .map_err(|error| StorageError::sql("read reader foreign_keys", error))
        })
        .expect("read the reader pragmas");
    assert_eq!(reader_foreign_keys, 1);

    // A committed write must leave a WAL sidecar behind, proving WAL is really in use.
    engine
        .with_write_tx(|connection| {
            events::append(
                connection,
                &events::NewEvent::new("event-1", "thread-1", "x", TS, "{}"),
            )?;
            Ok(())
        })
        .expect("append an event");
    assert!(
        path.with_extension("sqlite-wal").exists(),
        "WAL sidecar missing"
    );
}

#[test]
fn checkpoint_truncate_empties_the_wal() {
    let temp = tempfile::tempdir().expect("temp dir");
    let path = temp.path().join("checkpoint").join("statev2.sqlite");
    let engine = StorageEngine::open(&path).expect("bootstrap a fresh database");
    engine
        .with_write_tx(|connection| {
            events::append(
                connection,
                &events::NewEvent::new("event-1", "thread-1", "x", TS, "{}"),
            )?;
            Ok(())
        })
        .expect("append an event");

    let result = engine.checkpoint_truncate().expect("truncate the WAL");
    assert!(!result.busy);
    assert!(result.wal_pages >= 0);
    engine.reclaim_space().expect("reclaim space");
}

// ---------------------------------------------------------------- damaged and foreign files

#[test]
fn non_sqlite_file_is_a_damaged_database() {
    let temp = tempfile::tempdir().expect("temp dir");
    let path = temp.path().join("garbage.sqlite");
    std::fs::write(
        &path,
        b"this is definitely not a SQLite database, not even close\n".repeat(64),
    )
    .expect("write a non-SQLite file");

    let error = StorageEngine::open(&path).expect_err("garbage must not open");
    match error {
        StorageError::DamagedDatabase { at, source } => {
            assert_eq!(at.as_deref(), Some(path.to_string_lossy().as_ref()));
            assert!(
                matches!(
                    source.sqlite_error_code(),
                    Some(rusqlite::ffi::ErrorCode::NotADatabase)
                        | Some(rusqlite::ffi::ErrorCode::DatabaseCorrupt)
                ),
                "unexpected sqlite error: {source:?}"
            );
        }
        other => panic!("expected DamagedDatabase, got {other:?}"),
    }
}

#[test]
fn truncated_sqlite_file_is_a_damaged_database() {
    let temp = tempfile::tempdir().expect("temp dir");
    let path = baseline_copy(temp.path());

    // Keep the 100-byte SQLite header but corrupt every page behind it.
    let mut bytes = std::fs::read(&path).expect("read the baseline copy");
    for byte in bytes.iter_mut().skip(100) {
        *byte = 0;
    }
    std::fs::write(&path, &bytes).expect("write the corrupted copy");

    let error = StorageEngine::open(&path).expect_err("a zeroed database must not open");
    assert!(
        matches!(
            error,
            StorageError::DamagedDatabase { .. } | StorageError::Sql { .. }
        ),
        "unexpected error: {error:?}"
    );
}

#[test]
fn database_without_a_migration_ledger_is_foreign() {
    let temp = tempfile::tempdir().expect("temp dir");
    let path = temp.path().join("foreign.sqlite");
    exec_batch(
        &path,
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL);",
    );

    match StorageEngine::open(&path).expect_err("a foreign database must not be adopted") {
        StorageError::ForeignDatabase { table_count } => assert_eq!(table_count, 1),
        other => panic!("expected ForeignDatabase, got {other:?}"),
    }
}

#[test]
fn dropped_schema_object_is_an_incompatible_schema() {
    let temp = tempfile::tempdir().expect("temp dir");
    let path = baseline_copy(temp.path());
    exec_batch(&path, "DROP INDEX idx_auth_sessions_active;");

    match StorageEngine::open(&path).expect_err("a missing index must fail verification") {
        StorageError::IncompatibleSchema { count, objects } => {
            assert_eq!(count, 1);
            assert!(
                objects.contains("idx_auth_sessions_active"),
                "objects: {objects}"
            );
        }
        other => panic!("expected IncompatibleSchema, got {other:?}"),
    }
}

// ---------------------------------------------------------------- migration history

#[test]
fn conflicting_migration_55_is_rejected_and_leaves_the_database_intact() {
    let temp = tempfile::tempdir().expect("temp dir");
    let path = baseline_copy(temp.path());
    // A V2 migration recorded under another name would be skipped by the migrator.
    exec_batch(
        &path,
        "UPDATE effect_sql_migrations SET name = 'SomethingElseEntirely' WHERE migration_id = 55;",
    );

    let before = snapshot_at(&path);
    let counts_before = table_counts(&path);

    match StorageEngine::open(&path).expect_err("the renamed migration must be rejected") {
        StorageError::MigrationConflict { detail } => {
            assert!(detail.contains("55_OrchestrationV2"), "detail: {detail}");
            assert!(detail.contains("SomethingElseEntirely"), "detail: {detail}");
        }
        other => panic!("expected MigrationConflict, got {other:?}"),
    }

    // Opening may flip the journal-mode bit in the header, but the schema, the ledger, and every
    // row must survive untouched so the user can still start the build that wrote the database.
    assert_eq!(snapshot_at(&path), before);
    assert_eq!(table_counts(&path), counts_before);
    assert_eq!(
        snapshot_at(&path)
            .migrations
            .iter()
            .find(|(id, _)| *id == 55)
            .map(|(_, name)| name.as_str()),
        Some("SomethingElseEntirely"),
        "the conflicted ledger row must not be rewritten"
    );
}

#[test]
fn missing_v2_migration_is_a_conflict() {
    let temp = tempfile::tempdir().expect("temp dir");
    let path = baseline_copy(temp.path());
    exec_batch(
        &path,
        "DELETE FROM effect_sql_migrations WHERE migration_id = 90;",
    );

    match StorageEngine::open(&path).expect_err("a deleted V2 migration must be rejected") {
        StorageError::MigrationConflict { detail } => {
            assert!(detail.contains("90_AuthConnectDevices"), "detail: {detail}");
            assert!(detail.contains("recorded: nothing"), "detail: {detail}");
        }
        other => panic!("expected MigrationConflict, got {other:?}"),
    }
}

#[test]
fn outdated_migration_head_is_rejected() {
    let temp = tempfile::tempdir().expect("temp dir");
    let path = baseline_copy(temp.path());
    exec_batch(
        &path,
        "DELETE FROM effect_sql_migrations WHERE migration_id > 100;",
    );

    match StorageEngine::open(&path).expect_err("an older database must be rejected") {
        StorageError::MigrationOutdated {
            recorded_head,
            expected_head,
        } => {
            assert_eq!(recorded_head, 100);
            assert_eq!(expected_head, 127);
        }
        other => panic!("expected MigrationOutdated, got {other:?}"),
    }
}

#[test]
fn future_migration_ids_are_tolerated() {
    let temp = tempfile::tempdir().expect("temp dir");
    let path = baseline_copy(temp.path());
    exec_batch(
        &path,
        "INSERT INTO effect_sql_migrations (migration_id, name) VALUES (200, 'FromTheFuture');",
    );

    let engine = StorageEngine::open(&path).expect("a newer database must still open");
    match engine.initialization() {
        InitOutcome::Verified(report) => {
            assert_eq!(report.migration_head, 200);
            assert_eq!(
                report.future_migrations,
                vec!["200:FromTheFuture (unknown to this build)".to_owned()]
            );
            assert!(report.divergent_migrations.is_empty());
        }
        other => panic!("expected a verified database, got {other:?}"),
    }
}

#[test]
fn divergent_legacy_migration_names_are_tolerated_and_reported() {
    let temp = tempfile::tempdir().expect("temp dir");
    let path = baseline_copy(temp.path());
    exec_batch(
        &path,
        "UPDATE effect_sql_migrations SET name = 'RenamedLegacyMigration' WHERE migration_id = 12;",
    );

    let engine = StorageEngine::open(&path).expect("a renamed legacy migration must only warn");
    match engine.initialization() {
        InitOutcome::Verified(report) => {
            assert_eq!(
                report.divergent_migrations,
                vec![
                    "12:RenamedLegacyMigration (this build: ProjectionThreadsInteractionMode)"
                        .to_owned()
                ]
            );
            assert!(report.future_migrations.is_empty());
        }
        other => panic!("expected a verified database, got {other:?}"),
    }
}

// ---------------------------------------------------------------- stores

#[test]
fn baseline_roundtrip_persists_every_store() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (db_path, engine) = open_copy(temp.path());
    let settings_path = temp.path().join("config").join("settings.json");
    let runtime_directory = temp.path().join("runtime");

    let project = sample_project();
    let thread = sample_thread();
    let v2_thread = sample_v2_thread();
    let turn = sample_turn();
    let turn_items = sample_turn_items();
    let checkpoint = sample_checkpoint();
    let message = sample_message();
    let metadata = sample_metadata();
    let event = sample_event();
    let receipt = sample_receipt();
    let legacy_receipt = sample_legacy_receipt();
    let session = sample_session();
    let pairing_link = sample_pairing_link();
    let connect_device = sample_connect_device();
    let peer_link = sample_peer_link();
    let task = sample_task();
    let delivery = sample_delivery();
    let pending = sample_pending();
    let effect = sample_effect();
    let preferences = TestSettings {
        theme: "dark".to_owned(),
        reduce_motion: true,
        recent_workspaces: vec!["/work/romulus".to_owned()],
    };

    // One transaction holds the event, its projection rows, its receipt, and its outbox effect.
    let sequence = engine
        .with_write_tx(|connection| {
            projections::upsert_project(connection, &project)?;
            projections::upsert_thread(connection, &thread)?;
            projections::upsert_v2_thread(connection, &v2_thread)?;
            projections::upsert_turn(connection, &turn)?;
            for item in &turn_items {
                projections::upsert_turn_item(connection, item)?;
            }
            projections::upsert_checkpoint(connection, &checkpoint)?;
            projections::upsert_message(connection, &message)?;
            projections::write_projection_metadata(connection, &metadata)?;

            let sequence = events::append(connection, &event)?;
            receipts::record(connection, &receipt)?;
            receipts::record_legacy(connection, &legacy_receipt)?;
            projections::enqueue_effect(connection, &effect)?;

            auth::upsert_session(connection, &session)?;
            auth::insert_pairing_link(connection, &pairing_link)?;
            auth::upsert_connect_device(connection, &connect_device)?;

            peer_links::upsert_link(connection, &peer_link)?;

            scheduled_tasks::upsert_task(connection, &task)?;
            scheduled_tasks::record_delivery(connection, &delivery)?;
            scheduled_tasks::upsert_pending(connection, &pending)?;
            scheduled_tasks::record_relay_delivery(connection, "relay-1", "task-1", TS)?;
            scheduled_tasks::record_replay_key(
                connection,
                "task-1",
                "replay-1",
                "delivery-1",
                9_999,
            )?;
            Ok(sequence)
        })
        .expect("commit the fixture transaction");
    assert_eq!(sequence, 1);

    settings::write_json_atomic(&settings_path, &preferences).expect("write settings");
    settings::write_runtime_metadata(
        &runtime_directory,
        &settings::RuntimeMetadata {
            schema_head: 127,
            app_version: "0.2.0-nightly.0".to_owned(),
            updated_at: TS.to_owned(),
        },
    )
    .expect("write runtime metadata");

    // The effect lifecycle runs on its own transaction, like the background worker will.
    let claimed = engine
        .write(|connection| {
            projections::claim_effects(connection, "worker-1", TS_LATER, TS_LATER_STILL, 10)
        })
        .expect("claim the due effect");
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].effect_id, "effect-1");
    assert_eq!(claimed[0].status, "running");
    assert_eq!(claimed[0].attempt_count, 1);
    assert_eq!(claimed[0].lease_owner.as_deref(), Some("worker-1"));
    engine
        .write(|connection| projections::complete_effect(connection, "effect-1", TS_LATER_STILL))
        .expect("complete the effect");

    // Replay, receipts, and the idempotency guards.
    engine
        .write(|connection| {
            assert_eq!(events::latest_sequence(connection)?, 1);
            assert_eq!(events::count(connection)?, 1);
            let replayed = events::replay(connection, &events::EventQuery::default())?;
            assert_eq!(replayed.len(), 1);
            assert_eq!(replayed[0].event_id, "event-1");
            assert_eq!(replayed[0].run_id.as_deref(), Some("turn-1"));
            assert_eq!(replayed[0].driver.as_deref(), Some("acp"));
            assert_eq!(
                replayed[0].provider_instance_id.as_deref(),
                Some("instance-1")
            );

            // A redelivered command keeps its original receipt.
            assert!(!receipts::record(connection, &receipt)?);
            assert_eq!(receipts::count(connection)?, 1);
            assert_eq!(
                receipts::find(connection, "command-1")?.as_ref(),
                Some(&receipt)
            );
            assert_eq!(
                receipts::find_legacy(connection, "legacy-command-1")?.as_ref(),
                Some(&legacy_receipt)
            );
            assert!(!receipts::record_legacy(connection, &legacy_receipt)?);
            assert!(receipts::update_status(
                connection,
                "command-1",
                "applied",
                2,
                None
            )?);
            Ok(())
        })
        .expect("read the event log and receipts");

    engine
        .write(|connection| {
            assert_eq!(
                projections::get_project(connection, "project-1")?.as_ref(),
                Some(&project)
            );
            assert_eq!(
                projections::list_projects(connection)?.as_slice(),
                std::slice::from_ref(&project)
            );
            assert_eq!(
                projections::list_active_projects(connection)?.as_slice(),
                std::slice::from_ref(&project)
            );
            assert_eq!(
                projections::get_thread(connection, "thread-1")?.as_ref(),
                Some(&thread)
            );
            assert_eq!(
                projections::list_threads(connection, "project-1")?.as_slice(),
                std::slice::from_ref(&thread)
            );
            assert_eq!(
                projections::get_v2_thread(connection, "thread-1")?.as_ref(),
                Some(&v2_thread)
            );
            assert_eq!(
                projections::list_v2_threads(connection, "project-1")?.as_slice(),
                std::slice::from_ref(&v2_thread)
            );
            assert_eq!(
                projections::get_turn(connection, "turn-1")?.as_ref(),
                Some(&turn)
            );
            assert_eq!(
                projections::list_turns(connection, "thread-1")?.as_slice(),
                std::slice::from_ref(&turn)
            );
            assert_eq!(
                projections::list_turn_items(connection, "thread-1")?,
                turn_items
            );
            assert_eq!(projections::turn_item_count(connection, "thread-1")?, 2);
            assert_eq!(
                projections::get_turn_item(connection, "item-2")?.map(|item| item.item_type),
                Some("link_request".to_owned())
            );
            assert_eq!(
                projections::get_checkpoint(connection, "checkpoint-1")?.as_ref(),
                Some(&checkpoint)
            );
            assert_eq!(
                projections::list_checkpoints(connection, "thread-1")?.as_slice(),
                std::slice::from_ref(&checkpoint)
            );
            assert_eq!(
                projections::get_message(connection, "message-1")?.as_ref(),
                Some(&message)
            );
            assert_eq!(
                projections::list_messages(connection, "thread-1")?.as_slice(),
                std::slice::from_ref(&message)
            );
            assert_eq!(
                projections::read_projection_metadata(connection, "rom-storage-test")?.as_ref(),
                Some(&metadata)
            );
            assert_eq!(
                projections::read_projection_metadata(connection, "thread-projections")?
                    .map(|row| row.last_sequence),
                Some(0),
                "the Milestone 1 watermark must survive"
            );

            let finished =
                projections::find_effect(connection, "effect-1")?.expect("the completed effect");
            assert_eq!(finished.status, "succeeded");
            assert_eq!(finished.attempt_count, 1);
            assert_eq!(finished.completed_at.as_deref(), Some(TS_LATER_STILL));
            assert_eq!(projections::count_pending_effects(connection)?, 0);

            assert_eq!(
                auth::find_session(connection, "session-1")?.as_ref(),
                Some(&session)
            );
            assert_eq!(auth::list_active_sessions(connection, TS)?.len(), 1);
            assert!(auth::touch_session(
                connection,
                "session-1",
                TS_LATER_STILL
            )?);
            assert_eq!(
                auth::find_session(connection, "session-1")?.map(|row| row.last_connected_at),
                Some(Some(TS_LATER_STILL.to_owned())),
                "touching a session must record the connection time"
            );
            assert_eq!(
                auth::find_pairing_link_by_credential(connection, "credential-1")?
                    .map(|link| link.id),
                Some("pairing-1".to_owned())
            );
            assert_eq!(
                auth::find_connect_device(connection, "thumbprint-2")?.as_ref(),
                Some(&connect_device)
            );

            assert_eq!(
                peer_links::find_link(connection, "environment-1")?.as_ref(),
                Some(&peer_link)
            );
            assert_eq!(peer_links::list_links(connection)?.len(), 1);
            assert_eq!(peer_links::list_active_links(connection, TS)?.len(), 1);
            assert_eq!(
                peer_links::list_waiting_link_requests(connection)?
                    .iter()
                    .map(|request| request.turn_item_id.clone())
                    .collect::<Vec<_>>(),
                vec!["item-2".to_owned()]
            );
            assert_eq!(
                peer_links::list_waiting_link_requests_for_thread(connection, "thread-1")?.len(),
                1
            );

            assert_eq!(
                scheduled_tasks::find_task(connection, "task-1")?.as_ref(),
                Some(&task)
            );
            assert_eq!(
                scheduled_tasks::list_tasks(connection, "project-1")?.len(),
                1
            );
            assert_eq!(
                scheduled_tasks::list_due_tasks(connection, TS_LATER, 10)?.len(),
                1
            );
            assert_eq!(
                scheduled_tasks::find_delivery(connection, "delivery-1")?.as_ref(),
                Some(&delivery)
            );
            assert_eq!(
                scheduled_tasks::find_pending(connection, "pending-1")?.as_ref(),
                Some(&pending)
            );
            assert_eq!(
                scheduled_tasks::list_due_pending(connection, i64::MAX, 10)?.len(),
                1
            );
            // Replay and relay keys are unique per (task, key) and per delivery.
            assert!(!scheduled_tasks::record_replay_key(
                connection,
                "task-1",
                "replay-1",
                "delivery-2",
                9_999
            )?);
            assert!(!scheduled_tasks::record_relay_delivery(
                connection, "relay-1", "task-1", TS_LATER
            )?);
            assert_eq!(scheduled_tasks::prune_replay_keys(connection, 10_000)?, 1);
            Ok(())
        })
        .expect("read every store");

    // Run bookkeeping mutates the task row rather than inserting a run row.
    engine
        .write(|connection| {
            assert!(scheduled_tasks::record_run(
                connection,
                "task-1",
                &scheduled_tasks::RunOutcome {
                    ran_at: TS_LATER.to_owned(),
                    status: "succeeded".to_owned(),
                    error: None,
                    next_run_at: Some(TS_LATER_STILL.to_owned()),
                }
            )?);
            let ran = scheduled_tasks::find_task(connection, "task-1")?
                .expect("the task after its first run");
            assert_eq!(ran.run_count, 1);
            assert_eq!(ran.last_run_status, "succeeded");
            assert_eq!(ran.last_run_at.as_deref(), Some(TS_LATER));
            assert_eq!(ran.next_run_at.as_deref(), Some(TS_LATER_STILL));
            Ok(())
        })
        .expect("record a task run");

    // `touch_session` above moved the connection time, so that is what must survive the reopen.
    let mut session_touched = session.clone();
    session_touched.last_connected_at = Some(TS_LATER_STILL.to_owned());

    assert_eq!(
        settings::read_json::<TestSettings>(&settings_path).expect("read settings"),
        Some(preferences.clone())
    );
    assert_eq!(
        settings::read_runtime_metadata(&runtime_directory).expect("read runtime metadata"),
        Some(settings::RuntimeMetadata {
            schema_head: 127,
            app_version: "0.2.0-nightly.0".to_owned(),
            updated_at: TS.to_owned(),
        })
    );

    drop(engine);

    // Everything must survive a reopen: no in-memory state, no unsaved page cache.
    let reopened = StorageEngine::open(&db_path).expect("reopen the database");
    assert!(
        matches!(reopened.initialization(), InitOutcome::Verified(_)),
        "a written database must verify on reopen"
    );

    reopened
        .write(|connection| {
            assert_eq!(events::latest_sequence(connection)?, 1);
            assert_eq!(events::count(connection)?, 1);
            assert_eq!(
                events::replay(connection, &events::EventQuery::default())?[0].event_type,
                "turn.started"
            );
            assert_eq!(
                receipts::find(connection, "command-1")?.map(|row| row.status),
                Some("applied".to_owned())
            );
            assert_eq!(
                projections::get_project(connection, "project-1")?.as_ref(),
                Some(&project)
            );
            assert_eq!(
                projections::get_thread(connection, "thread-1")?.as_ref(),
                Some(&thread)
            );
            assert_eq!(
                projections::list_turn_items(connection, "thread-1")?,
                turn_items
            );
            assert_eq!(projections::turn_item_count(connection, "thread-1")?, 2);
            assert_eq!(
                projections::list_checkpoints(connection, "thread-1")?.as_slice(),
                std::slice::from_ref(&checkpoint)
            );
            assert_eq!(
                projections::list_messages(connection, "thread-1")?.as_slice(),
                std::slice::from_ref(&message)
            );
            assert_eq!(
                projections::find_effect(connection, "effect-1")?.map(|row| row.status),
                Some("succeeded".to_owned())
            );
            assert_eq!(
                auth::find_session(connection, "session-1")?.as_ref(),
                Some(&session_touched)
            );
            assert_eq!(
                auth::find_pairing_link(connection, "pairing-1")?.as_ref(),
                Some(&pairing_link)
            );
            assert_eq!(peer_links::list_links(connection)?.len(), 1);
            assert_eq!(
                scheduled_tasks::find_task(connection, "task-1")?.map(|row| row.run_count),
                Some(1)
            );
            assert_eq!(
                scheduled_tasks::find_delivery(connection, "delivery-1")?.is_some(),
                true
            );
            assert_eq!(
                projections::read_projection_metadata(connection, "thread-projections")?
                    .map(|row| row.last_sequence),
                Some(0)
            );
            Ok(())
        })
        .expect("read every store after a reopen");

    assert_eq!(
        settings::read_json::<TestSettings>(&settings_path).expect("read settings after reopen"),
        Some(preferences)
    );
}

#[test]
fn write_transaction_rolls_back_on_error() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (_, engine) = open_copy(temp.path());
    let event = sample_event();

    let failure = engine.with_write_tx(|connection| {
        projections::upsert_project(connection, &sample_project())?;
        events::append(connection, &event)?;
        // The same event id twice violates the UNIQUE constraint and must undo the whole batch.
        events::append(connection, &event)?;
        Ok(())
    });
    assert!(
        failure.is_err(),
        "a duplicate event id must fail the transaction"
    );

    engine
        .write(|connection| {
            assert_eq!(events::count(connection)?, 0);
            assert_eq!(projections::get_project(connection, "project-1")?, None);
            Ok(())
        })
        .expect("verify the rollback");
}

#[test]
fn event_window_is_bounded_and_pageable() {
    let engine = StorageEngine::open_in_memory().expect("open an in-memory database");
    assert!(engine.is_in_memory());
    assert_eq!(engine.path(), None);

    engine
        .with_write_tx(|connection| {
            for index in 1..=5 {
                let event_id = format!("event-{index}");
                events::append(
                    connection,
                    &events::NewEvent::new(&event_id, "thread-1", "turn.started", TS, "{}"),
                )?;
            }
            let other =
                events::NewEvent::new("event-other", "thread-2", "turn.completed", TS, "{}");
            events::append(connection, &other)?;
            Ok(())
        })
        .expect("append five events");

    engine
        .write(|connection| {
            assert_eq!(events::latest_sequence(connection)?, 6);

            let first_page =
                events::replay(connection, &events::EventQuery::default().with_limit(2))?;
            assert_eq!(first_page.len(), 2);
            assert_eq!(first_page[0].event_id, "event-1");
            assert_eq!(first_page[1].event_id, "event-2");

            let second_page = events::replay(
                connection,
                &events::EventQuery::after(first_page[1].sequence).with_limit(2),
            )?;
            assert_eq!(second_page.len(), 2);
            assert_eq!(second_page[0].event_id, "event-3");

            // A zero limit is clamped up to one, never to an unbounded read.
            let clamped = events::replay(connection, &events::EventQuery::default().with_limit(0))?;
            assert_eq!(clamped.len(), 1);

            // A huge limit is clamped down, but smaller than the log here, so everything replays.
            let everything = events::replay(
                connection,
                &events::EventQuery::default().with_limit(u32::MAX),
            )?;
            assert_eq!(everything.len(), 6);

            let thread_one = events::replay(
                connection,
                &events::EventQuery::default().thread("thread-1"),
            )?;
            assert_eq!(thread_one.len(), 5);
            assert!(thread_one.iter().all(|event| event.thread_id == "thread-1"));
            Ok(())
        })
        .expect("replay the log");
}

#[test]
fn effect_claims_are_exclusive() {
    let engine = StorageEngine::open_in_memory().expect("open an in-memory database");
    engine
        .with_write_tx(|connection| {
            projections::enqueue_effect(connection, &sample_effect())?;
            let mut second = sample_effect();
            second.effect_id = "effect-2".to_owned();
            second.command_id = "command-2".to_owned();
            projections::enqueue_effect(connection, &second)?;
            // A redelivered command must not enqueue the same effect twice.
            assert!(!projections::enqueue_effect(connection, &sample_effect())?);
            assert_eq!(projections::count_pending_effects(connection)?, 2);

            let first =
                projections::claim_effects(connection, "worker-1", TS_LATER, TS_LATER_STILL, 1)?;
            assert_eq!(first.len(), 1);
            assert_eq!(first[0].effect_id, "effect-1");
            assert_eq!(first[0].status, "running");
            assert_eq!(first[0].attempt_count, 1);
            assert_eq!(first[0].lease_owner.as_deref(), Some("worker-1"));

            // effect-1 is leased, so a second worker only sees effect-2.
            let second_claim =
                projections::claim_effects(connection, "worker-2", TS_LATER, TS_LATER_STILL, 10)?;
            assert_eq!(second_claim.len(), 1);
            assert_eq!(second_claim[0].effect_id, "effect-2");

            // Both leases are live, so nobody else may run them.
            assert!(
                projections::claim_effects(connection, "worker-3", TS_LATER, TS_LATER_STILL, 10)?
                    .is_empty(),
                "live leases must block a second claim"
            );

            // Once the leases expire both effects are reclaimable and retried.
            let retried = projections::claim_effects(
                connection,
                "worker-4",
                TS_LATER_STILL,
                TS_LATER_STILL,
                10,
            )?;
            assert_eq!(retried.len(), 2);
            assert_eq!(retried[0].effect_id, "effect-1");
            assert_eq!(retried[0].attempt_count, 2);
            assert_eq!(retried[0].lease_owner.as_deref(), Some("worker-4"));
            assert_eq!(retried[1].effect_id, "effect-2");

            assert!(projections::fail_effect(
                connection,
                "effect-1",
                TS_LATER,
                "boom",
                Some(TS_LATER_STILL)
            )?);
            let failed =
                projections::find_effect(connection, "effect-1")?.expect("the failed effect");
            assert_eq!(failed.status, "pending");
            assert_eq!(failed.last_error.as_deref(), Some("boom"));
            assert_eq!(failed.available_at, TS_LATER_STILL);
            assert_eq!(failed.lease_owner, None);

            // A terminal failure is recorded and no longer pending.
            assert!(projections::fail_effect(
                connection, "effect-2", TS_LATER, "fatal", None
            )?);
            let terminal =
                projections::find_effect(connection, "effect-2")?.expect("the failed effect");
            assert_eq!(terminal.status, "failed");
            assert_eq!(terminal.completed_at.as_deref(), Some(TS_LATER));
            assert_eq!(projections::count_pending_effects(connection)?, 1);
            Ok(())
        })
        .expect("exercise the effect outbox");
}

#[test]
fn scheduled_task_cascades_remove_its_webhook_state() {
    let engine = StorageEngine::open_in_memory().expect("open an in-memory database");
    engine
        .with_write_tx(|connection| {
            scheduled_tasks::upsert_task(connection, &sample_task())?;
            scheduled_tasks::upsert_pending(connection, &sample_pending())?;
            scheduled_tasks::record_replay_key(connection, "task-1", "replay-1", "delivery-1", 1)?;
            assert_eq!(
                scheduled_tasks::list_due_pending(connection, 1_764_000_000_000, 10)?.len(),
                1
            );
            Ok(())
        })
        .expect("seed the task");

    engine
        .with_write_tx(|connection| {
            assert!(scheduled_tasks::set_enabled(
                connection, "task-1", false, TS_LATER
            )?);
            assert!(scheduled_tasks::list_due_tasks(connection, TS_LATER_STILL, 10)?.is_empty());
            assert!(scheduled_tasks::delete_task(connection, "task-1")?);
            assert!(scheduled_tasks::find_task(connection, "task-1")?.is_none());
            assert!(
                scheduled_tasks::find_pending(connection, "pending-1")?.is_none(),
                "ON DELETE CASCADE must remove the pending webhook"
            );
            assert_eq!(
                scheduled_tasks::prune_replay_keys(connection, 10)?,
                0,
                "the replay key must have been cascaded away"
            );
            Ok(())
        })
        .expect("delete the task");
}

#[test]
fn peer_link_lifecycle_round_trips() {
    let engine = StorageEngine::open_in_memory().expect("open an in-memory database");
    engine
        .with_write_tx(|connection| {
            peer_links::upsert_link(connection, &sample_peer_link())?;
            assert!(peer_links::record_unreachable(
                connection,
                "environment-1",
                "connection refused"
            )?);
            let unreachable =
                peer_links::find_link(connection, "environment-1")?.expect("the link");
            assert_eq!(
                unreachable.last_error.as_deref(),
                Some("connection refused")
            );

            assert!(peer_links::record_reachable(
                connection,
                "environment-1",
                TS_LATER
            )?);
            let reachable = peer_links::find_link(connection, "environment-1")?.expect("the link");
            assert_eq!(reachable.last_error, None);
            assert_eq!(reachable.last_reached_at.as_deref(), Some(TS_LATER));

            assert!(peer_links::set_fenced(connection, "environment-1", true)?);
            assert_eq!(
                peer_links::find_link(connection, "environment-1")?.map(|link| link.fenced),
                Some(true)
            );
            assert!(peer_links::list_active_links(connection, TS)?.is_empty());
            // An expired link is not active either.
            assert!(peer_links::set_fenced(connection, "environment-1", false)?);
            assert!(
                peer_links::list_active_links(connection, "2030-01-01T00:00:00.000Z")?.is_empty()
            );
            assert!(peer_links::delete_link(connection, "environment-1")?);
            assert!(!peer_links::delete_link(connection, "environment-1")?);
            Ok(())
        })
        .expect("exercise the peer link store");
}

#[test]
fn auth_sessions_revoke_and_pairing_links_are_single_use() {
    let engine = StorageEngine::open_in_memory().expect("open an in-memory database");
    engine
        .with_write_tx(|connection| {
            auth::upsert_session(connection, &sample_session())?;
            auth::insert_pairing_link(connection, &sample_pairing_link())?;
            assert!(
                !auth::insert_pairing_link(connection, &sample_pairing_link())?,
                "the same credential must not pair twice"
            );

            assert!(auth::consume_pairing_link(
                connection,
                "pairing-1",
                TS_LATER
            )?);
            assert!(
                !auth::consume_pairing_link(connection, "pairing-1", TS_LATER_STILL)?,
                "a consumed link cannot be reused"
            );
            assert!(!auth::revoke_pairing_link(
                connection,
                "pairing-1",
                TS_LATER
            )?);

            assert!(auth::revoke_session(connection, "session-1", TS_LATER)?);
            assert!(!auth::revoke_session(
                connection,
                "session-1",
                TS_LATER_STILL
            )?);
            assert_eq!(
                auth::find_session(connection, "session-1")?.map(|session| session.revoked_at),
                Some(Some(TS_LATER.to_owned()))
            );
            // A revoked session is no longer active even though it has not expired.
            assert!(auth::list_active_sessions(connection, TS)?.is_empty());

            auth::upsert_connect_device(connection, &sample_connect_device())?;
            assert!(auth::delete_connect_device(connection, "thumbprint-2")?);
            assert!(!auth::delete_connect_device(connection, "thumbprint-2")?);
            Ok(())
        })
        .expect("exercise the auth store");
}

#[test]
fn project_soft_delete_hides_it_from_the_active_list() {
    let engine = StorageEngine::open_in_memory().expect("open an in-memory database");
    engine
        .with_write_tx(|connection| {
            projections::upsert_project(connection, &sample_project())?;
            assert_eq!(projections::list_active_projects(connection)?.len(), 1);
            assert!(projections::soft_delete_project(
                connection,
                "project-1",
                TS_LATER
            )?);
            assert!(!projections::soft_delete_project(
                connection,
                "project-1",
                TS_LATER_STILL
            )?);
            assert!(projections::list_active_projects(connection)?.is_empty());
            assert_eq!(projections::list_projects(connection)?.len(), 1);
            assert_eq!(
                projections::get_project(connection, "project-1")?
                    .map(|project| project.deleted_at),
                Some(Some(TS_LATER.to_owned()))
            );
            Ok(())
        })
        .expect("exercise project soft deletion");
}

#[test]
fn turn_metrics_live_in_the_payload_and_completed_turns_list_by_window() {
    let engine = StorageEngine::open_in_memory().expect("open an in-memory database");
    // Optional local metrics ride in `payload_json`, so no schema change is needed to keep them.
    let metrics_payload = r#"{"userMessageId":"message-1","turnTokenUsage":{"usageScope":"main_agent","usageStatus":"complete","inputTokens":12,"outputTokens":4,"hasSubagents":false},"timing":{"firstOutputMs":120,"outputMs":900},"model":"gpt-6-astra"}"#;
    let finished = |run_id: &str, ordinal: i64, completed_at: &str| projections::Turn {
        run_id: run_id.to_owned(),
        ordinal,
        status: "completed".to_owned(),
        completed_at: Some(completed_at.to_owned()),
        payload_json: metrics_payload.to_owned(),
        ..sample_turn()
    };
    engine
        .with_write_tx(|connection| {
            projections::upsert_project(connection, &sample_project())?;
            projections::upsert_v2_thread(connection, &sample_v2_thread())?;
            projections::upsert_turn(connection, &sample_turn())?;
            projections::upsert_turn(connection, &finished("turn-early", 2, TS))?;
            projections::upsert_turn(connection, &finished("turn-late", 3, TS_LATER_STILL))?;
            Ok(())
        })
        .expect("seed turns");

    let recent = engine
        .read(|connection| projections::list_turns_completed_since(connection, TS_LATER))
        .expect("list recent turns");
    assert_eq!(
        recent
            .iter()
            .map(|turn| turn.run_id.as_str())
            .collect::<Vec<_>>(),
        vec!["turn-late"],
        "running turns and turns before the window are excluded"
    );
    assert_eq!(recent[0].payload_json, metrics_payload);

    let all = engine
        .read(|connection| projections::list_turns_completed_since(connection, TS))
        .expect("list every finished turn");
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].run_id, "turn-early", "oldest first");
}

// ---------------------------------------------------------------- settings files

#[test]
fn settings_are_written_atomically_and_missing_files_are_none() {
    let temp = tempfile::tempdir().expect("temp dir");
    let path = temp.path().join("state").join("settings.json");

    assert_eq!(
        settings::read_json::<TestSettings>(&path).expect("read a missing file"),
        None
    );
    assert_eq!(
        settings::read_json_or_default::<TestSettings>(&path).expect("read a missing file"),
        TestSettings::default()
    );

    let preferences = TestSettings {
        theme: "light".to_owned(),
        reduce_motion: false,
        recent_workspaces: vec!["/a".to_owned(), "/b".to_owned()],
    };
    settings::write_json_atomic(&path, &preferences).expect("write settings");
    assert_eq!(
        settings::read_json::<TestSettings>(&path).expect("read settings"),
        Some(preferences.clone())
    );

    // Rewriting replaces the file wholesale and leaves no temporary files behind.
    let updated = TestSettings {
        theme: "dark".to_owned(),
        ..preferences
    };
    settings::write_json_atomic(&path, &updated).expect("rewrite settings");
    assert_eq!(
        settings::read_json::<TestSettings>(&path).expect("read settings"),
        Some(updated)
    );

    let leftovers: Vec<_> = std::fs::read_dir(path.parent().expect("settings directory"))
        .expect("list the settings directory")
        .map(|entry| {
            entry
                .expect("directory entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "temporary files left behind: {leftovers:?}"
    );

    // Malformed JSON is reported with the path instead of silently resetting the user's settings.
    let broken = path
        .parent()
        .expect("settings directory")
        .join("broken.json");
    std::fs::write(&broken, b"{ not json").expect("write a malformed settings file");
    match settings::read_json::<TestSettings>(&broken).expect_err("malformed JSON must be rejected")
    {
        StorageError::InvalidSettings { path: reported, .. } => {
            assert!(
                reported.ends_with("broken.json"),
                "reported path: {reported}"
            );
        }
        other => panic!("expected InvalidSettings, got {other:?}"),
    }

    // An empty file is treated as missing, not as malformed.
    std::fs::write(&broken, b"  \n").expect("write an empty settings file");
    assert_eq!(
        settings::read_json::<TestSettings>(&broken).expect("read an empty file"),
        None
    );
}

#[test]
fn runtime_metadata_lives_next_to_the_database() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (_, engine) = open_copy(temp.path());
    let directory = engine
        .path()
        .expect("a file-backed engine")
        .parent()
        .expect("parent")
        .to_path_buf();

    assert_eq!(
        settings::read_runtime_metadata(&directory).expect("read missing metadata"),
        None
    );
    let metadata = settings::RuntimeMetadata {
        schema_head: i64::from(MIGRATION_HEAD),
        app_version: "0.2.0-nightly.0".to_owned(),
        updated_at: TS.to_owned(),
    };
    settings::write_runtime_metadata(&directory, &metadata).expect("write metadata");
    assert!(directory.join(settings::RUNTIME_METADATA_FILE).exists());
    assert_eq!(
        settings::read_runtime_metadata(&directory).expect("read metadata"),
        Some(metadata)
    );
}

#[test]
fn in_memory_engine_exposes_the_full_schema() {
    let engine = StorageEngine::open_in_memory().expect("open an in-memory database");
    match engine.initialization() {
        InitOutcome::Bootstrapped { migration_head } => assert_eq!(*migration_head, 127),
        other => panic!("an in-memory database must bootstrap, got {other:?}"),
    }
    let report = engine
        .read(migrations::verify_schema_compatibility)
        .expect("an in-memory database must verify");
    assert_eq!(report.expected_objects, 226);
}
