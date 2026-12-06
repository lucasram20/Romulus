//! Live streaming handlers for all 34 streaming `WsRpcMethod`s with `Ack` pacing and `Interrupt`
//! cancellation.

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use rom_protocol::catalog::WsRpcMethod;
use rom_protocol::frames::{FromServerEncoded, RequestId};
use rom_runtime::auth::iso8601;
use rom_vcs::{CommitInput, GitClient, PushInput, VcsError};
use serde_json::{Value, json};
use tokio::sync::{Semaphore, broadcast, mpsc, watch};

use crate::error::{ServerError, ServerResult};
use crate::state::ServerState;
use crate::ws::git_terminal::{
    normalize_terminal_event, normalize_terminal_snapshot, normalize_terminal_summary,
    open_or_attach_terminal, parse_terminal_id, working_tree_files_json,
};
use crate::ws::orchestration::{
    build_shell_snapshot, build_thread_projection_with_sequence, live_event_to_shell_stream_item,
    opt_bool, opt_str, req_str, resolve_workspace_root, search_single_thread_items,
};
use crate::ws::providers_runtime::{
    home_roots_for_services, list_all_scheduled_tasks, pairing_link_summary_to_json,
    scheduled_task_to_json, server_get_config, server_get_resource_telemetry_snapshot,
    session_summary_to_json,
};

/// Default unacknowledged chunk window per stream before applying backpressure.
pub(crate) const STREAM_ACK_WINDOW: usize = 64;

/// Coordinates chunk emission, `Ack` backpressure, and `Interrupt` cancellation for one stream.
pub(crate) struct StreamEmitter {
    request_id: RequestId,
    out_tx: mpsc::Sender<FromServerEncoded>,
    ack_permits: Arc<Semaphore>,
    cancel_rx: watch::Receiver<bool>,
}

impl StreamEmitter {
    pub(crate) fn new(
        request_id: RequestId,
        out_tx: mpsc::Sender<FromServerEncoded>,
        ack_permits: Arc<Semaphore>,
        cancel_rx: watch::Receiver<bool>,
    ) -> Self {
        Self {
            request_id,
            out_tx,
            ack_permits,
            cancel_rx,
        }
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        *self.cancel_rx.borrow()
    }

    pub(crate) fn cancel_handle(&self) -> watch::Receiver<bool> {
        self.cancel_rx.clone()
    }

    pub(crate) async fn send_chunk(&mut self, value: Value) -> bool {
        let permit = loop {
            if self.is_cancelled() {
                return false;
            }
            tokio::select! {
                biased;
                changed = self.cancel_rx.changed() => {
                    if changed.is_err() || *self.cancel_rx.borrow() {
                        return false;
                    }
                }
                acquired = self.ack_permits.acquire() => {
                    match acquired {
                        Ok(permit) => break permit,
                        Err(_) => return false,
                    }
                }
            }
        };
        permit.forget();
        let frame = FromServerEncoded::Chunk {
            request_id: self.request_id.clone(),
            values: vec![value],
        };
        self.out_tx.send(frame).await.is_ok()
    }

    pub(crate) async fn wait_cancelled(&mut self) {
        wait_for_cancel(&mut self.cancel_rx).await;
    }
}

async fn wait_for_cancel(cancel_rx: &mut watch::Receiver<bool>) {
    if *cancel_rx.borrow() {
        return;
    }
    while cancel_rx.changed().await.is_ok() {
        if *cancel_rx.borrow() {
            return;
        }
    }
}

/// Runs one streaming `WsRpcMethod` until completion or cancellation.
pub(crate) async fn run_stream(
    state: ServerState,
    method: WsRpcMethod,
    payload: Value,
    mut emitter: StreamEmitter,
) -> ServerResult<()> {
    let services = state.services();
    match method {
        WsRpcMethod::OrchestrationSubscribeShell => {
            let mut subscriber = services.orchestrator.subscribe();
            let snapshot = build_shell_snapshot(services, false)?;
            if !emitter
                .send_chunk(json!({
                    "kind": "snapshot",
                    "snapshot": snapshot,
                }))
                .await
            {
                return Ok(());
            }
            if !emitter
                .send_chunk(json!({
                    "kind": "synchronized",
                }))
                .await
            {
                return Ok(());
            }

            let mut cancel = emitter.cancel_handle();
            loop {
                tokio::select! {
                    biased;
                    () = wait_for_cancel(&mut cancel) => break,
                    next = subscriber.recv() => {
                        let Some(event) = next else {
                            break;
                        };
                        if let Some(item) = live_event_to_shell_stream_item(services, &event)
                            && !emitter.send_chunk(item).await
                        {
                            break;
                        }
                    }
                }
            }
            Ok(())
        }

        WsRpcMethod::OrchestrationSubscribeThread => {
            let thread_id = req_str(&payload, &["threadId"], "threadId")?.to_owned();
            let mut subscriber = services.orchestrator.subscribe();
            let (seq, projection) = build_thread_projection_with_sequence(services, &thread_id)?;
            if !emitter
                .send_chunk(json!({
                    "kind": "snapshot",
                    "snapshotSequence": seq,
                    "projection": projection,
                }))
                .await
            {
                return Ok(());
            }
            if !emitter.send_chunk(json!({ "kind": "synchronized" })).await {
                return Ok(());
            }

            let mut cancel = emitter.cancel_handle();
            loop {
                tokio::select! {
                    biased;
                    () = wait_for_cancel(&mut cancel) => break,
                    next = subscriber.recv() => {
                        let Some(event) = next else {
                            break;
                        };
                        if event.thread_id != thread_id {
                            continue;
                        }
                        let event_seq = i64::try_from(event.sequence).unwrap_or(i64::MAX);
                        if let Ok((next_seq, next_projection)) =
                            build_thread_projection_with_sequence(services, &thread_id)
                            && !emitter
                                .send_chunk(json!({
                                    "kind": "snapshot",
                                    "snapshotSequence": next_seq.max(event_seq),
                                    "projection": next_projection,
                                }))
                                .await
                        {
                            break;
                        }
                    }
                }
            }
            Ok(())
        }

        WsRpcMethod::TerminalAttach => {
            let opened = open_or_attach_terminal(services, &payload)?;
            let id = parse_terminal_id(&payload)?;
            let (snapshot, mut rx) = services.terminals.subscribe(&id)?;
            let mut seq = snapshot.sequence.max(opened.sequence);
            let init_chunk = json!({
                "type": "snapshot",
                "threadId": id.thread_id,
                "terminalId": id.terminal_id,
                "sequence": seq,
                "snapshot": normalize_terminal_snapshot(&snapshot),
            });
            if !emitter.send_chunk(init_chunk).await {
                return Ok(());
            }
            stream_terminal_events(&id, &mut seq, &mut rx, &mut emitter).await;
            Ok(())
        }

        WsRpcMethod::TerminalObserve => {
            let id = parse_terminal_id(&payload)?;
            let (snapshot, mut rx) = services.terminals.subscribe(&id)?;
            let mut seq = snapshot.sequence;
            let init_chunk = json!({
                "type": "snapshot",
                "threadId": id.thread_id,
                "terminalId": id.terminal_id,
                "sequence": seq,
                "snapshot": normalize_terminal_snapshot(&snapshot),
            });
            if !emitter.send_chunk(init_chunk).await {
                return Ok(());
            }
            stream_terminal_events(&id, &mut seq, &mut rx, &mut emitter).await;
            Ok(())
        }

        WsRpcMethod::SubscribeTerminalMetadata => {
            let thread_filter = opt_str(&payload, &["threadId"]).map(str::to_owned);
            let terminals: Vec<Value> = services
                .terminals
                .ids()
                .into_iter()
                .filter(|id| thread_filter.as_deref().is_none_or(|t| id.thread_id == t))
                .filter_map(|id| services.terminals.snapshot(&id).ok())
                .map(|snap| normalize_terminal_summary(&snap))
                .collect();
            if emitter
                .send_chunk(json!({
                    "type": "snapshot",
                    "terminals": terminals,
                }))
                .await
            {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::SubscribeAuthAccess => {
            let now = Utc::now();
            let sessions: Vec<Value> = services
                .auth
                .list_sessions(now)?
                .iter()
                .map(session_summary_to_json)
                .collect();
            let pairing_links: Vec<Value> = services
                .auth
                .list_pairing_links()?
                .iter()
                .map(pairing_link_summary_to_json)
                .collect();
            if emitter
                .send_chunk(json!({
                    "version": 1,
                    "revision": 1,
                    "type": "snapshot",
                    "payload": {
                        "pairingLinks": pairing_links,
                        "clientSessions": sessions,
                        "connectDevices": [],
                    },
                }))
                .await
            {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::SubscribeServerConfig => {
            let mut rx = services.config_events.subscribe();
            let config = server_get_config(services).await?;
            if !emitter
                .send_chunk(json!({
                    "version": 1,
                    "type": "snapshot",
                    "config": config,
                }))
                .await
            {
                return Ok(());
            }
            loop {
                tokio::select! {
                    () = emitter.wait_cancelled() => break,
                    event = rx.recv() => {
                        match event {
                            Ok(chunk) => {
                                if !emitter.send_chunk(chunk).await {
                                    break;
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                if let Ok(fresh) = server_get_config(services).await
                                    && !emitter.send_chunk(json!({
                                        "version": 1,
                                        "type": "snapshot",
                                        "config": fresh,
                                    })).await
                                {
                                    break;
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        }
                    }
                }
            }
            Ok(())
        }

        WsRpcMethod::SubscribeServerLifecycle => {
            let environment = crate::http::endpoints::build_environment_descriptor(services);
            let cwd = std::env::current_dir()
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
                .filter(|p| !p.trim().is_empty())
                .unwrap_or_else(|| {
                    let fallback = services.config.state_dir.to_string_lossy().into_owned();
                    if fallback.trim().is_empty() {
                        ".".to_owned()
                    } else {
                        fallback
                    }
                });
            let project_name = std::path::Path::new(&cwd)
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or("Romulus")
                .to_owned();
            if !emitter
                .send_chunk(json!({
                    "version": 1,
                    "sequence": 1,
                    "type": "welcome",
                    "payload": {
                        "environment": &environment,
                        "cwd": cwd,
                        "projectName": project_name,
                        "bootstrapStatus": "complete",
                    },
                }))
                .await
            {
                return Ok(());
            }
            if emitter
                .send_chunk(json!({
                    "version": 1,
                    "sequence": 2,
                    "type": "ready",
                    "payload": {
                        "at": iso8601(services.started_at),
                        "environment": &environment,
                    },
                }))
                .await
            {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::SubscribeResourceTelemetry => {
            let initial = server_get_resource_telemetry_snapshot(services);
            if !emitter.send_chunk(initial).await {
                return Ok(());
            }
            let mut cancel = emitter.cancel_handle();
            let mut interval = tokio::time::interval(Duration::from_secs(5));
            interval.tick().await;
            loop {
                tokio::select! {
                    biased;
                    () = wait_for_cancel(&mut cancel) => break,
                    _ = interval.tick() => {
                        let sample = server_get_resource_telemetry_snapshot(services);
                        if !emitter.send_chunk(sample).await {
                            break;
                        }
                    }
                }
            }
            Ok(())
        }

        WsRpcMethod::SubscribeVcsStatus => {
            let cwd = resolve_workspace_root(services, &payload)?;
            let git = GitClient::new();
            let chunk = if git.is_repository(&cwd).await {
                let status = git.status(&cwd).await.map_err(VcsError::from)?;
                let has_upstream = status.upstream.is_some();
                let ref_name = status
                    .branch
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned);
                let is_default_ref = matches!(ref_name.as_deref(), Some("main" | "master"));
                let working_tree_files = working_tree_files_json(&status);
                json!({
                    "_tag": "snapshot",
                    "local": {
                        "isRepo": true,
                        "hasPrimaryRemote": has_upstream,
                        "isDefaultRef": is_default_ref,
                        "refName": ref_name,
                        "hasWorkingTreeChanges": status.is_dirty,
                        "workingTree": {
                            "rootPath": cwd.to_string_lossy(),
                            "files": working_tree_files,
                            "insertions": 0,
                            "deletions": 0,
                        },
                    },
                    "remote": {
                        "hasUpstream": has_upstream,
                        "aheadCount": status.ahead,
                        "behindCount": status.behind,
                        "pr": Value::Null,
                    },
                })
            } else {
                json!({
                    "_tag": "snapshot",
                    "local": {
                        "isRepo": false,
                        "hasPrimaryRemote": false,
                        "isDefaultRef": false,
                        "refName": Value::Null,
                        "hasWorkingTreeChanges": false,
                        "workingTree": {
                            "files": [],
                            "insertions": 0,
                            "deletions": 0,
                        },
                    },
                    "remote": Value::Null,
                })
            };
            if emitter.send_chunk(chunk).await {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::SubscribeVcsBranch => {
            let cwd = resolve_workspace_root(services, &payload)?;
            let git = GitClient::new();
            let chunk = if git.is_repository(&cwd).await {
                let status = git.status(&cwd).await.map_err(VcsError::from)?;
                let ref_name = status
                    .branch
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned);
                json!({
                    "refName": ref_name,
                    "isRepo": true,
                })
            } else {
                json!({
                    "refName": Value::Null,
                    "isRepo": false,
                })
            };
            if emitter.send_chunk(chunk).await {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::SubscribeDeviceState => {
            let state_chunk = json!({
                "hostStatus": "idle",
                "hostStatuses": {},
                "hosts": [],
                "devices": [],
                "sessions": [],
                "onboardingCompleted": false,
                "agentAccessEnabled": false,
                "hubBasePath": "",
                "revision": 1,
            });
            if emitter.send_chunk(state_chunk).await {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::ScheduledTasksSubscribe => {
            let project_filter = opt_str(&payload, &["projectId"]);
            let tasks = match project_filter {
                Some(project_id) => services.scheduler.list_tasks(project_id)?,
                None => list_all_scheduled_tasks(services)?,
            };
            let chunk = json!({
                "tasks": tasks.iter().map(scheduled_task_to_json).collect::<Vec<_>>(),
            });
            if emitter.send_chunk(chunk).await {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::WorkflowsSubscribe => {
            let chunk = json!({
                "workflows": [],
                "runs": [],
                "questions": [],
            });
            if emitter.send_chunk(chunk).await {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::WorkflowsCounts => {
            let runs = services.workflows.list_runs(None);
            let running = runs
                .iter()
                .filter(|r| matches!(r.status, rom_runtime::workflows::WorkflowRunStatus::Running))
                .count();
            let pending = runs
                .iter()
                .filter(|r| matches!(r.status, rom_runtime::workflows::WorkflowRunStatus::Pending))
                .count();
            if emitter
                .send_chunk(json!({
                    "needsYou": pending,
                    "active": running + pending,
                    "total": runs.len(),
                }))
                .await
            {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::GitRunStackedAction => {
            let cwd = resolve_workspace_root(services, &payload)?;
            let cwd_str = cwd.to_string_lossy().into_owned();
            let action = opt_str(&payload, &["action"]).unwrap_or("commit");
            let action_id = opt_str(&payload, &["actionId"])
                .map_or_else(|| format!("act-{}", uuid::Uuid::new_v4()), str::to_owned);
            let git = GitClient::new();
            let wants_commit = matches!(action, "commit" | "commit_push" | "commit_push_pr");
            let wants_push = matches!(action, "push" | "commit_push" | "commit_push_pr");
            let mut phases = Vec::new();
            if wants_commit {
                phases.push("commit");
            }
            if wants_push {
                phases.push("push");
            }
            let _ = emitter
                .send_chunk(json!({
                    "actionId": &action_id,
                    "cwd": &cwd_str,
                    "action": action,
                    "kind": "action_started",
                    "phases": phases,
                }))
                .await;

            let mut commit_result = json!({ "status": "skipped_not_requested" });
            if wants_commit {
                let _ = emitter
                    .send_chunk(json!({
                        "actionId": &action_id,
                        "cwd": &cwd_str,
                        "action": action,
                        "kind": "phase_started",
                        "phase": "commit",
                        "label": "Committing changes",
                    }))
                    .await;
                git.stage_all(&cwd).await.map_err(VcsError::from)?;
                let message = opt_str(&payload, &["commitMessage", "message"])
                    .unwrap_or("chore: workspace changes")
                    .to_owned();
                let outcome = git
                    .commit(
                        &cwd,
                        &CommitInput {
                            message,
                            allow_empty: opt_bool(&payload, &["allowEmpty"]).unwrap_or(false),
                            amend: opt_bool(&payload, &["amend"]).unwrap_or(false),
                            no_verify: opt_bool(&payload, &["noVerify"]).unwrap_or(false),
                            author: None,
                        },
                    )
                    .await
                    .map_err(VcsError::from)?;
                if outcome.created {
                    let mut obj = serde_json::Map::new();
                    obj.insert("status".to_owned(), Value::String("created".to_owned()));
                    if let Some(sha) = outcome.sha.filter(|s| !s.trim().is_empty()) {
                        obj.insert("commitSha".to_owned(), Value::String(sha));
                    }
                    if !outcome.summary.trim().is_empty() {
                        obj.insert("subject".to_owned(), Value::String(outcome.summary));
                    }
                    commit_result = Value::Object(obj);
                } else {
                    commit_result = json!({ "status": "skipped_no_changes" });
                }
            }

            let mut push_result = json!({ "status": "skipped_not_requested" });
            if wants_push {
                let _ = emitter
                    .send_chunk(json!({
                        "actionId": &action_id,
                        "cwd": &cwd_str,
                        "action": action,
                        "kind": "phase_started",
                        "phase": "push",
                        "label": "Pushing changes",
                    }))
                    .await;
                let set_upstream = opt_bool(&payload, &["setUpstream"]).unwrap_or(true);
                let _output = git
                    .push(
                        &cwd,
                        &PushInput {
                            remote: opt_str(&payload, &["remote"]).map(str::to_owned),
                            branch: opt_str(&payload, &["branch"]).map(str::to_owned),
                            set_upstream,
                            force_with_lease: opt_bool(&payload, &["forceWithLease"])
                                .unwrap_or(false),
                            tags: false,
                        },
                    )
                    .await
                    .map_err(VcsError::from)?;
                let status = git.status(&cwd).await.ok();
                let mut obj = serde_json::Map::new();
                obj.insert("status".to_owned(), Value::String("pushed".to_owned()));
                if let Some(branch) = status
                    .as_ref()
                    .and_then(|s| s.branch.as_deref())
                    .filter(|s| !s.trim().is_empty())
                {
                    obj.insert("branch".to_owned(), Value::String(branch.to_owned()));
                }
                if let Some(upstream) = status
                    .as_ref()
                    .and_then(|s| s.upstream.as_deref())
                    .filter(|s| !s.trim().is_empty())
                {
                    obj.insert(
                        "upstreamBranch".to_owned(),
                        Value::String(upstream.to_owned()),
                    );
                }
                obj.insert("setUpstream".to_owned(), Value::Bool(set_upstream));
                push_result = Value::Object(obj);
            }

            let toast_title = if wants_commit && wants_push {
                "Committed and pushed changes"
            } else if wants_push {
                "Pushed changes"
            } else {
                "Committed changes"
            };
            let _ = emitter
                .send_chunk(json!({
                    "actionId": &action_id,
                    "cwd": &cwd_str,
                    "action": action,
                    "kind": "action_finished",
                    "result": {
                        "action": action,
                        "branch": { "status": "skipped_not_requested" },
                        "commit": commit_result,
                        "push": push_result,
                        "pr": { "status": "skipped_not_requested" },
                        "toast": {
                            "title": toast_title,
                            "cta": { "kind": "none" },
                        },
                    },
                }))
                .await;
            Ok(())
        }

        WsRpcMethod::OrchestrationSearchThreadStream => {
            let thread_id = req_str(&payload, &["threadId"], "threadId")?;
            let query = opt_str(&payload, &["query", "q"]).unwrap_or_default();
            let matches = search_single_thread_items(services, thread_id, query)?;
            for item in matches {
                if !emitter.send_chunk(item).await {
                    return Ok(());
                }
            }
            Ok(())
        }

        WsRpcMethod::ServerGetDatabaseStorage => {
            let (page_count, page_size, freelist_count) = services.storage.read(|conn| {
                let page_count: i64 = conn
                    .query_row("PRAGMA page_count", [], |row| row.get(0))
                    .unwrap_or(0);
                let page_size: i64 = conn
                    .query_row("PRAGMA page_size", [], |row| row.get(0))
                    .unwrap_or(4096);
                let freelist_count: i64 = conn
                    .query_row("PRAGMA freelist_count", [], |row| row.get(0))
                    .unwrap_or(0);
                Ok((page_count, page_size, freelist_count))
            })?;
            let total_bytes = page_count.saturating_mul(page_size);
            let reclaimable_bytes = freelist_count.saturating_mul(page_size);
            let _ = emitter
                .send_chunk(json!({
                    "type": "report",
                    "inMemory": services.storage.is_in_memory(),
                    "path": services.storage.path().map(|p| p.to_string_lossy().into_owned()),
                    "pageCount": page_count,
                    "pageSize": page_size,
                    "freelistCount": freelist_count,
                    "totalBytes": total_bytes,
                    "reclaimableBytes": reclaimable_bytes,
                }))
                .await;
            Ok(())
        }

        WsRpcMethod::ServerGetStorageCleanupReport => {
            let attachments_bytes = directory_size_bytes(services.attachments.attachments_dir());
            let trace_bytes =
                std::fs::metadata(services.traces.path()).map_or(0, |meta| meta.len());
            let _ = emitter
                .send_chunk(json!({
                    "type": "report",
                    "stateDir": services.config.state_dir.to_string_lossy(),
                    "attachmentsBytes": attachments_bytes,
                    "traceBytes": trace_bytes,
                }))
                .await;
            Ok(())
        }

        WsRpcMethod::CloudInstallRelayClient => {
            let _ = emitter
                .send_chunk(json!({
                    "type": "status",
                    "installed": false,
                    "reason": "cloud relay installer is not bundled in local-only server builds",
                }))
                .await;
            Ok(())
        }

        WsRpcMethod::ServerUpdateServerWithProgress => {
            let _ = emitter
                .send_chunk(json!({
                    "type": "status",
                    "upToDate": true,
                    "version": env!("CARGO_PKG_VERSION"),
                }))
                .await;
            Ok(())
        }

        WsRpcMethod::SubscribeProjectClones => {
            if emitter.send_chunk(json!([])).await {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::ProviderAuthSubscribe => {
            let instance_id = opt_str(&payload, &["instanceId", "providerInstanceId", "provider"])
                .unwrap_or("antigravity");
            if emitter
                .send_chunk(json!({
                    "instanceId": instance_id,
                    "phase": "idle",
                    "flowId": Value::Null,
                    "authorizationUrl": Value::Null,
                    "expiresAt": Value::Null,
                    "message": Value::Null,
                }))
                .await
            {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::ProviderInstallSubscribe => {
            let instance_id = opt_str(&payload, &["instanceId", "providerInstanceId", "provider"])
                .unwrap_or("antigravity");
            let driver = if instance_id.starts_with("acpRegistry") {
                "acpRegistry"
            } else if instance_id.starts_with("acpLocal") {
                "acpLocal"
            } else if instance_id.starts_with("claude") {
                "claudeAgent"
            } else if instance_id.starts_with("codex") {
                "codex"
            } else if instance_id.starts_with("cursor") {
                "cursor"
            } else if instance_id.starts_with("opencode") {
                "opencode"
            } else if instance_id.starts_with("kiro") {
                "kiro"
            } else if instance_id.starts_with("pi") {
                "pi"
            } else if instance_id.starts_with("muse") {
                "muse"
            } else if instance_id.starts_with("fx") {
                "fx"
            } else {
                "antigravity"
            };
            let home_roots = home_roots_for_services(services);
            let managed_path = if driver == "antigravity" {
                rom_providers::drivers::process::resolve_managed_antigravity_binary_in(&home_roots)
            } else {
                None
            };
            let installed_version = if managed_path.is_some() {
                home_roots
                    .iter()
                    .find_map(|root| {
                        let raw = std::fs::read_to_string(
                            root.join("caches").join(format!("{instance_id}.json")),
                        )
                        .ok()?;
                        serde_json::from_str::<Value>(&raw)
                            .ok()?
                            .get("version")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                    })
                    .or_else(|| Some("installed".to_owned()))
            } else {
                None
            };
            let mut state = json!({
                "driver": driver,
                "operationId": Value::Null,
                "phase": "idle",
                "downloadedBytes": 0,
                "totalBytes": Value::Null,
                "version": installed_version,
                "installedVersion": installed_version,
                "canRemove": managed_path.is_some(),
                "message": Value::Null,
            });
            if let Some(path) = managed_path
                && let Some(obj) = state.as_object_mut()
            {
                obj.insert(
                    "executablePath".to_owned(),
                    Value::String(path.to_string_lossy().into_owned()),
                );
                obj.insert("source".to_owned(), Value::String("managed".to_owned()));
            }
            if emitter.send_chunk(state).await {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::OrchestrationSubscribeCommandOutput
        | WsRpcMethod::OrchestrationSubscribePromptSuggestion
        | WsRpcMethod::PeerLinksSubscribeThread
        | WsRpcMethod::ProviderChatgptHandoffSubscribe
        | WsRpcMethod::PullRequestsSubscribeLinkedThreadRefreshes
        | WsRpcMethod::PullRequestsSubscribeRefreshes
        | WsRpcMethod::SubscribeDiscoveredLocalServers
        | WsRpcMethod::SubscribeHtmlPreviewTheme
        | WsRpcMethod::SubscribePreviewEvents
        | WsRpcMethod::SubscribeWorktreeSetup => {
            if emitter
                .send_chunk(json!({
                    "type": "snapshot",
                    "method": method.as_tag(),
                    "items": [],
                    "updatedAt": iso8601(Utc::now()),
                }))
                .await
            {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        non_stream => Err(ServerError::InvalidRequest(format!(
            "`{}` is a unary RPC method, not a stream",
            non_stream.as_tag()
        ))),
    }
}

async fn stream_terminal_events(
    id: &rom_terminal::TerminalId,
    seq: &mut u64,
    rx: &mut broadcast::Receiver<rom_terminal::TerminalEvent>,
    emitter: &mut StreamEmitter,
) {
    let mut cancel = emitter.cancel_handle();
    loop {
        tokio::select! {
            biased;
            () = wait_for_cancel(&mut cancel) => break,
            recv = rx.recv() => {
                match recv {
                    Ok(event) => {
                        *seq = seq.saturating_add(1);
                        let wire = normalize_terminal_event(id, *seq, &event);
                        let is_exited = matches!(event, rom_terminal::TerminalEvent::Exited { .. });
                        if !emitter.send_chunk(wire).await || is_exited {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

fn directory_size_bytes(path: &std::path::Path) -> u64 {
    let Ok(read_dir) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut total: u64 = 0;
    for entry in read_dir.flatten() {
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            } else if meta.is_dir() {
                total = total.saturating_add(directory_size_bytes(&entry.path()));
            }
        }
    }
    total
}
