//! Terminal PTY normalization + handlers and Git/VCS/Review/PR/Issue/SourceControl RPC handlers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::Utc;
use rom_orchestrator::{CommandEnvelope, OrchestrationActor, OrchestrationCommand};
use rom_runtime::auth::iso8601;
use rom_terminal::{
    OpenTerminalRequest, TerminalDimensions, TerminalError, TerminalEvent, TerminalId,
    TerminalSnapshot, TerminalStatus,
};
use rom_vcs::{
    CreateRefRequest, CreateWorktreeRequest, DiffEngine, DiffOptions, GitClient, GitCommit, GitRef,
    GitStatus, LogInput, PullInput, RefKind, SwitchRefRequest, VcsError, Worktree,
    WorktreeSubmodules, canonicalize, create_worktree, list_worktrees, remove_worktree,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::{ServerError, ServerResult};
use crate::state::ServerServices;
use crate::ws::orchestration::{
    opt_bool, opt_str, opt_u64, req_str, resolve_thread_cwd, resolve_workspace_root,
};

// ---------------------------------------------------------------- Terminal normalization

fn terminal_status_str(status: TerminalStatus) -> &'static str {
    match status {
        TerminalStatus::Starting => "starting",
        TerminalStatus::Running => "running",
        TerminalStatus::Exited => "exited",
        TerminalStatus::Error => "error",
    }
}

fn parse_exit_signal_int(raw: Option<&str>) -> Value {
    match raw.and_then(|value| value.trim().parse::<i32>().ok()) {
        Some(code) => json!(code),
        None => Value::Null,
    }
}

/// Normalizes a `rom-terminal` snapshot into the exact `packages/contracts/src/terminal.ts`
/// `TerminalSessionSnapshot` wire object.
pub(crate) fn normalize_terminal_snapshot(snapshot: &TerminalSnapshot) -> Value {
    json!({
        "threadId": snapshot.thread_id,
        "terminalId": snapshot.terminal_id,
        "cwd": snapshot.cwd,
        "worktreePath": Value::Null,
        "status": terminal_status_str(snapshot.status),
        "pid": snapshot.pid,
        "history": snapshot.history,
        "exitCode": snapshot.exit_code,
        "exitSignal": parse_exit_signal_int(snapshot.exit_signal.as_deref()),
        "label": "",
        "updatedAt": snapshot.updated_at_iso(),
        "sequence": snapshot.sequence,
        "cols": snapshot.cols,
        "rows": snapshot.rows,
    })
}

/// Normalizes a `rom-terminal` snapshot into `packages/contracts/src/terminal.ts` `TerminalSummary`
/// for `subscribeTerminalMetadata`.
pub(crate) fn normalize_terminal_summary(snapshot: &TerminalSnapshot) -> Value {
    json!({
        "threadId": snapshot.thread_id,
        "terminalId": snapshot.terminal_id,
        "cwd": snapshot.cwd,
        "worktreePath": Value::Null,
        "status": terminal_status_str(snapshot.status),
        "pid": snapshot.pid,
        "exitCode": snapshot.exit_code,
        "exitSignal": parse_exit_signal_int(snapshot.exit_signal.as_deref()),
        "label": "",
        "hasRunningSubprocess": false,
        "updatedAt": snapshot.updated_at_iso(),
    })
}

/// Normalizes a `rom-terminal` [`TerminalEvent`] into the exact `packages/contracts/src/terminal.ts`
/// wire event shape embedding `threadId`, `terminalId`, and `sequence`.
pub(crate) fn normalize_terminal_event(
    id: &TerminalId,
    sequence: u64,
    event: &TerminalEvent,
) -> Value {
    match event {
        TerminalEvent::Started { snapshot } => json!({
            "type": "started",
            "threadId": id.thread_id,
            "terminalId": id.terminal_id,
            "sequence": snapshot.sequence,
            "snapshot": normalize_terminal_snapshot(snapshot),
        }),
        TerminalEvent::Output { data, text, .. } => {
            let rendered = text
                .clone()
                .unwrap_or_else(|| String::from_utf8_lossy(data).into_owned());
            json!({
                "type": "output",
                "threadId": id.thread_id,
                "terminalId": id.terminal_id,
                "sequence": sequence,
                "data": rendered,
            })
        }
        TerminalEvent::Resized { cols, rows } => json!({
            "type": "activity",
            "threadId": id.thread_id,
            "terminalId": id.terminal_id,
            "sequence": sequence,
            "hasRunningSubprocess": false,
            "label": "",
            "cols": cols,
            "rows": rows,
        }),
        TerminalEvent::Cleared => json!({
            "type": "cleared",
            "threadId": id.thread_id,
            "terminalId": id.terminal_id,
            "sequence": sequence,
        }),
        TerminalEvent::Exited {
            exit_code,
            exit_signal,
        } => json!({
            "type": "exited",
            "threadId": id.thread_id,
            "terminalId": id.terminal_id,
            "sequence": sequence,
            "exitCode": exit_code,
            "exitSignal": parse_exit_signal_int(exit_signal.as_deref()),
        }),
        TerminalEvent::Error { message } => json!({
            "type": "error",
            "threadId": id.thread_id,
            "terminalId": id.terminal_id,
            "sequence": sequence,
            "message": message,
        }),
    }
}

pub(crate) fn parse_terminal_id(payload: &Value) -> ServerResult<TerminalId> {
    let thread_id = req_str(payload, &["threadId"], "threadId")?;
    let terminal_id = opt_str(payload, &["terminalId"]).unwrap_or("default");
    Ok(TerminalId::new(thread_id, terminal_id))
}

pub(crate) fn open_or_attach_terminal(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<TerminalSnapshot> {
    let id = parse_terminal_id(payload)?;
    let restart = opt_bool(payload, &["restart"]).unwrap_or(false);
    let restart_if_not_running = opt_bool(payload, &["restartIfNotRunning"]).unwrap_or(false);
    if restart {
        services.terminals.close(&id);
    } else if restart_if_not_running
        && services
            .terminals
            .snapshot(&id)
            .is_ok_and(|snap| matches!(snap.status, TerminalStatus::Exited | TerminalStatus::Error))
    {
        services.terminals.close(&id);
    }

    let cwd = if let Some(explicit) = opt_str(payload, &["cwd", "worktreePath", "workspaceRoot"]) {
        PathBuf::from(explicit)
    } else if let Ok(thread_cwd) = resolve_thread_cwd(services, &id.thread_id) {
        thread_cwd
    } else {
        services.config.state_dir.clone()
    };

    let dimensions = match (opt_u64(payload, &["cols"]), opt_u64(payload, &["rows"])) {
        (Some(cols), Some(rows)) => Some(TerminalDimensions {
            cols: u16::try_from(cols).unwrap_or(120),
            rows: u16::try_from(rows).unwrap_or(30),
        }),
        _ => None,
    };

    let env: HashMap<String, String> = payload
        .get("env")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_owned())))
                .collect()
        })
        .unwrap_or_default();

    let args: Option<Vec<String>> = payload.get("args").and_then(Value::as_array).map(|arr| {
        arr.iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    });

    let request = OpenTerminalRequest {
        id: id.clone(),
        cwd,
        shell: opt_str(payload, &["shell"]).map(str::to_owned),
        args,
        dimensions,
        env,
        initial_command: opt_str(payload, &["initialCommand", "command"]).map(str::to_owned),
    };

    match services.terminals.open(request) {
        Ok(snapshot) => Ok(snapshot),
        Err(TerminalError::AlreadyOpen { .. }) => {
            if let Some(dims) = dimensions {
                let _ = services.terminals.resize(&id, dims);
            }
            Ok(services.terminals.snapshot(&id)?)
        }
        Err(error) => Err(ServerError::Terminal(error)),
    }
}

pub(crate) fn terminal_open(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let snapshot = open_or_attach_terminal(services, payload)?;
    Ok(normalize_terminal_snapshot(&snapshot))
}

pub(crate) fn terminal_write(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let id = parse_terminal_id(payload)?;
    let data = payload
        .get("data")
        .and_then(Value::as_str)
        .ok_or_else(|| ServerError::InvalidRequest("missing `data` string".to_owned()))?;
    services.terminals.write(&id, data.as_bytes())?;
    Ok(Value::Null)
}

pub(crate) fn terminal_resize(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let id = parse_terminal_id(payload)?;
    let cols = opt_u64(payload, &["cols"])
        .and_then(|v| u16::try_from(v).ok())
        .ok_or_else(|| ServerError::InvalidRequest("missing valid `cols`".to_owned()))?;
    let rows = opt_u64(payload, &["rows"])
        .and_then(|v| u16::try_from(v).ok())
        .ok_or_else(|| ServerError::InvalidRequest("missing valid `rows`".to_owned()))?;
    services
        .terminals
        .resize(&id, TerminalDimensions { cols, rows })?;
    Ok(Value::Null)
}

pub(crate) fn terminal_clear(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let id = parse_terminal_id(payload)?;
    services.terminals.clear(&id)?;
    Ok(Value::Null)
}

pub(crate) fn terminal_close(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let thread_id = req_str(payload, &["threadId"], "threadId")?;
    if let Some(terminal_id) = opt_str(payload, &["terminalId"]) {
        services
            .terminals
            .close(&TerminalId::new(thread_id, terminal_id));
    } else {
        let matching: Vec<TerminalId> = services
            .terminals
            .ids()
            .into_iter()
            .filter(|id| id.thread_id == thread_id)
            .collect();
        for id in matching {
            services.terminals.close(&id);
        }
    }
    Ok(Value::Null)
}

// ---------------------------------------------------------------- VCS / Git / Review

pub(crate) fn working_tree_files_json(status: &GitStatus) -> Vec<Value> {
    status
        .changed_files()
        .into_iter()
        .filter(|path| !path.trim().is_empty())
        .map(|path| {
            json!({
                "path": path,
                "insertions": 0,
                "deletions": 0,
            })
        })
        .collect()
}

pub(crate) fn git_status_to_json(cwd: &Path, status: &GitStatus) -> Value {
    let ref_name = status
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let has_upstream = status.upstream.is_some();
    let is_default_ref = matches!(ref_name.as_deref(), Some("main" | "master"));
    let working_tree_files = working_tree_files_json(status);
    json!({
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
        "hasUpstream": has_upstream,
        "aheadCount": status.ahead,
        "behindCount": status.behind,
        "pr": Value::Null,
        "cwd": cwd.to_string_lossy(),
        "isGitRepository": true,
        "branch": status.branch,
        "upstream": status.upstream,
        "ahead": status.ahead,
        "behind": status.behind,
        "staged": status.staged,
        "unstaged": status.unstaged,
        "untracked": status.untracked,
        "changedFiles": status.changed_files(),
        "headSha": status.head_sha,
        "isDirty": status.is_dirty,
        "isDetached": status.is_detached,
        "isUnborn": status.is_unborn,
    })
}

pub(crate) fn git_ref_to_json_with_worktrees(
    git_ref: &GitRef,
    worktree_by_branch: &std::collections::HashMap<String, String>,
) -> Value {
    let is_remote = matches!(git_ref.kind, RefKind::RemoteBranch);
    let remote_name = if is_remote {
        git_ref
            .name
            .split_once('/')
            .map(|(remote, _)| remote.to_owned())
            .filter(|r| !r.is_empty())
    } else {
        None
    };
    let worktree_path = if is_remote {
        None
    } else {
        worktree_by_branch.get(&git_ref.name).cloned()
    };
    let mut obj = serde_json::Map::new();
    obj.insert("name".to_owned(), Value::String(git_ref.name.clone()));
    obj.insert("current".to_owned(), Value::Bool(git_ref.is_current));
    obj.insert("isDefault".to_owned(), Value::Bool(git_ref.is_default));
    obj.insert("isRemote".to_owned(), Value::Bool(is_remote));
    obj.insert(
        "worktreePath".to_owned(),
        worktree_path.map_or(Value::Null, Value::String),
    );
    if let Some(remote) = remote_name {
        obj.insert("remoteName".to_owned(), Value::String(remote));
    }
    if let Some(upstream) = git_ref
        .upstream
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        obj.insert("upstreamRef".to_owned(), Value::String(upstream.to_owned()));
    }
    Value::Object(obj)
}

pub(crate) fn worktree_to_json(worktree: &Worktree) -> Value {
    let ref_name = worktree
        .branch_name()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or("HEAD");
    json!({
        "path": worktree.path.to_string_lossy(),
        "refName": ref_name,
        "head": worktree.head,
        "branch": worktree.branch_name(),
        "branchRef": worktree.branch_ref,
        "isBare": worktree.is_bare,
        "isDetached": worktree.is_detached,
        "isLocked": worktree.is_locked,
        "lockReason": worktree.lock_reason,
        "isPrunable": worktree.is_prunable,
        "pruneReason": worktree.prune_reason,
    })
}

fn git_commit_to_json(commit: &GitCommit) -> Value {
    json!({
        "sha": commit.sha,
        "shortSha": commit.short_sha,
        "authorName": commit.author_name,
        "authorEmail": commit.author_email,
        "authoredAt": commit.authored_at,
        "committedAt": commit.committed_at,
        "subject": commit.subject,
        "body": commit.body,
    })
}

pub(crate) async fn vcs_init(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let cwd = resolve_workspace_root(services, payload)?;
    let initial_branch = opt_str(payload, &["initialBranch", "branch"]);
    let git = GitClient::new();
    git.init(&cwd, initial_branch)
        .await
        .map_err(VcsError::from)?;
    Ok(Value::Null)
}

pub(crate) async fn vcs_list_refs(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let cwd = resolve_workspace_root(services, payload)?;
    let git = GitClient::new();
    if !git.is_repository(&cwd).await {
        return Ok(json!({
            "isAtRepositoryRoot": true,
            "refs": [],
            "isRepo": false,
            "hasPrimaryRemote": false,
            "nextCursor": Value::Null,
            "totalCount": 0,
        }));
    }
    let refs = git.list_refs(&cwd).await.map_err(VcsError::from)?;
    let worktrees = list_worktrees(&git, &cwd).await.unwrap_or_default();
    let mut worktree_by_branch = std::collections::HashMap::new();
    for wt in &worktrees {
        if let Some(branch) = wt.branch_name() {
            let wt_path = wt.path.to_string_lossy().into_owned();
            if !wt_path.trim().is_empty() {
                worktree_by_branch.insert(branch.to_owned(), wt_path);
            }
        }
    }
    let has_primary_remote = refs.iter().any(|r| matches!(r.kind, RefKind::RemoteBranch));
    let refs_json: Vec<Value> = refs
        .iter()
        .filter(|r| !matches!(r.kind, RefKind::Tag))
        .map(|r| git_ref_to_json_with_worktrees(r, &worktree_by_branch))
        .collect();
    let total_count = refs_json.len();
    Ok(json!({
        "isAtRepositoryRoot": true,
        "refs": refs_json,
        "isRepo": true,
        "hasPrimaryRemote": has_primary_remote,
        "nextCursor": Value::Null,
        "totalCount": total_count,
    }))
}

pub(crate) async fn vcs_create_ref(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let cwd = resolve_workspace_root(services, payload)?;
    let name = req_str(payload, &["refName", "branch", "name"], "refName")?;
    let request = CreateRefRequest {
        name: name.to_owned(),
        start_point: opt_str(payload, &["startPoint", "baseBranch", "fromRef"]).map(str::to_owned),
        force: opt_bool(payload, &["force"]).unwrap_or(false),
    };
    let git = GitClient::new();
    git.create_ref(&cwd, &request)
        .await
        .map_err(VcsError::from)?;
    if opt_bool(payload, &["switchRef"]).unwrap_or(false) {
        let _ = git
            .switch_ref(
                &cwd,
                &SwitchRefRequest {
                    name: name.to_owned(),
                    create: false,
                    start_point: None,
                    force: false,
                },
            )
            .await;
    }
    Ok(json!({
        "refName": name,
        "branch": name,
        "created": true,
    }))
}

pub(crate) async fn vcs_switch_ref(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let cwd = resolve_workspace_root(services, payload)?;
    let name = req_str(payload, &["branch", "name", "refName"], "branch")?;
    let request = SwitchRefRequest {
        name: name.to_owned(),
        create: opt_bool(payload, &["create"]).unwrap_or(false),
        start_point: opt_str(payload, &["startPoint", "baseBranch"]).map(str::to_owned),
        force: opt_bool(payload, &["force"]).unwrap_or(false),
    };
    let git = GitClient::new();
    git.switch_ref(&cwd, &request)
        .await
        .map_err(VcsError::from)?;
    let status = git.status(&cwd).await.map_err(VcsError::from)?;
    Ok(git_status_to_json(&cwd, &status))
}

pub(crate) async fn vcs_pull(services: &ServerServices, payload: &Value) -> ServerResult<Value> {
    let cwd = resolve_workspace_root(services, payload)?;
    let request = PullInput {
        remote: opt_str(payload, &["remote"]).map(str::to_owned),
        branch: opt_str(payload, &["branch"]).map(str::to_owned),
        ff_only: opt_bool(payload, &["ffOnly"]).unwrap_or(false),
        rebase: opt_bool(payload, &["rebase"]).unwrap_or(false),
        prune: opt_bool(payload, &["prune"]).unwrap_or(false),
    };
    let git = GitClient::new();
    let output = git.pull(&cwd, &request).await.map_err(VcsError::from)?;
    let status = git.status(&cwd).await.map_err(VcsError::from)?;
    let already_up_to_date = output
        .stdout
        .to_ascii_lowercase()
        .contains("already up to date");
    let ref_name = status
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("HEAD");
    Ok(json!({
        "status": if already_up_to_date { "skipped_up_to_date" } else { "pulled" },
        "refName": ref_name,
        "upstreamRef": status.upstream,
        "stdout": output.stdout,
        "stderr": output.stderr,
    }))
}

pub(crate) async fn vcs_refresh_status(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let cwd = resolve_workspace_root(services, payload)?;
    let git = GitClient::new();
    if !git.is_repository(&cwd).await {
        return Ok(json!({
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
            "hasUpstream": false,
            "aheadCount": 0,
            "behindCount": 0,
            "pr": Value::Null,
        }));
    }
    let status = git.status(&cwd).await.map_err(VcsError::from)?;
    Ok(git_status_to_json(&cwd, &status))
}

pub(crate) async fn vcs_refresh_branch(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let cwd = resolve_workspace_root(services, payload)?;
    let git = GitClient::new();
    if git.is_repository(&cwd).await {
        let _ = git.status(&cwd).await;
    }
    Ok(Value::Null)
}

pub(crate) async fn vcs_create_worktree(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let repository = resolve_workspace_root(services, payload)?;
    let explicit_path = opt_str(payload, &["path", "worktreePath"]).map(PathBuf::from);
    let managed_dir = services.config.state_dir.join("worktrees");
    if explicit_path.is_none() {
        std::fs::create_dir_all(&managed_dir)?;
    }
    let request = CreateWorktreeRequest {
        repository: repository.clone(),
        path: explicit_path,
        worktrees_directory: Some(managed_dir),
        anchor: Some(repository),
        project_id: opt_str(payload, &["projectId"]).map(str::to_owned),
        ref_name: opt_str(payload, &["refName", "baseRefName", "branch", "baseBranch"])
            .map(str::to_owned),
        new_branch: opt_str(payload, &["newRefName", "newBranch"]).map(str::to_owned),
        detach: opt_bool(payload, &["detach"]).unwrap_or(false),
        force: opt_bool(payload, &["force"]).unwrap_or(false),
        submodules: WorktreeSubmodules::None,
    };
    let git = GitClient::new();
    let created = create_worktree(&git, &request)
        .await
        .map_err(VcsError::from)?;
    Ok(json!({
        "worktree": worktree_to_json(&created.worktree),
        "path": created.worktree.path.to_string_lossy(),
        "branch": created.worktree.branch_name(),
        "pathWasChosen": created.path_was_chosen,
    }))
}

pub(crate) async fn vcs_remove_worktree(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let repository = resolve_workspace_root(services, payload)?;
    let path = req_str(payload, &["path", "worktreePath"], "path")?;
    let force = opt_bool(payload, &["force"]).unwrap_or(false);
    let git = GitClient::new();
    remove_worktree(&git, &repository, Path::new(path), force)
        .await
        .map_err(VcsError::from)?;
    Ok(Value::Null)
}

pub(crate) async fn review_get_branch_commits(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let cwd = resolve_workspace_root(services, payload)?;
    let git = GitClient::new();
    if !git.is_repository(&cwd).await {
        return Ok(json!({ "commits": [], "truncated": false }));
    }
    let limit = opt_u64(payload, &["limit"]).unwrap_or(50).min(500) as u32;
    let skip = opt_u64(payload, &["skip", "offset"]).unwrap_or(0) as u32;
    let revision_range = opt_str(payload, &["revisionRange", "range", "branch"]).map(str::to_owned);
    let commits = git
        .log_commits(
            &cwd,
            &LogInput {
                limit,
                skip,
                revision_range,
                path: opt_str(payload, &["path"]).map(str::to_owned),
            },
        )
        .await
        .unwrap_or_default();
    let truncated = commits.len() >= limit as usize;
    Ok(json!({
        "commits": commits.iter().map(git_commit_to_json).collect::<Vec<_>>(),
        "truncated": truncated,
    }))
}

pub(crate) async fn review_get_diff_preview(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let cwd = resolve_workspace_root(services, payload)?;
    let cwd_str = cwd.to_string_lossy().into_owned();
    let generated_at = iso8601(Utc::now());
    let git = GitClient::new();
    if !git.is_repository(&cwd).await {
        return Ok(json!({
            "cwd": cwd_str,
            "generatedAt": generated_at,
            "sources": [],
        }));
    }
    let diff_engine = DiffEngine::new(git.clone());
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

    let base_ref = opt_str(payload, &["fromRef", "baseRef", "base"]).map(str::to_owned);
    let head_ref = opt_str(payload, &["toRef", "headRef", "head"]).map(str::to_owned);
    let summary = match (base_ref.as_deref(), head_ref.as_deref()) {
        (Some(from), Some(to)) => diff_engine
            .diff_refs(&cwd, from, to, &options)
            .await
            .map_err(VcsError::from)?,
        (Some(base), None) => diff_engine
            .diff_against_commit(&cwd, base, &options)
            .await
            .map_err(VcsError::from)?,
        _ => {
            if git
                .try_rev_parse(&cwd, "HEAD")
                .await
                .map_err(VcsError::from)?
                .is_none()
            {
                rom_vcs::DiffSummary::default()
            } else {
                diff_engine
                    .diff_against_head(&cwd, &options)
                    .await
                    .map_err(VcsError::from)?
            }
        }
    };

    let source_kind = if base_ref.is_some() && head_ref.is_some() {
        "branch-range"
    } else if opt_str(payload, &["commitSha"]).is_some() {
        "commit"
    } else {
        "working-tree"
    };
    let diff_files: Vec<Value> = summary
        .files
        .iter()
        .map(|f| {
            json!({
                "path": f.path,
                "previousPath": f.old_path,
                "additions": f.additions,
                "deletions": f.deletions,
            })
        })
        .collect();
    let patch = summary.patch();
    let mut hash: u64 = 14_695_981_039_346_656_037;
    for byte in patch.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(1_099_511_628_211);
    }
    let diff_hash = format!("{hash:016x}");
    Ok(json!({
        "cwd": cwd_str,
        "generatedAt": generated_at,
        "sources": [{
            "id": source_kind,
            "kind": source_kind,
            "title": if source_kind == "working-tree" { "Working tree" } else { "Branch changes" },
            "baseRef": base_ref,
            "headRef": head_ref,
            "diff": patch,
            "diffHash": diff_hash,
            "truncated": summary.truncated,
            "files": diff_files,
        }],
    }))
}

pub(crate) async fn review_get_diff_file_contents(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let cwd = resolve_workspace_root(services, payload)?;
    let new_path = req_str(
        payload,
        &["newPath", "path", "filePath", "relativePath"],
        "newPath",
    )?;
    let old_path = opt_str(payload, &["oldPath"]).unwrap_or(new_path);
    let change_type = opt_str(payload, &["changeType"]);
    let base_ref = opt_str(payload, &["baseRef", "fromRef"]).unwrap_or("HEAD");
    let head_ref = opt_str(payload, &["headRef", "toRef"]);
    let git = GitClient::new();

    let old_contents = if change_type == Some("new") {
        String::new()
    } else {
        git.run(
            &cwd,
            "show_base_file",
            &["show", &format!("{base_ref}:{old_path}")],
        )
        .await
        .map(|out| out.stdout)
        .unwrap_or_default()
    };

    let new_contents = if change_type == Some("deleted") {
        String::new()
    } else if let Some(head) = head_ref {
        git.run(
            &cwd,
            "show_head_file",
            &["show", &format!("{head}:{new_path}")],
        )
        .await
        .map(|out| out.stdout)
        .unwrap_or_default()
    } else {
        let target = crate::ws::orchestration::resolve_contained_path(&cwd, new_path, false)?;
        std::fs::read_to_string(target).unwrap_or_default()
    };

    Ok(json!({
        "path": new_path,
        "oldContents": old_contents,
        "newContents": new_contents,
    }))
}

pub(crate) async fn git_resolve_pull_request(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let cwd = resolve_workspace_root(services, payload).ok();
    let reference = opt_str(payload, &["reference", "url", "number"]);
    let identity = match cwd.as_deref() {
        Some(dir) => GitClient::new().repository_identity(dir, None).await.ok(),
        None => None,
    };
    Ok(json!({
        "reference": reference,
        "repository": identity.as_ref().and_then(|id| id.slug()),
        "host": identity.as_ref().and_then(|id| id.host.as_deref()),
        "resolved": false,
        "pullRequest": Value::Null,
    }))
}

pub(crate) async fn git_prepare_pull_request_thread(
    services: &ServerServices,
    payload: &Value,
) -> ServerResult<Value> {
    let project_id = req_str(payload, &["projectId"], "projectId")?.to_owned();
    let title = opt_str(payload, &["title"])
        .unwrap_or("Pull Request Review")
        .to_owned();
    let thread_id = opt_str(payload, &["threadId"])
        .map_or_else(|| format!("thr-{}", Uuid::new_v4()), str::to_owned);
    let envelope = CommandEnvelope::from_client(
        format!("cmd-{}", Uuid::new_v4()),
        OrchestrationActor::User,
        Utc::now(),
        OrchestrationCommand::ThreadCreate {
            thread_id: thread_id.clone(),
            project_id,
            title,
            provider: opt_str(payload, &["provider"])
                .unwrap_or("replay")
                .to_owned(),
            provider_instance_id: None,
            runtime_mode: "auto-accept-edits".to_owned(),
            interaction_mode: "default".to_owned(),
        },
    );
    let outcome = services.orchestrator.dispatch(&envelope)?;
    Ok(json!({
        "threadId": thread_id,
        "sequence": outcome.result_sequence(),
    }))
}

// ---------------------------------------------------------------- Pull Requests, Issues, Source Control

pub(crate) async fn pull_requests_query(
    services: &ServerServices,
    operation: &str,
    payload: &Value,
) -> ServerResult<Value> {
    let cwd = resolve_workspace_root(services, payload).ok();
    let identity = match cwd.as_deref() {
        Some(dir) => GitClient::new().repository_identity(dir, None).await.ok(),
        None => None,
    };

    match operation {
        "list" => Ok(json!({
            "pullRequests": [],
            "items": [],
            "hasMore": false,
            "repository": identity.as_ref().and_then(|id| id.slug()),
        })),
        "listStats" => Ok(json!({
            "openCount": 0,
            "draftCount": 0,
            "reviewRequestedCount": 0,
        })),
        "filterOptions" => Ok(json!({
            "authors": [],
            "labels": [],
            "reviewers": [],
            "states": ["open", "closed", "merged"],
        })),
        "diffFileContents" => review_get_diff_file_contents(services, payload).await,
        "linkedThreads" => Ok(json!({ "threadIds": [], "threads": [] })),
        "filesViewed" => {
            let key = format!(
                "pr-files-viewed:{}",
                opt_str(payload, &["pullRequestId", "url", "number"]).unwrap_or("default")
            );
            let files = services
                .runtime_prefs
                .lock()
                .get(&key)
                .cloned()
                .unwrap_or_else(|| json!([]));
            Ok(json!({ "files": files }))
        }
        "setFilesViewed" => {
            let key = format!(
                "pr-files-viewed:{}",
                opt_str(payload, &["pullRequestId", "url", "number"]).unwrap_or("default")
            );
            let files = payload
                .get("files")
                .or_else(|| payload.get("paths"))
                .cloned()
                .unwrap_or_else(|| json!([]));
            services.runtime_prefs.lock().insert(key, files);
            Ok(Value::Null)
        }
        "update"
        | "comment"
        | "updateComment"
        | "submitReview"
        | "replyToThread"
        | "setThreadResolution"
        | "setReaction"
        | "invalidate"
        | "reportState"
        | "requestReviewers"
        | "setLabels" => Ok(Value::Null),
        "routing" | "routingIdentity" => Ok(json!({
            "configured": identity.as_ref().and_then(|id| id.host.as_deref()).is_some(),
            "host": identity.as_ref().and_then(|id| id.host.as_deref()),
            "owner": identity.as_ref().and_then(|id| id.owner.as_deref()),
            "name": identity.as_ref().and_then(|id| id.name.as_deref()),
            "repository": identity.as_ref().and_then(|id| id.slug()),
        })),
        "checks" | "activity" | "threadComments" | "labelCandidates" | "reviewerCandidates"
        | "stack" => Ok(json!({ "items": [], "entries": [] })),
        "reviewGuide" | "generateReviewGuide" => Ok(json!({
            "guide": Value::Null,
            "generatedAt": iso8601(Utc::now()),
        })),
        _ => Ok(json!({
            "ok": true,
            "operation": operation,
            "repository": identity.as_ref().and_then(|id| id.slug()),
        })),
    }
}

pub(crate) async fn issues_query(
    services: &ServerServices,
    operation: &str,
    payload: &Value,
) -> ServerResult<Value> {
    match operation {
        "trackersList" => {
            let trackers = services
                .runtime_prefs
                .lock()
                .get("issueTrackers")
                .cloned()
                .unwrap_or_else(|| json!([]));
            Ok(json!({ "trackers": trackers }))
        }
        "trackersConnect" | "trackersBindProject" => {
            let mut prefs = services.runtime_prefs.lock();
            let mut list = prefs
                .get("issueTrackers")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let entry = json!({
                "id": opt_str(payload, &["trackerId", "id"])
                    .map_or_else(|| format!("trk-{}", Uuid::new_v4()), str::to_owned),
                "provider": opt_str(payload, &["provider", "kind"]).unwrap_or("github"),
                "projectId": opt_str(payload, &["projectId"]),
                "updatedAt": iso8601(Utc::now()),
            });
            list.push(entry.clone());
            prefs.insert("issueTrackers".to_owned(), Value::Array(list));
            if operation == "trackersBindProject" {
                Ok(Value::Null)
            } else {
                Ok(json!({ "ok": true, "tracker": entry }))
            }
        }
        "comment" | "update" | "setState" | "react" => Ok(Value::Null),
        "link_issue" => {
            if let Some(thread_id) = opt_str(payload, &["threadId"])
                && let Some(thread) = services
                    .storage
                    .read(|conn| rom_storage::stores::projections::get_v2_thread(conn, thread_id))?
            {
                let requested_project = opt_str(payload, &["projectId"]);
                let target_project = opt_str(payload, &["trackerProjectId"])
                    .or(requested_project)
                    .unwrap_or(&thread.project_id);
                let target = rom_mcp::toolkits::issues::ResolvedIssueLinkTarget {
                    project_id: target_project.to_owned(),
                    writable: opt_bool(payload, &["writable"]).unwrap_or(false),
                    host: opt_str(payload, &["host"])
                        .unwrap_or("github.com")
                        .to_owned(),
                    scope: opt_str(payload, &["scope", "repository", "key"])
                        .unwrap_or("unknown")
                        .to_owned(),
                };
                let project_id = rom_mcp::toolkits::issues::validate_link_issue_project_scope(
                    &thread.project_id,
                    requested_project,
                    &target,
                )
                .map_err(|err| ServerError::Forbidden(err.to_string()))?;
                return Ok(json!({
                    "ok": true,
                    "operation": operation,
                    "threadId": thread_id,
                    "projectId": project_id,
                }));
            }
            Ok(json!({
                "ok": true,
                "operation": operation,
            }))
        }
        "list" | "candidates" | "comments" | "templates" | "linkedThreads" => Ok(json!({
            "issues": [],
            "items": [],
            "hasMore": false,
        })),
        _ => Ok(json!({
            "ok": true,
            "operation": operation,
        })),
    }
}

pub(crate) async fn source_control_query(
    services: &ServerServices,
    operation: &str,
    payload: &Value,
) -> ServerResult<Value> {
    match operation {
        "lookupRepository" => {
            let cwd = resolve_workspace_root(services, payload).ok();
            let identity = match cwd.as_deref() {
                Some(dir) => GitClient::new().repository_identity(dir, None).await.ok(),
                None => None,
            };
            Ok(json!({
                "found": identity.is_some(),
                "remoteUrl": identity.as_ref().and_then(|id| id.normalized_remote_url.as_deref()),
                "host": identity.as_ref().and_then(|id| id.host.as_deref()),
                "owner": identity.as_ref().and_then(|id| id.owner.as_deref()),
                "name": identity.as_ref().and_then(|id| id.name.as_deref()),
                "slug": identity.as_ref().and_then(|id| id.slug()),
            }))
        }
        "cloneRepository" | "projectCloneStart" | "projectCloneRetry" => {
            let url = req_str(payload, &["url", "repositoryUrl", "cloneUrl"], "url")?;
            let destination = opt_str(payload, &["destination", "targetDir", "path"])
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    services
                        .config
                        .state_dir
                        .join("clones")
                        .join(format!("repo-{}", Uuid::new_v4()))
                });
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let clone_id = format!("clone-{}", Uuid::new_v4());
            let git = GitClient::new();
            let parent_cwd = destination
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| services.config.state_dir.clone());
            let dest_str = destination.to_string_lossy().into_owned();
            git.run(&parent_cwd, "clone", &["clone", "--", url, &dest_str])
                .await
                .map_err(VcsError::from)?;
            Ok(json!({
                "cloneId": clone_id,
                "url": url,
                "path": canonicalize(&destination).to_string_lossy(),
                "status": "completed",
            }))
        }
        "starred" | "star" => Ok(Value::Bool(false)),
        "signInCancel" => Ok(Value::Null),
        "appAccess" => Ok(json!({ "connected": false, "providers": [] })),
        _ => Ok(json!({
            "ok": true,
            "operation": operation,
        })),
    }
}
