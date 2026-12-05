//! The high-level facade: storage, decider, sink, live stream, and effect worker in one place.
//!
//! Typical startup order, which is also what the Phase 3 server does:
//!
//! 1. [`OrchestrationEngine::new`] over an opened [`rom_storage::StorageEngine`].
//! 2. [`OrchestrationEngine::recover_on_startup`] to retire effects a dead process left in flight.
//! 3. [`OrchestrationEngine::subscribe`] for live subscribers.
//! 4. [`OrchestrationEngine::dispatch`] for commands, and
//!    [`OrchestrationEngine::drain_effects`] whenever the outbox has work.

use std::sync::Arc;

use rom_storage::StorageEngine;

use crate::commands::CommandEnvelope;
use crate::error::OrchestratorResult;
use crate::sink::{CommitOutcome, EventSink};
use crate::state::OrchestrationStateView;
use crate::stream::{LiveStreamHub, LiveSubscriber, StreamConfig};
use crate::worker::{EffectExecutor, EffectWorker, RecoveryReport, WorkerConfig};

/// How an engine builds its stream and its worker.
#[derive(Debug, Clone, Default)]
pub struct EngineConfig {
    /// Live stream window, queue depth, and replay budget.
    pub stream: StreamConfig,
    /// Lease owner, attempt limit, and retry timing.
    pub worker: WorkerConfig,
}

/// Everything the orchestrator needs, wired together.
pub struct OrchestrationEngine {
    storage: StorageEngine,
    sink: EventSink,
    stream: LiveStreamHub,
    worker: EffectWorker,
}

impl std::fmt::Debug for OrchestrationEngine {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OrchestrationEngine")
            .field("storage", &self.storage)
            .field("stream", &self.stream)
            .field("worker", &self.worker)
            .finish_non_exhaustive()
    }
}

impl OrchestrationEngine {
    /// Builds an engine with the default stream and worker settings.
    #[must_use]
    pub fn new(storage: StorageEngine, executor: Arc<dyn EffectExecutor>) -> Self {
        Self::with_config(storage, executor, EngineConfig::default())
    }

    /// Builds an engine with explicit settings.
    #[must_use]
    pub fn with_config(
        storage: StorageEngine,
        executor: Arc<dyn EffectExecutor>,
        config: EngineConfig,
    ) -> Self {
        let stream = LiveStreamHub::new(config.stream);
        let sink = EventSink::new(storage.clone(), stream.clone());
        let worker = EffectWorker::new(storage.clone(), executor, config.worker);
        Self {
            storage,
            sink,
            stream,
            worker,
        }
    }

    /// The database the engine writes through.
    #[must_use]
    pub fn storage(&self) -> &StorageEngine {
        &self.storage
    }

    /// The live stream hub.
    #[must_use]
    pub fn stream(&self) -> &LiveStreamHub {
        &self.stream
    }

    /// The atomic commit seam, for hosts that want to commit without the facade.
    #[must_use]
    pub fn sink(&self) -> &EventSink {
        &self.sink
    }

    /// The effect worker.
    #[must_use]
    pub fn worker(&self) -> &EffectWorker {
        &self.worker
    }

    /// Subscribes to live updates published after a commit.
    #[must_use]
    pub fn subscribe(&self) -> LiveSubscriber {
        self.stream.subscribe()
    }

    /// Decides and commits one command.
    ///
    /// # Errors
    ///
    /// Returns the decide error when the command does not apply, and the storage error when the
    /// transaction fails — in which case nothing was written.
    pub fn dispatch(&self, envelope: &CommandEnvelope) -> OrchestratorResult<CommitOutcome> {
        self.sink.commit(envelope)
    }

    /// Reads the state a command would decide against, without deciding anything.
    ///
    /// # Errors
    ///
    /// Returns the storage error when a projection read fails.
    pub fn read_view(
        &self,
        envelope: &CommandEnvelope,
    ) -> OrchestratorResult<OrchestrationStateView> {
        self.sink.read_view(envelope)
    }

    /// Settles effects a previous process left in flight.
    ///
    /// # Errors
    ///
    /// Returns the storage error when the scan cannot commit.
    pub fn recover_on_startup(&self) -> OrchestratorResult<RecoveryReport> {
        self.worker.recover_on_startup()
    }

    /// Runs one batch of outbox effects.
    ///
    /// # Errors
    ///
    /// Returns the storage error when a claim fails.
    pub async fn run_effects(&self) -> OrchestratorResult<usize> {
        self.worker.run_once().await
    }

    /// Runs outbox effects until nothing is claimable.
    ///
    /// # Errors
    ///
    /// Returns the storage error when a claim fails.
    pub async fn drain_effects(&self) -> OrchestratorResult<usize> {
        self.worker.drain().await
    }
}

/// An engine that acknowledges effects without doing anything, for read-only hosts.
#[must_use]
pub fn inert_engine(storage: StorageEngine) -> OrchestrationEngine {
    let executor: Arc<dyn EffectExecutor> = Arc::new(crate::worker::NoopEffectExecutor);
    OrchestrationEngine::new(storage, executor)
}
