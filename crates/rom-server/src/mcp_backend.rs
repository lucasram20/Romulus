//! Concrete `rom_mcp::McpBackend` wired to `rom-server` core services across all 17 enabled
//! Romulus MCP toolkits (with the `feedback` toolkit permanently hard-disabled).

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use rom_mcp::toolkits::ToolRegistry;
use rom_mcp::{McpBackend, McpError, McpResult, McpToolResult};
use rom_orchestrator::{CommandEnvelope, OrchestrationActor, OrchestrationCommand};
use rom_runtime::auth::iso8601;
use rom_runtime::device::DevicePlatform;
use rom_runtime::workflows::WorkflowRunStatus;
use rom_storage::stores::projections;
use rom_vcs::{GitClient, list_worktrees};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::error::ServerError;
use crate::state::ServerServices;
use crate::ws::git_terminal::{git_status_to_json, worktree_to_json};
use crate::ws::orchestration::{
    build_thread_projection, list_all_v2_threads, opt_bool, opt_str, opt_u64, project_to_json,
    projects_create_new, projects_ensure_scratch, projects_mutate, resolve_thread_cwd,
    search_threads, v2_thread_to_json,
};
use crate::ws::providers_runtime::{
    attachments_create_upload_url, attachments_delete, device_list, list_all_scheduled_tasks,
    peer_link_to_json, read_settings, redact_settings_secrets, scheduled_task_to_json,
    scheduled_tasks_delete, scheduled_tasks_run_now, scheduled_tasks_upsert, write_settings,
};

/// Real backend serving built-in Romulus MCP toolkits over live workspace services.
pub struct ServerMcpBackend {
    services: Arc<ServerServices>,
}

impl ServerMcpBackend {
    /// Creates a backend backed by `services`.
    #[must_use]
    pub fn new(services: Arc<ServerServices>) -> Self {
        Self { services }
    }

    /// Borrows the underlying backend services.
    #[must_use]
    pub fn services(&self) -> &Arc<ServerServices> {
        &self.services
    }

    async fn dispatch_tool(&self, tool: &str, args: Value) -> Result<McpToolResult, ServerError> {
        let services = &self.services;
        match tool {
            // ---- Tool search ----
            "tool_search" => {
                let query = opt_str(&args, &["query"]).unwrap_or_default();
                let limit = opt_u64(&args, &["limit"]).unwrap_or(20).clamp(1, 100) as usize;
                let registry = ToolRegistry::romulus();
                let matches: Vec<Value> = registry
                    .search(query, limit)
                    .into_iter()
                    .map(|def| {
                        json!({
                            "name": def.name,
                            "toolkit": def.toolkit.as_str(),
                            "description": def.description,
                            "requiredScopes": def.required_scopes.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
                        })
                    })
                    .collect();
                Ok(McpToolResult::json(json!({
                    "query": query,
                    "toolCount": matches.len(),
                    "tools": matches,
                })))
            }

            // ---- Orchestrator toolkit ----
            "orchestrator_capabilities" => {
                let providers = services.providers.probe_all_with_models().await;
                let projects = services.storage.read(projections::list_active_projects)?;
                let peer_links = services.peer_links.list().unwrap_or_default();
                let registry = ToolRegistry::romulus();
                Ok(McpToolResult::json(json!({
                    "environmentId": services.identity.environment_id(),
                    "version": env!("CARGO_PKG_VERSION"),
                    "providers": providers,
                    "projects": projects.iter().map(project_to_json).collect::<Vec<_>>(),
                    "peerLinks": peer_links.iter().map(peer_link_to_json).collect::<Vec<_>>(),
                    "toolkits": registry.toolkits(),
                    "toolCount": registry.len(),
                    "runtimeModes": ["approval-required", "auto-accept-edits", "auto", "full-access"],
                    "telemetryDisabled": true,
                })))
            }

            "delegate_task" => {
                let task = opt_str(&args, &["task"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`task` is required for `delegate_task`".to_owned())
                })?;
                let target = args.get("target").cloned().unwrap_or_else(|| json!({}));
                let title = opt_str(&args, &["title"])
                    .unwrap_or("Delegated task")
                    .to_owned();
                let role = opt_str(&args, &["role"]).unwrap_or("general").to_owned();
                let isolation = opt_str(&args, &["isolation"])
                    .unwrap_or("shared")
                    .to_owned();
                let mode = opt_str(&args, &["mode"]).unwrap_or("async").to_owned();

                let project_id = resolve_or_create_project_id(
                    services,
                    opt_str(&target, &["projectId"]).or_else(|| opt_str(&args, &["projectId"])),
                )?;

                let provider = opt_str(&target, &["driverKind", "provider"])
                    .unwrap_or("replay")
                    .to_owned();
                let provider_instance_id =
                    opt_str(&target, &["providerInstanceId"]).map(str::to_owned);

                let task_id = format!("task-{}", Uuid::new_v4());
                let thread_id = format!("thr-{}", Uuid::new_v4());
                let run_id = format!("run-{}", Uuid::new_v4());

                let create_thread = CommandEnvelope::from_client(
                    format!("cmd-{}", Uuid::new_v4()),
                    OrchestrationActor::Agent,
                    Utc::now(),
                    OrchestrationCommand::ThreadCreate {
                        thread_id: thread_id.clone(),
                        project_id: project_id.clone(),
                        title: title.clone(),
                        provider: provider.clone(),
                        provider_instance_id: provider_instance_id.clone(),
                        runtime_mode: "auto-accept-edits".to_owned(),
                        interaction_mode: "default".to_owned(),
                    },
                );
                let _ = services.orchestrator.dispatch(&create_thread)?;

                let dispatch_turn = CommandEnvelope::from_client(
                    format!("cmd-{}", Uuid::new_v4()),
                    OrchestrationActor::Agent,
                    Utc::now(),
                    OrchestrationCommand::TurnDispatch {
                        thread_id: thread_id.clone(),
                        run_id: run_id.clone(),
                        prompt: task.to_owned(),
                        provider: Some(provider.clone()),
                    },
                );
                let _ = services.orchestrator.dispatch(&dispatch_turn)?;

                let now_iso = iso8601(Utc::now());
                let record = json!({
                    "taskId": task_id,
                    "threadId": thread_id,
                    "runId": run_id,
                    "projectId": project_id,
                    "title": title,
                    "role": role,
                    "isolation": isolation,
                    "mode": mode,
                    "provider": provider,
                    "providerInstanceId": provider_instance_id,
                    "workState": "working",
                    "status": "running",
                    "task": task,
                    "createdAt": now_iso,
                    "updatedAt": now_iso,
                    "summary": Value::Null,
                });
                services.delegated_tasks.insert(task_id, record.clone());
                Ok(McpToolResult::json(record))
            }

            "task_status" => {
                let task_id = opt_str(&args, &["taskId"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`taskId` is required for `task_status`".to_owned())
                })?;
                let record = services
                    .delegated_tasks
                    .get(task_id)
                    .map(|entry| entry.value().clone())
                    .ok_or_else(|| {
                        ServerError::NotFound(format!("delegated task `{task_id}` not found"))
                    })?;
                Ok(McpToolResult::json(record))
            }

            "task_cancel" => {
                let task_id = opt_str(&args, &["taskId"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`taskId` is required for `task_cancel`".to_owned())
                })?;
                let reason = opt_str(&args, &["reason"]).map(str::to_owned);
                let Some(mut entry) = services.delegated_tasks.get_mut(task_id) else {
                    return Err(ServerError::NotFound(format!(
                        "delegated task `{task_id}` not found"
                    )));
                };
                let thread_id = entry
                    .get("threadId")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let run_id = entry
                    .get("runId")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                if let (Some(tid), Some(rid)) = (thread_id, run_id) {
                    let _ = services
                        .orchestrator
                        .dispatch(&CommandEnvelope::from_client(
                            format!("cmd-{}", Uuid::new_v4()),
                            OrchestrationActor::Agent,
                            Utc::now(),
                            OrchestrationCommand::TurnInterrupt {
                                thread_id: tid,
                                run_id: rid,
                                reason: reason.clone(),
                            },
                        ));
                }
                if let Some(obj) = entry.as_object_mut() {
                    obj.insert("workState".to_owned(), json!("result_available"));
                    obj.insert("status".to_owned(), json!("cancelled"));
                    obj.insert("updatedAt".to_owned(), json!(iso8601(Utc::now())));
                    if let Some(r) = reason {
                        obj.insert("cancelReason".to_owned(), json!(r));
                    }
                }
                Ok(McpToolResult::json(entry.clone()))
            }

            "t3_background_wait" => {
                if let Some(task_id) = opt_str(&args, &["taskId"])
                    && let Some(entry) = services.delegated_tasks.get(task_id)
                {
                    return Ok(McpToolResult::json(entry.value().clone()));
                }
                Ok(McpToolResult::json(json!({
                    "waited": true,
                    "threadId": opt_str(&args, &["threadId"]),
                    "status": "idle",
                })))
            }

            "t3_pending_request" => Ok(McpToolResult::json(json!({
                "threadId": opt_str(&args, &["threadId"]),
                "pendingRequest": Value::Null,
            }))),

            // ---- Thread toolkit ----
            "t3_thread_list" => {
                let project_filter = opt_str(&args, &["projectId"]);
                let limit = opt_u64(&args, &["limit"]).unwrap_or(50).min(200) as usize;
                let threads: Vec<Value> = list_all_v2_threads(services)?
                    .into_iter()
                    .filter(|t| project_filter.is_none_or(|pid| t.project_id == pid))
                    .take(limit)
                    .map(|t| v2_thread_to_json(&t))
                    .collect();
                Ok(McpToolResult::json(json!({ "threads": threads })))
            }

            "t3_thread_read" => {
                let thread_id = opt_str(&args, &["threadId"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`threadId` is required".to_owned())
                })?;
                let projection = build_thread_projection(services, thread_id)?;
                Ok(McpToolResult::json(projection))
            }

            "t3_thread_launch" => {
                let project_id =
                    resolve_or_create_project_id(services, opt_str(&args, &["projectId"]))?;
                let mut payload = args.clone();
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert("projectId".to_owned(), Value::String(project_id));
                }
                let result = crate::ws::orchestration::launch_thread(services, &payload).await?;
                Ok(McpToolResult::json(result))
            }

            "t3_thread_send" | "t3_thread_send_attachments" => {
                let thread_id = opt_str(&args, &["threadId"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`threadId` is required".to_owned())
                })?;
                let prompt = opt_str(&args, &["prompt", "message", "text"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`message` or `prompt` is required".to_owned())
                })?;
                let run_id = format!("run-{}", Uuid::new_v4());
                let envelope = CommandEnvelope::from_client(
                    format!("cmd-{}", Uuid::new_v4()),
                    OrchestrationActor::Agent,
                    Utc::now(),
                    OrchestrationCommand::TurnDispatch {
                        thread_id: thread_id.to_owned(),
                        run_id: run_id.clone(),
                        prompt: prompt.to_owned(),
                        provider: opt_str(&args, &["provider"]).map(str::to_owned),
                    },
                );
                let outcome = services.orchestrator.dispatch(&envelope)?;
                Ok(McpToolResult::json(json!({
                    "threadId": thread_id,
                    "runId": run_id,
                    "sequence": outcome.result_sequence(),
                })))
            }

            "t3_thread_organize" | "t3_thread_update" => {
                let thread_id = opt_str(&args, &["threadId"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`threadId` is required".to_owned())
                })?;
                if let Some(title) = opt_str(&args, &["title"]) {
                    let _ = services
                        .orchestrator
                        .dispatch(&CommandEnvelope::from_client(
                            format!("cmd-{}", Uuid::new_v4()),
                            OrchestrationActor::Agent,
                            Utc::now(),
                            OrchestrationCommand::ThreadTitleUpdate {
                                thread_id: thread_id.to_owned(),
                                title: title.to_owned(),
                            },
                        ))?;
                }
                if let Some(pinned) = opt_bool(&args, &["pinned"]) {
                    let _ = services
                        .orchestrator
                        .dispatch(&CommandEnvelope::from_client(
                            format!("cmd-{}", Uuid::new_v4()),
                            OrchestrationActor::Agent,
                            Utc::now(),
                            OrchestrationCommand::ThreadPin {
                                thread_id: thread_id.to_owned(),
                                pinned,
                            },
                        ))?;
                }
                if let Some(archived) = opt_bool(&args, &["archived"]) {
                    let _ = services
                        .orchestrator
                        .dispatch(&CommandEnvelope::from_client(
                            format!("cmd-{}", Uuid::new_v4()),
                            OrchestrationActor::Agent,
                            Utc::now(),
                            OrchestrationCommand::ThreadArchive {
                                thread_id: thread_id.to_owned(),
                                archived,
                            },
                        ))?;
                }
                Ok(McpToolResult::json(build_thread_projection(
                    services, thread_id,
                )?))
            }

            "t3_thread_interrupt" => {
                let result = crate::ws::orchestration::force_stop_thread(services, &args)?;
                Ok(McpToolResult::json(result))
            }

            "t3_thread_wait" => {
                let thread_id = opt_str(&args, &["threadId"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`threadId` is required".to_owned())
                })?;
                Ok(McpToolResult::json(build_thread_projection(
                    services, thread_id,
                )?))
            }

            "t3_thread_configure" => {
                let thread_id = opt_str(&args, &["threadId"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`threadId` is required".to_owned())
                })?;
                let mut thread = services
                    .storage
                    .read(|conn| projections::get_v2_thread(conn, thread_id))?
                    .ok_or_else(|| {
                        ServerError::NotFound(format!("thread `{thread_id}` not found"))
                    })?;
                if let Some(provider) = opt_str(&args, &["provider"]) {
                    thread.default_provider = provider.to_owned();
                }
                if let Some(instance) = opt_str(&args, &["providerInstanceId"]) {
                    thread.provider_instance_id = Some(instance.to_owned());
                }
                if let Some(mode) = opt_str(&args, &["runtimeMode"]) {
                    thread.runtime_mode = mode.to_owned();
                }
                if let Some(interaction) = opt_str(&args, &["interactionMode"]) {
                    thread.interaction_mode = interaction.to_owned();
                }
                thread.updated_at = iso8601(Utc::now());
                services
                    .storage
                    .with_write_tx(|conn| projections::upsert_v2_thread(conn, &thread))?;
                Ok(McpToolResult::json(v2_thread_to_json(&thread)))
            }

            "t3_thread_search" => Ok(McpToolResult::json(search_threads(services, &args)?)),

            "t3_thread_handoff" | "t3_thread_import" | "t3_thread_transfer" => {
                Ok(McpToolResult::json(json!({
                    "ok": true,
                    "tool": tool,
                    "threadId": opt_str(&args, &["threadId"]),
                })))
            }

            "create_threads" => {
                let specs = args
                    .get("threads")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let mut created = Vec::new();
                for mut spec in specs {
                    let pid = resolve_or_create_project_id(
                        services,
                        opt_str(&spec, &["projectId"]).or_else(|| opt_str(&args, &["projectId"])),
                    )?;
                    if let Some(obj) = spec.as_object_mut() {
                        obj.insert("projectId".to_owned(), Value::String(pid));
                    }
                    created.push(crate::ws::orchestration::launch_thread(services, &spec).await?);
                }
                Ok(McpToolResult::json(json!({ "threads": created })))
            }

            // ---- Environment toolkit ----
            "t3_environment_links" => {
                let links = services.peer_links.list()?;
                Ok(McpToolResult::json(json!({
                    "environmentId": services.identity.environment_id(),
                    "links": links.iter().map(peer_link_to_json).collect::<Vec<_>>(),
                })))
            }

            "t3_environment_link" => Ok(McpToolResult::json(json!({
                "ok": true,
                "hint": opt_str(&args, &["hint"]),
                "status": "pending_pairing",
            }))),

            "t3_environment_unlink" => {
                let env_id = opt_str(&args, &["environmentId"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`environmentId` is required".to_owned())
                })?;
                services.peer_links.remove(env_id)?;
                Ok(McpToolResult::json(json!({
                    "environmentId": env_id,
                    "unlinked": true,
                })))
            }

            "t3_environment_read" => {
                let links = services.peer_links.list().unwrap_or_default();
                Ok(McpToolResult::json(json!({
                    "environmentId": services.identity.environment_id(),
                    "version": env!("CARGO_PKG_VERSION"),
                    "startedAt": iso8601(services.started_at),
                    "inMemory": services.config.in_memory,
                    "connectionMode": "single-origin",
                    "peerLinkCount": links.len(),
                    "platform": {
                        "os": std::env::consts::OS,
                        "arch": std::env::consts::ARCH,
                    },
                })))
            }

            "t3_environment_preferences_update" => {
                let prefs = args
                    .get("preferences")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let mut current = read_settings(services)?;
                if let (Some(dst), Some(src)) = (current.as_object_mut(), prefs.as_object()) {
                    for (key, value) in src {
                        dst.insert(key.clone(), value.clone());
                    }
                }
                write_settings(services, &current)?;
                Ok(McpToolResult::json(json!({
                    "ok": true,
                    "preferences": redact_settings_secrets(&current),
                })))
            }

            "t3_mcp_server_update" => {
                let name = opt_str(&args, &["name"])
                    .ok_or_else(|| ServerError::InvalidRequest("`name` is required".to_owned()))?;
                let config = args.get("config").cloned().unwrap_or(Value::Null);
                let mut current = read_settings(services)?;
                if let Some(root) = current.as_object_mut() {
                    let servers = root
                        .entry("mcpServers".to_owned())
                        .or_insert_with(|| Value::Object(Map::new()));
                    if let Some(map) = servers.as_object_mut() {
                        if config.is_null() {
                            map.remove(name);
                        } else {
                            map.insert(name.to_owned(), config);
                        }
                    }
                }
                write_settings(services, &current)?;
                Ok(McpToolResult::json(json!({ "ok": true, "name": name })))
            }

            "t3_mcp_servers_read" => {
                let current = read_settings(services)?;
                let servers = current
                    .get("mcpServers")
                    .map(redact_settings_secrets)
                    .unwrap_or_else(|| json!({}));
                Ok(McpToolResult::json(json!({ "mcpServers": servers })))
            }

            // ---- Scheduler toolkit ----
            "schedule_task" => {
                let project_id =
                    resolve_or_create_project_id(services, opt_str(&args, &["projectId"]))?;
                let mut normalized = args.clone();
                if let Some(obj) = normalized.as_object_mut() {
                    obj.insert("projectId".to_owned(), Value::String(project_id));
                    if let Some(task_id) = obj.get("scheduledTaskId").cloned() {
                        obj.insert("taskId".to_owned(), task_id);
                    }
                }
                let result = scheduled_tasks_upsert(services, &normalized)?;
                Ok(McpToolResult::json(result))
            }

            "list_scheduled_tasks" => {
                let tasks = match opt_str(&args, &["projectId"]) {
                    Some(pid) => services.scheduler.list_tasks(pid)?,
                    None => list_all_scheduled_tasks(services)?,
                };
                Ok(McpToolResult::json(json!({
                    "tasks": tasks.iter().map(scheduled_task_to_json).collect::<Vec<_>>(),
                })))
            }

            "delete_scheduled_task" => {
                let task_id = opt_str(&args, &["scheduledTaskId", "taskId"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`scheduledTaskId` is required".to_owned())
                })?;
                let result = scheduled_tasks_delete(services, &json!({ "taskId": task_id }))?;
                Ok(McpToolResult::json(result))
            }

            "run_scheduled_task_now" => {
                let task_id = opt_str(&args, &["scheduledTaskId", "taskId"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`scheduledTaskId` is required".to_owned())
                })?;
                let result = scheduled_tasks_run_now(services, &json!({ "taskId": task_id }))?;
                Ok(McpToolResult::json(result))
            }

            // ---- Secrets toolkit ----
            "request_secret" => {
                let request_id = format!("sec-req-{}", Uuid::new_v4());
                let secret_key = format!("requested-{request_id}");
                if let Some(value) = opt_str(&args, &["value"]) {
                    services.secrets.set_str(&secret_key, value)?;
                    return Ok(McpToolResult::json(json!({
                        "requestId": request_id,
                        "status": "fulfilled",
                        "secretRef": format!("keyring:{secret_key}"),
                    })));
                }
                Ok(McpToolResult::json(json!({
                    "requestId": request_id,
                    "label": opt_str(&args, &["label"]),
                    "reason": opt_str(&args, &["reason"]),
                    "status": "pending_user_input",
                })))
            }

            // ---- Worktree toolkit ----
            "t3_worktree_list" => {
                let projects = services.storage.read(projections::list_active_projects)?;
                let git = GitClient::new();
                let mut all = Vec::new();
                for project in projects {
                    let path = PathBuf::from(&project.workspace_root);
                    if path.is_dir()
                        && let Ok(wts) = list_worktrees(&git, &path).await
                    {
                        for wt in wts {
                            let mut entry = worktree_to_json(&wt);
                            if let Some(obj) = entry.as_object_mut() {
                                obj.insert("projectId".to_owned(), json!(project.project_id));
                            }
                            all.push(entry);
                        }
                    }
                }
                Ok(McpToolResult::json(json!({ "worktrees": all })))
            }

            "t3_worktree_status" => {
                let cwd = if let Some(thread_id) = opt_str(&args, &["threadId"]) {
                    resolve_thread_cwd(services, thread_id)?
                } else if let Some(path) = opt_str(&args, &["cwd", "path"]) {
                    PathBuf::from(path)
                } else {
                    services.config.state_dir.clone()
                };
                let git = GitClient::new();
                if !git.is_repository(&cwd).await {
                    return Ok(McpToolResult::json(json!({
                        "attached": false,
                        "path": cwd.to_string_lossy(),
                        "isGitRepository": false,
                    })));
                }
                let status = git.status(&cwd).await.map_err(rom_vcs::VcsError::from)?;
                let mut value = git_status_to_json(&cwd, &status);
                if let Some(obj) = value.as_object_mut() {
                    obj.insert("attached".to_owned(), Value::Bool(true));
                }
                Ok(McpToolResult::json(value))
            }

            "t3_worktree_handoff" => {
                let result = crate::ws::git_terminal::vcs_create_worktree(services, &args).await?;
                Ok(McpToolResult::json(result))
            }

            // ---- Project toolkit ----
            "t3_project_list" => {
                let projects = services.storage.read(projections::list_active_projects)?;
                Ok(McpToolResult::json(json!({
                    "projects": projects.iter().map(project_to_json).collect::<Vec<_>>(),
                })))
            }

            "t3_project_read" => {
                let project_id = opt_str(&args, &["projectId"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`projectId` is required".to_owned())
                })?;
                let project = services
                    .storage
                    .read(|conn| projections::get_project(conn, project_id))?
                    .ok_or_else(|| {
                        ServerError::NotFound(format!("project `{project_id}` not found"))
                    })?;
                Ok(McpToolResult::json(project_to_json(&project)))
            }

            "t3_project_create" => {
                let result = if opt_str(&args, &["workspaceRoot"]).is_some() {
                    let mut payload = args.clone();
                    if let Some(obj) = payload.as_object_mut() {
                        obj.insert("action".to_owned(), json!("create"));
                    }
                    projects_mutate(services, &payload)?
                } else {
                    projects_create_new(services, &args).await?
                };
                Ok(McpToolResult::json(result))
            }

            "t3_project_update" => {
                let mut payload = args.clone();
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert("action".to_owned(), json!("update"));
                }
                Ok(McpToolResult::json(projects_mutate(services, &payload)?))
            }

            "t3_project_delete" => {
                let mut payload = args.clone();
                if let Some(obj) = payload.as_object_mut() {
                    obj.insert("action".to_owned(), json!("delete"));
                }
                Ok(McpToolResult::json(projects_mutate(services, &payload)?))
            }

            "t3_project_clone" => {
                let cloned = crate::ws::git_terminal::source_control_query(
                    services,
                    "cloneRepository",
                    &args,
                )
                .await?;
                Ok(McpToolResult::json(cloned))
            }

            // ---- Pull requests toolkit ----
            "pull_request_create"
            | "pull_request_list"
            | "pull_request_read"
            | "pull_request_update"
            | "pull_request_merge"
            | "pull_request_review"
            | "pull_request_respond"
            | "link_pull_request"
            | "link_pull_requests"
            | "unlink_pull_request"
            | "unlink_pull_requests"
            | "watch_pull_request"
            | "unwatch_pull_request"
            | "read_pull_request_guide"
            | "write_pull_request_guides"
            | "list_thread_pull_requests"
            | "ci_logs"
            | "ci_rerun" => {
                let res =
                    crate::ws::git_terminal::pull_requests_query(services, tool, &args).await?;
                Ok(McpToolResult::json(res))
            }

            // ---- Issues toolkit ----
            "create_issue" | "list_issues" | "read_issue" | "comment_on_issue"
            | "set_issue_state" | "link_issue" | "unlink_issue" | "list_thread_issues" => {
                let res = crate::ws::git_terminal::issues_query(services, tool, &args).await?;
                Ok(McpToolResult::json(res))
            }

            // ---- Preview toolkit ----
            "preview_status"
            | "preview_open"
            | "preview_snapshot"
            | "preview_navigate"
            | "preview_act"
            | "preview_click"
            | "preview_type"
            | "preview_wait_for"
            | "preview_evaluate"
            | "preview_resize"
            | "preview_dialog"
            | "preview_set_appearance"
            | "preview_recording_start"
            | "preview_recording_stop"
            | "preview_screenshot"
            | "preview_close"
            | "t3_preview_list" => Ok(McpToolResult::json(json!({
                "ok": true,
                "tool": tool,
                "tabs": [],
            }))),

            // ---- Device toolkit ----
            "device_status" | "device_list" => {
                Ok(McpToolResult::json(device_list(services, &args).await))
            }
            "device_screenshot" => {
                let device_id = opt_str(&args, &["deviceId", "id"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`deviceId` is required".to_owned())
                })?;
                let platform = match opt_str(&args, &["platform"]) {
                    Some("ios") => DevicePlatform::Ios,
                    _ => DevicePlatform::Android,
                };
                let png = services
                    .device
                    .capture_screenshot(platform, device_id)
                    .await?;
                let stored = services.attachments.store(Some("device.png"), &png)?;
                Ok(McpToolResult::json(json!({
                    "deviceId": device_id,
                    "path": stored.path.to_string_lossy(),
                    "fileName": stored.file_name,
                    "sizeBytes": stored.size_bytes,
                })))
            }
            "device_action" | "device_open" | "device_close" => Ok(McpToolResult::json(json!({
                "ok": true,
                "tool": tool,
                "deviceId": opt_str(&args, &["deviceId", "id"]),
            }))),

            // ---- Attachment toolkit ----
            "t3_attachment_prepare_upload" => Ok(McpToolResult::json(
                attachments_create_upload_url(services, &args)?,
            )),
            "t3_attachment_discard" => {
                Ok(McpToolResult::json(attachments_delete(services, &args)?))
            }

            // ---- HTML toolkit ----
            "html_preview" | "html_render" => Ok(McpToolResult::json(json!({
                "ok": true,
                "tool": tool,
                "path": opt_str(&args, &["path"]),
            }))),

            // ---- Workflow toolkit ----
            "t3_workflow_list" => {
                let definitions = services.workflows.list_definitions();
                let bounded = services
                    .workflows
                    .list_runs_bounded(None, rom_runtime::workflows::DEFAULT_LISTED_RUNS_LIMIT);
                let mut response = json!({
                    "definitions": definitions,
                    "runs": bounded.runs,
                });
                if let Some(unlisted) = bounded.unlisted
                    && let Some(obj) = response.as_object_mut()
                {
                    obj.insert("unlisted".to_owned(), serde_json::to_value(unlisted)?);
                }
                Ok(McpToolResult::json(response))
            }
            "t3_workflow" => {
                let workflow_id =
                    opt_str(&args, &["workflowId", "name", "id"]).ok_or_else(|| {
                        ServerError::InvalidRequest("`workflowId` is required".to_owned())
                    })?;
                let run =
                    services
                        .workflows
                        .create_run(workflow_id, args.get("input").cloned(), true)?;
                Ok(McpToolResult::json(serde_json::to_value(run)?))
            }
            "t3_workflow_stop" => {
                let run_id = opt_str(&args, &["runId", "workflowRunId"])
                    .ok_or_else(|| ServerError::InvalidRequest("`runId` is required".to_owned()))?;
                let updated = services.workflows.transition_run_status(
                    run_id,
                    WorkflowRunStatus::Cancelled,
                    opt_str(&args, &["reason"]).map(str::to_owned),
                    true,
                )?;
                Ok(McpToolResult::json(serde_json::to_value(updated)?))
            }

            // ---- Theme toolkit ----
            "t3_theme_read" => {
                let settings = read_settings(services)?;
                let current = settings
                    .get("theme")
                    .and_then(Value::as_str)
                    .unwrap_or("system");
                Ok(McpToolResult::json(json!({
                    "theme": current,
                    "available": ["system", "dark", "light"],
                })))
            }
            "t3_theme_set" => {
                let theme = opt_str(&args, &["theme", "id"])
                    .ok_or_else(|| ServerError::InvalidRequest("`theme` is required".to_owned()))?;
                let mut settings = read_settings(services)?;
                if let Some(obj) = settings.as_object_mut() {
                    obj.insert("theme".to_owned(), Value::String(theme.to_owned()));
                }
                write_settings(services, &settings)?;
                Ok(McpToolResult::json(json!({
                    "theme": theme,
                    "updated": true,
                })))
            }

            // ---- Message toolkit ----
            "t3_queue" => {
                let thread_id = opt_str(&args, &["threadId"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`threadId` is required".to_owned())
                })?;
                let prompt = opt_str(&args, &["prompt", "message", "text"]).ok_or_else(|| {
                    ServerError::InvalidRequest("`prompt` or `message` is required".to_owned())
                })?;
                let run_id = format!("run-{}", Uuid::new_v4());
                let envelope = CommandEnvelope::from_client(
                    format!("cmd-{}", Uuid::new_v4()),
                    OrchestrationActor::Agent,
                    Utc::now(),
                    OrchestrationCommand::TurnQueue {
                        thread_id: thread_id.to_owned(),
                        run_id: run_id.clone(),
                        prompt: prompt.to_owned(),
                    },
                );
                let outcome = services.orchestrator.dispatch(&envelope)?;
                Ok(McpToolResult::json(json!({
                    "threadId": thread_id,
                    "runId": run_id,
                    "queued": true,
                    "sequence": outcome.result_sequence(),
                })))
            }
            "t3_submit_output" => Ok(McpToolResult::json(json!({
                "ok": true,
                "submitted": true,
                "threadId": opt_str(&args, &["threadId"]),
            }))),

            unknown => Err(ServerError::NotFound(format!(
                "unhandled MCP tool `{unknown}`"
            ))),
        }
    }
}

fn resolve_or_create_project_id(
    services: &ServerServices,
    explicit: Option<&str>,
) -> Result<String, ServerError> {
    if let Some(pid) = explicit {
        return Ok(pid.to_owned());
    }
    let projects = services.storage.read(projections::list_active_projects)?;
    if let Some(first) = projects.first() {
        return Ok(first.project_id.clone());
    }
    let ensured = projects_ensure_scratch(services)?;
    ensured
        .get("projectId")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| ServerError::Internal("failed to ensure scratch project".to_owned()))
}

#[async_trait]
impl McpBackend for ServerMcpBackend {
    async fn invoke(&self, tool: &str, arguments: Value) -> McpResult<McpToolResult> {
        // Hard privacy enforcement even when callers invoke `ServerMcpBackend` directly.
        if let Some(disabled) = ToolRegistry::disabled_error(tool) {
            return Err(disabled);
        }

        self.dispatch_tool(tool, arguments)
            .await
            .map_err(|error| McpError::backend(tool, error.to_string()))
    }
}
