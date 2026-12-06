//! Workflows runtime: DAG validation, run lifecycle, JSON state persistence, and mode-ceiling
//! authorization guards.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{SecondsFormat, Utc};
use parking_lot::{Mutex, RwLock};
use rom_protocol::scopes::AuthMcpClientAccess;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::error::{RuntimeError, RuntimeResult};

/// Prefix distinguishing workflow hook ids from scheduled-task hook ids.
pub const WORKFLOW_HOOK_PREFIX: &str = "wf-";

/// Canonical HTTP path prefix for workflow and scheduled-task webhooks.
pub const WORKFLOW_WEBHOOK_ROUTE_PREFIX: &str = "/api/hooks";

/// Default maximum number of workflow runs returned in client list/subscribe snapshots.
pub const DEFAULT_LISTED_RUNS_LIMIT: usize = 500;

/// Maximum serialized JSON byte length of a step output kept verbatim in a workflow list view.
pub const LISTED_RESULT_MAX_BYTES: usize = 2_000;

/// Maximum character count kept when compacting an oversized result into a single list line.
pub const LISTED_LINE_MAX_CHARS: usize = 300;

const WORKFLOWS_FILENAME: &str = "workflows.json";
const RUNS_FILENAME: &str = "runs.json";

fn default_workflow_version() -> u32 {
    1
}

fn now_utc_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Lifecycle status of a workflow run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowRunStatus {
    /// Run created and queued, no step started yet.
    Pending,
    /// At least one step is actively executing.
    Running,
    /// All workflow steps finished successfully.
    Completed,
    /// A step failed and halted the run.
    Failed,
    /// Run was cancelled before completion.
    Cancelled,
}

impl WorkflowRunStatus {
    /// Returns `true` when the run has reached a terminal state.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

/// Lifecycle status of a single step within a workflow run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowStepStatus {
    /// Waiting on dependencies or scheduler turn.
    Pending,
    /// Currently executing.
    Running,
    /// Finished successfully.
    Completed,
    /// Failed with an error.
    Failed,
    /// Intentionally skipped.
    Skipped,
    /// Cancelled before finishing.
    Cancelled,
}

impl WorkflowStepStatus {
    /// Returns `true` when the step has reached a terminal state.
    #[must_use]
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Skipped | Self::Cancelled
        )
    }
}

/// Declarative definition of one step in a workflow DAG.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowStep {
    /// Unique identifier within the workflow definition.
    pub id: String,
    /// Human-readable display name.
    pub name: String,
    /// Step kind (`agent`, `step`, `wait`, `ask`, `sleep`, etc.).
    #[serde(default)]
    pub kind: String,
    /// Step identifiers that must complete before this step may run.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Optional prompt or instruction payload for agent steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// Optional arbitrary step configuration metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Value>,
}

/// Declarative workflow definition consisting of a DAG of [`WorkflowStep`] nodes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowDefinition {
    /// Stable workflow identifier.
    pub id: String,
    /// Human-readable workflow name.
    pub name: String,
    /// Monotonic definition version.
    #[serde(default = "default_workflow_version")]
    pub version: u32,
    /// Optional description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Ordered step definitions forming an acyclic dependency graph.
    #[serde(default)]
    pub steps: Vec<WorkflowStep>,
    /// Optional default webhook trigger name for path derivation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_hook_name: Option<String>,
    /// Whether triggers on this workflow are active.
    #[serde(default)]
    pub enabled: bool,
}

/// Runtime execution state of one step within a [`WorkflowRun`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowStepState {
    /// Step id matching [`WorkflowStep::id`].
    pub step_id: String,
    /// Current step status.
    pub status: WorkflowStepStatus,
    /// ISO-8601 timestamp when the step began running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    /// ISO-8601 timestamp when the step reached a terminal state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    /// Optional JSON output captured on step completion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
    /// Optional failure reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Persistent execution record for a single invocation of a [`WorkflowDefinition`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowRun {
    /// Stable unique run identifier.
    pub run_id: String,
    /// Definition id this run executes.
    pub workflow_id: String,
    /// Version of the workflow definition captured when the run was created.
    pub workflow_version: u32,
    /// Overall run status.
    pub status: WorkflowRunStatus,
    /// Deterministic topological step execution order computed at creation time.
    pub execution_order: Vec<String>,
    /// Per-step execution states.
    pub steps: Vec<WorkflowStepState>,
    /// Optional JSON input payload supplied when starting the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
    /// Optional run-level failure or cancellation detail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// ISO-8601 creation timestamp.
    pub created_at: String,
    /// ISO-8601 last update timestamp.
    pub updated_at: String,
    /// ISO-8601 completion/failure/cancellation timestamp.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
}

/// Counts of workflow runs omitted when a list snapshot is bounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRunsUnlisted {
    /// Number of matching runs omitted beyond the list bound.
    pub runs: usize,
    /// Number of omitted runs that are still active/waiting (non-terminal).
    pub questions: usize,
}

/// Bounded workflow run list payload returned to clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundedWorkflowRuns {
    /// Newest matching runs up to the configured limit, with oversized step outputs compacted.
    pub runs: Vec<WorkflowRun>,
    /// Omitted run counts, absent when every matching run fits within the bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlisted: Option<WorkflowRunsUnlisted>,
}

/// Compact step-progress summary computed for one [`WorkflowRun`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRunProgress {
    /// Total number of steps in the run.
    pub total_steps: usize,
    /// Steps in `Completed` or `Skipped` status.
    pub completed_steps: usize,
    /// Steps currently `Running`.
    pub running_steps: usize,
    /// Steps in `Failed` status.
    pub failed_steps: usize,
    /// Steps still `Pending`.
    pub pending_steps: usize,
    /// First currently running step id, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_step_id: Option<String>,
}

/// Computes a [`WorkflowRunProgress`] summary from a [`WorkflowRun`].
#[must_use]
pub fn compute_run_progress(run: &WorkflowRun) -> WorkflowRunProgress {
    let mut completed_steps = 0usize;
    let mut running_steps = 0usize;
    let mut failed_steps = 0usize;
    let mut pending_steps = 0usize;
    let mut current_step_id = None;

    for step in &run.steps {
        match step.status {
            WorkflowStepStatus::Completed | WorkflowStepStatus::Skipped => completed_steps += 1,
            WorkflowStepStatus::Running => {
                running_steps += 1;
                if current_step_id.is_none() {
                    current_step_id = Some(step.step_id.clone());
                }
            }
            WorkflowStepStatus::Failed => failed_steps += 1,
            WorkflowStepStatus::Pending => pending_steps += 1,
            WorkflowStepStatus::Cancelled => {}
        }
    }

    WorkflowRunProgress {
        total_steps: run.steps.len(),
        completed_steps,
        running_steps,
        failed_steps,
        pending_steps,
        current_step_id,
    }
}

/// Per-run progress cache that reuses unchanged [`WorkflowRunProgress`] snapshots across refreshes.
#[derive(Debug, Default)]
pub struct WorkflowProgressCache {
    entries: HashMap<String, (String, WorkflowRunProgress)>,
    dirty: HashSet<String>,
    recomputations: usize,
}

impl WorkflowProgressCache {
    /// Creates an empty progress cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Marks `run_id` dirty so its progress is recomputed on the next refresh.
    pub fn mark_dirty(&mut self, run_id: &str) {
        self.dirty.insert(run_id.to_owned());
    }

    /// Total number of per-run progress recomputations performed so far.
    #[must_use]
    pub fn recomputations(&self) -> usize {
        self.recomputations
    }

    /// Refreshes cached progress for `runs`, reusing unchanged entries and dropping runs that are
    /// no longer listed.
    pub fn refresh(&mut self, runs: &[WorkflowRun]) -> HashMap<String, WorkflowRunProgress> {
        for dirty_id in self.dirty.drain() {
            self.entries.remove(&dirty_id);
        }
        let mut next_entries = HashMap::with_capacity(runs.len());
        let mut out = HashMap::with_capacity(runs.len());
        for run in runs {
            let progress = match self.entries.get(&run.run_id) {
                Some((cached_updated_at, cached)) if *cached_updated_at == run.updated_at => {
                    cached.clone()
                }
                _ => {
                    self.recomputations += 1;
                    compute_run_progress(run)
                }
            };
            next_entries.insert(
                run.run_id.clone(),
                (run.updated_at.clone(), progress.clone()),
            );
            out.insert(run.run_id.clone(), progress);
        }
        self.entries = next_entries;
        out
    }
}

fn listed_first_line(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    let first_line = trimmed.split(['\r', '\n']).next().unwrap_or("").trim();
    if first_line.chars().count() <= max_chars {
        return first_line.to_owned();
    }
    let keep = max_chars.saturating_sub(1);
    let prefix: String = first_line.chars().take(keep).collect();
    format!("{prefix}…")
}

/// Compacts an oversized JSON value into a single bounded line for workflow list snapshots.
#[must_use]
pub fn compact_listed_value(value: &Value) -> Value {
    let Ok(serialized) = serde_json::to_string(value) else {
        return value.clone();
    };
    if serialized.len() <= LISTED_RESULT_MAX_BYTES {
        return value.clone();
    }
    match value {
        Value::String(text) => Value::String(listed_first_line(text, LISTED_LINE_MAX_CHARS)),
        Value::Array(_) => Value::String(listed_first_line(&serialized, LISTED_LINE_MAX_CHARS)),
        Value::Object(map) => {
            let Some((label, first_val)) = map.iter().next() else {
                return value.clone();
            };
            let text = match first_val {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let label_chars = label.chars().count();
            let has_newline = label.contains('\n') || label.contains('\r');
            let room = LISTED_LINE_MAX_CHARS.saturating_sub(label_chars.saturating_add(2));
            if has_newline || room == 0 {
                Value::String(listed_first_line(
                    &format!("{label}: {text}"),
                    LISTED_LINE_MAX_CHARS,
                ))
            } else {
                let mut compact = serde_json::Map::new();
                compact.insert(label.clone(), Value::String(listed_first_line(&text, room)));
                Value::Object(compact)
            }
        }
        _ => value.clone(),
    }
}

fn compact_run_for_list(mut run: WorkflowRun) -> WorkflowRun {
    for step in &mut run.steps {
        if let Some(ref output) = step.output {
            step.output = Some(compact_listed_value(output));
        }
    }
    run
}

/// Tracks workflow engine reload state so an engine that failed to boot after a reload is retried
/// on subsequent ticks without discarding pending definitions or previously known unfinished runs.
#[derive(Debug, Default, Clone)]
pub struct WorkflowEngineReloadState {
    active_definitions: BTreeMap<String, WorkflowDefinition>,
    pending_definitions: BTreeMap<String, WorkflowDefinition>,
    held_files: HashSet<String>,
    unstarted: bool,
    last_unfinished_run_ids: Vec<String>,
    last_error: Option<String>,
}

impl WorkflowEngineReloadState {
    /// Creates an empty engine reload tracker.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the latest unfinished run ids observed while an engine was running so a subsequent
    /// reload check still respects them even if the engine fails to restart.
    pub fn record_unfinished_runs(&mut self, run_ids: Vec<String>) {
        self.last_unfinished_run_ids = run_ids;
    }

    /// Returns the last known unfinished run ids.
    #[must_use]
    pub fn unfinished_runs(&self) -> &[String] {
        &self.last_unfinished_run_ids
    }

    /// Marks `file_name` as held back by unfinished runs.
    pub fn hold_file(&mut self, file_name: impl Into<String>) {
        self.held_files.insert(file_name.into());
    }

    /// Clears a previously held file once its runs finish.
    pub fn release_file(&mut self, file_name: &str) {
        self.held_files.remove(file_name);
    }

    /// Attempts to boot the engine with `next_definitions`.
    ///
    /// On boot failure, `next_definitions` stay pending and `unstarted` becomes `true` so
    /// [`Self::needs_retry`] triggers a follow-up reload once the failure clears.
    pub fn apply_reload<F>(
        &mut self,
        next_definitions: BTreeMap<String, WorkflowDefinition>,
        boot: F,
    ) -> bool
    where
        F: FnOnce(&[WorkflowDefinition]) -> Result<(), String>,
    {
        let defs: Vec<WorkflowDefinition> = next_definitions.values().cloned().collect();
        match boot(&defs) {
            Ok(()) => {
                self.active_definitions = next_definitions;
                self.pending_definitions.clear();
                self.unstarted = false;
                self.last_error = None;
                true
            }
            Err(error) => {
                self.pending_definitions = next_definitions;
                self.unstarted = true;
                self.last_error = Some(error);
                false
            }
        }
    }

    /// Retries starting the engine if a previous reload failed or files are held.
    pub fn retry_if_needed<F>(&mut self, boot: F) -> bool
    where
        F: FnOnce(&[WorkflowDefinition]) -> Result<(), String>,
    {
        if !self.needs_retry() {
            return true;
        }
        let next = if !self.pending_definitions.is_empty() {
            self.pending_definitions.clone()
        } else {
            self.active_definitions.clone()
        };
        self.apply_reload(next, boot)
    }

    /// Returns `true` when the periodic retry timer should attempt another reload.
    #[must_use]
    pub fn needs_retry(&self) -> bool {
        !self.held_files.is_empty() || self.unstarted
    }

    /// Returns `true` when the last engine boot attempt failed.
    #[must_use]
    pub fn is_unstarted(&self) -> bool {
        self.unstarted
    }

    /// Returns the error from the last failed boot attempt, if any.
    #[must_use]
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Returns the definitions represented by the current files: pending definitions when waiting
    /// on an unstarted engine, otherwise the active definitions.
    #[must_use]
    pub fn effective_definitions(&self) -> &BTreeMap<String, WorkflowDefinition> {
        if self.unstarted && !self.pending_definitions.is_empty() {
            &self.pending_definitions
        } else {
            &self.active_definitions
        }
    }
}

/// Summary of one workflow maintenance sweep.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowSweepReport {
    /// Cancelled run ids whose cleanup tasks were forked onto independent background tasks.
    pub spawned_cleanups: Vec<String>,
    /// Timed-out run ids processed during the sweep without waiting on cancellation cleanups.
    pub handled_timeouts: Vec<String>,
}

struct CancellingGuard {
    run_id: String,
    active: Arc<Mutex<HashSet<String>>>,
}

impl Drop for CancellingGuard {
    fn drop(&mut self) {
        self.active.lock().remove(&self.run_id);
    }
}

/// Runs one workflow sweep: forks cancellation cleanups onto isolated Tokio tasks so a stalled
/// cleanup never blocks timeout delivery for other workflows.
pub async fn sweep_workflow_runs<C, CFut, T, TFut>(
    cancelling: Arc<Mutex<HashSet<String>>>,
    cancelled_run_ids: Vec<String>,
    timed_out_run_ids: Vec<String>,
    mut cleanup: C,
    mut handle_timeout: T,
) -> WorkflowSweepReport
where
    C: FnMut(String) -> CFut,
    CFut: Future<Output = RuntimeResult<()>> + Send + 'static,
    T: FnMut(String) -> TFut,
    TFut: Future<Output = ()>,
{
    let mut report = WorkflowSweepReport::default();

    for run_id in cancelled_run_ids {
        let should_spawn = cancelling.lock().insert(run_id.clone());
        if !should_spawn {
            continue;
        }
        let future = cleanup(run_id.clone());
        let guard = CancellingGuard {
            run_id: run_id.clone(),
            active: Arc::clone(&cancelling),
        };
        tokio::spawn(async move {
            if let Err(err) = future.await {
                tracing::warn!(
                    run_id = %guard.run_id,
                    error = %err,
                    "Could not clean up a cancelled workflow run"
                );
            }
            drop(guard);
        });
        report.spawned_cleanups.push(run_id);
    }

    for run_id in timed_out_run_ids {
        handle_timeout(run_id.clone()).await;
        report.handled_timeouts.push(run_id);
    }

    report
}

/// Enforces `docs/internals/04_environment-auth.md`: only a caller at the broadest allowed mode
/// (full access or the administrator's runtime-mode ceiling) may mutate workflows, start/control
/// runs, or read webhook paths. Narrower callers may still read runs.
pub fn authorize_workflow_mutation(caller_is_full_access: bool) -> RuntimeResult<()> {
    if caller_is_full_access {
        Ok(())
    } else {
        Err(RuntimeError::Forbidden(
            "workflow mutations, run control, and webhook path access require full-access authorization".to_owned(),
        ))
    }
}

/// Evaluates whether an [`AuthMcpClientAccess`] level meets the environment's mode ceiling
/// (defaulting to [`AuthMcpClientAccess::FullAccess`]) and delegates to
/// [`authorize_workflow_mutation`].
pub fn authorize_workflow_mutation_for_access(
    access: AuthMcpClientAccess,
    admin_ceiling: Option<AuthMcpClientAccess>,
) -> RuntimeResult<()> {
    let required = admin_ceiling.unwrap_or(AuthMcpClientAccess::FullAccess);
    authorize_workflow_mutation(access >= required)
}

/// Validates a workflow definition's dependency graph and returns a deterministic topological
/// execution order using Kahn's algorithm.
///
/// Rejects empty step ids, duplicate step ids, missing `depends_on` targets, and cycles.
pub fn validate_workflow_dag(def: &WorkflowDefinition) -> RuntimeResult<Vec<String>> {
    let mut index_by_id: HashMap<&str, usize> = HashMap::with_capacity(def.steps.len());
    for (idx, step) in def.steps.iter().enumerate() {
        if step.id.trim().is_empty() {
            return Err(RuntimeError::InvalidInput(
                "workflow step id must not be empty".to_owned(),
            ));
        }
        if index_by_id.insert(step.id.as_str(), idx).is_some() {
            return Err(RuntimeError::InvalidInput(format!(
                "duplicate workflow step id '{}'",
                step.id
            )));
        }
    }

    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); def.steps.len()];
    let mut in_degree: Vec<usize> = vec![0; def.steps.len()];

    for (idx, step) in def.steps.iter().enumerate() {
        let mut seen_deps: HashSet<&str> = HashSet::with_capacity(step.depends_on.len());
        for dep in &step.depends_on {
            if !seen_deps.insert(dep.as_str()) {
                continue;
            }
            let Some(&dep_idx) = index_by_id.get(dep.as_str()) else {
                return Err(RuntimeError::InvalidInput(format!(
                    "workflow step '{}' depends on missing step '{}'",
                    step.id, dep
                )));
            };
            dependents[dep_idx].push(idx);
            in_degree[idx] += 1;
        }
    }

    let mut ready: BinaryHeap<Reverse<usize>> = BinaryHeap::new();
    for (idx, &degree) in in_degree.iter().enumerate() {
        if degree == 0 {
            ready.push(Reverse(idx));
        }
    }

    let mut order = Vec::with_capacity(def.steps.len());
    while let Some(Reverse(current)) = ready.pop() {
        order.push(def.steps[current].id.clone());
        for &next in &dependents[current] {
            in_degree[next] -= 1;
            if in_degree[next] == 0 {
                ready.push(Reverse(next));
            }
        }
    }

    if order.len() != def.steps.len() {
        let cyclic: Vec<&str> = def
            .steps
            .iter()
            .enumerate()
            .filter(|(idx, _)| in_degree[*idx] > 0)
            .map(|(_, step)| step.id.as_str())
            .collect();
        return Err(RuntimeError::InvalidInput(format!(
            "workflow DAG contains a cycle involving: {}",
            cyclic.join(", ")
        )));
    }

    Ok(order)
}

fn encode_hook_segment(segment: &str) -> String {
    let mut encoded = String::with_capacity(segment.len());
    for byte in segment.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'~') {
            encoded.push(*byte as char);
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

/// Derives the canonical workflow webhook hook id (`wf-<encoded_workflow>.<encoded_hook>`),
/// matching Milestone 1's `Workflows.ts` (`hookId`).
pub fn derive_webhook_hook_id(workflow_id: &str, hook_name: &str) -> RuntimeResult<String> {
    let wf = workflow_id.trim();
    let hook = hook_name.trim();
    if wf.is_empty() {
        return Err(RuntimeError::InvalidInput(
            "workflow_id must not be empty when deriving webhook hook id".to_owned(),
        ));
    }
    if hook.is_empty() {
        return Err(RuntimeError::InvalidInput(
            "hook_name must not be empty when deriving webhook hook id".to_owned(),
        ));
    }
    Ok(format!(
        "{WORKFLOW_HOOK_PREFIX}{}.{}",
        encode_hook_segment(wf),
        encode_hook_segment(hook)
    ))
}

/// Derives a workflow's webhook path (`/api/hooks/wf-...`) after verifying full-access
/// authorization per `docs/internals/04_environment-auth.md`.
pub fn webhook_path(
    workflow_id: &str,
    hook_name: &str,
    caller_is_full_access: bool,
) -> RuntimeResult<String> {
    authorize_workflow_mutation(caller_is_full_access)?;
    let hook_id = derive_webhook_hook_id(workflow_id, hook_name)?;
    Ok(format!("{WORKFLOW_WEBHOOK_ROUTE_PREFIX}/{hook_id}"))
}

#[derive(Debug, Default)]
struct WorkflowStoreState {
    workflows: BTreeMap<String, WorkflowDefinition>,
    runs: BTreeMap<String, WorkflowRun>,
}

/// In-memory or JSON state-directory store for workflow definitions (`workflows.json`) and runs
/// (`runs.json`).
#[derive(Debug)]
pub struct WorkflowStore {
    state_dir: Option<PathBuf>,
    state: RwLock<WorkflowStoreState>,
    progress_cache: Mutex<WorkflowProgressCache>,
}

impl WorkflowStore {
    /// Creates an ephemeral in-memory store with no filesystem backing.
    #[must_use]
    pub fn in_memory() -> Self {
        Self {
            state_dir: None,
            state: RwLock::new(WorkflowStoreState::default()),
            progress_cache: Mutex::new(WorkflowProgressCache::new()),
        }
    }

    /// Opens (or initializes) a JSON-backed store in `state_dir`, loading existing
    /// `workflows.json` and `runs.json` if present.
    pub fn open(state_dir: impl Into<PathBuf>) -> RuntimeResult<Self> {
        let dir = state_dir.into();
        fs::create_dir_all(&dir)?;

        let workflows_list: Vec<WorkflowDefinition> =
            load_json_list(&dir.join(WORKFLOWS_FILENAME))?;
        let runs_list: Vec<WorkflowRun> = load_json_list(&dir.join(RUNS_FILENAME))?;

        let workflows = workflows_list
            .into_iter()
            .map(|def| (def.id.clone(), def))
            .collect();
        let runs = runs_list
            .into_iter()
            .map(|run| (run.run_id.clone(), run))
            .collect();

        Ok(Self {
            state_dir: Some(dir),
            state: RwLock::new(WorkflowStoreState { workflows, runs }),
            progress_cache: Mutex::new(WorkflowProgressCache::new()),
        })
    }

    /// Returns the backing state directory, or `None` for in-memory stores.
    #[must_use]
    pub fn state_dir(&self) -> Option<&Path> {
        self.state_dir.as_deref()
    }

    fn persist_workflows(
        &self,
        workflows: &BTreeMap<String, WorkflowDefinition>,
    ) -> RuntimeResult<()> {
        let Some(ref dir) = self.state_dir else {
            return Ok(());
        };
        let list: Vec<&WorkflowDefinition> = workflows.values().collect();
        write_json_atomic(dir, WORKFLOWS_FILENAME, &list)
    }

    fn persist_runs(&self, runs: &BTreeMap<String, WorkflowRun>) -> RuntimeResult<()> {
        let Some(ref dir) = self.state_dir else {
            return Ok(());
        };
        let list: Vec<&WorkflowRun> = runs.values().collect();
        write_json_atomic(dir, RUNS_FILENAME, &list)
    }
}

fn load_json_list<T: for<'de> Deserialize<'de>>(path: &Path) -> RuntimeResult<Vec<T>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let bytes = fs::read(path)?;
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let items: Vec<T> = serde_json::from_slice(&bytes)?;
    Ok(items)
}

fn write_json_atomic<T: Serialize>(dir: &Path, filename: &str, value: &T) -> RuntimeResult<()> {
    fs::create_dir_all(dir)?;
    let bytes = serde_json::to_vec_pretty(value)?;
    let target = dir.join(filename);
    let tmp = dir.join(format!("{filename}.{}.tmp", Uuid::new_v4()));
    fs::write(&tmp, &bytes)?;
    if let Err(err) = fs::rename(&tmp, &target) {
        let _ = fs::remove_file(&tmp);
        return Err(RuntimeError::Io(err));
    }
    Ok(())
}

/// Service orchestrating workflow definition storage, DAG validation, run creation, step
/// transitions, webhook path derivation, and authorization enforcement.
#[derive(Debug, Clone)]
pub struct WorkflowService {
    store: Arc<WorkflowStore>,
}

impl WorkflowService {
    /// Wraps an existing [`WorkflowStore`].
    #[must_use]
    pub fn new(store: Arc<WorkflowStore>) -> Self {
        Self { store }
    }

    /// Creates a service backed by an in-memory [`WorkflowStore`].
    #[must_use]
    pub fn in_memory() -> Self {
        Self::new(Arc::new(WorkflowStore::in_memory()))
    }

    /// Opens a service backed by JSON files in `state_dir`.
    pub fn open(state_dir: impl Into<PathBuf>) -> RuntimeResult<Self> {
        Ok(Self::new(Arc::new(WorkflowStore::open(state_dir)?)))
    }

    /// Returns the underlying [`WorkflowStore`].
    #[must_use]
    pub fn store(&self) -> &Arc<WorkflowStore> {
        &self.store
    }

    /// Validates and persists a workflow definition, returning its topological step order.
    ///
    /// Requires full-access authorization.
    pub fn save_definition(
        &self,
        def: WorkflowDefinition,
        caller_is_full_access: bool,
    ) -> RuntimeResult<Vec<String>> {
        authorize_workflow_mutation(caller_is_full_access)?;
        if def.id.trim().is_empty() {
            return Err(RuntimeError::InvalidInput(
                "workflow id must not be empty".to_owned(),
            ));
        }
        if def.name.trim().is_empty() {
            return Err(RuntimeError::InvalidInput(
                "workflow name must not be empty".to_owned(),
            ));
        }
        let order = validate_workflow_dag(&def)?;

        let mut guard = self.store.state.write();
        let state = &mut *guard;
        let def_id = def.id.clone();
        let previous = state.workflows.insert(def_id.clone(), def);
        if let Err(err) = self.store.persist_workflows(&state.workflows) {
            if let Some(prev) = previous {
                state.workflows.insert(prev.id.clone(), prev);
            } else {
                state.workflows.remove(&def_id);
            }
            return Err(err);
        }
        Ok(order)
    }

    /// Removes a workflow definition by id, returning `true` when it existed.
    ///
    /// Requires full-access authorization.
    pub fn delete_definition(
        &self,
        workflow_id: &str,
        caller_is_full_access: bool,
    ) -> RuntimeResult<bool> {
        authorize_workflow_mutation(caller_is_full_access)?;

        let mut guard = self.store.state.write();
        let state = &mut *guard;
        let Some(removed) = state.workflows.remove(workflow_id) else {
            return Ok(false);
        };
        if let Err(err) = self.store.persist_workflows(&state.workflows) {
            state.workflows.insert(removed.id.clone(), removed);
            return Err(err);
        }
        Ok(true)
    }

    /// Reads one workflow definition by id (allowed for narrower callers).
    #[must_use]
    pub fn get_definition(&self, workflow_id: &str) -> Option<WorkflowDefinition> {
        self.store.state.read().workflows.get(workflow_id).cloned()
    }

    /// Lists all workflow definitions sorted by id (allowed for narrower callers).
    #[must_use]
    pub fn list_definitions(&self) -> Vec<WorkflowDefinition> {
        self.store
            .state
            .read()
            .workflows
            .values()
            .cloned()
            .collect()
    }

    /// Derives the webhook path for a registered workflow, enforcing full-access authorization.
    pub fn webhook_path(
        &self,
        workflow_id: &str,
        hook_name: Option<&str>,
        caller_is_full_access: bool,
    ) -> RuntimeResult<String> {
        authorize_workflow_mutation(caller_is_full_access)?;
        let guard = self.store.state.read();
        let Some(def) = guard.workflows.get(workflow_id) else {
            return Err(RuntimeError::NotFound(format!(
                "workflow '{workflow_id}' not found"
            )));
        };
        let resolved_hook = hook_name
            .or(def.webhook_hook_name.as_deref())
            .unwrap_or("default");
        webhook_path(&def.id, resolved_hook, caller_is_full_access)
    }

    /// Creates and persists a new [`WorkflowRun`] in `Pending` state for `workflow_id`.
    ///
    /// Requires full-access authorization.
    pub fn create_run(
        &self,
        workflow_id: &str,
        input: Option<Value>,
        caller_is_full_access: bool,
    ) -> RuntimeResult<WorkflowRun> {
        authorize_workflow_mutation(caller_is_full_access)?;

        let mut guard = self.store.state.write();
        let state = &mut *guard;
        let Some(def) = state.workflows.get(workflow_id) else {
            return Err(RuntimeError::NotFound(format!(
                "workflow '{workflow_id}' not found"
            )));
        };
        let execution_order = validate_workflow_dag(def)?;
        let now = now_utc_iso();
        let steps = execution_order
            .iter()
            .map(|step_id| WorkflowStepState {
                step_id: step_id.clone(),
                status: WorkflowStepStatus::Pending,
                started_at: None,
                ended_at: None,
                output: None,
                error: None,
            })
            .collect();

        let run = WorkflowRun {
            run_id: format!("wf-run-{}", Uuid::new_v4()),
            workflow_id: def.id.clone(),
            workflow_version: def.version,
            status: WorkflowRunStatus::Pending,
            execution_order,
            steps,
            input,
            error: None,
            created_at: now.clone(),
            updated_at: now,
            ended_at: None,
        };

        state.runs.insert(run.run_id.clone(), run.clone());
        if let Err(err) = self.store.persist_runs(&state.runs) {
            state.runs.remove(&run.run_id);
            return Err(err);
        }
        self.store.progress_cache.lock().mark_dirty(&run.run_id);
        Ok(run)
    }

    /// Reads one workflow run by id (explicitly allowed for narrower callers).
    #[must_use]
    pub fn get_run(&self, run_id: &str) -> Option<WorkflowRun> {
        self.store.state.read().runs.get(run_id).cloned()
    }

    /// Lists workflow runs, optionally filtered by `workflow_id` (explicitly allowed for narrower
    /// callers).
    #[must_use]
    pub fn list_runs(&self, workflow_id: Option<&str>) -> Vec<WorkflowRun> {
        self.store
            .state
            .read()
            .runs
            .values()
            .filter(|run| workflow_id.is_none_or(|wf| run.workflow_id == wf))
            .cloned()
            .collect()
    }

    /// Lists at most `limit` newest workflow runs (compacting oversized step outputs for list
    /// payloads) and reports omitted counts when more matching runs exist.
    #[must_use]
    pub fn list_runs_bounded(
        &self,
        workflow_id: Option<&str>,
        limit: usize,
    ) -> BoundedWorkflowRuns {
        let mut matching = self.list_runs(workflow_id);
        matching.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.run_id.cmp(&left.run_id))
        });

        let kept = limit.min(matching.len());
        let omitted = matching.split_off(kept);
        let unlisted = if omitted.is_empty() {
            None
        } else {
            let waiting = omitted
                .iter()
                .filter(|run| !run.status.is_terminal())
                .count();
            Some(WorkflowRunsUnlisted {
                runs: omitted.len(),
                questions: waiting,
            })
        };
        let runs = matching.into_iter().map(compact_run_for_list).collect();
        BoundedWorkflowRuns { runs, unlisted }
    }

    /// Computes or reuses cached progress snapshots for matching workflow runs.
    #[must_use]
    pub fn progress_snapshot(
        &self,
        workflow_id: Option<&str>,
    ) -> HashMap<String, WorkflowRunProgress> {
        let runs = self.list_runs(workflow_id);
        self.store.progress_cache.lock().refresh(&runs)
    }

    /// Returns the total number of per-run progress recomputations performed by this service.
    #[must_use]
    pub fn progress_recomputations(&self) -> usize {
        self.store.progress_cache.lock().recomputations()
    }

    /// Updates a run's top-level status.
    ///
    /// Requires full-access authorization and refuses transitions out of terminal states.
    pub fn transition_run_status(
        &self,
        run_id: &str,
        status: WorkflowRunStatus,
        error: Option<String>,
        caller_is_full_access: bool,
    ) -> RuntimeResult<WorkflowRun> {
        authorize_workflow_mutation(caller_is_full_access)?;

        let mut guard = self.store.state.write();
        let state = &mut *guard;
        let Some(existing) = state.runs.get(run_id) else {
            return Err(RuntimeError::NotFound(format!(
                "workflow run '{run_id}' not found"
            )));
        };
        if existing.status.is_terminal() {
            return Err(RuntimeError::Conflict(format!(
                "workflow run '{run_id}' is already in terminal state {:?}",
                existing.status
            )));
        }

        let mut updated = existing.clone();
        let now = now_utc_iso();
        updated.status = status;
        if let Some(err_msg) = error {
            updated.error = Some(err_msg);
        }
        updated.updated_at = now.clone();
        if status.is_terminal() {
            updated.ended_at = Some(now);
        }

        let previous = state.runs.insert(run_id.to_owned(), updated.clone());
        if let Err(err) = self.store.persist_runs(&state.runs) {
            if let Some(prev) = previous {
                state.runs.insert(run_id.to_owned(), prev);
            }
            return Err(err);
        }
        self.store.progress_cache.lock().mark_dirty(run_id);
        Ok(updated)
    }

    /// Transitions a single step within a run and advances overall run status accordingly.
    ///
    /// Requires full-access authorization. Enforces DAG dependency completion before a step can
    /// start or complete, auto-transitions `Pending` runs to `Running`, marks runs `Failed` on
    /// step failure, and marks runs `Completed` once all steps finish.
    pub fn transition_step(
        &self,
        run_id: &str,
        step_id: &str,
        status: WorkflowStepStatus,
        output: Option<Value>,
        error: Option<String>,
        caller_is_full_access: bool,
    ) -> RuntimeResult<WorkflowRun> {
        authorize_workflow_mutation(caller_is_full_access)?;

        let mut guard = self.store.state.write();
        let state = &mut *guard;
        let Some(existing) = state.runs.get(run_id) else {
            return Err(RuntimeError::NotFound(format!(
                "workflow run '{run_id}' not found"
            )));
        };
        if existing.status.is_terminal() {
            return Err(RuntimeError::Conflict(format!(
                "workflow run '{run_id}' is already in terminal state {:?}",
                existing.status
            )));
        }

        if matches!(
            status,
            WorkflowStepStatus::Running | WorkflowStepStatus::Completed
        ) && let Some(def) = state.workflows.get(&existing.workflow_id)
            && let Some(step_def) = def.steps.iter().find(|step| step.id == step_id)
        {
            for dep in &step_def.depends_on {
                let satisfied = existing
                    .steps
                    .iter()
                    .find(|step| step.step_id == *dep)
                    .is_some_and(|step| {
                        matches!(
                            step.status,
                            WorkflowStepStatus::Completed | WorkflowStepStatus::Skipped
                        )
                    });
                if !satisfied {
                    return Err(RuntimeError::Conflict(format!(
                        "workflow step '{step_id}' cannot enter {status:?} before dependency '{dep}' completes"
                    )));
                }
            }
        }

        let mut updated = existing.clone();
        let now = now_utc_iso();
        let Some(step_state) = updated
            .steps
            .iter_mut()
            .find(|step| step.step_id == step_id)
        else {
            return Err(RuntimeError::NotFound(format!(
                "step '{step_id}' not found in workflow run '{run_id}'"
            )));
        };

        step_state.status = status;
        if status == WorkflowStepStatus::Running && step_state.started_at.is_none() {
            step_state.started_at = Some(now.clone());
        }
        if status.is_terminal() {
            if step_state.started_at.is_none() {
                step_state.started_at = Some(now.clone());
            }
            step_state.ended_at = Some(now.clone());
        }
        if let Some(value) = output {
            step_state.output = Some(value);
        }
        if let Some(err_msg) = error.clone() {
            step_state.error = Some(err_msg);
        }

        updated.updated_at = now.clone();
        match status {
            WorkflowStepStatus::Running => {
                if updated.status == WorkflowRunStatus::Pending {
                    updated.status = WorkflowRunStatus::Running;
                }
            }
            WorkflowStepStatus::Failed => {
                updated.status = WorkflowRunStatus::Failed;
                updated.error = error.or_else(|| Some(format!("step '{step_id}' failed")));
                updated.ended_at = Some(now);
            }
            WorkflowStepStatus::Cancelled => {
                updated.status = WorkflowRunStatus::Cancelled;
                updated.error = error.or_else(|| Some(format!("step '{step_id}' cancelled")));
                updated.ended_at = Some(now);
            }
            WorkflowStepStatus::Completed | WorkflowStepStatus::Skipped => {
                let all_done = updated.steps.iter().all(|step| {
                    matches!(
                        step.status,
                        WorkflowStepStatus::Completed | WorkflowStepStatus::Skipped
                    )
                });
                if all_done {
                    updated.status = WorkflowRunStatus::Completed;
                    updated.ended_at = Some(now);
                } else if updated.status == WorkflowRunStatus::Pending {
                    updated.status = WorkflowRunStatus::Running;
                }
            }
            WorkflowStepStatus::Pending => {}
        }

        let previous = state.runs.insert(run_id.to_owned(), updated.clone());
        if let Err(err) = self.store.persist_runs(&state.runs) {
            if let Some(prev) = previous {
                state.runs.insert(run_id.to_owned(), prev);
            }
            return Err(err);
        }
        self.store.progress_cache.lock().mark_dirty(run_id);
        Ok(updated)
    }

    /// Cancels an active run and marks any non-terminal steps as `Cancelled`.
    ///
    /// Requires full-access authorization.
    pub fn cancel_run(
        &self,
        run_id: &str,
        reason: Option<String>,
        caller_is_full_access: bool,
    ) -> RuntimeResult<WorkflowRun> {
        authorize_workflow_mutation(caller_is_full_access)?;

        let mut guard = self.store.state.write();
        let state = &mut *guard;
        let Some(existing) = state.runs.get(run_id) else {
            return Err(RuntimeError::NotFound(format!(
                "workflow run '{run_id}' not found"
            )));
        };
        if existing.status.is_terminal() {
            return Err(RuntimeError::Conflict(format!(
                "workflow run '{run_id}' is already in terminal state {:?}",
                existing.status
            )));
        }

        let mut updated = existing.clone();
        let now = now_utc_iso();
        updated.status = WorkflowRunStatus::Cancelled;
        updated.error = reason;
        updated.updated_at = now.clone();
        updated.ended_at = Some(now.clone());
        for step in &mut updated.steps {
            if !step.status.is_terminal() {
                step.status = WorkflowStepStatus::Cancelled;
                step.ended_at = Some(now.clone());
            }
        }

        let previous = state.runs.insert(run_id.to_owned(), updated.clone());
        if let Err(err) = self.store.persist_runs(&state.runs) {
            if let Some(prev) = previous {
                state.runs.insert(run_id.to_owned(), prev);
            }
            return Err(err);
        }
        self.store.progress_cache.lock().mark_dirty(run_id);
        Ok(updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_def(id: &str) -> WorkflowDefinition {
        WorkflowDefinition {
            id: id.to_owned(),
            name: format!("Workflow {id}"),
            version: 1,
            description: None,
            steps: vec![
                WorkflowStep {
                    id: "step-a".to_owned(),
                    name: "Step A".to_owned(),
                    kind: "step".to_owned(),
                    depends_on: Vec::new(),
                    prompt: None,
                    config: None,
                },
                WorkflowStep {
                    id: "step-b".to_owned(),
                    name: "Step B".to_owned(),
                    kind: "step".to_owned(),
                    depends_on: vec!["step-a".to_owned()],
                    prompt: None,
                    config: None,
                },
            ],
            webhook_hook_name: None,
            enabled: true,
        }
    }

    #[test]
    fn list_runs_bounded_caps_entries_and_compacts_large_outputs() {
        let service = WorkflowService::in_memory();
        service
            .save_definition(sample_def("wf-bound"), true)
            .expect("save workflow");

        let huge_output = json!({ "summary": "x".repeat(LISTED_RESULT_MAX_BYTES + 500) });
        for _ in 0..5 {
            let run = service
                .create_run("wf-bound", None, true)
                .expect("create run");
            service
                .transition_step(
                    &run.run_id,
                    "step-a",
                    WorkflowStepStatus::Completed,
                    Some(huge_output.clone()),
                    None,
                    true,
                )
                .expect("complete step with huge output");
        }

        let bounded = service.list_runs_bounded(Some("wf-bound"), 2);
        assert_eq!(bounded.runs.len(), 2);
        assert_eq!(
            bounded.unlisted,
            Some(WorkflowRunsUnlisted {
                runs: 3,
                questions: 3,
            })
        );

        let compacted = bounded
            .runs
            .iter()
            .flat_map(|run| run.steps.iter())
            .find_map(|step| step.output.as_ref())
            .expect("compacted output present");
        let compacted_json = serde_json::to_string(compacted).expect("serialize compacted");
        assert!(compacted_json.len() <= LISTED_RESULT_MAX_BYTES);
    }

    #[test]
    fn progress_cache_reuses_unchanged_runs_and_recomputes_dirty_ones() {
        let service = WorkflowService::in_memory();
        service
            .save_definition(sample_def("wf-progress"), true)
            .expect("save workflow");

        let run1 = service
            .create_run("wf-progress", None, true)
            .expect("create run1");
        let run2 = service
            .create_run("wf-progress", None, true)
            .expect("create run2");

        let first = service.progress_snapshot(None);
        assert_eq!(first.len(), 2);
        assert_eq!(service.progress_recomputations(), 2);

        // Refreshing with no run mutations must reuse both snapshots without recomputing.
        let second = service.progress_snapshot(None);
        assert_eq!(second, first);
        assert_eq!(service.progress_recomputations(), 2);

        // Mutating only run1 must recompute only run1 while reusing run2.
        service
            .transition_step(
                &run1.run_id,
                "step-a",
                WorkflowStepStatus::Completed,
                None,
                None,
                true,
            )
            .expect("complete step-a on run1");
        let third = service.progress_snapshot(None);
        assert_eq!(service.progress_recomputations(), 3);
        assert_eq!(third[&run1.run_id].completed_steps, 1);
        assert_eq!(third[&run2.run_id].completed_steps, 0);
    }

    #[test]
    fn engine_reload_retries_after_failed_start_and_preserves_unfinished_runs() {
        let mut state = WorkflowEngineReloadState::new();
        state.record_unfinished_runs(vec!["run-in-flight".to_owned()]);

        let mut next = BTreeMap::new();
        next.insert("wf-1".to_owned(), sample_def("wf-1"));

        // First boot fails: engine remains unstarted, pending defs are preserved, retry stays armed.
        assert!(!state.apply_reload(next.clone(), |_| Err("db busy".to_owned())));
        assert!(state.is_unstarted());
        assert!(state.needs_retry());
        assert_eq!(state.last_error(), Some("db busy"));
        assert_eq!(state.unfinished_runs(), &["run-in-flight".to_owned()]);
        assert!(state.effective_definitions().contains_key("wf-1"));

        // Retry succeeds once failure clears.
        assert!(state.retry_if_needed(|defs| {
            assert_eq!(defs.len(), 1);
            Ok(())
        }));
        assert!(!state.is_unstarted());
        assert!(!state.needs_retry());
        assert!(state.last_error().is_none());
        assert!(state.effective_definitions().contains_key("wf-1"));
    }

    #[tokio::test]
    async fn stalled_cancellation_cleanup_does_not_block_other_workflow_timeouts() {
        let cancelling = Arc::new(Mutex::new(HashSet::new()));
        let mut timed_out_handled = Vec::new();

        let report = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            sweep_workflow_runs(
                Arc::clone(&cancelling),
                vec!["run-stalled-cancel".to_owned()],
                vec!["run-timeout-a".to_owned(), "run-timeout-b".to_owned()],
                |_run_id| async {
                    std::future::pending::<()>().await;
                    Ok(())
                },
                |run_id| {
                    timed_out_handled.push(run_id);
                    async {}
                },
            ),
        )
        .await
        .expect("sweep must finish immediately despite stalled cancellation cleanup");

        assert_eq!(report.spawned_cleanups, vec!["run-stalled-cancel"]);
        assert_eq!(
            report.handled_timeouts,
            vec!["run-timeout-a", "run-timeout-b"]
        );
        assert_eq!(timed_out_handled, vec!["run-timeout-a", "run-timeout-b"]);
        assert!(cancelling.lock().contains("run-stalled-cancel"));
    }
}
