//! Pure deterministic Orchestrator, atomic EventSink, live stream coalescer, and per-thread
//! EffectWorker.
//!
//! Four layers, and the boundary between them is the whole design:
//!
//! - [`decider`] turns one command plus one state snapshot into ordered domain events, outbox
//!   effects, and projection rows. It reads no clock, opens no database, and calls no provider, so
//!   the same inputs always produce the same decision.
//! - [`sink::EventSink`] commits that decision — receipt, event log, projections, outbox — in a
//!   single SQLite transaction, and only then publishes to the live stream.
//! - [`stream::LiveStreamHub`] fans live updates out to subscribers, merging rapid text deltas while
//!   keeping every lifecycle boundary in order and a replay cursor bounded.
//! - [`worker::EffectWorker`] runs the side effects afterwards on one FIFO lane per thread, and
//!   retires effects a dead process left behind instead of replaying them.
//!
//! [`engine::OrchestrationEngine`] wires the four together for the Phase 3 server.

pub mod commands;
pub mod decider;
pub mod effects;
pub mod engine;
pub mod error;
pub mod events;
pub mod sink;
pub mod state;
pub mod stream;
pub mod worker;

pub use commands::{
    CommandEnvelope, CommandOrigin, OrchestrationActor, OrchestrationCommand, TurnMetrics,
};
pub use decider::{
    DecisionOutput, SHARED_WORKSPACE_RESTORE_MESSAGE, SubagentRestorePeer, decide,
    is_checkpoint_restore_isolated, is_stopped_subagent_status,
};
pub use effects::{EffectKind, EffectRequest};
pub use engine::{EngineConfig, OrchestrationEngine, inert_engine};
pub use error::{OrchestratorError, OrchestratorResult};
pub use events::{DomainEvent, EventKind, ThreadActivity, TurnItemStatus, TurnStatus, iso8601};
pub use rom_protocol::metrics::{ContextUsage, SubagentSummary, TurnTiming, TurnTokenUsage};
pub use sink::{AppliedCommit, CommitOutcome, CommittedEvent, EventSink};
pub use state::{
    CheckpointState, OrchestrationStateView, ProjectState, ProjectionDelta, ThreadActivityState,
    ThreadState, TurnItemState, TurnState,
};
pub use stream::{
    Coalescer, DEFAULT_MAX_SHELL_CHANGES, DeltaField, LiveEvent, LiveEventKind, LiveStreamHub,
    LiveSubscriber, ReplayWindow, ShellChangeEntry, ShellChangeLog, ShellChangesWindow,
    ShellResumePlan, StreamConfig, coalesce_deltas,
};
pub use worker::{
    ClaimedEffect, EffectExecutor, EffectFailure, EffectFuture, EffectResult, EffectWorker,
    NoopEffectExecutor, RecoveryReport, RetiredEffect, WorkerConfig, WorkerOwner,
};
