//! The `orchestration_v2_events` append-only log.
//!
//! Every state change in the V2 orchestrator is an event. [`append`] is the only writer; readers
//! replay a bounded window with [`replay`] so a reconnect never streams the whole history.

use rusqlite::types::Value;
use rusqlite::{Connection, params_from_iter};

use crate::error::{SqlResultExt, StorageResult};

/// Replay window used when a caller does not ask for one.
pub const DEFAULT_REPLAY_LIMIT: u32 = 200;

/// Hard cap on a single replay window. A client that fell further behind must page.
pub const MAX_REPLAY_LIMIT: u32 = 1000;

/// An event about to be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEvent<'a> {
    /// Caller-supplied stable event id (`UNIQUE` in the table, so re-appends are rejected).
    pub event_id: &'a str,
    /// Command that produced the event, when one did.
    pub command_id: Option<&'a str>,
    /// Thread the event belongs to.
    pub thread_id: &'a str,
    /// Run (turn) the event belongs to, when one did.
    pub run_id: Option<&'a str>,
    /// Orchestration node the event belongs to, when one did.
    pub node_id: Option<&'a str>,
    /// Provider that produced the raw event, when one did.
    pub provider: Option<&'a str>,
    /// Provider-supplied raw event id, when one did.
    pub raw_event_id: Option<&'a str>,
    /// Concrete event type, e.g. `thread.created` or `turn.item.updated`.
    pub event_type: &'a str,
    /// ISO-8601 occurrence time.
    pub occurred_at: &'a str,
    /// Event payload, already serialized as JSON.
    pub payload_json: &'a str,
    /// Provider driver (`codex`, `acp`, ...) when the event came from a driver.
    pub driver: Option<&'a str>,
    /// Provider instance the event came from, when one did.
    pub provider_instance_id: Option<&'a str>,
}

impl<'a> NewEvent<'a> {
    /// Builds an event with only the fields a caller always has.
    #[must_use]
    pub fn new(
        event_id: &'a str,
        thread_id: &'a str,
        event_type: &'a str,
        occurred_at: &'a str,
        payload_json: &'a str,
    ) -> Self {
        Self {
            event_id,
            command_id: None,
            thread_id,
            run_id: None,
            node_id: None,
            provider: None,
            raw_event_id: None,
            event_type,
            occurred_at,
            payload_json,
            driver: None,
            provider_instance_id: None,
        }
    }
}

/// A stored event, as replayed to the orchestrator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredEvent {
    /// Monotonic log position.
    pub sequence: i64,
    /// Caller-supplied stable event id.
    pub event_id: String,
    /// Command that produced the event.
    pub command_id: Option<String>,
    /// Thread the event belongs to.
    pub thread_id: String,
    /// Run the event belongs to.
    pub run_id: Option<String>,
    /// Orchestration node the event belongs to.
    pub node_id: Option<String>,
    /// Provider that produced the raw event.
    pub provider: Option<String>,
    /// Provider-supplied raw event id.
    pub raw_event_id: Option<String>,
    /// Concrete event type.
    pub event_type: String,
    /// ISO-8601 occurrence time.
    pub occurred_at: String,
    /// Event payload as stored JSON.
    pub payload_json: String,
    /// Provider driver.
    pub driver: Option<String>,
    /// Provider instance the event came from.
    pub provider_instance_id: Option<String>,
}

/// A bounded replay window: everything after `after_sequence`, at most `limit` events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventQuery<'a> {
    /// Return events strictly after this sequence. `0` starts from the beginning.
    pub after_sequence: i64,
    /// Window size, clamped to `1..=MAX_REPLAY_LIMIT`.
    pub limit: u32,
    /// Restrict to one thread.
    pub thread_id: Option<&'a str>,
    /// Restrict to one event type.
    pub event_type: Option<&'a str>,
}

impl Default for EventQuery<'_> {
    fn default() -> Self {
        Self {
            after_sequence: 0,
            limit: DEFAULT_REPLAY_LIMIT,
            thread_id: None,
            event_type: None,
        }
    }
}

impl<'a> EventQuery<'a> {
    /// A window starting after `after_sequence`.
    #[must_use]
    pub fn after(after_sequence: i64) -> Self {
        Self {
            after_sequence,
            ..Self::default()
        }
    }

    /// Restricts the window to one thread.
    #[must_use]
    pub fn thread(mut self, thread_id: &'a str) -> Self {
        self.thread_id = Some(thread_id);
        self
    }

    /// Sets the window size.
    #[must_use]
    pub fn with_limit(mut self, limit: u32) -> Self {
        self.limit = limit;
        self
    }
}

/// Appends one event and returns its log position.
pub fn append(connection: &Connection, event: &NewEvent<'_>) -> StorageResult<i64> {
    connection
        .query_row(
            "INSERT INTO orchestration_v2_events (
                 event_id, command_id, thread_id, run_id, node_id, provider, raw_event_id,
                 event_type, occurred_at, payload_json, driver, provider_instance_id
             ) VALUES (:event_id, :command_id, :thread_id, :run_id, :node_id, :provider,
                       :raw_event_id, :event_type, :occurred_at, :payload_json, :driver,
                       :provider_instance_id)
             RETURNING sequence",
            rusqlite::named_params! {
                ":event_id": event.event_id,
                ":command_id": event.command_id,
                ":thread_id": event.thread_id,
                ":run_id": event.run_id,
                ":node_id": event.node_id,
                ":provider": event.provider,
                ":raw_event_id": event.raw_event_id,
                ":event_type": event.event_type,
                ":occurred_at": event.occurred_at,
                ":payload_json": event.payload_json,
                ":driver": event.driver,
                ":provider_instance_id": event.provider_instance_id,
            },
            |row| row.get(0),
        )
        .sql("append orchestration event")
}

/// Appends several events, returning their log positions in order.
pub fn append_all(connection: &Connection, events: &[NewEvent<'_>]) -> StorageResult<Vec<i64>> {
    events
        .iter()
        .map(|event| append(connection, event))
        .collect()
}

/// The highest log position, or `0` when the log is empty.
pub fn latest_sequence(connection: &Connection) -> StorageResult<i64> {
    let sequence: i64 = connection
        .query_row(
            "SELECT COALESCE(MAX(sequence), 0) FROM orchestration_v2_events",
            [],
            |row| row.get(0),
        )
        .sql("read latest event sequence")?;
    Ok(sequence)
}

/// Total number of events in the log.
pub fn count(connection: &Connection) -> StorageResult<i64> {
    let count: i64 = connection
        .query_row("SELECT COUNT(*) FROM orchestration_v2_events", [], |row| {
            row.get(0)
        })
        .sql("count orchestration events")?;
    Ok(count)
}

/// Replays a bounded window of events in ascending sequence order.
pub fn replay(connection: &Connection, query: &EventQuery<'_>) -> StorageResult<Vec<StoredEvent>> {
    let limit = i64::from(query.limit.clamp(1, MAX_REPLAY_LIMIT));
    let mut sql = String::from(
        "SELECT sequence, event_id, command_id, thread_id, run_id, node_id, provider, raw_event_id,
                event_type, occurred_at, payload_json, driver, provider_instance_id
         FROM orchestration_v2_events
         WHERE sequence > ?",
    );
    let mut arguments = vec![Value::Integer(query.after_sequence)];
    if let Some(thread_id) = query.thread_id {
        sql.push_str(" AND thread_id = ?");
        arguments.push(Value::Text(thread_id.to_owned()));
    }
    if let Some(event_type) = query.event_type {
        sql.push_str(" AND event_type = ?");
        arguments.push(Value::Text(event_type.to_owned()));
    }
    sql.push_str(" ORDER BY sequence ASC LIMIT ?");
    arguments.push(Value::Integer(limit));

    let mut statement = connection.prepare(&sql).sql("prepare event replay")?;
    let rows = statement
        .query_map(params_from_iter(arguments), |row| {
            Ok(StoredEvent {
                sequence: row.get("sequence")?,
                event_id: row.get("event_id")?,
                command_id: row.get("command_id")?,
                thread_id: row.get("thread_id")?,
                run_id: row.get("run_id")?,
                node_id: row.get("node_id")?,
                provider: row.get("provider")?,
                raw_event_id: row.get("raw_event_id")?,
                event_type: row.get("event_type")?,
                occurred_at: row.get("occurred_at")?,
                payload_json: row.get("payload_json")?,
                driver: row.get("driver")?,
                provider_instance_id: row.get("provider_instance_id")?,
            })
        })
        .sql("replay orchestration events")?;

    let mut events = Vec::new();
    for row in rows {
        events.push(row.sql("decode orchestration event")?);
    }
    Ok(events)
}
