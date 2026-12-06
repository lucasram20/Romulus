//! Post-commit live stream: a bounded broadcast hub with delta coalescing and replay cursors.
//!
//! The hub only ever sees events that already committed, so a subscriber can never observe stream
//! state the database does not have. Rapid `TextDelta`/`ThinkingDelta` chunks merge inside a bounded
//! window; every lifecycle boundary flushes that window first, so a `TurnCompleted` or a
//! `CheckpointCaptured` can never arrive before the text it closes. Merged chunks keep the sequence
//! number of the chunk that opened them, which is what makes a replay cursor safe to resume from.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::{Map, Value};
use tokio::sync::broadcast;

use crate::error::{OrchestratorError, OrchestratorResult};

/// Coalescing window the Milestone 1 server uses for live deltas.
pub const DEFAULT_COALESCE_WINDOW: Duration = Duration::from_millis(50);

/// Cap on buffered deltas before the window flushes early.
pub const DEFAULT_MAX_PENDING_UPDATES: usize = 512;

/// Events the hub keeps for a reconnecting subscriber.
pub const DEFAULT_REPLAY_LIMIT: usize = 1024;

/// Maximum distinct thread/project aggregates tracked by the incremental shell change log.
pub const DEFAULT_MAX_SHELL_CHANGES: usize = 512;

/// Subscriber queue depth of the broadcast channel.
pub const DEFAULT_BROADCAST_CAPACITY: usize = 512;

/// Which streamed field a delta carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeltaField {
    /// Assistant message text.
    Text,
    /// Reasoning text.
    Thinking,
}

impl DeltaField {
    /// Key the merge uses to keep text and thinking chunks apart.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Thinking => "thinking",
        }
    }
}

/// What a live event tells a subscriber.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LiveEventKind {
    /// The thread shell changed.
    ThreadUpdated,
    /// A turn started running: a lifecycle boundary.
    RunStarted,
    /// A turn changed lifecycle state: a lifecycle boundary.
    RunUpdated,
    /// A turn finished, failed, or was stopped: a lifecycle boundary.
    RunCompleted,
    /// A turn item opened.
    ItemStarted,
    /// A turn item received streamed content.
    ItemDelta(DeltaField),
    /// A turn item changed.
    ItemUpdated,
    /// A turn item closed.
    ItemCompleted,
    /// A permission request changed state.
    RuntimeRequestUpdated,
    /// A checkpoint was captured: a lifecycle boundary.
    CheckpointCaptured,
    /// A subagent node changed.
    NodeUpdated,
    /// A workflow run changed.
    WorkflowRunUpdated,
    /// An effect was retired after process loss.
    EffectRetired,
    /// A replay-safe effect was requeued after process loss.
    EffectRequeued,
}

impl LiveEventKind {
    /// True when two adjacent events of this kind may merge into one.
    #[must_use]
    pub const fn is_coalescible(self) -> bool {
        matches!(self, Self::ItemDelta(_))
    }

    /// Stable name used in traces.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ThreadUpdated => "thread.updated",
            Self::RunStarted => "run.started",
            Self::RunUpdated => "run.updated",
            Self::RunCompleted => "run.completed",
            Self::ItemStarted => "item.started",
            Self::ItemDelta(DeltaField::Text) => "item.delta.text",
            Self::ItemDelta(DeltaField::Thinking) => "item.delta.thinking",
            Self::ItemUpdated => "item.updated",
            Self::ItemCompleted => "item.completed",
            Self::RuntimeRequestUpdated => "runtime-request.updated",
            Self::CheckpointCaptured => "checkpoint.captured",
            Self::NodeUpdated => "node.updated",
            Self::WorkflowRunUpdated => "workflow-run.updated",
            Self::EffectRetired => "effect.retired",
            Self::EffectRequeued => "effect.requeued",
        }
    }
}

/// One live event, as a subscriber receives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveEvent {
    /// Delivery order assigned by the hub. `0` before the hub emits the event.
    pub sequence: u64,
    /// Thread the event belongs to.
    pub thread_id: String,
    /// Turn the event belongs to.
    pub run_id: Option<String>,
    /// Turn item the event belongs to.
    pub item_id: Option<String>,
    /// What the event says.
    pub kind: LiveEventKind,
    /// Event payload, as JSON.
    pub payload: Value,
}

impl LiveEvent {
    /// A live event for one thread.
    #[must_use]
    pub fn new(thread_id: impl Into<String>, kind: LiveEventKind, payload: Value) -> Self {
        Self {
            sequence: 0,
            thread_id: thread_id.into(),
            run_id: None,
            item_id: None,
            kind,
            payload,
        }
    }

    /// Attaches the turn the event belongs to.
    #[must_use]
    pub fn with_run(mut self, run_id: Option<&str>) -> Self {
        self.run_id = run_id.map(ToOwned::to_owned);
        self
    }

    /// Attaches the turn item the event belongs to.
    #[must_use]
    pub fn with_item(mut self, item_id: Option<&str>) -> Self {
        self.item_id = item_id.map(ToOwned::to_owned);
        self
    }

    /// A text delta for one turn item.
    #[must_use]
    pub fn text_delta(
        thread_id: &str,
        run_id: Option<&str>,
        item_id: &str,
        delta: &str,
        field: DeltaField,
    ) -> Self {
        let mut payload = Map::new();
        payload.insert("turnItemId".to_owned(), Value::String(item_id.to_owned()));
        payload.insert("textDelta".to_owned(), Value::String(delta.to_owned()));
        payload.insert(
            "textLength".to_owned(),
            Value::from(delta.chars().count() as u64),
        );
        Self::new(
            thread_id,
            LiveEventKind::ItemDelta(field),
            Value::Object(payload),
        )
        .with_run(run_id)
        .with_item(Some(item_id))
    }

    /// True when both events describe the same streamed field of the same turn item.
    #[must_use]
    pub fn same_delta_lane(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.thread_id == other.thread_id
            && self.run_id == other.run_id
            && self.item_id == other.item_id
    }
}

/// Merges `incoming` into `existing` when both are deltas on the same lane.
///
/// Returns `false` when the two events must stay separate, so the caller can start a new buffer.
fn merge_delta(existing: &mut LiveEvent, incoming: &LiveEvent) -> bool {
    if !existing.same_delta_lane(incoming) {
        return false;
    }
    let Some(incoming_text) = incoming.payload.get("textDelta").and_then(Value::as_str) else {
        return false;
    };
    let Value::Object(existing_fields) = &mut existing.payload else {
        return false;
    };
    let mut merged = existing_fields
        .get("textDelta")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    merged.push_str(incoming_text);
    existing_fields.insert(
        "textLength".to_owned(),
        Value::from(merged.chars().count() as u64),
    );
    existing_fields.insert("textDelta".to_owned(), Value::String(merged));
    true
}

/// Buffers coalescible deltas and flushes them at the next boundary, the window, or the cap.
#[derive(Debug, Clone)]
pub struct Coalescer {
    window: Option<Duration>,
    max_pending: usize,
    pending: Vec<LiveEvent>,
}

impl Coalescer {
    /// A coalescer that flushes immediately when `window` is `None`.
    #[must_use]
    pub fn new(window: Option<Duration>, max_pending: usize) -> Self {
        Self {
            window,
            max_pending: max_pending.max(1),
            pending: Vec::new(),
        }
    }

    /// Offers one event and returns everything that is ready to deliver, in order.
    pub fn push(&mut self, event: LiveEvent) -> Vec<LiveEvent> {
        if !event.kind.is_coalescible() {
            let mut ready = self.flush();
            ready.push(event);
            return ready;
        }
        let merged = match self.pending.last_mut() {
            Some(existing) => merge_delta(existing, &event),
            None => false,
        };
        if !merged {
            self.pending.push(event);
        }
        if self.window.is_none() || self.pending.len() >= self.max_pending {
            return self.flush();
        }
        Vec::new()
    }

    /// Takes everything buffered so far.
    pub fn flush(&mut self) -> Vec<LiveEvent> {
        std::mem::take(&mut self.pending)
    }

    /// How many deltas are buffered.
    #[must_use]
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// True when something is buffered.
    #[must_use]
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }
}

/// Coalesces a whole batch, flushing at every lifecycle boundary.
///
/// Adjacent same-lane deltas merge; anything else closes the run of deltas before it, so ordering is
/// preserved exactly as the caller supplied it.
#[must_use]
pub fn coalesce_deltas(events: impl IntoIterator<Item = LiveEvent>) -> Vec<LiveEvent> {
    let mut coalescer = Coalescer::new(Some(DEFAULT_COALESCE_WINDOW), usize::MAX);
    let mut ready = Vec::new();
    for event in events {
        ready.extend(coalescer.push(event));
    }
    ready.extend(coalescer.flush());
    ready
}

/// How much history the hub keeps and how long it waits before flushing deltas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamConfig {
    /// Coalescing window; `None` delivers every event immediately.
    pub coalesce_window: Option<Duration>,
    /// Subscriber queue depth.
    pub broadcast_capacity: usize,
    /// Buffered deltas before an early flush.
    pub max_pending_updates: usize,
    /// Events kept for replay.
    pub replay_limit: usize,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            coalesce_window: Some(DEFAULT_COALESCE_WINDOW),
            broadcast_capacity: DEFAULT_BROADCAST_CAPACITY,
            max_pending_updates: DEFAULT_MAX_PENDING_UPDATES,
            replay_limit: DEFAULT_REPLAY_LIMIT,
        }
    }
}

/// One coalesced shell change entry for a single aggregate (thread or project).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellChangeEntry {
    /// Stable aggregate key (e.g. `thread:<id>`).
    pub aggregate_key: String,
    /// Thread or project identifier associated with the change.
    pub thread_id: String,
    /// Latest hub sequence affecting this aggregate.
    pub sequence: u64,
    /// Latest non-transcript sequence for subagent-filtered shell streams.
    pub subagent_sequence: u64,
    /// Last live event kind observed for this aggregate.
    pub kind: LiveEventKind,
}

/// Bounded delta window returned when catching up a shell stream past the raw event replay cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellChangesWindow {
    /// Highest sequence covered by this delta window.
    pub through_sequence: u64,
    /// Changed aggregates after the requested cursor, ordered oldest-first by sequence.
    pub changes: Vec<ShellChangeEntry>,
}

/// How a shell stream subscriber should catch up from a cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellResumePlan {
    /// Short gap: replay the exact raw event window.
    Events(ReplayWindow),
    /// Long gap within the bounded aggregate log: refresh only the changed aggregates.
    Changes(ShellChangesWindow),
    /// Cursor is older than the change log can vouch for: reload full shell snapshot.
    Snapshot { head: u64 },
}

/// Bounded map keeping the latest sequence for the most recently changed aggregates.
///
/// Busy hosts can exceed the raw event replay buffer during a long gap while only touching a
/// handful of threads; this log lets reconnecting clients catch up incrementally instead of
/// reloading every Home thread.
#[derive(Debug, Clone)]
pub struct ShellChangeLog {
    max_changes: usize,
    by_key: HashMap<String, u64>,
    by_sequence: BTreeMap<u64, ShellChangeEntry>,
    head: Option<u64>,
    covered_after: u64,
}

impl ShellChangeLog {
    /// Builds an empty bounded shell change log.
    #[must_use]
    pub fn new(max_changes: usize) -> Self {
        Self {
            max_changes: max_changes.max(1),
            by_key: HashMap::new(),
            by_sequence: BTreeMap::new(),
            head: None,
            covered_after: u64::MAX,
        }
    }

    /// True for transcript-only events that subagent shell rows skip.
    #[must_use]
    pub fn is_subagent_transcript_event(kind: LiveEventKind) -> bool {
        matches!(
            kind,
            LiveEventKind::ItemDelta(_) | LiveEventKind::ItemUpdated | LiveEventKind::NodeUpdated
        )
    }

    /// Records one committed event in monotonic sequence order.
    pub fn record(&mut self, event: &LiveEvent) {
        let seq = event.sequence;
        match self.head {
            None => {
                self.covered_after = seq.saturating_sub(1);
            }
            Some(prev_head) if seq != prev_head.saturating_add(1) => {
                self.covered_after = self.covered_after.max(seq.saturating_sub(1)).max(prev_head);
                if seq <= prev_head {
                    return;
                }
            }
            Some(_) => {}
        }
        self.head = Some(seq);

        let key = format!("thread:{}", event.thread_id);
        let prev_entry = self
            .by_key
            .remove(&key)
            .and_then(|old_seq| self.by_sequence.remove(&old_seq));
        let subagent_sequence = if Self::is_subagent_transcript_event(event.kind) {
            prev_entry.map_or(0, |prev| prev.subagent_sequence)
        } else {
            seq
        };
        let entry = ShellChangeEntry {
            aggregate_key: key.clone(),
            thread_id: event.thread_id.clone(),
            sequence: seq,
            subagent_sequence,
            kind: event.kind,
        };
        self.by_key.insert(key, seq);
        self.by_sequence.insert(seq, entry);

        while self.by_sequence.len() > self.max_changes {
            if let Some((oldest_seq, oldest)) = self.by_sequence.pop_first() {
                self.by_key.remove(&oldest.aggregate_key);
                self.covered_after = self.covered_after.max(oldest_seq);
            }
        }
    }

    /// Returns every aggregate changed strictly after `after_sequence`, or `None` when
    /// eviction or a sequence gap prevents vouching for every change since `after_sequence`.
    #[must_use]
    pub fn changes_after(&self, after_sequence: u64) -> Option<ShellChangesWindow> {
        let head = self.head?;
        if after_sequence < self.covered_after || after_sequence > head {
            return None;
        }
        let changes = self
            .by_sequence
            .range(after_sequence.saturating_add(1)..)
            .map(|(_, entry)| entry.clone())
            .collect();
        Some(ShellChangesWindow {
            through_sequence: head,
            changes,
        })
    }
}

/// A bounded replay window for a reconnecting subscriber.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayWindow {
    /// Cursor the subscriber asked for.
    pub cursor: u64,
    /// Highest sequence the hub has emitted.
    pub head: u64,
    /// True when events between `cursor` and the oldest retained event are gone.
    pub truncated: bool,
    /// Retained events after `cursor`, in delivery order.
    pub items: Vec<LiveEvent>,
}

/// A subscriber's view of the live stream.
pub struct LiveSubscriber {
    receiver: broadcast::Receiver<LiveEvent>,
}

impl LiveSubscriber {
    /// Next event, skipping the gap a slow subscriber missed.
    ///
    /// Returns `None` once the hub is gone.
    pub async fn recv(&mut self) -> Option<LiveEvent> {
        loop {
            match self.receiver.recv().await {
                Ok(event) => return Some(event),
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

struct HubInner {
    sender: broadcast::Sender<LiveEvent>,
    coalescer: Mutex<Coalescer>,
    recent: Mutex<VecDeque<LiveEvent>>,
    shell_changes: Mutex<ShellChangeLog>,
    head: AtomicU64,
    generation: AtomicU64,
    replay_limit: usize,
    window: Option<Duration>,
}

/// The shell-level fan-out hub every subscriber shares.
#[derive(Clone)]
pub struct LiveStreamHub {
    inner: Arc<HubInner>,
}

impl std::fmt::Debug for LiveStreamHub {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LiveStreamHub")
            .field("head", &self.head())
            .field("window", &self.inner.window)
            .finish_non_exhaustive()
    }
}

impl LiveStreamHub {
    /// Builds a hub with `config`.
    #[must_use]
    pub fn new(config: StreamConfig) -> Self {
        let (sender, _receiver) = broadcast::channel(config.broadcast_capacity.max(1));
        Self {
            inner: Arc::new(HubInner {
                sender,
                coalescer: Mutex::new(Coalescer::new(
                    config.coalesce_window,
                    config.max_pending_updates,
                )),
                recent: Mutex::new(VecDeque::new()),
                shell_changes: Mutex::new(ShellChangeLog::new(DEFAULT_MAX_SHELL_CHANGES)),
                head: AtomicU64::new(0),
                generation: AtomicU64::new(0),
                replay_limit: config.replay_limit.max(1),
                window: config.coalesce_window,
            }),
        }
    }

    /// A hub that never coalesces, which is what tests and single-subscriber tools want.
    #[must_use]
    pub fn immediate() -> Self {
        Self::new(StreamConfig {
            coalesce_window: None,
            ..StreamConfig::default()
        })
    }

    /// Subscribes to everything published from now on.
    #[must_use]
    pub fn subscribe(&self) -> LiveSubscriber {
        LiveSubscriber {
            receiver: self.inner.sender.subscribe(),
        }
    }

    /// Highest sequence emitted so far.
    #[must_use]
    pub fn head(&self) -> u64 {
        self.inner.head.load(Ordering::SeqCst)
    }

    /// Deltas currently buffered behind the coalescing window.
    #[must_use]
    pub fn pending_len(&self) -> usize {
        self.inner.coalescer.lock().pending_len()
    }

    /// Publishes a commit's events, returning what was delivered immediately.
    pub fn publish(&self, events: impl IntoIterator<Item = LiveEvent>) -> Vec<LiveEvent> {
        let mut ready = Vec::new();
        {
            let mut coalescer = self.inner.coalescer.lock();
            for event in events {
                ready.extend(coalescer.push(event));
            }
        }
        let emitted = emit(&self.inner, ready);
        self.schedule_flush();
        emitted
    }

    /// Delivers whatever the window is still holding. Called by the window timer and by tests.
    pub fn flush_pending(&self) -> Vec<LiveEvent> {
        let ready = self.inner.coalescer.lock().flush();
        emit(&self.inner, ready)
    }

    /// Retained events after `cursor`.
    ///
    /// # Errors
    ///
    /// Returns [`OrchestratorError::StreamCursorAhead`] when `cursor` is past the head, which means
    /// the subscriber is not talking to the hub it thinks it is.
    pub fn replay_after(&self, cursor: u64) -> OrchestratorResult<ReplayWindow> {
        let head = self.head();
        if cursor > head {
            return Err(OrchestratorError::StreamCursorAhead { cursor, head });
        }
        let recent = self.inner.recent.lock();
        let items: Vec<LiveEvent> = recent
            .iter()
            .filter(|event| event.sequence > cursor)
            .cloned()
            .collect();
        let truncated = recent
            .front()
            .is_some_and(|event| event.sequence > cursor.saturating_add(1));
        Ok(ReplayWindow {
            cursor,
            head,
            truncated,
            items,
        })
    }

    /// Returns bounded aggregate changes after `cursor`, when the shell change log still covers it.
    #[must_use]
    pub fn shell_changes_after(&self, cursor: u64) -> Option<ShellChangesWindow> {
        self.inner.shell_changes.lock().changes_after(cursor)
    }

    /// Plans incremental catch-up for a reconnecting shell subscriber.
    ///
    /// Short gaps replay raw events; longer gaps over the raw replay limit fall back to the
    /// bounded per-aggregate change log before forcing a full snapshot reload.
    ///
    /// # Errors
    ///
    /// Returns [`OrchestratorError::StreamCursorAhead`] when `cursor` is past the head.
    pub fn plan_shell_resume(&self, cursor: u64) -> OrchestratorResult<ShellResumePlan> {
        let window = self.replay_after(cursor)?;
        if !window.truncated {
            return Ok(ShellResumePlan::Events(window));
        }
        let head = window.head;
        if let Some(changes) = self.shell_changes_after(cursor)
            && changes.through_sequence >= head
        {
            return Ok(ShellResumePlan::Changes(changes));
        }
        Ok(ShellResumePlan::Snapshot { head })
    }

    /// Arms the window timer when deltas are buffered.
    fn schedule_flush(&self) {
        let Some(window) = self.inner.window else {
            return;
        };
        if !self.inner.coalescer.lock().has_pending() {
            self.inner.generation.fetch_add(1, Ordering::SeqCst);
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            // No runtime to wait on: deliver now rather than leave deltas stuck behind a window.
            self.flush_pending();
            return;
        };
        let generation = self.inner.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let weak = Arc::downgrade(&self.inner);
        // Detached on purpose: the hub owns the flush, and a timer for an older generation exits
        // immediately.
        let _flush_task = handle.spawn(async move {
            tokio::time::sleep(window).await;
            let Some(inner) = weak.upgrade() else {
                return;
            };
            if inner.generation.load(Ordering::SeqCst) != generation {
                return;
            }
            let ready = inner.coalescer.lock().flush();
            emit(&inner, ready);
        });
    }
}

/// Assigns sequences to `ready`, broadcasts it, and records it for replay.
fn emit(inner: &HubInner, ready: Vec<LiveEvent>) -> Vec<LiveEvent> {
    if ready.is_empty() {
        return Vec::new();
    }
    let mut emitted = Vec::with_capacity(ready.len());
    for mut event in ready {
        event.sequence = inner.head.fetch_add(1, Ordering::SeqCst) + 1;
        // A hub with no subscriber yet is normal, so a send that finds nobody is not an error.
        let _ = inner.sender.send(event.clone());
        emitted.push(event);
    }
    let mut recent = inner.recent.lock();
    let mut shell_changes = inner.shell_changes.lock();
    for event in &emitted {
        shell_changes.record(event);
        recent.push_back(event.clone());
    }
    while recent.len() > inner.replay_limit {
        recent.pop_front();
    }
    emitted
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn shell_change_log_serves_long_gap_resumes_without_full_snapshot_reload() {
        let hub = LiveStreamHub::new(StreamConfig {
            coalesce_window: None,
            broadcast_capacity: 64,
            max_pending_updates: 64,
            replay_limit: 4,
        });

        hub.publish([LiveEvent::new(
            "thr-initial",
            LiveEventKind::ThreadUpdated,
            json!({}),
        )]);
        let cursor = hub.head();

        // Emit more events than `replay_limit` on a single busy thread.
        for idx in 0..10 {
            hub.publish([LiveEvent::new(
                "thr-busy",
                LiveEventKind::RunUpdated,
                json!({ "tick": idx }),
            )]);
        }

        let replay = hub.replay_after(cursor).expect("replay window");
        assert!(replay.truncated, "raw event buffer must have wrapped");

        match hub.plan_shell_resume(cursor).expect("resume plan") {
            ShellResumePlan::Changes(window) => {
                assert_eq!(window.through_sequence, hub.head());
                assert_eq!(window.changes.len(), 1);
                assert_eq!(window.changes[0].thread_id, "thr-busy");
                assert_eq!(window.changes[0].sequence, hub.head());
            }
            other => panic!("expected incremental Changes resume plan, got {other:?}"),
        }
    }

    #[test]
    fn shell_change_log_falls_back_to_snapshot_after_eviction() {
        let mut log = ShellChangeLog::new(2);
        for (seq, tid) in [(1, "thr-1"), (2, "thr-2"), (3, "thr-3")] {
            let mut event = LiveEvent::new(tid, LiveEventKind::ThreadUpdated, json!({}));
            event.sequence = seq;
            log.record(&event);
        }
        // thr-1 (seq 1) was evicted, so cursor 0 cannot be served incrementally.
        assert!(log.changes_after(0).is_none());
        let after_one = log.changes_after(1).expect("cursor 1 still covered");
        assert_eq!(after_one.through_sequence, 3);
        assert_eq!(after_one.changes.len(), 2);
        assert_eq!(after_one.changes[0].thread_id, "thr-2");
        assert_eq!(after_one.changes[1].thread_id, "thr-3");
    }
}
