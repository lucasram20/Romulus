//! Outbox effect vocabulary and the process-loss recovery policy.
//!
//! An effect is the side effect a commit asked for: start a provider turn, capture a checkpoint,
//! run a settle script. Decisions enqueue them; [`crate::worker::EffectWorker`] executes them after
//! the transaction commits.

use serde_json::{Map, Value};

/// The side effect a command asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EffectKind {
    /// Create the worktree a thread works in.
    WorktreeCreate,
    /// Start a provider turn.
    ProviderTurnStart,
    /// Ask a provider to stop a turn.
    ProviderTurnInterrupt,
    /// Deliver a permission or user-input answer to a provider.
    ProviderRuntimeRespond,
    /// Roll a provider conversation back to a checkpoint.
    ProviderThreadRollback,
    /// Capture the workspace into a checkpoint.
    CheckpointCapture,
    /// Restore workspace files from a checkpoint.
    CheckpointRestore,
    /// Delete a thread's stored content.
    ThreadContentPurge,
    /// Generate a title for a thread.
    ThreadTitleGenerate,
    /// Run the scripts a project marks for settlement.
    ThreadSettleScripts,
    /// Publish a local notification.
    NotificationPublish,
    /// Start a subagent.
    SubagentLaunch,
    /// Deliver a finished subagent's result to its parent.
    DelegatedTaskDeliver,
    /// Stop a subagent.
    DelegatedTasksStop,
    /// Run a workflow script.
    WorkflowScriptRun,
    /// Stop a workflow script.
    WorkflowScriptStop,
    /// Reconcile a linked pull request.
    PullRequestSync,
}

impl EffectKind {
    /// Value stored in `orchestration_v2_effect_outbox.effect_type`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::WorktreeCreate => "worktree.create",
            Self::ProviderTurnStart => "provider-turn.start",
            Self::ProviderTurnInterrupt => "provider-turn.interrupt",
            Self::ProviderRuntimeRespond => "provider-runtime.respond",
            Self::ProviderThreadRollback => "provider-thread.rollback",
            Self::CheckpointCapture => "checkpoint.capture",
            Self::CheckpointRestore => "checkpoint.restore",
            Self::ThreadContentPurge => "thread-content.purge",
            Self::ThreadTitleGenerate => "thread-title.generate",
            Self::ThreadSettleScripts => "thread-settle-scripts.run",
            Self::NotificationPublish => "notification.publish",
            Self::SubagentLaunch => "subagent.launch",
            Self::DelegatedTaskDeliver => "delegated-task.deliver",
            Self::DelegatedTasksStop => "delegated-tasks.stop",
            Self::WorkflowScriptRun => "workflow-script.run",
            Self::WorkflowScriptStop => "workflow-script.stop",
            Self::PullRequestSync => "pull-request.sync",
        }
    }

    /// Decodes a stored effect type, or `None` for a type this build does not know.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "worktree.create" => Self::WorktreeCreate,
            "provider-turn.start" => Self::ProviderTurnStart,
            "provider-turn.interrupt" => Self::ProviderTurnInterrupt,
            "provider-runtime.respond" => Self::ProviderRuntimeRespond,
            "provider-thread.rollback" => Self::ProviderThreadRollback,
            "checkpoint.capture" => Self::CheckpointCapture,
            "checkpoint.restore" => Self::CheckpointRestore,
            "thread-content.purge" => Self::ThreadContentPurge,
            "thread-title.generate" => Self::ThreadTitleGenerate,
            "thread-settle-scripts.run" => Self::ThreadSettleScripts,
            "notification.publish" => Self::NotificationPublish,
            "subagent.launch" => Self::SubagentLaunch,
            "delegated-task.deliver" => Self::DelegatedTaskDeliver,
            "delegated-tasks.stop" => Self::DelegatedTasksStop,
            "workflow-script.run" => Self::WorkflowScriptRun,
            "workflow-script.stop" => Self::WorkflowScriptStop,
            "pull-request.sync" => Self::PullRequestSync,
            _ => return None,
        })
    }

    /// Whether the effect may run again after the process that claimed it died mid-flight.
    ///
    /// Everything that drives a provider process is tied to that process, so replaying it after a
    /// crash would start a turn nobody asked for or stop one that no longer exists. Those effects
    /// are retired instead. Purely local work — a Git capture, a purge, a notification — is safe to
    /// run again.
    #[must_use]
    pub const fn is_replay_safe_after_process_loss(self) -> bool {
        matches!(
            self,
            Self::CheckpointCapture
                | Self::CheckpointRestore
                | Self::ThreadContentPurge
                | Self::ThreadTitleGenerate
                | Self::ThreadSettleScripts
                | Self::NotificationPublish
                | Self::DelegatedTasksStop
                | Self::PullRequestSync
        )
    }
}

/// One effect a decision asked for, before it becomes an outbox row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectRequest {
    /// What to do.
    pub kind: EffectKind,
    /// Effect-specific arguments.
    pub payload: Map<String, Value>,
}

impl EffectRequest {
    /// An effect with no arguments.
    #[must_use]
    pub fn new(kind: EffectKind) -> Self {
        Self {
            kind,
            payload: Map::new(),
        }
    }

    /// An effect with one string argument.
    #[must_use]
    pub fn with(mut self, key: &str, value: impl Into<String>) -> Self {
        self.payload
            .insert(key.to_owned(), Value::String(value.into()));
        self
    }

    /// An effect with one optional string argument, omitted when absent.
    #[must_use]
    pub fn with_opt(mut self, key: &str, value: Option<&str>) -> Self {
        if let Some(value) = value {
            self.payload
                .insert(key.to_owned(), Value::String(value.to_owned()));
        }
        self
    }

    /// An effect with one boolean argument.
    #[must_use]
    pub fn with_flag(mut self, key: &str, value: bool) -> Self {
        self.payload.insert(key.to_owned(), Value::Bool(value));
        self
    }

    /// The outbox id for this effect.
    ///
    /// Derived from the decision time, the command id, and the effect's position in the decision, so
    /// a retried command produces the same ids and `INSERT OR IGNORE` cannot run the same side
    /// effect twice. The leading ISO-8601 instant is what keeps claim order equal to decision order
    /// when several effects share `available_at` and `created_at`: the outbox breaks those ties on
    /// the id, which therefore has to start with the time.
    #[must_use]
    pub fn effect_id(at: &str, command_id: &str, ordinal: usize, kind: EffectKind) -> String {
        format!("{at}:{command_id}:eff:{ordinal:03}:{}", kind.as_str())
    }
}
