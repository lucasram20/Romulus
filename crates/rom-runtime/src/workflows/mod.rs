//! Workflows runtime: DAG validation, run lifecycle, JSON state persistence, and mode-ceiling
//! authorization guards.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{SecondsFormat, Utc};
use parking_lot::RwLock;
use rom_protocol::scopes::AuthMcpClientAccess;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::error::{RuntimeError, RuntimeResult};

/// Prefix distinguishing workflow hook ids from scheduled-task hook ids.
pub const WORKFLOW_HOOK_PREFIX: &str = "wf-";

/// Canonical HTTP path prefix for workflow and scheduled-task webhooks.
pub const WORKFLOW_WEBHOOK_ROUTE_PREFIX: &str = "/api/hooks";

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
}

impl WorkflowStore {
    /// Creates an ephemeral in-memory store with no filesystem backing.
    #[must_use]
    pub fn in_memory() -> Self {
        Self {
            state_dir: None,
            state: RwLock::new(WorkflowStoreState::default()),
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
        Ok(updated)
    }
}
