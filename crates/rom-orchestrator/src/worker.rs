//! Per-thread-lane effect execution and startup crash recovery.
//!
//! Effects run after their command committed, never inside the transaction. Work on different
//! threads runs concurrently; work on one thread runs strictly in order on that thread's lane, so a
//! turn-end checkpoint capture can never overtake the turn completion that asked for it.
//!
//! A process that dies mid-effect leaves a `running` row behind. [`EffectWorker::recover_on_startup`]
//! settles those rows instead of replaying them: effects tied to a provider process are retired,
//! because replaying one would start or stop a turn nobody asked for, while purely local work is
//! requeued.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use chrono::{TimeDelta, Utc};
use dashmap::DashMap;
use indexmap::IndexMap;
use rom_storage::StorageEngine;
use rom_storage::stores::events::{self, NewEvent};
use rom_storage::stores::projections::{self, Effect};
use serde_json::Value;
use tokio::sync::Mutex as AsyncMutex;
use uuid::Uuid;

use crate::effects::EffectKind;
use crate::error::{OrchestratorError, OrchestratorResult};
use crate::events::{EventKind, TurnStatus, iso8601};

/// Attempts a worker makes before an effect becomes terminal.
pub const DEFAULT_MAX_ATTEMPTS: i64 = 5;

/// Effects a single claim round takes.
pub const DEFAULT_BATCH: u32 = 16;

/// How long a claim is leased to a worker before another claim may take it.
pub const DEFAULT_LEASE: Duration = Duration::from_secs(120);

/// Delay before a retried effect becomes due again.
pub const DEFAULT_RETRY_DELAY: Duration = Duration::from_secs(1);

/// Why a replay-safe effect was handed back to the queue.
pub const REQUEUE_REASON: &str = "Requeued because the process that claimed this effect ended.";

/// Why a process-bound effect will never run again.
pub const RETIRE_REASON: &str = "Retired because the process that claimed this effect ended.";

/// Claim rounds a startup recovery performs before it stops scanning.
const RECOVERY_ROUNDS: usize = 8;

/// Rounds a full drain performs before it stops waiting for retries.
const DRAIN_ROUNDS: usize = 1024;

/// The future an [`EffectExecutor`] returns.
pub type EffectFuture<'a> = Pin<Box<dyn Future<Output = EffectResult> + Send + 'a>>;

/// What an effect execution produced.
pub type EffectResult = Result<(), EffectFailure>;

/// Why an effect failed, and whether running it again could help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectFailure {
    /// True when a later attempt may succeed.
    pub retryable: bool,
    /// Detail that ends up in the outbox's `last_error`.
    pub message: String,
}

impl EffectFailure {
    /// A failure a later attempt may recover from.
    #[must_use]
    pub fn retryable(message: impl Into<String>) -> Self {
        Self {
            retryable: true,
            message: message.into(),
        }
    }

    /// A failure running again cannot fix.
    #[must_use]
    pub fn terminal(message: impl Into<String>) -> Self {
        Self {
            retryable: false,
            message: message.into(),
        }
    }
}

/// One effect handed to an executor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedEffect {
    /// Outbox id.
    pub effect_id: String,
    /// Command that enqueued it.
    pub command_id: String,
    /// Thread whose lane it runs on.
    pub thread_id: String,
    /// What to do.
    pub kind: EffectKind,
    /// How many times the outbox has handed this effect out, including this time.
    pub attempt_count: i64,
    /// Effect arguments.
    pub payload: Value,
}

/// Runs one effect's side effect.
///
/// Implemented in Phase 3 by `rom-server`, which connects `rom-providers`, `rom-vcs`, and
/// `rom-terminal`. Keeping it a trait is what lets the whole worker be tested with mocks.
pub trait EffectExecutor: Send + Sync {
    /// Runs `effect` to completion.
    fn execute<'a>(&'a self, effect: ClaimedEffect) -> EffectFuture<'a>;
}

/// An executor that accepts everything and does nothing, for read-only hosts and tests.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopEffectExecutor;

impl EffectExecutor for NoopEffectExecutor {
    fn execute<'a>(&'a self, _effect: ClaimedEffect) -> EffectFuture<'a> {
        Box::pin(async { Ok(()) })
    }
}

/// Which process generation a set of outbox leases belongs to.
///
/// The generation changes on every boot, so a lease written by an earlier process is recognisable
/// even when the operating system has reused the process id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerOwner {
    /// Operating-system process id.
    pub process_id: u32,
    /// Random id minted once per process start.
    pub boot_generation: String,
}

impl WorkerOwner {
    /// A new owner for `process_id` with a freshly minted boot generation.
    #[must_use]
    pub fn new(process_id: u32) -> Self {
        Self {
            process_id,
            boot_generation: Uuid::new_v4().to_string(),
        }
    }

    /// The owner of the running process.
    #[must_use]
    pub fn current() -> Self {
        Self::new(std::process::id())
    }

    /// Lease owner string stored on claimed rows.
    #[must_use]
    pub fn lease_owner(&self) -> String {
        format!(
            "orchestration-v2:{}:{}",
            self.process_id, self.boot_generation
        )
    }

    /// Distinct lease owner the startup recovery scan claims under.
    #[must_use]
    pub fn recovery_owner(&self) -> String {
        format!("{}:recovery", self.lease_owner())
    }
}

impl std::fmt::Display for WorkerOwner {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.lease_owner())
    }
}

/// One effect the recovery scan retired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetiredEffect {
    /// Outbox id.
    pub effect_id: String,
    /// Thread it belonged to.
    pub thread_id: String,
    /// Effect type that was retired.
    pub effect_type: String,
    /// Attempts the outbox had recorded.
    pub attempt_count: i64,
}

/// What a startup recovery did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    /// Effects that will never run again.
    pub retired: Vec<RetiredEffect>,
    /// Effects handed back to the queue.
    pub requeued: Vec<String>,
    /// Runs marked failed because the effect that owned them was retired.
    pub interrupted_runs: Vec<String>,
}

impl RecoveryReport {
    /// True when the scan found nothing left behind.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.retired.is_empty() && self.requeued.is_empty() && self.interrupted_runs.is_empty()
    }
}

/// How a worker claims, retries, and leases effects.
#[derive(Debug, Clone)]
pub struct WorkerConfig {
    /// Lease owner identity.
    pub owner: WorkerOwner,
    /// Attempts before an effect becomes terminal.
    pub max_attempts: i64,
    /// Effects one claim round takes.
    pub batch: u32,
    /// How long a claim is leased.
    pub lease: Duration,
    /// Delay before a retried effect is due again.
    pub retry_delay: Duration,
}

impl Default for WorkerConfig {
    fn default() -> Self {
        Self {
            owner: WorkerOwner::current(),
            max_attempts: DEFAULT_MAX_ATTEMPTS,
            batch: DEFAULT_BATCH,
            lease: DEFAULT_LEASE,
            retry_delay: DEFAULT_RETRY_DELAY,
        }
    }
}

/// A recovery event the scan will append once it knows everything it settled.
struct RecoveryEvent {
    event_id: String,
    kind: EventKind,
    thread_id: String,
    run_id: Option<String>,
    payload_json: String,
}

impl RecoveryEvent {
    fn for_effect(effect: &Effect, kind: EventKind, boot: &str, reason: &str) -> Self {
        let payload = serde_json::json!({
            "effectId": effect.effect_id.as_str(),
            "effectType": effect.effect_type.as_str(),
            "attemptCount": effect.attempt_count,
            "reason": reason,
        });
        Self {
            event_id: format!("recovery:{boot}:{}:{}", effect.effect_id, kind.as_str()),
            kind,
            thread_id: effect.thread_id.clone(),
            run_id: None,
            payload_json: payload.to_string(),
        }
    }

    fn for_run(effect: &Effect, run_id: &str, boot: &str, reason: &str) -> Self {
        let payload = serde_json::json!({
            "runId": run_id,
            "status": TurnStatus::Failed.as_str(),
            "reason": reason,
        });
        Self {
            event_id: format!("recovery:{boot}:{}:run", effect.effect_id),
            kind: EventKind::RunUpdated,
            thread_id: effect.thread_id.clone(),
            run_id: Some(run_id.to_owned()),
            payload_json: payload.to_string(),
        }
    }
}

struct WorkerInner {
    storage: StorageEngine,
    executor: Arc<dyn EffectExecutor>,
    config: WorkerConfig,
    lease: TimeDelta,
    retry_delay: TimeDelta,
    lanes: DashMap<String, Arc<AsyncMutex<()>>>,
}

/// Runs outbox effects, one FIFO lane per thread.
#[derive(Clone)]
pub struct EffectWorker {
    inner: Arc<WorkerInner>,
}

impl std::fmt::Debug for EffectWorker {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EffectWorker")
            .field("owner", &self.inner.config.owner)
            .field("max_attempts", &self.inner.config.max_attempts)
            .finish_non_exhaustive()
    }
}

impl EffectWorker {
    /// Builds a worker over `storage` that runs effects through `executor`.
    #[must_use]
    pub fn new(
        storage: StorageEngine,
        executor: Arc<dyn EffectExecutor>,
        config: WorkerConfig,
    ) -> Self {
        let lease =
            TimeDelta::try_seconds(seconds_of(config.lease)).unwrap_or_else(TimeDelta::zero);
        let retry_delay = TimeDelta::try_milliseconds(millis_of(config.retry_delay))
            .unwrap_or_else(TimeDelta::zero);
        Self {
            inner: Arc::new(WorkerInner {
                storage,
                executor,
                config,
                lease,
                retry_delay,
                lanes: DashMap::new(),
            }),
        }
    }

    /// The lease owner this worker claims under.
    #[must_use]
    pub fn owner(&self) -> &WorkerOwner {
        &self.inner.config.owner
    }

    /// Effects still waiting to run.
    ///
    /// # Errors
    ///
    /// Returns [`OrchestratorError::Storage`] when the count cannot be read.
    pub fn pending_effects(&self) -> OrchestratorResult<i64> {
        self.inner
            .storage
            .read(projections::count_pending_effects)
            .map_err(OrchestratorError::from)
    }

    /// Claims one batch and runs it, grouped per thread lane.
    ///
    /// Returns how many effects ran. Effects on distinct threads run concurrently; effects claimed
    /// for the same thread run in claim order behind that thread's lane.
    ///
    /// # Errors
    ///
    /// Returns [`OrchestratorError::Storage`] when the claim itself fails. A lane that fails records
    /// its error in the outbox and is logged, so one broken thread cannot stall the others.
    pub async fn run_once(&self) -> OrchestratorResult<usize> {
        let now = Utc::now();
        let now_iso = iso8601(now);
        let lease_expires = iso8601(now + self.inner.lease);
        let owner = self.inner.config.owner.lease_owner();
        let batch = self.inner.config.batch.max(1);
        let claimed = self.inner.storage.with_write_tx(|connection| {
            projections::claim_effects(connection, &owner, &now_iso, &lease_expires, batch)
        })?;
        if claimed.is_empty() {
            return Ok(0);
        }

        let mut lanes: IndexMap<String, Vec<Effect>> = IndexMap::new();
        for effect in claimed {
            lanes
                .entry(effect.thread_id.clone())
                .or_default()
                .push(effect);
        }

        let mut tasks = Vec::with_capacity(lanes.len());
        for (thread_id, effects) in lanes {
            let inner = Arc::clone(&self.inner);
            tasks.push(tokio::spawn(async move {
                inner.run_lane(thread_id, effects).await
            }));
        }

        let mut executed = 0;
        for task in tasks {
            match task.await {
                Ok(Ok(count)) => executed += count,
                Ok(Err(message)) => tracing::warn!(%message, "effect lane stopped early"),
                Err(error) => tracing::warn!(%error, "effect lane task ended unexpectedly"),
            }
        }
        Ok(executed)
    }

    /// Runs batches until nothing is claimable, bounded so a retry loop cannot hang the caller.
    ///
    /// # Errors
    ///
    /// Returns [`OrchestratorError::Storage`] when a claim fails.
    pub async fn drain(&self) -> OrchestratorResult<usize> {
        let mut total = 0;
        for _round in 0..DRAIN_ROUNDS {
            let executed = self.run_once().await?;
            if executed == 0 {
                return Ok(total);
            }
            total += executed;
        }
        Ok(total)
    }

    /// Settles every effect a previous process left in flight.
    ///
    /// Each settled effect appends one `effect.retired` or `effect.requeued` event in the same
    /// transaction, so the reason survives in the log. A retired effect that owned a run also marks
    /// that run failed, because no provider will ever finish it.
    ///
    /// # Errors
    ///
    /// Returns [`OrchestratorError::Storage`] when the scan cannot commit.
    pub fn recover_on_startup(&self) -> OrchestratorResult<RecoveryReport> {
        let now = Utc::now();
        let now_iso = iso8601(now);
        let requeue_at = iso8601(now + self.inner.retry_delay);
        let owner = self.inner.config.owner.recovery_owner();
        let boot = self.inner.config.owner.boot_generation.clone();
        let batch = self.inner.config.batch.max(1);
        let report = self.inner.storage.with_write_tx(|connection| {
            let mut report = RecoveryReport::default();
            let mut pending_events: Vec<RecoveryEvent> = Vec::new();
            // A requeued row becomes claimable again the moment its new `available_at` passes, so a
            // short retry delay can hand the same row back to this scan. Settling twice is
            // harmless; recording it twice is not, and the row must still end up settled.
            let mut handled: HashSet<String> = HashSet::new();
            for _round in 0..RECOVERY_ROUNDS {
                // The scan's own lease is already expired, so a settled effect cannot be picked up
                // twice and a requeued one becomes due at `requeue_at` instead of immediately.
                let claimed =
                    projections::claim_effects(connection, &owner, &now_iso, &now_iso, batch)?;
                if claimed.is_empty() {
                    break;
                }
                for effect in claimed {
                    let replay_safe = EffectKind::parse(&effect.effect_type)
                        .is_some_and(EffectKind::is_replay_safe_after_process_loss);
                    let first_visit = handled.insert(effect.effect_id.clone());
                    if replay_safe {
                        let applied = projections::fail_effect(
                            connection,
                            &effect.effect_id,
                            &now_iso,
                            REQUEUE_REASON,
                            Some(requeue_at.as_str()),
                        )?;
                        if !applied || !first_visit {
                            continue;
                        }
                        pending_events.push(RecoveryEvent::for_effect(
                            &effect,
                            EventKind::EffectRequeued,
                            &boot,
                            REQUEUE_REASON,
                        ));
                        report.requeued.push(effect.effect_id.clone());
                        continue;
                    }

                    let applied = projections::fail_effect(
                        connection,
                        &effect.effect_id,
                        &now_iso,
                        RETIRE_REASON,
                        None,
                    )?;
                    if !applied || !first_visit {
                        continue;
                    }
                    pending_events.push(RecoveryEvent::for_effect(
                        &effect,
                        EventKind::EffectRetired,
                        &boot,
                        RETIRE_REASON,
                    ));
                    report.retired.push(RetiredEffect {
                        effect_id: effect.effect_id.clone(),
                        thread_id: effect.thread_id.clone(),
                        effect_type: effect.effect_type.clone(),
                        attempt_count: effect.attempt_count,
                    });
                    if let Some(run_id) = effect_run_id(&effect)
                        && let Some(mut turn) = projections::get_turn(connection, &run_id)?
                        && TurnStatus::parse(&turn.status)
                            .is_none_or(|status| !status.is_terminal())
                    {
                        turn.status = TurnStatus::Failed.as_str().to_owned();
                        turn.completed_at = Some(now_iso.clone());
                        projections::upsert_turn(connection, &turn)?;
                        pending_events.push(RecoveryEvent::for_run(
                            &effect,
                            &run_id,
                            &boot,
                            RETIRE_REASON,
                        ));
                        report.interrupted_runs.push(run_id);
                    }
                }
            }

            for event in &pending_events {
                events::append(
                    connection,
                    &NewEvent {
                        event_id: &event.event_id,
                        command_id: None,
                        thread_id: &event.thread_id,
                        run_id: event.run_id.as_deref(),
                        node_id: None,
                        provider: None,
                        raw_event_id: None,
                        event_type: event.kind.as_str(),
                        occurred_at: &now_iso,
                        payload_json: &event.payload_json,
                        driver: None,
                        provider_instance_id: None,
                    },
                )?;
            }
            Ok(report)
        })?;
        if !report.is_empty() {
            tracing::info!(
                retired = report.retired.len(),
                requeued = report.requeued.len(),
                interrupted_runs = report.interrupted_runs.len(),
                "recovered effects left by a previous process"
            );
        }
        Ok(report)
    }
}

impl WorkerInner {
    async fn run_lane(&self, thread_id: String, effects: Vec<Effect>) -> Result<usize, String> {
        let lane = self.lane(&thread_id);
        // Held for the whole batch: another thread may interleave, this thread may not.
        let _guard = lane.lock().await;
        let mut executed = 0;
        for effect in effects {
            self.execute_one(&effect).await?;
            executed += 1;
        }
        Ok(executed)
    }

    fn lane(&self, thread_id: &str) -> Arc<AsyncMutex<()>> {
        let lane = self
            .lanes
            .entry(thread_id.to_owned())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())));
        Arc::clone(lane.value())
    }

    fn decode(&self, effect: &Effect) -> Option<ClaimedEffect> {
        let kind = EffectKind::parse(&effect.effect_type)?;
        let payload = serde_json::from_str::<Value>(&effect.payload_json).unwrap_or(Value::Null);
        Some(ClaimedEffect {
            effect_id: effect.effect_id.clone(),
            command_id: effect.command_id.clone(),
            thread_id: effect.thread_id.clone(),
            kind,
            attempt_count: effect.attempt_count,
            payload,
        })
    }

    async fn execute_one(&self, effect: &Effect) -> Result<(), String> {
        let Some(claimed) = self.decode(effect) else {
            let failure = EffectFailure::terminal(format!(
                "this server build cannot decode the {} effect",
                effect.effect_type
            ));
            return self.fail(effect, &failure, true);
        };
        match self.executor.execute(claimed).await {
            Ok(()) => self.complete(effect),
            Err(failure) => {
                let exhausted =
                    !failure.retryable || effect.attempt_count >= self.config.max_attempts;
                self.fail(effect, &failure, exhausted)
            }
        }
    }

    fn complete(&self, effect: &Effect) -> Result<(), String> {
        let now_iso = iso8601(Utc::now());
        let effect_id = effect.effect_id.clone();
        let applied = self
            .storage
            .with_write_tx(|connection| {
                projections::complete_effect(connection, &effect.effect_id, &now_iso)
            })
            .map_err(|error| error.to_string())?;
        if !applied {
            return Err(format!(
                "effect {effect_id} was no longer claimed by this worker"
            ));
        }
        Ok(())
    }

    fn fail(&self, effect: &Effect, failure: &EffectFailure, terminal: bool) -> Result<(), String> {
        let now = Utc::now();
        let now_iso = iso8601(now);
        let retry_at = if terminal {
            None
        } else {
            Some(iso8601(now + self.retry_delay))
        };
        let effect_id = effect.effect_id.clone();
        let applied = self
            .storage
            .with_write_tx(|connection| {
                projections::fail_effect(
                    connection,
                    &effect.effect_id,
                    &now_iso,
                    &failure.message,
                    retry_at.as_deref(),
                )
            })
            .map_err(|error| error.to_string())?;
        if !applied {
            return Err(format!(
                "effect {effect_id} was no longer claimed by this worker"
            ));
        }
        if terminal {
            tracing::warn!(
                effect_id = %effect_id,
                effect_type = %effect.effect_type,
                error = %failure.message,
                "effect retired after its last attempt"
            );
        }
        Ok(())
    }
}

/// The run an effect was working on, when its payload names one.
fn effect_run_id(effect: &Effect) -> Option<String> {
    serde_json::from_str::<Value>(&effect.payload_json)
        .ok()
        .and_then(|payload| {
            payload
                .get("runId")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        })
}

fn seconds_of(duration: Duration) -> i64 {
    i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
}

fn millis_of(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}
