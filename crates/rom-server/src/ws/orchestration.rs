//! Orchestration, project, filesystem, workspace, and diff WebSocket RPC handlers.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use rom_orchestrator::state as state_keys;
use rom_orchestrator::{
    CommandEnvelope, CommitOutcome, LiveEvent, OrchestrationActor, OrchestrationCommand,
    SubagentSummary, TurnMetrics, TurnTiming, TurnTokenUsage,
};
use rom_providers::acp::adapter::{AcpAdapterConfig, AcpProviderAdapter};
use rom_providers::adapter::{
    ProviderAdapter, ProviderDriverKind, ProviderEvent, RuntimeMode, SessionStartRequest,
    TurnRequest,
};
use rom_providers::drivers::process::OPTION_LAUNCH_ARGS;
use rom_runtime::auth::iso8601;
use rom_storage::StorageResult;
use rom_storage::stores::events::{self, EventQuery};
use rom_storage::stores::projections::{
    self, Checkpoint, Project, ThreadMessage, Turn, TurnItem, V2Thread,
};
use rom_vcs::{
    CheckpointStore, CreateWorktreeRequest, DiffEngine, DiffOptions, DiffSummary, FileDiff,
    FileStatus, GitClient, VcsError, WorktreeSubmodules, canonicalize, create_worktree,
    load_project_file,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::error::{ServerError, ServerResult};
use crate::state::ServerServices;
use crate::ws::turn_events::TurnRecorder;

const MAX_READ_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_WRITE_FILE_BYTES: usize = 8 * 1024 * 1024;
const MAX_SEARCH_RESULTS: usize = 500;
const SKIP_DIR_NAMES: &[&str] = &[".git", "node_modules", "target", ".next", ".astro", "dist"];

pub(crate) fn opt_str<'a>(payload: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        if let Some(value) = payload
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            return Some(value);
        }
    }
    None
}

pub(crate) fn req_str<'a>(payload: &'a Value, keys: &[&str], label: &str) -> ServerResult<&'a str> {
    opt_str(payload, keys)
        .ok_or_else(|| ServerError::InvalidRequest(format!("missing required `{label}` string")))
}

pub(crate) fn opt_bool(payload: &Value, keys: &[&str]) -> Option<bool> {
    for key in keys {
        if let Some(value) = payload.get(*key).and_then(Value::as_bool) {
            return Some(value);
        }
    }
    None
}

pub(crate) fn opt_u64(payload: &Value, keys: &[&str]) -> Option<u64> {
    for key in keys {
        if let Some(value) = payload.get(*key).and_then(Value::as_u64) {
            return Some(value);
        }
    }
    None
}

/// Decodes the first key that holds a value of type `T`, ignoring values of another shape.
pub(crate) fn opt_typed<T: DeserializeOwned>(payload: &Value, keys: &[&str]) -> Option<T> {
    keys.iter()
        .find_map(|key| T::deserialize(payload.get(*key)?).ok())
}

pub(crate) fn parse_json_str(raw: &str, fallback: Value) -> Value {
    serde_json::from_str(raw).unwrap_or(fallback)
}

pub(crate) fn ensure_iso_utc(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return iso8601(Utc::now());
    }
    if chrono::DateTime::parse_from_rfc3339(trimmed).is_ok() {
        return trimmed.to_owned();
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S") {
        return iso8601(naive.and_utc());
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S%.f") {
        return iso8601(naive.and_utc());
    }
    iso8601(Utc::now())
}

pub(crate) fn opt_iso_utc(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ensure_iso_utc)
}

/// Normalizes a provider driver or instance slug to match `^[a-zA-Z][a-zA-Z0-9_-]*$`
/// (mapping default `<kind>:default` slots to canonical wire IDs like `codex` and `claudeAgent`).
pub(crate) fn sanitize_provider_slug(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    let without_default = trimmed
        .strip_suffix(":default")
        .or_else(|| trimmed.strip_suffix(":DEFAULT"))
        .unwrap_or(trimmed);
    if without_default.eq_ignore_ascii_case("claude")
        || without_default.eq_ignore_ascii_case("claudeAgent")
    {
        return "claudeAgent".to_owned();
    }
    if without_default.eq_ignore_ascii_case("replay") {
        return "replay".to_owned();
    }
    let mut cleaned = String::with_capacity(without_default.len().min(64));
    for ch in without_default.chars() {
        if cleaned.len() >= 64 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            cleaned.push(ch);
        } else if ch == ':' || ch == '.' || ch == '/' || ch == ' ' {
            cleaned.push('_');
        }
    }
    if cleaned.is_empty() {
        return fallback.to_owned();
    }
    if !cleaned
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
    {
        let mut prefixed = format!("p_{cleaned}");
        prefixed.truncate(64);
        return prefixed;
    }
    cleaned
}

/// Resolves either a canonical wire `instanceId` (`codex`, `claudeAgent`, `replay`)
/// or an internal registry id (`codex:default`, `claude:default`, `replay:default`).
pub(crate) fn resolve_provider_adapter(
    providers: &rom_providers::registry::ProviderRegistry,
    provider_id: &str,
) -> Option<Arc<dyn rom_providers::adapter::ProviderAdapter>> {
    providers.get(provider_id).or_else(|| {
        if provider_id.eq_ignore_ascii_case("claudeAgent")
            || provider_id.eq_ignore_ascii_case("claude")
        {
            providers.get("claude:default")
        } else if !provider_id.contains(':') {
            providers.get(&format!("{provider_id}:default"))
        } else {
            None
        }
    })
}

fn sanitize_model_selection(raw: Option<&Value>, fallback_instance: &str) -> Option<Value> {
    let obj = raw.and_then(Value::as_object)?;
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let instance_raw = obj
        .get("instanceId")
        .or_else(|| obj.get("provider"))
        .and_then(Value::as_str)
        .unwrap_or(fallback_instance);
    let instance_id = sanitize_provider_slug(instance_raw, fallback_instance);
    let mut out = Map::new();
    out.insert("instanceId".to_owned(), Value::String(instance_id));
    out.insert("model".to_owned(), Value::String(model.to_owned()));
    if let Some(options) = obj.get("options")
        && (options.is_array() || options.is_object())
    {
        out.insert("options".to_owned(), options.clone());
    }
    Some(Value::Object(out))
}

fn normalize_runtime_mode(raw: &str) -> &'static str {
    match raw.trim() {
        "approval-required" => "approval-required",
        "auto-accept-edits" => "auto-accept-edits",
        "auto" => "auto",
        "full-access" => "full-access",
        _ => "auto-accept-edits",
    }
}

fn normalize_interaction_mode(raw: &str) -> &'static str {
    match raw.trim() {
        "plan" => "plan",
        _ => "default",
    }
}

fn normalize_run_status(raw: &str) -> &'static str {
    match raw.trim() {
        "preparing" => "preparing",
        "queued" => "queued",
        "starting" => "starting",
        "running" | "active" | "busy" => "running",
        "waiting" => "waiting",
        "completed" => "completed",
        "interrupted" => "interrupted",
        "failed" | "error" => "failed",
        "cancelled" => "cancelled",
        "rolled_back" => "rolled_back",
        _ => "completed",
    }
}

fn normalize_shell_status(raw: &str) -> &'static str {
    match raw.trim() {
        "idle" => "idle",
        other => normalize_run_status(other),
    }
}

fn filter_valid_project_scripts(raw: &str) -> Value {
    let parsed = parse_json_str(raw, json!([]));
    let Some(items) = parsed.as_array() else {
        return json!([]);
    };
    let valid: Vec<Value> = items
        .iter()
        .filter(|entry| {
            let Some(obj) = entry.as_object() else {
                return false;
            };
            let has_str = |k: &str| {
                obj.get(k)
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
            };
            let valid_icon = obj.get("icon").and_then(Value::as_str).is_some_and(|i| {
                matches!(
                    i,
                    "play" | "test" | "lint" | "configure" | "build" | "debug"
                )
            });
            has_str("id")
                && has_str("name")
                && has_str("command")
                && valid_icon
                && obj
                    .get("runOnWorktreeCreate")
                    .and_then(Value::as_bool)
                    .is_some()
        })
        .cloned()
        .collect();
    Value::Array(valid)
}

fn filter_valid_tracked_folders(raw: &str) -> Value {
    let parsed = parse_json_str(raw, json!([]));
    let Some(items) = parsed.as_array() else {
        return json!([]);
    };
    let valid: Vec<Value> = items
        .iter()
        .filter(|entry| {
            let Some(obj) = entry.as_object() else {
                return false;
            };
            obj.get("path")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
                && obj
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
        })
        .cloned()
        .collect();
    Value::Array(valid)
}

pub(crate) fn project_to_json(project: &Project) -> Value {
    let title = if project.title.trim().is_empty() {
        "Project"
    } else {
        project.title.trim()
    };
    let workspace_root = if project.workspace_root.trim().is_empty() {
        "/"
    } else {
        project.workspace_root.trim()
    };
    let default_model = project
        .default_model_selection_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|val| sanitize_model_selection(Some(&val), "codex"))
        .unwrap_or(Value::Null);
    let default_env_mode = project
        .default_thread_env_mode
        .as_deref()
        .and_then(|mode| match mode.trim() {
            "local" => Some(Value::String("local".to_owned())),
            "worktree" => Some(Value::String("worktree".to_owned())),
            _ => None,
        })
        .unwrap_or(Value::Null);
    let favicon_path = project
        .favicon_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(|path| Value::String(path.to_owned()))
        .unwrap_or(Value::Null);
    let project_icon = project
        .project_icon_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .filter(|val| val.get("kind").and_then(Value::as_str).is_some())
        .unwrap_or(Value::Null);

    json!({
        "id": project.project_id,
        "projectId": project.project_id,
        "title": title,
        "workspaceRoot": workspace_root,
        "scripts": filter_valid_project_scripts(&project.scripts_json),
        "createdAt": ensure_iso_utc(&project.created_at),
        "updatedAt": ensure_iso_utc(&project.updated_at),
        "deletedAt": opt_iso_utc(project.deleted_at.as_deref()),
        "defaultModelSelection": default_model,
        "defaultThreadEnvMode": default_env_mode,
        "faviconPath": favicon_path,
        "autoPull": project.auto_pull,
        "projectIcon": project_icon,
        "pinnedAt": opt_iso_utc(project.pinned_at.as_deref()),
        "archivedAt": opt_iso_utc(project.archived_at.as_deref()),
        "hasCustomTitle": project.has_custom_title,
        "trackedFolders": filter_valid_tracked_folders(&project.tracked_folders_json),
    })
}

pub(crate) fn v2_thread_to_json(thread: &V2Thread) -> Value {
    v2_thread_shell_to_json(thread, &[], &[], None)
}

fn v2_thread_shell_to_json(
    thread: &V2Thread,
    turns: &[Turn],
    messages: &[ThreadMessage],
    explicit_item_count: Option<i64>,
) -> Value {
    let extra = parse_json_str(&thread.payload_json, json!({}));
    let member = |key: &str| extra.get(key).cloned().unwrap_or(Value::Null);

    let instance_id = sanitize_provider_slug(
        thread
            .provider_instance_id
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(&thread.default_provider),
        "replay",
    );
    let model_selection = sanitize_model_selection(extra.get("modelSelection"), &instance_id)
        .unwrap_or_else(|| {
            let model_name = extra
                .get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .unwrap_or("default");
            json!({
                "instanceId": &instance_id,
                "model": model_name,
            })
        });

    let created_by = match extra.get("createdBy").and_then(Value::as_str) {
        Some("agent") => "agent",
        Some("system") => "system",
        _ => "user",
    };
    let creation_source = match extra.get("creationSource").and_then(Value::as_str) {
        Some("mobile") => "mobile",
        Some("mcp") => "mcp",
        Some("provider") => "provider",
        Some("server") => "server",
        _ => "web",
    };

    let parent_thread_id = extra
        .get("lineage")
        .and_then(|l| l.get("parentThreadId"))
        .or_else(|| extra.get("parentThreadId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let relationship = extra
        .get("lineage")
        .and_then(|l| l.get("relationshipToParent"))
        .and_then(Value::as_str)
        .and_then(|r| match r {
            "fork" => Some("fork"),
            "subagent" => Some("subagent"),
            _ => None,
        });
    let root_thread_id = extra
        .get("lineage")
        .and_then(|l| l.get("rootThreadId"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(&thread.thread_id)
        .to_owned();
    let mut lineage = json!({
        "parentThreadId": &parent_thread_id,
        "relationshipToParent": relationship,
        "rootThreadId": root_thread_id,
    });
    if let Some(side_chat) = extra
        .get("lineage")
        .and_then(|l| l.get("sideChat"))
        .and_then(Value::as_bool)
        && let Some(obj) = lineage.as_object_mut()
    {
        obj.insert("sideChat".to_owned(), Value::Bool(side_chat));
    }
    if let Some(workflow_step) = extra
        .get("lineage")
        .and_then(|l| l.get("workflowStep"))
        .and_then(Value::as_bool)
        && let Some(obj) = lineage.as_object_mut()
    {
        obj.insert("workflowStep".to_owned(), Value::Bool(workflow_step));
    }

    let latest_turn = turns.last();
    let active_turn = turns.iter().rev().find(|turn| {
        matches!(
            turn.status.as_str(),
            "preparing" | "queued" | "starting" | "running" | "waiting"
        )
    });
    let latest_run_id = latest_turn
        .map(|turn| Value::String(turn.run_id.clone()))
        .unwrap_or(Value::Null);
    let active_run_id = active_turn
        .map(|turn| Value::String(turn.run_id.clone()))
        .unwrap_or(Value::Null);

    let derived_status = if let Some(turn) = active_turn.or(latest_turn) {
        normalize_shell_status(&turn.status)
    } else if let Some(raw_status) = extra.get("status").and_then(Value::as_str) {
        normalize_shell_status(raw_status)
    } else {
        "idle"
    };

    let latest_visible_message = messages.last().map(|msg| {
        let role = match msg.role.as_str() {
            "assistant" => "assistant",
            "system" => "system",
            _ => "user",
        };
        json!({
            "id": msg.message_id,
            "role": role,
            "text": msg.text,
            "updatedAt": ensure_iso_utc(&msg.updated_at),
        })
    });
    let latest_user_message_at = messages
        .iter()
        .rev()
        .find(|msg| msg.role == "user")
        .map(|msg| ensure_iso_utc(&msg.created_at))
        .or_else(|| opt_iso_utc(extra.get("latestUserMessageAt").and_then(Value::as_str)));

    let item_count = explicit_item_count
        .unwrap_or_else(|| {
            extra
                .get("itemCount")
                .and_then(Value::as_i64)
                .unwrap_or(messages.len() as i64)
        })
        .max(0) as u64;

    let branch = extra
        .get("branch")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| Value::String(v.to_owned()))
        .unwrap_or(Value::Null);
    let worktree_path = extra
        .get("worktreePath")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| Value::String(v.to_owned()))
        .unwrap_or(Value::Null);
    let active_provider_thread_id = thread
        .active_provider_thread_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| Value::String(v.to_owned()))
        .unwrap_or(Value::Null);

    let settled_override = match extra.get("settledOverride").and_then(Value::as_str) {
        Some("settled") => Value::String("settled".to_owned()),
        Some("active") => Value::String("active".to_owned()),
        _ => Value::Null,
    };
    let settled_at = opt_iso_utc(extra.get("settledAt").and_then(Value::as_str));
    let pinned_at = opt_iso_utc(extra.get("pinnedAt").and_then(Value::as_str));
    let snoozed_until = opt_iso_utc(extra.get("snoozedUntil").and_then(Value::as_str));
    let snoozed_at = opt_iso_utc(extra.get("snoozedAt").and_then(Value::as_str));
    let last_visited_at = opt_iso_utc(extra.get("lastVisitedAt").and_then(Value::as_str));
    let title = if thread.title.trim().is_empty() {
        "New thread"
    } else {
        thread.title.trim()
    };

    let mut out = json!({
        "createdBy": created_by,
        "creationSource": creation_source,
        "id": thread.thread_id,
        "threadId": thread.thread_id,
        "projectId": thread.project_id,
        "title": title,
        "defaultProvider": thread.default_provider,
        "provider": thread.default_provider,
        "providerInstanceId": instance_id,
        "modelSelection": model_selection,
        "runtimeMode": normalize_runtime_mode(&thread.runtime_mode),
        "interactionMode": normalize_interaction_mode(&thread.interaction_mode),
        "branch": branch,
        "worktreePath": worktree_path,
        "lineage": lineage,
        "forkedFrom": Value::Null,
        "activeProviderThreadId": active_provider_thread_id,
        "latestRunId": latest_run_id,
        "activeRunId": active_run_id,
        "status": derived_status,
        "pendingRuntimeRequest": Value::Null,
        "latestVisibleMessage": latest_visible_message,
        "latestUserMessageAt": latest_user_message_at,
        "hasActionableProposedPlan": extra
            .get("hasActionableProposedPlan")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        "itemCount": item_count,
        "visibleItemCount": item_count,
        "createdAt": ensure_iso_utc(&thread.created_at),
        "updatedAt": ensure_iso_utc(&thread.updated_at),
        "archivedAt": opt_iso_utc(thread.archived_at.as_deref()),
        "settledOverride": settled_override,
        "settledAt": settled_at,
        "pinnedAt": pinned_at,
        "snoozedUntil": snoozed_until,
        "snoozedAt": snoozed_at,
        "lastVisitedAt": last_visited_at,
        "deletedAt": opt_iso_utc(thread.deleted_at.as_deref()),
        "parentThreadId": parent_thread_id,
        "forkRunIds": thread
            .fork_run_ids_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok()),
        "contextUsage": member(state_keys::CONTEXT_USAGE_KEY),
        "activity": member(state_keys::ACTIVITY_KEY),
        "timing": member(state_keys::LAST_TURN_TIMING_KEY),
        "tokenUsage": member(state_keys::LAST_TURN_TOKEN_USAGE_KEY),
        "tokensPerSecond": tokens_per_second(
            &extra,
            state_keys::LAST_TURN_TIMING_KEY,
            state_keys::LAST_TURN_TOKEN_USAGE_KEY,
        ),
        "subagents": extra
            .get(state_keys::SUBAGENTS_KEY)
            .filter(|subagents| subagents.is_array())
            .cloned()
            .unwrap_or_else(|| json!([])),
        "payload": extra,
    });

    if let Some(obj) = out.as_object_mut() {
        if let Some(turn) = latest_turn {
            obj.insert(
                "latestRunRequestedAt".to_owned(),
                Value::String(ensure_iso_utc(&turn.requested_at)),
            );
            if let Some(completed) = opt_iso_utc(turn.completed_at.as_deref()) {
                obj.insert("latestRunCompletedAt".to_owned(), Value::String(completed));
            }
        }
        if let Some(tags) = extra.get("tags").filter(|v| v.is_array()) {
            obj.insert("tags".to_owned(), tags.clone());
        }
    }
    out
}

/// Output tokens per second recorded under `timing_key` and `usage_key`, or `null`.
fn tokens_per_second(payload: &Value, timing_key: &str, usage_key: &str) -> Value {
    let timing = opt_typed::<TurnTiming>(payload, &[timing_key]);
    let usage = opt_typed::<TurnTokenUsage>(payload, &[usage_key]);
    timing
        .zip(usage)
        .and_then(|(timing, usage)| timing.tokens_per_second(usage.output_tokens))
        .map_or(Value::Null, |rate| json!((rate * 10.0).round() / 10.0))
}

/// Maps a child thread's latest turn status onto a subagent status.
fn subagent_status_for_turn(status: &str) -> &'static str {
    match status {
        "queued" | "preparing" => "pending",
        "waiting" => "waiting",
        "completed" => "completed",
        "failed" => "failed",
        "interrupted" | "cancelled" => "cancelled",
        _ => "running",
    }
}

/// Subagent summaries for tasks delegated over MCP, keyed by the thread that delegated them.
///
/// A task's status follows its child thread's latest turn, so a finished delegate stops showing
/// as running without anyone having to report back.
fn delegated_subagents(
    services: &ServerServices,
    conn: &rusqlite::Connection,
    parent_filter: Option<&str>,
) -> StorageResult<BTreeMap<String, Vec<SubagentSummary>>> {
    // Copy the records out first so no map shard stays locked across SQLite reads.
    let records: Vec<Value> = services
        .delegated_tasks
        .iter()
        .map(|entry| entry.value().clone())
        .collect();
    let mut by_parent: BTreeMap<String, Vec<SubagentSummary>> = BTreeMap::new();
    for record in &records {
        let Some(parent) = opt_str(record, &["parentThreadId"]) else {
            continue;
        };
        if parent_filter.is_some_and(|wanted| wanted != parent) {
            continue;
        }
        let child = opt_str(record, &["threadId"]);
        let mut status = opt_str(record, &["status"]).unwrap_or("running").to_owned();
        if status != "cancelled"
            && let Some(child) = child
            && let Some(turn) = projections::list_turns(conn, child)?.last()
        {
            status = subagent_status_for_turn(&turn.status).to_owned();
        }
        by_parent
            .entry(parent.to_owned())
            .or_default()
            .push(SubagentSummary {
                id: opt_str(record, &["taskId"]).unwrap_or_default().to_owned(),
                child_thread_id: child.map(str::to_owned),
                driver: opt_str(record, &["provider"]).map(str::to_owned),
                provider_instance_id: opt_str(record, &["providerInstanceId"]).map(str::to_owned),
                status,
            });
    }
    Ok(by_parent)
}

/// Appends delegated-task subagents a thread JSON does not list yet.
fn with_delegated_subagents(
    mut thread_json: Value,
    delegated: Option<&[SubagentSummary]>,
) -> Value {
    let Some(delegated) = delegated.filter(|summaries| !summaries.is_empty()) else {
        return thread_json;
    };
    if let Some(listed) = thread_json
        .get_mut("subagents")
        .and_then(Value::as_array_mut)
    {
        for summary in delegated {
            let known = listed
                .iter()
                .any(|entry| entry.get("id").and_then(Value::as_str) == Some(summary.id.as_str()));
            if !known && let Ok(value) = serde_json::to_value(summary) {
                listed.push(value);
            }
        }
    }
    thread_json
}

pub(crate) fn turn_to_json(turn: &Turn) -> Value {
    let payload = parse_json_str(&turn.payload_json, json!({}));
    let instance_id = sanitize_provider_slug(
        turn.provider_instance_id
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(&turn.provider),
        "replay",
    );
    let model_selection = sanitize_model_selection(payload.get("modelSelection"), &instance_id)
        .unwrap_or_else(|| {
            let model_name = payload
                .get("model")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .unwrap_or("default");
            json!({
                "instanceId": &instance_id,
                "model": model_name,
            })
        });
    let user_message_id = payload
        .get("userMessageId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map_or_else(|| format!("msg:{}", turn.run_id), str::to_owned);
    let requested_at = ensure_iso_utc(&turn.requested_at);
    let started_at = opt_iso_utc(payload.get("startedAt").and_then(Value::as_str))
        .or_else(|| Some(requested_at.clone()));

    json!({
        "id": turn.run_id,
        "runId": turn.run_id,
        "threadId": turn.thread_id,
        "ordinal": turn.ordinal.max(1),
        "provider": turn.provider,
        "providerInstanceId": instance_id,
        "modelSelection": model_selection,
        "providerThreadId": turn
            .provider_thread_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty()),
        "userMessageId": user_message_id,
        "rootNodeId": payload.get("rootNodeId").and_then(Value::as_str).filter(|v| !v.trim().is_empty()),
        "activeAttemptId": payload.get("activeAttemptId").and_then(Value::as_str).filter(|v| !v.trim().is_empty()),
        "status": normalize_run_status(&turn.status),
        "requestedAt": requested_at,
        "startedAt": started_at,
        "completedAt": opt_iso_utc(turn.completed_at.as_deref()),
        "checkpointId": payload.get("checkpointId").and_then(Value::as_str).filter(|v| !v.trim().is_empty()),
        "contextHandoffId": payload.get("contextHandoffId").and_then(Value::as_str).filter(|v| !v.trim().is_empty()),
        "timing": payload.get(state_keys::TURN_TIMING_KEY).cloned().unwrap_or(Value::Null),
        "tokenUsage": payload
            .get(state_keys::TURN_TOKEN_USAGE_KEY)
            .cloned()
            .unwrap_or(Value::Null),
        "tokensPerSecond": tokens_per_second(
            &payload,
            state_keys::TURN_TIMING_KEY,
            state_keys::TURN_TOKEN_USAGE_KEY,
        ),
        "payload": payload,
    })
}

pub(crate) fn turn_item_to_json(item: &TurnItem) -> Value {
    json!({
        "id": item.turn_item_id,
        "turnItemId": item.turn_item_id,
        "threadId": item.thread_id,
        "runId": item.run_id,
        "nodeId": item.node_id,
        "providerThreadId": item.provider_thread_id,
        "providerTurnId": item.provider_turn_id,
        "parentItemId": item.parent_item_id,
        "ordinal": item.ordinal.max(0),
        "type": item.item_type,
        "status": item.status,
        "updatedAt": ensure_iso_utc(&item.updated_at),
        "inlineWorkOutput": item.inline_work_output,
        "payload": parse_json_str(&item.payload_json, json!({})),
    })
}

fn normalize_turn_item_status(raw: &str) -> &'static str {
    match raw.trim() {
        "idle" => "idle",
        "pending" | "queued" | "preparing" => "pending",
        "running" | "active" | "busy" | "starting" => "running",
        "waiting" => "waiting",
        "completed" => "completed",
        "failed" | "error" => "failed",
        "cancelled" => "cancelled",
        "interrupted" => "interrupted",
        _ => "completed",
    }
}

fn contract_turn_item_from_row(item: &TurnItem) -> Option<Value> {
    let payload = parse_json_str(&item.payload_json, Value::Null);
    let obj = payload.as_object()?;
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(&item.item_type);
    if kind.trim().is_empty() {
        return None;
    }
    let has_contract_shape = obj.get("id").and_then(Value::as_str).is_some()
        && obj.get("threadId").and_then(Value::as_str).is_some()
        && obj.get("updatedAt").and_then(Value::as_str).is_some();
    if has_contract_shape {
        return Some(payload);
    }

    let updated_at = ensure_iso_utc(&item.updated_at);
    let status = normalize_turn_item_status(&item.status);
    let streaming = status == "running";
    let completed_at = if streaming {
        Value::Null
    } else {
        Value::String(updated_at.clone())
    };
    let text = obj.get("text").and_then(Value::as_str).unwrap_or("");
    let ordinal = item.ordinal.max(0) as u64;

    match kind {
        "user_message" => Some(json!({
            "id": item.turn_item_id,
            "threadId": item.thread_id,
            "runId": item.run_id,
            "nodeId": item.node_id,
            "providerThreadId": item.provider_thread_id,
            "providerTurnId": item.provider_turn_id,
            "nativeItemRef": Value::Null,
            "parentItemId": item.parent_item_id,
            "ordinal": ordinal,
            "status": status,
            "title": Value::Null,
            "startedAt": updated_at,
            "completedAt": completed_at,
            "updatedAt": updated_at,
            "createdBy": "user",
            "creationSource": "web",
            "type": "user_message",
            "messageId": item.turn_item_id,
            "inputIntent": "turn_start",
            "text": text,
            "attachments": [],
        })),
        "reasoning" => Some(json!({
            "id": item.turn_item_id,
            "threadId": item.thread_id,
            "runId": item.run_id,
            "nodeId": item.node_id,
            "providerThreadId": item.provider_thread_id,
            "providerTurnId": item.provider_turn_id,
            "nativeItemRef": Value::Null,
            "parentItemId": item.parent_item_id,
            "ordinal": ordinal,
            "status": status,
            "title": Value::Null,
            "startedAt": updated_at,
            "completedAt": completed_at,
            "updatedAt": updated_at,
            "type": "reasoning",
            "text": text,
            "streaming": streaming,
        })),
        "system_notice" | "error" => Some(json!({
            "id": item.turn_item_id,
            "threadId": item.thread_id,
            "runId": item.run_id,
            "nodeId": item.node_id,
            "providerThreadId": item.provider_thread_id,
            "providerTurnId": item.provider_turn_id,
            "nativeItemRef": Value::Null,
            "parentItemId": item.parent_item_id,
            "ordinal": ordinal,
            "status": status,
            "title": Value::Null,
            "startedAt": updated_at,
            "completedAt": completed_at,
            "updatedAt": updated_at,
            "type": "system_notice",
            "level": if kind == "error" { "error" } else { "info" },
            "message": text,
        })),
        _ => Some(json!({
            "id": item.turn_item_id,
            "threadId": item.thread_id,
            "runId": item.run_id,
            "nodeId": item.node_id,
            "providerThreadId": item.provider_thread_id,
            "providerTurnId": item.provider_turn_id,
            "nativeItemRef": Value::Null,
            "parentItemId": item.parent_item_id,
            "ordinal": ordinal,
            "status": status,
            "title": Value::Null,
            "startedAt": updated_at,
            "completedAt": completed_at,
            "updatedAt": updated_at,
            "type": "assistant_message",
            "messageId": item.turn_item_id,
            "text": text,
            "attachments": [],
            "streaming": streaming,
        })),
    }
}

fn synthetic_user_item_from_turn(turn: &Turn, prompt: &str, ordinal: usize) -> Value {
    let requested_at = ensure_iso_utc(&turn.requested_at);
    let message_id = format!("msg:{}", turn.run_id);
    json!({
        "id": format!("item:user:{}", turn.run_id),
        "threadId": turn.thread_id,
        "runId": turn.run_id,
        "nodeId": Value::Null,
        "providerThreadId": Value::Null,
        "providerTurnId": Value::Null,
        "nativeItemRef": Value::Null,
        "parentItemId": Value::Null,
        "ordinal": ordinal,
        "status": "completed",
        "title": Value::Null,
        "startedAt": requested_at,
        "completedAt": requested_at,
        "updatedAt": requested_at,
        "createdBy": "user",
        "creationSource": "web",
        "type": "user_message",
        "messageId": message_id,
        "inputIntent": "turn_start",
        "text": prompt,
        "attachments": [],
    })
}

fn synthetic_error_notice_from_turn(turn: &Turn, error: &str, ordinal: usize) -> Value {
    let updated_at = opt_iso_utc(turn.completed_at.as_deref())
        .unwrap_or_else(|| ensure_iso_utc(&turn.requested_at));
    json!({
        "id": format!("item:err:{}", turn.run_id),
        "threadId": turn.thread_id,
        "runId": turn.run_id,
        "nodeId": Value::Null,
        "providerThreadId": Value::Null,
        "providerTurnId": Value::Null,
        "nativeItemRef": Value::Null,
        "parentItemId": Value::Null,
        "ordinal": ordinal,
        "status": "failed",
        "title": Value::Null,
        "startedAt": updated_at,
        "completedAt": updated_at,
        "updatedAt": updated_at,
        "type": "system_notice",
        "level": "error",
        "message": error,
    })
}

fn synthetic_turn_item_from_message(message: &ThreadMessage, ordinal: usize) -> Value {
    let updated_at = ensure_iso_utc(&message.updated_at);
    let created_at = ensure_iso_utc(&message.created_at);
    let run_id = message
        .turn_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let status = if message.is_streaming {
        "running"
    } else {
        "completed"
    };
    let item_id = format!("item:{}", message.message_id);
    if message.role == "user" {
        json!({
            "id": item_id,
            "threadId": message.thread_id,
            "runId": run_id,
            "nodeId": Value::Null,
            "providerThreadId": Value::Null,
            "providerTurnId": Value::Null,
            "nativeItemRef": Value::Null,
            "parentItemId": Value::Null,
            "ordinal": ordinal,
            "status": status,
            "title": Value::Null,
            "startedAt": created_at,
            "completedAt": if message.is_streaming { Value::Null } else { Value::String(updated_at.clone()) },
            "updatedAt": updated_at,
            "createdBy": "user",
            "creationSource": "web",
            "type": "user_message",
            "messageId": message.message_id,
            "inputIntent": "turn_start",
            "text": message.text,
            "attachments": [],
        })
    } else {
        json!({
            "id": item_id,
            "threadId": message.thread_id,
            "runId": run_id,
            "nodeId": Value::Null,
            "providerThreadId": Value::Null,
            "providerTurnId": Value::Null,
            "nativeItemRef": Value::Null,
            "parentItemId": Value::Null,
            "ordinal": ordinal,
            "status": status,
            "title": Value::Null,
            "startedAt": created_at,
            "completedAt": if message.is_streaming { Value::Null } else { Value::String(updated_at.clone()) },
            "updatedAt": updated_at,
            "type": "assistant_message",
            "messageId": message.message_id,
            "text": message.text,
            "attachments": [],
            "streaming": message.is_streaming,
        })
    }
}

pub(crate) fn checkpoint_to_json(checkpoint: &Checkpoint) -> Value {
    let payload = parse_json_str(&checkpoint.payload_json, json!({}));
    let ref_name = payload
        .get("ref")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map_or_else(
            || format!("refs/romulus/checkpoints/{}", checkpoint.checkpoint_id),
            str::to_owned,
        );
    let status = match checkpoint.status.as_str() {
        "ready" | "missing" | "error" | "stale" => checkpoint.status.as_str(),
        _ => "ready",
    };
    let files = payload
        .get("files")
        .filter(|v| v.is_array())
        .cloned()
        .unwrap_or_else(|| json!([]));

    json!({
        "id": checkpoint.checkpoint_id,
        "checkpointId": checkpoint.checkpoint_id,
        "threadId": checkpoint.thread_id,
        "scopeId": checkpoint.scope_id,
        "runId": checkpoint.run_id,
        "nodeId": checkpoint.node_id,
        "parentCheckpointId": checkpoint.parent_checkpoint_id,
        "ordinalWithinScope": checkpoint.ordinal_within_scope.max(0),
        "appRunOrdinal": checkpoint.app_run_ordinal.filter(|v| *v > 0),
        "ref": ref_name,
        "status": status,
        "files": files,
        "capturedAt": ensure_iso_utc(&checkpoint.captured_at),
        "payload": payload,
    })
}

pub(crate) fn list_all_v2_threads(services: &ServerServices) -> ServerResult<Vec<V2Thread>> {
    let projects = services.storage.read(projections::list_projects)?;
    let mut threads = Vec::new();
    for project in projects {
        let project_threads = services
            .storage
            .read(|conn| projections::list_v2_threads(conn, &project.project_id))?;
        threads.extend(project_threads);
    }
    threads.sort_by(|left, right| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| left.thread_id.cmp(&right.thread_id))
    });
    Ok(threads)
}

pub(crate) fn live_event_to_shell_stream_item(
    services: &ServerServices,
    event: &LiveEvent,
) -> Option<Value> {
    let seq = event.sequence;
    if !event.thread_id.trim().is_empty() {
        let loaded = services.storage.read(|conn| {
            let Some(thread) = projections::get_v2_thread(conn, &event.thread_id)? else {
                return Ok(None);
            };
            if thread.deleted_at.is_some() {
                return Ok(Some((None, thread.archived_at.is_some())));
            }
            let turns = projections::list_turns(conn, &thread.thread_id)?;
            let messages = projections::list_messages(conn, &thread.thread_id)?;
            let item_count = projections::turn_item_count(conn, &thread.thread_id)?;
            let delegated = delegated_subagents(services, conn, Some(&thread.thread_id))?;
            let shell = with_delegated_subagents(
                v2_thread_shell_to_json(&thread, &turns, &messages, Some(item_count)),
                delegated.get(&thread.thread_id).map(Vec::as_slice),
            );
            Ok(Some((Some(shell), thread.archived_at.is_some())))
        });
        if let Ok(Some((Some(shell), is_archived))) = loaded {
            return Some(json!({
                "kind": "thread.updated",
                "sequence": seq,
                "location": if is_archived { "archive" } else { "active" },
                "thread": shell,
            }));
        }
        if let Ok(Some((None, is_archived))) = loaded {
            return Some(json!({
                "kind": "thread.removed",
                "sequence": seq,
                "location": if is_archived { "archive" } else { "active" },
                "threadId": event.thread_id,
            }));
        }
    }
    if let Some(project_id) = event.payload.get("projectId").and_then(Value::as_str)
        && let Ok(Some(project)) = services
            .storage
            .read(|conn| projections::get_project(conn, project_id))
    {
        if project.deleted_at.is_some() {
            return Some(json!({
                "kind": "project.removed",
                "sequence": seq,
                "projectId": project.project_id,
            }));
        }
        return Some(json!({
            "kind": "project.updated",
            "sequence": seq,
            "project": project_to_json(&project),
        }));
    }
    None
}

pub(crate) fn build_shell_snapshot(
    services: &ServerServices,
    archived_only: bool,
) -> ServerResult<Value> {
    let (sequence, active_projects, archived_projects, active_threads, archived_threads) =
        services.storage.read(|conn| {
            let sequence = events::latest_sequence(conn)?.max(0);
            let delegated = delegated_subagents(services, conn, None)?;
            let all_projects = projections::list_projects(conn)?;
            let mut active_projects = Vec::new();
            let mut archived_projects = Vec::new();
            let mut active_threads = Vec::new();
            let mut archived_threads = Vec::new();
            for project in all_projects {
                if project.deleted_at.is_some() {
                    continue;
                }
                if project.archived_at.is_some() {
                    archived_projects.push(project_to_json(&project));
                } else {
                    active_projects.push(project_to_json(&project));
                }
                let project_threads = projections::list_v2_threads(conn, &project.project_id)?;
                for thread in project_threads {
                    if thread.deleted_at.is_some() {
                        continue;
                    }
                    let turns = projections::list_turns(conn, &thread.thread_id)?;
                    let messages = projections::list_messages(conn, &thread.thread_id)?;
                    let item_count = projections::turn_item_count(conn, &thread.thread_id)?;
                    let shell = with_delegated_subagents(
                        v2_thread_shell_to_json(&thread, &turns, &messages, Some(item_count)),
                        delegated.get(&thread.thread_id).map(Vec::as_slice),
                    );
                    if thread.archived_at.is_some() {
                        archived_threads.push(shell);
                    } else {
                        active_threads.push(shell);
                    }
                }
            }
            Ok((
                sequence,
                active_projects,
                archived_projects,
                active_threads,
                archived_threads,
            ))
        })?;

    if archived_only {
        return Ok(json!({
            "schemaVersion": 2,
            "snapshotSequence": sequence,
            "projects": archived_projects,
            "threads": archived_threads,
        }));
    }

    Ok(json!({
        "schemaVersion": 2,
        "snapshotSequence": sequence,
        "projects": active_projects,
        "threads": active_threads,
        "archivedThreads": archived_threads,
    }))
}

pub(crate) fn build_thread_projection(
    services: &ServerServices,
    thread_id: &str,
) -> ServerResult<Value> {
    build_thread_projection_with_sequence(services, thread_id).map(|(_, projection)| projection)
}

pub(crate) fn build_thread_projection_with_sequence(
    services: &ServerServices,
    thread_id: &str,
) -> ServerResult<(i64, Value)> {
    let data = services.storage.read(|conn| {
        let sequence = events::latest_sequence(conn)?.max(0);
        let thread = projections::get_v2_thread(conn, thread_id)?;
        let Some(thread) = thread else {
            return Ok(None);
        };
        let project = projections::get_project(conn, &thread.project_id)?;
        let turns = projections::list_turns(conn, thread_id)?;
        let turn_items = projections::list_turn_items(conn, thread_id)?;
        let checkpoints = projections::list_checkpoints(conn, thread_id)?;
        let messages = projections::list_messages(conn, thread_id)?;
        let item_count = projections::turn_item_count(conn, thread_id)?;
        let delegated = delegated_subagents(services, conn, Some(thread_id))?;
        Ok(Some((
            sequence,
            project,
            thread,
            turns,
            turn_items,
            checkpoints,
            messages,
            (item_count, delegated),
        )))
    })?;

    let Some((
        sequence,
        project,
        thread,
        turns,
        turn_items,
        checkpoints,
        messages,
        (item_count, delegated),
    )) = data
    else {
        return Err(ServerError::NotFound(format!(
            "thread `{thread_id}` not found"
        )));
    };

    let mut messages_json: Vec<Value> = messages.iter().map(message_to_json).collect();

    let mut contract_items: Vec<Value> = turn_items
        .iter()
        .filter_map(contract_turn_item_from_row)
        .collect();
    if contract_items.is_empty() && !messages.is_empty() {
        contract_items = messages
            .iter()
            .enumerate()
            .map(|(idx, msg)| synthetic_turn_item_from_message(msg, idx))
            .collect();
    }

    // Ensure every Rust-orchestrated Turn's user prompt (and failure notice, if failed) is
    // surfaced in both `turnItems` and `messages` when no explicit row was recorded.
    let mut ordered_items: Vec<Value> = Vec::with_capacity(contract_items.len() + turns.len());
    let mut consumed_indices = vec![false; contract_items.len()];
    for turn in &turns {
        let turn_payload = parse_json_str(&turn.payload_json, json!({}));
        let has_user_item = contract_items.iter().any(|item| {
            item.get("runId").and_then(Value::as_str) == Some(turn.run_id.as_str())
                && item.get("type").and_then(Value::as_str) == Some("user_message")
        });
        if !has_user_item
            && let Some(prompt) = turn_payload
                .get("prompt")
                .and_then(Value::as_str)
                .filter(|text| !text.trim().is_empty())
        {
            let ord = ordered_items.len();
            ordered_items.push(synthetic_user_item_from_turn(turn, prompt, ord));
            let msg_id = format!("msg:{}", turn.run_id);
            if !messages_json
                .iter()
                .any(|m| m.get("id").and_then(Value::as_str) == Some(msg_id.as_str()))
            {
                let requested_at = ensure_iso_utc(&turn.requested_at);
                messages_json.push(json!({
                    "createdBy": "user",
                    "creationSource": "web",
                    "id": msg_id,
                    "messageId": format!("msg:{}", turn.run_id),
                    "threadId": turn.thread_id,
                    "runId": turn.run_id,
                    "nodeId": Value::Null,
                    "role": "user",
                    "text": prompt,
                    "attachments": [],
                    "streaming": false,
                    "isStreaming": false,
                    "createdAt": requested_at,
                    "updatedAt": requested_at,
                }));
            }
        }
        for (idx, item) in contract_items.iter().enumerate() {
            if !consumed_indices[idx]
                && item.get("runId").and_then(Value::as_str) == Some(turn.run_id.as_str())
            {
                consumed_indices[idx] = true;
                ordered_items.push(item.clone());
            }
        }
        if turn.status == "failed"
            && let Some(err_msg) = turn_payload
                .get("error")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        {
            let has_notice = ordered_items.iter().any(|item| {
                item.get("runId").and_then(Value::as_str) == Some(turn.run_id.as_str())
                    && matches!(
                        item.get("type").and_then(Value::as_str),
                        Some("system_notice" | "error")
                    )
            });
            if !has_notice {
                let ord = ordered_items.len();
                ordered_items.push(synthetic_error_notice_from_turn(turn, err_msg, ord));
            }
        }
    }
    for (idx, item) in contract_items.into_iter().enumerate() {
        if !consumed_indices[idx] {
            ordered_items.push(item);
        }
    }
    for (ordinal, item) in ordered_items.iter_mut().enumerate() {
        if let Some(obj) = item.as_object_mut() {
            obj.insert("ordinal".to_owned(), Value::from(ordinal as u64));
        }
    }
    let contract_items = ordered_items;
    let effective_item_count = item_count.max(contract_items.len() as i64);
    let thread_json = with_delegated_subagents(
        v2_thread_shell_to_json(&thread, &turns, &messages, Some(effective_item_count)),
        delegated.get(thread_id).map(Vec::as_slice),
    );
    let visible_turn_items: Vec<Value> = contract_items
        .iter()
        .enumerate()
        .map(|(position, item)| {
            let source_item_id = item
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("item-0")
                .to_owned();
            json!({
                "position": position,
                "visibility": "local",
                "sourceThreadId": thread.thread_id,
                "sourceItemId": source_item_id,
                "item": item,
            })
        })
        .collect();

    let runs_json: Vec<Value> = turns.iter().map(turn_to_json).collect();
    let checkpoints_json: Vec<Value> = checkpoints.iter().map(checkpoint_to_json).collect();

    Ok((
        sequence,
        json!({
            "snapshotSequence": sequence,
            "sequence": sequence,
            "threadId": thread.thread_id,
            "projectId": thread.project_id,
            "project": project.as_ref().map(project_to_json),
            "thread": thread_json,
            "runs": runs_json,
            "attempts": [],
            "nodes": [],
            "subagents": [],
            "providerSessions": [],
            "providerThreads": [],
            "providerTurns": [],
            "runtimeRequests": [],
            "messages": messages_json,
            "plans": [],
            "turnItems": contract_items,
            "checkpointScopes": [],
            "checkpoints": checkpoints_json,
            "contextHandoffs": [],
            "contextTransfers": [],
            "visibleTurnItems": visible_turn_items,
            "itemCount": item_count.max(0),
            "updatedAt": ensure_iso_utc(&thread.updated_at),
        }),
    ))
}

fn message_to_json(message: &ThreadMessage) -> Value {
    let role = match message.role.as_str() {
        "assistant" => "assistant",
        "system" => "system",
        _ => "user",
    };
    let created_by = match role {
        "assistant" => "agent",
        "system" => "system",
        _ => "user",
    };
    json!({
        "createdBy": created_by,
        "creationSource": "web",
        "id": message.message_id,
        "messageId": message.message_id,
        "threadId": message.thread_id,
        "runId": message
            .turn_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty()),
        "nodeId": Value::Null,
        "role": role,
        "text": message.text,
        "attachments": [],
        "streaming": message.is_streaming,
        "isStreaming": message.is_streaming,
        "createdAt": ensure_iso_utc(&message.created_at),
        "updatedAt": ensure_iso_utc(&message.updated_at),
    })
}

pub(crate) fn parse_orchestration_command(
    payload: &Value,
) -> ServerResult<(String, OrchestrationActor, OrchestrationCommand)> {
    let command_obj = payload.get("command").unwrap_or(payload);
    let command_type = req_str(command_obj, &["type", "commandType"], "type")?;
    let command_id = opt_str(payload, &["commandId"])
        .or_else(|| opt_str(command_obj, &["commandId"]))
        .map_or_else(|| format!("cmd-{}", Uuid::new_v4()), str::to_owned);
    let actor = match opt_str(payload, &["actor"])
        .or_else(|| opt_str(command_obj, &["actor"]))
        .unwrap_or("user")
    {
        "agent" => OrchestrationActor::Agent,
        "system" => OrchestrationActor::System,
        _ => OrchestrationActor::User,
    };

    let command = match command_type {
        "project.create" => OrchestrationCommand::ProjectCreate {
            project_id: opt_str(command_obj, &["projectId", "id"])
                .map_or_else(|| format!("proj-{}", Uuid::new_v4()), str::to_owned),
            title: req_str(command_obj, &["title", "name"], "title")?.to_owned(),
            workspace_root: req_str(
                command_obj,
                &["workspaceRoot", "workspace_root", "cwd", "path"],
                "workspaceRoot",
            )?
            .to_owned(),
        },
        "project.update" => OrchestrationCommand::ProjectUpdate {
            project_id: req_str(command_obj, &["projectId", "id"], "projectId")?.to_owned(),
            title: opt_str(command_obj, &["title", "name"]).map(str::to_owned),
            default_thread_env_mode: opt_str(
                command_obj,
                &["defaultThreadEnvMode", "default_thread_env_mode"],
            )
            .map(str::to_owned),
        },
        "project.archive" => OrchestrationCommand::ProjectArchive {
            project_id: req_str(command_obj, &["projectId", "id"], "projectId")?.to_owned(),
            archived: opt_bool(command_obj, &["archived"]).unwrap_or(true),
        },
        "project.pin" => OrchestrationCommand::ProjectPin {
            project_id: req_str(command_obj, &["projectId", "id"], "projectId")?.to_owned(),
            pinned: opt_bool(command_obj, &["pinned"]).unwrap_or(true),
        },
        "thread.create" => {
            let model_sel_instance = command_obj
                .get("modelSelection")
                .and_then(|sel| sel.get("instanceId").or_else(|| sel.get("provider")))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty());
            let provider = opt_str(command_obj, &["provider", "defaultProvider"])
                .or(model_sel_instance)
                .unwrap_or("replay")
                .to_owned();
            let provider_instance_id =
                opt_str(command_obj, &["providerInstanceId", "provider_instance_id"])
                    .or(model_sel_instance)
                    .map(str::to_owned);
            OrchestrationCommand::ThreadCreate {
                thread_id: opt_str(command_obj, &["threadId", "id"])
                    .map_or_else(|| format!("thr-{}", Uuid::new_v4()), str::to_owned),
                project_id: req_str(command_obj, &["projectId"], "projectId")?.to_owned(),
                title: opt_str(command_obj, &["title"])
                    .unwrap_or("New thread")
                    .to_owned(),
                provider,
                provider_instance_id,
                runtime_mode: opt_str(command_obj, &["runtimeMode", "runtime_mode"])
                    .unwrap_or("auto-accept-edits")
                    .to_owned(),
                interaction_mode: opt_str(command_obj, &["interactionMode", "interaction_mode"])
                    .unwrap_or("default")
                    .to_owned(),
            }
        }
        "thread.fork" => OrchestrationCommand::ThreadFork {
            source_thread_id: req_str(
                command_obj,
                &["sourceThreadId", "threadId"],
                "sourceThreadId",
            )?
            .to_owned(),
            target_thread_id: opt_str(command_obj, &["targetThreadId", "newThreadId"])
                .map_or_else(|| format!("thr-{}", Uuid::new_v4()), str::to_owned),
            title: opt_str(command_obj, &["title"]).map(str::to_owned),
            from_run_id: opt_str(command_obj, &["fromRunId", "runId"]).map(str::to_owned),
        },
        "thread.archive" => OrchestrationCommand::ThreadArchive {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            archived: opt_bool(command_obj, &["archived"]).unwrap_or(true),
        },
        "thread.unarchive" => OrchestrationCommand::ThreadArchive {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            archived: false,
        },
        "thread.pin" => OrchestrationCommand::ThreadPin {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            pinned: opt_bool(command_obj, &["pinned"]).unwrap_or(true),
        },
        "thread.unpin" => OrchestrationCommand::ThreadPin {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            pinned: false,
        },
        "thread.settle" => OrchestrationCommand::ThreadSettle {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            settled: opt_bool(command_obj, &["settled"]).unwrap_or(true),
        },
        "thread.unsettle" => OrchestrationCommand::ThreadSettle {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            settled: false,
        },
        "thread.snooze" => OrchestrationCommand::ThreadSnooze {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            snoozed_until: opt_str(command_obj, &["snoozedUntil", "snoozed_until"])
                .map(str::to_owned),
        },
        "thread.unsnooze" => OrchestrationCommand::ThreadSnooze {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            snoozed_until: None,
        },
        "thread.delete" => OrchestrationCommand::ThreadDelete {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
        },
        "thread.title.update" | "thread.meta.update" => OrchestrationCommand::ThreadTitleUpdate {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            title: req_str(command_obj, &["title"], "title")?.to_owned(),
        },
        "turn.dispatch" | "message.dispatch" | "thread.turn.start" => {
            let prompt = opt_str(command_obj, &["prompt", "text", "message"])
                .or_else(|| {
                    command_obj
                        .get("message")
                        .and_then(|msg| msg.get("text"))
                        .and_then(Value::as_str)
                })
                .ok_or_else(|| ServerError::InvalidRequest("missing turn `prompt`".to_owned()))?;
            let provider = opt_str(command_obj, &["provider"])
                .or_else(|| {
                    command_obj
                        .get("modelSelection")
                        .and_then(|sel| sel.get("instanceId").or_else(|| sel.get("provider")))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                })
                .map(str::to_owned);
            OrchestrationCommand::TurnDispatch {
                thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
                run_id: opt_str(command_obj, &["runId", "turnId"])
                    .map_or_else(|| format!("run-{}", Uuid::new_v4()), str::to_owned),
                prompt: prompt.to_owned(),
                provider,
            }
        }
        "turn.queue" => OrchestrationCommand::TurnQueue {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            run_id: opt_str(command_obj, &["runId", "turnId"])
                .map_or_else(|| format!("run-{}", Uuid::new_v4()), str::to_owned),
            prompt: req_str(command_obj, &["prompt", "text"], "prompt")?.to_owned(),
        },
        "turn.start" => OrchestrationCommand::TurnStart {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            run_id: req_str(command_obj, &["runId", "turnId"], "runId")?.to_owned(),
        },
        "turn.complete" => OrchestrationCommand::TurnComplete {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            run_id: req_str(command_obj, &["runId", "turnId"], "runId")?.to_owned(),
            summary: opt_str(command_obj, &["summary"]).map(str::to_owned),
            metrics: TurnMetrics {
                token_usage: opt_typed(command_obj, &["tokenUsage", "turnTokenUsage"]),
                timing: opt_typed(command_obj, &["timing"]),
                context_usage: opt_typed(command_obj, &["contextUsage"]),
                model: opt_str(command_obj, &["model"]).map(str::to_owned),
            },
        },
        "turn.fail" => OrchestrationCommand::TurnFail {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            run_id: req_str(command_obj, &["runId", "turnId"], "runId")?.to_owned(),
            error: opt_str(command_obj, &["error", "message"])
                .unwrap_or("turn failed")
                .to_owned(),
        },
        "turn.interrupt" | "run.interrupt" | "thread.stop" | "thread.turn.interrupt" => {
            OrchestrationCommand::TurnInterrupt {
                thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
                run_id: req_str(command_obj, &["runId", "turnId"], "runId")?.to_owned(),
                reason: opt_str(command_obj, &["reason"]).map(str::to_owned),
            }
        }
        "turn.force-stop" => OrchestrationCommand::TurnForceStop {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            run_id: req_str(command_obj, &["runId", "turnId"], "runId")?.to_owned(),
            reason: opt_str(command_obj, &["reason"]).map(str::to_owned),
        },
        "turn-item.start" => OrchestrationCommand::TurnItemStart {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            run_id: req_str(command_obj, &["runId", "turnId"], "runId")?.to_owned(),
            turn_item_id: opt_str(command_obj, &["turnItemId", "itemId"])
                .map_or_else(|| format!("item-{}", Uuid::new_v4()), str::to_owned),
            item_type: opt_str(command_obj, &["itemType", "kind"])
                .unwrap_or("assistant_message")
                .to_owned(),
        },
        "turn-item.delta" => OrchestrationCommand::TurnItemDelta {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            run_id: req_str(command_obj, &["runId", "turnId"], "runId")?.to_owned(),
            turn_item_id: req_str(command_obj, &["turnItemId", "itemId"], "turnItemId")?.to_owned(),
            delta: req_str(command_obj, &["delta", "textDelta"], "delta")?.to_owned(),
        },
        "turn-item.complete" => OrchestrationCommand::TurnItemComplete {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            run_id: req_str(command_obj, &["runId", "turnId"], "runId")?.to_owned(),
            turn_item_id: req_str(command_obj, &["turnItemId", "itemId"], "turnItemId")?.to_owned(),
        },
        "permission.request" => OrchestrationCommand::PermissionRequest {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            run_id: req_str(command_obj, &["runId", "turnId"], "runId")?.to_owned(),
            request_id: opt_str(command_obj, &["requestId"])
                .map_or_else(|| format!("perm-{}", Uuid::new_v4()), str::to_owned),
            title: req_str(command_obj, &["title", "action"], "title")?.to_owned(),
        },
        "permission.respond" => OrchestrationCommand::PermissionRespond {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            run_id: req_str(command_obj, &["runId", "turnId"], "runId")?.to_owned(),
            request_id: req_str(command_obj, &["requestId"], "requestId")?.to_owned(),
            decision: req_str(command_obj, &["decision"], "decision")?.to_owned(),
        },
        "checkpoint.capture" => OrchestrationCommand::CheckpointCapture {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            scope_id: opt_str(command_obj, &["scopeId"])
                .unwrap_or("workspace")
                .to_owned(),
            checkpoint_id: opt_str(command_obj, &["checkpointId"])
                .map_or_else(|| format!("chk-{}", Uuid::new_v4()), str::to_owned),
            run_id: opt_str(command_obj, &["runId", "turnId"]).map(str::to_owned),
        },
        "checkpoint.rollback" => OrchestrationCommand::CheckpointRollback {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            scope_id: opt_str(command_obj, &["scopeId"])
                .unwrap_or("workspace")
                .to_owned(),
            checkpoint_id: req_str(command_obj, &["checkpointId"], "checkpointId")?.to_owned(),
            restore_files: opt_bool(command_obj, &["restoreFiles"]).unwrap_or(true),
        },
        "checkpoint.rollback.fail" => {
            return Err(ServerError::Forbidden(
                "clients cannot dispatch server-internal `checkpoint.rollback.fail`".to_owned(),
            ));
        }
        "subagent.launch" => OrchestrationCommand::SubagentLaunch {
            parent_thread_id: req_str(command_obj, &["parentThreadId"], "parentThreadId")?
                .to_owned(),
            parent_run_id: req_str(command_obj, &["parentRunId"], "parentRunId")?.to_owned(),
            node_id: opt_str(command_obj, &["nodeId"])
                .map_or_else(|| format!("node-{}", Uuid::new_v4()), str::to_owned),
            child_thread_id: req_str(command_obj, &["childThreadId"], "childThreadId")?.to_owned(),
            task: req_str(command_obj, &["task"], "task")?.to_owned(),
            driver: opt_str(command_obj, &["driver", "driverKind", "provider"]).map(str::to_owned),
            provider_instance_id: opt_str(
                command_obj,
                &["providerInstanceId", "provider_instance_id"],
            )
            .map(str::to_owned),
        },
        "subagent.complete" => OrchestrationCommand::SubagentComplete {
            parent_thread_id: req_str(command_obj, &["parentThreadId"], "parentThreadId")?
                .to_owned(),
            node_id: req_str(command_obj, &["nodeId"], "nodeId")?.to_owned(),
            status: opt_str(command_obj, &["status"])
                .unwrap_or("completed")
                .to_owned(),
            summary: opt_str(command_obj, &["summary"]).map(str::to_owned),
        },
        "subagent.cancel" => OrchestrationCommand::SubagentCancel {
            parent_thread_id: req_str(command_obj, &["parentThreadId"], "parentThreadId")?
                .to_owned(),
            node_id: req_str(command_obj, &["nodeId"], "nodeId")?.to_owned(),
            reason: opt_str(command_obj, &["reason"]).map(str::to_owned),
        },
        "workflow.run.start" => OrchestrationCommand::WorkflowRunStart {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            workflow_run_id: opt_str(command_obj, &["workflowRunId", "runId"])
                .map_or_else(|| format!("wfr-{}", Uuid::new_v4()), str::to_owned),
            script: req_str(command_obj, &["script"], "script")?.to_owned(),
        },
        "workflow.run.stop" => OrchestrationCommand::WorkflowRunStop {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            workflow_run_id: req_str(command_obj, &["workflowRunId", "runId"], "workflowRunId")?
                .to_owned(),
            reason: opt_str(command_obj, &["reason"]).map(str::to_owned),
        },
        other => {
            return Err(ServerError::InvalidRequest(format!(
                "unsupported orchestration command `{other}`"
            )));
        }
    };

    Ok((command_id, actor, command))
}

pub(crate) fn commit_outcome_to_json(outcome: &CommitOutcome) -> Value {
    match outcome {
        CommitOutcome::Applied(commit) => json!({
            "commandId": commit.command_id,
            "aggregateId": commit.aggregate_id,
            "replayed": false,
            "sequence": commit.result_sequence,
            "resultSequence": commit.result_sequence,
            "events": commit.events.iter().map(|event| json!({
                "eventId": event.event_id,
                "sequence": event.sequence,
                "kind": event.kind.as_str(),
                "threadId": event.thread_id,
                "runId": event.run_id,
            })).collect::<Vec<_>>(),
            "effects": commit.effects,
        }),
        CommitOutcome::Replayed(receipt) => json!({
            "commandId": receipt.command_id,
            "aggregateId": receipt.thread_id,
            "replayed": true,
            "sequence": receipt.result_sequence,
            "resultSequence": receipt.result_sequence,
            "status": receipt.status,
            "acceptedAt": receipt.accepted_at,
            "events": [],
            "effects": [],
        }),
    }
}

fn persist_thread_patch(
    services: &ServerServices,
    thread_id: &str,
    patch_fn: impl FnOnce(&mut V2Thread, &mut Map<String, Value>),
) -> ServerResult<i64> {
    let now = iso8601(Utc::now());
    services
        .storage
        .with_write_tx(|conn| {
            let Some(mut thread) = projections::get_v2_thread(conn, thread_id)? else {
                return Ok(None);
            };
            let mut extra = parse_json_str(&thread.payload_json, json!({}))
                .as_object()
                .cloned()
                .unwrap_or_default();
            patch_fn(&mut thread, &mut extra);
            thread.payload_json = Value::Object(extra).to_string();
            thread.updated_at = now;
            projections::upsert_v2_thread(conn, &thread)?;
            let seq = events::latest_sequence(conn)?.max(0);
            Ok(Some(seq))
        })?
        .ok_or_else(|| ServerError::NotFound(format!("thread `{thread_id}` not found")))
}

fn try_handle_v2_thread_command(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Option<Value>> {
    let command_obj = payload.get("command").unwrap_or(payload);
    let Some(command_type) = opt_str(command_obj, &["type", "commandType"]) else {
        return Ok(None);
    };
    match command_type {
        "thread.model-selection.set" => {
            let thread_id = req_str(command_obj, &["threadId"], "threadId")?;
            let model_selection = command_obj.get("modelSelection").cloned();
            let seq = persist_thread_patch(services, thread_id, |thread, extra| {
                if let Some(sel) = model_selection {
                    if let Some(instance_id) = sel
                        .get("instanceId")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                    {
                        thread.provider_instance_id = Some(instance_id.to_owned());
                        thread.default_provider = instance_id.to_owned();
                    }
                    extra.insert("modelSelection".to_owned(), sel);
                }
            })?;
            Ok(Some(json!({ "sequence": seq })))
        }
        "thread.runtime-mode.set" => {
            let thread_id = req_str(command_obj, &["threadId"], "threadId")?;
            let runtime_mode = req_str(command_obj, &["runtimeMode"], "runtimeMode")?.to_owned();
            let seq = persist_thread_patch(services, thread_id, |thread, _| {
                thread.runtime_mode = normalize_runtime_mode(&runtime_mode).to_owned();
            })?;
            Ok(Some(json!({ "sequence": seq })))
        }
        "thread.interaction-mode.set" => {
            let thread_id = req_str(command_obj, &["threadId"], "threadId")?;
            let mode = req_str(command_obj, &["interactionMode"], "interactionMode")?.to_owned();
            let seq = persist_thread_patch(services, thread_id, |thread, _| {
                thread.interaction_mode = normalize_interaction_mode(&mode).to_owned();
            })?;
            Ok(Some(json!({ "sequence": seq })))
        }
        "thread.visit" => {
            let thread_id = req_str(command_obj, &["threadId"], "threadId")?;
            let visited_at = opt_str(command_obj, &["visitedAt"])
                .map(ensure_iso_utc)
                .unwrap_or_else(|| iso8601(Utc::now()));
            let seq = persist_thread_patch(services, thread_id, |_, extra| {
                extra.insert("lastVisitedAt".to_owned(), Value::String(visited_at));
            })?;
            Ok(Some(json!({ "sequence": seq })))
        }
        "thread.mark-unread" => {
            let thread_id = req_str(command_obj, &["threadId"], "threadId")?;
            let seq = persist_thread_patch(services, thread_id, |_, extra| {
                extra.remove("lastVisitedAt");
            })?;
            Ok(Some(json!({ "sequence": seq })))
        }
        "thread.metadata.update" => {
            let thread_id = req_str(command_obj, &["threadId"], "threadId")?;
            let title = opt_str(command_obj, &["title"]).map(str::to_owned);
            let branch = command_obj.get("branch").cloned();
            let worktree_path = command_obj.get("worktreePath").cloned();
            let seq = persist_thread_patch(services, thread_id, |thread, extra| {
                if let Some(t) = title {
                    thread.title = t;
                }
                if let Some(b) = branch {
                    if b.is_null() {
                        extra.remove("branch");
                    } else {
                        extra.insert("branch".to_owned(), b);
                    }
                }
                if let Some(w) = worktree_path {
                    if w.is_null() {
                        extra.remove("worktreePath");
                    } else {
                        extra.insert("worktreePath".to_owned(), w);
                    }
                }
            })?;
            Ok(Some(json!({ "sequence": seq })))
        }
        "thread.tag.set" => {
            let thread_id = req_str(command_obj, &["threadId"], "threadId")?;
            let tag = req_str(command_obj, &["tag"], "tag")?.to_owned();
            let tagged = opt_bool(command_obj, &["tagged"]).unwrap_or(true);
            let seq = persist_thread_patch(services, thread_id, |_, extra| {
                let mut tags: Vec<String> = extra
                    .get("tags")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                if tagged {
                    if !tags.iter().any(|existing| existing == &tag) {
                        tags.push(tag);
                    }
                } else {
                    tags.retain(|existing| existing != &tag);
                }
                extra.insert("tags".to_owned(), json!(tags));
            })?;
            Ok(Some(json!({ "sequence": seq })))
        }
        "thread.auto-settle" | "thread.auto-settle.set" => {
            let thread_id = req_str(command_obj, &["threadId"], "threadId")?;
            let seq = services.storage.read(|conn| {
                let _ = projections::get_v2_thread(conn, thread_id)?;
                events::latest_sequence(conn)
            })?;
            Ok(Some(json!({ "sequence": seq.max(0) })))
        }
        "thread.stop" if opt_str(command_obj, &["runId", "turnId"]).is_none() => {
            let thread_id = req_str(command_obj, &["threadId"], "threadId")?;
            let turns = services
                .storage
                .read(|conn| projections::list_turns(conn, thread_id))?;
            let active_run = turns
                .iter()
                .rev()
                .find(|t| {
                    matches!(
                        t.status.as_str(),
                        "preparing" | "queued" | "starting" | "running" | "waiting"
                    )
                })
                .map(|t| t.run_id.clone());
            if let Some(run_id) = active_run {
                let envelope = CommandEnvelope::from_client(
                    opt_str(command_obj, &["commandId"])
                        .map_or_else(|| format!("cmd-{}", Uuid::new_v4()), str::to_owned),
                    OrchestrationActor::User,
                    Utc::now(),
                    OrchestrationCommand::TurnInterrupt {
                        thread_id: thread_id.to_owned(),
                        run_id,
                        reason: opt_str(command_obj, &["reason"]).map(str::to_owned),
                    },
                );
                let outcome = services.orchestrator.dispatch(&envelope)?;
                Ok(Some(commit_outcome_to_json(&outcome)))
            } else {
                let seq = services.storage.read(events::latest_sequence)?.max(0);
                Ok(Some(json!({ "sequence": seq })))
            }
        }
        _ => Ok(None),
    }
}

pub(crate) async fn dispatch_command(
    services: &Arc<ServerServices>,
    payload: &Value,
) -> ServerResult<Value> {
    if let Some(handled) = try_handle_v2_thread_command(services, payload)? {
        return Ok(handled);
    }

    let command_obj = payload.get("command").unwrap_or(payload);
    let model_selection = command_obj.get("modelSelection").cloned();
    let branch_opt = command_obj
        .get("branch")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let worktree_opt = command_obj
        .get("worktreePath")
        .and_then(Value::as_str)
        .map(str::to_owned);

    let (command_id, actor, command) = parse_orchestration_command(payload)?;
    let envelope = CommandEnvelope::from_client(command_id, actor, Utc::now(), command.clone());
    let outcome = services.orchestrator.dispatch(&envelope)?;

    if !outcome.is_replay() {
        match command {
            OrchestrationCommand::ThreadCreate { thread_id, .. } => {
                if model_selection.is_some() || branch_opt.is_some() || worktree_opt.is_some() {
                    let _ = persist_thread_patch(services, &thread_id, |_, extra| {
                        if let Some(sel) = model_selection {
                            extra.insert("modelSelection".to_owned(), sel);
                        }
                        if let Some(branch) = branch_opt {
                            extra.insert("branch".to_owned(), Value::String(branch));
                        }
                        if let Some(wt) = worktree_opt {
                            extra.insert("worktreePath".to_owned(), Value::String(wt));
                        }
                    });
                }
            }
            OrchestrationCommand::TurnDispatch {
                thread_id,
                run_id,
                prompt,
                provider,
            } => {
                let model_override = model_selection
                    .as_ref()
                    .and_then(|sel| sel.get("model"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if let Some(sel) = model_selection {
                    let _ = persist_thread_patch(services, &thread_id, |thread, extra| {
                        if let Some(inst) = sel
                            .get("instanceId")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|v| !v.is_empty())
                        {
                            thread.provider_instance_id = Some(inst.to_owned());
                            thread.default_provider = inst.to_owned();
                        }
                        extra.insert("modelSelection".to_owned(), sel);
                    });
                }
                spawn_provider_turn(
                    Arc::clone(services),
                    thread_id,
                    run_id,
                    prompt,
                    provider,
                    model_override,
                );
            }
            _ => {}
        }
    }

    Ok(commit_outcome_to_json(&outcome))
}

fn parse_runtime_mode(raw: &str) -> RuntimeMode {
    match raw.trim() {
        "approval-required" => RuntimeMode::ApprovalRequired,
        "auto" => RuntimeMode::Auto,
        "full-access" => RuntimeMode::FullAccess,
        _ => RuntimeMode::AutoAcceptEdits,
    }
}

fn resolve_dynamic_acp_adapter(
    services: &ServerServices,
    instance_id: &str,
) -> Option<Arc<dyn ProviderAdapter>> {
    let settings = crate::ws::providers_runtime::read_settings(services).ok()?;
    let cfg = settings.get("providerInstances")?.get(instance_id)?;
    let driver = cfg.get("driver").and_then(Value::as_str)?;
    if !matches!(driver, "acpRegistry" | "acpLocal") {
        return None;
    }
    let inner = cfg.get("config");
    let explicit = inner
        .and_then(|c| c.get("binaryPath").or_else(|| c.get("command")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let program = explicit.or_else(|| {
        let agent_id = inner.and_then(|c| c.get("agentId")).and_then(Value::as_str);
        if agent_id.is_some_and(|id| id.contains("vibe")) {
            which::which("vibe-acp")
                .or_else(|_| which::which("vibe"))
                .ok()
        } else {
            agent_id.and_then(|id| which::which(id).ok())
        }
    })?;
    let display_name = cfg
        .get("displayName")
        .and_then(Value::as_str)
        .unwrap_or(instance_id);
    let kind = if driver == "acpLocal" {
        ProviderDriverKind::AcpLocal
    } else {
        ProviderDriverKind::AcpRegistry
    };
    let adapter_cfg =
        AcpAdapterConfig::new(instance_id, kind, program).with_display_name(display_name);
    Some(Arc::new(AcpProviderAdapter::new(adapter_cfg)))
}

fn antigravity_profile_dir(services: &ServerServices, instance_id: &str) -> PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(instance_id.as_bytes());
    let digest = hex::encode(hasher.finalize());
    services
        .config
        .state_dir
        .join("providers")
        .join("antigravity")
        .join(digest)
}

fn spawn_provider_turn(
    services: Arc<ServerServices>,
    thread_id: String,
    run_id: String,
    prompt: String,
    provider_override: Option<String>,
    model_override: Option<String>,
) {
    let thread_row = services
        .storage
        .read(|conn| projections::get_v2_thread(conn, &thread_id))
        .ok()
        .flatten();
    let provider_id = provider_override
        .or_else(|| {
            thread_row
                .as_ref()
                .and_then(|t| t.provider_instance_id.clone())
        })
        .or_else(|| thread_row.as_ref().map(|t| t.default_provider.clone()))
        .unwrap_or_else(|| "replay:default".to_owned());

    let adapter = resolve_provider_adapter(&services.providers, &provider_id)
        .or_else(|| resolve_dynamic_acp_adapter(&services, &provider_id));
    let Some(adapter) = adapter else {
        if !services.config.in_memory {
            let mut recorder = TurnRecorder::new(
                services,
                thread_id,
                run_id,
                ProviderDriverKind::Replay,
                model_override,
            );
            recorder.fail_with(format!(
                "provider `{provider_id}` is not registered or installed on this environment"
            ));
        }
        return;
    };
    // Keep in-memory unit tests deterministic without spawning real external CLIs.
    if services.config.in_memory && adapter.driver_kind() != ProviderDriverKind::Replay {
        return;
    }

    let thread_extra = thread_row
        .as_ref()
        .map(|row| parse_json_str(&row.payload_json, json!({})))
        .unwrap_or_else(|| json!({}));
    let selected_model = model_override.or_else(|| {
        thread_extra
            .get("modelSelection")
            .and_then(|sel| sel.get("model"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|m| !m.is_empty() && *m != "default")
            .map(str::to_owned)
    });
    let runtime_mode = thread_row
        .as_ref()
        .map(|row| parse_runtime_mode(&row.runtime_mode))
        .unwrap_or(RuntimeMode::AutoAcceptEdits);
    let cwd = resolve_thread_cwd(&services, &thread_id)
        .unwrap_or_else(|_| services.config.state_dir.clone());
    let driver_kind = adapter.driver_kind();
    let canonical_instance_id = sanitize_provider_slug(&provider_id, driver_kind.as_str());

    let mut session_options = BTreeMap::new();
    let mut session_env = BTreeMap::new();
    if driver_kind == ProviderDriverKind::Antigravity {
        let profile_dir = antigravity_profile_dir(&services, &canonical_instance_id);
        if profile_dir.exists() {
            session_options.insert(
                OPTION_LAUNCH_ARGS.to_owned(),
                format!("--app-data-dir \"{}\"", profile_dir.display()),
            );
        }
        session_env.insert("AGY_ACP_FORCE_FILE_STORAGE".to_owned(), "1".to_owned());
        session_env.insert("AGY_CLI_DISABLE_AUTO_UPDATE".to_owned(), "true".to_owned());
    }

    tokio::spawn(async move {
        let (tx, mut rx) = mpsc::channel::<ProviderEvent>(64);
        let session_id = format!("sess-{}", Uuid::new_v4());
        let start_req = SessionStartRequest {
            session_id: session_id.clone(),
            thread_id: thread_id.clone(),
            cwd,
            model: selected_model.clone(),
            runtime_mode,
            options: session_options,
            env: session_env,
            mcp_servers: Vec::new(),
            resume_provider_session_id: None,
        };
        let handle = match adapter.start_session(start_req, tx.clone()).await {
            Ok(handle) => handle,
            Err(error) => {
                let mut recorder =
                    TurnRecorder::new(services, thread_id, run_id, driver_kind, selected_model);
                recorder.fail_with(format!("failed to start provider session: {error}"));
                return;
            }
        };
        let turn_req = TurnRequest {
            session_id: session_id.clone(),
            turn_id: run_id.clone(),
            prompt,
            model: selected_model,
            options: BTreeMap::new(),
            attachments: Vec::new(),
        };
        // The clock starts as the prompt leaves for the provider.
        let mut recorder = TurnRecorder::new(
            services,
            thread_id,
            run_id,
            driver_kind,
            handle.active_model,
        );
        let adapter_for_run = Arc::clone(&adapter);
        let run_handle = tokio::spawn(async move { adapter_for_run.run_turn(turn_req, tx).await });

        let mut finished = false;
        while let Some(event) = rx.recv().await {
            if recorder.handle(event) {
                finished = true;
                break;
            }
        }
        let run_outcome = run_handle.await;
        if !finished {
            match run_outcome {
                Ok(Err(error)) => recorder.fail_with(error.to_string()),
                _ => recorder.abandon(),
            }
        }
        let _ = adapter.close_session(&session_id).await;
    });
}

pub(crate) async fn launch_thread(
    services: &Arc<ServerServices>,
    payload: &Value,
) -> ServerResult<Value> {
    let project_id = req_str(payload, &["projectId"], "projectId")?.to_owned();
    let thread_id = opt_str(payload, &["threadId"])
        .map_or_else(|| format!("thr-{}", Uuid::new_v4()), str::to_owned);
    let title = opt_str(payload, &["title"])
        .unwrap_or("New thread")
        .to_owned();
    let model_selection = payload.get("modelSelection").cloned();
    let selected_instance = model_selection
        .as_ref()
        .and_then(|sel| sel.get("instanceId").or_else(|| sel.get("provider")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let selected_model = model_selection
        .as_ref()
        .and_then(|sel| sel.get("model"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let provider = opt_str(payload, &["provider", "defaultProvider"])
        .map(str::to_owned)
        .or_else(|| selected_instance.clone())
        .unwrap_or_else(|| "replay".to_owned());
    let provider_instance_id = opt_str(payload, &["providerInstanceId", "provider_instance_id"])
        .map(str::to_owned)
        .or(selected_instance);
    let runtime_mode = opt_str(payload, &["runtimeMode", "runtime_mode"])
        .unwrap_or("auto-accept-edits")
        .to_owned();
    let interaction_mode = opt_str(payload, &["interactionMode", "interaction_mode"])
        .unwrap_or("default")
        .to_owned();

    // Resolve optional workspaceStrategy (root / existing_worktree / worktree)
    let mut branch_name: Option<String> = None;
    let mut worktree_path: Option<String> = None;
    if let Some(strategy) = payload.get("workspaceStrategy").and_then(Value::as_object) {
        match strategy.get("type").and_then(Value::as_str) {
            Some("root") => {
                branch_name = strategy
                    .get("branch")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
            Some("existing_worktree") => {
                worktree_path = strategy
                    .get("worktreePath")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                branch_name = strategy
                    .get("branch")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
            Some("worktree") => {
                if let Ok(Some(project)) = services
                    .storage
                    .read(|conn| projections::get_project(conn, &project_id))
                {
                    let repo_root = PathBuf::from(&project.workspace_root);
                    let managed_dir = services.config.state_dir.join("worktrees");
                    let _ = std::fs::create_dir_all(&managed_dir);
                    let req = CreateWorktreeRequest {
                        repository: repo_root.clone(),
                        path: None,
                        worktrees_directory: Some(managed_dir),
                        anchor: Some(repo_root),
                        project_id: Some(project_id.clone()),
                        ref_name: strategy
                            .get("baseRef")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        new_branch: strategy
                            .get("branch")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        detach: false,
                        force: false,
                        submodules: WorktreeSubmodules::None,
                    };
                    let git = GitClient::new();
                    if let Ok(created) = create_worktree(&git, &req).await {
                        worktree_path = Some(created.worktree.path.to_string_lossy().into_owned());
                        branch_name = created.worktree.branch_name().map(str::to_owned);
                    }
                }
            }
            _ => {}
        }
    }

    let create_cmd = OrchestrationCommand::ThreadCreate {
        thread_id: thread_id.clone(),
        project_id,
        title,
        provider: provider.clone(),
        provider_instance_id,
        runtime_mode,
        interaction_mode,
    };
    let create_envelope = CommandEnvelope::from_client(
        format!("cmd-{}", Uuid::new_v4()),
        OrchestrationActor::User,
        Utc::now(),
        create_cmd,
    );
    let outcome = services.orchestrator.dispatch(&create_envelope)?;

    if model_selection.is_some() || branch_name.is_some() || worktree_path.is_some() {
        let _ = persist_thread_patch(services, &thread_id, |_, extra| {
            if let Some(sel) = model_selection {
                extra.insert("modelSelection".to_owned(), sel);
            }
            if let Some(branch) = branch_name {
                extra.insert("branch".to_owned(), Value::String(branch));
            }
            if let Some(wt) = worktree_path {
                extra.insert("worktreePath".to_owned(), Value::String(wt));
            }
        });
    }

    let initial_prompt = payload
        .get("initialMessage")
        .and_then(|msg| msg.get("text"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .or_else(|| opt_str(payload, &["prompt", "text", "initialPrompt"]));

    let mut run_id_out: Option<String> = None;
    let mut final_sequence = outcome.result_sequence();
    if let Some(prompt) = initial_prompt {
        let run_id = format!("run-{}", Uuid::new_v4());
        let turn_envelope = CommandEnvelope::from_client(
            format!("cmd-{}", Uuid::new_v4()),
            OrchestrationActor::User,
            Utc::now(),
            OrchestrationCommand::TurnDispatch {
                thread_id: thread_id.clone(),
                run_id: run_id.clone(),
                prompt: prompt.to_owned(),
                provider: Some(provider.clone()),
            },
        );
        let turn_outcome = services.orchestrator.dispatch(&turn_envelope)?;
        final_sequence = turn_outcome.result_sequence();
        spawn_provider_turn(
            Arc::clone(services),
            thread_id.clone(),
            run_id.clone(),
            prompt.to_owned(),
            Some(provider),
            selected_model,
        );
        run_id_out = Some(run_id);
    }

    let (proj_seq, projection) = build_thread_projection_with_sequence(services, &thread_id)?;
    Ok(json!({
        "threadId": thread_id,
        "projection": projection,
        "resumed": false,
        "runId": run_id_out,
        "sequence": final_sequence.max(proj_seq),
    }))
}

pub(crate) fn force_stop_thread(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let thread_id = req_str(payload, &["threadId"], "threadId")?;
    let reason = opt_str(payload, &["reason"]).map(str::to_owned);
    let turns = services
        .storage
        .read(|conn| projections::list_turns(conn, thread_id))?;
    let active_run = opt_str(payload, &["runId", "turnId"])
        .map(str::to_owned)
        .or_else(|| {
            turns
                .iter()
                .rev()
                .find(|turn| matches!(turn.status.as_str(), "queued" | "running"))
                .map(|turn| turn.run_id.clone())
        });

    let Some(run_id) = active_run else {
        return Ok(json!({
            "threadId": thread_id,
            "stopped": false,
            "reason": "no active turn running",
        }));
    };

    let envelope = CommandEnvelope::from_client(
        format!("cmd-{}", Uuid::new_v4()),
        OrchestrationActor::User,
        Utc::now(),
        OrchestrationCommand::TurnForceStop {
            thread_id: thread_id.to_owned(),
            run_id: run_id.clone(),
            reason,
        },
    );
    let outcome = services.orchestrator.dispatch(&envelope)?;
    Ok(json!({
        "threadId": thread_id,
        "runId": run_id,
        "stopped": true,
        "sequence": outcome.result_sequence(),
    }))
}

pub(crate) fn stop_workflow(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let thread_id = req_str(payload, &["threadId"], "threadId")?;
    let workflow_run_id = opt_str(payload, &["workflowRunId", "runId"])
        .unwrap_or("active-workflow")
        .to_owned();
    let reason = opt_str(payload, &["reason"]).map(str::to_owned);

    if let Some(run) = services.workflows.get_run(&workflow_run_id)
        && !run.status.is_terminal()
    {
        let _ = services.workflows.transition_run_status(
            &workflow_run_id,
            rom_runtime::workflows::WorkflowRunStatus::Cancelled,
            reason.clone(),
            true,
        );
    }

    let envelope = CommandEnvelope::from_client(
        format!("cmd-{}", Uuid::new_v4()),
        OrchestrationActor::User,
        Utc::now(),
        OrchestrationCommand::WorkflowRunStop {
            thread_id: thread_id.to_owned(),
            workflow_run_id: workflow_run_id.clone(),
            reason,
        },
    );
    let sequence = services
        .orchestrator
        .dispatch(&envelope)
        .map_or(0, |outcome| outcome.result_sequence());

    Ok(json!({
        "threadId": thread_id,
        "workflowRunId": workflow_run_id,
        "stopped": true,
        "sequence": sequence,
    }))
}

pub(crate) fn get_older_settled_threads(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let limit = opt_u64(payload, &["limit"]).unwrap_or(50).min(500) as usize;
    let project_filter = opt_str(payload, &["projectId"]);
    let threads = list_all_v2_threads(services)?;
    let settled: Vec<Value> = threads
        .into_iter()
        .filter(|thread| {
            project_filter.is_none_or(|pid| thread.project_id == pid)
                && thread.deleted_at.is_none()
                && parse_json_str(&thread.payload_json, json!({}))
                    .get("settledAt")
                    .and_then(Value::as_str)
                    .is_some()
        })
        .take(limit)
        .map(|thread| v2_thread_to_json(&thread))
        .collect();
    Ok(json!({
        "threads": settled,
        "hasMore": false,
        "nextCursor": Value::Null,
    }))
}

pub(crate) fn get_thread_family(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let thread_id = req_str(payload, &["threadId"], "threadId")?;
    let root = services
        .storage
        .read(|conn| projections::get_v2_thread(conn, thread_id))?
        .ok_or_else(|| ServerError::NotFound(format!("thread `{thread_id}` not found")))?;
    let siblings = services
        .storage
        .read(|conn| projections::list_v2_threads(conn, &root.project_id))?;
    let children: Vec<Value> = siblings
        .iter()
        .filter(|candidate| {
            parse_json_str(&candidate.payload_json, json!({}))
                .get("parentThreadId")
                .and_then(Value::as_str)
                == Some(thread_id)
        })
        .map(v2_thread_to_json)
        .collect();
    Ok(json!({
        "root": v2_thread_to_json(&root),
        "children": children,
    }))
}

pub(crate) fn get_thread_titles(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let requested: Vec<String> = payload
        .get("threadIds")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let mut titles = Map::new();
    if requested.is_empty() {
        for thread in list_all_v2_threads(services)? {
            titles.insert(thread.thread_id, Value::String(thread.title));
        }
    } else {
        for thread_id in requested {
            if let Some(thread) = services
                .storage
                .read(|conn| projections::get_v2_thread(conn, &thread_id))?
            {
                titles.insert(thread.thread_id, Value::String(thread.title));
            }
        }
    }
    Ok(json!({ "titles": titles }))
}

pub(crate) fn get_thread_link_metadata(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let thread_id = req_str(payload, &["threadId"], "threadId")?;
    let thread = services
        .storage
        .read(|conn| projections::get_v2_thread(conn, thread_id))?
        .ok_or_else(|| ServerError::NotFound(format!("thread `{thread_id}` not found")))?;
    let project = services
        .storage
        .read(|conn| projections::get_project(conn, &thread.project_id))?;
    let extra = parse_json_str(&thread.payload_json, json!({}));
    Ok(json!({
        "threadId": thread.thread_id,
        "projectId": thread.project_id,
        "title": thread.title,
        "workspaceRoot": project.as_ref().map(|p| p.workspace_root.as_str()),
        "branch": extra.get("branch").cloned().unwrap_or(Value::Null),
        "worktreePath": extra.get("worktreePath").cloned().unwrap_or(Value::Null),
        "linkOrigin": extra.get("linkOrigin").cloned().unwrap_or(Value::Null),
    }))
}

pub(crate) fn get_turn_item(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let turn_item_id = req_str(payload, &["turnItemId", "itemId"], "turnItemId")?;
    let item = services
        .storage
        .read(|conn| projections::get_turn_item(conn, turn_item_id))?
        .ok_or_else(|| ServerError::NotFound(format!("turn item `{turn_item_id}` not found")))?;
    Ok(turn_item_to_json(&item))
}

pub(crate) fn get_native_child_work(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let thread_id = req_str(payload, &["threadId"], "threadId")?;
    let items = services
        .storage
        .read(|conn| projections::list_turn_items(conn, thread_id))?;
    let children: Vec<Value> = items
        .iter()
        .filter(|item| item.parent_item_id.is_some() || item.item_type.contains("subagent"))
        .map(turn_item_to_json)
        .collect();
    let delegated: Vec<Value> = services
        .delegated_tasks
        .iter()
        .filter(|entry| {
            entry.value().get("parentThreadId").and_then(Value::as_str) == Some(thread_id)
        })
        .map(|entry| entry.value().clone())
        .collect();
    Ok(json!({
        "threadId": thread_id,
        "items": children,
        "tasks": delegated,
    }))
}

pub(crate) fn get_workflow_script(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let thread_id = req_str(payload, &["threadId"], "threadId")?;
    let workflow_run_id = opt_str(payload, &["workflowRunId", "runId"]);
    let events = services.storage.read(|conn| {
        events::replay(
            conn,
            &EventQuery::after(0).thread(thread_id).with_limit(200),
        )
    })?;
    for event in events.into_iter().rev() {
        if event.event_type == "workflow.run.started" {
            let parsed = parse_json_str(&event.payload_json, json!({}));
            let matches_run = workflow_run_id.is_none_or(|wanted| {
                parsed.get("workflowRunId").and_then(Value::as_str) == Some(wanted)
            });
            if matches_run {
                return Ok(json!({
                    "threadId": thread_id,
                    "workflowRunId": parsed.get("workflowRunId").cloned().unwrap_or(Value::Null),
                    "script": parsed.get("script").cloned().unwrap_or(Value::String(String::new())),
                }));
            }
        }
    }
    Ok(json!({
        "threadId": thread_id,
        "workflowRunId": workflow_run_id,
        "script": Value::Null,
    }))
}

pub(crate) fn get_worktree_thread_ids(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let target_path = req_str(payload, &["worktreePath", "cwd", "path"], "worktreePath")?;
    let canonical_target = canonicalize(Path::new(target_path));
    let mut thread_ids = Vec::new();
    for thread in list_all_v2_threads(services)? {
        let extra = parse_json_str(&thread.payload_json, json!({}));
        if let Some(wt) = extra.get("worktreePath").and_then(Value::as_str)
            && canonicalize(Path::new(wt)) == canonical_target
        {
            thread_ids.push(thread.thread_id);
        }
    }
    Ok(json!({ "threadIds": thread_ids }))
}

pub(crate) fn search_thread(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let thread_id = req_str(payload, &["threadId"], "threadId")?;
    let query = opt_str(payload, &["query", "q"]).unwrap_or_default();
    let matches = search_single_thread_items(services, thread_id, query)?;
    Ok(json!({
        "threadId": thread_id,
        "query": query,
        "matches": matches,
    }))
}

pub(crate) fn search_single_thread_items(
    services: &ServerServices,
    thread_id: &str,
    query: &str,
) -> ServerResult<Vec<Value>> {
    let needle = query.trim().to_lowercase();
    let (items, messages) = services.storage.read(|conn| {
        let items = projections::list_turn_items(conn, thread_id)?;
        let messages = projections::list_messages(conn, thread_id)?;
        Ok((items, messages))
    })?;
    let mut matches = Vec::new();
    for item in items {
        let text = item.payload_json.to_lowercase();
        if needle.is_empty() || text.contains(&needle) {
            matches.push(json!({
                "threadId": thread_id,
                "turnItemId": item.turn_item_id,
                "runId": item.run_id,
                "type": item.item_type,
                "updatedAt": item.updated_at,
                "snippet": truncate_snippet(&item.payload_json, 240),
            }));
        }
    }
    for message in messages {
        if needle.is_empty() || message.text.to_lowercase().contains(&needle) {
            matches.push(json!({
                "threadId": thread_id,
                "messageId": message.message_id,
                "turnId": message.turn_id,
                "role": message.role,
                "updatedAt": message.updated_at,
                "snippet": truncate_snippet(&message.text, 240),
            }));
        }
    }
    Ok(matches)
}

pub(crate) fn search_threads(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let query = opt_str(payload, &["query", "q"]).unwrap_or_default();
    let needle = query.trim().to_lowercase();
    let project_filter = opt_str(payload, &["projectId"]);
    let limit = opt_u64(payload, &["limit"]).unwrap_or(50).min(200) as usize;
    let threads = list_all_v2_threads(services)?;

    let mut results = Vec::new();
    for thread in threads {
        if project_filter.is_some_and(|pid| thread.project_id != pid) {
            continue;
        }
        let title_match = needle.is_empty() || thread.title.to_lowercase().contains(&needle);
        let item_matches = if title_match {
            Vec::new()
        } else {
            search_single_thread_items(services, &thread.thread_id, query)?
        };
        if title_match || !item_matches.is_empty() {
            results.push(json!({
                "thread": v2_thread_to_json(&thread),
                "matchCount": if title_match { item_matches.len().max(1) } else { item_matches.len() },
                "matches": item_matches,
            }));
            if results.len() >= limit {
                break;
            }
        }
    }
    Ok(json!({
        "query": query,
        "results": results,
    }))
}

pub(crate) async fn get_turn_diff(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    compute_thread_diff(services, payload, false).await
}

pub(crate) async fn get_full_thread_diff(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    compute_thread_diff(services, payload, true).await
}

async fn compute_thread_diff(
    services: &ServerServices,
    payload: &Value,
    full_thread: bool,
) -> ServerResult<Value> {
    let thread_id = req_str(payload, &["threadId"], "threadId")?;
    let cwd = match opt_str(payload, &["cwd", "workspaceRoot"]) {
        Some(explicit) => PathBuf::from(explicit),
        None => resolve_thread_cwd(services, thread_id)?,
    };

    let options = DiffOptions {
        ignore_whitespace: opt_bool(payload, &["ignoreWhitespace"]).unwrap_or(false),
        context_lines: opt_u64(payload, &["contextLines"]).unwrap_or(3) as u32,
        paths: payload
            .get("paths")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
    };

    let git = GitClient::new();
    let is_repo = git.is_repository(&cwd).await;
    if !is_repo {
        return Ok(json!({
            "threadId": thread_id,
            "isGitRepository": false,
            "diff": "",
            "files": [],
            "additions": 0,
            "deletions": 0,
            "truncated": false,
        }));
    }

    let checkpoint_store = CheckpointStore::new(git.clone());
    let diff_engine = DiffEngine::new(git.clone());

    let from_ref = opt_str(payload, &["fromCheckpointId", "fromRef", "baseRef"]);
    let to_ref = opt_str(payload, &["toCheckpointId", "toRef", "headRef"]);

    let summary = if let (Some(from), Some(to)) = (from_ref, to_ref) {
        match checkpoint_store
            .diff_between_checkpoints(&cwd, thread_id, from, to, &options)
            .await
        {
            Ok(diff) => diff,
            Err(_) => diff_engine
                .diff_refs(&cwd, from, to, &options)
                .await
                .map_err(VcsError::from)?,
        }
    } else if full_thread {
        let checkpoints = checkpoint_store
            .list_checkpoints(&cwd, thread_id)
            .await
            .unwrap_or_default();
        if let Some(oldest) = checkpoints.last() {
            diff_engine
                .diff_against_commit(&cwd, &oldest.commit, &options)
                .await
                .map_err(VcsError::from)?
        } else {
            diff_against_head_or_empty(&git, &diff_engine, &cwd, &options).await?
        }
    } else {
        let checkpoints = checkpoint_store
            .list_checkpoints(&cwd, thread_id)
            .await
            .unwrap_or_default();
        if checkpoints.len() >= 2 {
            diff_engine
                .diff_refs(
                    &cwd,
                    &checkpoints[1].commit,
                    &checkpoints[0].commit,
                    &options,
                )
                .await
                .map_err(VcsError::from)?
        } else if let Some(latest) = checkpoints.first() {
            diff_engine
                .diff_against_commit(&cwd, &latest.commit, &options)
                .await
                .map_err(VcsError::from)?
        } else {
            diff_against_head_or_empty(&git, &diff_engine, &cwd, &options).await?
        }
    };

    Ok(diff_summary_to_json(thread_id, &summary))
}

async fn diff_against_head_or_empty(
    git: &GitClient,
    diff_engine: &DiffEngine,
    cwd: &Path,
    options: &DiffOptions,
) -> ServerResult<DiffSummary> {
    if git
        .try_rev_parse(cwd, "HEAD")
        .await
        .map_err(VcsError::from)?
        .is_none()
    {
        return Ok(DiffSummary::default());
    }
    diff_engine
        .diff_against_head(cwd, options)
        .await
        .map_err(|err| ServerError::Vcs(VcsError::from(err)))
}

pub(crate) fn diff_summary_to_json(thread_id: &str, summary: &DiffSummary) -> Value {
    json!({
        "threadId": thread_id,
        "isGitRepository": true,
        "diff": summary.unified,
        "unified": summary.unified,
        "files": summary.files.iter().map(file_diff_to_json).collect::<Vec<_>>(),
        "additions": summary.additions,
        "deletions": summary.deletions,
        "truncated": summary.truncated,
    })
}

pub(crate) fn file_diff_to_json(file: &FileDiff) -> Value {
    let status = match file.status {
        FileStatus::Added => "added",
        FileStatus::Modified => "modified",
        FileStatus::Deleted => "deleted",
        FileStatus::Renamed => "renamed",
        FileStatus::Copied => "copied",
        FileStatus::TypeChanged => "type_changed",
        FileStatus::Unmerged => "unmerged",
        FileStatus::Unknown => "unknown",
    };
    let hunks = file
        .patch
        .as_deref()
        .map(parse_unified_diff_hunks)
        .unwrap_or_default();
    json!({
        "path": file.path,
        "oldPath": file.old_path,
        "status": status,
        "statusCode": file.status.letter().to_string(),
        "additions": file.additions,
        "deletions": file.deletions,
        "isBinary": file.is_binary,
        "patch": file.patch,
        "hunks": hunks,
    })
}

/// Parses standard unified diff hunks (`@@ -a,b +c,d @@`) from a per-file patch.
pub(crate) fn parse_unified_diff_hunks(patch: &str) -> Vec<Value> {
    let mut hunks = Vec::new();
    let mut current_header: Option<String> = None;
    let mut old_start: u32 = 0;
    let mut old_lines: u32 = 0;
    let mut new_start: u32 = 0;
    let mut new_lines: u32 = 0;
    let mut lines: Vec<Value> = Vec::new();

    let flush = |hunks: &mut Vec<Value>,
                 header: &mut Option<String>,
                 old_s: u32,
                 old_l: u32,
                 new_s: u32,
                 new_l: u32,
                 lines: &mut Vec<Value>| {
        if let Some(h) = header.take() {
            hunks.push(json!({
                "header": h,
                "oldStart": old_s,
                "oldLines": old_l,
                "newStart": new_s,
                "newLines": new_l,
                "lines": std::mem::take(lines),
            }));
        }
    };

    for raw_line in patch.lines() {
        if raw_line.starts_with("@@ ") {
            flush(
                &mut hunks,
                &mut current_header,
                old_start,
                old_lines,
                new_start,
                new_lines,
                &mut lines,
            );
            let (os, ol, ns, nl) = parse_hunk_header_coords(raw_line);
            old_start = os;
            old_lines = ol;
            new_start = ns;
            new_lines = nl;
            current_header = Some(raw_line.to_owned());
        } else if current_header.is_some() {
            let kind = match raw_line.as_bytes().first() {
                Some(b'+') => "add",
                Some(b'-') => "del",
                Some(b' ') => "context",
                _ => "meta",
            };
            let content = raw_line.get(1..).unwrap_or("");
            lines.push(json!({
                "kind": kind,
                "content": content,
                "raw": raw_line,
            }));
        }
    }
    flush(
        &mut hunks,
        &mut current_header,
        old_start,
        old_lines,
        new_start,
        new_lines,
        &mut lines,
    );
    hunks
}

fn parse_hunk_header_coords(header: &str) -> (u32, u32, u32, u32) {
    let trimmed = header.trim_start_matches("@@ ");
    let range_part = trimmed.split(" @@").next().unwrap_or("");
    let mut parts = range_part.split_whitespace();
    let old_part = parts.next().unwrap_or("").trim_start_matches('-');
    let new_part = parts.next().unwrap_or("").trim_start_matches('+');
    let (os, ol) = parse_range_pair(old_part);
    let (ns, nl) = parse_range_pair(new_part);
    (os, ol, ns, nl)
}

fn parse_range_pair(spec: &str) -> (u32, u32) {
    match spec.split_once(',') {
        Some((start, count)) => (
            start.parse::<u32>().unwrap_or(0),
            count.parse::<u32>().unwrap_or(1),
        ),
        None => (spec.parse::<u32>().unwrap_or(0), 1),
    }
}

pub(crate) fn resolve_thread_cwd(
    services: &ServerServices,
    thread_id: &str,
) -> ServerResult<PathBuf> {
    let thread = services
        .storage
        .read(|conn| projections::get_v2_thread(conn, thread_id))?
        .ok_or_else(|| ServerError::NotFound(format!("thread `{thread_id}` not found")))?;
    let extra = parse_json_str(&thread.payload_json, json!({}));
    if let Some(worktree_path) = extra
        .get("worktreePath")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|path| !path.is_empty())
    {
        return Ok(PathBuf::from(worktree_path));
    }
    let project = services
        .storage
        .read(|conn| projections::get_project(conn, &thread.project_id))?
        .ok_or_else(|| {
            ServerError::NotFound(format!("project `{}` not found", thread.project_id))
        })?;
    Ok(PathBuf::from(project.workspace_root))
}

pub(crate) fn resolve_workspace_root(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<PathBuf> {
    if let Some(cwd) = opt_str(payload, &["workspaceRoot", "workspace_root", "cwd"]) {
        if cwd.contains('\0') {
            return Err(ServerError::Forbidden(
                "workspace path must not contain NUL bytes".to_owned(),
            ));
        }
        let canonical_cwd = dunce::canonicalize(Path::new(cwd)).map_err(|_| {
            ServerError::Forbidden(format!(
                "workspace root `{cwd}` is not a registered project directory"
            ))
        })?;
        let projects = services.storage.read(projections::list_active_projects)?;
        let allowed = projects.iter().any(|project| {
            dunce::canonicalize(Path::new(&project.workspace_root))
                .is_ok_and(|root| canonical_cwd.starts_with(&root))
        });
        if !allowed {
            return Err(ServerError::Forbidden(format!(
                "workspace root `{cwd}` is not inside any registered project"
            )));
        }
        return Ok(canonical_cwd);
    }
    if let Some(project_id) = opt_str(payload, &["projectId"])
        && let Some(project) = services
            .storage
            .read(|conn| projections::get_project(conn, project_id))?
        && project.deleted_at.is_none()
    {
        return Ok(PathBuf::from(project.workspace_root));
    }
    if let Some(thread_id) = opt_str(payload, &["threadId"]) {
        return resolve_thread_cwd(services, thread_id);
    }
    Err(ServerError::InvalidRequest(
        "missing `workspaceRoot`, `cwd`, `projectId`, or `threadId`".to_owned(),
    ))
}

/// Resolves `relative_path` strictly inside `workspace_root`, rejecting absolute escapes, `..`
/// traversal, NUL bytes, dangling symlinks, and symlink escapes outside the workspace root.
pub(crate) fn resolve_contained_path(
    workspace_root: &Path,
    relative_path: &str,
    must_exist: bool,
) -> ServerResult<PathBuf> {
    if relative_path.contains('\0') {
        return Err(ServerError::Forbidden(
            "path must not contain NUL bytes".to_owned(),
        ));
    }
    let canonical_root = dunce::canonicalize(workspace_root).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ServerError::NotFound(format!(
                "workspace root `{}` not found",
                workspace_root.display()
            ))
        } else {
            ServerError::Io(err)
        }
    })?;

    let candidate_rel = Path::new(relative_path);
    let candidate = if candidate_rel.is_absolute() {
        if candidate_rel
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(ServerError::Forbidden(format!(
                "path `{relative_path}` escapes workspace root"
            )));
        }
        candidate_rel.to_path_buf()
    } else {
        let mut joined = canonical_root.clone();
        for component in candidate_rel.components() {
            match component {
                Component::CurDir => {}
                Component::Normal(segment) => joined.push(segment),
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(ServerError::Forbidden(format!(
                        "path `{relative_path}` escapes workspace root"
                    )));
                }
            }
        }
        joined
    };

    match dunce::canonicalize(&candidate) {
        Ok(canonical_target) => {
            if !canonical_target.starts_with(&canonical_root) {
                return Err(ServerError::Forbidden(format!(
                    "path `{relative_path}` escapes workspace root"
                )));
            }
            Ok(canonical_target)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if std::fs::symlink_metadata(&candidate).is_ok_and(|meta| meta.file_type().is_symlink())
            {
                return Err(ServerError::Forbidden(format!(
                    "dangling symlink `{relative_path}` cannot be accessed"
                )));
            }
            if must_exist {
                return Err(ServerError::NotFound(format!(
                    "file `{relative_path}` not found"
                )));
            }

            // Walk upward from `candidate` without lexical fallback, verifying every existing
            // ancestor (and any symlink component) resolves strictly inside `canonical_root`.
            let mut tail: Vec<std::ffi::OsString> = Vec::new();
            let mut cursor = candidate.as_path();
            let canonical_ancestor = loop {
                match std::fs::symlink_metadata(cursor) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            let resolved = dunce::canonicalize(cursor).map_err(|_| {
                                ServerError::Forbidden(format!(
                                    "symlink component in `{relative_path}` escapes workspace root"
                                ))
                            })?;
                            break resolved;
                        }
                        break dunce::canonicalize(cursor).map_err(|_| {
                            ServerError::Forbidden(format!(
                                "target parent for `{relative_path}` escapes workspace root"
                            ))
                        })?;
                    }
                    Err(meta_err) if meta_err.kind() == std::io::ErrorKind::NotFound => {
                        let Some(name) = cursor.file_name() else {
                            return Err(ServerError::Forbidden(format!(
                                "path `{relative_path}` escapes workspace root"
                            )));
                        };
                        tail.push(name.to_os_string());
                        let Some(parent) = cursor.parent() else {
                            return Err(ServerError::Forbidden(format!(
                                "path `{relative_path}` escapes workspace root"
                            )));
                        };
                        cursor = parent;
                    }
                    Err(_) => {
                        return Err(ServerError::Forbidden(format!(
                            "path `{relative_path}` cannot be verified inside workspace root"
                        )));
                    }
                }
            };

            if !canonical_ancestor.starts_with(&canonical_root) {
                return Err(ServerError::Forbidden(format!(
                    "target parent for `{relative_path}` escapes workspace root"
                )));
            }

            let mut safe_target = canonical_ancestor;
            for segment in tail.into_iter().rev() {
                safe_target.push(segment);
            }
            if !safe_target.starts_with(&canonical_root) {
                return Err(ServerError::Forbidden(format!(
                    "path `{relative_path}` escapes workspace root"
                )));
            }
            Ok(safe_target)
        }
        Err(err) => Err(ServerError::Io(err)),
    }
}

// ---------------------------------------------------------------- Projects & Filesystem

pub(crate) fn projects_mutate(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let action = opt_str(payload, &["type", "action", "op"]).unwrap_or("project.update");
    match action {
        "create" | "project.create" => {
            let project_id = opt_str(payload, &["projectId", "id"])
                .map_or_else(|| format!("proj-{}", Uuid::new_v4()), str::to_owned);
            let workspace_root = req_str(
                payload,
                &["workspaceRoot", "workspace_root", "cwd", "path"],
                "workspaceRoot",
            )?
            .to_owned();
            if opt_bool(payload, &["createWorkspaceRootIfMissing"]).unwrap_or(false) {
                std::fs::create_dir_all(&workspace_root)?;
            }
            let title = opt_str(payload, &["title", "name"])
                .map(str::to_owned)
                .unwrap_or_else(|| folder_display_name(Path::new(&workspace_root)));
            let envelope = CommandEnvelope::from_client(
                opt_str(payload, &["commandId"])
                    .map_or_else(|| format!("cmd-{}", Uuid::new_v4()), str::to_owned),
                OrchestrationActor::User,
                Utc::now(),
                OrchestrationCommand::ProjectCreate {
                    project_id: project_id.clone(),
                    title,
                    workspace_root,
                },
            );
            let _ = services.orchestrator.dispatch(&envelope)?;
            if let Some(mut project) = services
                .storage
                .read(|conn| projections::get_project(conn, &project_id))?
            {
                let mut changed = false;
                if let Some(sel) = payload.get("defaultModelSelection") {
                    project.default_model_selection_json = if sel.is_null() {
                        None
                    } else {
                        Some(serde_json::to_string(sel)?)
                    };
                    changed = true;
                }
                if let Some(scripts) = payload.get("scripts") {
                    project.scripts_json = serde_json::to_string(scripts)?;
                    changed = true;
                }
                if let Some(folders) = payload.get("trackedFolders") {
                    project.tracked_folders_json = serde_json::to_string(folders)?;
                    changed = true;
                }
                if changed {
                    project.updated_at = iso8601(Utc::now());
                    services
                        .storage
                        .with_write_tx(|conn| projections::upsert_project(conn, &project))?;
                }
                return Ok(project_to_json(&project));
            }
            Err(ServerError::NotFound(format!(
                "project `{project_id}` not found"
            )))
        }
        "delete" | "project.delete" => {
            let project_id = req_str(payload, &["projectId", "id"], "projectId")?;
            let now = iso8601(Utc::now());
            services
                .storage
                .with_write_tx(|conn| projections::soft_delete_project(conn, project_id, &now))?;
            let project = services
                .storage
                .read(|conn| projections::get_project(conn, project_id))?
                .ok_or_else(|| {
                    ServerError::NotFound(format!("project `{project_id}` not found"))
                })?;
            Ok(project_to_json(&project))
        }
        "archive" | "project.archive" => {
            let project_id = req_str(payload, &["projectId", "id"], "projectId")?.to_owned();
            let archived = opt_bool(payload, &["archived"]).unwrap_or(true);
            let envelope = CommandEnvelope::from_client(
                format!("cmd-{}", Uuid::new_v4()),
                OrchestrationActor::User,
                Utc::now(),
                OrchestrationCommand::ProjectArchive {
                    project_id: project_id.clone(),
                    archived,
                },
            );
            let _ = services.orchestrator.dispatch(&envelope)?;
            let project = services
                .storage
                .read(|conn| projections::get_project(conn, &project_id))?
                .ok_or_else(|| {
                    ServerError::NotFound(format!("project `{project_id}` not found"))
                })?;
            Ok(project_to_json(&project))
        }
        "pin" | "project.pin" => {
            let project_id = req_str(payload, &["projectId", "id"], "projectId")?.to_owned();
            let pinned = opt_bool(payload, &["pinned"]).unwrap_or(true);
            let envelope = CommandEnvelope::from_client(
                format!("cmd-{}", Uuid::new_v4()),
                OrchestrationActor::User,
                Utc::now(),
                OrchestrationCommand::ProjectPin {
                    project_id: project_id.clone(),
                    pinned,
                },
            );
            let _ = services.orchestrator.dispatch(&envelope)?;
            let project = services
                .storage
                .read(|conn| projections::get_project(conn, &project_id))?
                .ok_or_else(|| {
                    ServerError::NotFound(format!("project `{project_id}` not found"))
                })?;
            Ok(project_to_json(&project))
        }
        _ => {
            let project_id = req_str(payload, &["projectId", "id"], "projectId")?.to_owned();
            let title = opt_str(payload, &["title", "name"]).map(str::to_owned);
            let default_thread_env_mode = opt_str(
                payload,
                &["defaultThreadEnvMode", "default_thread_env_mode"],
            )
            .map(str::to_owned);
            if title.is_some() || default_thread_env_mode.is_some() {
                let envelope = CommandEnvelope::from_client(
                    format!("cmd-{}", Uuid::new_v4()),
                    OrchestrationActor::User,
                    Utc::now(),
                    OrchestrationCommand::ProjectUpdate {
                        project_id: project_id.clone(),
                        title,
                        default_thread_env_mode,
                    },
                );
                let _ = services.orchestrator.dispatch(&envelope)?;
            }
            if let Some(pinned) = opt_bool(payload, &["pinned"]) {
                let envelope = CommandEnvelope::from_client(
                    format!("cmd-{}", Uuid::new_v4()),
                    OrchestrationActor::User,
                    Utc::now(),
                    OrchestrationCommand::ProjectPin {
                        project_id: project_id.clone(),
                        pinned,
                    },
                );
                let _ = services.orchestrator.dispatch(&envelope)?;
            }
            if let Some(archived) = opt_bool(payload, &["archived"]) {
                let envelope = CommandEnvelope::from_client(
                    format!("cmd-{}", Uuid::new_v4()),
                    OrchestrationActor::User,
                    Utc::now(),
                    OrchestrationCommand::ProjectArchive {
                        project_id: project_id.clone(),
                        archived,
                    },
                );
                let _ = services.orchestrator.dispatch(&envelope)?;
            }
            if let Some(mut project) = services
                .storage
                .read(|conn| projections::get_project(conn, &project_id))?
            {
                let mut changed = false;
                if let Some(root) = opt_str(payload, &["workspaceRoot"]) {
                    project.workspace_root = root.to_owned();
                    changed = true;
                }
                if let Some(sel) = payload.get("defaultModelSelection") {
                    project.default_model_selection_json = if sel.is_null() {
                        None
                    } else {
                        Some(serde_json::to_string(sel)?)
                    };
                    changed = true;
                }
                if let Some(auto_pull) = opt_bool(payload, &["autoPull"]) {
                    project.auto_pull = auto_pull;
                    changed = true;
                }
                if let Some(icon) = payload.get("projectIcon") {
                    project.project_icon_json = if icon.is_null() {
                        None
                    } else {
                        Some(serde_json::to_string(icon)?)
                    };
                    changed = true;
                }
                if let Some(favicon) = payload.get("faviconPath") {
                    project.favicon_path = favicon.as_str().map(str::to_owned);
                    changed = true;
                }
                if let Some(scripts) = payload.get("scripts") {
                    project.scripts_json = serde_json::to_string(scripts)?;
                    changed = true;
                }
                if let Some(folders) = payload.get("trackedFolders") {
                    project.tracked_folders_json = serde_json::to_string(folders)?;
                    changed = true;
                }
                if changed {
                    project.updated_at = iso8601(Utc::now());
                    services
                        .storage
                        .with_write_tx(|conn| projections::upsert_project(conn, &project))?;
                }
                return Ok(project_to_json(&project));
            }
            Err(ServerError::NotFound(format!(
                "project `{project_id}` not found"
            )))
        }
    }
}

pub(crate) async fn projects_create_new(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let parent_dir = opt_str(payload, &["parentDir", "directory", "basePath"])
        .map(PathBuf::from)
        .unwrap_or_else(|| services.config.state_dir.join("projects"));
    let name = req_str(payload, &["name", "title"], "name")?;
    if name.contains(['/', '\\', '\0']) || name == "." || name == ".." {
        return Err(ServerError::InvalidRequest(
            "project name must be a single folder segment".to_owned(),
        ));
    }
    let workspace_path = opt_str(payload, &["workspaceRoot", "path"])
        .map(PathBuf::from)
        .unwrap_or_else(|| parent_dir.join(name));
    std::fs::create_dir_all(&workspace_path)?;
    if opt_bool(payload, &["initGit"]).unwrap_or(true) {
        let git = GitClient::new();
        if !git.is_repository(&workspace_path).await {
            let _ = git.init(&workspace_path, Some("main")).await;
        }
    }
    let canonical = canonicalize(&workspace_path);
    let project_id = format!("proj-{}", Uuid::new_v4());
    let envelope = CommandEnvelope::from_client(
        format!("cmd-{}", Uuid::new_v4()),
        OrchestrationActor::User,
        Utc::now(),
        OrchestrationCommand::ProjectCreate {
            project_id: project_id.clone(),
            title: name.to_owned(),
            workspace_root: canonical.to_string_lossy().into_owned(),
        },
    );
    let outcome = services.orchestrator.dispatch(&envelope)?;
    let project = services
        .storage
        .read(|conn| projections::get_project(conn, &project_id))?;
    Ok(json!({
        "projectId": project_id,
        "workspaceRoot": canonical.to_string_lossy(),
        "project": project.as_ref().map(project_to_json),
        "sequence": outcome.result_sequence(),
    }))
}

pub(crate) fn projects_create_from_thread(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let thread_id = req_str(payload, &["threadId"], "threadId")?;
    let cwd = resolve_thread_cwd(services, thread_id)?;
    let title = opt_str(payload, &["title", "name"])
        .map(str::to_owned)
        .unwrap_or_else(|| folder_display_name(&cwd));
    let project_id = format!("proj-{}", Uuid::new_v4());
    let envelope = CommandEnvelope::from_client(
        format!("cmd-{}", Uuid::new_v4()),
        OrchestrationActor::User,
        Utc::now(),
        OrchestrationCommand::ProjectCreate {
            project_id: project_id.clone(),
            title,
            workspace_root: cwd.to_string_lossy().into_owned(),
        },
    );
    let outcome = services.orchestrator.dispatch(&envelope)?;
    let project = services
        .storage
        .read(|conn| projections::get_project(conn, &project_id))?;
    Ok(json!({
        "projectId": project_id,
        "project": project.as_ref().map(project_to_json),
        "sequence": outcome.result_sequence(),
    }))
}

pub(crate) fn projects_ensure_scratch(services: &ServerServices) -> ServerResult<Value> {
    let scratch_dir = services.config.state_dir.join("scratch-project");
    std::fs::create_dir_all(&scratch_dir)?;
    let canonical = canonicalize(&scratch_dir);
    let canonical_str = canonical.to_string_lossy().into_owned();

    let projects = services.storage.read(projections::list_active_projects)?;
    if let Some(existing) = projects
        .iter()
        .find(|project| canonicalize(Path::new(&project.workspace_root)) == canonical)
    {
        return Ok(json!({
            "projectId": existing.project_id,
            "workspaceRoot": existing.workspace_root,
            "project": project_to_json(existing),
            "created": false,
        }));
    }

    let project_id = "proj-scratch".to_owned();
    let envelope = CommandEnvelope::from_client(
        format!("cmd-{}", Uuid::new_v4()),
        OrchestrationActor::System,
        Utc::now(),
        OrchestrationCommand::ProjectCreate {
            project_id: project_id.clone(),
            title: "Scratch".to_owned(),
            workspace_root: canonical_str.clone(),
        },
    );
    let _ = services.orchestrator.dispatch(&envelope);
    let project = services
        .storage
        .read(|conn| projections::get_project(conn, &project_id))?;
    Ok(json!({
        "projectId": project_id,
        "workspaceRoot": canonical_str,
        "project": project.as_ref().map(project_to_json),
        "created": true,
    }))
}

pub(crate) fn projects_list_entries(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let root = resolve_workspace_root(services, payload)?;
    let rel = opt_str(payload, &["directoryPath", "relativePath", "path"]).unwrap_or("");
    let dir = if rel.is_empty() {
        canonicalize(&root)
    } else {
        resolve_contained_path(&root, rel, true)?
    };
    let entries = read_directory_entries(&dir, &canonicalize(&root))?;
    Ok(json!({
        "cwd": root.to_string_lossy(),
        "entries": entries,
        "truncated": false,
    }))
}

pub(crate) async fn projects_list_ignored_files(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let root = resolve_workspace_root(services, payload)?;
    let git = GitClient::new();
    if !git.is_repository(&root).await {
        return Ok(json!({ "files": [], "truncated": false }));
    }
    let query = opt_str(payload, &["query"])
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let output = git
        .run(
            &root,
            "list_ignored_files",
            &[
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "-z",
            ],
        )
        .await
        .map_err(VcsError::from)?;
    let mut files = Vec::new();
    let mut truncated = false;
    for path in output.stdout.split('\0').filter(|path| !path.is_empty()) {
        if !query.is_empty() && !path.to_ascii_lowercase().contains(&query) {
            continue;
        }
        if files.len() >= MAX_SEARCH_RESULTS {
            truncated = true;
            break;
        }
        let byte_length = std::fs::metadata(root.join(path)).map_or(0, |meta| meta.len());
        files.push(json!({
            "path": path,
            "byteLength": byte_length,
        }));
    }
    Ok(json!({ "files": files, "truncated": truncated }))
}

pub(crate) fn projects_read_file(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let root = resolve_workspace_root(services, payload)?;
    let relative = req_str(
        payload,
        &["relativePath", "path", "filePath"],
        "relativePath",
    )?;
    let target = resolve_contained_path(&root, relative, true)?;
    let metadata = std::fs::metadata(&target)?;
    if !metadata.is_file() {
        return Err(ServerError::InvalidRequest(format!(
            "`{relative}` is not a regular file"
        )));
    }
    if metadata.len() > MAX_READ_FILE_BYTES {
        return Err(ServerError::InvalidRequest(format!(
            "`{relative}` exceeds maximum readable file size ({MAX_READ_FILE_BYTES} bytes)"
        )));
    }
    let bytes = std::fs::read(&target)?;
    let is_binary = bytes.iter().take(8000).any(|b| *b == 0);
    let contents = if is_binary {
        String::new()
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    Ok(json!({
        "relativePath": relative,
        "contents": contents,
        "byteLength": bytes.len(),
        "truncated": false,
        "exists": true,
        "readOnly": false,
        "sizeBytes": metadata.len(),
        "isBinary": is_binary,
    }))
}

pub(crate) fn projects_write_file(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let root = resolve_workspace_root(services, payload)?;
    let relative = req_str(
        payload,
        &["relativePath", "path", "filePath"],
        "relativePath",
    )?;
    let contents = payload
        .get("contents")
        .or_else(|| payload.get("content"))
        .and_then(Value::as_str)
        .ok_or_else(|| ServerError::InvalidRequest("missing `contents` string".to_owned()))?;
    if contents.len() > MAX_WRITE_FILE_BYTES {
        return Err(ServerError::InvalidRequest(format!(
            "file write exceeds maximum size ({MAX_WRITE_FILE_BYTES} bytes)"
        )));
    }
    let target = resolve_contained_path(&root, relative, false)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&target, contents.as_bytes())?;
    Ok(json!({
        "relativePath": relative,
        "bytesWritten": contents.len(),
    }))
}

pub(crate) fn projects_search_entries(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let root = resolve_workspace_root(services, payload)?;
    let canonical_root = canonicalize(&root);
    let query = opt_str(payload, &["query", "q"]).unwrap_or_default();
    let limit = opt_u64(payload, &["limit"])
        .unwrap_or(100)
        .min(MAX_SEARCH_RESULTS as u64) as usize;
    let (entries, truncated) = search_workspace_entries(&canonical_root, query, limit);

    Ok(json!({
        "entries": entries,
        "truncated": truncated,
    }))
}

const GLOB_BRACE_DEPTH_MAX: usize = 8;

#[derive(Debug, Clone)]
enum GlobToken {
    Char(char),
    Any,
    Star,
    Alternatives(Vec<Vec<GlobToken>>),
}

fn is_glob_word(word: &str) -> bool {
    if word.contains('*') || word.contains('?') {
        return true;
    }
    if let Some(open) = word.find('{')
        && let Some(close) = word[open + 1..].find('}')
    {
        return word[open + 1..open + 1 + close].contains(',');
    }
    false
}

fn extension_glob_suffix(word: &str) -> Option<String> {
    let ext = word.strip_prefix("*.")?;
    if ext.is_empty() || ext.contains(['*', '?', '{', '}', '/']) {
        return None;
    }
    Some(format!(".{}", ext.to_lowercase()))
}

fn closing_brace(chars: &[char], open: usize, end: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, &ch) in chars.iter().enumerate().take(end).skip(open + 1) {
        if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            if depth == 0 {
                return Some(idx);
            }
            depth -= 1;
        }
    }
    None
}

fn parse_glob_tokens(
    chars: &[char],
    start: usize,
    end: usize,
    brace_depth: usize,
) -> Vec<GlobToken> {
    let mut tokens = Vec::new();
    let mut index = start;
    while index < end {
        let ch = chars[index];
        if index + 2 < end
            && ch == '*'
            && chars[index + 1] == '*'
            && chars[index + 2] == '/'
            && (index == start || chars[index - 1] == '/')
        {
            tokens.push(GlobToken::Alternatives(vec![
                Vec::new(),
                vec![GlobToken::Star, GlobToken::Char('/')],
            ]));
            index += 3;
        } else if ch == '*' {
            tokens.push(GlobToken::Star);
            index += 1;
        } else if ch == '?' {
            tokens.push(GlobToken::Any);
            index += 1;
        } else if ch == '{' {
            let close = if brace_depth < GLOB_BRACE_DEPTH_MAX {
                closing_brace(chars, index, end)
            } else {
                None
            };
            let Some(close) = close else {
                tokens.push(GlobToken::Char(ch));
                index += 1;
                continue;
            };
            let mut options = Vec::new();
            let mut option_start = index + 1;
            let mut depth = 0usize;
            for (cursor, &inner) in chars.iter().enumerate().take(close).skip(index + 1) {
                if inner == '{' {
                    depth += 1;
                } else if inner == '}' {
                    depth = depth.saturating_sub(1);
                } else if inner == ',' && depth == 0 {
                    options.push(parse_glob_tokens(
                        chars,
                        option_start,
                        cursor,
                        brace_depth + 1,
                    ));
                    option_start = cursor + 1;
                }
            }
            options.push(parse_glob_tokens(
                chars,
                option_start,
                close,
                brace_depth + 1,
            ));
            tokens.push(GlobToken::Alternatives(options));
            index = close + 1;
        } else {
            tokens.push(GlobToken::Char(ch));
            index += 1;
        }
    }
    tokens
}

fn match_glob_tokens(tokens: &[GlobToken], path: &[char], start: &[bool]) -> Vec<bool> {
    let mut reach = start.to_vec();
    for token in tokens {
        let mut next = vec![false; path.len() + 1];
        let mut reachable = false;
        match token {
            GlobToken::Alternatives(options) => {
                for option in options {
                    let option_reach = match_glob_tokens(option, path, &reach);
                    for (slot, &hit) in next.iter_mut().zip(option_reach.iter()) {
                        if hit {
                            *slot = true;
                            reachable = true;
                        }
                    }
                }
            }
            GlobToken::Star => {
                for (slot, &was_reachable) in next.iter_mut().zip(reach.iter()) {
                    if was_reachable {
                        reachable = true;
                    }
                    if reachable {
                        *slot = true;
                    }
                }
            }
            GlobToken::Any | GlobToken::Char(_) => {
                for (offset, &path_ch) in path.iter().enumerate() {
                    if reach[offset]
                        && match token {
                            GlobToken::Any => true,
                            GlobToken::Char(expected) => *expected == path_ch,
                            _ => false,
                        }
                    {
                        next[offset + 1] = true;
                        reachable = true;
                    }
                }
            }
        }
        if !reachable {
            return next;
        }
        reach = next;
    }
    reach
}

fn glob_matches(pattern: &str, path: &str) -> bool {
    let pattern_chars: Vec<char> = pattern.chars().collect();
    let path_chars: Vec<char> = path.chars().collect();
    let tokens = parse_glob_tokens(&pattern_chars, 0, pattern_chars.len(), 0);
    let mut start = vec![false; path_chars.len() + 1];
    start[0] = true;
    match_glob_tokens(&tokens, &path_chars, &start)
        .last()
        .copied()
        .unwrap_or(false)
}

enum ExclusionFilter {
    Extension(String),
    Glob(String),
    Folder(String),
    Substring(String),
}

impl ExclusionFilter {
    fn from_word(word: &str) -> Self {
        if let Some(ext) = extension_glob_suffix(word) {
            return Self::Extension(ext);
        }
        if is_glob_word(word) {
            return Self::Glob(word.to_owned());
        }
        let lower = word.to_lowercase();
        if lower.starts_with('/') || lower.ends_with('/') {
            let trimmed = lower.trim_matches('/');
            return Self::Folder(format!("/{trimmed}/"));
        }
        Self::Substring(lower)
    }

    fn matches(&self, path: &str, path_lower: &str) -> bool {
        match self {
            Self::Extension(ext) => path_lower.ends_with(ext),
            Self::Glob(pattern) => glob_matches(pattern, path),
            Self::Folder(folder) => format!("/{path_lower}").contains(folder),
            Self::Substring(needle) => path_lower.contains(needle),
        }
    }
}

struct EntryQuery {
    extensions: Vec<String>,
    include_globs: Vec<String>,
    exclusions: Vec<ExclusionFilter>,
    terms: Vec<String>,
}

impl EntryQuery {
    fn parse(query: &str) -> Self {
        let mut extensions = Vec::new();
        let mut include_globs = Vec::new();
        let mut exclusions = Vec::new();
        let mut terms = Vec::new();
        for word in query.split_whitespace() {
            if let Some(rest) = word.strip_prefix('!')
                && word.len() > 3
            {
                exclusions.push(ExclusionFilter::from_word(rest));
                continue;
            }
            if let Some(ext) = extension_glob_suffix(word) {
                extensions.push(ext);
            } else if is_glob_word(word) {
                include_globs.push(word.to_owned());
            } else {
                terms.push(word.to_lowercase());
            }
        }
        Self {
            extensions,
            include_globs,
            exclusions,
            terms,
        }
    }

    fn matches(&self, rel_path: &str) -> bool {
        let lower = rel_path.to_lowercase();
        if !self.extensions.is_empty() && !self.extensions.iter().any(|ext| lower.ends_with(ext)) {
            return false;
        }
        if !self
            .include_globs
            .iter()
            .all(|glob| glob_matches(glob, rel_path))
        {
            return false;
        }
        if self
            .exclusions
            .iter()
            .any(|filter| filter.matches(rel_path, &lower))
        {
            return false;
        }
        self.terms.iter().all(|term| lower.contains(term))
    }
}

pub(crate) fn search_workspace_entries(
    canonical_root: &Path,
    query: &str,
    limit: usize,
) -> (Vec<Value>, bool) {
    let parsed_query = EntryQuery::parse(query);
    let mut entries = Vec::new();
    let mut truncated = false;
    let mut stack = vec![canonical_root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let Ok(sym_meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let is_symlink = sym_meta.file_type().is_symlink();
            let (is_dir, traverse_dir) = if is_symlink {
                // Only include symlinked files whose canonical target stays strictly inside the
                // workspace root; reject escaping or dangling symlinks and never loop on dir links.
                let Ok(canonical_target) = dunce::canonicalize(&path) else {
                    continue;
                };
                if !canonical_target.starts_with(canonical_root) {
                    continue;
                }
                let Ok(target_meta) = std::fs::metadata(&canonical_target) else {
                    continue;
                };
                if target_meta.is_file() {
                    (false, false)
                } else {
                    continue;
                }
            } else {
                let dir_flag = sym_meta.is_dir();
                if dir_flag && SKIP_DIR_NAMES.contains(&file_name.as_str()) {
                    continue;
                }
                (dir_flag, dir_flag)
            };
            let rel = path
                .strip_prefix(canonical_root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| file_name.clone());
            if parsed_query.matches(&rel) {
                entries.push(json!({
                    "path": rel,
                    "kind": if is_dir { "directory" } else { "file" },
                    "parentPath": path
                        .parent()
                        .and_then(|p| p.strip_prefix(canonical_root).ok())
                        .map(|p| p.to_string_lossy().replace('\\', "/"))
                        .filter(|p| !p.is_empty()),
                }));
                if entries.len() >= limit {
                    truncated = true;
                    break;
                }
            }
            if traverse_dir {
                stack.push(path);
            }
        }
        if truncated {
            break;
        }
    }

    (entries, truncated)
}

pub(crate) fn projects_search_contents(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let root = resolve_workspace_root(services, payload)?;
    let canonical_root = canonicalize(&root);
    let query = req_str(payload, &["query", "q"], "query")?;
    let case_sensitive = opt_bool(payload, &["caseSensitive"]).unwrap_or(false);
    let whole_word = opt_bool(payload, &["wholeWord"]).unwrap_or(false);
    let use_regex = opt_bool(payload, &["useRegex"]).unwrap_or(false);
    let limit = opt_u64(payload, &["limit"])
        .unwrap_or(200)
        .min(MAX_SEARCH_RESULTS as u64) as usize;

    let (matches, truncated) =
        search_workspace_contents(&canonical_root, query, case_sensitive, whole_word, limit);

    Ok(json!({
        "matches": matches,
        "truncated": truncated,
        "regexFallbackError": if use_regex {
            Value::String("literal fallback used for content search".to_owned())
        } else {
            Value::Null
        },
    }))
}

pub(crate) fn search_workspace_contents(
    canonical_root: &Path,
    query: &str,
    case_sensitive: bool,
    whole_word: bool,
    limit: usize,
) -> (Vec<Value>, bool) {
    let mut matches = Vec::new();
    let mut truncated = false;
    let mut stack = vec![canonical_root.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let Ok(sym_meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let read_target = if sym_meta.file_type().is_symlink() {
                let Ok(canonical_target) = dunce::canonicalize(&path) else {
                    continue;
                };
                if !canonical_target.starts_with(canonical_root) {
                    continue;
                }
                let Ok(target_meta) = std::fs::metadata(&canonical_target) else {
                    continue;
                };
                if !target_meta.is_file() || target_meta.len() > 1024 * 1024 {
                    continue;
                }
                canonical_target
            } else {
                if sym_meta.is_dir() {
                    if !SKIP_DIR_NAMES.contains(&file_name.as_str()) {
                        stack.push(path);
                    }
                    continue;
                }
                if !sym_meta.is_file() || sym_meta.len() > 1024 * 1024 {
                    continue;
                }
                path.clone()
            };
            let Ok(bytes) = std::fs::read(&read_target) else {
                continue;
            };
            if bytes.iter().take(4096).any(|b| *b == 0) {
                continue;
            }
            let rel = path
                .strip_prefix(canonical_root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or(file_name);

            let trimmed_bytes = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
            if trimmed_bytes.is_empty() {
                continue;
            }
            for (idx, raw_line) in trimmed_bytes.split(|&b| b == b'\n').enumerate() {
                let raw_line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
                let line = String::from_utf8_lossy(raw_line);
                let match_ranges =
                    find_content_match_ranges(&line, query, case_sensitive, whole_word);
                if let Some(&(first_start, _)) = match_ranges.first() {
                    let wire_ranges: Vec<Value> = match_ranges
                        .into_iter()
                        .map(|(start, end)| json!({ "start": start, "end": end }))
                        .collect();
                    matches.push(json!({
                        "path": rel,
                        "line": idx + 1,
                        "column": first_start + 1,
                        "text": truncate_snippet(&line, 240),
                        "matchRanges": wire_ranges,
                    }));
                    if matches.len() >= limit {
                        truncated = true;
                        break;
                    }
                }
            }
            if truncated {
                break;
            }
        }
        if truncated {
            break;
        }
    }

    (matches, truncated)
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// Maps raw file byte ranges onto UTF-16 code-unit highlight ranges on a lossily decoded line,
/// keeping highlights aligned even when invalid UTF-8 bytes expand to 3-byte `U+FFFD`.
#[cfg(test)]
pub(crate) fn map_raw_byte_ranges_to_utf16_ranges(
    raw_line: &[u8],
    byte_ranges: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    let max_utf16 = String::from_utf8_lossy(raw_line).encode_utf16().count();
    let to_utf16 = |byte_offset: usize| {
        let clamped = byte_offset.min(raw_line.len());
        String::from_utf8_lossy(&raw_line[..clamped])
            .encode_utf16()
            .count()
            .min(max_utf16)
    };
    byte_ranges
        .iter()
        .map(|&(start, end)| (to_utf16(start), to_utf16(end)))
        .collect()
}

/// Finds every match of `query` on `line`, returning `(utf16_start, utf16_end)` highlight ranges
/// with UTF-8 char-boundary safety and Unicode/lossy-safe whole-word checks.
pub(crate) fn find_content_match_ranges(
    line: &str,
    query: &str,
    case_sensitive: bool,
    whole_word: bool,
) -> Vec<(usize, usize)> {
    if query.is_empty() {
        return Vec::new();
    }
    let mut orig_chars: Vec<(char, usize, usize)> = Vec::new();
    let mut utf16_pos = 0usize;
    for ch in line.chars() {
        let len = ch.len_utf16();
        orig_chars.push((ch, utf16_pos, utf16_pos + len));
        utf16_pos += len;
    }
    let mut folded = String::with_capacity(line.len());
    let mut byte_to_orig: Vec<(usize, usize)> = Vec::new();
    for (orig_idx, &(ch, _, _)) in orig_chars.iter().enumerate() {
        if case_sensitive {
            let start_b = folded.len();
            folded.push(ch);
            byte_to_orig.push((start_b, orig_idx));
        } else {
            for lower_ch in ch.to_lowercase() {
                let start_b = folded.len();
                folded.push(lower_ch);
                byte_to_orig.push((start_b, orig_idx));
            }
        }
    }
    let needle = if case_sensitive {
        query.to_owned()
    } else {
        query.to_lowercase()
    };
    if needle.is_empty() {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut search_byte = 0usize;
    while let Some(rel) = folded.get(search_byte..).and_then(|s| s.find(&needle)) {
        let start_b = search_byte + rel;
        let end_b = start_b + needle.len();
        let start_pos = byte_to_orig.partition_point(|&(b, _)| b < start_b);
        let end_pos = byte_to_orig.partition_point(|&(b, _)| b < end_b);
        if start_pos < end_pos && end_pos <= byte_to_orig.len() {
            let first_orig = byte_to_orig[start_pos].1;
            let last_orig = byte_to_orig[end_pos - 1].1;
            let prev_word = first_orig
                .checked_sub(1)
                .and_then(|idx| orig_chars.get(idx))
                .is_some_and(|&(ch, _, _)| is_word_char(ch));
            let next_word = orig_chars
                .get(last_orig + 1)
                .is_some_and(|&(ch, _, _)| is_word_char(ch));
            if !whole_word || (!prev_word && !next_word) {
                ranges.push((orig_chars[first_orig].1, orig_chars[last_orig].2));
                search_byte = end_b;
                continue;
            }
        }
        let step = folded[start_b..].chars().next().map_or(1, char::len_utf8);
        search_byte = start_b + step;
    }
    ranges
}

pub(crate) fn filesystem_browse(payload: &Value) -> ServerResult<Value> {
    let raw_path = opt_str(payload, &["partialPath", "path"])
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    let target_dir = if raw_path.is_dir() {
        raw_path
    } else {
        raw_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    };
    let canonical = canonicalize(&target_dir);
    let entries = read_directory_entries(&canonical, &canonical)?;
    Ok(json!({
        "parentPath": canonical.to_string_lossy(),
        "entries": entries,
    }))
}

pub(crate) fn filesystem_get_metadata(payload: &Value) -> ServerResult<Value> {
    let raw_path = req_str(payload, &["path"], "path")?;
    let path = PathBuf::from(raw_path);
    match std::fs::metadata(&path) {
        Ok(meta) => Ok(json!({
            "path": raw_path,
            "exists": true,
            "isDirectory": meta.is_dir(),
            "isFile": meta.is_file(),
            "sizeBytes": meta.len(),
            "canonicalPath": canonicalize(&path).to_string_lossy(),
        })),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(json!({
            "path": raw_path,
            "exists": false,
            "isDirectory": false,
            "isFile": false,
        })),
        Err(err) => Err(ServerError::Io(err)),
    }
}

pub(crate) async fn workspace_list_folders(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let projects = services.storage.read(projections::list_active_projects)?;
    let filter_root = opt_str(payload, &["path", "workspaceRoot"]);
    let git = GitClient::new();
    let mut folders = Vec::new();
    for project in projects {
        if let Some(wanted) = filter_root
            && project.workspace_root != wanted
        {
            continue;
        }
        let path = PathBuf::from(&project.workspace_root);
        let is_git = path.is_dir() && git.is_repository(&path).await;
        folders.push(json!({
            "projectId": project.project_id,
            "title": project.title,
            "path": project.workspace_root,
            "isGitRepository": is_git,
        }));
    }
    Ok(json!({ "folders": folders }))
}

pub(crate) async fn workspace_scan_folders(payload: &Value) -> ServerResult<Value> {
    let root = opt_str(payload, &["path", "workspaceRoot", "root"])
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    let git = GitClient::new();
    let mut repositories = Vec::new();
    if let Ok(read_dir) = std::fs::read_dir(&root) {
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.is_dir() && git.is_repository(&path).await {
                repositories.push(json!({
                    "name": folder_display_name(&path),
                    "path": canonicalize(&path).to_string_lossy(),
                }));
            }
        }
    }
    Ok(json!({
        "root": root.to_string_lossy(),
        "folders": repositories,
    }))
}

pub(crate) async fn workspace_task_folder(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let root = resolve_workspace_root(services, payload)?;
    let loaded = load_project_file(&root).await;
    Ok(json!({
        "workspaceRoot": root.to_string_lossy(),
        "hasProjectFile": loaded.file.is_some(),
        "repositories": [],
    }))
}

pub(crate) async fn workspace_layout_commands(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let root = resolve_workspace_root(services, payload)?;
    let loaded = load_project_file(&root).await;
    let commands = loaded
        .worktree_layout()
        .map(|layout| {
            let mut list = vec![json!({ "phase": "create", "command": layout.create })];
            if let Some(ref remove) = layout.remove {
                list.push(json!({ "phase": "remove", "command": remove }));
            }
            list
        })
        .unwrap_or_default();
    let approved = services
        .runtime_prefs
        .lock()
        .get(&format!(
            "layout-approved:{}",
            canonicalize(&root).display()
        ))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(json!({
        "workspaceRoot": root.to_string_lossy(),
        "commands": commands,
        "approved": approved,
    }))
}

pub(crate) fn workspace_approve_layout_commands(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let root = resolve_workspace_root(services, payload)?;
    let approved = opt_bool(payload, &["approved"]).unwrap_or(true);
    services.runtime_prefs.lock().insert(
        format!("layout-approved:{}", canonicalize(&root).display()),
        Value::Bool(approved),
    );
    Ok(json!({
        "workspaceRoot": root.to_string_lossy(),
        "approved": approved,
    }))
}

pub(crate) fn workspace_add_task_folder_repository(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let root = resolve_workspace_root(services, payload)?;
    let repo_path = req_str(payload, &["repositoryPath", "path"], "repositoryPath")?;
    Ok(json!({
        "workspaceRoot": root.to_string_lossy(),
        "repositoryPath": repo_path,
        "added": true,
    }))
}

pub(crate) fn thread_handoff_options(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let thread_id = req_str(payload, &["threadId"], "threadId")?;
    let cwd = resolve_thread_cwd(services, thread_id)?;
    Ok(json!({
        "threadId": thread_id,
        "workspaceRoot": cwd.to_string_lossy(),
        "targets": ["worktree", "local"],
    }))
}

pub(crate) fn thread_handoff_start(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let thread_id = req_str(payload, &["threadId"], "threadId")?;
    let handoff_id = format!("handoff-{}", Uuid::new_v4());
    services.runtime_prefs.lock().insert(
        format!("handoff:{handoff_id}"),
        json!({
            "handoffId": handoff_id,
            "threadId": thread_id,
            "status": "started",
            "createdAt": iso8601(Utc::now()),
        }),
    );
    Ok(json!({
        "handoffId": handoff_id,
        "threadId": thread_id,
        "status": "started",
    }))
}

pub(crate) fn thread_handoff_adopt(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let handoff_id = opt_str(payload, &["handoffId"]).unwrap_or("default");
    services
        .runtime_prefs
        .lock()
        .remove(&format!("handoff:{handoff_id}"));
    Ok(json!({ "handoffId": handoff_id, "adopted": true }))
}

pub(crate) fn thread_handoff_cancel(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let handoff_id = opt_str(payload, &["handoffId"]).unwrap_or("default");
    services
        .runtime_prefs
        .lock()
        .remove(&format!("handoff:{handoff_id}"));
    Ok(json!({ "handoffId": handoff_id, "cancelled": true }))
}

pub(crate) fn threads_move_workspace(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let thread_id = req_str(payload, &["threadId"], "threadId")?;
    let target_workspace = req_str(
        payload,
        &["workspacePath", "worktreePath", "targetPath"],
        "workspacePath",
    )?;
    let mut thread = services
        .storage
        .read(|conn| projections::get_v2_thread(conn, thread_id))?
        .ok_or_else(|| ServerError::NotFound(format!("thread `{thread_id}` not found")))?;
    let mut extra = parse_json_str(&thread.payload_json, json!({}));
    if let Some(map) = extra.as_object_mut() {
        map.insert(
            "worktreePath".to_owned(),
            Value::String(target_workspace.to_owned()),
        );
    }
    thread.payload_json = serde_json::to_string(&extra)?;
    thread.updated_at = iso8601(Utc::now());
    services
        .storage
        .with_write_tx(|conn| projections::upsert_v2_thread(conn, &thread))?;
    Ok(json!({
        "threadId": thread_id,
        "worktreePath": target_workspace,
        "moved": true,
    }))
}

pub(crate) fn worktree_setup_cancel(payload: &Value) -> ServerResult<Value> {
    Ok(json!({
        "threadId": opt_str(payload, &["threadId"]),
        "cancelled": true,
    }))
}

fn read_directory_entries(dir: &Path, root: &Path) -> ServerResult<Vec<Value>> {
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry.metadata().is_ok_and(|meta| meta.is_dir());
        let rel = path
            .strip_prefix(root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| name.clone());
        entries.push(json!({
            "name": name,
            "path": rel,
            "fullPath": path.to_string_lossy(),
            "kind": if is_dir { "directory" } else { "file" },
            "isDirectory": is_dir,
        }));
    }
    entries.sort_by(|left, right| {
        let l_dir = left["isDirectory"].as_bool().unwrap_or(false);
        let r_dir = right["isDirectory"].as_bool().unwrap_or(false);
        r_dir
            .cmp(&l_dir)
            .then_with(|| left["name"].as_str().cmp(&right["name"].as_str()))
    });
    Ok(entries)
}

fn folder_display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn truncate_snippet(input: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for ch in input.chars().take(max_chars) {
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn thread_and_turn_json_expose_local_metrics_and_subagents() {
        let thread = V2Thread {
            thread_id: "thr-1".to_owned(),
            project_id: "proj-1".to_owned(),
            title: "Metrics".to_owned(),
            payload_json: json!({
                "contextUsage": { "usedTokens": 53000, "maxTokens": 1000000 },
                "activity": { "state": "waiting", "runId": "run-1", "updatedAt": "t" },
                "lastTurnTiming": { "firstOutputMs": 400, "outputMs": 2000 },
                "lastTurnTokenUsage": {
                    "usageScope": "main_agent",
                    "usageStatus": "complete",
                    "inputTokens": 900,
                    "outputTokens": 500,
                    "hasSubagents": false
                },
                "subagents": [{
                    "id": "node-1",
                    "driver": "codex",
                    "providerInstanceId": null,
                    "status": "running"
                }]
            })
            .to_string(),
            ..V2Thread::default()
        };
        let value = v2_thread_to_json(&thread);
        assert_eq!(value["contextUsage"]["maxTokens"], 1_000_000);
        assert_eq!(value["activity"]["state"], "waiting");
        assert_eq!(value["timing"]["firstOutputMs"], 400);
        assert_eq!(value["tokenUsage"]["outputTokens"], 500);
        assert_eq!(value["tokensPerSecond"], 250.0);
        assert_eq!(value["subagents"][0]["id"], "node-1");

        let merged = with_delegated_subagents(
            value,
            Some(&[
                SubagentSummary {
                    id: "node-1".to_owned(),
                    status: "completed".to_owned(),
                    ..SubagentSummary::default()
                },
                SubagentSummary {
                    id: "task-9".to_owned(),
                    driver: Some("claude".to_owned()),
                    status: "pending".to_owned(),
                    ..SubagentSummary::default()
                },
            ]),
        );
        let subagents = merged["subagents"].as_array().expect("subagents array");
        assert_eq!(subagents.len(), 2, "a listed subagent is not duplicated");
        assert_eq!(subagents[0]["status"], "running");
        assert_eq!(subagents[1]["driver"], "claude");

        // A thread without live state still answers with stable, empty members.
        let bare = v2_thread_to_json(&V2Thread {
            thread_id: "thr-2".to_owned(),
            payload_json: "{}".to_owned(),
            ..V2Thread::default()
        });
        assert_eq!(bare["contextUsage"], Value::Null);
        assert_eq!(bare["tokensPerSecond"], Value::Null);
        assert_eq!(bare["subagents"], json!([]));

        let turn = Turn {
            run_id: "run-1".to_owned(),
            thread_id: "thr-1".to_owned(),
            status: "completed".to_owned(),
            payload_json: json!({
                "timing": { "firstOutputMs": 120, "outputMs": 500 },
                "turnTokenUsage": {
                    "usageScope": "main_agent",
                    "usageStatus": "complete",
                    "inputTokens": 10,
                    "outputTokens": 33,
                    "hasSubagents": false
                }
            })
            .to_string(),
            ..Turn::default()
        };
        let value = turn_to_json(&turn);
        assert_eq!(value["timing"]["outputMs"], 500);
        assert_eq!(value["tokenUsage"]["inputTokens"], 10);
        assert_eq!(value["tokensPerSecond"], 66.0);
        assert_eq!(subagent_status_for_turn("preparing"), "pending");
        assert_eq!(subagent_status_for_turn("interrupted"), "cancelled");
        assert_eq!(subagent_status_for_turn("running"), "running");
    }

    #[test]
    fn turn_complete_commands_parse_optional_metrics() {
        let (_, _, command) = parse_orchestration_command(&json!({
            "command": {
                "type": "turn.complete",
                "threadId": "thr-1",
                "runId": "run-1",
                "timing": { "firstOutputMs": 90 },
                "contextUsage": { "usedTokens": 12 },
                "tokenUsage": "not an object"
            }
        }))
        .expect("turn.complete parses");
        match command {
            OrchestrationCommand::TurnComplete { metrics, .. } => {
                assert_eq!(
                    metrics.timing.and_then(|timing| timing.first_output_ms),
                    Some(90)
                );
                assert_eq!(
                    metrics.context_usage.map(|usage| usage.used_tokens),
                    Some(12)
                );
                assert_eq!(metrics.token_usage, None, "a malformed value is ignored");
            }
            other => panic!("unexpected command {other:?}"),
        }

        let (_, _, launch) = parse_orchestration_command(&json!({
            "command": {
                "type": "subagent.launch",
                "parentThreadId": "thr-1",
                "parentRunId": "run-1",
                "childThreadId": "thr-2",
                "task": "review",
                "driver": "codex",
                "providerInstanceId": "codex:default"
            }
        }))
        .expect("subagent.launch parses");
        assert!(matches!(
            launch,
            OrchestrationCommand::SubagentLaunch { driver: Some(ref driver), provider_instance_id: Some(_), .. }
                if driver == "codex"
        ));

        // Provider-observed state is never accepted from a client.
        assert!(
            parse_orchestration_command(&json!({
                "command": { "type": "thread.context-usage.update", "threadId": "thr-1" }
            }))
            .is_err()
        );
    }

    #[test]
    fn content_search_highlights_and_whole_word_stay_accurate_on_non_utf8_lines() {
        let dir = tempdir().expect("tempdir");
        let root = canonicalize(dir.path());
        // Byte 0xFF decodes to U+FFFD (1 UTF-16 code unit, 3 UTF-8 bytes) right before `token`.
        std::fs::write(root.join("latin1.txt"), b"\xfftoken other token2\n").expect("write file");

        let (matches, truncated) = search_workspace_contents(&root, "token", false, true, 50);
        assert!(!truncated);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0]["column"], json!(2));
        assert_eq!(matches[0]["matchRanges"], json!([{ "start": 1, "end": 6 }]));

        let mapped = map_raw_byte_ranges_to_utf16_ranges(b"\xfftoken", &[(1, 6)]);
        assert_eq!(mapped, vec![(1, 6)]);
    }

    #[test]
    fn glob_entry_search_matches_globs_and_exclusions() {
        let dir = tempdir().expect("tempdir");
        let root = canonicalize(dir.path());
        std::fs::create_dir_all(root.join("src")).expect("create src");
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").expect("write main.rs");
        std::fs::write(root.join("src/lib.ts"), "export {};\n").expect("write lib.ts");
        std::fs::write(root.join("README.md"), "# hi\n").expect("write README");

        let (rs_only, _) = search_workspace_entries(&root, "*.rs", 50);
        let paths: Vec<&str> = rs_only
            .iter()
            .filter_map(|v| v.get("path").and_then(Value::as_str))
            .collect();
        assert_eq!(paths, vec!["src/main.rs"]);

        let (braces, _) = search_workspace_entries(&root, "src/*.{rs,ts} !*.ts", 50);
        let brace_paths: Vec<&str> = braces
            .iter()
            .filter_map(|v| v.get("path").and_then(Value::as_str))
            .collect();
        assert_eq!(brace_paths, vec!["src/main.rs"]);
    }

    #[cfg(unix)]
    #[test]
    fn glob_entry_search_includes_in_workspace_symlinks_and_rejects_escaping_symlinks() {
        let workspace = tempdir().expect("workspace");
        let outside = tempdir().expect("outside");
        let root = canonicalize(workspace.path());
        let real_file = root.join("real.rs");
        let outside_file = outside.path().join("secret.rs");
        std::fs::write(&real_file, "pub fn ok() {}\n").expect("write real");
        std::fs::write(&outside_file, "pub fn secret() {}\n").expect("write outside");

        std::os::unix::fs::symlink(&real_file, root.join("alias.rs")).expect("safe symlink");
        std::os::unix::fs::symlink(&outside_file, root.join("escape.rs")).expect("escape symlink");

        let (entries, _) = search_workspace_entries(&root, "*.rs", 50);
        let paths: Vec<&str> = entries
            .iter()
            .filter_map(|v| v.get("path").and_then(Value::as_str))
            .collect();
        assert!(paths.contains(&"real.rs"));
        assert!(paths.contains(&"alias.rs"));
        assert!(!paths.contains(&"escape.rs"));
    }
}
