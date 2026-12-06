//! Materialized projections: projects, threads, turns, turn items, checkpoints, messages, and the
//! effect outbox.
//!
//! Milestone 1 keeps two generations of projection tables side by side: the V1 `projection_*`
//! tables that shipped first, and the V2 `orchestration_v2_projection_*` tables that replaced them.
//! Both are still read during an in-place upgrade, so both are modelled here. Every upsert is
//! `ON CONFLICT ... DO UPDATE`, which is what makes replay idempotent: applying the same event
//! twice leaves the projection unchanged.

use rusqlite::{Connection, OptionalExtension};

use crate::error::{SqlResultExt, StorageResult};

/// A project row (`projection_projects`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Project {
    /// Stable project id.
    pub project_id: String,
    /// Display title.
    pub title: String,
    /// Absolute repository root.
    pub workspace_root: String,
    /// `package.json` scripts snapshot, as JSON.
    pub scripts_json: String,
    /// ISO-8601 creation time.
    pub created_at: String,
    /// ISO-8601 last-update time.
    pub updated_at: String,
    /// Soft-delete time.
    pub deleted_at: Option<String>,
    /// Default model selection, as JSON.
    pub default_model_selection_json: Option<String>,
    /// Default thread environment mode (`worktree`, `local`, ...).
    pub default_thread_env_mode: Option<String>,
    /// Cached favicon path.
    pub favicon_path: Option<String>,
    /// Whether new threads pull by default.
    pub auto_pull: bool,
    /// Cached project icon, as JSON.
    pub project_icon_json: Option<String>,
    /// Pin time.
    pub pinned_at: Option<String>,
    /// Archive time.
    pub archived_at: Option<String>,
    /// Whether the user renamed the project.
    pub has_custom_title: bool,
    /// Tracked folders, as JSON.
    pub tracked_folders_json: String,
}

/// A V1 thread shell row (`projection_threads`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Thread {
    /// Stable thread id.
    pub thread_id: String,
    /// Owning project id.
    pub project_id: String,
    /// Display title.
    pub title: String,
    /// Git branch the thread works on.
    pub branch: Option<String>,
    /// Worktree path the thread works in.
    pub worktree_path: Option<String>,
    /// Most recent turn id.
    pub latest_turn_id: Option<String>,
    /// ISO-8601 creation time.
    pub created_at: String,
    /// ISO-8601 last-update time.
    pub updated_at: String,
    /// Soft-delete time.
    pub deleted_at: Option<String>,
    /// Runtime mode (`full-access`, `approval-required`, ...).
    pub runtime_mode: String,
    /// Interaction mode (`default`, `plan`, ...).
    pub interaction_mode: String,
    /// Model selection, as JSON.
    pub model_selection_json: Option<String>,
    /// Archive time.
    pub archived_at: Option<String>,
    /// ISO-8601 time of the newest user message.
    pub latest_user_message_at: Option<String>,
    /// Outstanding approval count.
    pub pending_approval_count: i64,
    /// Outstanding user-input count.
    pub pending_user_input_count: i64,
    /// Whether an actionable proposed plan is waiting.
    pub has_actionable_proposed_plan: bool,
    /// Explicit settlement override.
    pub settled_override: Option<String>,
    /// Settlement time.
    pub settled_at: Option<String>,
    /// Snooze expiry.
    pub snoozed_until: Option<String>,
    /// Snooze start.
    pub snoozed_at: Option<String>,
    /// In-flight title-regeneration request id.
    pub title_regeneration_request_id: Option<String>,
    /// When title regeneration started.
    pub title_regeneration_started_at: Option<String>,
    /// Pin time.
    pub pinned_at: Option<String>,
    /// Pin ordering key.
    pub pin_order_key: Option<String>,
    /// Linked pull request, as JSON.
    pub linked_pull_request_json: Option<String>,
    /// Time the thread last became unsettled.
    pub unsettled_at: Option<String>,
    /// Branch pull request, as JSON.
    pub branch_pull_request_json: Option<String>,
    /// Active ordering key.
    pub active_order_key: Option<String>,
    /// Title-generation state, as JSON.
    pub title_state_json: Option<String>,
    /// When automatic settlement was disabled.
    pub auto_settle_disabled_at: Option<String>,
}

/// A V2 thread shell row (`orchestration_v2_projection_threads`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct V2Thread {
    /// Stable thread id.
    pub thread_id: String,
    /// Owning project id.
    pub project_id: String,
    /// Display title.
    pub title: String,
    /// Provider used for the next turn.
    pub default_provider: String,
    /// Runtime mode.
    pub runtime_mode: String,
    /// Interaction mode.
    pub interaction_mode: String,
    /// Provider thread the thread is currently attached to.
    pub active_provider_thread_id: Option<String>,
    /// ISO-8601 creation time.
    pub created_at: String,
    /// ISO-8601 last-update time.
    pub updated_at: String,
    /// Archive time.
    pub archived_at: Option<String>,
    /// Soft-delete time.
    pub deleted_at: Option<String>,
    /// Full thread payload, as JSON.
    pub payload_json: String,
    /// Provider instance the thread runs on.
    pub provider_instance_id: Option<String>,
    /// Forked run ids, as JSON.
    pub fork_run_ids_json: Option<String>,
}

/// One turn (`orchestration_v2_projection_runs`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Turn {
    /// Stable run id.
    pub run_id: String,
    /// Owning thread id.
    pub thread_id: String,
    /// Turn ordinal within the thread.
    pub ordinal: i64,
    /// Provider that ran the turn.
    pub provider: String,
    /// Provider thread used for the turn.
    pub provider_thread_id: Option<String>,
    /// Turn status (`queued`, `running`, `completed`, `failed`, ...).
    pub status: String,
    /// ISO-8601 request time.
    pub requested_at: String,
    /// ISO-8601 completion time.
    pub completed_at: Option<String>,
    /// Full turn payload, as JSON.
    pub payload_json: String,
    /// Provider instance used for the turn.
    pub provider_instance_id: Option<String>,
}

/// One turn item (`orchestration_v2_projection_turn_items`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnItem {
    /// Stable turn item id.
    pub turn_item_id: String,
    /// Owning thread id.
    pub thread_id: String,
    /// Turn the item belongs to.
    pub run_id: Option<String>,
    /// Orchestration node the item belongs to.
    pub node_id: Option<String>,
    /// Provider thread the item belongs to.
    pub provider_thread_id: Option<String>,
    /// Provider turn the item belongs to.
    pub provider_turn_id: Option<String>,
    /// Parent item, for nested items.
    pub parent_item_id: Option<String>,
    /// Item ordinal within the turn.
    pub ordinal: i64,
    /// Item type (`user_message`, `assistant_message`, `link_request`, ...).
    pub item_type: String,
    /// Item status (`waiting`, `completed`, ...).
    pub status: String,
    /// ISO-8601 last-update time.
    pub updated_at: String,
    /// Full item payload, as JSON.
    pub payload_json: String,
    /// Whether the item carries inline work output.
    pub inline_work_output: bool,
}

/// One checkpoint (`orchestration_v2_projection_checkpoints`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checkpoint {
    /// Stable checkpoint id.
    pub checkpoint_id: String,
    /// Owning thread id.
    pub thread_id: String,
    /// Checkpoint scope the checkpoint belongs to.
    pub scope_id: String,
    /// Run the checkpoint belongs to.
    pub run_id: Option<String>,
    /// Orchestration node the checkpoint belongs to.
    pub node_id: String,
    /// Parent checkpoint, for nested scopes.
    pub parent_checkpoint_id: Option<String>,
    /// Ordinal within the scope.
    pub ordinal_within_scope: i64,
    /// App-run ordinal the checkpoint advances.
    pub app_run_ordinal: Option<i64>,
    /// Checkpoint status.
    pub status: String,
    /// ISO-8601 capture time.
    pub captured_at: String,
    /// Full checkpoint payload, as JSON.
    pub payload_json: String,
}

/// One background effect (`orchestration_v2_effect_outbox`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effect {
    /// Stable effect id.
    pub effect_id: String,
    /// Command that enqueued the effect.
    pub command_id: String,
    /// Thread the effect belongs to.
    pub thread_id: String,
    /// Effect type, e.g. `worktree.create`.
    pub effect_type: String,
    /// Effect payload, as JSON.
    pub payload_json: String,
    /// `pending`, `running`, `succeeded`, `failed`, or `cancelled`.
    pub status: String,
    /// How many times the effect has been claimed.
    pub attempt_count: i64,
    /// ISO-8601 earliest time the effect may run.
    pub available_at: String,
    /// Who currently holds the lease.
    pub lease_owner: Option<String>,
    /// ISO-8601 lease expiry.
    pub lease_expires_at: Option<String>,
    /// ISO-8601 creation time.
    pub created_at: String,
    /// ISO-8601 last-update time.
    pub updated_at: String,
    /// ISO-8601 completion time.
    pub completed_at: Option<String>,
    /// Last failure detail.
    pub last_error: Option<String>,
}

/// One projection watermark (`orchestration_v2_projection_metadata`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectionMetadata {
    /// Projection name, e.g. `thread_shells`.
    pub projection_name: String,
    /// Projection schema version.
    pub schema_version: i64,
    /// Highest event sequence applied to the projection.
    pub last_sequence: i64,
    /// ISO-8601 last-update time.
    pub updated_at: String,
}

/// One V1 message row (`projection_thread_messages`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThreadMessage {
    /// Stable message id.
    pub message_id: String,
    /// Owning thread id.
    pub thread_id: String,
    /// Turn the message belongs to.
    pub turn_id: Option<String>,
    /// `user`, `assistant`, `system`, or `tool`.
    pub role: String,
    /// Message text.
    pub text: String,
    /// Whether the message is still streaming.
    pub is_streaming: bool,
    /// ISO-8601 creation time.
    pub created_at: String,
    /// ISO-8601 last-update time.
    pub updated_at: String,
    /// Attachments, as JSON.
    pub attachments_json: Option<String>,
    /// Message context, as JSON.
    pub context_json: Option<String>,
}

const PROJECT_COLUMNS: &str = "project_id, title, workspace_root, scripts_json, created_at, \
     updated_at, deleted_at, default_model_selection_json, default_thread_env_mode, favicon_path, \
     auto_pull, project_icon_json, pinned_at, archived_at, has_custom_title, tracked_folders_json";

const THREAD_COLUMNS: &str = "thread_id, project_id, title, branch, worktree_path, latest_turn_id, \
     created_at, updated_at, deleted_at, runtime_mode, interaction_mode, model_selection_json, \
     archived_at, latest_user_message_at, pending_approval_count, pending_user_input_count, \
     has_actionable_proposed_plan, settled_override, settled_at, snoozed_until, snoozed_at, \
     title_regeneration_request_id, title_regeneration_started_at, pinned_at, pin_order_key, \
     linked_pull_request_json, unsettled_at, branch_pull_request_json, active_order_key, \
     title_state_json, auto_settle_disabled_at";

const V2_THREAD_COLUMNS: &str = "thread_id, project_id, title, default_provider, runtime_mode, \
     interaction_mode, active_provider_thread_id, created_at, updated_at, archived_at, deleted_at, \
     payload_json, provider_instance_id, fork_run_ids_json";

const TURN_COLUMNS: &str = "run_id, thread_id, ordinal, provider, provider_thread_id, status, \
     requested_at, completed_at, payload_json, provider_instance_id";

const TURN_ITEM_COLUMNS: &str = "turn_item_id, thread_id, run_id, node_id, provider_thread_id, \
     provider_turn_id, parent_item_id, ordinal, type, status, updated_at, payload_json, \
     inline_work_output";

const CHECKPOINT_COLUMNS: &str = "checkpoint_id, thread_id, scope_id, run_id, node_id, \
     parent_checkpoint_id, ordinal_within_scope, app_run_ordinal, status, captured_at, \
     payload_json";

const EFFECT_COLUMNS: &str = "effect_id, command_id, thread_id, effect_type, payload_json, status, \
     attempt_count, available_at, lease_owner, lease_expires_at, created_at, updated_at, \
     completed_at, last_error";

const MESSAGE_COLUMNS: &str = "message_id, thread_id, turn_id, role, text, is_streaming, \
     created_at, updated_at, attachments_json, context_json";

// ---------------------------------------------------------------- projects

/// Inserts or replaces a project row.
pub fn upsert_project(connection: &Connection, project: &Project) -> StorageResult<()> {
    connection
        .execute(
            "INSERT INTO projection_projects (project_id, title, workspace_root, scripts_json,
                 created_at, updated_at, deleted_at, default_model_selection_json,
                 default_thread_env_mode, favicon_path, auto_pull, project_icon_json, pinned_at,
                 archived_at, has_custom_title, tracked_folders_json)
             VALUES (:project_id, :title, :workspace_root, :scripts_json, :created_at, :updated_at,
                 :deleted_at, :default_model_selection_json, :default_thread_env_mode,
                 :favicon_path, :auto_pull, :project_icon_json, :pinned_at, :archived_at,
                 :has_custom_title, :tracked_folders_json)
             ON CONFLICT (project_id) DO UPDATE SET
                 title = excluded.title,
                 workspace_root = excluded.workspace_root,
                 scripts_json = excluded.scripts_json,
                 updated_at = excluded.updated_at,
                 deleted_at = excluded.deleted_at,
                 default_model_selection_json = excluded.default_model_selection_json,
                 default_thread_env_mode = excluded.default_thread_env_mode,
                 favicon_path = excluded.favicon_path,
                 auto_pull = excluded.auto_pull,
                 project_icon_json = excluded.project_icon_json,
                 pinned_at = excluded.pinned_at,
                 archived_at = excluded.archived_at,
                 has_custom_title = excluded.has_custom_title,
                 tracked_folders_json = excluded.tracked_folders_json",
            rusqlite::named_params! {
                ":project_id": project.project_id,
                ":title": project.title,
                ":workspace_root": project.workspace_root,
                ":scripts_json": project.scripts_json,
                ":created_at": project.created_at,
                ":updated_at": project.updated_at,
                ":deleted_at": project.deleted_at,
                ":default_model_selection_json": project.default_model_selection_json,
                ":default_thread_env_mode": project.default_thread_env_mode,
                ":favicon_path": project.favicon_path,
                ":auto_pull": project.auto_pull,
                ":project_icon_json": project.project_icon_json,
                ":pinned_at": project.pinned_at,
                ":archived_at": project.archived_at,
                ":has_custom_title": project.has_custom_title,
                ":tracked_folders_json": project.tracked_folders_json,
            },
        )
        .sql("upsert project projection")?;
    Ok(())
}

fn map_project(row: &rusqlite::Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        project_id: row.get("project_id")?,
        title: row.get("title")?,
        workspace_root: row.get("workspace_root")?,
        scripts_json: row.get("scripts_json")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        deleted_at: row.get("deleted_at")?,
        default_model_selection_json: row.get("default_model_selection_json")?,
        default_thread_env_mode: row.get("default_thread_env_mode")?,
        favicon_path: row.get("favicon_path")?,
        auto_pull: row.get("auto_pull")?,
        project_icon_json: row.get("project_icon_json")?,
        pinned_at: row.get("pinned_at")?,
        archived_at: row.get("archived_at")?,
        has_custom_title: row.get("has_custom_title")?,
        tracked_folders_json: row.get("tracked_folders_json")?,
    })
}

/// Reads one project.
pub fn get_project(connection: &Connection, project_id: &str) -> StorageResult<Option<Project>> {
    connection
        .query_row(
            &format!("SELECT {PROJECT_COLUMNS} FROM projection_projects WHERE project_id = ?1"),
            [project_id],
            map_project,
        )
        .optional()
        .sql("read project projection")
}

/// Lists every project, most recently updated first.
pub fn list_projects(connection: &Connection) -> StorageResult<Vec<Project>> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT {PROJECT_COLUMNS} FROM projection_projects
             ORDER BY updated_at DESC, project_id ASC"
        ))
        .sql("prepare project listing")?;
    let rows = statement
        .query_map([], map_project)
        .sql("list project projections")?;
    let mut projects = Vec::new();
    for row in rows {
        projects.push(row.sql("decode project projection")?);
    }
    Ok(projects)
}

/// Lists the projects that are neither deleted nor archived.
pub fn list_active_projects(connection: &Connection) -> StorageResult<Vec<Project>> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT {PROJECT_COLUMNS} FROM projection_projects
             WHERE deleted_at IS NULL AND archived_at IS NULL
             ORDER BY updated_at DESC, project_id ASC"
        ))
        .sql("prepare active project listing")?;
    let rows = statement
        .query_map([], map_project)
        .sql("list active project projections")?;
    let mut projects = Vec::new();
    for row in rows {
        projects.push(row.sql("decode project projection")?);
    }
    Ok(projects)
}

/// Soft-deletes a project, returning `false` when it was already gone.
pub fn soft_delete_project(
    connection: &Connection,
    project_id: &str,
    deleted_at: &str,
) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "UPDATE projection_projects SET deleted_at = :deleted_at, updated_at = :deleted_at
             WHERE project_id = :project_id AND deleted_at IS NULL",
            rusqlite::named_params! { ":project_id": project_id, ":deleted_at": deleted_at },
        )
        .sql("soft delete project projection")?;
    Ok(changed == 1)
}

// ---------------------------------------------------------------- V1 threads

/// Inserts or replaces a V1 thread shell row.
pub fn upsert_thread(connection: &Connection, thread: &Thread) -> StorageResult<()> {
    connection
        .execute(
            "INSERT INTO projection_threads (thread_id, project_id, title, branch, worktree_path,
                 latest_turn_id, created_at, updated_at, deleted_at, runtime_mode, interaction_mode,
                 model_selection_json, archived_at, latest_user_message_at, pending_approval_count,
                 pending_user_input_count, has_actionable_proposed_plan, settled_override,
                 settled_at, snoozed_until, snoozed_at, title_regeneration_request_id,
                 title_regeneration_started_at, pinned_at, pin_order_key,
                 linked_pull_request_json, unsettled_at, branch_pull_request_json, active_order_key,
                 title_state_json, auto_settle_disabled_at)
             VALUES (:thread_id, :project_id, :title, :branch, :worktree_path, :latest_turn_id,
                 :created_at, :updated_at, :deleted_at, :runtime_mode, :interaction_mode,
                 :model_selection_json, :archived_at, :latest_user_message_at,
                 :pending_approval_count, :pending_user_input_count,
                 :has_actionable_proposed_plan, :settled_override, :settled_at, :snoozed_until,
                 :snoozed_at, :title_regeneration_request_id, :title_regeneration_started_at,
                 :pinned_at, :pin_order_key, :linked_pull_request_json, :unsettled_at,
                 :branch_pull_request_json, :active_order_key, :title_state_json,
                 :auto_settle_disabled_at)
             ON CONFLICT (thread_id) DO UPDATE SET
                 project_id = excluded.project_id,
                 title = excluded.title,
                 branch = excluded.branch,
                 worktree_path = excluded.worktree_path,
                 latest_turn_id = excluded.latest_turn_id,
                 updated_at = excluded.updated_at,
                 deleted_at = excluded.deleted_at,
                 runtime_mode = excluded.runtime_mode,
                 interaction_mode = excluded.interaction_mode,
                 model_selection_json = excluded.model_selection_json,
                 archived_at = excluded.archived_at,
                 latest_user_message_at = excluded.latest_user_message_at,
                 pending_approval_count = excluded.pending_approval_count,
                 pending_user_input_count = excluded.pending_user_input_count,
                 has_actionable_proposed_plan = excluded.has_actionable_proposed_plan,
                 settled_override = excluded.settled_override,
                 settled_at = excluded.settled_at,
                 snoozed_until = excluded.snoozed_until,
                 snoozed_at = excluded.snoozed_at,
                 title_regeneration_request_id = excluded.title_regeneration_request_id,
                 title_regeneration_started_at = excluded.title_regeneration_started_at,
                 pinned_at = excluded.pinned_at,
                 pin_order_key = excluded.pin_order_key,
                 linked_pull_request_json = excluded.linked_pull_request_json,
                 unsettled_at = excluded.unsettled_at,
                 branch_pull_request_json = excluded.branch_pull_request_json,
                 active_order_key = excluded.active_order_key,
                 title_state_json = excluded.title_state_json,
                 auto_settle_disabled_at = excluded.auto_settle_disabled_at",
            rusqlite::named_params! {
                ":thread_id": thread.thread_id,
                ":project_id": thread.project_id,
                ":title": thread.title,
                ":branch": thread.branch,
                ":worktree_path": thread.worktree_path,
                ":latest_turn_id": thread.latest_turn_id,
                ":created_at": thread.created_at,
                ":updated_at": thread.updated_at,
                ":deleted_at": thread.deleted_at,
                ":runtime_mode": thread.runtime_mode,
                ":interaction_mode": thread.interaction_mode,
                ":model_selection_json": thread.model_selection_json,
                ":archived_at": thread.archived_at,
                ":latest_user_message_at": thread.latest_user_message_at,
                ":pending_approval_count": thread.pending_approval_count,
                ":pending_user_input_count": thread.pending_user_input_count,
                ":has_actionable_proposed_plan": thread.has_actionable_proposed_plan,
                ":settled_override": thread.settled_override,
                ":settled_at": thread.settled_at,
                ":snoozed_until": thread.snoozed_until,
                ":snoozed_at": thread.snoozed_at,
                ":title_regeneration_request_id": thread.title_regeneration_request_id,
                ":title_regeneration_started_at": thread.title_regeneration_started_at,
                ":pinned_at": thread.pinned_at,
                ":pin_order_key": thread.pin_order_key,
                ":linked_pull_request_json": thread.linked_pull_request_json,
                ":unsettled_at": thread.unsettled_at,
                ":branch_pull_request_json": thread.branch_pull_request_json,
                ":active_order_key": thread.active_order_key,
                ":title_state_json": thread.title_state_json,
                ":auto_settle_disabled_at": thread.auto_settle_disabled_at,
            },
        )
        .sql("upsert thread projection")?;
    Ok(())
}

fn map_thread(row: &rusqlite::Row<'_>) -> rusqlite::Result<Thread> {
    Ok(Thread {
        thread_id: row.get("thread_id")?,
        project_id: row.get("project_id")?,
        title: row.get("title")?,
        branch: row.get("branch")?,
        worktree_path: row.get("worktree_path")?,
        latest_turn_id: row.get("latest_turn_id")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        deleted_at: row.get("deleted_at")?,
        runtime_mode: row.get("runtime_mode")?,
        interaction_mode: row.get("interaction_mode")?,
        model_selection_json: row.get("model_selection_json")?,
        archived_at: row.get("archived_at")?,
        latest_user_message_at: row.get("latest_user_message_at")?,
        pending_approval_count: row.get("pending_approval_count")?,
        pending_user_input_count: row.get("pending_user_input_count")?,
        has_actionable_proposed_plan: row.get("has_actionable_proposed_plan")?,
        settled_override: row.get("settled_override")?,
        settled_at: row.get("settled_at")?,
        snoozed_until: row.get("snoozed_until")?,
        snoozed_at: row.get("snoozed_at")?,
        title_regeneration_request_id: row.get("title_regeneration_request_id")?,
        title_regeneration_started_at: row.get("title_regeneration_started_at")?,
        pinned_at: row.get("pinned_at")?,
        pin_order_key: row.get("pin_order_key")?,
        linked_pull_request_json: row.get("linked_pull_request_json")?,
        unsettled_at: row.get("unsettled_at")?,
        branch_pull_request_json: row.get("branch_pull_request_json")?,
        active_order_key: row.get("active_order_key")?,
        title_state_json: row.get("title_state_json")?,
        auto_settle_disabled_at: row.get("auto_settle_disabled_at")?,
    })
}

/// Reads one V1 thread shell.
pub fn get_thread(connection: &Connection, thread_id: &str) -> StorageResult<Option<Thread>> {
    connection
        .query_row(
            &format!("SELECT {THREAD_COLUMNS} FROM projection_threads WHERE thread_id = ?1"),
            [thread_id],
            map_thread,
        )
        .optional()
        .sql("read thread projection")
}

/// Lists the live threads of one project, most recently updated first.
pub fn list_threads(connection: &Connection, project_id: &str) -> StorageResult<Vec<Thread>> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT {THREAD_COLUMNS} FROM projection_threads
             WHERE project_id = ?1 AND deleted_at IS NULL
             ORDER BY updated_at DESC, thread_id ASC"
        ))
        .sql("prepare thread listing")?;
    let rows = statement
        .query_map([project_id], map_thread)
        .sql("list thread projections")?;
    let mut threads = Vec::new();
    for row in rows {
        threads.push(row.sql("decode thread projection")?);
    }
    Ok(threads)
}

// ---------------------------------------------------------------- V2 threads

/// Inserts or replaces a V2 thread shell row.
pub fn upsert_v2_thread(connection: &Connection, thread: &V2Thread) -> StorageResult<()> {
    connection
        .execute(
            "INSERT INTO orchestration_v2_projection_threads (thread_id, project_id, title,
                 default_provider, runtime_mode, interaction_mode, active_provider_thread_id,
                 created_at, updated_at, archived_at, deleted_at, payload_json,
                 provider_instance_id, fork_run_ids_json)
             VALUES (:thread_id, :project_id, :title, :default_provider, :runtime_mode,
                 :interaction_mode, :active_provider_thread_id, :created_at, :updated_at,
                 :archived_at, :deleted_at, :payload_json, :provider_instance_id,
                 :fork_run_ids_json)
             ON CONFLICT (thread_id) DO UPDATE SET
                 project_id = excluded.project_id,
                 title = excluded.title,
                 default_provider = excluded.default_provider,
                 runtime_mode = excluded.runtime_mode,
                 interaction_mode = excluded.interaction_mode,
                 active_provider_thread_id = excluded.active_provider_thread_id,
                 updated_at = excluded.updated_at,
                 archived_at = excluded.archived_at,
                 deleted_at = excluded.deleted_at,
                 payload_json = excluded.payload_json,
                 provider_instance_id = excluded.provider_instance_id,
                 fork_run_ids_json = excluded.fork_run_ids_json",
            rusqlite::named_params! {
                ":thread_id": thread.thread_id,
                ":project_id": thread.project_id,
                ":title": thread.title,
                ":default_provider": thread.default_provider,
                ":runtime_mode": thread.runtime_mode,
                ":interaction_mode": thread.interaction_mode,
                ":active_provider_thread_id": thread.active_provider_thread_id,
                ":created_at": thread.created_at,
                ":updated_at": thread.updated_at,
                ":archived_at": thread.archived_at,
                ":deleted_at": thread.deleted_at,
                ":payload_json": thread.payload_json,
                ":provider_instance_id": thread.provider_instance_id,
                ":fork_run_ids_json": thread.fork_run_ids_json,
            },
        )
        .sql("upsert orchestration thread projection")?;
    Ok(())
}

fn map_v2_thread(row: &rusqlite::Row<'_>) -> rusqlite::Result<V2Thread> {
    Ok(V2Thread {
        thread_id: row.get("thread_id")?,
        project_id: row.get("project_id")?,
        title: row.get("title")?,
        default_provider: row.get("default_provider")?,
        runtime_mode: row.get("runtime_mode")?,
        interaction_mode: row.get("interaction_mode")?,
        active_provider_thread_id: row.get("active_provider_thread_id")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        archived_at: row.get("archived_at")?,
        deleted_at: row.get("deleted_at")?,
        payload_json: row.get("payload_json")?,
        provider_instance_id: row.get("provider_instance_id")?,
        fork_run_ids_json: row.get("fork_run_ids_json")?,
    })
}

/// Reads one V2 thread shell.
pub fn get_v2_thread(connection: &Connection, thread_id: &str) -> StorageResult<Option<V2Thread>> {
    connection
        .query_row(
            &format!(
                "SELECT {V2_THREAD_COLUMNS} FROM orchestration_v2_projection_threads
                 WHERE thread_id = ?1"
            ),
            [thread_id],
            map_v2_thread,
        )
        .optional()
        .sql("read orchestration thread projection")
}

/// Lists the live V2 threads of one project, most recently updated first.
pub fn list_v2_threads(connection: &Connection, project_id: &str) -> StorageResult<Vec<V2Thread>> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT {V2_THREAD_COLUMNS} FROM orchestration_v2_projection_threads
             WHERE project_id = ?1 AND deleted_at IS NULL
             ORDER BY updated_at DESC, thread_id ASC"
        ))
        .sql("prepare orchestration thread listing")?;
    let rows = statement
        .query_map([project_id], map_v2_thread)
        .sql("list orchestration thread projections")?;
    let mut threads = Vec::new();
    for row in rows {
        threads.push(row.sql("decode orchestration thread projection")?);
    }
    Ok(threads)
}

// ---------------------------------------------------------------- turns

/// Inserts or replaces a turn row.
pub fn upsert_turn(connection: &Connection, turn: &Turn) -> StorageResult<()> {
    connection
        .execute(
            "INSERT INTO orchestration_v2_projection_runs (run_id, thread_id, ordinal, provider,
                 provider_thread_id, status, requested_at, completed_at, payload_json,
                 provider_instance_id)
             VALUES (:run_id, :thread_id, :ordinal, :provider, :provider_thread_id, :status,
                 :requested_at, :completed_at, :payload_json, :provider_instance_id)
             ON CONFLICT (run_id) DO UPDATE SET
                 thread_id = excluded.thread_id,
                 ordinal = excluded.ordinal,
                 provider = excluded.provider,
                 provider_thread_id = excluded.provider_thread_id,
                 status = excluded.status,
                 completed_at = excluded.completed_at,
                 payload_json = excluded.payload_json,
                 provider_instance_id = excluded.provider_instance_id",
            rusqlite::named_params! {
                ":run_id": turn.run_id,
                ":thread_id": turn.thread_id,
                ":ordinal": turn.ordinal,
                ":provider": turn.provider,
                ":provider_thread_id": turn.provider_thread_id,
                ":status": turn.status,
                ":requested_at": turn.requested_at,
                ":completed_at": turn.completed_at,
                ":payload_json": turn.payload_json,
                ":provider_instance_id": turn.provider_instance_id,
            },
        )
        .sql("upsert turn projection")?;
    Ok(())
}

fn map_turn(row: &rusqlite::Row<'_>) -> rusqlite::Result<Turn> {
    Ok(Turn {
        run_id: row.get("run_id")?,
        thread_id: row.get("thread_id")?,
        ordinal: row.get("ordinal")?,
        provider: row.get("provider")?,
        provider_thread_id: row.get("provider_thread_id")?,
        status: row.get("status")?,
        requested_at: row.get("requested_at")?,
        completed_at: row.get("completed_at")?,
        payload_json: row.get("payload_json")?,
        provider_instance_id: row.get("provider_instance_id")?,
    })
}

/// Reads one turn.
pub fn get_turn(connection: &Connection, run_id: &str) -> StorageResult<Option<Turn>> {
    connection
        .query_row(
            &format!(
                "SELECT {TURN_COLUMNS} FROM orchestration_v2_projection_runs WHERE run_id = ?1"
            ),
            [run_id],
            map_turn,
        )
        .optional()
        .sql("read turn projection")
}

/// Lists the turns of one thread in ordinal order.
pub fn list_turns(connection: &Connection, thread_id: &str) -> StorageResult<Vec<Turn>> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT {TURN_COLUMNS} FROM orchestration_v2_projection_runs
             WHERE thread_id = ?1 ORDER BY ordinal ASC, run_id ASC"
        ))
        .sql("prepare turn listing")?;
    let rows = statement
        .query_map([thread_id], map_turn)
        .sql("list turn projections")?;
    let mut turns = Vec::new();
    for row in rows {
        turns.push(row.sql("decode turn projection")?);
    }
    Ok(turns)
}

/// Lists every turn, across all threads, that finished at or after `since` (ISO-8601).
///
/// Read-only, and bounded by the window, so local usage summaries never scan unrelated history.
pub fn list_turns_completed_since(
    connection: &Connection,
    since: &str,
) -> StorageResult<Vec<Turn>> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT {TURN_COLUMNS} FROM orchestration_v2_projection_runs
             WHERE completed_at IS NOT NULL AND completed_at >= ?1
             ORDER BY completed_at ASC, run_id ASC"
        ))
        .sql("prepare completed turn listing")?;
    let rows = statement
        .query_map([since], map_turn)
        .sql("list completed turn projections")?;
    let mut turns = Vec::new();
    for row in rows {
        turns.push(row.sql("decode turn projection")?);
    }
    Ok(turns)
}

// ---------------------------------------------------------------- turn items

/// Inserts or replaces a turn item row. Count columns are maintained by triggers.
pub fn upsert_turn_item(connection: &Connection, item: &TurnItem) -> StorageResult<()> {
    connection
        .execute(
            "INSERT INTO orchestration_v2_projection_turn_items (turn_item_id, thread_id, run_id,
                 node_id, provider_thread_id, provider_turn_id, parent_item_id, ordinal, type,
                 status, updated_at, payload_json, inline_work_output)
             VALUES (:turn_item_id, :thread_id, :run_id, :node_id, :provider_thread_id,
                 :provider_turn_id, :parent_item_id, :ordinal, :type, :status, :updated_at,
                 :payload_json, :inline_work_output)
             ON CONFLICT (turn_item_id) DO UPDATE SET
                 thread_id = excluded.thread_id,
                 run_id = excluded.run_id,
                 node_id = excluded.node_id,
                 provider_thread_id = excluded.provider_thread_id,
                 provider_turn_id = excluded.provider_turn_id,
                 parent_item_id = excluded.parent_item_id,
                 ordinal = excluded.ordinal,
                 type = excluded.type,
                 status = excluded.status,
                 updated_at = excluded.updated_at,
                 payload_json = excluded.payload_json,
                 inline_work_output = excluded.inline_work_output",
            rusqlite::named_params! {
                ":turn_item_id": item.turn_item_id,
                ":thread_id": item.thread_id,
                ":run_id": item.run_id,
                ":node_id": item.node_id,
                ":provider_thread_id": item.provider_thread_id,
                ":provider_turn_id": item.provider_turn_id,
                ":parent_item_id": item.parent_item_id,
                ":ordinal": item.ordinal,
                ":type": item.item_type,
                ":status": item.status,
                ":updated_at": item.updated_at,
                ":payload_json": item.payload_json,
                ":inline_work_output": item.inline_work_output,
            },
        )
        .sql("upsert turn item projection")?;
    Ok(())
}

fn map_turn_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<TurnItem> {
    Ok(TurnItem {
        turn_item_id: row.get("turn_item_id")?,
        thread_id: row.get("thread_id")?,
        run_id: row.get("run_id")?,
        node_id: row.get("node_id")?,
        provider_thread_id: row.get("provider_thread_id")?,
        provider_turn_id: row.get("provider_turn_id")?,
        parent_item_id: row.get("parent_item_id")?,
        ordinal: row.get("ordinal")?,
        item_type: row.get("type")?,
        status: row.get("status")?,
        updated_at: row.get("updated_at")?,
        payload_json: row.get("payload_json")?,
        inline_work_output: row.get("inline_work_output")?,
    })
}

/// Reads one turn item.
pub fn get_turn_item(
    connection: &Connection,
    turn_item_id: &str,
) -> StorageResult<Option<TurnItem>> {
    connection
        .query_row(
            &format!(
                "SELECT {TURN_ITEM_COLUMNS} FROM orchestration_v2_projection_turn_items
                 WHERE turn_item_id = ?1"
            ),
            [turn_item_id],
            map_turn_item,
        )
        .optional()
        .sql("read turn item projection")
}

/// Lists one thread's turn items in conversation order.
pub fn list_turn_items(connection: &Connection, thread_id: &str) -> StorageResult<Vec<TurnItem>> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT {TURN_ITEM_COLUMNS} FROM orchestration_v2_projection_turn_items
             WHERE thread_id = ?1 ORDER BY ordinal ASC, turn_item_id ASC"
        ))
        .sql("prepare turn item listing")?;
    let rows = statement
        .query_map([thread_id], map_turn_item)
        .sql("list turn item projections")?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.sql("decode turn item projection")?);
    }
    Ok(items)
}

/// The trigger-maintained turn item count for a thread, or `0` when the thread has none.
pub fn turn_item_count(connection: &Connection, thread_id: &str) -> StorageResult<i64> {
    let count: Option<i64> = connection
        .query_row(
            "SELECT item_count FROM orchestration_v2_projection_thread_item_counts
             WHERE thread_id = ?1",
            [thread_id],
            |row| row.get(0),
        )
        .optional()
        .sql("read thread item count")?;
    Ok(count.unwrap_or(0))
}

// ---------------------------------------------------------------- checkpoints

/// Inserts or replaces a checkpoint row.
pub fn upsert_checkpoint(connection: &Connection, checkpoint: &Checkpoint) -> StorageResult<()> {
    connection
        .execute(
            "INSERT INTO orchestration_v2_projection_checkpoints (checkpoint_id, thread_id,
                 scope_id, run_id, node_id, parent_checkpoint_id, ordinal_within_scope,
                 app_run_ordinal, status, captured_at, payload_json)
             VALUES (:checkpoint_id, :thread_id, :scope_id, :run_id, :node_id,
                 :parent_checkpoint_id, :ordinal_within_scope, :app_run_ordinal, :status,
                 :captured_at, :payload_json)
             ON CONFLICT (checkpoint_id) DO UPDATE SET
                 thread_id = excluded.thread_id,
                 scope_id = excluded.scope_id,
                 run_id = excluded.run_id,
                 node_id = excluded.node_id,
                 parent_checkpoint_id = excluded.parent_checkpoint_id,
                 ordinal_within_scope = excluded.ordinal_within_scope,
                 app_run_ordinal = excluded.app_run_ordinal,
                 status = excluded.status,
                 captured_at = excluded.captured_at,
                 payload_json = excluded.payload_json",
            rusqlite::named_params! {
                ":checkpoint_id": checkpoint.checkpoint_id,
                ":thread_id": checkpoint.thread_id,
                ":scope_id": checkpoint.scope_id,
                ":run_id": checkpoint.run_id,
                ":node_id": checkpoint.node_id,
                ":parent_checkpoint_id": checkpoint.parent_checkpoint_id,
                ":ordinal_within_scope": checkpoint.ordinal_within_scope,
                ":app_run_ordinal": checkpoint.app_run_ordinal,
                ":status": checkpoint.status,
                ":captured_at": checkpoint.captured_at,
                ":payload_json": checkpoint.payload_json,
            },
        )
        .sql("upsert checkpoint projection")?;
    Ok(())
}

fn map_checkpoint(row: &rusqlite::Row<'_>) -> rusqlite::Result<Checkpoint> {
    Ok(Checkpoint {
        checkpoint_id: row.get("checkpoint_id")?,
        thread_id: row.get("thread_id")?,
        scope_id: row.get("scope_id")?,
        run_id: row.get("run_id")?,
        node_id: row.get("node_id")?,
        parent_checkpoint_id: row.get("parent_checkpoint_id")?,
        ordinal_within_scope: row.get("ordinal_within_scope")?,
        app_run_ordinal: row.get("app_run_ordinal")?,
        status: row.get("status")?,
        captured_at: row.get("captured_at")?,
        payload_json: row.get("payload_json")?,
    })
}

/// Reads one checkpoint.
pub fn get_checkpoint(
    connection: &Connection,
    checkpoint_id: &str,
) -> StorageResult<Option<Checkpoint>> {
    connection
        .query_row(
            &format!(
                "SELECT {CHECKPOINT_COLUMNS} FROM orchestration_v2_projection_checkpoints
                 WHERE checkpoint_id = ?1"
            ),
            [checkpoint_id],
            map_checkpoint,
        )
        .optional()
        .sql("read checkpoint projection")
}

/// Lists one thread's checkpoints in capture order.
pub fn list_checkpoints(
    connection: &Connection,
    thread_id: &str,
) -> StorageResult<Vec<Checkpoint>> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT {CHECKPOINT_COLUMNS} FROM orchestration_v2_projection_checkpoints
             WHERE thread_id = ?1 ORDER BY captured_at ASC, checkpoint_id ASC"
        ))
        .sql("prepare checkpoint listing")?;
    let rows = statement
        .query_map([thread_id], map_checkpoint)
        .sql("list checkpoint projections")?;
    let mut checkpoints = Vec::new();
    for row in rows {
        checkpoints.push(row.sql("decode checkpoint projection")?);
    }
    Ok(checkpoints)
}

// ---------------------------------------------------------------- metadata

/// Writes a projection watermark.
pub fn write_projection_metadata(
    connection: &Connection,
    metadata: &ProjectionMetadata,
) -> StorageResult<()> {
    connection
        .execute(
            "INSERT INTO orchestration_v2_projection_metadata (projection_name, schema_version,
                 last_sequence, updated_at)
             VALUES (:projection_name, :schema_version, :last_sequence, :updated_at)
             ON CONFLICT (projection_name) DO UPDATE SET
                 schema_version = excluded.schema_version,
                 last_sequence = excluded.last_sequence,
                 updated_at = excluded.updated_at",
            rusqlite::named_params! {
                ":projection_name": metadata.projection_name,
                ":schema_version": metadata.schema_version,
                ":last_sequence": metadata.last_sequence,
                ":updated_at": metadata.updated_at,
            },
        )
        .sql("write projection metadata")?;
    Ok(())
}

/// Reads a projection watermark.
pub fn read_projection_metadata(
    connection: &Connection,
    projection_name: &str,
) -> StorageResult<Option<ProjectionMetadata>> {
    connection
        .query_row(
            "SELECT projection_name, schema_version, last_sequence, updated_at
             FROM orchestration_v2_projection_metadata
             WHERE projection_name = ?1",
            [projection_name],
            |row| {
                Ok(ProjectionMetadata {
                    projection_name: row.get("projection_name")?,
                    schema_version: row.get("schema_version")?,
                    last_sequence: row.get("last_sequence")?,
                    updated_at: row.get("updated_at")?,
                })
            },
        )
        .optional()
        .sql("read projection metadata")
}

// ---------------------------------------------------------------- V1 messages

/// Inserts or replaces a V1 message row.
pub fn upsert_message(connection: &Connection, message: &ThreadMessage) -> StorageResult<()> {
    connection
        .execute(
            "INSERT INTO projection_thread_messages (message_id, thread_id, turn_id, role, text,
                 is_streaming, created_at, updated_at, attachments_json, context_json)
             VALUES (:message_id, :thread_id, :turn_id, :role, :text, :is_streaming, :created_at,
                 :updated_at, :attachments_json, :context_json)
             ON CONFLICT (message_id) DO UPDATE SET
                 thread_id = excluded.thread_id,
                 turn_id = excluded.turn_id,
                 role = excluded.role,
                 text = excluded.text,
                 is_streaming = excluded.is_streaming,
                 updated_at = excluded.updated_at,
                 attachments_json = excluded.attachments_json,
                 context_json = excluded.context_json",
            rusqlite::named_params! {
                ":message_id": message.message_id,
                ":thread_id": message.thread_id,
                ":turn_id": message.turn_id,
                ":role": message.role,
                ":text": message.text,
                ":is_streaming": message.is_streaming,
                ":created_at": message.created_at,
                ":updated_at": message.updated_at,
                ":attachments_json": message.attachments_json,
                ":context_json": message.context_json,
            },
        )
        .sql("upsert thread message projection")?;
    Ok(())
}

fn map_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<ThreadMessage> {
    Ok(ThreadMessage {
        message_id: row.get("message_id")?,
        thread_id: row.get("thread_id")?,
        turn_id: row.get("turn_id")?,
        role: row.get("role")?,
        text: row.get("text")?,
        is_streaming: row.get("is_streaming")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        attachments_json: row.get("attachments_json")?,
        context_json: row.get("context_json")?,
    })
}

/// Reads one V1 message.
pub fn get_message(
    connection: &Connection,
    message_id: &str,
) -> StorageResult<Option<ThreadMessage>> {
    connection
        .query_row(
            &format!(
                "SELECT {MESSAGE_COLUMNS} FROM projection_thread_messages WHERE message_id = ?1"
            ),
            [message_id],
            map_message,
        )
        .optional()
        .sql("read thread message projection")
}

/// Lists one thread's messages in creation order.
pub fn list_messages(
    connection: &Connection,
    thread_id: &str,
) -> StorageResult<Vec<ThreadMessage>> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM projection_thread_messages
             WHERE thread_id = ?1 ORDER BY created_at ASC, message_id ASC"
        ))
        .sql("prepare message listing")?;
    let rows = statement
        .query_map([thread_id], map_message)
        .sql("list message projections")?;
    let mut messages = Vec::new();
    for row in rows {
        messages.push(row.sql("decode message projection")?);
    }
    Ok(messages)
}

// ---------------------------------------------------------------- effect outbox

/// Enqueues a background effect. A duplicate `effect_id` is ignored so a retried command cannot
/// run the same external effect twice.
pub fn enqueue_effect(connection: &Connection, effect: &Effect) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "INSERT OR IGNORE INTO orchestration_v2_effect_outbox (effect_id, command_id, thread_id,
                 effect_type, payload_json, status, attempt_count, available_at, lease_owner,
                 lease_expires_at, created_at, updated_at, completed_at, last_error)
             VALUES (:effect_id, :command_id, :thread_id, :effect_type, :payload_json, :status,
                 :attempt_count, :available_at, :lease_owner, :lease_expires_at, :created_at,
                 :updated_at, :completed_at, :last_error)",
            rusqlite::named_params! {
                ":effect_id": effect.effect_id,
                ":command_id": effect.command_id,
                ":thread_id": effect.thread_id,
                ":effect_type": effect.effect_type,
                ":payload_json": effect.payload_json,
                ":status": effect.status,
                ":attempt_count": effect.attempt_count,
                ":available_at": effect.available_at,
                ":lease_owner": effect.lease_owner,
                ":lease_expires_at": effect.lease_expires_at,
                ":created_at": effect.created_at,
                ":updated_at": effect.updated_at,
                ":completed_at": effect.completed_at,
                ":last_error": effect.last_error,
            },
        )
        .sql("enqueue background effect")?;
    Ok(changed == 1)
}

fn map_effect(row: &rusqlite::Row<'_>) -> rusqlite::Result<Effect> {
    Ok(Effect {
        effect_id: row.get("effect_id")?,
        command_id: row.get("command_id")?,
        thread_id: row.get("thread_id")?,
        effect_type: row.get("effect_type")?,
        payload_json: row.get("payload_json")?,
        status: row.get("status")?,
        attempt_count: row.get("attempt_count")?,
        available_at: row.get("available_at")?,
        lease_owner: row.get("lease_owner")?,
        lease_expires_at: row.get("lease_expires_at")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        completed_at: row.get("completed_at")?,
        last_error: row.get("last_error")?,
    })
}

/// Reads one effect.
pub fn find_effect(connection: &Connection, effect_id: &str) -> StorageResult<Option<Effect>> {
    connection
        .query_row(
            &format!(
                "SELECT {EFFECT_COLUMNS} FROM orchestration_v2_effect_outbox WHERE effect_id = ?1"
            ),
            [effect_id],
            map_effect,
        )
        .optional()
        .sql("read background effect")
}

/// Claims up to `limit` effects that are due at `now`, leasing them to `owner` until
/// `lease_expires_at`.
///
/// The claim is one statement, so two workers cannot take the same effect. A `running` row whose
/// lease expired is claimable again: otherwise a worker that dies mid-effect would strand it
/// forever.
pub fn claim_effects(
    connection: &Connection,
    owner: &str,
    now: &str,
    lease_expires_at: &str,
    limit: u32,
) -> StorageResult<Vec<Effect>> {
    let limit = i64::from(limit.clamp(1, 100));
    let mut statement = connection
        .prepare(&format!(
            "UPDATE orchestration_v2_effect_outbox
             SET status = 'running',
                 attempt_count = attempt_count + 1,
                 lease_owner = :owner,
                 lease_expires_at = :lease_expires_at,
                 updated_at = :now
             WHERE effect_id IN (
                 SELECT effect_id FROM orchestration_v2_effect_outbox
                 WHERE available_at <= :now
                   AND (
                     status = 'pending'
                     OR (status = 'running'
                         AND lease_expires_at IS NOT NULL
                         AND lease_expires_at <= :now)
                   )
                 ORDER BY available_at ASC, created_at ASC, effect_id ASC
                 LIMIT :limit
             )
             RETURNING {EFFECT_COLUMNS}"
        ))
        .sql("prepare effect claim")?;
    let rows = statement
        .query_map(
            rusqlite::named_params! {
                ":owner": owner,
                ":now": now,
                ":lease_expires_at": lease_expires_at,
                ":limit": limit,
            },
            map_effect,
        )
        .sql("claim background effects")?;
    let mut effects = Vec::new();
    for row in rows {
        effects.push(row.sql("decode claimed effect")?);
    }
    effects.sort_by(|left, right| {
        (&left.available_at, &left.created_at, &left.effect_id).cmp(&(
            &right.available_at,
            &right.created_at,
            &right.effect_id,
        ))
    });
    Ok(effects)
}

/// Marks an effect succeeded and drops its lease.
pub fn complete_effect(connection: &Connection, effect_id: &str, now: &str) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "UPDATE orchestration_v2_effect_outbox
             SET status = 'succeeded', completed_at = :now, updated_at = :now,
                 lease_owner = NULL, lease_expires_at = NULL, last_error = NULL
             WHERE effect_id = :effect_id",
            rusqlite::named_params! { ":effect_id": effect_id, ":now": now },
        )
        .sql("complete background effect")?;
    Ok(changed == 1)
}

/// Marks an effect failed. With `retry_at`, the effect goes back to `pending` and becomes due then;
/// without it, the effect is terminal.
pub fn fail_effect(
    connection: &Connection,
    effect_id: &str,
    now: &str,
    error: &str,
    retry_at: Option<&str>,
) -> StorageResult<bool> {
    let (status, completed_at) = match retry_at {
        Some(_) => ("pending", None),
        None => ("failed", Some(now)),
    };
    let changed = connection
        .execute(
            "UPDATE orchestration_v2_effect_outbox
             SET status = :status,
                 available_at = COALESCE(:retry_at, available_at),
                 completed_at = COALESCE(:completed_at, completed_at),
                 updated_at = :now,
                 lease_owner = NULL,
                 lease_expires_at = NULL,
                 last_error = :error
             WHERE effect_id = :effect_id",
            rusqlite::named_params! {
                ":effect_id": effect_id,
                ":status": status,
                ":retry_at": retry_at,
                ":completed_at": completed_at,
                ":now": now,
                ":error": error,
            },
        )
        .sql("fail background effect")?;
    Ok(changed == 1)
}

/// Counts effects still waiting to run.
pub fn count_pending_effects(connection: &Connection) -> StorageResult<i64> {
    let count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM orchestration_v2_effect_outbox WHERE status = 'pending'",
            [],
            |row| row.get(0),
        )
        .sql("count pending effects")?;
    Ok(count)
}
