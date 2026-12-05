//! Integration tests for `rom-terminal`: scrollback ring buffer accounting, the
//! output/coalescing protocol, and real cross-platform PTY sessions.
//!
//! Every wait is bounded. A wedged pump, a stuck shell, or a deadlocked
//! `close`/`Drop` fails the test with a diagnostic instead of hanging the suite.

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use bytes::Bytes;
use rom_terminal::protocol::{
    EVENT_OVERHEAD, MAX_PENDING_BYTES, MAX_PENDING_CHUNKS, MAX_QUEUED_OUTPUT, MAX_TERMINAL_COLS,
    MAX_TERMINAL_ROWS,
};
use rom_terminal::{
    DEFAULT_SCROLLBACK_CAPACITY, OpenTerminalRequest, OutputWindow, ScrollbackRingBuffer,
    TerminalDimensions, TerminalError, TerminalEvent, TerminalId, TerminalManager,
    TerminalManagerConfig, TerminalSnapshot, TerminalStatus, Utf8StreamDecoder,
    iso8601_from_epoch_ms,
};
use serde_json::{Value, json};
use tokio::sync::broadcast;

/// Generous bound for a real process to spawn and answer. Real timings are tens
/// of milliseconds; this exists purely so a broken implementation fails instead
/// of hanging.
const IO_TIMEOUT: Duration = Duration::from_secs(20);
/// Bound for teardown: a wedged `close` or `Drop` fails instead of hanging.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long teardown waits for a voluntary shell exit before terminating the
/// exact spawned child.
const CLOSE_GRACE: Duration = Duration::from_millis(300);

// ---------------------------------------------------------------------------
// Scrollback ring buffer
// ---------------------------------------------------------------------------

#[test]
fn ring_buffer_offsets_are_monotonic_across_appends() {
    let mut ring = ScrollbackRingBuffer::with_capacity(16);

    assert_eq!(ring.append(b"hello"), 0);
    assert_eq!(ring.end_offset(), 5);
    assert_eq!(ring.start_offset(), 0);

    assert_eq!(ring.append(b" world"), 5);
    assert_eq!(ring.end_offset(), 11);
    assert_eq!(ring.start_offset(), 0);
    assert_eq!(ring.len(), 11);
    assert_eq!(ring.dropped_bytes(), 0);

    assert_eq!(&ring.snapshot_bytes()[..], b"hello world");
    assert_eq!(ring.snapshot_utf8_lossy(), "hello world");
}

#[test]
fn ring_buffer_wraparound_evicts_oldest_and_keeps_offsets_honest() {
    let capacity = 8;
    let mut ring = ScrollbackRingBuffer::with_capacity(capacity);
    let mut stream: Vec<u8> = Vec::new();

    for chunk in [
        b"12345678".as_slice(),
        b"9abc",
        b"defgh",
        b"ij",
        b"0123456789abcdef",
    ] {
        // The append reports the stream position of its first byte.
        assert_eq!(ring.append(chunk), stream.len() as u64);
        stream.extend_from_slice(chunk);

        let retained = capacity.min(stream.len());
        let expected = &stream[stream.len() - retained..];

        assert_eq!(&ring.snapshot_bytes()[..], expected, "retained window");
        assert_eq!(ring.len(), expected.len(), "retained length");
        assert_eq!(ring.end_offset(), stream.len() as u64, "end offset");
        assert_eq!(
            ring.start_offset(),
            ring.end_offset() - ring.len() as u64,
            "start offset trails end offset by the retained length"
        );
        assert_eq!(ring.dropped_bytes(), ring.start_offset(), "evicted bytes");
    }
}

#[test]
fn ring_buffer_oversized_append_retains_only_the_tail() {
    let mut ring = ScrollbackRingBuffer::with_capacity(4);

    assert_eq!(ring.append(b"abcdefgh"), 0);
    assert_eq!(&ring.snapshot_bytes()[..], b"efgh");
    assert_eq!(ring.start_offset(), 4);
    assert_eq!(ring.end_offset(), 8);
    assert_eq!(ring.dropped_bytes(), 4);
    assert_eq!(ring.len(), 4);
}

#[test]
fn ring_buffer_clear_keeps_the_stream_monotonic() {
    let mut ring = ScrollbackRingBuffer::with_capacity(8);
    ring.append(b"01234567");

    ring.clear();
    assert!(ring.is_empty());
    assert_eq!(ring.len(), 0);
    assert_eq!(ring.start_offset(), 8);
    assert_eq!(ring.end_offset(), 8);
    assert_eq!(ring.dropped_bytes(), 8);
    assert!(ring.snapshot_bytes().is_empty());
    assert_eq!(ring.snapshot_utf8_lossy(), "");

    // New output continues the same stream positions.
    assert_eq!(ring.append(b"ab"), 8);
    assert_eq!(&ring.snapshot_bytes()[..], b"ab");
    assert_eq!(ring.start_offset(), 8);
    assert_eq!(ring.end_offset(), 10);
    assert_eq!(ring.dropped_bytes(), 8);
}

#[test]
fn ring_buffer_clear_accounts_for_already_evicted_bytes() {
    let mut ring = ScrollbackRingBuffer::with_capacity(4);
    ring.append(b"abcd");
    ring.append(b"ef"); // evicts "ab"
    assert_eq!(ring.dropped_bytes(), 2);

    ring.clear();
    assert_eq!(ring.dropped_bytes(), 6, "evicted plus cleared bytes");
    assert_eq!(ring.start_offset(), 6);
    assert_eq!(ring.end_offset(), 6);
}

#[test]
fn ring_buffer_keeps_split_multibyte_characters_across_appends() {
    let mut ring = ScrollbackRingBuffer::with_capacity(32);

    // U+00E9 is two bytes: c3 a9, split across two reads.
    assert_eq!(ring.append(&[b'x', 0xc3]), 0);
    assert_eq!(ring.append(&[0xa9, b'y']), 2);

    assert_eq!(ring.snapshot_utf8_lossy(), "x\u{e9}y");
    assert_eq!(&ring.snapshot_bytes()[..], b"x\xc3\xa9y");
}

#[test]
fn ring_buffer_trims_a_character_cut_by_capacity_eviction() {
    // Stream "aa" + "é" + "é" against a 3-byte capacity: the retained window
    // starts on the continuation byte of the first é.
    let mut ring = ScrollbackRingBuffer::with_capacity(3);
    ring.append("aa\u{e9}".as_bytes());
    ring.append("\u{e9}".as_bytes());

    assert_eq!(&ring.snapshot_bytes()[..], &[0xa9, 0xc3, 0xa9]);
    assert_eq!(
        ring.snapshot_utf8_lossy(),
        "\u{e9}",
        "no spurious U+FFFD may lead the text"
    );
    assert_eq!(ring.start_offset(), 3);
    assert_eq!(ring.end_offset(), 6);
    assert_eq!(ring.dropped_bytes(), 3);
}

#[test]
fn ring_buffer_reports_a_window_of_only_continuation_bytes_as_empty() {
    // "a" + U+1F642 (f0 9f 99 82) cut to the last three bytes leaves only
    // continuation bytes: nothing renderable survives.
    let mut ring = ScrollbackRingBuffer::with_capacity(3);
    ring.append("a\u{1f642}".as_bytes());

    assert_eq!(&ring.snapshot_bytes()[..], &[0x9f, 0x99, 0x82]);
    assert_eq!(ring.snapshot_utf8_lossy(), "");
    assert_eq!(ring.len(), 3);
}

#[test]
fn ring_buffer_never_leads_text_with_a_replacement_character() {
    let stream = "caf\u{e9} \u{1f642} w\u{f6}rld \u{4e16}\u{754c}".as_bytes();

    for capacity in 1..=stream.len() {
        let mut ring = ScrollbackRingBuffer::with_capacity(capacity);
        assert_eq!(ring.append(stream), 0);

        let expected = &stream[stream.len() - capacity.min(stream.len())..];
        assert_eq!(&ring.snapshot_bytes()[..], expected, "capacity {capacity}");

        let text = ring.snapshot_utf8_lossy();
        assert!(
            !text.starts_with('\u{fffd}'),
            "capacity {capacity}: text starts with U+FFFD: {text:?}"
        );
        assert!(
            expected.ends_with(text.as_bytes()),
            "capacity {capacity}: {text:?} is not a suffix of the retained window"
        );
    }
}

#[test]
fn ring_buffer_zero_capacity_tracks_offsets_without_retaining() {
    let mut ring = ScrollbackRingBuffer::with_capacity(0);

    assert_eq!(ring.append(b"data"), 0);
    assert_eq!(ring.end_offset(), 4);
    assert_eq!(ring.start_offset(), 4);
    assert_eq!(ring.dropped_bytes(), 4);
    assert_eq!(ring.len(), 0);
    assert!(ring.snapshot_bytes().is_empty());
}

#[test]
fn ring_buffer_empty_append_reports_the_stream_position() {
    let mut ring = ScrollbackRingBuffer::with_capacity(8);
    ring.append(b"abc");

    assert_eq!(ring.append(b""), 3);
    assert_eq!(ring.end_offset(), 3);
    assert_eq!(ring.dropped_bytes(), 0);
    assert_eq!(ring.snapshot_utf8_lossy(), "abc");
}

#[test]
fn ring_buffer_defaults_to_the_documented_capacity() {
    let ring = ScrollbackRingBuffer::new();
    assert_eq!(ring.capacity(), DEFAULT_SCROLLBACK_CAPACITY);
    assert!(ring.is_empty());
    assert_eq!(ring.start_offset(), 0);
    assert_eq!(ring.end_offset(), 0);
}

// ---------------------------------------------------------------------------
// Output protocol: timestamps, dimensions, UTF-8 carry, coalescing, wire shape
// ---------------------------------------------------------------------------

#[test]
fn iso8601_matches_known_timestamps() {
    assert_eq!(iso8601_from_epoch_ms(0), "1970-01-01T00:00:00.000Z");
    // 2024-02-29T12:34:56.789Z, a leap-year day.
    assert_eq!(
        iso8601_from_epoch_ms(1_709_210_096_789),
        "2024-02-29T12:34:56.789Z"
    );
    // 2026-12-04T00:00:00.000Z.
    assert_eq!(
        iso8601_from_epoch_ms(1_796_342_400_000),
        "2026-12-04T00:00:00.000Z"
    );
    // Sub-second precision survives.
    assert_eq!(iso8601_from_epoch_ms(1), "1970-01-01T00:00:00.001Z");
}

#[test]
fn dimensions_validate_against_the_wire_bounds() {
    assert!(TerminalDimensions { cols: 1, rows: 1 }.validated().is_ok());
    assert!(
        TerminalDimensions {
            cols: MAX_TERMINAL_COLS,
            rows: MAX_TERMINAL_ROWS,
        }
        .validated()
        .is_ok()
    );
    for rejected in [
        TerminalDimensions { cols: 0, rows: 24 },
        TerminalDimensions { cols: 80, rows: 0 },
        TerminalDimensions {
            cols: MAX_TERMINAL_COLS + 1,
            rows: 24,
        },
        TerminalDimensions {
            cols: 80,
            rows: MAX_TERMINAL_ROWS + 1,
        },
    ] {
        match rejected.validated() {
            Err(TerminalError::InvalidDimensions { cols, rows }) => {
                assert_eq!((cols, rows), (rejected.cols, rejected.rows));
            }
            other => panic!("{rejected:?} should be rejected, got {other:?}"),
        }
    }
}

#[test]
fn utf8_decoder_reassembles_a_stream_split_at_every_boundary() {
    let text = "caf\u{e9} \u{1f642} w\u{f6}rld";
    let stream = text.as_bytes();

    for split in 1..stream.len() {
        let mut decoder = Utf8StreamDecoder::new();
        let mut rendered = String::new();
        for chunk in [&stream[..split], &stream[split..]] {
            match decoder.decode(chunk).text {
                Some(decoded) => rendered.push_str(&decoded),
                None => panic!("split at {split} was treated as malformed"),
            }
        }
        assert_eq!(rendered, text, "split at {split}");
    }
}

#[test]
fn utf8_decoder_flags_malformed_bytes_and_stays_in_sync() {
    let mut decoder = Utf8StreamDecoder::new();

    assert_eq!(decoder.decode(&[b'a', 0xff, b'b']).text, None);
    // The carry does not leak the rejected bytes into the next chunk.
    assert_eq!(decoder.decode(b"ok").text.as_deref(), Some("ok"));
}

#[test]
fn utf8_decoder_holds_a_split_four_byte_character() {
    let mut decoder = Utf8StreamDecoder::new();
    let emoji = "\u{1f600}".as_bytes();

    assert_eq!(decoder.decode(&emoji[..2]).text.as_deref(), Some(""));
    assert_eq!(
        decoder.decode(&emoji[2..]).text.as_deref(),
        Some("\u{1f600}")
    );
}

#[test]
fn output_window_merges_consecutive_output_within_the_budget() {
    let mut window = OutputWindow::new();
    assert!(!window.push(output_event("hello ", Some("hello "), 0)));
    assert!(!window.push(output_event("world", Some("world"), 6)));
    assert_eq!(window.pending_chunks(), 2);
    assert!(
        window.deadline().is_some(),
        "buffered output must expose a flush deadline"
    );
    assert!(
        window.deadline().is_some_and(|deadline| {
            deadline <= Instant::now() + rom_terminal::protocol::OUTPUT_WINDOW
        }),
        "the deadline must sit inside the coalescing window"
    );

    match window.take_batch(Instant::now()) {
        Some(TerminalEvent::Output { data, text, offset }) => {
            assert_eq!(&data[..], b"hello world");
            assert_eq!(text.as_deref(), Some("hello world"));
            assert_eq!(offset, 0, "a merged batch keeps the first stream offset");
        }
        other => panic!("expected a merged output batch, got {other:?}"),
    }
    assert!(window.pending_chunks() == 0);
    assert!(window.deadline().is_none());
    assert!(window.take_batch(Instant::now()).is_none());
}

#[test]
fn output_window_flushes_at_the_chunk_cap() {
    let mut window = OutputWindow::new();

    for index in 0..MAX_PENDING_CHUNKS {
        let flush = window.push(output_event(&"a".repeat(16), None, (index * 16) as u64));
        assert_eq!(
            flush,
            index + 1 == MAX_PENDING_CHUNKS,
            "flush should be due exactly on the cap"
        );
    }

    match window.take_batch(Instant::now()) {
        Some(TerminalEvent::Output { data, offset, .. }) => {
            assert_eq!(data.len(), 16 * MAX_PENDING_CHUNKS);
            assert_eq!(offset, 0);
        }
        other => panic!("expected a merged output batch, got {other:?}"),
    }
}

#[test]
fn output_window_respects_the_byte_budget() {
    let mut window = OutputWindow::new();
    // Two half-budget chunks fit, but merging both would exceed the budget.
    let half = MAX_PENDING_BYTES / 2;
    let chunk = "x".repeat(half);

    assert!(
        !window.push(output_event(&chunk, None, 0)),
        "a half-budget chunk stays buffered"
    );
    assert!(
        window.push(output_event(&chunk, None, half as u64)),
        "exceeding the byte budget must request a flush"
    );

    match window.take_batch(Instant::now()) {
        Some(batch) => assert_eq!(batch.encoded_size(), EVENT_OVERHEAD + half),
        None => panic!("expected a pending batch"),
    }
    assert_eq!(
        window.pending_chunks(),
        1,
        "a batch never merges past the byte budget"
    );
    assert!(window.deadline().is_some());

    assert!(window.take_batch(Instant::now()).is_some());
    assert!(window.deadline().is_none());
}

#[test]
fn output_window_flushes_a_single_over_budget_chunk() {
    let mut window = OutputWindow::new();

    assert!(
        window.push(output_event(
            &"y".repeat(MAX_PENDING_BYTES),
            None,
            MAX_PENDING_BYTES as u64
        )),
        "a chunk that alone exceeds the budget must flush immediately"
    );
    match window.take_batch(Instant::now()) {
        Some(batch) => assert_eq!(batch.encoded_size(), EVENT_OVERHEAD + MAX_PENDING_BYTES),
        None => panic!("expected a pending batch"),
    }
    assert!(window.deadline().is_none());
}

#[test]
fn output_window_keeps_output_queued_behind_a_lifecycle_event() {
    // Regression: merging an output event into a leading non-output event used
    // to drop the output entirely, losing PTY bytes.
    let mut window = OutputWindow::new();
    assert!(!window.push(TerminalEvent::Cleared));
    assert!(!window.push(output_event("after-clear", Some("after-clear"), 42)));

    match window.take_batch(Instant::now()) {
        Some(TerminalEvent::Cleared) => {}
        other => panic!("the clear must keep its stream position, got {other:?}"),
    }
    match window.take_batch(Instant::now()) {
        Some(TerminalEvent::Output { data, offset, .. }) => {
            assert_eq!(&data[..], b"after-clear");
            assert_eq!(offset, 42);
        }
        other => panic!("output after a clear must survive, got {other:?}"),
    }
}

#[test]
fn output_window_drops_a_runaway_backlog_but_keeps_the_newest_event() {
    let mut window = OutputWindow::new();
    let chunk = "z".repeat(MAX_QUEUED_OUTPUT / 2);

    let mut flush_due = false;
    for index in 0..4 {
        flush_due = window.push(output_event(&chunk, None, index));
    }
    assert!(flush_due, "the queue cap must request an immediate flush");
    assert!(
        window.pending_chunks() <= 1,
        "the backlog must be dropped, not accumulated"
    );

    match window.take_batch(Instant::now()) {
        Some(TerminalEvent::Output { data, .. }) => {
            assert_eq!(data.len(), chunk.len());
            assert!(data.iter().all(|byte| *byte == b'z'));
        }
        other => panic!("the newest event must survive the overflow, got {other:?}"),
    }
}

#[test]
fn terminal_event_json_matches_the_contract_shape() {
    let output = TerminalEvent::Output {
        data: Bytes::from_static(b"hi"),
        text: Some("hi".into()),
        offset: 7,
    };
    assert_eq!(
        to_json(&output),
        json!({ "type": "output", "data": "hi", "text": "hi", "offset": 7 })
    );

    // The wire contract constrains `data` to a string: malformed PTY bytes are
    // carried with replacement characters.
    let malformed = TerminalEvent::Output {
        data: Bytes::from_static(&[0xff, b'a']),
        text: None,
        offset: 0,
    };
    assert_eq!(
        to_json(&malformed),
        json!({ "type": "output", "data": "\u{fffd}a", "text": Value::Null, "offset": 0 })
    );

    assert_eq!(
        to_json(&TerminalEvent::Cleared),
        json!({ "type": "cleared" })
    );
    assert_eq!(
        to_json(&TerminalEvent::Resized {
            cols: 100,
            rows: 40
        }),
        json!({ "type": "resized", "cols": 100, "rows": 40 })
    );
    assert_eq!(
        to_json(&TerminalEvent::Error {
            message: "boom".into()
        }),
        json!({ "type": "error", "message": "boom" })
    );
    assert_eq!(
        to_json(&TerminalEvent::Exited {
            exit_code: Some(0),
            exit_signal: None,
        }),
        json!({ "type": "exited", "exitCode": 0, "exitSignal": Value::Null })
    );

    let snapshot = sample_snapshot();
    assert_eq!(
        to_json(&TerminalEvent::Started {
            snapshot: snapshot.clone()
        }),
        json!({ "type": "started", "snapshot": to_json(&snapshot) })
    );
    assert_eq!(
        to_json(&snapshot),
        json!({
            "threadId": "thread-1",
            "terminalId": "term-1",
            "cwd": "/tmp/rom",
            "status": "running",
            "pid": 4242,
            "cols": 80,
            "rows": 24,
            "history": "hello",
            "byteOffset": 5,
            "droppedBytes": 0,
            "exitCode": Value::Null,
            "exitSignal": Value::Null,
            "sequence": 3,
            "updatedAtEpochMs": 1_796_342_400_000_u64,
        })
    );
    assert_eq!(snapshot.updated_at_iso(), "2026-12-04T00:00:00.000Z");
}

#[test]
fn terminal_events_round_trip_through_json() {
    let events = vec![
        TerminalEvent::Started {
            snapshot: sample_snapshot(),
        },
        TerminalEvent::Output {
            data: Bytes::from_static(b"\xf0\x9f\x99\x82"),
            text: Some("\u{1f642}".into()),
            offset: 12,
        },
        TerminalEvent::Resized { cols: 1, rows: 1 },
        TerminalEvent::Cleared,
        TerminalEvent::Exited {
            exit_code: Some(3),
            exit_signal: Some("SIGHUP".into()),
        },
        TerminalEvent::Error {
            message: "reader failed".into(),
        },
    ];

    for event in events {
        let encoded = serde_json::to_string(&event).expect("serialize event");
        let decoded: TerminalEvent = serde_json::from_str(&encoded).expect("deserialize event");
        assert_eq!(decoded, event);
    }
}

#[test]
fn terminal_output_data_accepts_byte_arrays() {
    let decoded: TerminalEvent =
        serde_json::from_str(r#"{"type":"output","data":[104,105],"text":"hi","offset":0}"#)
            .expect("deserialize byte-array output");

    match decoded {
        TerminalEvent::Output { data, offset, .. } => {
            assert_eq!(&data[..], b"hi");
            assert_eq!(offset, 0);
        }
        other => panic!("expected an output event, got {other:?}"),
    }
}

#[test]
fn terminal_event_encoded_size_charges_the_flat_envelope() {
    assert_eq!(TerminalEvent::Cleared.encoded_size(), EVENT_OVERHEAD);
    assert_eq!(
        output_event("abcd", None, 0).encoded_size(),
        EVENT_OVERHEAD + 4
    );
    assert_eq!(
        TerminalEvent::Error {
            message: "oops".into()
        }
        .encoded_size(),
        EVENT_OVERHEAD + 4
    );
    assert_eq!(
        TerminalEvent::Started {
            snapshot: sample_snapshot()
        }
        .encoded_size(),
        EVENT_OVERHEAD + "hello".len()
    );
}

fn output_event(text: &str, rendered: Option<&str>, offset: u64) -> TerminalEvent {
    TerminalEvent::Output {
        data: Bytes::copy_from_slice(text.as_bytes()),
        text: rendered.map(str::to_owned),
        offset,
    }
}

fn sample_snapshot() -> TerminalSnapshot {
    TerminalSnapshot {
        thread_id: "thread-1".into(),
        terminal_id: "term-1".into(),
        cwd: "/tmp/rom".into(),
        status: TerminalStatus::Running,
        pid: Some(4242),
        cols: 80,
        rows: 24,
        history: "hello".into(),
        byte_offset: 5,
        dropped_bytes: 0,
        exit_code: None,
        exit_signal: None,
        sequence: 3,
        updated_at_epoch_ms: 1_796_342_400_000,
    }
}

fn to_json<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("serialize to JSON")
}

// ---------------------------------------------------------------------------
// Real PTY sessions
// ---------------------------------------------------------------------------

/// A command that prints `marker` once and exits.
fn echo_command(marker: &str) -> (String, Vec<String>) {
    #[cfg(windows)]
    {
        (
            "cmd.exe".to_owned(),
            vec![
                "/D".to_owned(),
                "/Q".to_owned(),
                "/C".to_owned(),
                format!("echo {marker}"),
            ],
        )
    }
    #[cfg(not(windows))]
    {
        (
            "/bin/sh".to_owned(),
            vec!["-c".to_owned(), format!("echo {marker}")],
        )
    }
}

/// An interactive shell that stays alive until told to exit.
fn interactive_shell_command() -> (String, Vec<String>) {
    #[cfg(windows)]
    {
        (
            "cmd.exe".to_owned(),
            vec!["/D".to_owned(), "/Q".to_owned(), "/K".to_owned()],
        )
    }
    #[cfg(not(windows))]
    {
        ("/bin/sh".to_owned(), Vec::new())
    }
}

fn test_manager() -> Arc<TerminalManager> {
    Arc::new(TerminalManager::with_config(TerminalManagerConfig {
        scrollback_capacity: 128 * 1024,
        default_cols: 80,
        default_rows: 24,
        close_grace: CLOSE_GRACE,
        broadcast_capacity: 1024,
    }))
}

fn open_request(id: TerminalId, cwd: &Path, command: (String, Vec<String>)) -> OpenTerminalRequest {
    let mut request = OpenTerminalRequest::new(id, cwd);
    request.shell = Some(command.0);
    request.args = Some(command.1);
    request
}

/// Records the live event stream and the raw bytes it carried.
struct Recorder {
    receiver: broadcast::Receiver<TerminalEvent>,
    events: Vec<TerminalEvent>,
    output: Vec<u8>,
}

impl Recorder {
    fn new(receiver: broadcast::Receiver<TerminalEvent>) -> Self {
        Self {
            receiver,
            events: Vec::new(),
            output: Vec::new(),
        }
    }

    fn with_initial(receiver: broadcast::Receiver<TerminalEvent>, initial_history: &str) -> Self {
        Self {
            receiver,
            events: Vec::new(),
            output: initial_history.as_bytes().to_vec(),
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.output).into_owned()
    }

    fn record(&mut self, event: TerminalEvent) {
        if let TerminalEvent::Output { data, .. } = &event {
            self.output.extend_from_slice(data);
        }
        self.events.push(event);
    }

    /// Waits, bounded, for `needle` to appear in the live output stream.
    async fn wait_for_output(&mut self, needle: &str) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + IO_TIMEOUT;
        loop {
            if self.text().contains(needle) {
                return Ok(());
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "timed out after {IO_TIMEOUT:?} waiting for {needle:?}; live output so far: {:?}",
                    self.text()
                ));
            }
            match tokio::time::timeout(remaining, self.receiver.recv()).await {
                // A lagging subscriber skips events; the deadline still bounds us.
                Ok(Ok(event)) => self.record(event),
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    return Err(format!(
                        "event stream closed before {needle:?} arrived; live output: {:?}",
                        self.text()
                    ));
                }
                Err(_) => {}
            }
        }
    }

    /// Waits, bounded, for an event matching `wanted`.
    async fn wait_for_event(
        &mut self,
        wanted: impl Fn(&TerminalEvent) -> bool,
    ) -> Result<TerminalEvent, String> {
        if let Some(found) = self.events.iter().find(|event| wanted(event)) {
            return Ok(found.clone());
        }

        let deadline = tokio::time::Instant::now() + IO_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "timed out after {IO_TIMEOUT:?} waiting for the expected event; saw {} events",
                    self.events.len()
                ));
            }
            match tokio::time::timeout(remaining, self.receiver.recv()).await {
                Ok(Ok(event)) => {
                    let matched = wanted(&event);
                    self.record(event.clone());
                    if matched {
                        return Ok(event);
                    }
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    return Err("event stream closed before the expected event arrived".to_owned());
                }
                Err(_) => {}
            }
        }
    }
}

/// Runs blocking work on its own thread and fails the test if it overruns, so a
/// wedged teardown cannot hang the whole suite.
fn run_bounded<T, F>(label: &str, timeout: Duration, work: F) -> T
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (sender, receiver) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name(format!("bounded-{label}"))
        .spawn(move || {
            let _ = sender.send(work());
        });
    if let Err(error) = spawned {
        panic!("failed to start a thread for {label}: {error}");
    }
    match receiver.recv_timeout(timeout) {
        Ok(value) => value,
        Err(RecvTimeoutError::Timeout) => panic!("{label} did not finish within {timeout:?}"),
        Err(RecvTimeoutError::Disconnected) => panic!("{label} ended without reporting a result"),
    }
}

/// Polls the session snapshot until the shell is recorded as exited.
async fn wait_for_exited(manager: &TerminalManager, id: &TerminalId) -> TerminalSnapshot {
    let deadline = tokio::time::Instant::now() + IO_TIMEOUT;
    loop {
        match manager.snapshot(id) {
            Ok(snapshot) if snapshot.status == TerminalStatus::Exited => return snapshot,
            Ok(_) => {}
            Err(error) => panic!("terminal {id} disappeared while waiting for exit: {error}"),
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("terminal {id} did not exit within {IO_TIMEOUT:?}");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn spawned_command_reaches_the_live_stream_and_the_scrollback() {
    let manager = test_manager();
    let cwd = tempfile::tempdir().expect("temp working directory");
    let id = TerminalId::new("thread-echo", "terminal-echo");
    let marker = "hello-rom-terminal";

    let initial = manager
        .open(open_request(id.clone(), cwd.path(), echo_command(marker)))
        .expect("spawn echo command");
    assert_eq!(initial.thread_id, "thread-echo");
    assert_eq!(initial.terminal_id, "terminal-echo");
    assert_eq!((initial.cols, initial.rows), (80, 24));
    assert!(initial.pid.is_some(), "the spawned pid must be reported");
    assert_eq!(initial.dropped_bytes, 0);

    let (subscribed, receiver) = manager.subscribe(&id).expect("subscribe to the session");
    let mut recorder = Recorder::with_initial(receiver, &subscribed.history);

    match recorder.wait_for_output(marker).await {
        Ok(()) => {}
        Err(error) => panic!("{error}"),
    }

    let exited = wait_for_exited(&manager, &id).await;
    assert_eq!(exited.status, TerminalStatus::Exited);
    assert_eq!(exited.exit_code, Some(0));
    assert!(
        exited.history.contains(marker),
        "scrollback snapshot must retain the command output, got {:?}",
        exited.history
    );
    assert!(
        exited.byte_offset >= marker.len() as u64,
        "byte offset must count every stream byte"
    );
    assert_eq!(
        exited.dropped_bytes, 0,
        "a 128 KiB scrollback must retain a short command's output"
    );
}

#[tokio::test]
async fn interactive_write_is_echoed_and_exit_terminates_the_session() {
    let manager = test_manager();
    let cwd = tempfile::tempdir().expect("temp working directory");
    let id = TerminalId::new("thread-stdin", "terminal-stdin");

    manager
        .open(open_request(
            id.clone(),
            cwd.path(),
            interactive_shell_command(),
        ))
        .expect("spawn interactive shell");
    let (_, receiver) = manager.subscribe(&id).expect("subscribe");
    let mut recorder = Recorder::new(receiver);

    // Bytes written to the PTY must reach the shell and come back on stdout.
    manager
        .write(&id, b"echo rom-stdin-marker\r")
        .expect("write a command to stdin");
    match recorder.wait_for_output("rom-stdin-marker").await {
        Ok(()) => {}
        Err(error) => panic!("{error}"),
    }

    manager.write(&id, b"exit\r").expect("write exit");
    let exited = match recorder
        .wait_for_event(|event| matches!(event, TerminalEvent::Exited { .. }))
        .await
    {
        Ok(event) => event,
        Err(error) => panic!("{error}"),
    };
    match exited {
        TerminalEvent::Exited { exit_code, .. } => assert_eq!(exit_code, Some(0)),
        other => panic!("expected an exited event, got {other:?}"),
    }

    let final_snapshot = wait_for_exited(&manager, &id).await;
    assert_eq!(final_snapshot.exit_code, Some(0));
}

#[tokio::test]
async fn resize_and_clear_update_the_snapshot_and_the_stream() {
    let manager = test_manager();
    let cwd = tempfile::tempdir().expect("temp working directory");
    let id = TerminalId::new("thread-resize", "terminal-resize");

    manager
        .open(open_request(
            id.clone(),
            cwd.path(),
            interactive_shell_command(),
        ))
        .expect("spawn interactive shell");
    let (_, receiver) = manager.subscribe(&id).expect("subscribe");
    let mut recorder = Recorder::new(receiver);

    manager
        .write(&id, b"echo rom-resize-ready\r")
        .expect("write ready marker");
    match recorder.wait_for_output("rom-resize-ready").await {
        Ok(()) => {}
        Err(error) => panic!("{error}"),
    }
    // Wait for a second command so the shell has finished both echoing and printing
    // `rom-resize-ready` before `clear()` runs (prevents macOS sh-3.2 echo/output split).
    manager
        .write(&id, b"echo rom-sync-marker\r")
        .expect("write sync marker");
    match recorder.wait_for_output("rom-sync-marker").await {
        Ok(()) => {}
        Err(error) => panic!("{error}"),
    }
    let before = manager.snapshot(&id).expect("snapshot before clear");

    // Clear before resizing so Windows ConPTY's asynchronous resize repaint cannot race
    // pre-clear viewport text back into the fresh post-clear scrollback buffer.
    manager.clear(&id).expect("clear the terminal");
    match recorder
        .wait_for_event(|event| matches!(event, TerminalEvent::Cleared))
        .await
    {
        Ok(event) => assert_eq!(event, TerminalEvent::Cleared),
        Err(error) => panic!("{error}"),
    }

    let after_clear = manager.snapshot(&id).expect("snapshot after clear");
    assert!(
        after_clear.dropped_bytes >= before.dropped_bytes + before.history.len() as u64,
        "clearing must account the retained window as dropped: {:?} -> {:?}",
        before,
        after_clear
    );
    assert!(
        after_clear.byte_offset >= before.byte_offset,
        "clearing must not rewind the stream offset"
    );
    assert!(
        !after_clear.history.contains("rom-resize-ready"),
        "clearing must discard the retained scrollback: {:?} -> {:?}",
        before.history,
        after_clear.history
    );

    manager
        .resize(
            &id,
            TerminalDimensions {
                cols: 100,
                rows: 40,
            },
        )
        .expect("resize the terminal");
    let resized = match recorder
        .wait_for_event(|event| matches!(event, TerminalEvent::Resized { .. }))
        .await
    {
        Ok(event) => event,
        Err(error) => panic!("{error}"),
    };
    assert_eq!(
        resized,
        TerminalEvent::Resized {
            cols: 100,
            rows: 40
        }
    );

    let after_resize = manager.snapshot(&id).expect("snapshot after resize");
    assert_eq!((after_resize.cols, after_resize.rows), (100, 40));
    assert!(
        after_resize.sequence > after_clear.sequence,
        "a resize advances the session sequence"
    );

    // The session is still usable after a resize and a clear.
    manager
        .write(&id, b"echo rom-after-clear\r")
        .expect("write after clear");
    match recorder.wait_for_output("rom-after-clear").await {
        Ok(()) => {}
        Err(error) => panic!("{error}"),
    }
}

#[tokio::test]
async fn small_scrollback_accounts_for_evicted_bytes() {
    let capacity = 64;
    let manager = Arc::new(TerminalManager::with_config(TerminalManagerConfig {
        scrollback_capacity: capacity,
        default_cols: 80,
        default_rows: 24,
        close_grace: CLOSE_GRACE,
        broadcast_capacity: 1024,
    }));
    let cwd = tempfile::tempdir().expect("temp working directory");
    let id = TerminalId::new("thread-evict", "terminal-evict");
    let marker = "0123456789".repeat(20);

    manager
        .open(open_request(id.clone(), cwd.path(), echo_command(&marker)))
        .expect("spawn echo command");
    let (subscribed, receiver) = manager.subscribe(&id).expect("subscribe");
    let mut recorder = Recorder::with_initial(receiver, &subscribed.history);
    match recorder.wait_for_output("0123456789").await {
        Ok(()) => {}
        Err(error) => panic!("{error}"),
    }

    let exited = wait_for_exited(&manager, &id).await;
    assert!(
        exited.byte_offset > capacity as u64,
        "the stream must exceed the capacity to exercise eviction, got {}",
        exited.byte_offset
    );
    assert!(
        exited.dropped_bytes > 0,
        "eviction must be accounted, got {:?}",
        exited
    );
    assert!(
        exited.byte_offset - exited.dropped_bytes <= capacity as u64,
        "retained bytes must stay within the capacity: {:?}",
        exited
    );
}

#[tokio::test]
async fn open_default_shell_streams_a_command() {
    let manager = test_manager();
    let cwd = tempfile::tempdir().expect("temp working directory");
    let id = TerminalId::new("thread-default", "terminal-default");

    // No shell override: the platform default shell is resolved internally.
    manager
        .open(OpenTerminalRequest::new(id.clone(), cwd.path()))
        .expect("spawn the platform default shell");
    let (_, receiver) = manager.subscribe(&id).expect("subscribe");
    let mut recorder = Recorder::new(receiver);

    manager
        .write(&id, b"echo rom-default-shell\r")
        .expect("write to the default shell");
    match recorder.wait_for_output("rom-default-shell").await {
        Ok(()) => {}
        Err(error) => panic!("{error}"),
    }
}

#[test]
fn close_terminates_the_session_promptly_and_idempotently() {
    let manager = test_manager();
    let cwd = tempfile::tempdir().expect("temp working directory");
    let id = TerminalId::new("thread-close", "terminal-close");

    manager
        .open(open_request(
            id.clone(),
            cwd.path(),
            interactive_shell_command(),
        ))
        .expect("spawn interactive shell");
    assert_eq!(manager.ids(), vec![id.clone()]);

    let started = Instant::now();
    {
        let manager = Arc::clone(&manager);
        let id = id.clone();
        run_bounded("close", CLOSE_TIMEOUT, move || manager.close(&id));
    }
    let elapsed = started.elapsed();
    assert!(
        elapsed < CLOSE_TIMEOUT,
        "close took {elapsed:?}, which means teardown blocked"
    );

    assert!(manager.ids().is_empty(), "the registry must be drained");
    match manager.snapshot(&id) {
        Err(TerminalError::Unknown { .. }) => {}
        other => panic!("a closed terminal must be unknown, got {other:?}"),
    }

    // Closing again is a no-op, and closing an unknown terminal is harmless.
    manager.close(&id);
    manager.close(&TerminalId::new("thread-missing", "terminal-missing"));
    assert!(manager.ids().is_empty());
}

#[test]
fn close_all_releases_every_session() {
    let manager = test_manager();
    let cwd = tempfile::tempdir().expect("temp working directory");
    let ids: Vec<TerminalId> = (0..3)
        .map(|index| TerminalId::new("thread-multi", format!("terminal-{index}")))
        .collect();

    for id in &ids {
        manager
            .open(open_request(
                id.clone(),
                cwd.path(),
                interactive_shell_command(),
            ))
            .expect("spawn interactive shell");
    }
    assert_eq!(manager.ids().len(), ids.len());

    let started = Instant::now();
    {
        let manager = Arc::clone(&manager);
        run_bounded("close_all", CLOSE_TIMEOUT, move || manager.close_all());
    }
    let elapsed = started.elapsed();
    assert!(
        elapsed < CLOSE_TIMEOUT,
        "close_all took {elapsed:?}, which means teardown blocked"
    );

    assert!(manager.ids().is_empty());
    for id in &ids {
        match manager.snapshot(id) {
            Err(TerminalError::Unknown { .. }) => {}
            other => panic!("{id} should be unknown after close_all, got {other:?}"),
        }
    }
}

#[test]
fn dropping_the_manager_closes_every_session() {
    let manager = test_manager();
    let cwd = tempfile::tempdir().expect("temp working directory");

    for index in 0..2 {
        manager
            .open(open_request(
                TerminalId::new("thread-drop", format!("terminal-{index}")),
                cwd.path(),
                interactive_shell_command(),
            ))
            .expect("spawn interactive shell");
    }

    let started = Instant::now();
    {
        let manager = Arc::clone(&manager);
        run_bounded("manager-drop", CLOSE_TIMEOUT, move || drop(manager));
    }
    let elapsed = started.elapsed();
    assert!(
        elapsed < CLOSE_TIMEOUT,
        "dropping the manager took {elapsed:?}, which means Drop blocked"
    );
}

#[test]
fn open_rejects_invalid_inputs() {
    let manager = test_manager();
    let cwd = tempfile::tempdir().expect("temp working directory");

    // Blank and oversized ids.
    for id in [
        TerminalId::new("  ", "term-1"),
        TerminalId::new("thread-1", ""),
        TerminalId::new("t".repeat(129), "term-1"),
    ] {
        match manager.open(OpenTerminalRequest::new(id, cwd.path())) {
            Err(TerminalError::InvalidId { .. }) => {}
            other => panic!("expected InvalidId, got {other:?}"),
        }
    }

    // A working directory that does not exist.
    match manager.open(OpenTerminalRequest::new(
        TerminalId::new("thread-1", "missing-cwd"),
        cwd.path().join("does-not-exist"),
    )) {
        Err(TerminalError::Io { .. }) => {}
        other => panic!("expected an I/O error for a missing cwd, got {other:?}"),
    }

    // A working directory that is a file.
    let file = cwd.path().join("plain.txt");
    std::fs::write(&file, b"not a directory").expect("write temp file");
    match manager.open(OpenTerminalRequest::new(
        TerminalId::new("thread-1", "file-cwd"),
        &file,
    )) {
        Err(TerminalError::CwdInvalid { .. }) => {}
        other => panic!("expected CwdInvalid for a file cwd, got {other:?}"),
    }

    // Out-of-range dimensions.
    let mut out_of_range =
        OpenTerminalRequest::new(TerminalId::new("thread-1", "bad-dims"), cwd.path());
    out_of_range.dimensions = Some(TerminalDimensions { cols: 0, rows: 24 });
    match manager.open(out_of_range) {
        Err(TerminalError::InvalidDimensions { .. }) => {}
        other => panic!("expected InvalidDimensions, got {other:?}"),
    }

    assert!(manager.ids().is_empty(), "no session may be registered");
}

#[test]
fn open_rejects_a_duplicate_terminal_id_without_leaking_the_shell() {
    let manager = test_manager();
    let cwd = tempfile::tempdir().expect("temp working directory");
    let id = TerminalId::new("thread-dup", "terminal-dup");

    manager
        .open(open_request(
            id.clone(),
            cwd.path(),
            interactive_shell_command(),
        ))
        .expect("spawn interactive shell");

    match manager.open(open_request(
        id.clone(),
        cwd.path(),
        interactive_shell_command(),
    )) {
        Err(TerminalError::AlreadyOpen {
            thread_id,
            terminal_id,
        }) => {
            assert_eq!(thread_id, id.thread_id);
            assert_eq!(terminal_id, id.terminal_id);
        }
        other => panic!("expected AlreadyOpen, got {other:?}"),
    }

    assert_eq!(manager.ids(), vec![id.clone()], "only the first id remains");

    // Writes and resizes on the surviving session still work.
    manager
        .write(&id, b"echo rom-dup-survivor\r")
        .expect("write");
    manager
        .resize(&id, TerminalDimensions { cols: 81, rows: 25 })
        .expect("resize the surviving session");

    {
        let manager = Arc::clone(&manager);
        let id = id.clone();
        run_bounded("close-duplicate", CLOSE_TIMEOUT, move || manager.close(&id));
    }
}

#[test]
fn operations_on_unknown_terminals_report_unknown() {
    let manager = test_manager();
    let id = TerminalId::new("thread-unknown", "terminal-unknown");

    assert!(matches!(
        manager.write(&id, b"hi"),
        Err(TerminalError::Unknown { .. })
    ));
    assert!(matches!(
        manager.resize(&id, TerminalDimensions { cols: 80, rows: 24 }),
        Err(TerminalError::Unknown { .. })
    ));
    assert!(matches!(
        manager.clear(&id),
        Err(TerminalError::Unknown { .. })
    ));
    assert!(matches!(
        manager.snapshot(&id),
        Err(TerminalError::Unknown { .. })
    ));
    assert!(matches!(
        manager.subscribe(&id),
        Err(TerminalError::Unknown { .. })
    ));
    assert!(manager.ids().is_empty());
}
