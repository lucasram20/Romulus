//! Live streaming handlers for all 34 streaming `WsRpcMethod`s with `Ack` pacing and `Interrupt`
//! cancellation.

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use rom_protocol::catalog::WsRpcMethod;
use rom_protocol::frames::{FromServerEncoded, RequestId};
use rom_runtime::auth::iso8601;
use rom_storage::stores::events::{self, EventQuery};
use rom_vcs::{CommitInput, GitClient, PushInput, VcsError};
use serde_json::{Value, json};
use tokio::sync::{Semaphore, broadcast, mpsc, watch};

use crate::error::{ServerError, ServerResult};
use crate::state::ServerState;
use crate::ws::git_terminal::{
    git_status_to_json, normalize_terminal_event, normalize_terminal_snapshot,
    open_or_attach_terminal, parse_terminal_id,
};
use crate::ws::orchestration::{
    build_shell_snapshot, build_thread_projection, live_event_to_json, opt_bool, opt_str, opt_u64,
    req_str, resolve_workspace_root, search_single_thread_items, stored_event_to_json,
};
use crate::ws::providers_runtime::{
    device_list, list_all_scheduled_tasks, pairing_link_summary_to_json, scheduled_task_to_json,
    server_get_config, server_get_host_resources, session_summary_to_json,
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
            if let Some(after) = opt_u64(&payload, &["afterSequence", "cursor"]) {
                let used_incremental = match services.orchestrator.stream().plan_shell_resume(after)
                {
                    Ok(rom_orchestrator::ShellResumePlan::Changes(window)) => {
                        for change in window.changes {
                            let chunk = json!({
                                "type": "shell.change",
                                "threadId": change.thread_id,
                                "sequence": change.sequence,
                                "throughSequence": window.through_sequence,
                                "kind": change.kind.as_str(),
                            });
                            if !emitter.send_chunk(chunk).await {
                                return Ok(());
                            }
                        }
                        true
                    }
                    _ => false,
                };
                if !used_incremental {
                    let replayed = services.storage.read(|conn| {
                        events::replay(conn, &EventQuery::after(after as i64).with_limit(200))
                    })?;
                    for event in replayed {
                        if !emitter.send_chunk(stored_event_to_json(&event)).await {
                            return Ok(());
                        }
                    }
                }
            } else {
                let snapshot = build_shell_snapshot(services, false)?;
                if !emitter.send_chunk(snapshot).await {
                    return Ok(());
                }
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
                        if !emitter.send_chunk(live_event_to_json(&event)).await {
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
            if let Some(after) = opt_u64(&payload, &["afterSequence", "cursor"]) {
                let replayed = services.storage.read(|conn| {
                    events::replay(
                        conn,
                        &EventQuery::after(after as i64)
                            .thread(&thread_id)
                            .with_limit(200),
                    )
                })?;
                for event in replayed {
                    if !emitter.send_chunk(stored_event_to_json(&event)).await {
                        return Ok(());
                    }
                }
            } else {
                let mut projection = build_thread_projection(services, &thread_id)?;
                if let Some(obj) = projection.as_object_mut() {
                    obj.insert("type".to_owned(), Value::String("snapshot".to_owned()));
                }
                if !emitter.send_chunk(projection).await {
                    return Ok(());
                }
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
                        if !emitter.send_chunk(live_event_to_json(&event)).await {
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
                .map(|snap| normalize_terminal_snapshot(&snap))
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
            let guest_shares: Vec<Value> = services
                .guest_shares
                .iter()
                .map(|entry| {
                    let s = entry.value();
                    json!({
                        "shareId": s.share_id,
                        "threadId": s.thread_id,
                        "generation": s.generation,
                        "hostname": s.hostname,
                        "status": s.status.as_str(),
                    })
                })
                .collect();
            if emitter
                .send_chunk(json!({
                    "type": "snapshot",
                    "sessions": sessions,
                    "pairingLinks": pairing_links,
                    "guestShares": guest_shares,
                }))
                .await
            {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::SubscribeServerConfig => {
            let config = server_get_config(services).await?;
            if emitter
                .send_chunk(json!({
                    "type": "snapshot",
                    "config": config,
                }))
                .await
            {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::SubscribeServerLifecycle => {
            if emitter
                .send_chunk(json!({
                    "type": "ready",
                    "environmentId": services.identity.environment_id(),
                    "version": env!("CARGO_PKG_VERSION"),
                    "startedAt": iso8601(services.started_at),
                }))
                .await
            {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::SubscribeResourceTelemetry => {
            let initial = server_get_host_resources(services);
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
                        let sample = server_get_host_resources(services);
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
                git_status_to_json(&cwd, &status)
            } else {
                json!({
                    "cwd": cwd.to_string_lossy(),
                    "isGitRepository": false,
                    "branch": Value::Null,
                    "isDirty": false,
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
                json!({
                    "cwd": cwd.to_string_lossy(),
                    "isGitRepository": true,
                    "branch": status.branch,
                    "upstream": status.upstream,
                    "ahead": status.ahead,
                    "behind": status.behind,
                    "headSha": status.head_sha,
                })
            } else {
                json!({
                    "cwd": cwd.to_string_lossy(),
                    "isGitRepository": false,
                    "branch": Value::Null,
                })
            };
            if emitter.send_chunk(chunk).await {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::SubscribeDeviceState => {
            let state_chunk = device_list(services, &payload).await;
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
                "type": "snapshot",
                "tasks": tasks.iter().map(scheduled_task_to_json).collect::<Vec<_>>(),
            });
            if emitter.send_chunk(chunk).await {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::WorkflowsSubscribe => {
            let definitions = services.workflows.list_definitions();
            let bounded = services.workflows.list_runs_bounded(
                opt_str(&payload, &["workflowId"]),
                rom_runtime::workflows::DEFAULT_LISTED_RUNS_LIMIT,
            );
            let mut snapshot = json!({
                "type": "snapshot",
                "definitions": definitions,
                "runs": bounded.runs,
            });
            if let Some(unlisted) = bounded.unlisted
                && let Some(obj) = snapshot.as_object_mut()
            {
                obj.insert("unlisted".to_owned(), serde_json::to_value(unlisted)?);
            }
            if emitter.send_chunk(snapshot).await {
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
                    "total": runs.len(),
                    "running": running,
                    "pending": pending,
                }))
                .await
            {
                emitter.wait_cancelled().await;
            }
            Ok(())
        }

        WsRpcMethod::GitRunStackedAction => {
            let cwd = resolve_workspace_root(services, &payload)?;
            let action = opt_str(&payload, &["action"]).unwrap_or("commit");
            let git = GitClient::new();
            let _ = emitter
                .send_chunk(json!({
                    "type": "progress",
                    "step": "stage",
                    "action": action,
                }))
                .await;

            if matches!(action, "commit" | "commit_push" | "commit_push_pr") {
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
                let _ = emitter
                    .send_chunk(json!({
                        "type": "progress",
                        "step": "commit",
                        "created": outcome.created,
                        "sha": outcome.sha,
                        "summary": outcome.summary,
                    }))
                    .await;
            }

            if matches!(action, "push" | "commit_push" | "commit_push_pr") {
                let output = git
                    .push(
                        &cwd,
                        &PushInput {
                            remote: opt_str(&payload, &["remote"]).map(str::to_owned),
                            branch: opt_str(&payload, &["branch"]).map(str::to_owned),
                            set_upstream: opt_bool(&payload, &["setUpstream"]).unwrap_or(true),
                            force_with_lease: opt_bool(&payload, &["forceWithLease"])
                                .unwrap_or(false),
                            tags: false,
                        },
                    )
                    .await
                    .map_err(VcsError::from)?;
                let _ = emitter
                    .send_chunk(json!({
                        "type": "progress",
                        "step": "push",
                        "stdout": output.stdout,
                        "stderr": output.stderr,
                    }))
                    .await;
            }

            let _ = emitter
                .send_chunk(json!({
                    "type": "completed",
                    "action": action,
                    "ok": true,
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

        WsRpcMethod::OrchestrationSubscribeCommandOutput
        | WsRpcMethod::OrchestrationSubscribePromptSuggestion
        | WsRpcMethod::PeerLinksSubscribeThread
        | WsRpcMethod::ProviderAuthSubscribe
        | WsRpcMethod::ProviderChatgptHandoffSubscribe
        | WsRpcMethod::ProviderInstallSubscribe
        | WsRpcMethod::PullRequestsSubscribeLinkedThreadRefreshes
        | WsRpcMethod::PullRequestsSubscribeRefreshes
        | WsRpcMethod::SubscribeDiscoveredLocalServers
        | WsRpcMethod::SubscribeHtmlPreviewTheme
        | WsRpcMethod::SubscribePreviewEvents
        | WsRpcMethod::SubscribeProjectClones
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
