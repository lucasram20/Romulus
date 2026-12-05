//! The read model a decision sees, and the projection rows a decision writes back.
//!
//! [`OrchestrationStateView`] is built from the materialized projections before a command is
//! decided, so [`crate::decider::decide`] never touches the database. [`ProjectionDelta`] is what
//! the decision says those projections must become; the sink applies it inside the same transaction
//! as the events.

use rom_storage::stores::projections::{Checkpoint, Project, Turn, TurnItem, V2Thread};
use serde_json::{Map, Value};

use crate::events::{TurnItemStatus, TurnStatus};

/// A project as a decision reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectState {
    /// Stable project id.
    pub project_id: String,
    /// Display title.
    pub title: String,
    /// Absolute repository root.
    pub workspace_root: String,
    /// ISO-8601 creation time.
    pub created_at: String,
    /// ISO-8601 last-update time.
    pub updated_at: String,
    /// Archive time.
    pub archived_at: Option<String>,
    /// Pin time.
    pub pinned_at: Option<String>,
    /// Soft-delete time.
    pub deleted_at: Option<String>,
    /// `package.json` scripts snapshot, as JSON.
    pub scripts_json: String,
    /// Tracked folders, as JSON.
    pub tracked_folders_json: String,
    /// Default model selection, as JSON.
    pub default_model_selection_json: Option<String>,
    /// Default thread environment mode.
    pub default_thread_env_mode: Option<String>,
    /// Cached favicon path.
    pub favicon_path: Option<String>,
    /// Cached project icon, as JSON.
    pub project_icon_json: Option<String>,
    /// Whether new threads pull by default.
    pub auto_pull: bool,
    /// Whether the user renamed the project.
    pub has_custom_title: bool,
}

impl ProjectState {
    /// True when the project accepts thread work.
    #[must_use]
    pub fn is_live(&self) -> bool {
        self.deleted_at.is_none() && self.archived_at.is_none()
    }
}

/// A thread as a decision reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadState {
    /// Stable thread id.
    pub thread_id: String,
    /// Owning project id.
    pub project_id: String,
    /// Display title.
    pub title: String,
    /// Provider driver that runs its turns.
    pub provider: String,
    /// Provider instance that runs its turns.
    pub provider_instance_id: Option<String>,
    /// Runtime mode.
    pub runtime_mode: String,
    /// Interaction mode.
    pub interaction_mode: String,
    /// Provider-native thread currently holding the conversation.
    pub active_provider_thread_id: Option<String>,
    /// ISO-8601 creation time.
    pub created_at: String,
    /// ISO-8601 last-update time.
    pub updated_at: String,
    /// Archive time.
    pub archived_at: Option<String>,
    /// Soft-delete time.
    pub deleted_at: Option<String>,
    /// Pin time.
    pub pinned_at: Option<String>,
    /// Settlement time.
    pub settled_at: Option<String>,
    /// ISO-8601 instant the snooze ends.
    pub snoozed_until: Option<String>,
    /// Runs the thread was forked from.
    pub fork_run_ids: Vec<String>,
    /// Everything else the thread carries, kept verbatim so a roundtrip loses nothing.
    pub payload: Value,
}

impl ThreadState {
    /// True when the thread is neither archived nor deleted.
    #[must_use]
    pub fn is_live(&self) -> bool {
        self.deleted_at.is_none() && self.archived_at.is_none()
    }

    /// True when the thread is pinned.
    #[must_use]
    pub fn is_pinned(&self) -> bool {
        self.pinned_at.is_some()
    }

    /// True when the thread is settled.
    #[must_use]
    pub fn is_settled(&self) -> bool {
        self.settled_at.is_some()
    }
}

/// One turn as a decision reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnState {
    /// Stable run id.
    pub run_id: String,
    /// Owning thread id.
    pub thread_id: String,
    /// Position within the thread, starting at 1.
    pub ordinal: i64,
    /// Provider driver that ran the turn.
    pub provider: String,
    /// Provider instance the turn ran on.
    pub provider_instance_id: Option<String>,
    /// Provider-native thread the turn belongs to.
    pub provider_thread_id: Option<String>,
    /// Lifecycle state.
    pub status: TurnStatus,
    /// ISO-8601 request time.
    pub requested_at: String,
    /// ISO-8601 completion time.
    pub completed_at: Option<String>,
    /// Prompt the provider received.
    pub prompt: Option<String>,
    /// One-line result summary.
    pub summary: Option<String>,
}

/// One turn item as a decision reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnItemState {
    /// Stable item id.
    pub turn_item_id: String,
    /// Owning thread id.
    pub thread_id: String,
    /// Turn the item belongs to.
    pub run_id: Option<String>,
    /// Orchestration node the item belongs to.
    pub node_id: Option<String>,
    /// Item type, such as `assistant_message`.
    pub item_type: String,
    /// Position within the thread, starting at 0.
    pub ordinal: i64,
    /// Lifecycle state.
    pub status: TurnItemStatus,
    /// ISO-8601 last-update time.
    pub updated_at: String,
    /// Content accumulated so far.
    pub text: String,
}

/// One checkpoint as a decision reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckpointState {
    /// Stable checkpoint id.
    pub checkpoint_id: String,
    /// Owning thread id.
    pub thread_id: String,
    /// Scope the checkpoint belongs to.
    pub scope_id: String,
    /// Turn the checkpoint belongs to.
    pub run_id: Option<String>,
    /// Orchestration node the checkpoint belongs to.
    pub node_id: String,
    /// Ordinal within the scope.
    pub ordinal_within_scope: i64,
    /// Checkpoint status.
    pub status: String,
    /// ISO-8601 capture time.
    pub captured_at: String,
    /// Everything else the checkpoint carries.
    pub payload: Value,
}

/// Everything a decision may read, loaded from the projections in one snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrchestrationStateView {
    /// The project the command names, when it names one.
    pub project: Option<ProjectState>,
    /// The thread the command targets, when it targets one.
    pub thread: Option<ThreadState>,
    /// The thread's turns in ordinal order.
    pub turns: Vec<TurnState>,
    /// The thread's turn items in ordinal order.
    pub turn_items: Vec<TurnItemState>,
    /// The thread's checkpoints in capture order.
    pub checkpoints: Vec<CheckpointState>,
    /// Highest event sequence at the moment of the read.
    pub latest_sequence: i64,
}

impl OrchestrationStateView {
    /// The thread the command targets.
    #[must_use]
    pub fn thread_state(&self) -> Option<&ThreadState> {
        self.thread.as_ref()
    }

    /// The project the command names.
    #[must_use]
    pub fn project_state(&self) -> Option<&ProjectState> {
        self.project.as_ref()
    }

    /// One turn by run id.
    #[must_use]
    pub fn turn(&self, run_id: &str) -> Option<&TurnState> {
        self.turns.iter().find(|turn| turn.run_id == run_id)
    }

    /// One turn item by id.
    #[must_use]
    pub fn turn_item(&self, turn_item_id: &str) -> Option<&TurnItemState> {
        self.turn_items
            .iter()
            .find(|item| item.turn_item_id == turn_item_id)
    }

    /// One checkpoint by id.
    #[must_use]
    pub fn checkpoint(&self, checkpoint_id: &str) -> Option<&CheckpointState> {
        self.checkpoints
            .iter()
            .find(|checkpoint| checkpoint.checkpoint_id == checkpoint_id)
    }

    /// The turn that still owns the thread, if any.
    #[must_use]
    pub fn active_turn(&self) -> Option<&TurnState> {
        self.turns.iter().find(|turn| turn.status.is_active())
    }

    /// The ordinal a newly created turn takes.
    #[must_use]
    pub fn next_run_ordinal(&self) -> i64 {
        self.turns
            .iter()
            .map(|turn| turn.ordinal)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }

    /// The ordinal a newly created turn item takes.
    #[must_use]
    pub fn next_item_ordinal(&self) -> i64 {
        self.turn_items
            .iter()
            .map(|item| item.ordinal)
            .max()
            .unwrap_or(-1)
            .saturating_add(1)
    }

    /// How many checkpoints one scope already holds.
    #[must_use]
    pub fn scoped_checkpoint_count(&self, scope_id: &str) -> i64 {
        self.checkpoints
            .iter()
            .filter(|checkpoint| checkpoint.scope_id == scope_id)
            .count()
            .try_into()
            .unwrap_or(i64::MAX)
    }

    /// The ordinal a new checkpoint in `scope_id` takes.
    #[must_use]
    pub fn next_checkpoint_ordinal(&self, scope_id: &str) -> i64 {
        self.scoped_checkpoint_count(scope_id).saturating_add(1)
    }
}

/// The projection rows a decision wants materialized, as absolute values.
///
/// Absolute rather than incremental: replaying the same event twice therefore leaves the projection
/// unchanged, which is what makes a retried commit idempotent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectionDelta {
    /// Project rows to upsert.
    pub projects: Vec<ProjectState>,
    /// Thread rows to upsert.
    pub threads: Vec<ThreadState>,
    /// Turn rows to upsert.
    pub turns: Vec<TurnState>,
    /// Turn item rows to upsert.
    pub turn_items: Vec<TurnItemState>,
    /// Checkpoint rows to upsert.
    pub checkpoints: Vec<CheckpointState>,
}

impl ProjectionDelta {
    /// True when the delta writes nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.projects.is_empty()
            && self.threads.is_empty()
            && self.turns.is_empty()
            && self.turn_items.is_empty()
            && self.checkpoints.is_empty()
    }
}

fn payload_string(payload: &Value, key: &str) -> Option<String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

fn set_payload_string(payload: &mut Map<String, Value>, key: &str, value: Option<&str>) {
    match value {
        Some(value) => {
            payload.insert(key.to_owned(), Value::String(value.to_owned()));
        }
        None => {
            payload.remove(key);
        }
    }
}

fn object_payload(payload: &Value) -> Map<String, Value> {
    match payload {
        Value::Object(map) => map.clone(),
        _ => Map::new(),
    }
}

/// Converts a stored project row into the read model.
#[must_use]
pub fn project_state(row: Project) -> ProjectState {
    ProjectState {
        project_id: row.project_id,
        title: row.title,
        workspace_root: row.workspace_root,
        created_at: row.created_at,
        updated_at: row.updated_at,
        archived_at: row.archived_at,
        pinned_at: row.pinned_at,
        deleted_at: row.deleted_at,
        scripts_json: row.scripts_json,
        tracked_folders_json: row.tracked_folders_json,
        default_model_selection_json: row.default_model_selection_json,
        default_thread_env_mode: row.default_thread_env_mode,
        favicon_path: row.favicon_path,
        project_icon_json: row.project_icon_json,
        auto_pull: row.auto_pull,
        has_custom_title: row.has_custom_title,
    }
}

/// Builds the project row a projection delta writes.
#[must_use]
pub fn project_row(state: &ProjectState) -> Project {
    Project {
        project_id: state.project_id.clone(),
        title: state.title.clone(),
        workspace_root: state.workspace_root.clone(),
        scripts_json: state.scripts_json.clone(),
        created_at: state.created_at.clone(),
        updated_at: state.updated_at.clone(),
        deleted_at: state.deleted_at.clone(),
        default_model_selection_json: state.default_model_selection_json.clone(),
        default_thread_env_mode: state.default_thread_env_mode.clone(),
        favicon_path: state.favicon_path.clone(),
        auto_pull: state.auto_pull,
        project_icon_json: state.project_icon_json.clone(),
        pinned_at: state.pinned_at.clone(),
        archived_at: state.archived_at.clone(),
        has_custom_title: state.has_custom_title,
        tracked_folders_json: state.tracked_folders_json.clone(),
    }
}

/// Converts a stored V2 thread row into the read model.
///
/// Pin, settlement, and snooze live in `payload_json`, which is where the V2 thread table keeps the
/// parts of a thread that are not projection columns.
#[must_use]
pub fn thread_state(row: V2Thread) -> ThreadState {
    let payload = serde_json::from_str::<Value>(&row.payload_json).unwrap_or(Value::Null);
    ThreadState {
        pinned_at: payload_string(&payload, "pinnedAt"),
        settled_at: payload_string(&payload, "settledAt"),
        snoozed_until: payload_string(&payload, "snoozedUntil"),
        fork_run_ids: row
            .fork_run_ids_json
            .as_deref()
            .and_then(|json| serde_json::from_str::<Vec<String>>(json).ok())
            .unwrap_or_default(),
        thread_id: row.thread_id,
        project_id: row.project_id,
        title: row.title,
        provider: row.default_provider,
        provider_instance_id: row.provider_instance_id,
        runtime_mode: row.runtime_mode,
        interaction_mode: row.interaction_mode,
        active_provider_thread_id: row.active_provider_thread_id,
        created_at: row.created_at,
        updated_at: row.updated_at,
        archived_at: row.archived_at,
        deleted_at: row.deleted_at,
        payload,
    }
}

/// Builds the V2 thread row a projection delta writes.
#[must_use]
pub fn thread_row(state: &ThreadState) -> V2Thread {
    let mut payload = object_payload(&state.payload);
    set_payload_string(&mut payload, "pinnedAt", state.pinned_at.as_deref());
    set_payload_string(&mut payload, "settledAt", state.settled_at.as_deref());
    set_payload_string(&mut payload, "snoozedUntil", state.snoozed_until.as_deref());
    let fork_run_ids_json = if state.fork_run_ids.is_empty() {
        None
    } else {
        serde_json::to_string(&state.fork_run_ids).ok()
    };
    V2Thread {
        thread_id: state.thread_id.clone(),
        project_id: state.project_id.clone(),
        title: state.title.clone(),
        default_provider: state.provider.clone(),
        runtime_mode: state.runtime_mode.clone(),
        interaction_mode: state.interaction_mode.clone(),
        active_provider_thread_id: state.active_provider_thread_id.clone(),
        created_at: state.created_at.clone(),
        updated_at: state.updated_at.clone(),
        archived_at: state.archived_at.clone(),
        deleted_at: state.deleted_at.clone(),
        payload_json: Value::Object(payload).to_string(),
        provider_instance_id: state.provider_instance_id.clone(),
        fork_run_ids_json,
    }
}

/// Converts a stored turn row into the read model.
#[must_use]
pub fn turn_state(row: Turn) -> TurnState {
    let payload = serde_json::from_str::<Value>(&row.payload_json).unwrap_or(Value::Null);
    TurnState {
        prompt: payload_string(&payload, "prompt"),
        summary: payload_string(&payload, "summary"),
        status: TurnStatus::parse(&row.status).unwrap_or_default(),
        run_id: row.run_id,
        thread_id: row.thread_id,
        ordinal: row.ordinal,
        provider: row.provider,
        provider_instance_id: row.provider_instance_id,
        provider_thread_id: row.provider_thread_id,
        requested_at: row.requested_at,
        completed_at: row.completed_at,
    }
}

/// Builds the turn row a projection delta writes.
#[must_use]
pub fn turn_row(state: &TurnState) -> Turn {
    let mut payload = Map::new();
    set_payload_string(&mut payload, "prompt", state.prompt.as_deref());
    set_payload_string(&mut payload, "summary", state.summary.as_deref());
    Turn {
        run_id: state.run_id.clone(),
        thread_id: state.thread_id.clone(),
        ordinal: state.ordinal,
        provider: state.provider.clone(),
        provider_thread_id: state.provider_thread_id.clone(),
        status: state.status.as_str().to_owned(),
        requested_at: state.requested_at.clone(),
        completed_at: state.completed_at.clone(),
        payload_json: Value::Object(payload).to_string(),
        provider_instance_id: state.provider_instance_id.clone(),
    }
}

/// Converts a stored turn item row into the read model.
#[must_use]
pub fn turn_item_state(row: TurnItem) -> TurnItemState {
    let payload = serde_json::from_str::<Value>(&row.payload_json).unwrap_or(Value::Null);
    TurnItemState {
        text: payload_string(&payload, "text").unwrap_or_default(),
        status: TurnItemStatus::parse(&row.status).unwrap_or_default(),
        turn_item_id: row.turn_item_id,
        thread_id: row.thread_id,
        run_id: row.run_id,
        node_id: row.node_id,
        item_type: row.item_type,
        ordinal: row.ordinal,
        updated_at: row.updated_at,
    }
}

/// Builds the turn item row a projection delta writes.
#[must_use]
pub fn turn_item_row(state: &TurnItemState) -> TurnItem {
    let mut payload = Map::new();
    payload.insert("text".to_owned(), Value::String(state.text.clone()));
    payload.insert("type".to_owned(), Value::String(state.item_type.clone()));
    TurnItem {
        turn_item_id: state.turn_item_id.clone(),
        thread_id: state.thread_id.clone(),
        run_id: state.run_id.clone(),
        node_id: state.node_id.clone(),
        provider_thread_id: None,
        provider_turn_id: None,
        parent_item_id: None,
        ordinal: state.ordinal,
        item_type: state.item_type.clone(),
        status: state.status.as_str().to_owned(),
        updated_at: state.updated_at.clone(),
        payload_json: Value::Object(payload).to_string(),
        inline_work_output: false,
    }
}

/// Converts a stored checkpoint row into the read model.
#[must_use]
pub fn checkpoint_state(row: Checkpoint) -> CheckpointState {
    let payload = serde_json::from_str::<Value>(&row.payload_json).unwrap_or(Value::Null);
    CheckpointState {
        checkpoint_id: row.checkpoint_id,
        thread_id: row.thread_id,
        scope_id: row.scope_id,
        run_id: row.run_id,
        node_id: row.node_id,
        ordinal_within_scope: row.ordinal_within_scope,
        status: row.status,
        captured_at: row.captured_at,
        payload,
    }
}

/// Builds the checkpoint row a projection delta writes.
#[must_use]
pub fn checkpoint_row(state: &CheckpointState) -> Checkpoint {
    Checkpoint {
        checkpoint_id: state.checkpoint_id.clone(),
        thread_id: state.thread_id.clone(),
        scope_id: state.scope_id.clone(),
        run_id: state.run_id.clone(),
        node_id: state.node_id.clone(),
        parent_checkpoint_id: None,
        ordinal_within_scope: state.ordinal_within_scope,
        app_run_ordinal: None,
        status: state.status.clone(),
        captured_at: state.captured_at.clone(),
        payload_json: state.payload.to_string(),
    }
}
