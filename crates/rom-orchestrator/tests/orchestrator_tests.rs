//! Unit, property, atomicity, stream, lane-ordering, and crash-recovery tests.
//!
//! Every test runs against a real `rom-storage` engine on an in-memory database, so the event log,
//! projections, receipts, and outbox are the ones the crate actually writes.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use proptest::prelude::*;
use rom_orchestrator::{
    ClaimedEffect, CommandEnvelope, CommitOutcome, ContextUsage, DeltaField, DomainEvent,
    EffectExecutor, EffectFailure, EffectFuture, EffectKind, EngineConfig, EventKind, LiveEvent,
    LiveEventKind, LiveStreamHub, OrchestrationActor, OrchestrationCommand, OrchestrationEngine,
    OrchestratorError, StreamConfig, ThreadActivity, TurnMetrics, TurnStatus, TurnTiming,
    TurnTokenUsage, coalesce_deltas, iso8601,
};
use rom_storage::StorageEngine;
use rom_storage::StorageError;
use rom_storage::stores::events::{self, EventQuery, NewEvent};
use rom_storage::stores::projections::{self, Effect, Turn};
use rom_storage::stores::receipts;
use serde_json::Value;

const PROJECT_ID: &str = "project-1";
const THREAD_ID: &str = "thread-1";
const SECOND_THREAD_ID: &str = "thread-2";
const OUTBOX_TABLE: &str = "orchestration_v2_effect_outbox";

/// Fixture time: fixed so decisions are reproducible, and far enough in the past that every
/// outbox row a test writes is already due when the worker claims it.
fn instant() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0)
        .single()
        .expect("a valid fixed instant")
}

fn later(seconds: i64) -> DateTime<Utc> {
    instant() + TimeDelta::try_seconds(seconds).expect("a small offset")
}

#[derive(Debug, Default)]
struct RecordingExecutor {
    calls: Mutex<Vec<(String, String)>>,
    delay: Duration,
    running: AtomicUsize,
    peak: AtomicUsize,
    failure: Option<EffectFailure>,
}

impl RecordingExecutor {
    fn slow(delay: Duration) -> Self {
        Self {
            delay,
            ..Self::default()
        }
    }

    fn failing(failure: EffectFailure) -> Self {
        Self {
            failure: Some(failure),
            ..Self::default()
        }
    }

    fn calls(&self) -> Vec<(String, String)> {
        self.calls.lock().expect("recorder lock").clone()
    }

    fn effect_types(&self, thread_id: &str) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|(thread, _)| thread == thread_id)
            .map(|(_, effect_type)| effect_type)
            .collect()
    }

    fn peak_concurrency(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }

    fn clear(&self) {
        self.calls.lock().expect("recorder lock").clear();
    }
}

impl EffectExecutor for RecordingExecutor {
    fn execute<'a>(&'a self, effect: ClaimedEffect) -> EffectFuture<'a> {
        Box::pin(async move {
            let running = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(running, Ordering::SeqCst);
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
            self.calls
                .lock()
                .expect("recorder lock")
                .push((effect.thread_id.clone(), effect.kind.as_str().to_owned()));
            self.running.fetch_sub(1, Ordering::SeqCst);
            match &self.failure {
                Some(failure) => Err(failure.clone()),
                None => Ok(()),
            }
        })
    }
}

fn engine_with(recorder: Arc<RecordingExecutor>) -> (OrchestrationEngine, Arc<RecordingExecutor>) {
    let storage = StorageEngine::open_in_memory().expect("open an in-memory database");
    let executor: Arc<dyn EffectExecutor> = recorder.clone();
    let engine = OrchestrationEngine::with_config(
        storage,
        executor,
        EngineConfig {
            stream: StreamConfig {
                // No coalescing window: commits deliver immediately and ordering is observable.
                coalesce_window: None,
                ..StreamConfig::default()
            },
            ..EngineConfig::default()
        },
    );
    (engine, recorder)
}

fn engine() -> (OrchestrationEngine, Arc<RecordingExecutor>) {
    engine_with(Arc::new(RecordingExecutor::default()))
}

fn command(command_id: &str, seconds: i64, command: OrchestrationCommand) -> CommandEnvelope {
    CommandEnvelope::from_client(
        command_id,
        OrchestrationActor::User,
        later(seconds),
        command,
    )
}

fn project_create() -> OrchestrationCommand {
    OrchestrationCommand::ProjectCreate {
        project_id: PROJECT_ID.to_owned(),
        title: "Romulus".to_owned(),
        workspace_root: "/repo".to_owned(),
    }
}

fn thread_create(thread_id: &str) -> OrchestrationCommand {
    OrchestrationCommand::ThreadCreate {
        thread_id: thread_id.to_owned(),
        project_id: PROJECT_ID.to_owned(),
        title: "First thread".to_owned(),
        provider: "acp".to_owned(),
        provider_instance_id: None,
        runtime_mode: "auto".to_owned(),
        interaction_mode: "default".to_owned(),
    }
}

fn turn_dispatch(thread_id: &str, run_id: &str) -> OrchestrationCommand {
    OrchestrationCommand::TurnDispatch {
        thread_id: thread_id.to_owned(),
        run_id: run_id.to_owned(),
        prompt: "do the thing".to_owned(),
        provider: None,
    }
}

fn turn_complete(thread_id: &str, run_id: &str, summary: Option<&str>) -> OrchestrationCommand {
    OrchestrationCommand::TurnComplete {
        thread_id: thread_id.to_owned(),
        run_id: run_id.to_owned(),
        summary: summary.map(ToOwned::to_owned),
        metrics: TurnMetrics::default(),
    }
}

fn turn_start(thread_id: &str, run_id: &str) -> OrchestrationCommand {
    OrchestrationCommand::TurnStart {
        thread_id: thread_id.to_owned(),
        run_id: run_id.to_owned(),
    }
}

fn applied(outcome: CommitOutcome) -> rom_orchestrator::AppliedCommit {
    match outcome {
        CommitOutcome::Applied(commit) => commit,
        CommitOutcome::Replayed(receipt) => panic!("expected an applied commit, got {receipt:?}"),
    }
}

fn seed_project_and_thread(engine: &OrchestrationEngine, thread_id: &str) {
    applied(
        engine
            .dispatch(&command("seed-project", 0, project_create()))
            .expect("create the project"),
    );
    applied(
        engine
            .dispatch(&command(
                &format!("seed-thread-{thread_id}"),
                1,
                thread_create(thread_id),
            ))
            .expect("create the thread"),
    );
}

fn event_count(engine: &OrchestrationEngine) -> i64 {
    engine
        .storage()
        .read(events::count)
        .expect("count the event log")
}

fn pending_effects(engine: &OrchestrationEngine) -> i64 {
    engine
        .storage()
        .read(projections::count_pending_effects)
        .expect("count the outbox")
}

// ---------------------------------------------------------------- decider flows

#[test]
fn project_thread_and_turn_flow_commits_everything_together() {
    let (engine, recorder) = engine();

    let project_commit = applied(
        engine
            .dispatch(&command("cmd-project", 0, project_create()))
            .expect("create the project"),
    );
    assert_eq!(project_commit.events.len(), 1);
    assert_eq!(project_commit.events[0].kind, EventKind::ProjectCreated);
    assert_eq!(project_commit.aggregate_id, PROJECT_ID);
    assert!(project_commit.effects.is_empty());
    assert!(
        recorder.calls().is_empty(),
        "a decision never runs an effect"
    );
    assert_eq!(engine.stream().head(), 1, "one event, one live update");

    let project = engine
        .storage()
        .read(|connection| projections::get_project(connection, PROJECT_ID))
        .expect("read the project projection")
        .expect("the project row exists");
    assert_eq!(project.title, "Romulus");
    assert!(project.has_custom_title);

    let receipt = engine
        .storage()
        .read(|connection| receipts::find(connection, "cmd-project"))
        .expect("read the receipt")
        .expect("the receipt exists");
    assert_eq!(receipt.status, "applied");
    assert_eq!(receipt.command_type, "project.create");
    assert_eq!(receipt.thread_id, PROJECT_ID);
    assert_eq!(receipt.result_sequence, project_commit.result_sequence);

    let thread_commit = applied(
        engine
            .dispatch(&command("cmd-thread", 1, thread_create(THREAD_ID)))
            .expect("create the thread"),
    );
    assert_eq!(thread_commit.events[0].kind, EventKind::ThreadCreated);
    assert_eq!(
        pending_effects(&engine),
        1,
        "the thread asked for a worktree"
    );

    applied(
        engine
            .dispatch(&command(
                "cmd-dispatch",
                2,
                turn_dispatch(THREAD_ID, "run-1"),
            ))
            .expect("dispatch the turn"),
    );
    let preparing = engine
        .storage()
        .read(|connection| projections::get_turn(connection, "run-1"))
        .expect("read the turn")
        .expect("the turn row exists");
    assert_eq!(preparing.status, TurnStatus::Preparing.as_str());
    assert_eq!(preparing.ordinal, 1);

    applied(
        engine
            .dispatch(&command("cmd-start", 3, turn_start(THREAD_ID, "run-1")))
            .expect("start the turn"),
    );
    let completing = applied(
        engine
            .dispatch(&command(
                "cmd-complete",
                4,
                turn_complete(THREAD_ID, "run-1", Some("done")),
            ))
            .expect("complete the turn"),
    );
    assert_eq!(completing.events[0].kind, EventKind::RunUpdated);
    assert_eq!(
        completing.effects.len(),
        2,
        "turn completion asks for the turn-end capture and a pull-request sync"
    );
    assert_eq!(pending_effects(&engine), 4);

    let completed = engine
        .storage()
        .read(|connection| projections::get_turn(connection, "run-1"))
        .expect("read the turn")
        .expect("the turn row still exists");
    assert_eq!(completed.status, TurnStatus::Completed.as_str());
    assert!(completed.completed_at.is_some());
}

#[test]
fn streaming_turn_items_accumulate_text() {
    let (engine, _recorder) = engine();
    seed_project_and_thread(&engine, THREAD_ID);
    applied(
        engine
            .dispatch(&command(
                "cmd-dispatch",
                2,
                turn_dispatch(THREAD_ID, "run-1"),
            ))
            .expect("dispatch"),
    );
    applied(
        engine
            .dispatch(&command("cmd-start", 3, turn_start(THREAD_ID, "run-1")))
            .expect("start"),
    );
    applied(
        engine
            .dispatch(&command(
                "cmd-item",
                4,
                OrchestrationCommand::TurnItemStart {
                    thread_id: THREAD_ID.to_owned(),
                    run_id: "run-1".to_owned(),
                    turn_item_id: "item-1".to_owned(),
                    item_type: "assistant_message".to_owned(),
                },
            ))
            .expect("open the item"),
    );
    for (index, delta) in ["Hel", "lo", " world"].iter().enumerate() {
        applied(
            engine
                .dispatch(&command(
                    &format!("cmd-delta-{index}"),
                    5 + index as i64,
                    OrchestrationCommand::TurnItemDelta {
                        thread_id: THREAD_ID.to_owned(),
                        run_id: "run-1".to_owned(),
                        turn_item_id: "item-1".to_owned(),
                        delta: (*delta).to_owned(),
                    },
                ))
                .expect("append a delta"),
        );
    }
    applied(
        engine
            .dispatch(&command(
                "cmd-item-done",
                9,
                OrchestrationCommand::TurnItemComplete {
                    thread_id: THREAD_ID.to_owned(),
                    run_id: "run-1".to_owned(),
                    turn_item_id: "item-1".to_owned(),
                },
            ))
            .expect("close the item"),
    );

    let item = engine
        .storage()
        .read(|connection| projections::get_turn_item(connection, "item-1"))
        .expect("read the item")
        .expect("the item row exists");
    assert_eq!(item.status, "completed");
    let payload: Value = serde_json::from_str(&item.payload_json).expect("item payload");
    assert_eq!(payload["text"], Value::String("Hello world".to_owned()));

    let deltas = engine
        .stream()
        .replay_after(0)
        .expect("replay")
        .items
        .into_iter()
        .filter(|event| matches!(event.kind, LiveEventKind::ItemDelta(DeltaField::Text)))
        .count();
    assert_eq!(deltas, 3, "each delta reached the live stream");
}

#[test]
fn duplicate_command_id_replays_without_writing_again() {
    let (engine, _recorder) = engine();
    let envelope = command("cmd-project", 0, project_create());
    let first = applied(engine.dispatch(&envelope).expect("apply"));
    let events_after_first = event_count(&engine);
    assert_eq!(engine.stream().head(), 1);

    let replay = engine.dispatch(&envelope).expect("replay");
    assert!(replay.is_replay());
    let receipt = replay.receipt().expect("a replay carries its receipt");
    assert_eq!(receipt.result_sequence, first.result_sequence);
    assert_eq!(event_count(&engine), events_after_first);
    assert_eq!(
        engine.stream().head(),
        1,
        "a replayed command must not republish a live update"
    );
    assert_eq!(
        engine
            .storage()
            .read(receipts::count)
            .expect("count the receipts"),
        1
    );
}

#[test]
fn server_internal_commands_cannot_be_forged_by_a_client() {
    let (engine, _recorder) = engine();
    seed_project_and_thread(&engine, THREAD_ID);
    let events_before = event_count(&engine);

    let forged = CommandEnvelope::from_client(
        "forged-rollback-failure",
        OrchestrationActor::User,
        later(2),
        OrchestrationCommand::CheckpointRollbackFailed {
            thread_id: THREAD_ID.to_owned(),
            request_id: "rollback-1".to_owned(),
            message: "Forged failure.".to_owned(),
        },
    );
    let error = engine
        .dispatch(&forged)
        .expect_err("a client may not record a rollback failure");
    assert!(
        matches!(error, OrchestratorError::ServerInternalCommand { .. }),
        "unexpected error: {error}"
    );
    assert_eq!(event_count(&engine), events_before);
    assert!(
        engine
            .storage()
            .read(|connection| receipts::find(connection, "forged-rollback-failure"))
            .expect("read the receipt")
            .is_none(),
        "a rejected command leaves no receipt"
    );

    let accepted = CommandEnvelope::from_server(
        "server-rollback-failure",
        later(3),
        OrchestrationCommand::CheckpointRollbackFailed {
            thread_id: THREAD_ID.to_owned(),
            request_id: "rollback-1".to_owned(),
            message: "The provider refused.".to_owned(),
        },
    );
    applied(
        engine
            .dispatch(&accepted)
            .expect("the server may record the failure"),
    );
    assert_eq!(event_count(&engine), events_before + 1);
}

#[test]
fn impossible_transitions_are_rejected_without_writing() {
    let (engine, _recorder) = engine();
    seed_project_and_thread(&engine, THREAD_ID);
    applied(
        engine
            .dispatch(&command(
                "cmd-dispatch",
                2,
                turn_dispatch(THREAD_ID, "run-1"),
            ))
            .expect("dispatch"),
    );
    applied(
        engine
            .dispatch(&command("cmd-start", 3, turn_start(THREAD_ID, "run-1")))
            .expect("start"),
    );
    let events_before = event_count(&engine);

    let error = engine
        .dispatch(&command(
            "cmd-start-again",
            4,
            turn_start(THREAD_ID, "run-1"),
        ))
        .expect_err("a running turn cannot start again");
    assert!(
        matches!(error, OrchestratorError::InvalidTransition { .. }),
        "unexpected error: {error}"
    );
    assert_eq!(event_count(&engine), events_before);
    assert!(
        engine
            .storage()
            .read(|connection| receipts::find(connection, "cmd-start-again"))
            .expect("read the receipt")
            .is_none()
    );

    let unknown = engine
        .dispatch(&command(
            "cmd-unknown-run",
            5,
            turn_start(THREAD_ID, "run-missing"),
        ))
        .expect_err("an unknown turn cannot start");
    assert!(
        matches!(unknown, OrchestratorError::NotFound { .. }),
        "unexpected error: {unknown}"
    );

    let deleted = engine
        .dispatch(&command(
            "cmd-delete",
            6,
            OrchestrationCommand::ThreadDelete {
                thread_id: THREAD_ID.to_owned(),
            },
        ))
        .expect("delete the thread");
    applied(deleted);
    let after_delete = engine
        .dispatch(&command(
            "cmd-pin-deleted",
            7,
            OrchestrationCommand::ThreadPin {
                thread_id: THREAD_ID.to_owned(),
                pinned: true,
            },
        ))
        .expect_err("a deleted thread cannot be pinned");
    assert!(
        matches!(after_delete, OrchestratorError::ThreadDeleted { .. }),
        "unexpected error: {after_delete}"
    );
}

#[test]
fn checkpoint_rollback_requires_a_matching_scope_and_an_idle_thread() {
    let (engine, _recorder) = engine();
    seed_project_and_thread(&engine, THREAD_ID);
    applied(
        engine
            .dispatch(&command(
                "cmd-checkpoint",
                2,
                OrchestrationCommand::CheckpointCapture {
                    thread_id: THREAD_ID.to_owned(),
                    scope_id: "scope-1".to_owned(),
                    checkpoint_id: "checkpoint-1".to_owned(),
                    run_id: None,
                },
            ))
            .expect("capture a checkpoint"),
    );

    let wrong_scope = engine
        .dispatch(&command(
            "cmd-rollback-wrong-scope",
            3,
            OrchestrationCommand::CheckpointRollback {
                thread_id: THREAD_ID.to_owned(),
                scope_id: "scope-2".to_owned(),
                checkpoint_id: "checkpoint-1".to_owned(),
                restore_files: false,
            },
        ))
        .expect_err("a checkpoint outside the scope cannot be restored");
    assert!(
        matches!(wrong_scope, OrchestratorError::InvalidCommand { .. }),
        "unexpected error: {wrong_scope}"
    );

    applied(
        engine
            .dispatch(&command(
                "cmd-dispatch",
                4,
                turn_dispatch(THREAD_ID, "run-1"),
            ))
            .expect("dispatch"),
    );
    applied(
        engine
            .dispatch(&command("cmd-start", 5, turn_start(THREAD_ID, "run-1")))
            .expect("start"),
    );
    let busy = engine
        .dispatch(&command(
            "cmd-rollback-busy",
            6,
            OrchestrationCommand::CheckpointRollback {
                thread_id: THREAD_ID.to_owned(),
                scope_id: "scope-1".to_owned(),
                checkpoint_id: "checkpoint-1".to_owned(),
                restore_files: true,
            },
        ))
        .expect_err("a rollback lines up behind the active turn");
    assert!(
        matches!(busy, OrchestratorError::InvalidTransition { .. }),
        "unexpected error: {busy}"
    );
}

// ---------------------------------------------------------------- atomicity

#[test]
fn failed_commit_rolls_back_events_projections_and_receipts() {
    let (engine, _recorder) = engine();
    applied(
        engine
            .dispatch(&command("cmd-project", 0, project_create()))
            .expect("create the project"),
    );
    let events_before = event_count(&engine);
    let head_before = engine.stream().head();

    // The outbox is written last, so dropping it makes the commit fail after the event, the
    // projection, and the receipt were already written inside the transaction.
    engine
        .storage()
        .with_write_tx(|connection| {
            connection
                .execute_batch(&format!("DROP TABLE {OUTBOX_TABLE}"))
                .map_err(|error| StorageError::sql("drop the outbox table", error))
        })
        .expect("drop the outbox table");

    let error = engine
        .dispatch(&command("cmd-thread", 1, thread_create(THREAD_ID)))
        .expect_err("the commit must fail");
    assert!(
        matches!(error, OrchestratorError::Storage(_)),
        "unexpected error: {error}"
    );

    assert_eq!(
        event_count(&engine),
        events_before,
        "no event stayed behind"
    );
    assert!(
        engine
            .storage()
            .read(|connection| projections::get_v2_thread(connection, THREAD_ID))
            .expect("read the thread projection")
            .is_none(),
        "no projection stayed behind"
    );
    assert!(
        engine
            .storage()
            .read(|connection| receipts::find(connection, "cmd-thread"))
            .expect("read the receipt")
            .is_none(),
        "no receipt stayed behind"
    );
    assert_eq!(
        engine.stream().head(),
        head_before,
        "no subscriber saw the failed commit"
    );
}

#[test]
fn a_conflicting_event_id_aborts_the_whole_commit() {
    let (engine, _recorder) = engine();
    applied(
        engine
            .dispatch(&command("cmd-project", 0, project_create()))
            .expect("create the project"),
    );
    let events_before = event_count(&engine);
    let event_id = DomainEvent::event_id("cmd-thread", EventKind::ThreadCreated, 0);
    engine
        .storage()
        .with_write_tx(|connection| {
            events::append(
                connection,
                &NewEvent::new(
                    &event_id,
                    THREAD_ID,
                    "thread.imported",
                    &iso8601(later(1)),
                    "{}",
                ),
            )
        })
        .expect("pre-insert a conflicting event");

    let error = engine
        .dispatch(&command("cmd-thread", 1, thread_create(THREAD_ID)))
        .expect_err("the duplicate event id must abort the commit");
    assert!(
        matches!(error, OrchestratorError::Storage(_)),
        "unexpected error: {error}"
    );
    assert_eq!(event_count(&engine), events_before + 1);
    assert!(
        engine
            .storage()
            .read(|connection| projections::get_v2_thread(connection, THREAD_ID))
            .expect("read the thread projection")
            .is_none()
    );
    assert_eq!(pending_effects(&engine), 0);
}

// ---------------------------------------------------------------- live stream

fn delta(thread_id: &str, item_id: &str, text: &str, field: DeltaField) -> LiveEvent {
    LiveEvent::text_delta(thread_id, Some("run-1"), item_id, text, field)
}

#[test]
fn coalescing_merges_adjacent_deltas_and_keeps_lifecycle_boundaries() {
    let merged = coalesce_deltas(vec![
        delta(THREAD_ID, "item-1", "Hel", DeltaField::Text),
        delta(THREAD_ID, "item-1", "lo", DeltaField::Text),
        LiveEvent::new(THREAD_ID, LiveEventKind::RunCompleted, Value::Null),
        delta(THREAD_ID, "item-1", "again", DeltaField::Text),
    ]);
    assert_eq!(merged.len(), 3);
    assert_eq!(
        merged[0].payload["textDelta"],
        Value::String("Hello".into())
    );
    assert_eq!(merged[0].payload["textLength"], Value::from(5_u64));
    assert_eq!(merged[1].kind, LiveEventKind::RunCompleted);
    assert_eq!(
        merged[2].payload["textDelta"],
        Value::String("again".into())
    );

    let split = coalesce_deltas(vec![
        delta(THREAD_ID, "item-1", "one", DeltaField::Text),
        delta(THREAD_ID, "item-2", "two", DeltaField::Text),
        delta(THREAD_ID, "item-1", "think", DeltaField::Thinking),
    ]);
    assert_eq!(split.len(), 3, "different lanes never merge");
}

#[tokio::test]
async fn the_window_delivers_merged_deltas_before_the_boundary_that_closes_them() {
    let hub = LiveStreamHub::new(StreamConfig {
        coalesce_window: Some(Duration::from_millis(10)),
        ..StreamConfig::default()
    });
    let mut subscriber = hub.subscribe();

    let published = hub.publish(vec![
        delta(THREAD_ID, "item-1", "a", DeltaField::Text),
        delta(THREAD_ID, "item-1", "b", DeltaField::Text),
    ]);
    assert!(published.is_empty(), "the window holds the deltas");
    assert_eq!(hub.pending_len(), 1);

    hub.publish(vec![LiveEvent::new(
        THREAD_ID,
        LiveEventKind::RunCompleted,
        Value::Null,
    )]);
    let first = subscriber.recv().await.expect("the merged delta");
    assert_eq!(first.sequence, 1);
    assert_eq!(first.payload["textDelta"], Value::String("ab".into()));
    let second = subscriber.recv().await.expect("the boundary");
    assert_eq!(second.sequence, 2);
    assert_eq!(second.kind, LiveEventKind::RunCompleted);

    hub.publish(vec![delta(THREAD_ID, "item-1", "c", DeltaField::Text)]);
    tokio::time::sleep(Duration::from_millis(150)).await;
    let third = subscriber.recv().await.expect("the window flush");
    assert_eq!(third.sequence, 3);
    assert_eq!(third.payload["textDelta"], Value::String("c".into()));
}

#[test]
fn replay_cursors_are_bounded_and_a_future_cursor_is_refused() {
    let hub = LiveStreamHub::new(StreamConfig {
        coalesce_window: None,
        replay_limit: 2,
        ..StreamConfig::default()
    });
    for index in 0..3_u64 {
        hub.publish(vec![LiveEvent::new(
            THREAD_ID,
            LiveEventKind::ThreadUpdated,
            Value::from(index),
        )]);
    }
    assert_eq!(hub.head(), 3);

    let truncated = hub.replay_after(0).expect("replay from the start");
    assert!(truncated.truncated, "the oldest event was dropped");
    assert_eq!(truncated.items.len(), 2);
    assert_eq!(truncated.items[0].sequence, 2);

    let fresh = hub.replay_after(2).expect("replay from the head");
    assert!(!fresh.truncated);
    assert_eq!(fresh.items.len(), 1);
    assert_eq!(fresh.items[0].sequence, 3);

    let ahead = hub.replay_after(9).expect_err("a future cursor is refused");
    assert!(
        matches!(
            ahead,
            OrchestratorError::StreamCursorAhead { cursor: 9, head: 3 }
        ),
        "unexpected error: {ahead}"
    );
}

// ---------------------------------------------------------------- effect lanes

#[tokio::test]
async fn effects_on_one_thread_stay_ordered_while_other_threads_run_in_parallel() {
    let recorder = Arc::new(RecordingExecutor::slow(Duration::from_millis(40)));
    let (engine, recorder) = engine_with(recorder);
    applied(
        engine
            .dispatch(&command("cmd-project", 0, project_create()))
            .expect("create the project"),
    );
    for (index, thread_id) in [THREAD_ID, SECOND_THREAD_ID].iter().enumerate() {
        let base = 1 + (index as i64 * 10);
        applied(
            engine
                .dispatch(&command(
                    &format!("cmd-thread-{thread_id}"),
                    base,
                    thread_create(thread_id),
                ))
                .expect("create the thread"),
        );
        applied(
            engine
                .dispatch(&command(
                    &format!("cmd-dispatch-{thread_id}"),
                    base + 1,
                    turn_dispatch(thread_id, &format!("run-{index}")),
                ))
                .expect("dispatch the turn"),
        );
        applied(
            engine
                .dispatch(&command(
                    &format!("cmd-start-{thread_id}"),
                    base + 2,
                    turn_start(thread_id, &format!("run-{index}")),
                ))
                .expect("start the turn"),
        );
        applied(
            engine
                .dispatch(&command(
                    &format!("cmd-complete-{thread_id}"),
                    base + 3,
                    turn_complete(thread_id, &format!("run-{index}"), None),
                ))
                .expect("complete the turn"),
        );
    }

    let executed = engine.drain_effects().await.expect("run every effect");
    assert_eq!(
        executed, 8,
        "two worktrees, two starts, two captures, two syncs"
    );

    for (thread_id, run_id) in [(THREAD_ID, "run-0"), (SECOND_THREAD_ID, "run-1")] {
        let effects = recorder.effect_types(thread_id);
        assert_eq!(
            effects,
            vec![
                EffectKind::WorktreeCreate.as_str().to_owned(),
                EffectKind::ProviderTurnStart.as_str().to_owned(),
                EffectKind::CheckpointCapture.as_str().to_owned(),
                EffectKind::PullRequestSync.as_str().to_owned(),
            ],
            "thread {thread_id} ({run_id}) must keep decision order"
        );
    }
    assert!(
        recorder.peak_concurrency() >= 2,
        "distinct threads must run concurrently, peak was {}",
        recorder.peak_concurrency()
    );
}

#[tokio::test]
async fn a_failing_effect_is_retried_until_the_attempt_limit() {
    let recorder = Arc::new(RecordingExecutor::failing(EffectFailure::retryable("boom")));
    let storage = StorageEngine::open_in_memory().expect("open an in-memory database");
    let executor: Arc<dyn EffectExecutor> = recorder.clone();
    let engine = OrchestrationEngine::with_config(
        storage,
        executor,
        EngineConfig {
            stream: StreamConfig {
                coalesce_window: None,
                ..StreamConfig::default()
            },
            worker: rom_orchestrator::WorkerConfig {
                max_attempts: 2,
                retry_delay: Duration::ZERO,
                ..rom_orchestrator::WorkerConfig::default()
            },
        },
    );
    applied(
        engine
            .dispatch(&command("cmd-project", 0, project_create()))
            .expect("create the project"),
    );
    applied(
        engine
            .dispatch(&command("cmd-thread", 1, thread_create(THREAD_ID)))
            .expect("create the thread"),
    );

    assert_eq!(engine.run_effects().await.expect("first attempt"), 1);
    assert_eq!(pending_effects(&engine), 1, "the effect is due again");

    assert_eq!(engine.run_effects().await.expect("second attempt"), 1);
    assert_eq!(
        pending_effects(&engine),
        0,
        "the effect is terminal after the attempt limit"
    );
    let effect = engine
        .storage()
        .read(|connection| {
            projections::find_effect(
                connection,
                &rom_orchestrator::EffectRequest::effect_id(
                    &iso8601(later(1)),
                    "cmd-thread",
                    0,
                    EffectKind::WorktreeCreate,
                ),
            )
        })
        .expect("read the effect")
        .expect("the effect row exists");
    assert_eq!(effect.status, "failed");
    assert_eq!(effect.attempt_count, 2);
    assert_eq!(effect.last_error.as_deref(), Some("boom"));
    assert_eq!(recorder.calls().len(), 2);
}

// ---------------------------------------------------------------- local turn metrics

#[test]
fn turn_metrics_and_live_state_persist_through_the_sink() {
    let (engine, _recorder) = engine();
    seed_project_and_thread(&engine, THREAD_ID);
    applied(
        engine
            .dispatch(&command(
                "cmd-dispatch",
                2,
                turn_dispatch(THREAD_ID, "run-1"),
            ))
            .expect("dispatch"),
    );
    applied(
        engine
            .dispatch(&command("cmd-start", 3, turn_start(THREAD_ID, "run-1")))
            .expect("start"),
    );

    let server = |command_id: &str, seconds: i64, command: OrchestrationCommand| {
        CommandEnvelope::from_server(command_id, later(seconds), command)
    };
    applied(
        engine
            .dispatch(&server(
                "srv-activity",
                4,
                OrchestrationCommand::ThreadActivityUpdate {
                    thread_id: THREAD_ID.to_owned(),
                    run_id: "run-1".to_owned(),
                    activity: ThreadActivity::Thinking,
                    detail: None,
                },
            ))
            .expect("activity"),
    );
    applied(
        engine
            .dispatch(&server(
                "srv-usage",
                5,
                OrchestrationCommand::ThreadContextUsageUpdate {
                    thread_id: THREAD_ID.to_owned(),
                    run_id: Some("run-1".to_owned()),
                    context_usage: ContextUsage::new(12_000, Some(1_000_000), None),
                },
            ))
            .expect("context usage"),
    );
    let thread = engine
        .storage()
        .read(|connection| projections::get_v2_thread(connection, THREAD_ID))
        .expect("read the thread")
        .expect("the thread row exists");
    let payload: Value = serde_json::from_str(&thread.payload_json).expect("thread payload");
    assert_eq!(payload["activity"]["state"], "thinking");
    assert_eq!(payload["contextUsage"]["usedTokens"], 12_000);

    let metrics = TurnMetrics {
        token_usage: Some(TurnTokenUsage::complete(12_000, 600)),
        timing: Some(TurnTiming {
            first_output_ms: Some(180),
            output_ms: Some(3_000),
        }),
        context_usage: Some(ContextUsage::new(12_600, Some(1_000_000), Some(128_000))),
        model: Some("replay-echo".to_owned()),
    };
    applied(
        engine
            .dispatch(&server(
                "srv-complete",
                6,
                OrchestrationCommand::TurnComplete {
                    thread_id: THREAD_ID.to_owned(),
                    run_id: "run-1".to_owned(),
                    summary: Some("done".to_owned()),
                    metrics,
                },
            ))
            .expect("complete"),
    );

    let turn = engine
        .storage()
        .read(|connection| projections::get_turn(connection, "run-1"))
        .expect("read the turn")
        .expect("the turn row exists");
    assert_eq!(turn.status, "completed");
    let turn_payload: Value = serde_json::from_str(&turn.payload_json).expect("turn payload");
    assert_eq!(turn_payload["prompt"], "do the thing");
    assert_eq!(turn_payload["turnTokenUsage"]["outputTokens"], 600);
    assert_eq!(turn_payload["timing"]["outputMs"], 3_000);
    assert_eq!(turn_payload["model"], "replay-echo");

    let thread = engine
        .storage()
        .read(|connection| projections::get_v2_thread(connection, THREAD_ID))
        .expect("read the thread")
        .expect("the thread row exists");
    let payload: Value = serde_json::from_str(&thread.payload_json).expect("thread payload");
    assert!(
        payload.get("activity").is_none(),
        "activity ends with the turn"
    );
    assert_eq!(payload["contextUsage"]["maxOutputTokens"], 128_000);
    assert_eq!(payload["lastTurnTiming"]["firstOutputMs"], 180);

    // Clients can never forge provider-observed state.
    let forged = command(
        "forged-usage",
        7,
        OrchestrationCommand::ThreadContextUsageUpdate {
            thread_id: THREAD_ID.to_owned(),
            run_id: None,
            context_usage: ContextUsage::new(1, None, None),
        },
    );
    assert!(matches!(
        engine.dispatch(&forged),
        Err(OrchestratorError::ServerInternalCommand { .. })
    ));
}

// ---------------------------------------------------------------- crash recovery

fn insert_effect(
    engine: &OrchestrationEngine,
    effect_id: &str,
    kind: EffectKind,
    payload: Value,
    running_since: DateTime<Utc>,
) {
    let payload_json = payload.to_string();
    let stamp = iso8601(running_since);
    let effect = Effect {
        effect_id: effect_id.to_owned(),
        command_id: "previous-process".to_owned(),
        thread_id: THREAD_ID.to_owned(),
        effect_type: kind.as_str().to_owned(),
        payload_json,
        status: "running".to_owned(),
        attempt_count: 1,
        available_at: stamp.clone(),
        lease_owner: Some("orchestration-v2:4242:dead-boot".to_owned()),
        lease_expires_at: Some(stamp.clone()),
        created_at: stamp.clone(),
        updated_at: stamp,
        completed_at: None,
        last_error: None,
    };
    engine
        .storage()
        .with_write_tx(|connection| projections::enqueue_effect(connection, &effect))
        .expect("insert a leftover effect");
}

fn insert_turn(engine: &OrchestrationEngine, run_id: &str) {
    let stamp = iso8601(Utc::now());
    let turn = Turn {
        run_id: run_id.to_owned(),
        thread_id: THREAD_ID.to_owned(),
        ordinal: 1,
        provider: "acp".to_owned(),
        provider_thread_id: None,
        status: TurnStatus::Running.as_str().to_owned(),
        requested_at: stamp.clone(),
        completed_at: None,
        payload_json: "{}".to_owned(),
        provider_instance_id: None,
    };
    engine
        .storage()
        .with_write_tx(|connection| projections::upsert_turn(connection, &turn))
        .expect("insert the turn");
}

#[tokio::test]
async fn startup_recovery_retires_lost_process_effects_instead_of_replaying_them() {
    let recorder = Arc::new(RecordingExecutor::default());
    let storage = StorageEngine::open_in_memory().expect("open an in-memory database");
    let executor: Arc<dyn EffectExecutor> = recorder.clone();
    let engine = OrchestrationEngine::with_config(
        storage,
        executor,
        EngineConfig {
            stream: StreamConfig {
                coalesce_window: None,
                ..StreamConfig::default()
            },
            worker: rom_orchestrator::WorkerConfig {
                retry_delay: Duration::ZERO,
                ..rom_orchestrator::WorkerConfig::default()
            },
        },
    );
    applied(
        engine
            .dispatch(&command("cmd-project", 0, project_create()))
            .expect("create the project"),
    );
    applied(
        engine
            .dispatch(&command("cmd-thread", 1, thread_create(THREAD_ID)))
            .expect("create the thread"),
    );
    engine
        .drain_effects()
        .await
        .expect("settle the seeded worktree");
    recorder.clear();
    insert_turn(&engine, "run-1");

    // Real time, not fixture time: the outbox only hands out rows that are already due.
    let stale = Utc::now() - TimeDelta::try_seconds(300).expect("offset");
    insert_effect(
        &engine,
        "leftover-start",
        EffectKind::ProviderTurnStart,
        serde_json::json!({ "threadId": THREAD_ID, "runId": "run-1" }),
        stale,
    );
    insert_effect(
        &engine,
        "leftover-capture",
        EffectKind::CheckpointCapture,
        serde_json::json!({ "threadId": THREAD_ID, "runId": "run-1" }),
        stale,
    );
    let events_before = event_count(&engine);

    let report = engine.recover_on_startup().expect("recover the outbox");
    assert_eq!(report.retired.len(), 1);
    assert_eq!(report.retired[0].effect_id, "leftover-start");
    assert_eq!(report.retired[0].effect_type, "provider-turn.start");
    assert_eq!(report.requeued, vec!["leftover-capture".to_owned()]);
    assert_eq!(report.interrupted_runs, vec!["run-1".to_owned()]);
    assert_eq!(
        event_count(&engine),
        events_before + 3,
        "retired, requeued, and the interrupted run are all recorded"
    );

    let retired = engine
        .storage()
        .read(|connection| projections::find_effect(connection, "leftover-start"))
        .expect("read the retired effect")
        .expect("the effect row exists");
    assert_eq!(retired.status, "failed");
    assert!(retired.completed_at.is_some());

    let requeued = engine
        .storage()
        .read(|connection| projections::find_effect(connection, "leftover-capture"))
        .expect("read the requeued effect")
        .expect("the effect row exists");
    assert_eq!(requeued.status, "pending");

    let turn = engine
        .storage()
        .read(|connection| projections::get_turn(connection, "run-1"))
        .expect("read the turn")
        .expect("the turn row exists");
    assert_eq!(
        turn.status,
        TurnStatus::Failed.as_str(),
        "the run no provider will finish is marked failed"
    );

    assert!(recorder.calls().is_empty(), "recovery runs no effect");

    engine.drain_effects().await.expect("run the requeued work");
    assert_eq!(
        recorder.effect_types(THREAD_ID),
        vec![EffectKind::CheckpointCapture.as_str().to_owned()],
        "the retired provider turn is never replayed"
    );
}

// ---------------------------------------------------------------- properties

proptest! {
    #![proptest_config(ProptestConfig { cases: 12, ..ProptestConfig::default() })]

    #[test]
    fn decisions_stay_idempotent_and_sequences_stay_monotonic(
        deltas in 0_usize..4,
        summary in "[a-z ]{0,12}",
    ) {
        let (engine, _recorder) = engine();
        let mut envelopes = vec![
            command("prop-project", 0, project_create()),
            command("prop-thread", 1, thread_create(THREAD_ID)),
            command("prop-dispatch", 2, turn_dispatch(THREAD_ID, "run-prop")),
            command("prop-start", 3, turn_start(THREAD_ID, "run-prop")),
            command(
                "prop-item",
                4,
                OrchestrationCommand::TurnItemStart {
                    thread_id: THREAD_ID.to_owned(),
                    run_id: "run-prop".to_owned(),
                    turn_item_id: "item-1".to_owned(),
                    item_type: "assistant_message".to_owned(),
                },
            ),
        ];
        for index in 0..deltas {
            envelopes.push(command(
                &format!("prop-delta-{index}"),
                5 + index as i64,
                OrchestrationCommand::TurnItemDelta {
                    thread_id: THREAD_ID.to_owned(),
                    run_id: "run-prop".to_owned(),
                    turn_item_id: "item-1".to_owned(),
                    delta: "x".to_owned(),
                },
            ));
        }
        envelopes.push(command(
            "prop-item-done",
            20,
            OrchestrationCommand::TurnItemComplete {
                thread_id: THREAD_ID.to_owned(),
                run_id: "run-prop".to_owned(),
                turn_item_id: "item-1".to_owned(),
            },
        ));
        envelopes.push(command(
            "prop-complete",
            21,
            turn_complete(THREAD_ID, "run-prop", Some(summary.as_str())),
        ));

        for envelope in &envelopes {
            let outcome = engine.dispatch(envelope).expect("apply the command");
            prop_assert!(!outcome.is_replay(), "first pass must apply {}", envelope.command_id);
        }

        let stored = engine
            .storage()
            .read(|connection| events::replay(connection, &EventQuery::after(0).with_limit(1000)))
            .expect("replay the log");
        prop_assert!(!stored.is_empty());
        prop_assert!(
            stored.windows(2).all(|pair| pair[0].sequence < pair[1].sequence),
            "event sequences must strictly increase"
        );
        let events_after_first = stored.len();

        for envelope in &envelopes {
            let outcome = engine.dispatch(envelope).expect("replay the command");
            prop_assert!(outcome.is_replay(), "second pass must replay {}", envelope.command_id);
            let receipt = engine
                .storage()
                .read(|connection| receipts::find(connection, &envelope.command_id))
                .expect("read the receipt")
                .expect("the receipt exists");
            prop_assert_eq!(receipt.result_sequence, outcome.result_sequence());
        }

        let stored_again = engine
            .storage()
            .read(|connection| events::replay(connection, &EventQuery::after(0).with_limit(1000)))
            .expect("replay the log again");
        prop_assert_eq!(stored_again.len(), events_after_first);
    }

    #[test]
    fn a_client_can_never_forge_a_server_internal_command(
        message in "[A-Za-z0-9][A-Za-z0-9 ]{0,15}",
        request in "[a-z]{1,8}",
    ) {
        let (engine, _recorder) = engine();
        seed_project_and_thread(&engine, THREAD_ID);
        let events_before = event_count(&engine);

        let forged = CommandEnvelope::from_client(
            "forged",
            OrchestrationActor::User,
            later(2),
            OrchestrationCommand::CheckpointRollbackFailed {
                thread_id: THREAD_ID.to_owned(),
                request_id: request.clone(),
                message: message.clone(),
            },
        );
        let error = engine.dispatch(&forged).expect_err("the forgery must be refused");
        prop_assert!(
            matches!(error, OrchestratorError::ServerInternalCommand { .. }),
            "unexpected error: {error}"
        );
        prop_assert_eq!(event_count(&engine), events_before);
        let receipt = engine
            .storage()
            .read(|connection| receipts::find(connection, "forged"))
            .expect("read the receipt");
        prop_assert!(receipt.is_none());

        let accepted = CommandEnvelope::from_server(
            "server",
            later(3),
            OrchestrationCommand::CheckpointRollbackFailed {
                thread_id: THREAD_ID.to_owned(),
                request_id: request,
                message,
            },
        );
        engine.dispatch(&accepted).expect("the server may record it");
        prop_assert_eq!(event_count(&engine), events_before + 1);
    }

    #[test]
    fn a_rejected_transition_never_leaves_a_partial_write(rotation in 0_usize..4) {
        let (engine, _recorder) = engine();
        seed_project_and_thread(&engine, THREAD_ID);
        applied(
            engine
                .dispatch(&command("cmd-dispatch", 2, turn_dispatch(THREAD_ID, "run-1")))
                .expect("dispatch"),
        );

        let candidates: Vec<(&str, OrchestrationCommand)> = vec![
            ("candidate-start", turn_start(THREAD_ID, "run-1")),
            ("candidate-complete", turn_complete(THREAD_ID, "run-1", None)),
            (
                "candidate-interrupt",
                OrchestrationCommand::TurnInterrupt {
                    thread_id: THREAD_ID.to_owned(),
                    run_id: "run-1".to_owned(),
                    reason: None,
                },
            ),
            (
                "candidate-fail",
                OrchestrationCommand::TurnFail {
                    thread_id: THREAD_ID.to_owned(),
                    run_id: "run-1".to_owned(),
                    error: "boom".to_owned(),
                },
            ),
        ];

        let mut applied_count = 0;
        for offset in 0..candidates.len() {
            let (command_id, candidate) = &candidates[(rotation + offset) % candidates.len()];
            let envelope = command(command_id, 10 + offset as i64, candidate.clone());
            match engine.dispatch(&envelope) {
                Ok(outcome) => {
                    prop_assert!(!outcome.is_replay());
                    applied_count += 1;
                }
                Err(OrchestratorError::InvalidTransition { .. }) => {
                    let receipt = engine
                        .storage()
                        .read(|connection| receipts::find(connection, command_id))
                        .expect("read the receipt");
                    prop_assert!(
                        receipt.is_none(),
                        "a rejected command must not leave a receipt"
                    );
                }
                Err(other) => prop_assert!(false, "unexpected error: {other}"),
            }
        }
        prop_assert!(applied_count >= 1, "one lifecycle step must apply");

        let turn = engine
            .storage()
            .read(|connection| projections::get_turn(connection, "run-1"))
            .expect("read the turn")
            .expect("the turn row exists");
        prop_assert!(
            TurnStatus::parse(&turn.status).is_some_and(TurnStatus::is_terminal),
            "the turn ended in a terminal state"
        );
    }
}
