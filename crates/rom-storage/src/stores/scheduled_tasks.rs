//! Scheduled tasks (`scheduled_tasks`), their run outcomes, and webhook de-duplication.
//!
//! A webhook delivery is accepted at most once per `(task_id, replay_key)` and relayed at most once
//! per `relay_delivery_id`; both are `INSERT OR IGNORE` against a primary key, so duplicate
//! deliveries are rejected by the database rather than by a race-prone read.

use std::fmt;

use rusqlite::{Connection, OptionalExtension};

use crate::error::{SqlResultExt, StorageResult};

/// One scheduled task (`scheduled_tasks`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct ScheduledTask {
    /// Stable task id.
    pub task_id: String,
    /// Display title.
    pub title: String,
    /// Prompt sent when the task fires.
    pub prompt: String,
    /// Whether the task is armed.
    pub enabled: bool,
    /// Schedule, as JSON (cron, interval, or once).
    pub schedule_json: String,
    /// Project the task runs in.
    pub project_id: String,
    /// Thread the task appends to, when it reuses one.
    pub thread_id: Option<String>,
    /// Workspace strategy, as JSON.
    pub workspace_strategy_json: String,
    /// Model selection, as JSON.
    pub model_selection_json: String,
    /// Runtime mode for spawned turns.
    pub runtime_mode: String,
    /// Interaction mode for spawned turns.
    pub interaction_mode: String,
    /// Who created the task.
    pub created_by: String,
    /// Which surface created the task.
    pub creation_source: String,
    /// ISO-8601 creation time.
    pub created_at: String,
    /// ISO-8601 last-update time.
    pub updated_at: String,
    /// ISO-8601 next fire time.
    pub next_run_at: Option<String>,
    /// ISO-8601 last fire time.
    pub last_run_at: Option<String>,
    /// Outcome of the last run (`never`, `running`, `succeeded`, `failed`).
    pub last_run_status: String,
    /// Failure detail of the last run.
    pub last_run_error: Option<String>,
    /// How many times the task has fired.
    pub run_count: i64,
    /// Webhook token clients sign with.
    pub webhook_token: Option<String>,
    /// Webhook secret used to verify signatures.
    pub webhook_secret: Option<String>,
    /// Delivery id of the last webhook-triggered run.
    pub last_run_webhook_delivery_id: Option<String>,
    /// `new_thread` or `existing_thread`.
    pub thread_mode: String,
    /// Thread created by the pending outcome, when one is in flight.
    pub pending_outcome_thread_id: Option<String>,
    /// Message created by the pending outcome, when one is in flight.
    pub pending_outcome_message_id: Option<String>,
}

impl fmt::Debug for ScheduledTask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScheduledTask")
            .field("task_id", &self.task_id)
            .field("title", &self.title)
            .field("prompt", &self.prompt)
            .field("enabled", &self.enabled)
            .field("schedule_json", &self.schedule_json)
            .field("project_id", &self.project_id)
            .field("thread_id", &self.thread_id)
            .field("workspace_strategy_json", &self.workspace_strategy_json)
            .field("model_selection_json", &self.model_selection_json)
            .field("runtime_mode", &self.runtime_mode)
            .field("interaction_mode", &self.interaction_mode)
            .field("created_by", &self.created_by)
            .field("creation_source", &self.creation_source)
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .field("next_run_at", &self.next_run_at)
            .field("last_run_at", &self.last_run_at)
            .field("last_run_status", &self.last_run_status)
            .field("last_run_error", &self.last_run_error)
            .field("run_count", &self.run_count)
            .field(
                "webhook_token",
                &self.webhook_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "webhook_secret",
                &self.webhook_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "last_run_webhook_delivery_id",
                &self.last_run_webhook_delivery_id,
            )
            .field("thread_mode", &self.thread_mode)
            .field("pending_outcome_thread_id", &self.pending_outcome_thread_id)
            .field(
                "pending_outcome_message_id",
                &self.pending_outcome_message_id,
            )
            .finish()
    }
}

/// The outcome of one scheduled fire, applied to the task row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunOutcome {
    /// ISO-8601 fire time.
    pub ran_at: String,
    /// `running`, `succeeded`, or `failed`.
    pub status: String,
    /// Failure detail.
    pub error: Option<String>,
    /// ISO-8601 next fire time; `None` clears it for one-shot tasks.
    pub next_run_at: Option<String>,
}

/// One recorded webhook delivery (`scheduled_task_webhook_deliveries`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WebhookDelivery {
    /// Stable delivery id.
    pub delivery_id: String,
    /// Task the delivery is for.
    pub task_id: String,
    /// ISO-8601 receive time.
    pub received_at: String,
    /// HTTP method.
    pub method: String,
    /// Query string.
    pub query: String,
    /// Request headers, as JSON.
    pub headers_json: String,
    /// Request body.
    pub body: String,
    /// Body length in bytes.
    pub body_bytes: i64,
    /// Whether the body was truncated.
    pub body_truncated: bool,
    /// `accepted`, `duplicate`, `rejected`, or `queued`.
    pub outcome: String,
    /// Whether the signature verified.
    pub signature_verified: bool,
    /// Required fields that were missing, as JSON.
    pub missing_fields_json: String,
    /// Prompt rendered from the payload.
    pub rendered_prompt: Option<String>,
    /// Rejection or rendering error.
    pub error: Option<String>,
}

/// A coalesced webhook delivery waiting to fire (`scheduled_task_webhook_pending`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingWebhook {
    /// Representative delivery id.
    pub delivery_id: String,
    /// Task the delivery is for.
    pub task_id: String,
    /// Coalescing key within the task.
    pub coalesce_key: String,
    /// Epoch-millisecond due time.
    pub due_at: i64,
    /// `pending` or another state.
    pub state: String,
    /// Task snapshot, as JSON.
    pub task_json: String,
    /// Request snapshot, as JSON.
    pub request_json: String,
    /// Coalesced delivery ids, as JSON.
    pub delivery_ids_json: String,
}

const TASK_COLUMNS: &str = "task_id, title, prompt, enabled, schedule_json, project_id, thread_id, \
     workspace_strategy_json, model_selection_json, runtime_mode, interaction_mode, created_by, \
     creation_source, created_at, updated_at, next_run_at, last_run_at, last_run_status, \
     last_run_error, run_count, webhook_token, webhook_secret, last_run_webhook_delivery_id, \
     thread_mode, pending_outcome_thread_id, pending_outcome_message_id";

const DELIVERY_COLUMNS: &str = "delivery_id, task_id, received_at, method, query, headers_json, \
     body, body_bytes, body_truncated, outcome, signature_verified, missing_fields_json, \
     rendered_prompt, error";

/// Inserts or replaces a scheduled task.
pub fn upsert_task(connection: &Connection, task: &ScheduledTask) -> StorageResult<()> {
    connection
        .execute(
            "INSERT INTO scheduled_tasks (task_id, title, prompt, enabled, schedule_json,
                 project_id, thread_id, workspace_strategy_json, model_selection_json,
                 runtime_mode, interaction_mode, created_by, creation_source, created_at,
                 updated_at, next_run_at, last_run_at, last_run_status, last_run_error, run_count,
                 webhook_token, webhook_secret, last_run_webhook_delivery_id, thread_mode,
                 pending_outcome_thread_id, pending_outcome_message_id)
             VALUES (:task_id, :title, :prompt, :enabled, :schedule_json, :project_id, :thread_id,
                 :workspace_strategy_json, :model_selection_json, :runtime_mode,
                 :interaction_mode, :created_by, :creation_source, :created_at, :updated_at,
                 :next_run_at, :last_run_at, :last_run_status, :last_run_error, :run_count,
                 :webhook_token, :webhook_secret, :last_run_webhook_delivery_id, :thread_mode,
                 :pending_outcome_thread_id, :pending_outcome_message_id)
             ON CONFLICT (task_id) DO UPDATE SET
                 title = excluded.title,
                 prompt = excluded.prompt,
                 enabled = excluded.enabled,
                 schedule_json = excluded.schedule_json,
                 project_id = excluded.project_id,
                 thread_id = excluded.thread_id,
                 workspace_strategy_json = excluded.workspace_strategy_json,
                 model_selection_json = excluded.model_selection_json,
                 runtime_mode = excluded.runtime_mode,
                 interaction_mode = excluded.interaction_mode,
                 updated_at = excluded.updated_at,
                 next_run_at = excluded.next_run_at,
                 last_run_at = excluded.last_run_at,
                 last_run_status = excluded.last_run_status,
                 last_run_error = excluded.last_run_error,
                 run_count = excluded.run_count,
                 webhook_token = excluded.webhook_token,
                 webhook_secret = excluded.webhook_secret,
                 last_run_webhook_delivery_id = excluded.last_run_webhook_delivery_id,
                 thread_mode = excluded.thread_mode,
                 pending_outcome_thread_id = excluded.pending_outcome_thread_id,
                 pending_outcome_message_id = excluded.pending_outcome_message_id",
            rusqlite::named_params! {
                ":task_id": task.task_id,
                ":title": task.title,
                ":prompt": task.prompt,
                ":enabled": task.enabled,
                ":schedule_json": task.schedule_json,
                ":project_id": task.project_id,
                ":thread_id": task.thread_id,
                ":workspace_strategy_json": task.workspace_strategy_json,
                ":model_selection_json": task.model_selection_json,
                ":runtime_mode": task.runtime_mode,
                ":interaction_mode": task.interaction_mode,
                ":created_by": task.created_by,
                ":creation_source": task.creation_source,
                ":created_at": task.created_at,
                ":updated_at": task.updated_at,
                ":next_run_at": task.next_run_at,
                ":last_run_at": task.last_run_at,
                ":last_run_status": task.last_run_status,
                ":last_run_error": task.last_run_error,
                ":run_count": task.run_count,
                ":webhook_token": task.webhook_token,
                ":webhook_secret": task.webhook_secret,
                ":last_run_webhook_delivery_id": task.last_run_webhook_delivery_id,
                ":thread_mode": task.thread_mode,
                ":pending_outcome_thread_id": task.pending_outcome_thread_id,
                ":pending_outcome_message_id": task.pending_outcome_message_id,
            },
        )
        .sql("upsert scheduled task")?;
    Ok(())
}

fn map_task(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledTask> {
    Ok(ScheduledTask {
        task_id: row.get("task_id")?,
        title: row.get("title")?,
        prompt: row.get("prompt")?,
        enabled: row.get("enabled")?,
        schedule_json: row.get("schedule_json")?,
        project_id: row.get("project_id")?,
        thread_id: row.get("thread_id")?,
        workspace_strategy_json: row.get("workspace_strategy_json")?,
        model_selection_json: row.get("model_selection_json")?,
        runtime_mode: row.get("runtime_mode")?,
        interaction_mode: row.get("interaction_mode")?,
        created_by: row.get("created_by")?,
        creation_source: row.get("creation_source")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        next_run_at: row.get("next_run_at")?,
        last_run_at: row.get("last_run_at")?,
        last_run_status: row.get("last_run_status")?,
        last_run_error: row.get("last_run_error")?,
        run_count: row.get("run_count")?,
        webhook_token: row.get("webhook_token")?,
        webhook_secret: row.get("webhook_secret")?,
        last_run_webhook_delivery_id: row.get("last_run_webhook_delivery_id")?,
        thread_mode: row.get("thread_mode")?,
        pending_outcome_thread_id: row.get("pending_outcome_thread_id")?,
        pending_outcome_message_id: row.get("pending_outcome_message_id")?,
    })
}

/// Reads one scheduled task.
pub fn find_task(connection: &Connection, task_id: &str) -> StorageResult<Option<ScheduledTask>> {
    connection
        .query_row(
            &format!("SELECT {TASK_COLUMNS} FROM scheduled_tasks WHERE task_id = ?1"),
            [task_id],
            map_task,
        )
        .optional()
        .sql("read scheduled task")
}

/// Lists every scheduled task of one project, next fire time first.
pub fn list_tasks(connection: &Connection, project_id: &str) -> StorageResult<Vec<ScheduledTask>> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT {TASK_COLUMNS} FROM scheduled_tasks
             WHERE project_id = ?1
             ORDER BY next_run_at IS NULL, next_run_at ASC, task_id ASC"
        ))
        .sql("prepare scheduled task listing")?;
    let rows = statement
        .query_map([project_id], map_task)
        .sql("list scheduled tasks")?;
    let mut tasks = Vec::new();
    for row in rows {
        tasks.push(row.sql("decode scheduled task")?);
    }
    Ok(tasks)
}

/// Lists the enabled tasks whose next fire time is at or before `now`, using
/// `idx_scheduled_tasks_due`.
pub fn list_due_tasks(
    connection: &Connection,
    now: &str,
    limit: u32,
) -> StorageResult<Vec<ScheduledTask>> {
    let limit = i64::from(limit.clamp(1, 500));
    let mut statement = connection
        .prepare(&format!(
            "SELECT {TASK_COLUMNS} FROM scheduled_tasks
             WHERE enabled = 1 AND next_run_at IS NOT NULL AND next_run_at <= :now
             ORDER BY next_run_at ASC, task_id ASC
             LIMIT :limit"
        ))
        .sql("prepare due task listing")?;
    let rows = statement
        .query_map(
            rusqlite::named_params! { ":now": now, ":limit": limit },
            map_task,
        )
        .sql("list due scheduled tasks")?;
    let mut tasks = Vec::new();
    for row in rows {
        tasks.push(row.sql("decode scheduled task")?);
    }
    Ok(tasks)
}

/// Arms or disarms a task, returning `false` when it did not exist.
pub fn set_enabled(
    connection: &Connection,
    task_id: &str,
    enabled: bool,
    updated_at: &str,
) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "UPDATE scheduled_tasks
             SET enabled = :enabled, updated_at = :updated_at
             WHERE task_id = :task_id",
            rusqlite::named_params! {
                ":task_id": task_id,
                ":enabled": enabled,
                ":updated_at": updated_at,
            },
        )
        .sql("toggle scheduled task")?;
    Ok(changed == 1)
}

/// Applies a run outcome to a task: bumps `run_count`, records the status, and schedules the next
/// fire. Returns `false` when the task no longer exists.
pub fn record_run(
    connection: &Connection,
    task_id: &str,
    outcome: &RunOutcome,
) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "UPDATE scheduled_tasks
             SET last_run_at = :ran_at,
                 last_run_status = :status,
                 last_run_error = :error,
                 next_run_at = :next_run_at,
                 run_count = run_count + 1,
                 updated_at = :ran_at
             WHERE task_id = :task_id",
            rusqlite::named_params! {
                ":task_id": task_id,
                ":ran_at": outcome.ran_at,
                ":status": outcome.status,
                ":error": outcome.error,
                ":next_run_at": outcome.next_run_at,
            },
        )
        .sql("record scheduled task run")?;
    Ok(changed == 1)
}

/// Deletes a task; cascading deletes remove its pending webhooks and replay keys.
pub fn delete_task(connection: &Connection, task_id: &str) -> StorageResult<bool> {
    let changed = connection
        .execute("DELETE FROM scheduled_tasks WHERE task_id = ?1", [task_id])
        .sql("delete scheduled task")?;
    Ok(changed == 1)
}

/// Records a webhook delivery, returning `false` when the delivery id was already stored.
pub fn record_delivery(connection: &Connection, delivery: &WebhookDelivery) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "INSERT OR IGNORE INTO scheduled_task_webhook_deliveries (delivery_id, task_id,
                 received_at, method, query, headers_json, body, body_bytes, body_truncated,
                 outcome, signature_verified, missing_fields_json, rendered_prompt, error)
             VALUES (:delivery_id, :task_id, :received_at, :method, :query, :headers_json, :body,
                 :body_bytes, :body_truncated, :outcome, :signature_verified,
                 :missing_fields_json, :rendered_prompt, :error)",
            rusqlite::named_params! {
                ":delivery_id": delivery.delivery_id,
                ":task_id": delivery.task_id,
                ":received_at": delivery.received_at,
                ":method": delivery.method,
                ":query": delivery.query,
                ":headers_json": delivery.headers_json,
                ":body": delivery.body,
                ":body_bytes": delivery.body_bytes,
                ":body_truncated": delivery.body_truncated,
                ":outcome": delivery.outcome,
                ":signature_verified": delivery.signature_verified,
                ":missing_fields_json": delivery.missing_fields_json,
                ":rendered_prompt": delivery.rendered_prompt,
                ":error": delivery.error,
            },
        )
        .sql("record webhook delivery")?;
    Ok(changed == 1)
}

/// Reads one recorded webhook delivery.
pub fn find_delivery(
    connection: &Connection,
    delivery_id: &str,
) -> StorageResult<Option<WebhookDelivery>> {
    connection
        .query_row(
            &format!(
                "SELECT {DELIVERY_COLUMNS} FROM scheduled_task_webhook_deliveries
                 WHERE delivery_id = ?1"
            ),
            [delivery_id],
            |row| {
                Ok(WebhookDelivery {
                    delivery_id: row.get("delivery_id")?,
                    task_id: row.get("task_id")?,
                    received_at: row.get("received_at")?,
                    method: row.get("method")?,
                    query: row.get("query")?,
                    headers_json: row.get("headers_json")?,
                    body: row.get("body")?,
                    body_bytes: row.get("body_bytes")?,
                    body_truncated: row.get("body_truncated")?,
                    outcome: row.get("outcome")?,
                    signature_verified: row.get("signature_verified")?,
                    missing_fields_json: row.get("missing_fields_json")?,
                    rendered_prompt: row.get("rendered_prompt")?,
                    error: row.get("error")?,
                })
            },
        )
        .optional()
        .sql("read webhook delivery")
}

/// Inserts or replaces a coalesced pending webhook. The partial unique index
/// `idx_webhook_pending_key` allows only one `pending` row per `(task_id, coalesce_key)`.
pub fn upsert_pending(connection: &Connection, pending: &PendingWebhook) -> StorageResult<()> {
    connection
        .execute(
            "INSERT INTO scheduled_task_webhook_pending (delivery_id, task_id, coalesce_key, due_at,
                 state, task_json, request_json, delivery_ids_json)
             VALUES (:delivery_id, :task_id, :coalesce_key, :due_at, :state, :task_json,
                 :request_json, :delivery_ids_json)
             ON CONFLICT (delivery_id) DO UPDATE SET
                 coalesce_key = excluded.coalesce_key,
                 due_at = excluded.due_at,
                 state = excluded.state,
                 task_json = excluded.task_json,
                 request_json = excluded.request_json,
                 delivery_ids_json = excluded.delivery_ids_json",
            rusqlite::named_params! {
                ":delivery_id": pending.delivery_id,
                ":task_id": pending.task_id,
                ":coalesce_key": pending.coalesce_key,
                ":due_at": pending.due_at,
                ":state": pending.state,
                ":task_json": pending.task_json,
                ":request_json": pending.request_json,
                ":delivery_ids_json": pending.delivery_ids_json,
            },
        )
        .sql("upsert pending webhook")?;
    Ok(())
}

/// Reads one pending webhook by delivery id.
pub fn find_pending(
    connection: &Connection,
    delivery_id: &str,
) -> StorageResult<Option<PendingWebhook>> {
    connection
        .query_row(
            "SELECT delivery_id, task_id, coalesce_key, due_at, state, task_json, request_json,
                    delivery_ids_json
             FROM scheduled_task_webhook_pending WHERE delivery_id = ?1",
            [delivery_id],
            map_pending,
        )
        .optional()
        .sql("read pending webhook")
}

fn map_pending(row: &rusqlite::Row<'_>) -> rusqlite::Result<PendingWebhook> {
    Ok(PendingWebhook {
        delivery_id: row.get("delivery_id")?,
        task_id: row.get("task_id")?,
        coalesce_key: row.get("coalesce_key")?,
        due_at: row.get("due_at")?,
        state: row.get("state")?,
        task_json: row.get("task_json")?,
        request_json: row.get("request_json")?,
        delivery_ids_json: row.get("delivery_ids_json")?,
    })
}

/// Lists pending webhooks due at or before `due_before`, using `idx_webhook_pending_due`.
pub fn list_due_pending(
    connection: &Connection,
    due_before: i64,
    limit: u32,
) -> StorageResult<Vec<PendingWebhook>> {
    let limit = i64::from(limit.clamp(1, 500));
    let mut statement = connection
        .prepare(
            "SELECT delivery_id, task_id, coalesce_key, due_at, state, task_json, request_json,
                    delivery_ids_json
             FROM scheduled_task_webhook_pending
             WHERE state = 'pending' AND due_at <= :due_before
             ORDER BY due_at ASC, delivery_id ASC
             LIMIT :limit",
        )
        .sql("prepare pending webhook listing")?;
    let rows = statement
        .query_map(
            rusqlite::named_params! { ":due_before": due_before, ":limit": limit },
            map_pending,
        )
        .sql("list due pending webhooks")?;
    let mut pending = Vec::new();
    for row in rows {
        pending.push(row.sql("decode pending webhook")?);
    }
    Ok(pending)
}

/// Stores a relay delivery id, returning `false` when the relay already forwarded it.
pub fn record_relay_delivery(
    connection: &Connection,
    relay_delivery_id: &str,
    task_id: &str,
    seen_at: &str,
) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "INSERT OR IGNORE INTO scheduled_task_webhook_relay_deliveries
                 (relay_delivery_id, task_id, seen_at)
             VALUES (:relay_delivery_id, :task_id, :seen_at)",
            rusqlite::named_params! {
                ":relay_delivery_id": relay_delivery_id,
                ":task_id": task_id,
                ":seen_at": seen_at,
            },
        )
        .sql("record relay delivery")?;
    Ok(changed == 1)
}

/// Stores a webhook replay key, returning `false` when `(task_id, replay_key)` was already seen.
pub fn record_replay_key(
    connection: &Connection,
    task_id: &str,
    replay_key: &str,
    delivery_id: &str,
    expires_at: i64,
) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "INSERT OR IGNORE INTO scheduled_task_webhook_replay_keys
                 (task_id, replay_key, delivery_id, expires_at)
             VALUES (:task_id, :replay_key, :delivery_id, :expires_at)",
            rusqlite::named_params! {
                ":task_id": task_id,
                ":replay_key": replay_key,
                ":delivery_id": delivery_id,
                ":expires_at": expires_at,
            },
        )
        .sql("record webhook replay key")?;
    Ok(changed == 1)
}

/// Drops replay keys that expired at or before `now`, returning how many rows went away.
pub fn prune_replay_keys(connection: &Connection, now: i64) -> StorageResult<usize> {
    connection
        .execute(
            "DELETE FROM scheduled_task_webhook_replay_keys WHERE expires_at <= ?1",
            [now],
        )
        .sql("prune webhook replay keys")
}
