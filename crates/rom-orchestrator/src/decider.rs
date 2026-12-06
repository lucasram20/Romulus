//! The pure decision engine.
//!
//! [`decide`] is the whole orchestration policy: it reads an [`OrchestrationStateView`] and a
//! [`CommandEnvelope`] and returns the ordered events, the outbox effects, and the projection rows
//! that command must produce. There is no clock, no database, and no provider call in this module,
//! so the same inputs always produce byte-identical output — which is what lets the sink treat a
//! decision as data.

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};

use crate::commands::{CommandEnvelope, CommandOrigin, OrchestrationCommand};
use crate::effects::{EffectKind, EffectRequest};
use crate::error::{OrchestratorError, OrchestratorResult};
use crate::events::{DomainEvent, EventKind, TurnItemStatus, TurnStatus, iso8601};
use crate::state::{
    CheckpointState, OrchestrationStateView, ProjectState, ProjectionDelta, ThreadState,
    TurnItemState, TurnState,
};

/// What one command decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionOutput {
    /// Command that produced the decision.
    pub command_id: String,
    /// Aggregate the receipt keys on.
    pub aggregate_id: String,
    /// Ordered domain events. Their position is their order in the log.
    pub events: Vec<DomainEvent>,
    /// Outbox effects, in the order they must run on the thread's lane.
    pub effects: Vec<EffectRequest>,
    /// Projection rows to upsert in the same transaction.
    pub projections: ProjectionDelta,
}

/// Decides one command against the state it read.
///
/// # Errors
///
/// Returns [`OrchestratorError::ServerInternalCommand`] when a client-origin envelope carries a
/// server-internal command, and the `NotFound`, `AlreadyExists`, `InvalidTransition`, or
/// `InvalidCommand` variants when the command does not apply to the state it was given.
pub fn decide(
    view: &OrchestrationStateView,
    envelope: &CommandEnvelope,
) -> OrchestratorResult<DecisionOutput> {
    if envelope.command.is_server_internal() && envelope.origin != CommandOrigin::Server {
        return Err(OrchestratorError::ServerInternalCommand {
            command_type: envelope.command_type().to_owned(),
        });
    }
    let mut builder = DecisionBuilder::new(envelope);
    match &envelope.command {
        OrchestrationCommand::ProjectCreate {
            project_id,
            title,
            workspace_root,
        } => create_project(&mut builder, view, project_id, title, workspace_root),
        OrchestrationCommand::ProjectUpdate {
            project_id,
            title,
            default_thread_env_mode,
        } => update_project(
            &mut builder,
            view,
            project_id,
            title.as_deref(),
            default_thread_env_mode.as_deref(),
        ),
        OrchestrationCommand::ProjectArchive {
            project_id,
            archived,
        } => archive_project(&mut builder, view, project_id, *archived),
        OrchestrationCommand::ProjectPin { project_id, pinned } => {
            pin_project(&mut builder, view, project_id, *pinned)
        }
        OrchestrationCommand::ThreadCreate {
            thread_id,
            project_id,
            title,
            provider,
            provider_instance_id,
            runtime_mode,
            interaction_mode,
        } => create_thread(
            &mut builder,
            view,
            ThreadSeed {
                thread_id,
                project_id,
                title,
                provider,
                provider_instance_id: provider_instance_id.as_deref(),
                runtime_mode,
                interaction_mode,
            },
        ),
        OrchestrationCommand::ThreadFork {
            source_thread_id,
            target_thread_id,
            title,
            from_run_id,
        } => fork_thread(
            &mut builder,
            view,
            source_thread_id,
            target_thread_id,
            title.as_deref(),
            from_run_id.as_deref(),
        ),
        OrchestrationCommand::ThreadArchive {
            thread_id,
            archived,
        } => archive_thread(&mut builder, view, thread_id, *archived),
        OrchestrationCommand::ThreadPin { thread_id, pinned } => {
            pin_thread(&mut builder, view, thread_id, *pinned)
        }
        OrchestrationCommand::ThreadSettle { thread_id, settled } => {
            settle_thread(&mut builder, view, thread_id, *settled)
        }
        OrchestrationCommand::ThreadSnooze {
            thread_id,
            snoozed_until,
        } => snooze_thread(&mut builder, view, thread_id, snoozed_until.as_deref()),
        OrchestrationCommand::ThreadDelete { thread_id } => {
            delete_thread(&mut builder, view, thread_id)
        }
        OrchestrationCommand::ThreadTitleUpdate { thread_id, title } => {
            update_thread_title(&mut builder, view, thread_id, title)
        }
        OrchestrationCommand::TurnDispatch {
            thread_id,
            run_id,
            prompt,
            provider,
        } => dispatch_turn(
            &mut builder,
            view,
            TurnSeed {
                thread_id,
                run_id,
                prompt,
                provider: provider.as_deref(),
                queued: false,
            },
        ),
        OrchestrationCommand::TurnQueue {
            thread_id,
            run_id,
            prompt,
        } => dispatch_turn(
            &mut builder,
            view,
            TurnSeed {
                thread_id,
                run_id,
                prompt,
                provider: None,
                queued: true,
            },
        ),
        OrchestrationCommand::TurnStart { thread_id, run_id } => {
            start_turn(&mut builder, view, thread_id, run_id)
        }
        OrchestrationCommand::TurnComplete {
            thread_id,
            run_id,
            summary,
        } => complete_turn(&mut builder, view, thread_id, run_id, summary.as_deref()),
        OrchestrationCommand::TurnFail {
            thread_id,
            run_id,
            error,
        } => fail_turn(&mut builder, view, thread_id, run_id, error),
        OrchestrationCommand::TurnInterrupt {
            thread_id,
            run_id,
            reason,
        } => interrupt_turn(
            &mut builder,
            view,
            thread_id,
            run_id,
            reason.as_deref(),
            false,
        ),
        OrchestrationCommand::TurnForceStop {
            thread_id,
            run_id,
            reason,
        } => interrupt_turn(
            &mut builder,
            view,
            thread_id,
            run_id,
            reason.as_deref(),
            true,
        ),
        OrchestrationCommand::TurnItemStart {
            thread_id,
            run_id,
            turn_item_id,
            item_type,
        } => start_turn_item(
            &mut builder,
            view,
            thread_id,
            run_id,
            turn_item_id,
            item_type,
        ),
        OrchestrationCommand::TurnItemDelta {
            thread_id,
            run_id,
            turn_item_id,
            delta,
        } => append_turn_item_delta(&mut builder, view, thread_id, run_id, turn_item_id, delta),
        OrchestrationCommand::TurnItemComplete {
            thread_id,
            run_id,
            turn_item_id,
        } => complete_turn_item(&mut builder, view, thread_id, run_id, turn_item_id),
        OrchestrationCommand::PermissionRequest {
            thread_id,
            run_id,
            request_id,
            title,
        } => request_permission(&mut builder, view, thread_id, run_id, request_id, title),
        OrchestrationCommand::PermissionRespond {
            thread_id,
            run_id,
            request_id,
            decision,
        } => respond_permission(&mut builder, view, thread_id, run_id, request_id, decision),
        OrchestrationCommand::CheckpointCapture {
            thread_id,
            scope_id,
            checkpoint_id,
            run_id,
        } => capture_checkpoint(
            &mut builder,
            view,
            thread_id,
            scope_id,
            checkpoint_id,
            run_id.as_deref(),
        ),
        OrchestrationCommand::CheckpointRollback {
            thread_id,
            scope_id,
            checkpoint_id,
            restore_files,
        } => rollback_checkpoint(
            &mut builder,
            view,
            thread_id,
            scope_id,
            checkpoint_id,
            *restore_files,
        ),
        OrchestrationCommand::CheckpointRollbackFailed {
            thread_id,
            request_id,
            message,
        } => rollback_failed(&mut builder, view, thread_id, request_id, message),
        OrchestrationCommand::SubagentLaunch {
            parent_thread_id,
            parent_run_id,
            node_id,
            child_thread_id,
            task,
        } => launch_subagent(
            &mut builder,
            view,
            parent_thread_id,
            parent_run_id,
            node_id,
            child_thread_id,
            task,
        ),
        OrchestrationCommand::SubagentComplete {
            parent_thread_id,
            node_id,
            status,
            summary,
        } => complete_subagent(
            &mut builder,
            view,
            parent_thread_id,
            node_id,
            status,
            summary.as_deref(),
        ),
        OrchestrationCommand::SubagentCancel {
            parent_thread_id,
            node_id,
            reason,
        } => cancel_subagent(
            &mut builder,
            view,
            parent_thread_id,
            node_id,
            reason.as_deref(),
        ),
        OrchestrationCommand::WorkflowRunStart {
            thread_id,
            workflow_run_id,
            script,
        } => start_workflow_run(&mut builder, view, thread_id, workflow_run_id, script),
        OrchestrationCommand::WorkflowRunStop {
            thread_id,
            workflow_run_id,
            reason,
        } => stop_workflow_run(
            &mut builder,
            view,
            thread_id,
            workflow_run_id,
            reason.as_deref(),
        ),
    }?;
    Ok(builder.finish())
}

/// Accumulates the parts of a decision, assigning event ids as it goes.
struct DecisionBuilder<'a> {
    envelope: &'a CommandEnvelope,
    occurred_at: DateTime<Utc>,
    events: Vec<DomainEvent>,
    effects: Vec<EffectRequest>,
    projections: ProjectionDelta,
}

impl<'a> DecisionBuilder<'a> {
    fn new(envelope: &'a CommandEnvelope) -> Self {
        Self {
            envelope,
            occurred_at: envelope.issued_at,
            events: Vec::new(),
            effects: Vec::new(),
            projections: ProjectionDelta::default(),
        }
    }

    fn occurred_at_iso(&self) -> String {
        iso8601(self.occurred_at)
    }

    fn event(&mut self, kind: EventKind, thread_id: &str, run_id: Option<&str>, payload: Value) {
        let ordinal = self.events.len();
        self.events.push(DomainEvent {
            event_id: DomainEvent::event_id(&self.envelope.command_id, kind, ordinal),
            thread_id: thread_id.to_owned(),
            run_id: run_id.map(ToOwned::to_owned),
            node_id: None,
            provider: None,
            kind,
            occurred_at: self.occurred_at,
            payload,
        });
    }

    fn effect(&mut self, request: EffectRequest) {
        self.effects.push(request);
    }

    fn finish(self) -> DecisionOutput {
        DecisionOutput {
            command_id: self.envelope.command_id.clone(),
            aggregate_id: self.envelope.aggregate_id().to_owned(),
            events: self.events,
            effects: self.effects,
            projections: self.projections,
        }
    }
}

/// Fields every thread creation carries.
struct ThreadSeed<'a> {
    thread_id: &'a str,
    project_id: &'a str,
    title: &'a str,
    provider: &'a str,
    provider_instance_id: Option<&'a str>,
    runtime_mode: &'a str,
    interaction_mode: &'a str,
}

/// Fields every turn creation carries.
struct TurnSeed<'a> {
    thread_id: &'a str,
    run_id: &'a str,
    prompt: &'a str,
    provider: Option<&'a str>,
    queued: bool,
}

fn object(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in entries {
        map.insert(key.to_owned(), value);
    }
    Value::Object(map)
}

fn text(value: &str) -> Value {
    Value::String(value.to_owned())
}

fn nullable(value: Option<&str>) -> Value {
    value.map_or(Value::Null, text)
}

fn require_non_empty(
    command_type: &'static str,
    field: &'static str,
    value: &str,
) -> OrchestratorResult<()> {
    if value.trim().is_empty() {
        return Err(OrchestratorError::InvalidCommand {
            command_type: command_type.to_owned(),
            detail: format!("{field} must not be empty"),
        });
    }
    Ok(())
}

fn project_or_err<'a>(
    view: &'a OrchestrationStateView,
    project_id: &str,
) -> OrchestratorResult<&'a ProjectState> {
    view.project_state()
        .ok_or_else(|| OrchestratorError::NotFound {
            entity: "project",
            id: project_id.to_owned(),
        })
}

fn thread_or_err<'a>(
    view: &'a OrchestrationStateView,
    thread_id: &str,
) -> OrchestratorResult<&'a ThreadState> {
    view.thread_state()
        .ok_or_else(|| OrchestratorError::NotFound {
            entity: "thread",
            id: thread_id.to_owned(),
        })
}

fn live_thread<'a>(
    view: &'a OrchestrationStateView,
    thread_id: &str,
    command_type: &str,
) -> OrchestratorResult<&'a ThreadState> {
    let thread = thread_or_err(view, thread_id)?;
    if thread.deleted_at.is_some() {
        return Err(OrchestratorError::ThreadDeleted {
            thread_id: thread_id.to_owned(),
            command_type: command_type.to_owned(),
        });
    }
    Ok(thread)
}

fn turn_or_err<'a>(
    view: &'a OrchestrationStateView,
    run_id: &str,
) -> OrchestratorResult<&'a TurnState> {
    view.turn(run_id)
        .ok_or_else(|| OrchestratorError::NotFound {
            entity: "run",
            id: run_id.to_owned(),
        })
}

fn turn_item_or_err<'a>(
    view: &'a OrchestrationStateView,
    turn_item_id: &str,
) -> OrchestratorResult<&'a TurnItemState> {
    view.turn_item(turn_item_id)
        .ok_or_else(|| OrchestratorError::NotFound {
            entity: "turn-item",
            id: turn_item_id.to_owned(),
        })
}

fn require_transition(
    entity: &'static str,
    id: &str,
    from: TurnStatus,
    to: TurnStatus,
) -> OrchestratorResult<()> {
    if !from.can_transition_to(to) {
        return Err(OrchestratorError::InvalidTransition {
            entity,
            id: id.to_owned(),
            from: from.as_str().to_owned(),
            to: to.as_str().to_owned(),
        });
    }
    Ok(())
}

// ---------------------------------------------------------------- projects

fn create_project(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    project_id: &str,
    title: &str,
    workspace_root: &str,
) -> OrchestratorResult<()> {
    if view.project_state().is_some() {
        return Err(OrchestratorError::AlreadyExists {
            entity: "project",
            id: project_id.to_owned(),
        });
    }
    require_non_empty("project.create", "title", title)?;
    require_non_empty("project.create", "workspaceRoot", workspace_root)?;
    let now = builder.occurred_at_iso();
    builder.event(
        EventKind::ProjectCreated,
        project_id,
        None,
        object([
            ("projectId", text(project_id)),
            ("title", text(title)),
            ("workspaceRoot", text(workspace_root)),
        ]),
    );
    builder.projections.projects.push(ProjectState {
        project_id: project_id.to_owned(),
        title: title.to_owned(),
        workspace_root: workspace_root.to_owned(),
        created_at: now.clone(),
        updated_at: now,
        scripts_json: "[]".to_owned(),
        tracked_folders_json: "[]".to_owned(),
        has_custom_title: true,
        ..ProjectState::default()
    });
    Ok(())
}

fn update_project(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    project_id: &str,
    title: Option<&str>,
    default_thread_env_mode: Option<&str>,
) -> OrchestratorResult<()> {
    let current = project_or_err(view, project_id)?;
    if let Some(title) = title {
        require_non_empty("project.update", "title", title)?;
    }
    let mut next = current.clone();
    if let Some(title) = title {
        next.title = title.to_owned();
    }
    if let Some(mode) = default_thread_env_mode {
        next.default_thread_env_mode = Some(mode.to_owned());
    }
    next.updated_at = builder.occurred_at_iso();
    builder.event(
        EventKind::ProjectUpdated,
        project_id,
        None,
        object([
            ("projectId", text(project_id)),
            ("title", text(&next.title)),
            (
                "defaultThreadEnvMode",
                nullable(next.default_thread_env_mode.as_deref()),
            ),
        ]),
    );
    builder.projections.projects.push(next);
    Ok(())
}

fn archive_project(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    project_id: &str,
    archived: bool,
) -> OrchestratorResult<()> {
    let current = project_or_err(view, project_id)?;
    let now = builder.occurred_at_iso();
    let mut next = current.clone();
    next.archived_at = if archived { Some(now.clone()) } else { None };
    next.updated_at = now;
    builder.event(
        EventKind::ProjectArchived,
        project_id,
        None,
        object([
            ("projectId", text(project_id)),
            ("archived", Value::Bool(archived)),
            ("archivedAt", nullable(next.archived_at.as_deref())),
        ]),
    );
    builder.projections.projects.push(next);
    Ok(())
}

fn pin_project(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    project_id: &str,
    pinned: bool,
) -> OrchestratorResult<()> {
    let current = project_or_err(view, project_id)?;
    let now = builder.occurred_at_iso();
    let mut next = current.clone();
    next.pinned_at = if pinned { Some(now.clone()) } else { None };
    next.updated_at = now;
    builder.event(
        EventKind::ProjectPinned,
        project_id,
        None,
        object([
            ("projectId", text(project_id)),
            ("pinned", Value::Bool(pinned)),
            ("pinnedAt", nullable(next.pinned_at.as_deref())),
        ]),
    );
    builder.projections.projects.push(next);
    Ok(())
}

// ---------------------------------------------------------------- threads

fn create_thread(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    seed: ThreadSeed<'_>,
) -> OrchestratorResult<()> {
    let project = project_or_err(view, seed.project_id)?;
    if !project.is_live() {
        return Err(OrchestratorError::InvalidTransition {
            entity: "project",
            id: seed.project_id.to_owned(),
            from: "archived".to_owned(),
            to: "thread.create".to_owned(),
        });
    }
    if view.thread_state().is_some() {
        return Err(OrchestratorError::AlreadyExists {
            entity: "thread",
            id: seed.thread_id.to_owned(),
        });
    }
    require_non_empty("thread.create", "title", seed.title)?;
    require_non_empty("thread.create", "provider", seed.provider)?;
    let now = builder.occurred_at_iso();
    builder.event(
        EventKind::ThreadCreated,
        seed.thread_id,
        None,
        object([
            ("threadId", text(seed.thread_id)),
            ("projectId", text(seed.project_id)),
            ("title", text(seed.title)),
            ("provider", text(seed.provider)),
        ]),
    );
    builder.effect(
        EffectRequest::new(EffectKind::WorktreeCreate)
            .with("threadId", seed.thread_id)
            .with("projectId", seed.project_id),
    );
    builder.projections.threads.push(ThreadState {
        thread_id: seed.thread_id.to_owned(),
        project_id: seed.project_id.to_owned(),
        title: seed.title.to_owned(),
        provider: seed.provider.to_owned(),
        provider_instance_id: seed.provider_instance_id.map(ToOwned::to_owned),
        runtime_mode: seed.runtime_mode.to_owned(),
        interaction_mode: seed.interaction_mode.to_owned(),
        created_at: now.clone(),
        updated_at: now,
        ..ThreadState::default()
    });
    Ok(())
}

fn fork_thread(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    source_thread_id: &str,
    target_thread_id: &str,
    title: Option<&str>,
    from_run_id: Option<&str>,
) -> OrchestratorResult<()> {
    let source = live_thread(view, source_thread_id, "thread.fork")?;
    if source_thread_id == target_thread_id {
        return Err(OrchestratorError::InvalidCommand {
            command_type: "thread.fork".to_owned(),
            detail: "a thread cannot fork into itself".to_owned(),
        });
    }
    if let Some(run_id) = from_run_id {
        turn_or_err(view, run_id)?;
    }
    let now = builder.occurred_at_iso();
    let title = title.unwrap_or(&source.title);
    let mut fork_run_ids = source.fork_run_ids.clone();
    if let Some(run_id) = from_run_id
        && !fork_run_ids.iter().any(|known| known == run_id)
    {
        fork_run_ids.push(run_id.to_owned());
    }
    builder.event(
        EventKind::ThreadForked,
        target_thread_id,
        from_run_id,
        object([
            ("sourceThreadId", text(source_thread_id)),
            ("targetThreadId", text(target_thread_id)),
            ("fromRunId", nullable(from_run_id)),
        ]),
    );
    builder.effect(
        EffectRequest::new(EffectKind::WorktreeCreate)
            .with("threadId", target_thread_id)
            .with("projectId", source.project_id.as_str()),
    );
    builder.projections.threads.push(ThreadState {
        thread_id: target_thread_id.to_owned(),
        project_id: source.project_id.clone(),
        title: title.to_owned(),
        provider: source.provider.clone(),
        provider_instance_id: source.provider_instance_id.clone(),
        runtime_mode: source.runtime_mode.clone(),
        interaction_mode: source.interaction_mode.clone(),
        created_at: now.clone(),
        updated_at: now,
        fork_run_ids,
        ..ThreadState::default()
    });
    Ok(())
}

fn archive_thread(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    archived: bool,
) -> OrchestratorResult<()> {
    let current = thread_or_err(view, thread_id)?;
    if current.deleted_at.is_some() {
        return Err(OrchestratorError::ThreadDeleted {
            thread_id: thread_id.to_owned(),
            command_type: "thread.archive".to_owned(),
        });
    }
    let now = builder.occurred_at_iso();
    let mut next = current.clone();
    next.archived_at = if archived { Some(now.clone()) } else { None };
    next.updated_at = now;
    builder.event(
        EventKind::ThreadArchived,
        thread_id,
        None,
        object([
            ("threadId", text(thread_id)),
            ("archived", Value::Bool(archived)),
            ("archivedAt", nullable(next.archived_at.as_deref())),
        ]),
    );
    builder.projections.threads.push(next);
    Ok(())
}

fn pin_thread(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    pinned: bool,
) -> OrchestratorResult<()> {
    let current = live_thread(view, thread_id, "thread.pin")?;
    let now = builder.occurred_at_iso();
    let mut next = current.clone();
    next.pinned_at = if pinned { Some(now.clone()) } else { None };
    next.updated_at = now;
    builder.event(
        EventKind::ThreadPinned,
        thread_id,
        None,
        object([
            ("threadId", text(thread_id)),
            ("pinned", Value::Bool(pinned)),
            ("pinnedAt", nullable(next.pinned_at.as_deref())),
        ]),
    );
    builder.projections.threads.push(next);
    Ok(())
}

fn settle_thread(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    settled: bool,
) -> OrchestratorResult<()> {
    let current = live_thread(view, thread_id, "thread.settle")?;
    let now = builder.occurred_at_iso();
    let mut next = current.clone();
    next.settled_at = if settled { Some(now.clone()) } else { None };
    next.updated_at = now;
    builder.event(
        EventKind::ThreadSettled,
        thread_id,
        None,
        object([
            ("threadId", text(thread_id)),
            ("settled", Value::Bool(settled)),
            ("settledAt", nullable(next.settled_at.as_deref())),
        ]),
    );
    if settled {
        builder.effect(
            EffectRequest::new(EffectKind::ThreadSettleScripts).with("threadId", thread_id),
        );
    }
    builder.projections.threads.push(next);
    Ok(())
}

fn snooze_thread(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    snoozed_until: Option<&str>,
) -> OrchestratorResult<()> {
    let current = live_thread(view, thread_id, "thread.snooze")?;
    let mut next = current.clone();
    next.snoozed_until = snoozed_until.map(ToOwned::to_owned);
    next.updated_at = builder.occurred_at_iso();
    builder.event(
        EventKind::ThreadSnoozed,
        thread_id,
        None,
        object([
            ("threadId", text(thread_id)),
            ("snoozedUntil", nullable(snoozed_until)),
        ]),
    );
    builder.projections.threads.push(next);
    Ok(())
}

fn delete_thread(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
) -> OrchestratorResult<()> {
    let current = thread_or_err(view, thread_id)?;
    if current.deleted_at.is_some() {
        return Err(OrchestratorError::InvalidTransition {
            entity: "thread",
            id: thread_id.to_owned(),
            from: "deleted".to_owned(),
            to: "deleted".to_owned(),
        });
    }
    let now = builder.occurred_at_iso();
    let mut next = current.clone();
    next.deleted_at = Some(now.clone());
    next.updated_at = now.clone();
    builder.event(
        EventKind::ThreadDeleted,
        thread_id,
        None,
        object([("threadId", text(thread_id)), ("deletedAt", text(&now))]),
    );
    builder.effect(EffectRequest::new(EffectKind::ThreadContentPurge).with("threadId", thread_id));
    builder.projections.threads.push(next);
    Ok(())
}

fn update_thread_title(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    title: &str,
) -> OrchestratorResult<()> {
    let current = live_thread(view, thread_id, "thread.title.update")?;
    require_non_empty("thread.title.update", "title", title)?;
    let mut next = current.clone();
    next.title = title.to_owned();
    next.updated_at = builder.occurred_at_iso();
    builder.event(
        EventKind::ThreadTitleUpdated,
        thread_id,
        None,
        object([("threadId", text(thread_id)), ("title", text(title))]),
    );
    builder.projections.threads.push(next);
    Ok(())
}

// ---------------------------------------------------------------- turns

fn dispatch_turn(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    seed: TurnSeed<'_>,
) -> OrchestratorResult<()> {
    let thread = live_thread(view, seed.thread_id, builder.envelope.command_type())?;
    if view.turn(seed.run_id).is_some() {
        return Err(OrchestratorError::AlreadyExists {
            entity: "run",
            id: seed.run_id.to_owned(),
        });
    }
    require_non_empty(builder.envelope.command_type(), "prompt", seed.prompt)?;
    let busy = view.active_turn().is_some();
    let status = if seed.queued || busy {
        TurnStatus::Queued
    } else {
        TurnStatus::Preparing
    };
    let ordinal = view.next_run_ordinal();
    let provider = seed.provider.unwrap_or(thread.provider.as_str()).to_owned();
    builder.event(
        EventKind::RunCreated,
        seed.thread_id,
        Some(seed.run_id),
        object([
            ("runId", text(seed.run_id)),
            ("threadId", text(seed.thread_id)),
            ("ordinal", Value::from(ordinal)),
            ("status", text(status.as_str())),
            ("prompt", text(seed.prompt)),
        ]),
    );
    builder.effect(
        EffectRequest::new(EffectKind::ProviderTurnStart)
            .with("threadId", seed.thread_id)
            .with("runId", seed.run_id),
    );
    builder.projections.turns.push(TurnState {
        run_id: seed.run_id.to_owned(),
        thread_id: seed.thread_id.to_owned(),
        ordinal,
        provider,
        provider_instance_id: thread.provider_instance_id.clone(),
        status,
        requested_at: builder.occurred_at_iso(),
        prompt: Some(seed.prompt.to_owned()),
        ..TurnState::default()
    });
    Ok(())
}

fn start_turn(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    run_id: &str,
) -> OrchestratorResult<()> {
    live_thread(view, thread_id, "turn.start")?;
    let current = turn_or_err(view, run_id)?;
    require_transition("run", run_id, current.status, TurnStatus::Running)?;
    let mut next = current.clone();
    next.status = TurnStatus::Running;
    builder.event(
        EventKind::RunUpdated,
        thread_id,
        Some(run_id),
        object([
            ("runId", text(run_id)),
            ("status", text(TurnStatus::Running.as_str())),
        ]),
    );
    builder.projections.turns.push(next);
    Ok(())
}

fn complete_turn(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    run_id: &str,
    summary: Option<&str>,
) -> OrchestratorResult<()> {
    live_thread(view, thread_id, "turn.complete")?;
    let current = turn_or_err(view, run_id)?;
    require_transition("run", run_id, current.status, TurnStatus::Completed)?;
    let now = builder.occurred_at_iso();
    let mut next = current.clone();
    next.status = TurnStatus::Completed;
    next.completed_at = Some(now);
    next.summary = summary.map(ToOwned::to_owned);
    builder.event(
        EventKind::RunUpdated,
        thread_id,
        Some(run_id),
        object([
            ("runId", text(run_id)),
            ("status", text(TurnStatus::Completed.as_str())),
            ("summary", nullable(summary)),
        ]),
    );
    builder.effect(
        EffectRequest::new(EffectKind::CheckpointCapture)
            .with("threadId", thread_id)
            .with("runId", run_id)
            .with("phase", "turn-end"),
    );
    builder.effect(EffectRequest::new(EffectKind::PullRequestSync).with("threadId", thread_id));
    builder.projections.turns.push(next);
    Ok(())
}

fn fail_turn(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    run_id: &str,
    error: &str,
) -> OrchestratorResult<()> {
    live_thread(view, thread_id, "turn.fail")?;
    let current = turn_or_err(view, run_id)?;
    require_transition("run", run_id, current.status, TurnStatus::Failed)?;
    require_non_empty("turn.fail", "error", error)?;
    let now = builder.occurred_at_iso();
    let mut next = current.clone();
    next.status = TurnStatus::Failed;
    next.completed_at = Some(now);
    builder.event(
        EventKind::RunUpdated,
        thread_id,
        Some(run_id),
        object([
            ("runId", text(run_id)),
            ("status", text(TurnStatus::Failed.as_str())),
            ("error", text(error)),
        ]),
    );
    builder.effect(
        EffectRequest::new(EffectKind::CheckpointCapture)
            .with("threadId", thread_id)
            .with("runId", run_id)
            .with("phase", "turn-end"),
    );
    builder.projections.turns.push(next);
    Ok(())
}

fn interrupt_turn(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    run_id: &str,
    reason: Option<&str>,
    forced: bool,
) -> OrchestratorResult<()> {
    let command_type = if forced {
        "turn.force-stop"
    } else {
        "turn.interrupt"
    };
    live_thread(view, thread_id, command_type)?;
    let current = turn_or_err(view, run_id)?;
    require_transition("run", run_id, current.status, TurnStatus::Interrupted)?;
    let now = builder.occurred_at_iso();
    let mut next = current.clone();
    next.status = TurnStatus::Interrupted;
    next.completed_at = Some(now);
    builder.event(
        EventKind::RunUpdated,
        thread_id,
        Some(run_id),
        object([
            ("runId", text(run_id)),
            ("status", text(TurnStatus::Interrupted.as_str())),
            ("reason", nullable(reason)),
            ("forced", Value::Bool(forced)),
        ]),
    );
    builder.effect(
        EffectRequest::new(EffectKind::ProviderTurnInterrupt)
            .with("threadId", thread_id)
            .with("runId", run_id),
    );
    if forced {
        builder.effect(
            EffectRequest::new(EffectKind::CheckpointCapture)
                .with("threadId", thread_id)
                .with("runId", run_id)
                .with("phase", "force-stop"),
        );
    }
    builder.projections.turns.push(next);
    Ok(())
}

fn start_turn_item(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    run_id: &str,
    turn_item_id: &str,
    item_type: &str,
) -> OrchestratorResult<()> {
    live_thread(view, thread_id, "turn-item.start")?;
    turn_or_err(view, run_id)?;
    if view.turn_item(turn_item_id).is_some() {
        return Err(OrchestratorError::AlreadyExists {
            entity: "turn-item",
            id: turn_item_id.to_owned(),
        });
    }
    require_non_empty("turn-item.start", "type", item_type)?;
    let ordinal = view.next_item_ordinal();
    builder.event(
        EventKind::TurnItemStarted,
        thread_id,
        Some(run_id),
        object([
            ("turnItemId", text(turn_item_id)),
            ("runId", text(run_id)),
            ("type", text(item_type)),
            ("ordinal", Value::from(ordinal)),
        ]),
    );
    builder.projections.turn_items.push(TurnItemState {
        turn_item_id: turn_item_id.to_owned(),
        thread_id: thread_id.to_owned(),
        run_id: Some(run_id.to_owned()),
        item_type: item_type.to_owned(),
        ordinal,
        status: TurnItemStatus::Running,
        updated_at: builder.occurred_at_iso(),
        ..TurnItemState::default()
    });
    Ok(())
}

fn append_turn_item_delta(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    run_id: &str,
    turn_item_id: &str,
    delta: &str,
) -> OrchestratorResult<()> {
    live_thread(view, thread_id, "turn-item.delta")?;
    turn_or_err(view, run_id)?;
    let current = turn_item_or_err(view, turn_item_id)?;
    if current.status.is_terminal() {
        return Err(OrchestratorError::InvalidTransition {
            entity: "turn-item",
            id: turn_item_id.to_owned(),
            from: current.status.as_str().to_owned(),
            to: "running".to_owned(),
        });
    }
    let mut next = current.clone();
    next.text.push_str(delta);
    next.updated_at = builder.occurred_at_iso();
    builder.event(
        EventKind::TurnItemUpdated,
        thread_id,
        Some(run_id),
        object([
            ("turnItemId", text(turn_item_id)),
            ("runId", text(run_id)),
            ("type", text(&next.item_type)),
            ("textDelta", text(delta)),
            ("textLength", Value::from(next.text.chars().count() as u64)),
        ]),
    );
    builder.projections.turn_items.push(next);
    Ok(())
}

fn complete_turn_item(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    run_id: &str,
    turn_item_id: &str,
) -> OrchestratorResult<()> {
    live_thread(view, thread_id, "turn-item.complete")?;
    turn_or_err(view, run_id)?;
    let current = turn_item_or_err(view, turn_item_id)?;
    if current.status.is_terminal() {
        return Err(OrchestratorError::InvalidTransition {
            entity: "turn-item",
            id: turn_item_id.to_owned(),
            from: current.status.as_str().to_owned(),
            to: TurnItemStatus::Completed.as_str().to_owned(),
        });
    }
    let mut next = current.clone();
    next.status = TurnItemStatus::Completed;
    next.updated_at = builder.occurred_at_iso();
    builder.event(
        EventKind::TurnItemCompleted,
        thread_id,
        Some(run_id),
        object([
            ("turnItemId", text(turn_item_id)),
            ("status", text(TurnItemStatus::Completed.as_str())),
        ]),
    );
    builder.projections.turn_items.push(next);
    Ok(())
}

// ---------------------------------------------------------------- approvals

fn request_permission(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    run_id: &str,
    request_id: &str,
    title: &str,
) -> OrchestratorResult<()> {
    live_thread(view, thread_id, "permission.request")?;
    let turn = turn_or_err(view, run_id)?;
    require_non_empty("permission.request", "title", title)?;
    if turn.status.is_terminal() {
        return Err(OrchestratorError::InvalidTransition {
            entity: "run",
            id: run_id.to_owned(),
            from: turn.status.as_str().to_owned(),
            to: "permission.request".to_owned(),
        });
    }
    builder.event(
        EventKind::RuntimeRequestUpdated,
        thread_id,
        Some(run_id),
        object([
            ("requestId", text(request_id)),
            ("runId", text(run_id)),
            ("status", text("waiting")),
            ("title", text(title)),
        ]),
    );
    builder.effect(
        EffectRequest::new(EffectKind::NotificationPublish)
            .with("threadId", thread_id)
            .with("requestId", request_id),
    );
    Ok(())
}

fn respond_permission(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    run_id: &str,
    request_id: &str,
    decision: &str,
) -> OrchestratorResult<()> {
    live_thread(view, thread_id, "permission.respond")?;
    turn_or_err(view, run_id)?;
    if !matches!(decision, "approve" | "approve_for_session" | "deny") {
        return Err(OrchestratorError::InvalidCommand {
            command_type: "permission.respond".to_owned(),
            detail: format!("unknown decision {decision}"),
        });
    }
    builder.event(
        EventKind::RuntimeRequestUpdated,
        thread_id,
        Some(run_id),
        object([
            ("requestId", text(request_id)),
            ("runId", text(run_id)),
            ("status", text("resolved")),
            ("decision", text(decision)),
        ]),
    );
    builder.effect(
        EffectRequest::new(EffectKind::ProviderRuntimeRespond)
            .with("threadId", thread_id)
            .with("runId", run_id)
            .with("requestId", request_id)
            .with("decision", decision),
    );
    Ok(())
}

// ---------------------------------------------------------------- checkpoints

fn capture_checkpoint(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    scope_id: &str,
    checkpoint_id: &str,
    run_id: Option<&str>,
) -> OrchestratorResult<()> {
    live_thread(view, thread_id, "checkpoint.capture")?;
    if view.checkpoint(checkpoint_id).is_some() {
        return Err(OrchestratorError::AlreadyExists {
            entity: "checkpoint",
            id: checkpoint_id.to_owned(),
        });
    }
    if let Some(run_id) = run_id {
        turn_or_err(view, run_id)?;
    }
    let now = builder.occurred_at_iso();
    let ordinal = view.next_checkpoint_ordinal(scope_id);
    builder.event(
        EventKind::CheckpointCaptured,
        thread_id,
        run_id,
        object([
            ("checkpointId", text(checkpoint_id)),
            ("scopeId", text(scope_id)),
            ("runId", nullable(run_id)),
            ("ordinalWithinScope", Value::from(ordinal)),
        ]),
    );
    builder.projections.checkpoints.push(CheckpointState {
        checkpoint_id: checkpoint_id.to_owned(),
        thread_id: thread_id.to_owned(),
        scope_id: scope_id.to_owned(),
        run_id: run_id.map(ToOwned::to_owned),
        node_id: "root".to_owned(),
        ordinal_within_scope: ordinal,
        status: "captured".to_owned(),
        captured_at: now,
        payload: Value::Object(Map::new()),
    });
    Ok(())
}

fn rollback_checkpoint(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    scope_id: &str,
    checkpoint_id: &str,
    restore_files: bool,
) -> OrchestratorResult<()> {
    live_thread(view, thread_id, "checkpoint.rollback")?;
    let checkpoint = view
        .checkpoint(checkpoint_id)
        .ok_or_else(|| OrchestratorError::NotFound {
            entity: "checkpoint",
            id: checkpoint_id.to_owned(),
        })?;
    if checkpoint.scope_id != scope_id {
        return Err(OrchestratorError::InvalidCommand {
            command_type: "checkpoint.rollback".to_owned(),
            detail: format!(
                "checkpoint {checkpoint_id} belongs to scope {}",
                checkpoint.scope_id
            ),
        });
    }
    // A rollback lines up behind the turn-end capture: reverting mid-turn would fight the provider
    // and the workspace at the same time.
    if let Some(active) = view.active_turn() {
        return Err(OrchestratorError::InvalidTransition {
            entity: "thread",
            id: thread_id.to_owned(),
            from: active.status.as_str().to_owned(),
            to: "checkpoint.rollback".to_owned(),
        });
    }
    builder.event(
        EventKind::CheckpointRollbackRequested,
        thread_id,
        checkpoint.run_id.as_deref(),
        object([
            ("checkpointId", text(checkpoint_id)),
            ("scopeId", text(scope_id)),
            ("restoreFiles", Value::Bool(restore_files)),
        ]),
    );
    // The conversation goes first: if the provider cannot roll back, the files must stay untouched.
    builder.effect(
        EffectRequest::new(EffectKind::ProviderThreadRollback)
            .with("threadId", thread_id)
            .with("checkpointId", checkpoint_id)
            .with("scopeId", scope_id),
    );
    if restore_files {
        builder.effect(
            EffectRequest::new(EffectKind::CheckpointRestore)
                .with("threadId", thread_id)
                .with("checkpointId", checkpoint_id),
        );
    }
    Ok(())
}

fn rollback_failed(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    request_id: &str,
    message: &str,
) -> OrchestratorResult<()> {
    thread_or_err(view, thread_id)?;
    require_non_empty("checkpoint.rollback.fail", "message", message)?;
    builder.event(
        EventKind::CheckpointRollbackFailed,
        thread_id,
        None,
        object([("requestId", text(request_id)), ("message", text(message))]),
    );
    Ok(())
}

// ---------------------------------------------------------------- subagents

fn launch_subagent(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    parent_thread_id: &str,
    parent_run_id: &str,
    node_id: &str,
    child_thread_id: &str,
    task: &str,
) -> OrchestratorResult<()> {
    live_thread(view, parent_thread_id, "subagent.launch")?;
    let parent = turn_or_err(view, parent_run_id)?;
    if parent.status.is_terminal() {
        return Err(OrchestratorError::InvalidTransition {
            entity: "run",
            id: parent_run_id.to_owned(),
            from: parent.status.as_str().to_owned(),
            to: "subagent.launch".to_owned(),
        });
    }
    require_non_empty("subagent.launch", "task", task)?;
    builder.event(
        EventKind::NodeCreated,
        parent_thread_id,
        Some(parent_run_id),
        object([
            ("nodeId", text(node_id)),
            ("runId", text(parent_run_id)),
            ("childThreadId", text(child_thread_id)),
            ("task", text(task)),
            ("status", text("running")),
        ]),
    );
    builder.effect(
        EffectRequest::new(EffectKind::SubagentLaunch)
            .with("parentThreadId", parent_thread_id)
            .with("parentRunId", parent_run_id)
            .with("nodeId", node_id)
            .with("childThreadId", child_thread_id),
    );
    Ok(())
}

fn complete_subagent(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    parent_thread_id: &str,
    node_id: &str,
    status: &str,
    summary: Option<&str>,
) -> OrchestratorResult<()> {
    live_thread(view, parent_thread_id, "subagent.complete")?;
    if !matches!(status, "completed" | "failed" | "cancelled") {
        return Err(OrchestratorError::InvalidCommand {
            command_type: "subagent.complete".to_owned(),
            detail: format!("unknown subagent status {status}"),
        });
    }
    builder.event(
        EventKind::NodeUpdated,
        parent_thread_id,
        None,
        object([
            ("nodeId", text(node_id)),
            ("status", text(status)),
            ("summary", nullable(summary)),
        ]),
    );
    builder.effect(
        EffectRequest::new(EffectKind::DelegatedTaskDeliver)
            .with("parentThreadId", parent_thread_id)
            .with("nodeId", node_id),
    );
    Ok(())
}

fn cancel_subagent(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    parent_thread_id: &str,
    node_id: &str,
    reason: Option<&str>,
) -> OrchestratorResult<()> {
    live_thread(view, parent_thread_id, "subagent.cancel")?;
    builder.event(
        EventKind::NodeUpdated,
        parent_thread_id,
        None,
        object([
            ("nodeId", text(node_id)),
            ("status", text("cancelled")),
            ("reason", nullable(reason)),
        ]),
    );
    builder.effect(
        EffectRequest::new(EffectKind::DelegatedTasksStop)
            .with("parentThreadId", parent_thread_id)
            .with("nodeId", node_id),
    );
    Ok(())
}

// ---------------------------------------------------------------- workflows

fn start_workflow_run(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    workflow_run_id: &str,
    script: &str,
) -> OrchestratorResult<()> {
    live_thread(view, thread_id, "workflow.run.start")?;
    require_non_empty("workflow.run.start", "script", script)?;
    builder.event(
        EventKind::WorkflowRunStarted,
        thread_id,
        None,
        object([
            ("workflowRunId", text(workflow_run_id)),
            ("script", text(script)),
        ]),
    );
    builder.effect(
        EffectRequest::new(EffectKind::WorkflowScriptRun)
            .with("threadId", thread_id)
            .with("workflowRunId", workflow_run_id),
    );
    Ok(())
}

fn stop_workflow_run(
    builder: &mut DecisionBuilder<'_>,
    view: &OrchestrationStateView,
    thread_id: &str,
    workflow_run_id: &str,
    reason: Option<&str>,
) -> OrchestratorResult<()> {
    live_thread(view, thread_id, "workflow.run.stop")?;
    builder.event(
        EventKind::WorkflowRunStopped,
        thread_id,
        None,
        object([
            ("workflowRunId", text(workflow_run_id)),
            ("reason", nullable(reason)),
        ]),
    );
    builder.effect(
        EffectRequest::new(EffectKind::WorkflowScriptStop)
            .with("threadId", thread_id)
            .with("workflowRunId", workflow_run_id),
    );
    Ok(())
}

/// Error message surfaced when file restore cannot proceed on a shared workspace.
pub const SHARED_WORKSPACE_RESTORE_MESSAGE: &str = "File restore requires an isolated worktree. This workspace may contain changes from another thread or a side chat. Rewind the conversation without restoring files instead, or delete side chats you no longer need.";

/// Returns `true` for terminal subagent statuses safe to ignore during checkpoint file restore.
///
/// `failed` is intentionally excluded because errored sessions may still leave unsettled work
/// writing into the worktree.
#[must_use]
pub fn is_stopped_subagent_status(status: &str) -> bool {
    matches!(status, "completed" | "interrupted" | "cancelled")
}

/// Peer thread/subagent sharing a workspace checked before restoring checkpoint files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentRestorePeer {
    pub thread_id: String,
    pub worktree_path: Option<String>,
    pub thread_status: String,
    pub active_run_id: Option<String>,
    pub is_native_subagent: bool,
    pub has_runs: bool,
    pub task_status: Option<String>,
    pub has_unsettled_work: bool,
}

/// Returns `true` when checkpoint file restore is safe for `target_worktree_path`.
///
/// Stopped/completed subagents (`completed`, `interrupted`, `cancelled`) with no active run
/// and no unsettled work no longer block checkpoint file restore, while running, failed, or
/// unrelated sibling threads sharing the same worktree continue to block restore.
#[must_use]
pub fn is_checkpoint_restore_isolated(
    target_worktree_path: Option<&str>,
    peers: &[SubagentRestorePeer],
) -> bool {
    let Some(worktree_path) = target_worktree_path.filter(|path| !path.trim().is_empty()) else {
        return false;
    };
    for peer in peers {
        if peer.worktree_path.as_deref() != Some(worktree_path) {
            continue;
        }
        if peer.active_run_id.is_some() || peer.has_unsettled_work {
            return false;
        }
        let thread_stopped = is_stopped_subagent_status(&peer.thread_status)
            || (peer.is_native_subagent && peer.thread_status == "idle" && !peer.has_runs);
        let task_stopped = peer
            .task_status
            .as_deref()
            .is_some_and(is_stopped_subagent_status);
        if !(thread_stopped && task_stopped) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subagent_peer(thread_status: &str, task_status: Option<&str>) -> SubagentRestorePeer {
        SubagentRestorePeer {
            thread_id: "sub-1".to_owned(),
            worktree_path: Some("/repo/wt-1".to_owned()),
            thread_status: thread_status.to_owned(),
            active_run_id: None,
            is_native_subagent: false,
            has_runs: true,
            task_status: task_status.map(str::to_owned),
            has_unsettled_work: false,
        }
    }

    #[test]
    fn stopped_and_completed_subagents_do_not_block_checkpoint_file_restore() {
        for status in ["completed", "interrupted", "cancelled"] {
            assert!(
                is_checkpoint_restore_isolated(
                    Some("/repo/wt-1"),
                    &[subagent_peer(status, Some(status))],
                ),
                "subagent with status `{status}` must not block file restore"
            );
        }

        // Failed or running subagents, or subagents with unsettled tool work, still block restore.
        assert!(!is_checkpoint_restore_isolated(
            Some("/repo/wt-1"),
            &[subagent_peer("failed", Some("failed"))],
        ));
        let mut unsettled = subagent_peer("interrupted", Some("interrupted"));
        unsettled.has_unsettled_work = true;
        assert!(!is_checkpoint_restore_isolated(
            Some("/repo/wt-1"),
            &[unsettled],
        ));
        assert!(!is_checkpoint_restore_isolated(None, &[]));
    }
}
