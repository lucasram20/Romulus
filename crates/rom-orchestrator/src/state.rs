//! The read model a decision sees, and the projection rows a decision writes back.
//!
//! [`OrchestrationStateView`] is built from the materialized projections before a command is
//! decided, so [`crate::decider::decide`] never touches the database. [`ProjectionDelta`] is what
//! the decision says those projections must become; the sink applies it inside the same transaction
//! as the events.

use rom_protocol::metrics::{ContextUsage, SubagentSummary, TurnTiming, TurnTokenUsage};
use rom_storage::stores::projections::{Checkpoint, Project, Turn, TurnItem, V2Thread};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::events::{ThreadActivity, TurnItemStatus, TurnStatus};

/// Thread payload key holding the live context-window occupancy.
pub const CONTEXT_USAGE_KEY: &str = "contextUsage";
/// Thread payload key holding the running turn's activity.
pub const ACTIVITY_KEY: &str = "activity";
/// Thread payload key holding the subagents the thread started.
pub const SUBAGENTS_KEY: &str = "subagents";
/// Thread payload key holding the latest finished turn's timing.
pub const LAST_TURN_TIMING_KEY: &str = "lastTurnTiming";
/// Thread payload key holding the latest finished turn's token usage.
pub const LAST_TURN_TOKEN_USAGE_KEY: &str = "lastTurnTokenUsage";
/// Turn payload key holding the turn's token usage.
pub const TURN_TOKEN_USAGE_KEY: &str = "turnTokenUsage";
/// Turn payload key holding the turn's timing.
pub const TURN_TIMING_KEY: &str = "timing";
/// Turn payload key holding the model the provider reported running the turn.
pub const TURN_MODEL_KEY: &str = "model";

/// What a thread's running turn is doing, as its payload stores it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadActivityState {
    /// The activity.
    #[serde(default)]
    pub state: ThreadActivity,
    /// Turn the activity belongs to.
    #[serde(default)]
    pub run_id: Option<String>,
    /// Short detail, such as the tool being run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// ISO-8601 time the activity began.
    #[serde(default)]
    pub updated_at: String,
}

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
    /// Context-window occupancy the provider last reported.
    pub context_usage: Option<ContextUsage>,
    /// What the running turn is doing; absent while idle.
    pub activity: Option<ThreadActivityState>,
    /// Subagents the thread started, newest last.
    pub subagents: Vec<SubagentSummary>,
    /// Timing of the latest finished turn.
    pub last_turn_timing: Option<TurnTiming>,
    /// Token usage of the latest finished turn.
    pub last_turn_token_usage: Option<TurnTokenUsage>,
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
    /// Token usage the provider reported.
    pub token_usage: Option<TurnTokenUsage>,
    /// Time to first output and output duration, measured locally.
    pub timing: Option<TurnTiming>,
    /// Model the provider reported running the turn.
    pub model: Option<String>,
    /// Everything else the turn carries, kept verbatim so a roundtrip loses nothing.
    pub payload: Value,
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

/// Decodes one typed payload member, ignoring a value of an unexpected shape.
fn payload_typed<T: DeserializeOwned>(payload: &Value, key: &str) -> Option<T> {
    payload
        .get(key)
        .and_then(|value| T::deserialize(value).ok())
}

/// Writes one typed payload member, but only when it differs from what `original` decodes to.
///
/// An unchanged value keeps its stored JSON byte for byte, so fields a Milestone 1 build wrote
/// under the same key, and that this build does not model, survive every upsert.
fn set_payload_typed<T>(
    payload: &mut Map<String, Value>,
    original: &Value,
    key: &str,
    value: Option<&T>,
) where
    T: Serialize + DeserializeOwned + PartialEq,
{
    if payload_typed::<T>(original, key).as_ref() == value {
        return;
    }
    match value.and_then(|value| serde_json::to_value(value).ok()) {
        Some(value) => {
            payload.insert(key.to_owned(), value);
        }
        None => {
            payload.remove(key);
        }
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
        context_usage: payload_typed(&payload, CONTEXT_USAGE_KEY),
        activity: payload_typed(&payload, ACTIVITY_KEY),
        subagents: payload_typed(&payload, SUBAGENTS_KEY).unwrap_or_default(),
        last_turn_timing: payload_typed(&payload, LAST_TURN_TIMING_KEY),
        last_turn_token_usage: payload_typed(&payload, LAST_TURN_TOKEN_USAGE_KEY),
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
    let original = &state.payload;
    set_payload_typed(
        &mut payload,
        original,
        CONTEXT_USAGE_KEY,
        state.context_usage.as_ref(),
    );
    set_payload_typed(
        &mut payload,
        original,
        ACTIVITY_KEY,
        state.activity.as_ref(),
    );
    set_payload_typed(
        &mut payload,
        original,
        SUBAGENTS_KEY,
        (!state.subagents.is_empty()).then_some(&state.subagents),
    );
    set_payload_typed(
        &mut payload,
        original,
        LAST_TURN_TIMING_KEY,
        state.last_turn_timing.as_ref(),
    );
    set_payload_typed(
        &mut payload,
        original,
        LAST_TURN_TOKEN_USAGE_KEY,
        state.last_turn_token_usage.as_ref(),
    );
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
        token_usage: payload_typed(&payload, TURN_TOKEN_USAGE_KEY),
        timing: payload_typed(&payload, TURN_TIMING_KEY),
        model: payload_typed(&payload, TURN_MODEL_KEY),
        status: TurnStatus::parse(&row.status).unwrap_or_default(),
        run_id: row.run_id,
        thread_id: row.thread_id,
        ordinal: row.ordinal,
        provider: row.provider,
        provider_instance_id: row.provider_instance_id,
        provider_thread_id: row.provider_thread_id,
        requested_at: row.requested_at,
        completed_at: row.completed_at,
        payload,
    }
}

/// Builds the turn row a projection delta writes.
///
/// Payload members this build does not model are carried over from the stored row unchanged.
#[must_use]
pub fn turn_row(state: &TurnState) -> Turn {
    let mut payload = object_payload(&state.payload);
    set_payload_string(&mut payload, "prompt", state.prompt.as_deref());
    set_payload_string(&mut payload, "summary", state.summary.as_deref());
    set_payload_typed(
        &mut payload,
        &state.payload,
        TURN_TOKEN_USAGE_KEY,
        state.token_usage.as_ref(),
    );
    set_payload_typed(
        &mut payload,
        &state.payload,
        TURN_TIMING_KEY,
        state.timing.as_ref(),
    );
    set_payload_typed(
        &mut payload,
        &state.payload,
        TURN_MODEL_KEY,
        state.model.as_ref(),
    );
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn stored_turn(payload: Value) -> Turn {
        Turn {
            run_id: "run-1".to_owned(),
            thread_id: "thread-1".to_owned(),
            ordinal: 1,
            provider: "codex".to_owned(),
            status: "running".to_owned(),
            requested_at: "2026-12-05T10:00:00.000Z".to_owned(),
            payload_json: payload.to_string(),
            ..Turn::default()
        }
    }

    fn row_payload(turn: &Turn) -> Value {
        serde_json::from_str(&turn.payload_json).expect("turn payload is JSON")
    }

    #[test]
    fn turn_rows_keep_unmodeled_payload_and_roundtrip_metrics() {
        // A Milestone 1 row carries members this build does not model.
        let legacy = json!({
            "prompt": "fix it",
            "attempts": [{ "id": "attempt-1" }],
            "turnTokenUsage": {
                "usageScope": "main_agent",
                "usageStatus": "complete",
                "inputTokens": 9,
                "outputTokens": 3,
                "hasSubagents": false,
                "models": ["gpt-6-astra"]
            }
        });
        let state = turn_state(stored_turn(legacy.clone()));
        assert_eq!(state.prompt.as_deref(), Some("fix it"));
        assert_eq!(state.token_usage.map(|usage| usage.input_tokens), Some(9));
        // Unchanged members, including the `models` list this build cannot decode, survive.
        assert_eq!(row_payload(&turn_row(&state)), legacy);

        let mut next = state;
        next.timing = Some(TurnTiming {
            first_output_ms: Some(250),
            output_ms: Some(4_000),
        });
        next.token_usage = Some(TurnTokenUsage::complete(20, 8));
        let written = row_payload(&turn_row(&next));
        assert_eq!(written["attempts"], legacy["attempts"]);
        assert_eq!(written[TURN_TIMING_KEY]["firstOutputMs"], 250);
        assert_eq!(written[TURN_TOKEN_USAGE_KEY]["inputTokens"], 20);

        let reread = turn_state(Turn {
            payload_json: written.to_string(),
            ..stored_turn(Value::Null)
        });
        assert_eq!(reread.timing, next.timing);
        assert_eq!(reread.token_usage, next.token_usage);
    }

    #[test]
    fn thread_rows_roundtrip_live_state_without_touching_other_members() {
        let stored = json!({
            "lineage": { "rootThreadId": "thread-1" },
            "pinnedAt": "2026-12-05T09:00:00.000Z"
        });
        let row = V2Thread {
            thread_id: "thread-1".to_owned(),
            project_id: "project-1".to_owned(),
            title: "Metrics".to_owned(),
            payload_json: stored.to_string(),
            ..V2Thread::default()
        };
        let mut state = thread_state(row);
        assert!(state.subagents.is_empty());
        assert_eq!(state.context_usage, None);
        assert_eq!(
            serde_json::from_str::<Value>(&thread_row(&state).payload_json).expect("json"),
            stored,
            "an unchanged thread writes back the same payload"
        );

        state.context_usage = Some(ContextUsage::new(1_000, Some(272_000), None));
        state.activity = Some(ThreadActivityState {
            state: ThreadActivity::Waiting,
            run_id: Some("run-1".to_owned()),
            detail: Some("Bash".to_owned()),
            updated_at: "2026-12-05T10:00:00.000Z".to_owned(),
        });
        state.subagents = vec![SubagentSummary {
            id: "node-1".to_owned(),
            status: "running".to_owned(),
            ..SubagentSummary::default()
        }];
        state.last_turn_timing = Some(TurnTiming {
            first_output_ms: Some(100),
            output_ms: None,
        });
        let written = thread_row(&state);
        let payload: Value = serde_json::from_str(&written.payload_json).expect("json");
        assert_eq!(payload["lineage"], stored["lineage"]);
        assert_eq!(payload[CONTEXT_USAGE_KEY]["maxTokens"], 272_000);
        assert_eq!(payload[ACTIVITY_KEY]["state"], "waiting");
        assert_eq!(payload[SUBAGENTS_KEY][0]["id"], "node-1");

        let reread = thread_state(written);
        assert_eq!(reread.context_usage, state.context_usage);
        assert_eq!(reread.activity, state.activity);
        assert_eq!(reread.subagents, state.subagents);
        assert_eq!(reread.last_turn_timing, state.last_turn_timing);

        // Clearing live state removes the members again.
        let mut idle = reread;
        idle.activity = None;
        idle.subagents.clear();
        let cleared: Value = serde_json::from_str(&thread_row(&idle).payload_json).expect("json");
        assert!(cleared.get(ACTIVITY_KEY).is_none());
        assert!(cleared.get(SUBAGENTS_KEY).is_none());
        assert_eq!(cleared["lineage"], stored["lineage"]);
    }
}
