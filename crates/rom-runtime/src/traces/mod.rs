//! Local redacted NDJSON diagnostic traces (`server.trace.ndjson`) and no-op analytics facade.
//!
//! Strictly local: zero outbound HTTP, OTLP, or remote trace export.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::monitor::redaction::{REDACTED, is_sensitive_key, redact_process_command};
use crate::{RuntimeError, RuntimeResult};

/// Canonical local diagnostic trace filename inside a Romulus state directory.
pub const SERVER_TRACE_FILE_NAME: &str = "server.trace.ndjson";

/// Default maximum size (10 MiB) of `server.trace.ndjson` before rotating to `.1`.
pub const DEFAULT_TRACE_MAX_BYTES: u64 = 10 * 1024 * 1024;

/// A single structured local diagnostic trace record persisted as one NDJSON line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceEvent {
    /// UTC timestamp when the trace event occurred.
    pub timestamp: DateTime<Utc>,
    /// Log/trace severity level (e.g. `"trace"`, `"debug"`, `"info"`, `"warn"`, `"error"`).
    pub level: String,
    /// Subsystem or module target (e.g. `"rom_server::ws"`).
    pub target: String,
    /// Human-readable event message (redacted before persistence).
    pub message: String,
    /// Optional local trace correlation identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    /// Optional local span identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span_id: Option<String>,
    /// Optional structured attributes (redacted before persistence).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, Value>,
}

impl TraceEvent {
    /// Creates a new trace event timestamped at `Utc::now()`.
    pub fn new(
        level: impl Into<String>,
        target: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            timestamp: Utc::now(),
            level: level.into().to_ascii_lowercase(),
            target: target.into(),
            message: message.into(),
            trace_id: None,
            span_id: None,
            fields: BTreeMap::new(),
        }
    }

    /// Creates an `"info"` level trace event.
    pub fn info(target: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new("info", target, message)
    }

    /// Creates a `"warn"` level trace event.
    pub fn warn(target: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new("warn", target, message)
    }

    /// Creates an `"error"` level trace event.
    pub fn error(target: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new("error", target, message)
    }

    /// Creates a `"debug"` level trace event.
    pub fn debug(target: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new("debug", target, message)
    }

    /// Attaches a structured key/value field to this trace event.
    pub fn with_field(mut self, key: impl Into<String>, value: Value) -> Self {
        self.fields.insert(key.into(), value);
        self
    }

    /// Attaches local trace and span identifiers to this trace event.
    pub fn with_trace_context(
        mut self,
        trace_id: impl Into<String>,
        span_id: impl Into<String>,
    ) -> Self {
        self.trace_id = Some(trace_id.into());
        self.span_id = Some(span_id.into());
        self
    }

    /// Returns a copy of this event with secrets redacted from the message and all structured fields.
    pub fn redacted(&self) -> Self {
        let fields = self
            .fields
            .iter()
            .map(|(key, value)| (key.clone(), redact_field_entry(key, value)))
            .collect();

        Self {
            timestamp: self.timestamp,
            level: self.level.clone(),
            target: self.target.clone(),
            message: redact_process_command(&self.message),
            trace_id: self.trace_id.clone(),
            span_id: self.span_id.clone(),
            fields,
        }
    }
}

fn redact_field_entry(key: &str, value: &Value) -> Value {
    if is_sensitive_key(key) {
        return Value::String(REDACTED.to_string());
    }
    redact_json_value(value)
}

fn redact_json_value(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(redact_process_command(text)),
        Value::Array(items) => Value::Array(items.iter().map(redact_json_value).collect()),
        Value::Object(map) => {
            let mut redacted = Map::with_capacity(map.len());
            for (key, entry) in map {
                redacted.insert(key.clone(), redact_field_entry(key, entry));
            }
            Value::Object(redacted)
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
    }
}

/// Strictly local NDJSON writer targeting `<state_dir>/server.trace.ndjson` with single-backup
/// (`.1`) size-bounded rotation and mandatory secret redaction.
#[derive(Debug)]
pub struct LocalTraceWriter {
    path: PathBuf,
    max_bytes: u64,
    lock: Mutex<()>,
}

impl LocalTraceWriter {
    /// Creates a trace writer writing to `<state_dir>/server.trace.ndjson`.
    pub fn in_state_dir(state_dir: &Path, max_bytes: u64) -> RuntimeResult<Self> {
        Self::new(state_dir.join(SERVER_TRACE_FILE_NAME), max_bytes)
    }

    /// Creates a trace writer writing to an explicit file path with a `max_bytes` rotation limit.
    pub fn new(path: impl Into<PathBuf>, max_bytes: u64) -> RuntimeResult<Self> {
        if max_bytes == 0 {
            return Err(RuntimeError::InvalidInput(
                "trace max_bytes must be greater than zero".into(),
            ));
        }
        let path = path.into();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        Ok(Self {
            path,
            max_bytes,
            lock: Mutex::new(()),
        })
    }

    /// Returns the active NDJSON trace file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the rotated backup file path (`<path>.1`).
    pub fn backup_path(&self) -> PathBuf {
        let mut os = self.path.as_os_str().to_os_string();
        os.push(".1");
        PathBuf::from(os)
    }

    /// Returns the configured maximum active file size before rotation.
    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// Redacts and appends a single [`TraceEvent`] line, rotating to `.1` if writing would exceed
    /// `max_bytes`.
    pub fn write_event(&self, event: &TraceEvent) -> RuntimeResult<()> {
        let _guard = self.lock.lock();

        let redacted = event.redacted();
        let mut line = serde_json::to_string(&redacted)?;
        line.push('\n');

        let current_len = match std::fs::metadata(&self.path) {
            Ok(meta) => meta.len(),
            Err(err) if err.kind() == ErrorKind::NotFound => 0,
            Err(err) => return Err(RuntimeError::Io(err)),
        };

        let incoming_len = u64::try_from(line.len()).unwrap_or(u64::MAX);
        if current_len > 0 && current_len.saturating_add(incoming_len) > self.max_bytes {
            self.rotate_locked()?;
        }

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        file.write_all(line.as_bytes())?;
        file.flush()?;
        Ok(())
    }

    fn rotate_locked(&self) -> RuntimeResult<()> {
        let backup = self.backup_path();
        if backup.exists() {
            std::fs::remove_file(&backup)?;
        }
        if self.path.exists() {
            std::fs::rename(&self.path, &backup)?;
        }
        Ok(())
    }
}

/// Reader for querying recent local [`TraceEvent`] records from an NDJSON trace file.
#[derive(Debug, Clone, Copy, Default)]
pub struct TraceReader;

impl TraceReader {
    /// Returns up to `limit` most recent matching [`TraceEvent`]s from `path` in chronological
    /// order, gracefully ignoring empty or partially written trailing lines.
    pub fn query_recent(
        path: &Path,
        limit: usize,
        level_filter: Option<&str>,
        target_prefix: Option<&str>,
    ) -> RuntimeResult<Vec<TraceEvent>> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let file = match File::open(path) {
            Ok(file) => file,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(RuntimeError::Io(err)),
        };

        let mut reader = BufReader::new(file);
        let mut raw_line = Vec::new();
        let mut recent = VecDeque::with_capacity(limit);

        loop {
            raw_line.clear();
            let read_bytes = reader.read_until(b'\n', &mut raw_line)?;
            if read_bytes == 0 {
                break;
            }

            let Ok(line) = std::str::from_utf8(&raw_line) else {
                continue;
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }

            let Ok(event) = serde_json::from_str::<TraceEvent>(trimmed) else {
                continue;
            };

            if let Some(expected_level) = level_filter
                && !event.level.eq_ignore_ascii_case(expected_level)
            {
                continue;
            }
            if let Some(prefix) = target_prefix
                && !event.target.starts_with(prefix)
            {
                continue;
            }

            if recent.len() == limit {
                recent.pop_front();
            }
            recent.push_back(event);
        }

        Ok(recent.into_iter().collect())
    }
}

/// Permanently disabled no-op product analytics facade honoring `docs/internals/08_product-analytics.md`.
///
/// Performs zero outbound network I/O, holds zero ingest keys, and never reads or writes
/// identity or provider auth files.
#[derive(Debug, Clone, Copy, Default)]
pub struct AnalyticsFacade;

impl AnalyticsFacade {
    /// Creates a new no-op analytics facade.
    pub const fn new() -> Self {
        Self
    }

    /// Always returns `false`: outbound product analytics are permanently stripped from Romulus.
    pub fn record(&self, _event: &str, _properties: Option<&Value>) -> bool {
        false
    }

    /// No-op flush: there is no outbound buffer or remote ingest transport.
    pub fn flush(&self) -> RuntimeResult<()> {
        Ok(())
    }

    /// Always returns `false`.
    pub const fn is_enabled(&self) -> bool {
        false
    }
}
