//! The command vocabulary the Orchestrator decides on.
//!
//! A command is plain data: no handles, no clocks, no I/O. Everything a decision needs to know
//! about time arrives in [`CommandEnvelope::issued_at`], so deciding the same envelope against the
//! same state view always produces the same events.

use chrono::{DateTime, Utc};
pub use rom_protocol::catalog::OrchestrationActor;
use rom_protocol::metrics::{ContextUsage, TurnTiming, TurnTokenUsage};

use crate::events::ThreadActivity;

/// Local-only measurements a finished turn carries: token counts, timing, and window occupancy.
///
/// Every field is optional, because providers differ in what they report and a turn that
/// failed early may have measured nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnMetrics {
    /// Token counts the provider reported for the turn.
    pub token_usage: Option<TurnTokenUsage>,
    /// Time to first output and output duration, measured on this machine.
    pub timing: Option<TurnTiming>,
    /// Context-window occupancy when the turn ended.
    pub context_usage: Option<ContextUsage>,
    /// Model the provider reported running the turn, which can differ from the requested one.
    pub model: Option<String>,
}

impl TurnMetrics {
    /// True when nothing was measured.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.token_usage.is_none()
            && self.timing.is_none()
            && self.context_usage.is_none()
            && self.model.is_none()
    }
}

/// Where a command came from.
///
/// Only [`CommandOrigin::Client`] envelopes reach the `/ws` dispatcher. Server-internal kinds are
/// refused there, so a client that guesses a command id and payload still cannot forge one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum CommandOrigin {
    /// A client asked for the change.
    #[default]
    Client,
    /// The environment itself asked for the change (effect feedback, recovery, schedulers).
    Server,
}

impl CommandOrigin {
    /// The wire name stored on the event that records the origin.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::Server => "server",
        }
    }
}

/// One orchestration command.
///
/// The variants mirror the `OrchestrationV2Command` and `OrchestrationV2InternalCommand` unions in
/// `packages/contracts/src/orchestrationV2.ts`, collapsed to the fields the Rust decider reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrchestrationCommand {
    /// Create a project.
    ProjectCreate {
        /// Stable project id.
        project_id: String,
        /// Title the user sees.
        title: String,
        /// Absolute repository root.
        workspace_root: String,
    },
    /// Rename a project or change where its threads run.
    ProjectUpdate {
        /// Project to update.
        project_id: String,
        /// Replacement title.
        title: Option<String>,
        /// Replacement default thread environment mode.
        default_thread_env_mode: Option<String>,
    },
    /// Archive or unarchive a project.
    ProjectArchive {
        /// Project to update.
        project_id: String,
        /// True archives, false restores.
        archived: bool,
    },
    /// Pin or unpin a project.
    ProjectPin {
        /// Project to update.
        project_id: String,
        /// True pins, false unpins.
        pinned: bool,
    },
    /// Create a thread inside an existing project.
    ThreadCreate {
        /// Stable thread id.
        thread_id: String,
        /// Owning project id.
        project_id: String,
        /// Title the user sees.
        title: String,
        /// Provider driver that runs its turns.
        provider: String,
        /// Provider instance that runs its turns.
        provider_instance_id: Option<String>,
        /// Authority the next turn has.
        runtime_mode: String,
        /// Whether the next turn plans or acts.
        interaction_mode: String,
    },
    /// Fork a thread from one of its turns.
    ThreadFork {
        /// Thread being copied.
        source_thread_id: String,
        /// New thread id.
        target_thread_id: String,
        /// Title for the new thread, defaulting to the source title.
        title: Option<String>,
        /// Turn the fork starts from.
        from_run_id: Option<String>,
    },
    /// Archive or unarchive a thread.
    ThreadArchive {
        /// Thread to update.
        thread_id: String,
        /// True archives, false restores.
        archived: bool,
    },
    /// Pin or unpin a thread.
    ThreadPin {
        /// Thread to update.
        thread_id: String,
        /// True pins, false unpins.
        pinned: bool,
    },
    /// Settle or unsettle a thread.
    ThreadSettle {
        /// Thread to update.
        thread_id: String,
        /// True settles, false unsettles.
        settled: bool,
    },
    /// Snooze a thread until an instant, or unsnooze it.
    ThreadSnooze {
        /// Thread to update.
        thread_id: String,
        /// ISO-8601 instant the snooze ends; absent unsnoozes.
        snoozed_until: Option<String>,
    },
    /// Soft-delete a thread.
    ThreadDelete {
        /// Thread to delete.
        thread_id: String,
    },
    /// Replace a thread's title.
    ThreadTitleUpdate {
        /// Thread to update.
        thread_id: String,
        /// New title.
        title: String,
    },
    /// Dispatch a turn, starting it when the thread is idle.
    TurnDispatch {
        /// Thread the turn belongs to.
        thread_id: String,
        /// Stable run id for the turn.
        run_id: String,
        /// Prompt the provider receives.
        prompt: String,
        /// Provider driver override for this turn.
        provider: Option<String>,
    },
    /// Queue a turn behind whatever the thread is already running.
    TurnQueue {
        /// Thread the turn belongs to.
        thread_id: String,
        /// Stable run id for the turn.
        run_id: String,
        /// Prompt the provider receives.
        prompt: String,
    },
    /// Mark a queued turn as running.
    TurnStart {
        /// Thread the turn belongs to.
        thread_id: String,
        /// Turn to start.
        run_id: String,
    },
    /// Mark a running turn complete.
    TurnComplete {
        /// Thread the turn belongs to.
        thread_id: String,
        /// Turn that finished.
        run_id: String,
        /// One-line result summary, when the provider reported one.
        summary: Option<String>,
        /// Token, timing, and context measurements the turn produced.
        metrics: TurnMetrics,
    },
    /// Mark a turn failed.
    TurnFail {
        /// Thread the turn belongs to.
        thread_id: String,
        /// Turn that failed.
        run_id: String,
        /// Failure detail the user sees.
        error: String,
    },
    /// Ask a running turn to stop.
    TurnInterrupt {
        /// Thread the turn belongs to.
        thread_id: String,
        /// Turn to stop.
        run_id: String,
        /// Why the turn was stopped.
        reason: Option<String>,
    },
    /// Stop a running turn without waiting for the provider to confirm.
    TurnForceStop {
        /// Thread the turn belongs to.
        thread_id: String,
        /// Turn to stop.
        run_id: String,
        /// Why the turn was stopped.
        reason: Option<String>,
    },
    /// Open a streaming turn item.
    TurnItemStart {
        /// Thread the item belongs to.
        thread_id: String,
        /// Turn the item belongs to.
        run_id: String,
        /// Stable item id.
        turn_item_id: String,
        /// Item type, such as `assistant_message`.
        item_type: String,
    },
    /// Append streamed text to a running turn item.
    TurnItemDelta {
        /// Thread the item belongs to.
        thread_id: String,
        /// Turn the item belongs to.
        run_id: String,
        /// Item receiving the text.
        turn_item_id: String,
        /// Text chunk the provider produced.
        delta: String,
    },
    /// Close a streaming turn item.
    TurnItemComplete {
        /// Thread the item belongs to.
        thread_id: String,
        /// Turn the item belongs to.
        run_id: String,
        /// Item to close.
        turn_item_id: String,
    },
    /// Raise a permission request against a running turn.
    PermissionRequest {
        /// Thread the request belongs to.
        thread_id: String,
        /// Turn the request blocks.
        run_id: String,
        /// Stable request id.
        request_id: String,
        /// What the user is asked to allow.
        title: String,
    },
    /// Answer a permission request.
    PermissionRespond {
        /// Thread the request belongs to.
        thread_id: String,
        /// Turn the request blocks.
        run_id: String,
        /// Request being answered.
        request_id: String,
        /// `approve`, `approve_for_session`, or `deny`.
        decision: String,
    },
    /// Record a checkpoint the workspace capture produced.
    CheckpointCapture {
        /// Thread the checkpoint belongs to.
        thread_id: String,
        /// Checkpoint scope the checkpoint belongs to.
        scope_id: String,
        /// Stable checkpoint id.
        checkpoint_id: String,
        /// Turn the checkpoint belongs to, when one did.
        run_id: Option<String>,
    },
    /// Revert a thread to an earlier checkpoint.
    CheckpointRollback {
        /// Thread being reverted.
        thread_id: String,
        /// Scope the checkpoint belongs to.
        scope_id: String,
        /// Checkpoint to restore.
        checkpoint_id: String,
        /// Whether to restore workspace files as well as the conversation.
        restore_files: bool,
    },
    /// Server-internal: the provider could not roll its conversation back.
    CheckpointRollbackFailed {
        /// Thread the rollback targeted.
        thread_id: String,
        /// Rollback request that failed.
        request_id: String,
        /// Failure detail the user sees.
        message: String,
    },
    /// Record that a subagent started.
    SubagentLaunch {
        /// Thread that asked for the subagent.
        parent_thread_id: String,
        /// Turn that asked for the subagent.
        parent_run_id: String,
        /// Orchestration node the subagent occupies.
        node_id: String,
        /// Thread the subagent runs in.
        child_thread_id: String,
        /// Task the subagent was given.
        task: String,
        /// Provider driver running the subagent, when known.
        driver: Option<String>,
        /// Provider instance running the subagent, when known.
        provider_instance_id: Option<String>,
    },
    /// Record that a subagent finished.
    SubagentComplete {
        /// Thread that owns the subagent.
        parent_thread_id: String,
        /// Orchestration node the subagent occupies.
        node_id: String,
        /// `completed`, `failed`, or `cancelled`.
        status: String,
        /// One-line result summary.
        summary: Option<String>,
    },
    /// Stop a subagent.
    SubagentCancel {
        /// Thread that owns the subagent.
        parent_thread_id: String,
        /// Orchestration node the subagent occupies.
        node_id: String,
        /// Why the subagent was stopped.
        reason: Option<String>,
    },
    /// Start a workflow script for a thread.
    WorkflowRunStart {
        /// Thread the workflow belongs to.
        thread_id: String,
        /// Stable workflow run id.
        workflow_run_id: String,
        /// Script the workflow runs.
        script: String,
    },
    /// Stop a workflow script.
    WorkflowRunStop {
        /// Thread the workflow belongs to.
        thread_id: String,
        /// Workflow run being stopped.
        workflow_run_id: String,
        /// Why the workflow was stopped.
        reason: Option<String>,
    },
    /// Server-internal: record the context-window occupancy a provider reported.
    ThreadContextUsageUpdate {
        /// Thread the occupancy belongs to.
        thread_id: String,
        /// Turn that was running when the provider reported it.
        run_id: Option<String>,
        /// The reported occupancy.
        context_usage: ContextUsage,
    },
    /// Server-internal: record what a running turn is doing.
    ThreadActivityUpdate {
        /// Thread the turn belongs to.
        thread_id: String,
        /// Turn the activity belongs to.
        run_id: String,
        /// The new activity.
        activity: ThreadActivity,
        /// Short detail, such as the tool being run.
        detail: Option<String>,
    },
}

impl OrchestrationCommand {
    /// Wire command type, matching the `type` discriminator in `packages/contracts`.
    #[must_use]
    pub const fn command_type(&self) -> &'static str {
        match self {
            Self::ProjectCreate { .. } => "project.create",
            Self::ProjectUpdate { .. } => "project.update",
            Self::ProjectArchive { .. } => "project.archive",
            Self::ProjectPin { .. } => "project.pin",
            Self::ThreadCreate { .. } => "thread.create",
            Self::ThreadFork { .. } => "thread.fork",
            Self::ThreadArchive { .. } => "thread.archive",
            Self::ThreadPin { .. } => "thread.pin",
            Self::ThreadSettle { .. } => "thread.settle",
            Self::ThreadSnooze { .. } => "thread.snooze",
            Self::ThreadDelete { .. } => "thread.delete",
            Self::ThreadTitleUpdate { .. } => "thread.title.update",
            Self::TurnDispatch { .. } => "turn.dispatch",
            Self::TurnQueue { .. } => "turn.queue",
            Self::TurnStart { .. } => "turn.start",
            Self::TurnComplete { .. } => "turn.complete",
            Self::TurnFail { .. } => "turn.fail",
            Self::TurnInterrupt { .. } => "turn.interrupt",
            Self::TurnForceStop { .. } => "turn.force-stop",
            Self::TurnItemStart { .. } => "turn-item.start",
            Self::TurnItemDelta { .. } => "turn-item.delta",
            Self::TurnItemComplete { .. } => "turn-item.complete",
            Self::PermissionRequest { .. } => "permission.request",
            Self::PermissionRespond { .. } => "permission.respond",
            Self::CheckpointCapture { .. } => "checkpoint.capture",
            Self::CheckpointRollback { .. } => "checkpoint.rollback",
            Self::CheckpointRollbackFailed { .. } => "checkpoint.rollback.fail",
            Self::SubagentLaunch { .. } => "subagent.launch",
            Self::SubagentComplete { .. } => "subagent.complete",
            Self::SubagentCancel { .. } => "subagent.cancel",
            Self::WorkflowRunStart { .. } => "workflow.run.start",
            Self::WorkflowRunStop { .. } => "workflow.run.stop",
            Self::ThreadContextUsageUpdate { .. } => "thread.context-usage.update",
            Self::ThreadActivityUpdate { .. } => "thread.activity.update",
        }
    }

    /// True for commands only the server may issue.
    ///
    /// These record outcomes the environment observed itself (a provider that refused a rollback,
    /// the context occupancy or activity a provider reported), so a client that could send one
    /// could mark work done that never happened.
    #[must_use]
    pub const fn is_server_internal(&self) -> bool {
        matches!(
            self,
            Self::CheckpointRollbackFailed { .. }
                | Self::ThreadContextUsageUpdate { .. }
                | Self::ThreadActivityUpdate { .. }
        )
    }

    /// The aggregate the command targets: the thread for thread work, the project for project work.
    ///
    /// Receipts and events key on this value; the schema names the column `thread_id` for both.
    #[must_use]
    pub fn aggregate_id(&self) -> &str {
        match self {
            Self::ProjectCreate { project_id, .. }
            | Self::ProjectUpdate { project_id, .. }
            | Self::ProjectArchive { project_id, .. }
            | Self::ProjectPin { project_id, .. } => project_id,
            other => other.thread_id().unwrap_or(""),
        }
    }

    /// The thread the command reads and writes, when it targets one.
    ///
    /// A fork names its source thread and a subagent command names its parent thread, because that
    /// is the thread whose projection the decision has to read.
    #[must_use]
    pub fn thread_id(&self) -> Option<&str> {
        match self {
            Self::ThreadCreate { thread_id, .. }
            | Self::ThreadArchive { thread_id, .. }
            | Self::ThreadPin { thread_id, .. }
            | Self::ThreadSettle { thread_id, .. }
            | Self::ThreadSnooze { thread_id, .. }
            | Self::ThreadDelete { thread_id }
            | Self::ThreadTitleUpdate { thread_id, .. }
            | Self::TurnDispatch { thread_id, .. }
            | Self::TurnQueue { thread_id, .. }
            | Self::TurnStart { thread_id, .. }
            | Self::TurnComplete { thread_id, .. }
            | Self::TurnFail { thread_id, .. }
            | Self::TurnInterrupt { thread_id, .. }
            | Self::TurnForceStop { thread_id, .. }
            | Self::TurnItemStart { thread_id, .. }
            | Self::TurnItemDelta { thread_id, .. }
            | Self::TurnItemComplete { thread_id, .. }
            | Self::PermissionRequest { thread_id, .. }
            | Self::PermissionRespond { thread_id, .. }
            | Self::CheckpointCapture { thread_id, .. }
            | Self::CheckpointRollback { thread_id, .. }
            | Self::CheckpointRollbackFailed { thread_id, .. }
            | Self::WorkflowRunStart { thread_id, .. }
            | Self::WorkflowRunStop { thread_id, .. }
            | Self::ThreadContextUsageUpdate { thread_id, .. }
            | Self::ThreadActivityUpdate { thread_id, .. } => Some(thread_id),
            Self::ThreadFork {
                source_thread_id, ..
            } => Some(source_thread_id),
            Self::SubagentLaunch {
                parent_thread_id, ..
            }
            | Self::SubagentComplete {
                parent_thread_id, ..
            }
            | Self::SubagentCancel {
                parent_thread_id, ..
            } => Some(parent_thread_id),
            Self::ProjectCreate { .. }
            | Self::ProjectUpdate { .. }
            | Self::ProjectArchive { .. }
            | Self::ProjectPin { .. } => None,
        }
    }

    /// The project whose row a decision must read, when the command names one.
    #[must_use]
    pub fn project_id(&self) -> Option<&str> {
        match self {
            Self::ProjectCreate { project_id, .. }
            | Self::ProjectUpdate { project_id, .. }
            | Self::ProjectArchive { project_id, .. }
            | Self::ProjectPin { project_id, .. }
            | Self::ThreadCreate { project_id, .. } => Some(project_id),
            _ => None,
        }
    }
}

/// A command plus the metadata every commit needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandEnvelope {
    /// Client-supplied idempotency id. One receipt exists per id, forever.
    pub command_id: String,
    /// Origin of the command, which decides whether internal kinds are allowed.
    pub origin: CommandOrigin,
    /// Who caused the write.
    pub actor: OrchestrationActor,
    /// When the environment accepted the command. Every event of the commit carries this instant.
    pub issued_at: DateTime<Utc>,
    /// The command itself.
    pub command: OrchestrationCommand,
}

impl CommandEnvelope {
    /// A client-origin envelope, as the `/ws` dispatcher builds it.
    #[must_use]
    pub fn from_client(
        command_id: impl Into<String>,
        actor: OrchestrationActor,
        issued_at: DateTime<Utc>,
        command: OrchestrationCommand,
    ) -> Self {
        Self {
            command_id: command_id.into(),
            origin: CommandOrigin::Client,
            actor,
            issued_at,
            command,
        }
    }

    /// A server-origin envelope, which may carry an internal command.
    #[must_use]
    pub fn from_server(
        command_id: impl Into<String>,
        issued_at: DateTime<Utc>,
        command: OrchestrationCommand,
    ) -> Self {
        Self {
            command_id: command_id.into(),
            origin: CommandOrigin::Server,
            actor: OrchestrationActor::System,
            issued_at,
            command,
        }
    }

    /// Wire command type of the enclosed command.
    #[must_use]
    pub fn command_type(&self) -> &'static str {
        self.command.command_type()
    }

    /// Aggregate id the receipt and events key on.
    #[must_use]
    pub fn aggregate_id(&self) -> &str {
        self.command.aggregate_id()
    }

    /// Thread the decision reads, when the command targets one.
    #[must_use]
    pub fn thread_scope(&self) -> Option<&str> {
        self.command.thread_id()
    }

    /// Project the decision reads, when the command names one.
    #[must_use]
    pub fn project_scope(&self) -> Option<&str> {
        self.command.project_id()
    }
}
