//! Orchestration, project, filesystem, workspace, and diff WebSocket RPC handlers.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use rom_orchestrator::{
    CommandEnvelope, CommitOutcome, LiveEvent, OrchestrationActor, OrchestrationCommand,
};
use rom_providers::adapter::{ProviderEvent, RuntimeMode, SessionStartRequest, TurnRequest};
use rom_runtime::auth::iso8601;
use rom_storage::stores::events::{self, EventQuery, StoredEvent};
use rom_storage::stores::projections::{
    self, Checkpoint, Project, ThreadMessage, Turn, TurnItem, V2Thread,
};
use rom_vcs::{
    CheckpointStore, DiffEngine, DiffOptions, DiffSummary, FileDiff, FileStatus, GitClient,
    VcsError, canonicalize, load_project_file,
};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::error::{ServerError, ServerResult};
use crate::state::ServerServices;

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

pub(crate) fn parse_json_str(raw: &str, fallback: Value) -> Value {
    serde_json::from_str(raw).unwrap_or(fallback)
}

pub(crate) fn project_to_json(project: &Project) -> Value {
    json!({
        "id": project.project_id,
        "projectId": project.project_id,
        "title": project.title,
        "workspaceRoot": project.workspace_root,
        "scripts": parse_json_str(&project.scripts_json, json!([])),
        "createdAt": project.created_at,
        "updatedAt": project.updated_at,
        "deletedAt": project.deleted_at,
        "defaultModelSelection": project
            .default_model_selection_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok()),
        "defaultThreadEnvMode": project.default_thread_env_mode,
        "faviconPath": project.favicon_path,
        "autoPull": project.auto_pull,
        "projectIcon": project
            .project_icon_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok()),
        "pinnedAt": project.pinned_at,
        "archivedAt": project.archived_at,
        "hasCustomTitle": project.has_custom_title,
        "trackedFolders": parse_json_str(&project.tracked_folders_json, json!([])),
    })
}

pub(crate) fn v2_thread_to_json(thread: &V2Thread) -> Value {
    let extra = parse_json_str(&thread.payload_json, json!({}));
    json!({
        "id": thread.thread_id,
        "threadId": thread.thread_id,
        "projectId": thread.project_id,
        "title": thread.title,
        "defaultProvider": thread.default_provider,
        "provider": thread.default_provider,
        "providerInstanceId": thread.provider_instance_id,
        "runtimeMode": thread.runtime_mode,
        "interactionMode": thread.interaction_mode,
        "activeProviderThreadId": thread.active_provider_thread_id,
        "createdAt": thread.created_at,
        "updatedAt": thread.updated_at,
        "archivedAt": thread.archived_at,
        "deletedAt": thread.deleted_at,
        "branch": extra.get("branch").cloned().unwrap_or(Value::Null),
        "worktreePath": extra.get("worktreePath").cloned().unwrap_or(Value::Null),
        "pinnedAt": extra.get("pinnedAt").cloned().unwrap_or(Value::Null),
        "settledAt": extra.get("settledAt").cloned().unwrap_or(Value::Null),
        "snoozedUntil": extra.get("snoozedUntil").cloned().unwrap_or(Value::Null),
        "parentThreadId": extra.get("parentThreadId").cloned().unwrap_or(Value::Null),
        "forkRunIds": thread
            .fork_run_ids_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok()),
        "payload": extra,
    })
}

pub(crate) fn turn_to_json(turn: &Turn) -> Value {
    json!({
        "id": turn.run_id,
        "runId": turn.run_id,
        "threadId": turn.thread_id,
        "ordinal": turn.ordinal,
        "provider": turn.provider,
        "providerInstanceId": turn.provider_instance_id,
        "providerThreadId": turn.provider_thread_id,
        "status": turn.status,
        "requestedAt": turn.requested_at,
        "completedAt": turn.completed_at,
        "payload": parse_json_str(&turn.payload_json, json!({})),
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
        "ordinal": item.ordinal,
        "type": item.item_type,
        "status": item.status,
        "updatedAt": item.updated_at,
        "inlineWorkOutput": item.inline_work_output,
        "payload": parse_json_str(&item.payload_json, json!({})),
    })
}

pub(crate) fn checkpoint_to_json(checkpoint: &Checkpoint) -> Value {
    json!({
        "id": checkpoint.checkpoint_id,
        "checkpointId": checkpoint.checkpoint_id,
        "threadId": checkpoint.thread_id,
        "scopeId": checkpoint.scope_id,
        "runId": checkpoint.run_id,
        "nodeId": checkpoint.node_id,
        "parentCheckpointId": checkpoint.parent_checkpoint_id,
        "ordinalWithinScope": checkpoint.ordinal_within_scope,
        "appRunOrdinal": checkpoint.app_run_ordinal,
        "status": checkpoint.status,
        "capturedAt": checkpoint.captured_at,
        "payload": parse_json_str(&checkpoint.payload_json, json!({})),
    })
}

pub(crate) fn stored_event_to_json(event: &StoredEvent) -> Value {
    json!({
        "sequence": event.sequence,
        "eventId": event.event_id,
        "commandId": event.command_id,
        "threadId": event.thread_id,
        "runId": event.run_id,
        "nodeId": event.node_id,
        "provider": event.provider,
        "rawEventId": event.raw_event_id,
        "eventType": event.event_type,
        "occurredAt": event.occurred_at,
        "driver": event.driver,
        "providerInstanceId": event.provider_instance_id,
        "payload": parse_json_str(&event.payload_json, json!({})),
    })
}

pub(crate) fn live_event_to_json(event: &LiveEvent) -> Value {
    json!({
        "type": "event",
        "sequence": event.sequence,
        "threadId": event.thread_id,
        "runId": event.run_id,
        "itemId": event.item_id,
        "kind": event.kind.as_str(),
        "payload": event.payload,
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

pub(crate) fn build_shell_snapshot(
    services: &ServerServices,
    archived: bool,
) -> ServerResult<Value> {
    let (sequence, projects, threads) = services.storage.read(|conn| {
        let sequence = events::latest_sequence(conn)?;
        let all_projects = projections::list_projects(conn)?;
        let mut selected_projects = Vec::new();
        let mut selected_threads = Vec::new();
        for project in all_projects {
            if project.deleted_at.is_some() {
                continue;
            }
            let project_is_archived = project.archived_at.is_some();
            if archived == project_is_archived {
                selected_projects.push(project_to_json(&project));
            }
            let project_threads = projections::list_v2_threads(conn, &project.project_id)?;
            for thread in project_threads {
                if thread.deleted_at.is_some() {
                    continue;
                }
                let thread_is_archived = thread.archived_at.is_some();
                if archived == thread_is_archived {
                    selected_threads.push(v2_thread_to_json(&thread));
                }
            }
        }
        Ok((sequence, selected_projects, selected_threads))
    })?;

    Ok(json!({
        "type": "snapshot",
        "snapshotSequence": sequence,
        "sequence": sequence,
        "projects": projects,
        "threads": threads,
        "updatedAt": iso8601(Utc::now()),
    }))
}

pub(crate) fn build_thread_projection(
    services: &ServerServices,
    thread_id: &str,
) -> ServerResult<Value> {
    let data = services.storage.read(|conn| {
        let sequence = events::latest_sequence(conn)?;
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
        Ok(Some((
            sequence,
            project,
            thread,
            turns,
            turn_items,
            checkpoints,
            messages,
            item_count,
        )))
    })?;

    let Some((sequence, project, thread, turns, turn_items, checkpoints, messages, item_count)) =
        data
    else {
        return Err(ServerError::NotFound(format!(
            "thread `{thread_id}` not found"
        )));
    };

    let messages_json: Vec<Value> = messages.iter().map(message_to_json).collect();

    Ok(json!({
        "snapshotSequence": sequence,
        "sequence": sequence,
        "threadId": thread.thread_id,
        "projectId": thread.project_id,
        "project": project.as_ref().map(project_to_json),
        "thread": v2_thread_to_json(&thread),
        "runs": turns.iter().map(turn_to_json).collect::<Vec<_>>(),
        "turns": turns.iter().map(turn_to_json).collect::<Vec<_>>(),
        "turnItems": turn_items.iter().map(turn_item_to_json).collect::<Vec<_>>(),
        "checkpoints": checkpoints.iter().map(checkpoint_to_json).collect::<Vec<_>>(),
        "messages": messages_json,
        "itemCount": item_count,
        "updatedAt": thread.updated_at,
    }))
}

fn message_to_json(message: &ThreadMessage) -> Value {
    json!({
        "id": message.message_id,
        "messageId": message.message_id,
        "threadId": message.thread_id,
        "turnId": message.turn_id,
        "role": message.role,
        "text": message.text,
        "isStreaming": message.is_streaming,
        "createdAt": message.created_at,
        "updatedAt": message.updated_at,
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
        "thread.create" => OrchestrationCommand::ThreadCreate {
            thread_id: opt_str(command_obj, &["threadId", "id"])
                .map_or_else(|| format!("thr-{}", Uuid::new_v4()), str::to_owned),
            project_id: req_str(command_obj, &["projectId"], "projectId")?.to_owned(),
            title: opt_str(command_obj, &["title"])
                .unwrap_or("New thread")
                .to_owned(),
            provider: opt_str(command_obj, &["provider", "defaultProvider"])
                .unwrap_or("replay")
                .to_owned(),
            provider_instance_id: opt_str(
                command_obj,
                &["providerInstanceId", "provider_instance_id"],
            )
            .map(str::to_owned),
            runtime_mode: opt_str(command_obj, &["runtimeMode", "runtime_mode"])
                .unwrap_or("auto-accept-edits")
                .to_owned(),
            interaction_mode: opt_str(command_obj, &["interactionMode", "interaction_mode"])
                .unwrap_or("default")
                .to_owned(),
        },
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
        "thread.pin" => OrchestrationCommand::ThreadPin {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            pinned: opt_bool(command_obj, &["pinned"]).unwrap_or(true),
        },
        "thread.settle" => OrchestrationCommand::ThreadSettle {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            settled: opt_bool(command_obj, &["settled"]).unwrap_or(true),
        },
        "thread.snooze" => OrchestrationCommand::ThreadSnooze {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            snoozed_until: opt_str(command_obj, &["snoozedUntil", "snoozed_until"])
                .map(str::to_owned),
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
            OrchestrationCommand::TurnDispatch {
                thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
                run_id: opt_str(command_obj, &["runId", "turnId"])
                    .map_or_else(|| format!("run-{}", Uuid::new_v4()), str::to_owned),
                prompt: prompt.to_owned(),
                provider: opt_str(command_obj, &["provider"]).map(str::to_owned),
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
        },
        "turn.fail" => OrchestrationCommand::TurnFail {
            thread_id: req_str(command_obj, &["threadId"], "threadId")?.to_owned(),
            run_id: req_str(command_obj, &["runId", "turnId"], "runId")?.to_owned(),
            error: opt_str(command_obj, &["error", "message"])
                .unwrap_or("turn failed")
                .to_owned(),
        },
        "turn.interrupt" | "thread.stop" | "thread.turn.interrupt" => {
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

pub(crate) async fn dispatch_command(
    services: &Arc<ServerServices>,
    payload: &Value,
) -> ServerResult<Value> {
    let (command_id, actor, command) = parse_orchestration_command(payload)?;
    let envelope = CommandEnvelope::from_client(command_id, actor, Utc::now(), command.clone());
    let outcome = services.orchestrator.dispatch(&envelope)?;

    if !outcome.is_replay()
        && let OrchestrationCommand::TurnDispatch {
            thread_id,
            run_id,
            prompt,
            provider,
        } = command
    {
        maybe_drive_replay_turn(Arc::clone(services), thread_id, run_id, prompt, provider);
    }

    Ok(commit_outcome_to_json(&outcome))
}

fn maybe_drive_replay_turn(
    services: Arc<ServerServices>,
    thread_id: String,
    run_id: String,
    prompt: String,
    provider_override: Option<String>,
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

    let adapter = services.providers.get(&provider_id).or_else(|| {
        if provider_id == "replay" {
            services.providers.get("replay:default")
        } else {
            None
        }
    });
    let Some(adapter) = adapter else {
        return;
    };
    if adapter.driver_kind() != rom_providers::adapter::ProviderDriverKind::Replay {
        return;
    }

    let cwd = resolve_thread_cwd(&services, &thread_id)
        .unwrap_or_else(|_| services.config.state_dir.clone());

    tokio::spawn(async move {
        let (tx, mut rx) = mpsc::channel::<ProviderEvent>(64);
        let session_id = format!("sess-{}", Uuid::new_v4());
        let start_req = SessionStartRequest {
            session_id: session_id.clone(),
            thread_id: thread_id.clone(),
            cwd,
            model: None,
            runtime_mode: RuntimeMode::AutoAcceptEdits,
            options: BTreeMap::new(),
            env: BTreeMap::new(),
            mcp_servers: Vec::new(),
            resume_provider_session_id: None,
        };
        if adapter.start_session(start_req, tx.clone()).await.is_err() {
            return;
        }
        let turn_req = TurnRequest {
            session_id: session_id.clone(),
            turn_id: run_id.clone(),
            prompt,
            model: None,
            options: BTreeMap::new(),
            attachments: Vec::new(),
        };
        let adapter_for_run = Arc::clone(&adapter);
        let run_handle = tokio::spawn(async move {
            let _ = adapter_for_run.run_turn(turn_req, tx).await;
        });

        let mut active_item_id: Option<String> = None;
        let mut accumulated = String::new();
        while let Some(event) = rx.recv().await {
            match event {
                ProviderEvent::TextDelta { text, .. } => {
                    let item_id = match active_item_id.as_ref() {
                        Some(existing) => existing.clone(),
                        None => {
                            let new_id = format!("item-{}", Uuid::new_v4());
                            let _ = services
                                .orchestrator
                                .dispatch(&CommandEnvelope::from_server(
                                    format!("srv-{}", Uuid::new_v4()),
                                    Utc::now(),
                                    OrchestrationCommand::TurnItemStart {
                                        thread_id: thread_id.clone(),
                                        run_id: run_id.clone(),
                                        turn_item_id: new_id.clone(),
                                        item_type: "assistant_message".to_owned(),
                                    },
                                ));
                            active_item_id = Some(new_id.clone());
                            new_id
                        }
                    };
                    accumulated.push_str(&text);
                    let _ = services
                        .orchestrator
                        .dispatch(&CommandEnvelope::from_server(
                            format!("srv-{}", Uuid::new_v4()),
                            Utc::now(),
                            OrchestrationCommand::TurnItemDelta {
                                thread_id: thread_id.clone(),
                                run_id: run_id.clone(),
                                turn_item_id: item_id,
                                delta: text,
                            },
                        ));
                }
                ProviderEvent::TurnCompleted { .. } => {
                    if let Some(item_id) = active_item_id.take() {
                        let _ = services
                            .orchestrator
                            .dispatch(&CommandEnvelope::from_server(
                                format!("srv-{}", Uuid::new_v4()),
                                Utc::now(),
                                OrchestrationCommand::TurnItemComplete {
                                    thread_id: thread_id.clone(),
                                    run_id: run_id.clone(),
                                    turn_item_id: item_id,
                                },
                            ));
                    }
                    let summary = (!accumulated.is_empty()).then_some(accumulated.clone());
                    let _ = services
                        .orchestrator
                        .dispatch(&CommandEnvelope::from_server(
                            format!("srv-{}", Uuid::new_v4()),
                            Utc::now(),
                            OrchestrationCommand::TurnComplete {
                                thread_id: thread_id.clone(),
                                run_id: run_id.clone(),
                                summary,
                            },
                        ));
                    break;
                }
                ProviderEvent::TurnFailed { message, .. } => {
                    let _ = services
                        .orchestrator
                        .dispatch(&CommandEnvelope::from_server(
                            format!("srv-{}", Uuid::new_v4()),
                            Utc::now(),
                            OrchestrationCommand::TurnFail {
                                thread_id: thread_id.clone(),
                                run_id: run_id.clone(),
                                error: message,
                            },
                        ));
                    break;
                }
                _ => {}
            }
        }
        let _ = run_handle.await;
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
    let provider = opt_str(payload, &["provider", "defaultProvider"])
        .unwrap_or("replay")
        .to_owned();
    let provider_instance_id =
        opt_str(payload, &["providerInstanceId", "provider_instance_id"]).map(str::to_owned);
    let runtime_mode = opt_str(payload, &["runtimeMode", "runtime_mode"])
        .unwrap_or("auto-accept-edits")
        .to_owned();
    let interaction_mode = opt_str(payload, &["interactionMode", "interaction_mode"])
        .unwrap_or("default")
        .to_owned();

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

    let mut run_id_out: Option<String> = None;
    if let Some(prompt) = opt_str(payload, &["prompt", "text", "initialPrompt"]) {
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
        let _ = services.orchestrator.dispatch(&turn_envelope)?;
        maybe_drive_replay_turn(
            Arc::clone(services),
            thread_id.clone(),
            run_id.clone(),
            prompt.to_owned(),
            Some(provider),
        );
        run_id_out = Some(run_id);
    }

    Ok(json!({
        "threadId": thread_id,
        "runId": run_id_out,
        "sequence": outcome.result_sequence(),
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
    let action = opt_str(payload, &["action", "type", "op"]).unwrap_or("update");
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
            let title = opt_str(payload, &["title", "name"])
                .map(str::to_owned)
                .unwrap_or_else(|| folder_display_name(Path::new(&workspace_root)));
            let envelope = CommandEnvelope::from_client(
                format!("cmd-{}", Uuid::new_v4()),
                OrchestrationActor::User,
                Utc::now(),
                OrchestrationCommand::ProjectCreate {
                    project_id: project_id.clone(),
                    title,
                    workspace_root,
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
        "delete" | "project.delete" => {
            let project_id = req_str(payload, &["projectId", "id"], "projectId")?;
            let deleted = services.storage.with_write_tx(|conn| {
                projections::soft_delete_project(conn, project_id, &iso8601(Utc::now()))
            })?;
            Ok(json!({ "projectId": project_id, "deleted": deleted }))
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
            let outcome = services.orchestrator.dispatch(&envelope)?;
            Ok(json!({
                "projectId": project_id,
                "archived": archived,
                "sequence": outcome.result_sequence(),
            }))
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
            let outcome = services.orchestrator.dispatch(&envelope)?;
            Ok(json!({
                "projectId": project_id,
                "pinned": pinned,
                "sequence": outcome.result_sequence(),
            }))
        }
        _ => {
            let project_id = req_str(payload, &["projectId", "id"], "projectId")?.to_owned();
            let title = opt_str(payload, &["title", "name"]).map(str::to_owned);
            let default_thread_env_mode = opt_str(
                payload,
                &["defaultThreadEnvMode", "default_thread_env_mode"],
            )
            .map(str::to_owned);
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
            let outcome = services.orchestrator.dispatch(&envelope)?;
            if let Some(scripts) = payload.get("scripts")
                && let Some(mut project) = services
                    .storage
                    .read(|conn| projections::get_project(conn, &project_id))?
            {
                project.scripts_json = serde_json::to_string(scripts)?;
                project.updated_at = iso8601(Utc::now());
                services
                    .storage
                    .with_write_tx(|conn| projections::upsert_project(conn, &project))?;
            }
            let project = services
                .storage
                .read(|conn| projections::get_project(conn, &project_id))?;
            Ok(json!({
                "projectId": project_id,
                "project": project.as_ref().map(project_to_json),
                "sequence": outcome.result_sequence(),
            }))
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
    let rel = opt_str(payload, &["relativePath", "path"]).unwrap_or("");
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
        return Ok(json!({ "files": [] }));
    }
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
    let files: Vec<String> = output
        .stdout
        .split('\0')
        .filter(|path| !path.is_empty())
        .take(MAX_SEARCH_RESULTS)
        .map(str::to_owned)
        .collect();
    Ok(json!({ "files": files }))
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
    let needle = query.to_lowercase();
    let limit = opt_u64(payload, &["limit"])
        .unwrap_or(100)
        .min(MAX_SEARCH_RESULTS as u64) as usize;

    let mut entries = Vec::new();
    let mut truncated = false;
    let mut stack = vec![canonical_root.clone()];

    while let Some(dir) = stack.pop() {
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let is_dir = meta.is_dir();
            if is_dir && SKIP_DIR_NAMES.contains(&file_name.as_str()) {
                continue;
            }
            let rel = path
                .strip_prefix(&canonical_root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| file_name.clone());
            if needle.is_empty() || rel.to_lowercase().contains(&needle) {
                entries.push(json!({
                    "path": rel,
                    "kind": if is_dir { "directory" } else { "file" },
                    "parentPath": path
                        .parent()
                        .and_then(|p| p.strip_prefix(&canonical_root).ok())
                        .map(|p| p.to_string_lossy().replace('\\', "/"))
                        .filter(|p| !p.is_empty()),
                }));
                if entries.len() >= limit {
                    truncated = true;
                    break;
                }
            }
            if is_dir {
                stack.push(path);
            }
        }
        if truncated {
            break;
        }
    }

    Ok(json!({
        "entries": entries,
        "truncated": truncated,
    }))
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

    let needle = if case_sensitive {
        query.to_owned()
    } else {
        query.to_lowercase()
    };

    let mut matches = Vec::new();
    let mut truncated = false;
    let mut stack = vec![canonical_root.clone()];

    while let Some(dir) = stack.pop() {
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                if !SKIP_DIR_NAMES.contains(&file_name.as_str()) {
                    stack.push(path);
                }
                continue;
            }
            if !meta.is_file() || meta.len() > 1024 * 1024 {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            if bytes.iter().take(4096).any(|b| *b == 0) {
                continue;
            }
            let Ok(text) = std::str::from_utf8(&bytes) else {
                continue;
            };
            let rel = path
                .strip_prefix(&canonical_root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or(file_name);

            for (idx, line) in text.lines().enumerate() {
                let hay = if case_sensitive {
                    line.to_owned()
                } else {
                    line.to_lowercase()
                };
                if let Some(col) = find_match(&hay, &needle, whole_word) {
                    matches.push(json!({
                        "path": rel,
                        "line": idx + 1,
                        "column": col + 1,
                        "text": truncate_snippet(line, 240),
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

fn find_match(haystack: &str, needle: &str, whole_word: bool) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let mut offset = 0;
    while let Some(pos) = haystack.get(offset..)?.find(needle) {
        let abs = offset + pos;
        let end = abs + needle.len();
        if !whole_word {
            return Some(abs);
        }
        let prev_word = haystack[..abs]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        let next_word = haystack[end..]
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        if !prev_word && !next_word {
            return Some(abs);
        }
        offset = end;
    }
    None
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
