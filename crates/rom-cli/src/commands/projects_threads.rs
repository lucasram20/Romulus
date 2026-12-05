//! `rom project` (`list`, `create`, `remove`) and `rom thread` (`list`, `show`, `search`) commands.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};
use chrono::{SecondsFormat, Utc};
use rom_storage::StorageEngine;
use rom_storage::stores::projections::{
    self, Project, Thread, ThreadMessage, Turn, TurnItem, V2Thread,
};
use serde_json::{Value, json};

use crate::cli::{ProjectArgs, ProjectCommand, ThreadArgs, ThreadCommand};
use crate::context::ResolvedCliConfig;
use crate::output::CommandOutput;

static ID_SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// Executes `rom project ...` against local SQLite storage.
pub fn run_project(config: &ResolvedCliConfig, args: ProjectArgs) -> Result<CommandOutput> {
    match args.command {
        ProjectCommand::List { all } => project_list(config, all),
        ProjectCommand::Create { path, title } => project_create(config, &path, title.as_deref()),
        ProjectCommand::Remove { id } => project_remove(config, &id),
    }
}

/// Executes `rom thread ...` against local SQLite storage.
pub fn run_thread(config: &ResolvedCliConfig, args: ThreadArgs) -> Result<CommandOutput> {
    match args.command {
        ThreadCommand::List { project, limit } => thread_list(config, project.as_deref(), limit),
        ThreadCommand::Show { id } => thread_show(config, &id),
        ThreadCommand::Search {
            query,
            project,
            limit,
        } => thread_search(config, &query, project.as_deref(), limit),
    }
}

fn open_storage(config: &ResolvedCliConfig) -> Result<StorageEngine> {
    StorageEngine::open(&config.db_path()).with_context(|| {
        format!(
            "failed to open SQLite database at {}",
            config.db_path().display()
        )
    })
}

fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn generate_project_id(title: &str) -> String {
    let slug: String = title
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
        .take(24)
        .collect::<String>()
        .to_ascii_lowercase();
    let slug = if slug.is_empty() {
        "project".to_owned()
    } else {
        slug
    };
    let millis = Utc::now().timestamp_millis();
    let seq = ID_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("proj-{slug}-{millis}-{seq}")
}

fn project_list(config: &ResolvedCliConfig, include_all: bool) -> Result<CommandOutput> {
    let storage = open_storage(config)?;
    let projects = storage
        .read(|conn| {
            if include_all {
                projections::list_projects(conn)
            } else {
                projections::list_active_projects(conn)
            }
        })
        .context("failed to list projects")?;

    let rows: Vec<Value> = projects.iter().map(project_to_json).collect();
    let text = if projects.is_empty() {
        "No projects registered.".to_owned()
    } else {
        projects
            .iter()
            .map(|project| {
                format!(
                    "{}  {}  {}",
                    project.project_id, project.title, project.workspace_root
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    Ok(CommandOutput::with_json(
        text,
        json!({
            "count": rows.len(),
            "projects": rows,
        }),
    ))
}

fn project_create(
    config: &ResolvedCliConfig,
    path: &Path,
    title: Option<&str>,
) -> Result<CommandOutput> {
    let resolved_path = if path.exists() {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    } else if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("."))
            .join(path)
    };
    let workspace_root = resolved_path.display().to_string();
    let derived_title = title
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            resolved_path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .filter(|name| !name.is_empty())
        })
        .unwrap_or_else(|| "Workspace".to_owned());

    let timestamp = now_iso();
    let project = Project {
        project_id: generate_project_id(&derived_title),
        title: derived_title.clone(),
        workspace_root: workspace_root.clone(),
        scripts_json: "[]".to_owned(),
        created_at: timestamp.clone(),
        updated_at: timestamp,
        has_custom_title: title.is_some(),
        tracked_folders_json: "[]".to_owned(),
        ..Project::default()
    };

    let storage = open_storage(config)?;
    storage
        .write(|conn| projections::upsert_project(conn, &project))
        .context("failed to save project")?;

    Ok(CommandOutput::with_json(
        format!(
            "Created project {} ({}) -> {}",
            project.project_id, project.title, project.workspace_root
        ),
        project_to_json(&project),
    ))
}

fn project_remove(config: &ResolvedCliConfig, project_id: &str) -> Result<CommandOutput> {
    let storage = open_storage(config)?;
    let deleted_at = now_iso();
    let removed = storage
        .write(|conn| projections::soft_delete_project(conn, project_id, &deleted_at))
        .context("failed to remove project")?;

    if !removed {
        bail!("project `{project_id}` was not found or is already removed");
    }

    Ok(CommandOutput::with_json(
        format!("Removed project {project_id}."),
        json!({
            "projectId": project_id,
            "removed": true,
            "deletedAt": deleted_at,
        }),
    ))
}

#[derive(Debug, Clone)]
struct ThreadListItem {
    thread_id: String,
    project_id: String,
    title: String,
    runtime_mode: String,
    interaction_mode: String,
    provider: Option<String>,
    created_at: String,
    updated_at: String,
}

fn collect_threads_for_projects(
    storage: &StorageEngine,
    project_filter: Option<&str>,
) -> Result<Vec<ThreadListItem>> {
    let project_ids: Vec<String> = match project_filter {
        Some(project_id) => vec![project_id.to_owned()],
        None => storage
            .read(projections::list_projects)
            .context("failed to list projects for thread lookup")?
            .into_iter()
            .filter(|project| project.deleted_at.is_none())
            .map(|project| project.project_id)
            .collect(),
    };

    let mut seen = BTreeSet::new();
    let mut items = Vec::new();
    for project_id in &project_ids {
        let v2_threads: Vec<V2Thread> = storage
            .read(|conn| projections::list_v2_threads(conn, project_id))
            .context("failed to list V2 threads")?;
        for thread in v2_threads {
            if seen.insert(thread.thread_id.clone()) {
                items.push(ThreadListItem {
                    thread_id: thread.thread_id,
                    project_id: thread.project_id,
                    title: thread.title,
                    runtime_mode: thread.runtime_mode,
                    interaction_mode: thread.interaction_mode,
                    provider: Some(thread.default_provider),
                    created_at: thread.created_at,
                    updated_at: thread.updated_at,
                });
            }
        }

        let v1_threads: Vec<Thread> = storage
            .read(|conn| projections::list_threads(conn, project_id))
            .context("failed to list V1 threads")?;
        for thread in v1_threads {
            if seen.insert(thread.thread_id.clone()) {
                items.push(ThreadListItem {
                    thread_id: thread.thread_id,
                    project_id: thread.project_id,
                    title: thread.title,
                    runtime_mode: thread.runtime_mode,
                    interaction_mode: thread.interaction_mode,
                    provider: None,
                    created_at: thread.created_at,
                    updated_at: thread.updated_at,
                });
            }
        }
    }

    items.sort_by(|left, right| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| left.thread_id.cmp(&right.thread_id))
    });
    Ok(items)
}

fn thread_list(
    config: &ResolvedCliConfig,
    project_filter: Option<&str>,
    limit: usize,
) -> Result<CommandOutput> {
    let storage = open_storage(config)?;
    let mut threads = collect_threads_for_projects(&storage, project_filter)?;
    threads.truncate(limit);

    let rows: Vec<Value> = threads
        .iter()
        .map(|thread| {
            json!({
                "threadId": thread.thread_id,
                "projectId": thread.project_id,
                "title": thread.title,
                "runtimeMode": thread.runtime_mode,
                "interactionMode": thread.interaction_mode,
                "provider": thread.provider,
                "createdAt": thread.created_at,
                "updatedAt": thread.updated_at,
            })
        })
        .collect();

    let text = if threads.is_empty() {
        "No threads found.".to_owned()
    } else {
        threads
            .iter()
            .map(|thread| {
                format!(
                    "{}  {}  {}  updated {}",
                    thread.thread_id, thread.project_id, thread.title, thread.updated_at
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    Ok(CommandOutput::with_json(
        text,
        json!({
            "count": rows.len(),
            "threads": rows,
        }),
    ))
}

fn thread_show(config: &ResolvedCliConfig, thread_id: &str) -> Result<CommandOutput> {
    let storage = open_storage(config)?;
    let v2 = storage
        .read(|conn| projections::get_v2_thread(conn, thread_id))
        .context("failed to query V2 thread")?;
    let v1 = storage
        .read(|conn| projections::get_thread(conn, thread_id))
        .context("failed to query V1 thread")?;

    if v2.is_none() && v1.is_none() {
        bail!("thread `{thread_id}` was not found");
    }

    let turns: Vec<Turn> = storage
        .read(|conn| projections::list_turns(conn, thread_id))
        .context("failed to load thread turns")?;
    let turn_items: Vec<TurnItem> = storage
        .read(|conn| projections::list_turn_items(conn, thread_id))
        .context("failed to load thread turn items")?;
    let messages: Vec<ThreadMessage> = storage
        .read(|conn| projections::list_messages(conn, thread_id))
        .context("failed to load thread messages")?;

    let (project_id, title, runtime_mode, interaction_mode, updated_at) = if let Some(thread) = &v2
    {
        (
            thread.project_id.clone(),
            thread.title.clone(),
            thread.runtime_mode.clone(),
            thread.interaction_mode.clone(),
            thread.updated_at.clone(),
        )
    } else if let Some(thread) = &v1 {
        (
            thread.project_id.clone(),
            thread.title.clone(),
            thread.runtime_mode.clone(),
            thread.interaction_mode.clone(),
            thread.updated_at.clone(),
        )
    } else {
        bail!("thread `{thread_id}` was not found");
    };

    let turns_json: Vec<Value> = turns
        .iter()
        .map(|turn| {
            json!({
                "runId": turn.run_id,
                "ordinal": turn.ordinal,
                "provider": turn.provider,
                "status": turn.status,
                "requestedAt": turn.requested_at,
                "completedAt": turn.completed_at,
            })
        })
        .collect();

    let messages_json: Vec<Value> = messages
        .iter()
        .map(|msg| {
            json!({
                "messageId": msg.message_id,
                "role": msg.role,
                "text": msg.text,
                "createdAt": msg.created_at,
            })
        })
        .collect();

    let items_json: Vec<Value> = turn_items
        .iter()
        .map(|item| {
            json!({
                "turnItemId": item.turn_item_id,
                "runId": item.run_id,
                "ordinal": item.ordinal,
                "type": item.item_type,
                "status": item.status,
                "updatedAt": item.updated_at,
            })
        })
        .collect();

    let text = format!(
        "Thread {thread_id}\n  Title: {title}\n  Project: {project_id}\n  Mode: {runtime_mode} / {interaction_mode}\n  Updated: {updated_at}\n  Turns: {}\n  Turn items: {}\n  Messages: {}",
        turns.len(),
        turn_items.len(),
        messages.len(),
    );

    Ok(CommandOutput::with_json(
        text,
        json!({
            "threadId": thread_id,
            "projectId": project_id,
            "title": title,
            "runtimeMode": runtime_mode,
            "interactionMode": interaction_mode,
            "updatedAt": updated_at,
            "turns": turns_json,
            "turnItems": items_json,
            "messages": messages_json,
        }),
    ))
}

fn thread_search(
    config: &ResolvedCliConfig,
    query: &str,
    project_filter: Option<&str>,
    limit: usize,
) -> Result<CommandOutput> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        bail!("search query must not be empty");
    }

    let storage = open_storage(config)?;
    let threads = collect_threads_for_projects(&storage, project_filter)?;
    let mut matches = Vec::new();

    for thread in threads {
        if matches.len() >= limit {
            break;
        }
        let title_matched = thread.title.to_ascii_lowercase().contains(&needle);
        let mut snippet: Option<String> = None;

        if !title_matched {
            let messages = storage
                .read(|conn| projections::list_messages(conn, &thread.thread_id))
                .unwrap_or_default();
            if let Some(found) = messages
                .iter()
                .find(|msg| msg.text.to_ascii_lowercase().contains(&needle))
            {
                snippet = Some(truncate_snippet(&found.text, 120));
            }
        }

        if !title_matched && snippet.is_none() {
            let items = storage
                .read(|conn| projections::list_turn_items(conn, &thread.thread_id))
                .unwrap_or_default();
            if let Some(found) = items
                .iter()
                .find(|item| item.payload_json.to_ascii_lowercase().contains(&needle))
            {
                snippet = Some(truncate_snippet(&found.payload_json, 120));
            }
        }

        if title_matched || snippet.is_some() {
            matches.push(json!({
                "threadId": thread.thread_id,
                "projectId": thread.project_id,
                "title": thread.title,
                "updatedAt": thread.updated_at,
                "snippet": snippet,
            }));
        }
    }

    let text = if matches.is_empty() {
        format!("No threads matched `{query}`.")
    } else {
        matches
            .iter()
            .filter_map(|entry| {
                let id = entry.get("threadId").and_then(Value::as_str)?;
                let title = entry.get("title").and_then(Value::as_str)?;
                Some(format!("{id}  {title}"))
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    Ok(CommandOutput::with_json(
        text,
        json!({
            "query": query,
            "count": matches.len(),
            "matches": matches,
        }),
    ))
}

fn project_to_json(project: &Project) -> Value {
    json!({
        "projectId": project.project_id,
        "title": project.title,
        "workspaceRoot": project.workspace_root,
        "createdAt": project.created_at,
        "updatedAt": project.updated_at,
        "archivedAt": project.archived_at,
        "deletedAt": project.deleted_at,
        "autoPull": project.auto_pull,
    })
}

fn truncate_snippet(text: &str, max_chars: usize) -> String {
    let single_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single_line.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}...")
    } else {
        collected
    }
}
