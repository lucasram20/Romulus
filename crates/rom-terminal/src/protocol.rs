//! Terminal output streaming protocol: wire-compatible events, UTF-8 carry
//! decoding, and bounded windowed output delivery.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::{Bytes, BytesMut};
use serde::{Deserialize, Serialize};

/// Upper bound (inclusive) for terminal column counts on the wire.
pub const MAX_TERMINAL_COLS: u16 = 1000;
/// Upper bound (inclusive) for terminal row counts on the wire.
pub const MAX_TERMINAL_ROWS: u16 = 500;

/// Maximum number of pending output chunks before a batch flushes.
pub const MAX_PENDING_CHUNKS: usize = 8;
/// Maximum number of pending output bytes before a batch flushes.
pub const MAX_PENDING_BYTES: usize = 64 * 1024;
/// Flat envelope charge per event so tiny payloads cannot bypass byte budgets.
pub const EVENT_OVERHEAD: usize = 128;
/// Output that follows an emission this closely waits and rides along in one
/// batch, so a PTY delivering one line per callback is not sent one frame per line.
pub const OUTPUT_WINDOW: Duration = Duration::from_millis(2);
/// Hard cap on bytes buffered for one subscriber; beyond it pending output is dropped.
pub const MAX_QUEUED_OUTPUT: usize = 8 * 1024 * 1024;
/// Coalescing window for terminal diagnostic trace events so busy terminals cannot flood trace logs.
pub const TRACE_COALESCE_INTERVAL: Duration = Duration::from_secs(5);
/// Maximum terminal diagnostic trace events emitted within one [`TRACE_COALESCE_INTERVAL`].
pub const MAX_TRACE_EVENTS_PER_WINDOW: usize = 4;

/// Decision returned by [`TerminalTraceLimiter::record`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalTraceDecision {
    /// Emit this trace event, carrying the count/bytes of any suppressed events since last emit.
    Emit {
        coalesced_events: u64,
        coalesced_bytes: u64,
    },
    /// Suppress this trace event and roll its count/bytes into the next window summary.
    Suppress,
}

/// Bounded coalescing limiter preventing a busy terminal from flooding local trace logs.
#[derive(Debug, Clone)]
pub struct TerminalTraceLimiter {
    window: Duration,
    max_events_per_window: usize,
    window_started_at: Option<Instant>,
    emitted_in_window: usize,
    suppressed_events: u64,
    suppressed_bytes: u64,
}

impl TerminalTraceLimiter {
    /// Creates a trace limiter with explicit window and per-window event cap.
    #[must_use]
    pub fn new(window: Duration, max_events_per_window: usize) -> Self {
        Self {
            window,
            max_events_per_window: max_events_per_window.max(1),
            window_started_at: None,
            emitted_in_window: 0,
            suppressed_events: 0,
            suppressed_bytes: 0,
        }
    }

    /// Creates a limiter using [`TRACE_COALESCE_INTERVAL`] and [`MAX_TRACE_EVENTS_PER_WINDOW`].
    #[must_use]
    pub fn default_bounded() -> Self {
        Self::new(TRACE_COALESCE_INTERVAL, MAX_TRACE_EVENTS_PER_WINDOW)
    }

    /// Records one candidate trace event at `now` covering `bytes` of output.
    pub fn record(&mut self, now: Instant, bytes: u64) -> TerminalTraceDecision {
        let reset = match self.window_started_at {
            None => true,
            Some(started) => now.saturating_duration_since(started) >= self.window,
        };
        if reset {
            self.window_started_at = Some(now);
            self.emitted_in_window = 0;
        }
        if self.emitted_in_window < self.max_events_per_window {
            self.emitted_in_window += 1;
            let coalesced_events = self.suppressed_events;
            let coalesced_bytes = self.suppressed_bytes;
            self.suppressed_events = 0;
            self.suppressed_bytes = 0;
            TerminalTraceDecision::Emit {
                coalesced_events,
                coalesced_bytes,
            }
        } else {
            self.suppressed_events = self.suppressed_events.saturating_add(1);
            self.suppressed_bytes = self.suppressed_bytes.saturating_add(bytes);
            TerminalTraceDecision::Suppress
        }
    }
}

/// Terminal grid dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalDimensions {
    /// Column count.
    pub cols: u16,
    /// Row count.
    pub rows: u16,
}

impl TerminalDimensions {
    /// Validates dimensions against the protocol bounds (1..=1000 cols, 1..=500 rows).
    ///
    /// # Errors
    /// Returns [`crate::error::TerminalError::InvalidDimensions`] when either
    /// bound is violated.
    pub fn validated(self) -> Result<Self, crate::error::TerminalError> {
        if self.cols == 0
            || self.cols > MAX_TERMINAL_COLS
            || self.rows == 0
            || self.rows > MAX_TERMINAL_ROWS
        {
            Err(crate::error::TerminalError::InvalidDimensions {
                cols: self.cols,
                rows: self.rows,
            })
        } else {
            Ok(self)
        }
    }
}

/// Lifecycle status of a terminal session, mirroring the wire contract's
/// `TerminalSessionStatus` literals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalStatus {
    /// The shell process is being spawned.
    Starting,
    /// The shell is running.
    Running,
    /// The shell exited.
    Exited,
    /// The shell failed to start or the session hit an unrecoverable error.
    Error,
}

/// Point-in-time view of a terminal session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSnapshot {
    /// Owning thread id (client-chosen).
    pub thread_id: String,
    /// Terminal id within the thread (client-chosen).
    pub terminal_id: String,
    /// Working directory the shell was spawned in.
    pub cwd: String,
    /// Lifecycle status.
    pub status: TerminalStatus,
    /// Shell process id, once known.
    pub pid: Option<u32>,
    /// Current column count.
    pub cols: u16,
    /// Current row count.
    pub rows: u16,
    /// Retained scrollback text (UTF-8, lossy at capacity-cut boundaries).
    pub history: String,
    /// Total bytes ever produced by the PTY stream (monotonic).
    pub byte_offset: u64,
    /// Bytes lost to capacity eviction or clears.
    pub dropped_bytes: u64,
    /// Exit code, once the shell exited.
    pub exit_code: Option<i32>,
    /// Signal name that terminated the shell, when reported by the platform.
    pub exit_signal: Option<String>,
    /// Monotonic per-session event sequence.
    pub sequence: u64,
    /// Update time as milliseconds since the Unix epoch.
    pub updated_at_epoch_ms: u64,
}

impl TerminalSnapshot {
    /// Update time formatted as ISO-8601 UTC, matching the wire contract's
    /// `updatedAt` string field.
    #[must_use]
    pub fn updated_at_iso(&self) -> String {
        iso8601_from_epoch_ms(self.updated_at_epoch_ms)
    }
}

/// Streaming terminal event, wire-compatible with
/// `packages/contracts/src/terminal.ts` (`TerminalAttachStreamEvent`).
///
/// The `output` event carries both the exact raw bytes (`data`) and, when the
/// covered stream range is representable as UTF-8, its decoded text (`text`).
/// JSON encoding of `data` follows the contract's `data: string` shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum TerminalEvent {
    /// The terminal started; carries the initial snapshot.
    Started {
        /// Point-in-time session state.
        snapshot: TerminalSnapshot,
    },
    /// Raw PTY output. `data` holds the exact bytes; `text` is `Some` only when
    /// the covered stream range decodes to UTF-8 without replacement.
    Output {
        /// Exact raw bytes emitted by the PTY.
        #[serde(with = "utf8_bytes")]
        data: Bytes,
        /// UTF-8 rendering of the covered stream range, when exact.
        text: Option<String>,
        /// Stream offset of the first byte in `data`.
        offset: u64,
    },
    /// The terminal grid was resized.
    Resized {
        /// New column count.
        cols: u16,
        /// New row count.
        rows: u16,
    },
    /// The scrollback buffer was cleared.
    Cleared,
    /// The shell exited.
    Exited {
        /// Process exit code, when known.
        exit_code: Option<i32>,
        /// Signal name, when the platform reported one.
        exit_signal: Option<String>,
    },
    /// A non-fatal failure worth surfacing to viewers.
    Error {
        /// Human-readable failure description.
        message: String,
    },
}

impl TerminalEvent {
    /// Approximate encoded size, charging a flat envelope so byte budgets
    /// cannot be bypassed by small events with large payloads.
    #[must_use]
    pub fn encoded_size(&self) -> usize {
        EVENT_OVERHEAD
            + match self {
                Self::Output { data, .. } => data.len(),
                Self::Error { message } => message.len(),
                Self::Started { snapshot } => snapshot.history.len(),
                Self::Resized { .. } | Self::Cleared | Self::Exited { .. } => 0,
            }
    }
}

/// Bounded coalescing window for output delivery, matching the windowed
/// stream semantics of `apps/server/src/terminal/OutputProtocol.ts`.
///
/// `push` buffers an output event and reports whether the accumulated window
/// must flush (chunk cap, byte budget, or overflow). Batches are taken with
/// [`OutputWindow::take_batch`], which merges consecutive output events within
/// the byte budget; the deadline is exposed so a pump can sleep until the
/// window elapses.
#[derive(Debug)]
pub struct OutputWindow {
    pending: Vec<TerminalEvent>,
    deadline: Option<Instant>,
}

impl OutputWindow {
    /// Creates an empty window.
    #[must_use]
    pub fn new() -> Self {
        Self {
            pending: Vec::new(),
            deadline: None,
        }
    }

    /// Buffers an output event and reports whether a flush is due now.
    ///
    /// When the backlog would exceed [`MAX_QUEUED_OUTPUT`], the buffered backlog
    /// is dropped so the window can never grow without bound. The event being
    /// pushed is always retained, and the returned `true` makes the caller flush
    /// it immediately.
    pub fn push(&mut self, event: TerminalEvent) -> bool {
        if self.queued_bytes() + event.encoded_size() > MAX_QUEUED_OUTPUT {
            self.pending.clear();
            self.deadline = None;
        }
        if self.pending.is_empty() {
            self.deadline = Some(Instant::now() + OUTPUT_WINDOW);
        }
        self.pending.push(event);
        self.pending.len() >= MAX_PENDING_CHUNKS || self.queued_bytes() > MAX_PENDING_BYTES
    }

    /// Time at which buffered output should flush, if any is buffered.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Takes the next batch, merging consecutive output events within the byte
    /// budget into a single `output` event.
    pub fn take_batch(&mut self, now: Instant) -> Option<TerminalEvent> {
        let mut batch = self.pending.first().cloned()?;
        self.pending.remove(0);

        let mut bytes = batch.encoded_size();
        // Only output events merge, and only into a leading output event: a
        // `cleared` or `resized` batch must keep its position in the stream.
        while matches!(batch, TerminalEvent::Output { .. }) {
            let take_next = match self.pending.first() {
                Some(next) => {
                    matches!(next, TerminalEvent::Output { .. })
                        && bytes + next.encoded_size() <= MAX_PENDING_BYTES
                }
                None => false,
            };
            if !take_next {
                break;
            }
            let next = self.pending.remove(0);
            bytes += next.encoded_size();
            batch = merge_output_events(batch, next);
        }
        self.deadline = if self.pending.is_empty() {
            None
        } else {
            Some(now + OUTPUT_WINDOW)
        };
        Some(batch)
    }

    /// Number of buffered output events.
    #[must_use]
    pub fn pending_chunks(&self) -> usize {
        self.pending.len()
    }

    fn queued_bytes(&self) -> usize {
        self.pending.iter().map(TerminalEvent::encoded_size).sum()
    }
}

impl Default for OutputWindow {
    fn default() -> Self {
        Self::new()
    }
}

fn merge_output_events(first: TerminalEvent, second: TerminalEvent) -> TerminalEvent {
    match (first, second) {
        (
            TerminalEvent::Output {
                data: first_data,
                text: merged_text,
                offset,
            },
            TerminalEvent::Output { data, text, .. },
        ) => {
            let mut merged = BytesMut::with_capacity(first_data.len() + data.len());
            merged.extend_from_slice(&first_data);
            merged.extend_from_slice(&data);
            let text = match (merged_text, text) {
                (Some(mut a), Some(b)) => {
                    a.push_str(&b);
                    Some(a)
                }
                _ => None,
            };
            TerminalEvent::Output {
                data: merged.freeze(),
                text,
                offset,
            }
        }
        (first, _) => first,
    }
}

/// Incremental UTF-8 decoder that carries incomplete trailing sequences across
/// chunks, so multi-byte characters split between reads stay intact.
#[derive(Debug, Default)]
pub struct Utf8StreamDecoder {
    carry: [u8; 3],
    carry_len: usize,
}

/// Result of decoding one PTY chunk.
#[derive(Debug, PartialEq, Eq)]
pub struct DecodedChunk {
    /// Exact UTF-8 rendering of the covered stream range, or `None` when the
    /// chunk contained malformed bytes that a renderer must resolve itself.
    pub text: Option<String>,
}

impl Utf8StreamDecoder {
    /// Creates an empty decoder.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one raw chunk and returns its text rendering.
    ///
    /// A trailing incomplete sequence is held back (at most three bytes) and
    /// prepended to the next chunk. Concatenating all returned `text` values
    /// renders the same byte stream as concatenating all raw chunks, provided
    /// no chunk is malformed.
    pub fn decode(&mut self, chunk: &[u8]) -> DecodedChunk {
        if chunk.is_empty() {
            return DecodedChunk {
                text: Some(String::new()),
            };
        }

        let mut effective = Vec::with_capacity(self.carry_len + chunk.len());
        effective.extend_from_slice(&self.carry[..self.carry_len]);
        effective.extend_from_slice(chunk);
        self.carry_len = 0;

        match std::str::from_utf8(&effective) {
            Ok(text) => DecodedChunk {
                text: Some(text.to_owned()),
            },
            Err(error) => {
                let valid_up_to = error.valid_up_to();
                match error.error_len() {
                    // Incomplete trailing sequence: hold it for the next chunk.
                    None => {
                        let carried = (effective.len() - valid_up_to).min(self.carry.len());
                        let text = String::from_utf8_lossy(&effective[..valid_up_to]).into_owned();
                        let split = effective.len() - carried;
                        self.carry[..carried].copy_from_slice(&effective[split..]);
                        self.carry_len = carried;
                        DecodedChunk { text: Some(text) }
                    }
                    // Genuinely malformed bytes: surface nothing; renderers fall
                    // back to the raw bytes carried by the event.
                    Some(_) => DecodedChunk { text: None },
                }
            }
        }
    }
}

/// Serializes raw bytes as the contract's `data: string` field. Valid UTF-8 is
/// emitted as-is; malformed bytes use replacement characters (the wire format
/// is constrained to strings).
mod utf8_bytes {
    use bytes::Bytes;
    use serde::de::{Deserializer, Error as DeError, SeqAccess, Visitor};
    use serde::ser::Serializer;

    pub(super) fn serialize<S: Serializer>(
        bytes: &Bytes,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&String::from_utf8_lossy(bytes))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Bytes, D::Error> {
        struct Utf8BytesVisitor;

        impl<'de> Visitor<'de> for Utf8BytesVisitor {
            type Value = Bytes;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a UTF-8 string or byte array")
            }

            fn visit_str<E: DeError>(self, value: &str) -> Result<Self::Value, E> {
                Ok(Bytes::copy_from_slice(value.as_bytes()))
            }

            fn visit_bytes<E: DeError>(self, value: &[u8]) -> Result<Self::Value, E> {
                Ok(Bytes::copy_from_slice(value))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut out = Vec::with_capacity(seq.size_hint().map_or(0, |n| n.min(1 << 20)));
                while let Some(byte) = seq.next_element::<u8>()? {
                    out.push(byte);
                }
                Ok(Bytes::from(out))
            }
        }

        deserializer.deserialize_any(Utf8BytesVisitor)
    }
}

/// Formats milliseconds since the Unix epoch as an ISO-8601 UTC timestamp
/// (`YYYY-MM-DDTHH:MM:SS.mmmZ`) without external dependencies.
#[must_use]
pub fn iso8601_from_epoch_ms(epoch_ms: u64) -> String {
    let seconds = epoch_ms / 1000;
    let millis = epoch_ms % 1000;
    let days = seconds / 86_400;
    let seconds_of_day = seconds % 86_400;

    // Howard Hinnant's civil_from_days algorithm.
    let z = i64::try_from(days).unwrap_or(i64::MAX) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };

    let hour = seconds_of_day / 3600;
    let minute = (seconds_of_day % 3600) / 60;
    let second = seconds_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Current time in milliseconds since the Unix epoch.
#[must_use]
pub fn epoch_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_limiter_bounds_and_coalesces_busy_terminal_bursts() {
        let mut limiter = TerminalTraceLimiter::new(Duration::from_secs(5), 2);
        let start = Instant::now();

        assert_eq!(
            limiter.record(start, 100),
            TerminalTraceDecision::Emit {
                coalesced_events: 0,
                coalesced_bytes: 0,
            }
        );
        assert_eq!(
            limiter.record(start + Duration::from_millis(10), 200),
            TerminalTraceDecision::Emit {
                coalesced_events: 0,
                coalesced_bytes: 0,
            }
        );
        for _ in 0..50 {
            assert_eq!(
                limiter.record(start + Duration::from_millis(20), 64),
                TerminalTraceDecision::Suppress
            );
        }

        // After the window rolls over, suppressed events coalesce into the next emitted trace.
        assert_eq!(
            limiter.record(start + Duration::from_secs(5), 128),
            TerminalTraceDecision::Emit {
                coalesced_events: 50,
                coalesced_bytes: 50 * 64,
            }
        );
    }
}
