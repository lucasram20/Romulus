//! Offline integration tests for `rom-runtime` Track 3B-2 modules:
//! `scheduler`, `workflows`, `device`, and `speech`.

use std::fs;
use std::sync::Arc;

use chrono::{DateTime, Datelike, Utc, Weekday};
use rom_protocol::scopes::AuthMcpClientAccess;
use rom_runtime::RuntimeError;
use rom_runtime::device::{
    DeviceBridge, DevicePlatform, DeviceState, parse_adb_devices_output, parse_simctl_devices_json,
    validate_device_id,
};
use rom_runtime::scheduler::{
    DEFAULT_WEBHOOK_REPLAY_TTL_SECONDS, ScheduledTask, ScheduledTaskService, TaskSchedule,
    WebhookDeliveryInput, WebhookIngestOutcome, compute_next_run_at, format_utc_iso,
    parse_cron_schedule, sign_webhook_body, verify_webhook_signature,
};
use rom_runtime::speech::{
    CustomWordReplacement, SpeechModelDescriptor, SpeechModelStore, SpeechPlatformCapabilities,
    SpeechPostProcessConfig, SpeechPostProcessor,
};
use rom_runtime::workflows::{
    WorkflowDefinition, WorkflowRunStatus, WorkflowService, WorkflowStep, WorkflowStepStatus,
    authorize_workflow_mutation, authorize_workflow_mutation_for_access, validate_workflow_dag,
    webhook_path,
};
use rom_storage::StorageEngine;
use serde_json::json;

fn utc(rfc3339: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(rfc3339)
        .expect("valid RFC 3339 test timestamp")
        .with_timezone(&Utc)
}

fn sample_scheduled_task(task_id: &str, schedule_json: String) -> ScheduledTask {
    ScheduledTask {
        task_id: task_id.to_owned(),
        title: "Nightly check".to_owned(),
        prompt: "Run local verification".to_owned(),
        enabled: true,
        schedule_json,
        project_id: "project-1".to_owned(),
        thread_id: None,
        workspace_strategy_json: r#"{"type":"worktree"}"#.to_owned(),
        model_selection_json: r#"{"provider":"mistral","model":"vibe"}"#.to_owned(),
        runtime_mode: "full-access".to_owned(),
        interaction_mode: "default".to_owned(),
        created_by: "local-user".to_owned(),
        creation_source: "settings".to_owned(),
        created_at: String::new(),
        updated_at: String::new(),
        next_run_at: None,
        last_run_at: None,
        last_run_status: String::new(),
        last_run_error: None,
        run_count: 0,
        webhook_token: None,
        webhook_secret: None,
        last_run_webhook_delivery_id: None,
        thread_mode: String::new(),
        pending_outcome_thread_id: None,
        pending_outcome_message_id: None,
    }
}

fn step(id: &str, depends_on: &[&str]) -> WorkflowStep {
    WorkflowStep {
        id: id.to_owned(),
        name: format!("Step {id}"),
        kind: "step".to_owned(),
        depends_on: depends_on.iter().map(|dep| (*dep).to_owned()).collect(),
        prompt: None,
        config: None,
    }
}

fn diamond_workflow() -> WorkflowDefinition {
    WorkflowDefinition {
        id: "release-pipeline".to_owned(),
        name: "Release Pipeline".to_owned(),
        version: 1,
        description: Some("Build, test, lint, and package".to_owned()),
        steps: vec![
            step("build", &[]),
            step("test", &["build"]),
            step("lint", &["build"]),
            step("package", &["test", "lint"]),
        ],
        webhook_hook_name: Some("github".to_owned()),
        enabled: true,
    }
}

#[test]
fn scheduler_compute_next_run_at_cron_interval_and_once() {
    // 2026-12-05 is a Saturday.
    let base = utc("2026-12-05T10:00:00Z");

    let cron_schedule = TaskSchedule::Cron {
        expression: "*/15 * * * *".to_owned(),
        timezone: None,
    };
    assert_eq!(
        compute_next_run_at(&cron_schedule, base).expect("compute 5-field cron next run"),
        Some(utc("2026-12-05T10:15:00Z"))
    );

    // POSIX 5-field day-of-week: 0 = Sunday, 1-5 = Monday..Friday.
    let sunday_cron = TaskSchedule::Cron {
        expression: "0 9 * * 0".to_owned(),
        timezone: Some("UTC".to_owned()),
    };
    let next_sunday = compute_next_run_at(&sunday_cron, base)
        .expect("compute sunday cron")
        .expect("sunday occurrence");
    assert_eq!(next_sunday, utc("2026-12-06T09:00:00Z"));
    assert_eq!(next_sunday.weekday(), Weekday::Sun);

    let weekday_cron = TaskSchedule::Cron {
        expression: "30 8 * * 1-5".to_owned(),
        timezone: None,
    };
    let next_weekday = compute_next_run_at(&weekday_cron, base)
        .expect("compute weekday cron")
        .expect("weekday occurrence");
    assert_eq!(next_weekday, utc("2026-12-07T08:30:00Z"));
    assert_eq!(next_weekday.weekday(), Weekday::Mon);

    assert!(parse_cron_schedule("*/15 * * * *").is_ok());
    assert!(matches!(
        parse_cron_schedule("not a valid cron"),
        Err(RuntimeError::InvalidInput(_))
    ));

    let interval = TaskSchedule::Interval { every_seconds: 300 };
    assert_eq!(
        compute_next_run_at(&interval, base).expect("compute interval next run"),
        Some(utc("2026-12-05T10:05:00Z"))
    );

    let once_future = TaskSchedule::Once {
        run_at: "2026-12-05T12:30:00Z".to_owned(),
    };
    assert_eq!(
        compute_next_run_at(&once_future, base).expect("compute future once"),
        Some(utc("2026-12-05T12:30:00Z"))
    );

    let once_past = TaskSchedule::Once {
        run_at: "2026-12-05T09:00:00Z".to_owned(),
    };
    assert_eq!(
        compute_next_run_at(&once_past, base).expect("compute past once"),
        None
    );

    // Milestone 1 schedule_json compatibility (camelCase fields + webhook/fixed_time).
    let m1_interval: TaskSchedule =
        serde_json::from_str(r#"{"type":"interval","everyMs":120000}"#).expect("m1 interval");
    assert_eq!(m1_interval, TaskSchedule::Interval { every_seconds: 120 });

    let m1_once: TaskSchedule =
        serde_json::from_str(r#"{"type":"once","runAt":"2026-12-05T12:30:00Z"}"#).expect("m1 once");
    assert_eq!(m1_once, once_future);

    let m1_webhook: TaskSchedule =
        serde_json::from_str(r#"{"type":"webhook","signature":null}"#).expect("m1 webhook");
    assert_eq!(m1_webhook, TaskSchedule::Webhook);
    assert_eq!(
        compute_next_run_at(&m1_webhook, base).expect("webhook next run"),
        None
    );
}

#[test]
fn scheduler_service_crud_due_and_run_outcome() {
    let storage = Arc::new(StorageEngine::open_in_memory().expect("open in-memory storage"));
    let service = ScheduledTaskService::new(storage);
    let now = utc("2026-12-05T10:00:00Z");

    let schedule_json = serde_json::to_string(&TaskSchedule::Cron {
        expression: "*/15 * * * *".to_owned(),
        timezone: None,
    })
    .expect("serialize schedule");
    let task = sample_scheduled_task("task-cron-1", schedule_json);

    let created = service
        .create_task(task.clone(), now)
        .expect("create scheduled task");
    assert_eq!(
        created.next_run_at.as_deref(),
        Some("2026-12-05T10:15:00.000Z")
    );
    assert!(matches!(
        service.create_task(task, now),
        Err(RuntimeError::Conflict(_))
    ));

    let fetched = service
        .get_task("task-cron-1")
        .expect("get task")
        .expect("task present");
    assert_eq!(fetched.task_id, "task-cron-1");

    let listed = service.list_tasks("project-1").expect("list tasks");
    assert_eq!(listed.len(), 1);

    assert!(
        service
            .list_due_tasks(utc("2026-12-05T10:10:00Z"), 10)
            .expect("list due before fire")
            .is_empty()
    );
    let due = service
        .list_due_tasks(utc("2026-12-05T10:15:00Z"), 10)
        .expect("list due at fire");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].task_id, "task-cron-1");

    let run_time = utc("2026-12-05T10:15:00Z");
    let outcome = service
        .record_run_outcome("task-cron-1", "succeeded", None, run_time)
        .expect("record run outcome");
    assert_eq!(outcome.status, "succeeded");
    assert_eq!(
        outcome.next_run_at.as_deref(),
        Some("2026-12-05T10:30:00.000Z")
    );

    let after_run = service
        .get_task("task-cron-1")
        .expect("get task after run")
        .expect("task exists");
    assert_eq!(after_run.run_count, 1);
    assert_eq!(after_run.last_run_status, "succeeded");
    assert_eq!(
        after_run.last_run_at.as_deref(),
        Some(format_utc_iso(run_time).as_str())
    );
    assert_eq!(
        after_run.next_run_at.as_deref(),
        Some("2026-12-05T10:30:00.000Z")
    );

    let mut updated_task = after_run;
    updated_task.title = "Updated nightly check".to_owned();
    let updated = service
        .update_task(updated_task, utc("2026-12-05T10:16:00Z"))
        .expect("update task");
    assert_eq!(updated.title, "Updated nightly check");

    assert!(service.delete_task("task-cron-1").expect("delete task"));
    assert!(
        service
            .get_task("task-cron-1")
            .expect("get deleted task")
            .is_none()
    );
}

#[test]
fn scheduler_webhook_hmac_verification_and_replay_rejection() {
    let secret = "whsec_test_signing_key";
    let body = br#"{"event":"push","ref":"refs/heads/dev-nightly"}"#;
    let hex_sig = sign_webhook_body(secret, body).expect("sign webhook body");

    assert!(verify_webhook_signature(secret, body, &hex_sig));
    assert!(verify_webhook_signature(
        secret,
        body,
        &hex_sig.to_ascii_uppercase()
    ));
    assert!(verify_webhook_signature(
        secret,
        body,
        &format!("sha256={hex_sig}")
    ));
    assert!(verify_webhook_signature(
        secret,
        body,
        &format!("SHA256={hex_sig}")
    ));
    assert!(!verify_webhook_signature("wrong-secret", body, &hex_sig));
    assert!(!verify_webhook_signature(
        secret,
        b"tampered-body",
        &format!("sha256={hex_sig}")
    ));
    assert!(!verify_webhook_signature(secret, body, "sha256=not-hex!"));
    assert!(!verify_webhook_signature(secret, body, ""));

    let storage = Arc::new(StorageEngine::open_in_memory().expect("open in-memory storage"));
    let service = ScheduledTaskService::new(storage);
    let now = utc("2026-12-05T12:00:00Z");

    let mut task = sample_scheduled_task("task-hook-1", r#"{"type":"webhook"}"#.to_owned());
    task.webhook_secret = Some(secret.to_owned());
    service.create_task(task, now).expect("create webhook task");

    let rejected = service
        .ingest_webhook_delivery(WebhookDeliveryInput {
            delivery_id: "del-bad-sig",
            task_id: "task-hook-1",
            replay_key: Some("evt-1"),
            signature_header: Some("sha256=deadbeef"),
            method: "POST",
            query: "",
            headers_json: "{}",
            body,
            received_at: now,
            replay_ttl_seconds: DEFAULT_WEBHOOK_REPLAY_TTL_SECONDS,
        })
        .expect("ingest bad sig");
    assert_eq!(
        rejected,
        WebhookIngestOutcome::RejectedSignature {
            delivery_id: "del-bad-sig".to_owned()
        }
    );
    let bad_record = service
        .get_webhook_delivery("del-bad-sig")
        .expect("read bad delivery")
        .expect("bad delivery recorded");
    assert_eq!(bad_record.outcome, "rejected");
    assert!(!bad_record.signature_verified);

    let prefixed_sig = format!("sha256={hex_sig}");
    let accepted = service
        .ingest_webhook_delivery(WebhookDeliveryInput {
            delivery_id: "del-1",
            task_id: "task-hook-1",
            replay_key: Some("evt-1"),
            signature_header: Some(&prefixed_sig),
            method: "POST",
            query: "",
            headers_json: r#"{"x-hub-signature-256":"[REDACTED]"}"#,
            body,
            received_at: now,
            replay_ttl_seconds: DEFAULT_WEBHOOK_REPLAY_TTL_SECONDS,
        })
        .expect("ingest valid delivery");
    assert_eq!(
        accepted,
        WebhookIngestOutcome::Accepted {
            delivery_id: "del-1".to_owned()
        }
    );
    let accepted_record = service
        .get_webhook_delivery("del-1")
        .expect("read accepted delivery")
        .expect("accepted delivery recorded");
    assert_eq!(accepted_record.outcome, "accepted");
    assert!(accepted_record.signature_verified);

    // Replaying the same replay_key under a different delivery id is rejected atomically.
    let duplicate_replay = service
        .ingest_webhook_delivery(WebhookDeliveryInput {
            delivery_id: "del-2",
            task_id: "task-hook-1",
            replay_key: Some("evt-1"),
            signature_header: Some(&prefixed_sig),
            method: "POST",
            query: "",
            headers_json: "{}",
            body,
            received_at: utc("2026-12-05T12:01:00Z"),
            replay_ttl_seconds: DEFAULT_WEBHOOK_REPLAY_TTL_SECONDS,
        })
        .expect("ingest duplicate replay");
    assert_eq!(
        duplicate_replay,
        WebhookIngestOutcome::Duplicate {
            delivery_id: "del-2".to_owned()
        }
    );
    let dup_record = service
        .get_webhook_delivery("del-2")
        .expect("read dup delivery")
        .expect("dup delivery recorded");
    assert_eq!(dup_record.outcome, "duplicate");
    assert!(dup_record.signature_verified);
}

#[test]
fn workflows_dag_validation_diamond_cycle_missing_and_duplicate() {
    let valid = diamond_workflow();
    let order = validate_workflow_dag(&valid).expect("diamond DAG is valid");
    assert_eq!(order, vec!["build", "test", "lint", "package"]);

    let cyclic = WorkflowDefinition {
        id: "cyclic".to_owned(),
        name: "Cyclic".to_owned(),
        version: 1,
        description: None,
        steps: vec![step("a", &["b"]), step("b", &["a"])],
        webhook_hook_name: None,
        enabled: true,
    };
    assert!(matches!(
        validate_workflow_dag(&cyclic),
        Err(RuntimeError::InvalidInput(_))
    ));

    let missing_dep = WorkflowDefinition {
        id: "missing".to_owned(),
        name: "Missing Dep".to_owned(),
        version: 1,
        description: None,
        steps: vec![step("a", &["does-not-exist"])],
        webhook_hook_name: None,
        enabled: true,
    };
    assert!(matches!(
        validate_workflow_dag(&missing_dep),
        Err(RuntimeError::InvalidInput(_))
    ));

    let duplicate_id = WorkflowDefinition {
        id: "dup".to_owned(),
        name: "Duplicate Step".to_owned(),
        version: 1,
        description: None,
        steps: vec![step("a", &[]), step("a", &[])],
        webhook_hook_name: None,
        enabled: true,
    };
    assert!(matches!(
        validate_workflow_dag(&duplicate_id),
        Err(RuntimeError::InvalidInput(_))
    ));
}

#[test]
fn workflows_lifecycle_persistence_and_authorization_guard() {
    assert!(matches!(
        authorize_workflow_mutation(false),
        Err(RuntimeError::Forbidden(_))
    ));
    assert!(authorize_workflow_mutation(true).is_ok());
    assert!(matches!(
        authorize_workflow_mutation_for_access(AuthMcpClientAccess::Auto, None),
        Err(RuntimeError::Forbidden(_))
    ));
    assert!(
        authorize_workflow_mutation_for_access(
            AuthMcpClientAccess::Auto,
            Some(AuthMcpClientAccess::Auto)
        )
        .is_ok()
    );
    assert!(matches!(
        webhook_path("release-pipeline", "github", false),
        Err(RuntimeError::Forbidden(_))
    ));
    assert_eq!(
        webhook_path("release.v1", "git/hook", true).expect("derive webhook path"),
        "/api/hooks/wf-release%2Ev1.git%2Fhook"
    );

    let dir = tempfile::tempdir().expect("temp workflow state dir");
    let service = WorkflowService::open(dir.path()).expect("open workflow service");
    let def = diamond_workflow();

    assert!(matches!(
        service.save_definition(def.clone(), false),
        Err(RuntimeError::Forbidden(_))
    ));
    let order = service
        .save_definition(def, true)
        .expect("full-access save workflow");
    assert_eq!(order, vec!["build", "test", "lint", "package"]);

    assert!(matches!(
        service.webhook_path("release-pipeline", None, false),
        Err(RuntimeError::Forbidden(_))
    ));
    assert_eq!(
        service
            .webhook_path("release-pipeline", None, true)
            .expect("full-access webhook path"),
        "/api/hooks/wf-release-pipeline.github"
    );

    assert!(matches!(
        service.create_run("release-pipeline", None, false),
        Err(RuntimeError::Forbidden(_))
    ));
    let run = service
        .create_run(
            "release-pipeline",
            Some(json!({ "branch": "dev-nightly" })),
            true,
        )
        .expect("create run");
    assert_eq!(run.status, WorkflowRunStatus::Pending);
    assert_eq!(run.steps.len(), 4);

    // Narrower callers may still read runs.
    let read_back = service.get_run(&run.run_id).expect("read run");
    assert_eq!(read_back.run_id, run.run_id);
    assert_eq!(service.list_runs(Some("release-pipeline")).len(), 1);

    // Cannot start a dependent step before its prerequisite finishes.
    assert!(matches!(
        service.transition_step(
            &run.run_id,
            "test",
            WorkflowStepStatus::Running,
            None,
            None,
            true
        ),
        Err(RuntimeError::Conflict(_))
    ));

    let running = service
        .transition_step(
            &run.run_id,
            "build",
            WorkflowStepStatus::Running,
            None,
            None,
            true,
        )
        .expect("start build");
    assert_eq!(running.status, WorkflowRunStatus::Running);

    service
        .transition_step(
            &run.run_id,
            "build",
            WorkflowStepStatus::Completed,
            Some(json!({ "ok": true })),
            None,
            true,
        )
        .expect("complete build");
    service
        .transition_step(
            &run.run_id,
            "test",
            WorkflowStepStatus::Completed,
            None,
            None,
            true,
        )
        .expect("complete test");
    service
        .transition_step(
            &run.run_id,
            "lint",
            WorkflowStepStatus::Completed,
            None,
            None,
            true,
        )
        .expect("complete lint");
    let finished = service
        .transition_step(
            &run.run_id,
            "package",
            WorkflowStepStatus::Completed,
            Some(json!({ "artifact": "rom.tar.gz" })),
            None,
            true,
        )
        .expect("complete package");
    assert_eq!(finished.status, WorkflowRunStatus::Completed);
    assert!(finished.ended_at.is_some());

    // Reloading from state_dir preserves workflows.json and runs.json.
    let reloaded = WorkflowService::open(dir.path()).expect("reopen workflow service");
    assert!(reloaded.get_definition("release-pipeline").is_some());
    let persisted_run = reloaded.get_run(&run.run_id).expect("persisted run");
    assert_eq!(persisted_run.status, WorkflowRunStatus::Completed);

    let run2 = reloaded
        .create_run("release-pipeline", None, true)
        .expect("create second run");
    let cancelled = reloaded
        .cancel_run(&run2.run_id, Some("user cancelled".to_owned()), true)
        .expect("cancel run");
    assert_eq!(cancelled.status, WorkflowRunStatus::Cancelled);
    assert!(
        cancelled
            .steps
            .iter()
            .all(|s| s.status == WorkflowStepStatus::Cancelled)
    );
}

#[test]
fn device_parse_adb_and_simctl_outputs() {
    let adb_stdout = "\
* daemon not running; starting now at tcp:5037
* daemon started successfully
List of devices attached
emulator-5554          device product:sdk_gphone64 model:Pixel_8 transport_id:1
R5CR1234567            device usb:1-1 product:dm1qxxx model:SM_S911B transport_id:2
192.168.1.42:5555      offline transport_id:3
FA69B0301234           unauthorized usb:1-2 transport_id:4
";

    let android = parse_adb_devices_output(adb_stdout);
    assert_eq!(android.len(), 4);

    assert_eq!(android[0].id, "emulator-5554");
    assert_eq!(android[0].platform, DevicePlatform::Android);
    assert_eq!(android[0].state, DeviceState::Online);
    assert_eq!(android[0].model.as_deref(), Some("Pixel_8"));
    assert_eq!(android[0].name, "Pixel_8");
    assert!(android[0].is_emulator);

    assert_eq!(android[1].id, "R5CR1234567");
    assert_eq!(android[1].state, DeviceState::Online);
    assert_eq!(android[1].model.as_deref(), Some("SM_S911B"));
    assert!(!android[1].is_emulator);

    assert_eq!(android[2].id, "192.168.1.42:5555");
    assert_eq!(android[2].state, DeviceState::Offline);

    assert_eq!(android[3].id, "FA69B0301234");
    assert_eq!(android[3].state, DeviceState::Unauthorized);

    let simctl_json = r#"{
      "devices": {
        "com.apple.CoreSimulator.SimRuntime.iOS-18-2": [
          {
            "udid": "A1B2C3D4-E5F6-7890-ABCD-EF1234567890",
            "isAvailable": true,
            "deviceTypeIdentifier": "com.apple.CoreSimulator.SimDeviceType.iPhone-16-Pro",
            "state": "Booted",
            "name": "iPhone 16 Pro"
          },
          {
            "udid": "11111111-2222-3333-4444-555555555555",
            "isAvailable": true,
            "state": "Shutdown",
            "name": "iPhone SE (3rd generation)"
          },
          {
            "udid": "99999999-8888-7777-6666-555555555555",
            "isAvailable": false,
            "availabilityError": "runtime profile not found",
            "state": "Shutdown",
            "name": "Unavailable Simulator"
          }
        ]
      }
    }"#;

    let ios = parse_simctl_devices_json(simctl_json).expect("parse simctl json");
    assert_eq!(ios.len(), 2);
    assert_eq!(ios[0].id, "A1B2C3D4-E5F6-7890-ABCD-EF1234567890");
    assert_eq!(ios[0].platform, DevicePlatform::Ios);
    assert_eq!(ios[0].state, DeviceState::Booted);
    assert_eq!(ios[0].name, "iPhone 16 Pro");
    assert_eq!(ios[0].model.as_deref(), Some("iPhone 16 Pro"));
    assert_eq!(ios[0].os_version.as_deref(), Some("iOS 18.2"));
    assert!(ios[0].is_emulator);

    assert_eq!(ios[1].id, "11111111-2222-3333-4444-555555555555");
    assert_eq!(ios[1].state, DeviceState::Shutdown);

    assert!(matches!(
        parse_simctl_devices_json("{not valid json"),
        Err(RuntimeError::Json(_))
    ));
}

#[tokio::test]
async fn device_id_validation_rejects_injection() {
    assert_eq!(
        validate_device_id("emulator-5554").expect("valid emulator id"),
        "emulator-5554"
    );
    assert_eq!(
        validate_device_id("192.168.1.42:5555").expect("valid tcp id"),
        "192.168.1.42:5555"
    );
    assert_eq!(
        validate_device_id("A1B2C3D4-E5F6-7890-ABCD-EF1234567890").expect("valid udid"),
        "A1B2C3D4-E5F6-7890-ABCD-EF1234567890"
    );

    for bad in [
        "",
        "-flag",
        "--help",
        "id; rm -rf",
        "dev$(whoami)",
        "dev | cat",
        "dev\nnewline",
        "../escape",
        "has space",
    ] {
        assert!(
            matches!(validate_device_id(bad), Err(RuntimeError::InvalidInput(_))),
            "expected device id '{bad}' to be rejected"
        );
    }

    let bridge = DeviceBridge::new();
    assert!(matches!(
        bridge
            .capture_screenshot(DevicePlatform::Android, "-flag")
            .await,
        Err(RuntimeError::InvalidInput(_))
    ));
    assert!(matches!(
        bridge
            .capture_screenshot(DevicePlatform::Ios, "id; rm -rf")
            .await,
        Err(RuntimeError::InvalidInput(_))
    ));
}

#[test]
fn speech_post_processing_fillers_custom_words_and_whitespace() {
    let processor = SpeechPostProcessor::new(SpeechPostProcessConfig {
        strip_filler_words: true,
        custom_words: vec![
            CustomWordReplacement {
                from: "romulus".to_owned(),
                to: "Romulus".to_owned(),
            },
            CustomWordReplacement {
                from: "rust".to_owned(),
                to: "Rust".to_owned(),
            },
            CustomWordReplacement {
                from: "t3 code".to_owned(),
                to: "Romulus".to_owned(),
            },
        ],
        extra_fillers: vec!["basically".to_owned()],
    });

    assert_eq!(
        processor.process("Um, I uhh think we should deploy the umbrella server, erm."),
        "I think we should deploy the umbrella server."
    );
    assert_eq!(
        processor.process(
            "Um, basically, welcome to (romulus), trust rust, not rusty, and try t3 code!"
        ),
        "welcome to (Romulus), trust Rust, not rusty, and try Romulus!"
    );
    assert_eq!(processor.process("Really, hmm?"), "Really?");
    assert_eq!(processor.process("UM, UH, ERM"), "");

    let spacing_only = SpeechPostProcessor::new(SpeechPostProcessConfig {
        strip_filler_words: false,
        custom_words: Vec::new(),
        extra_fillers: Vec::new(),
    });
    assert_eq!(
        spacing_only.process("  hello   ,   world  !  \n  second   line  ? "),
        "hello, world!\nsecond line?"
    );
}

#[test]
fn speech_model_store_tempdir_lifecycle_and_capabilities() {
    let dir = tempfile::tempdir().expect("temp speech models dir");
    let store = SpeechModelStore::new(dir.path());
    assert_eq!(store.models_dir(), dir.path());

    let descriptor = SpeechModelDescriptor {
        id: "whisper-tiny-en".to_owned(),
        name: "Whisper Tiny EN".to_owned(),
        filename: "whisper-tiny-en.gguf".to_owned(),
        size_bytes: 0,
        sha256: String::new(),
        languages: vec!["en".to_owned()],
        supports_streaming: true,
    };

    let model_bytes = b"offline-local-speech-weights-v1";
    let installed = store
        .install_model_bytes(descriptor, model_bytes)
        .expect("install local model bytes");
    assert!(installed.sha256_verified);
    assert_eq!(installed.actual_size_bytes, model_bytes.len() as u64);
    assert!(installed.path.is_file());
    assert!(store.is_installed("whisper-tiny-en").expect("is installed"));

    let listed = store.list_models().expect("list models");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "whisper-tiny-en");

    let verified = store
        .verify_installed("whisper-tiny-en")
        .expect("verify installed")
        .expect("model present");
    assert!(verified.sha256_verified);

    // Reject path traversal and reserved index filename.
    let traversal = SpeechModelDescriptor {
        id: "bad-path".to_owned(),
        name: "Bad Path".to_owned(),
        filename: "../escape.gguf".to_owned(),
        size_bytes: 0,
        sha256: String::new(),
        languages: Vec::new(),
        supports_streaming: false,
    };
    assert!(matches!(
        store.install_model_bytes(traversal, b"data"),
        Err(RuntimeError::InvalidInput(_))
    ));

    let bad_hash = SpeechModelDescriptor {
        id: "bad-hash".to_owned(),
        name: "Bad Hash".to_owned(),
        filename: "bad-hash.gguf".to_owned(),
        size_bytes: 0,
        sha256: "0000000000000000000000000000000000000000000000000000000000000000".to_owned(),
        languages: Vec::new(),
        supports_streaming: false,
    };
    assert!(matches!(
        store.install_model_bytes(bad_hash, b"different-data"),
        Err(RuntimeError::InvalidInput(_))
    ));

    // Tampering with the local file fails verification.
    fs::write(&installed.path, b"corrupted-local-speech-weights!").expect("corrupt model file");
    let after_tamper = store
        .verify_installed("whisper-tiny-en")
        .expect("verify tampered")
        .expect("file still present");
    assert!(!after_tamper.sha256_verified);

    assert!(store.remove_model("whisper-tiny-en").expect("remove model"));
    assert!(!installed.path.exists());
    assert!(
        !store
            .is_installed("whisper-tiny-en")
            .expect("not installed after remove")
    );
    assert!(store.list_models().expect("empty after remove").is_empty());

    let caps = SpeechPlatformCapabilities::detect();
    assert!(!caps.os.is_empty());
    assert!(!caps.arch.is_empty());
    assert_eq!(caps.native_apple_speech, cfg!(target_os = "macos"));
}
