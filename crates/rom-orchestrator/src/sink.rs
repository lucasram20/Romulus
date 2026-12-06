//! The atomic commit seam.
//!
//! One command produces one SQLite transaction containing, in this order: the idempotency receipt,
//! the event log append, the materialized projections, and the outbox effects. Either all of it
//! lands or none of it does. Subscribers are notified only after the transaction has committed, so
//! a client can never see a live update for state the database does not hold.

use parking_lot::Mutex;
use rom_storage::StorageEngine;
use rom_storage::stores::events::NewEvent;
use rom_storage::stores::projections::Effect;
use rom_storage::stores::receipts::CommandReceipt;
use rom_storage::stores::{events, projections, receipts};
use serde_json::Value;

use crate::commands::CommandEnvelope;
use crate::decider::{DecisionOutput, decide};
use crate::effects::EffectRequest;
use crate::error::{OrchestratorError, OrchestratorResult};
use crate::events::{DomainEvent, EventKind, iso8601};
use crate::state::{
    OrchestrationStateView, checkpoint_row, checkpoint_state, project_row, project_state,
    thread_row, thread_state, turn_item_row, turn_item_state, turn_row, turn_state,
};
use crate::stream::{DeltaField, LiveEvent, LiveEventKind, LiveStreamHub};

/// One event as the log stored it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedEvent {
    /// Stable event id.
    pub event_id: String,
    /// Log position the append returned.
    pub sequence: i64,
    /// Concrete event type.
    pub kind: EventKind,
    /// Aggregate the event belongs to.
    pub thread_id: String,
    /// Turn the event belongs to, when one does.
    pub run_id: Option<String>,
}

/// What a successful commit wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedCommit {
    /// Command that was applied.
    pub command_id: String,
    /// Aggregate the receipt keys on.
    pub aggregate_id: String,
    /// Events appended, in decision order.
    pub events: Vec<CommittedEvent>,
    /// Outbox ids enqueued, in decision order.
    pub effects: Vec<String>,
    /// Log position of the last appended event.
    pub result_sequence: i64,
}

/// The outcome of dispatching one command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitOutcome {
    /// The command committed and wrote something.
    Applied(AppliedCommit),
    /// The command id was already recorded, so nothing ran again.
    Replayed(CommandReceipt),
}

impl CommitOutcome {
    /// True when this dispatch wrote nothing.
    #[must_use]
    pub fn is_replay(&self) -> bool {
        matches!(self, Self::Replayed(_))
    }

    /// The receipt describing the result, whichever branch this is.
    #[must_use]
    pub fn receipt(&self) -> Option<&CommandReceipt> {
        match self {
            Self::Applied(_) => None,
            Self::Replayed(receipt) => Some(receipt),
        }
    }

    /// Log position the command's events end at.
    #[must_use]
    pub fn result_sequence(&self) -> i64 {
        match self {
            Self::Applied(commit) => commit.result_sequence,
            Self::Replayed(receipt) => receipt.result_sequence,
        }
    }
}

/// Commits decisions to storage and then to the live stream.
pub struct EventSink {
    storage: StorageEngine,
    stream: LiveStreamHub,
    /// Serializes read-decide-write so a decision always sees the projection it writes against.
    gate: Mutex<()>,
}

impl std::fmt::Debug for EventSink {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EventSink")
            .field("storage", &self.storage)
            .finish_non_exhaustive()
    }
}

impl EventSink {
    /// Builds a sink over `storage` that publishes to `stream`.
    #[must_use]
    pub fn new(storage: StorageEngine, stream: LiveStreamHub) -> Self {
        Self {
            storage,
            stream,
            gate: Mutex::new(()),
        }
    }

    /// The live stream this sink publishes to.
    #[must_use]
    pub fn stream(&self) -> &LiveStreamHub {
        &self.stream
    }

    /// Reads the state a command would decide against.
    ///
    /// # Errors
    ///
    /// Returns [`OrchestratorError::Storage`] when a projection read fails.
    pub fn read_view(
        &self,
        envelope: &CommandEnvelope,
    ) -> OrchestratorResult<OrchestrationStateView> {
        self.load_view(envelope)
    }

    fn load_view(&self, envelope: &CommandEnvelope) -> OrchestratorResult<OrchestrationStateView> {
        self.storage
            .read(|connection| {
                let mut view = OrchestrationStateView {
                    latest_sequence: events::latest_sequence(connection)?,
                    ..OrchestrationStateView::default()
                };
                if let Some(project_id) = envelope.project_scope() {
                    view.project =
                        projections::get_project(connection, project_id)?.map(project_state);
                }
                if let Some(thread_id) = envelope.thread_scope() {
                    if let Some(row) = projections::get_v2_thread(connection, thread_id)? {
                        view.thread = Some(thread_state(row));
                    }
                    view.turns = projections::list_turns(connection, thread_id)?
                        .into_iter()
                        .map(turn_state)
                        .collect();
                    view.turn_items = projections::list_turn_items(connection, thread_id)?
                        .into_iter()
                        .map(turn_item_state)
                        .collect();
                    view.checkpoints = projections::list_checkpoints(connection, thread_id)?
                        .into_iter()
                        .map(checkpoint_state)
                        .collect();
                }
                Ok(view)
            })
            .map_err(OrchestratorError::from)
    }

    /// Decides and commits one command.
    ///
    /// # Errors
    ///
    /// Returns the decide error when the command does not apply, and
    /// [`OrchestratorError::Storage`] when the transaction fails — in which case nothing was
    /// written and no subscriber was notified.
    pub fn commit(&self, envelope: &CommandEnvelope) -> OrchestratorResult<CommitOutcome> {
        let _gate = self.gate.lock();
        if let Some(receipt) = self
            .storage
            .read(|connection| receipts::find(connection, &envelope.command_id))?
        {
            return Ok(CommitOutcome::Replayed(receipt));
        }
        let view = self.load_view(envelope)?;
        let decision = decide(&view, envelope)?;
        self.write(envelope, &decision)
    }

    fn write(
        &self,
        envelope: &CommandEnvelope,
        decision: &DecisionOutput,
    ) -> OrchestratorResult<CommitOutcome> {
        let accepted_at = iso8601(envelope.issued_at);
        let mut payloads = Vec::with_capacity(decision.events.len());
        for event in &decision.events {
            payloads.push(serde_json::to_string(&event.payload).map_err(|source| {
                OrchestratorError::Serialization {
                    operation: "domain event payload",
                    source,
                }
            })?);
        }
        let mut effect_payloads = Vec::with_capacity(decision.effects.len());
        for request in &decision.effects {
            effect_payloads.push(
                serde_json::to_string(&Value::Object(request.payload.clone())).map_err(
                    |source| OrchestratorError::Serialization {
                        operation: "effect payload",
                        source,
                    },
                )?,
            );
        }

        let stored = self.storage.with_write_tx(|connection| {
            if let Some(receipt) = receipts::find(connection, &envelope.command_id)? {
                return Ok(Stored::Replayed(receipt));
            }

            let mut committed = Vec::with_capacity(decision.events.len());
            let mut result_sequence = 0;
            for (index, event) in decision.events.iter().enumerate() {
                let new_event = NewEvent {
                    event_id: &event.event_id,
                    command_id: Some(envelope.command_id.as_str()),
                    thread_id: &event.thread_id,
                    run_id: event.run_id.as_deref(),
                    node_id: event.node_id.as_deref(),
                    provider: event.provider.as_deref(),
                    raw_event_id: None,
                    event_type: event.kind.as_str(),
                    occurred_at: &accepted_at,
                    payload_json: &payloads[index],
                    driver: None,
                    provider_instance_id: None,
                };
                result_sequence = events::append(connection, &new_event)?;
                committed.push(CommittedEvent {
                    event_id: event.event_id.clone(),
                    sequence: result_sequence,
                    kind: event.kind,
                    thread_id: event.thread_id.clone(),
                    run_id: event.run_id.clone(),
                });
            }

            for project in &decision.projections.projects {
                projections::upsert_project(connection, &project_row(project))?;
            }
            for thread in &decision.projections.threads {
                projections::upsert_v2_thread(connection, &thread_row(thread))?;
            }
            for turn in &decision.projections.turns {
                projections::upsert_turn(connection, &turn_row(turn))?;
            }
            for item in &decision.projections.turn_items {
                projections::upsert_turn_item(connection, &turn_item_row(item))?;
            }
            for checkpoint in &decision.projections.checkpoints {
                projections::upsert_checkpoint(connection, &checkpoint_row(checkpoint))?;
            }

            let recorded = receipts::record(
                connection,
                &CommandReceipt {
                    command_id: envelope.command_id.clone(),
                    thread_id: decision.aggregate_id.clone(),
                    command_type: envelope.command_type().to_owned(),
                    accepted_at: accepted_at.clone(),
                    result_sequence,
                    status: "applied".to_owned(),
                    error: None,
                },
            )?;
            if !recorded {
                // The receipt is written inside the same exclusive transaction as the events, so a
                // second row for one command id cannot appear between the check and this insert.
                tracing::warn!(
                    command_id = %envelope.command_id,
                    "command receipt was already recorded"
                );
            }

            let mut enqueued = Vec::with_capacity(decision.effects.len());
            for (index, request) in decision.effects.iter().enumerate() {
                let effect = Effect {
                    effect_id: EffectRequest::effect_id(
                        &accepted_at,
                        &envelope.command_id,
                        index,
                        request.kind,
                    ),
                    command_id: envelope.command_id.clone(),
                    thread_id: decision.aggregate_id.clone(),
                    effect_type: request.kind.as_str().to_owned(),
                    payload_json: effect_payloads[index].clone(),
                    status: "pending".to_owned(),
                    attempt_count: 0,
                    available_at: accepted_at.clone(),
                    lease_owner: None,
                    lease_expires_at: None,
                    created_at: accepted_at.clone(),
                    updated_at: accepted_at.clone(),
                    completed_at: None,
                    last_error: None,
                };
                projections::enqueue_effect(connection, &effect)?;
                enqueued.push(effect.effect_id);
            }

            Ok(Stored::Applied(AppliedCommit {
                command_id: decision.command_id.clone(),
                aggregate_id: decision.aggregate_id.clone(),
                events: committed,
                effects: enqueued,
                result_sequence,
            }))
        })?;

        match stored {
            Stored::Replayed(receipt) => Ok(CommitOutcome::Replayed(receipt)),
            Stored::Applied(commit) => {
                // Only now, after the commit, does the live stream learn about it.
                self.stream.publish(live_events(&decision.events));
                Ok(CommitOutcome::Applied(commit))
            }
        }
    }
}

/// Why a commit produced the outcome it did, inside the transaction.
enum Stored {
    Replayed(CommandReceipt),
    Applied(AppliedCommit),
}

/// Maps decided events onto the shapes subscribers consume.
fn live_events(events: &[DomainEvent]) -> Vec<LiveEvent> {
    events
        .iter()
        .map(|event| {
            let kind = match event.kind {
                EventKind::RunCreated => LiveEventKind::RunStarted,
                EventKind::RunUpdated => {
                    match event.payload.get("status").and_then(Value::as_str) {
                        Some("completed" | "failed" | "interrupted" | "cancelled") => {
                            LiveEventKind::RunCompleted
                        }
                        _ => LiveEventKind::RunUpdated,
                    }
                }
                EventKind::TurnItemStarted => LiveEventKind::ItemStarted,
                EventKind::TurnItemUpdated => {
                    let field = match event.payload.get("type").and_then(Value::as_str) {
                        Some("reasoning") => DeltaField::Thinking,
                        _ => DeltaField::Text,
                    };
                    LiveEventKind::ItemDelta(field)
                }
                EventKind::TurnItemCompleted => LiveEventKind::ItemCompleted,
                EventKind::CheckpointCaptured => LiveEventKind::CheckpointCaptured,
                EventKind::RuntimeRequestUpdated => LiveEventKind::RuntimeRequestUpdated,
                EventKind::NodeCreated | EventKind::NodeUpdated => LiveEventKind::NodeUpdated,
                EventKind::WorkflowRunStarted | EventKind::WorkflowRunStopped => {
                    LiveEventKind::WorkflowRunUpdated
                }
                EventKind::EffectRetired => LiveEventKind::EffectRetired,
                EventKind::EffectRequeued => LiveEventKind::EffectRequeued,
                EventKind::ProjectCreated
                | EventKind::ProjectUpdated
                | EventKind::ProjectArchived
                | EventKind::ProjectPinned
                | EventKind::ThreadCreated
                | EventKind::ThreadForked
                | EventKind::ThreadArchived
                | EventKind::ThreadPinned
                | EventKind::ThreadSettled
                | EventKind::ThreadSnoozed
                | EventKind::ThreadDeleted
                | EventKind::ThreadTitleUpdated
                | EventKind::ThreadContextUsageUpdated
                | EventKind::ThreadActivityUpdated
                | EventKind::CheckpointRollbackRequested
                | EventKind::CheckpointRollbackFailed => LiveEventKind::ThreadUpdated,
            };
            let item_id = event.payload.get("turnItemId").and_then(Value::as_str);
            LiveEvent::new(event.thread_id.clone(), kind, event.payload.clone())
                .with_run(event.run_id.as_deref())
                .with_item(item_id)
        })
        .collect()
}
