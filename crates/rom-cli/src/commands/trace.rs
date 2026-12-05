//! `rom trace` (`tail`, `query`, `summary`) reading local redacted `server.trace.ndjson`.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use rom_runtime::traces::{TraceEvent, TraceReader};
use serde_json::{Value, json};

use crate::cli::{TraceArgs, TraceCommand};
use crate::context::ResolvedCliConfig;
use crate::output::CommandOutput;

/// Executes `rom trace ...` strictly against local NDJSON diagnostic traces.
pub fn run(config: &ResolvedCliConfig, args: TraceArgs) -> Result<CommandOutput> {
    match args.command {
        TraceCommand::Tail {
            lines,
            level,
            target,
            file,
        } => {
            let path = config.resolve_trace_path(file.as_deref());
            query_events(&path, lines, level.as_deref(), target.as_deref(), None)
        }
        TraceCommand::Query {
            limit,
            level,
            target,
            contains,
            file,
        } => {
            let path = config.resolve_trace_path(file.as_deref());
            query_events(
                &path,
                limit,
                level.as_deref(),
                target.as_deref(),
                contains.as_deref(),
            )
        }
        TraceCommand::Summary { limit, file } => {
            let path = config.resolve_trace_path(file.as_deref());
            summarize_events(&path, limit)
        }
    }
}

fn query_events(
    path: &Path,
    limit: usize,
    level: Option<&str>,
    target: Option<&str>,
    contains: Option<&str>,
) -> Result<CommandOutput> {
    let fetch_limit = if contains.is_some() {
        limit.saturating_mul(10).max(limit)
    } else {
        limit
    };
    let raw_events = TraceReader::query_recent(path, fetch_limit, level, target)
        .with_context(|| format!("failed reading trace file {}", path.display()))?;

    let needle = contains.map(|value| value.trim().to_ascii_lowercase());
    let mut redacted_events: Vec<TraceEvent> = raw_events
        .into_iter()
        .map(|event| event.redacted())
        .filter(|event| match needle.as_deref() {
            Some(substr) if !substr.is_empty() => {
                event.message.to_ascii_lowercase().contains(substr)
                    || event.target.to_ascii_lowercase().contains(substr)
            }
            _ => true,
        })
        .collect();

    if redacted_events.len() > limit {
        let drop_count = redacted_events.len() - limit;
        redacted_events.drain(..drop_count);
    }

    let text = if redacted_events.is_empty() {
        format!("No matching trace events in {}.", path.display())
    } else {
        redacted_events
            .iter()
            .map(format_trace_event)
            .collect::<Vec<_>>()
            .join("\n")
    };

    Ok(CommandOutput::with_json(
        text,
        json!({
            "path": path.display().to_string(),
            "count": redacted_events.len(),
            "redacted": true,
            "events": redacted_events,
        }),
    ))
}

fn summarize_events(path: &Path, limit: usize) -> Result<CommandOutput> {
    let events: Vec<TraceEvent> = TraceReader::query_recent(path, 10_000, None, None)
        .with_context(|| format!("failed reading trace file {}", path.display()))?
        .into_iter()
        .map(|event| event.redacted())
        .collect();

    let mut by_target: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_level: BTreeMap<String, usize> = BTreeMap::new();
    for event in &events {
        *by_target.entry(event.target.clone()).or_insert(0) += 1;
        *by_level.entry(event.level.clone()).or_insert(0) += 1;
    }

    let mut ranked: Vec<(String, usize)> = by_target.into_iter().collect();
    ranked.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    ranked.truncate(limit);

    let targets_json: Vec<Value> = ranked
        .iter()
        .map(|(target, count)| json!({ "target": target, "count": count }))
        .collect();

    let mut lines = vec![format!(
        "Trace summary for {} ({} events)",
        path.display(),
        events.len()
    )];
    for (target, count) in &ranked {
        lines.push(format!("  {count:>5}  {target}"));
    }

    Ok(CommandOutput::with_json(
        lines.join("\n"),
        json!({
            "path": path.display().to_string(),
            "eventCount": events.len(),
            "byLevel": by_level,
            "targets": targets_json,
        }),
    ))
}

fn format_trace_event(event: &TraceEvent) -> String {
    format!(
        "{}  {:5}  {}  {}",
        event.timestamp.to_rfc3339(),
        event.level.to_ascii_uppercase(),
        event.target,
        event.message,
    )
}
