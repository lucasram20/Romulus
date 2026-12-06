//! Domain events, lifecycle states, and the event payloads the log stores.
//!
//! Events are the only record of what a command decided. Payloads stay [`serde_json::Value`] so a
//! stored event survives a field being added, matching the forward-compatible decoding rule the
//! wire contracts follow; the type discriminant next to them is typed.

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The concrete type of a domain event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventKind {
    /// A project row was created.
    ProjectCreated,
    /// A project row changed.
    ProjectUpdated,
    /// A project was archived or restored.
    ProjectArchived,
    /// A project was pinned or unpinned.
    ProjectPinned,
    /// A thread row was created.
    ThreadCreated,
    /// A thread was forked from another thread.
    ThreadForked,
    /// A thread was archived or restored.
    ThreadArchived,
    /// A thread was pinned or unpinned.
    ThreadPinned,
    /// A thread was settled or unsettled.
    ThreadSettled,
    /// A thread was snoozed or woken.
    ThreadSnoozed,
    /// A thread was soft-deleted.
    ThreadDeleted,
    /// A thread title changed.
    ThreadTitleUpdated,
    /// A provider reported how much of the context window a thread occupies.
    ThreadContextUsageUpdated,
    /// A running turn started thinking, working, or waiting.
    ThreadActivityUpdated,
    /// A turn was accepted.
    RunCreated,
    /// A turn moved between lifecycle states.
    RunUpdated,
    /// A streaming turn item opened.
    TurnItemStarted,
    /// A turn item received streamed content.
    TurnItemUpdated,
    /// A turn item closed.
    TurnItemCompleted,
    /// A permission request changed state.
    RuntimeRequestUpdated,
    /// A checkpoint was recorded.
    CheckpointCaptured,
    /// A rollback was requested.
    CheckpointRollbackRequested,
    /// A rollback failed on the provider side.
    CheckpointRollbackFailed,
    /// A subagent node was created.
    NodeCreated,
    /// A subagent node changed state.
    NodeUpdated,
    /// A workflow run started.
    WorkflowRunStarted,
    /// A workflow run stopped.
    WorkflowRunStopped,
    /// An effect was retired because the process that owned it died.
    EffectRetired,
    /// A replay-safe effect was requeued after its owner died.
    EffectRequeued,
}

impl EventKind {
    /// Event type as stored in `orchestration_v2_events.event_type`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProjectCreated => "project.created",
            Self::ProjectUpdated => "project.updated",
            Self::ProjectArchived => "project.archived",
            Self::ProjectPinned => "project.pinned",
            Self::ThreadCreated => "thread.created",
            Self::ThreadForked => "thread.forked",
            Self::ThreadArchived => "thread.archived",
            Self::ThreadPinned => "thread.pinned",
            Self::ThreadSettled => "thread.settled",
            Self::ThreadSnoozed => "thread.snoozed",
            Self::ThreadDeleted => "thread.deleted",
            Self::ThreadTitleUpdated => "thread.title.updated",
            Self::ThreadContextUsageUpdated => "thread.context-usage.updated",
            Self::ThreadActivityUpdated => "thread.activity.updated",
            Self::RunCreated => "run.created",
            Self::RunUpdated => "run.updated",
            Self::TurnItemStarted => "turn-item.started",
            Self::TurnItemUpdated => "turn-item.updated",
            Self::TurnItemCompleted => "turn-item.completed",
            Self::RuntimeRequestUpdated => "runtime-request.updated",
            Self::CheckpointCaptured => "checkpoint.captured",
            Self::CheckpointRollbackRequested => "checkpoint.rollback-requested",
            Self::CheckpointRollbackFailed => "checkpoint.rollback-failed",
            Self::NodeCreated => "node.created",
            Self::NodeUpdated => "node.updated",
            Self::WorkflowRunStarted => "workflow-run.started",
            Self::WorkflowRunStopped => "workflow-run.stopped",
            Self::EffectRetired => "effect.retired",
            Self::EffectRequeued => "effect.requeued",
        }
    }
}

/// One domain event, ready for the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainEvent {
    /// Stable event id, derived from the command id so a replayed commit cannot duplicate a row.
    pub event_id: String,
    /// Aggregate the event belongs to. The schema names this column `thread_id`.
    pub thread_id: String,
    /// Turn the event belongs to, when one does.
    pub run_id: Option<String>,
    /// Orchestration node the event belongs to, when one does.
    pub node_id: Option<String>,
    /// Provider driver that produced the raw event, when one did.
    pub provider: Option<String>,
    /// Concrete event type.
    pub kind: EventKind,
    /// When the event happened; always the envelope's acceptance instant.
    pub occurred_at: DateTime<Utc>,
    /// Event payload, stored as JSON.
    pub payload: Value,
}

impl DomainEvent {
    /// Builds the event id for `kind` at `ordinal` within `command_id`.
    ///
    /// Deriving it instead of generating a UUID is what makes a duplicate commit a database error
    /// rather than a second row: the `event_id` column is `UNIQUE`.
    #[must_use]
    pub fn event_id(command_id: &str, kind: EventKind, ordinal: usize) -> String {
        format!("{command_id}:evt:{ordinal:03}:{}", kind.as_str())
    }

    /// The event's instant as the ISO-8601 string the log stores.
    #[must_use]
    pub fn occurred_at_iso(&self) -> String {
        iso8601(self.occurred_at)
    }
}

/// Formats an instant the way the SQLite columns store it: millisecond precision, UTC, `Z` suffix.
///
/// Fixed-width ISO-8601 keeps lexicographic ordering identical to chronological ordering, which is
/// what the outbox relies on when it orders work by `available_at`.
#[must_use]
pub fn iso8601(instant: DateTime<Utc>) -> String {
    instant.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// What a running turn is doing right now, as activity indicators show it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThreadActivity {
    /// No turn is producing anything.
    #[default]
    Idle,
    /// The provider is reasoning.
    Thinking,
    /// The provider is writing output or running tools.
    Working,
    /// The turn is blocked on the user, such as a permission answer.
    Waiting,
}

impl ThreadActivity {
    /// Wire name of the activity.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Thinking => "thinking",
            Self::Working => "working",
            Self::Waiting => "waiting",
        }
    }

    /// Decodes a wire name, or `None` for a value this build does not know.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "idle" => Self::Idle,
            "thinking" => Self::Thinking,
            "working" => Self::Working,
            "waiting" => Self::Waiting,
            _ => return None,
        })
    }
}

/// Lifecycle of one turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TurnStatus {
    /// Accepted and behind another turn.
    #[default]
    Queued,
    /// Accepted and about to start.
    Preparing,
    /// Running now.
    Running,
    /// Waiting on the user, a permission answer, or another agent.
    Waiting,
    /// Finished normally.
    Completed,
    /// Failed.
    Failed,
    /// Stopped by the user or the server.
    Interrupted,
    /// Cancelled before it ran.
    Cancelled,
}

impl TurnStatus {
    /// Value stored in `orchestration_v2_projection_runs.status`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Preparing => "preparing",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
            Self::Cancelled => "cancelled",
        }
    }

    /// Decodes a stored status, or `None` for a value this build does not know.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "queued" => Self::Queued,
            "preparing" => Self::Preparing,
            "running" => Self::Running,
            "waiting" => Self::Waiting,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "interrupted" => Self::Interrupted,
            "cancelled" => Self::Cancelled,
            _ => return None,
        })
    }

    /// True when no further lifecycle step is possible.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Interrupted | Self::Cancelled
        )
    }

    /// True while the turn still owns its thread's effect lane.
    #[must_use]
    pub const fn is_active(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Preparing | Self::Running | Self::Waiting
        )
    }

    /// True when a turn in this state may move to `next`.
    #[must_use]
    pub const fn can_transition_to(self, next: Self) -> bool {
        match self {
            Self::Queued => matches!(
                next,
                Self::Preparing
                    | Self::Running
                    | Self::Cancelled
                    | Self::Failed
                    | Self::Interrupted
            ),
            Self::Preparing => matches!(
                next,
                Self::Running | Self::Cancelled | Self::Failed | Self::Interrupted
            ),
            Self::Running => matches!(
                next,
                Self::Waiting | Self::Completed | Self::Failed | Self::Interrupted
            ),
            Self::Waiting => matches!(
                next,
                Self::Running | Self::Completed | Self::Failed | Self::Interrupted
            ),
            Self::Completed | Self::Failed | Self::Interrupted | Self::Cancelled => false,
        }
    }
}

/// Lifecycle of one turn item.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TurnItemStatus {
    /// Placeholder with no content yet.
    #[default]
    Idle,
    /// Queued.
    Pending,
    /// Receiving content.
    Running,
    /// Waiting on the user or another agent.
    Waiting,
    /// Closed normally.
    Completed,
    /// Failed.
    Failed,
    /// Cancelled before it produced content.
    Cancelled,
    /// Stopped after it produced content.
    Interrupted,
}

impl TurnItemStatus {
    /// Value stored in `orchestration_v2_projection_turn_items.status`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    /// Decodes a stored status, or `None` for a value this build does not know.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "idle" => Self::Idle,
            "pending" => Self::Pending,
            "running" => Self::Running,
            "waiting" => Self::Waiting,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "interrupted" => Self::Interrupted,
            _ => return None,
        })
    }

    /// True when no further lifecycle step is possible.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::Interrupted
        )
    }
}
