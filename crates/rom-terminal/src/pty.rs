//! Portable PTY session internals: spawn, dedicated blocking reader, event
//! pump, waiter, and teardown.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use portable_pty::{Child, ChildKiller, CommandBuilder, MasterPty, PtySize};

use crate::error::TerminalError;
use crate::protocol::{
    OutputWindow, TerminalEvent, TerminalSnapshot, TerminalStatus, TerminalTraceDecision,
    TerminalTraceLimiter, Utf8StreamDecoder, epoch_ms_now,
};
use crate::ring_buffer::{MAX_REPLAY_BYTES, ScrollbackRingBuffer};

/// Environment variables inherited from the server process that must not leak
/// into terminal shells (multiplexer panes and in-process ports).
const ENV_BLOCKLIST: [&str; 10] = [
    "PORT",
    "ELECTRON_RENDERER_PORT",
    "ELECTRON_RUN_AS_NODE",
    "TMUX",
    "TMUX_PANE",
    "STY",
    "WINDOW",
    "ZELLIJ",
    "ZELLIJ_SESSION_NAME",
    "ZELLIJ_PANE_ID",
];

/// Size of one raw read from the PTY master.
const READER_BUFFER_BYTES: usize = 8192;
/// Bound on chunks queued between the reader thread and the pump thread.
const PUMP_CHANNEL_BOUND: usize = 1024;
/// Upper bound on acquiring the writer lock during teardown, so a write blocked
/// on a full PTY input buffer cannot wedge `close`.
const WRITER_LOCK_TIMEOUT: Duration = Duration::from_millis(250);
/// Upper bound on waiting for the exact child to be reaped after termination, so
/// the ConPTY master is released only once its client is gone.
#[cfg(windows)]
const EXIT_AFTER_TERMINATION_TIMEOUT: Duration = Duration::from_millis(500);
/// Upper bound on draining remaining PTY output after `child.wait()` returns
/// before `reader_loop` observes EOF (common on Windows ConPTY for fast commands).
const EXIT_DRAIN_WINDOW: Duration = Duration::from_millis(500);

/// Mutable lifecycle state of one session.
#[derive(Debug)]
pub(crate) struct SessionState {
    pub(crate) status: TerminalStatus,
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    pub(crate) pid: Option<u32>,
    pub(crate) exit_code: Option<i32>,
    pub(crate) exit_signal: Option<String>,
    pub(crate) sequence: u64,
    pub(crate) updated_at_epoch_ms: u64,
}

/// Items forwarded from the reader and waiter threads to the pump thread.
pub(crate) enum PumpItem {
    /// Raw output chunk at its stream offset.
    Chunk { offset: u64, data: Vec<u8> },
    /// A clear marker; the pump flushes buffered output, then broadcasts the
    /// `cleared` event so it can never overtake pending output.
    Clear,
    /// A failure worth surfacing to viewers.
    Error(String),
    /// The PTY master reader reached EOF and will produce no further chunks.
    ReaderEof,
    /// The child process exited.
    Exit {
        exit_code: Option<i32>,
        signal: Option<String>,
    },
}

/// Shared state of one live terminal session.
///
/// Raw output flows: reader thread (blocking `read`) → scrollback ring buffer +
/// bounded channel → pump thread (coalescing window) → Tokio broadcast channel.
/// No Tokio worker thread ever performs blocking I/O.
pub(crate) struct SessionCore {
    pub(crate) id: crate::manager::TerminalId,
    pub(crate) cwd: PathBuf,
    ring: Mutex<ScrollbackRingBuffer>,
    state: Mutex<SessionState>,
    state_changed: Condvar,
    events: tokio::sync::broadcast::Sender<TerminalEvent>,
    /// Serializes pump batches against lifecycle broadcasts so subscribers
    /// never observe output overtaking a resize or clear.
    event_lock: Mutex<()>,
    /// Output chunks at or below this stream offset were dropped by a clear and
    /// must not reach subscribers.
    stale_below: AtomicU64,
    /// Held so the pump only sees a disconnected channel once the session is
    /// truly gone, even if the reader thread already ended.
    pump_keepalive: SyncSender<PumpItem>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    killer: Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>,
    close_grace: Duration,
}

impl std::fmt::Debug for SessionCore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SessionCore")
            .field("id", &self.id)
            .field("status", &self.state.lock().status)
            .finish_non_exhaustive()
    }
}

impl Drop for SessionCore {
    fn drop(&mut self) {
        self.close_with_grace(self.close_grace);
    }
}

impl SessionCore {
    /// Broadcasts an event to subscribers. No-op when nobody is listening.
    pub(crate) fn broadcast(&self, event: TerminalEvent) {
        let _guard = self.event_lock.lock();
        let _ = self.events.send(event);
    }

    /// Advances the monotonic per-session event sequence and timestamp.
    fn advance_sequence(&self) {
        let mut state = self.state.lock();
        state.sequence += 1;
        state.updated_at_epoch_ms = epoch_ms_now();
    }

    /// Records new grid dimensions after a successful resize.
    pub(crate) fn set_dimensions(&self, cols: u16, rows: u16) {
        {
            let mut state = self.state.lock();
            state.cols = cols;
            state.rows = rows;
        }
        self.advance_sequence();
    }

    /// Point-in-time snapshot of the session.
    pub(crate) fn snapshot(&self) -> TerminalSnapshot {
        let (history, byte_offset, dropped_bytes) = {
            let ring = self.ring.lock();
            (
                ring.snapshot_utf8_capped(MAX_REPLAY_BYTES),
                ring.end_offset(),
                ring.dropped_bytes(),
            )
        };
        let state = self.state.lock();
        TerminalSnapshot {
            thread_id: self.id.thread_id.clone(),
            terminal_id: self.id.terminal_id.clone(),
            cwd: self.cwd.to_string_lossy().into_owned(),
            status: state.status,
            pid: state.pid,
            cols: state.cols,
            rows: state.rows,
            history,
            byte_offset,
            dropped_bytes,
            exit_code: state.exit_code,
            exit_signal: state.exit_signal.clone(),
            sequence: state.sequence,
            updated_at_epoch_ms: state.updated_at_epoch_ms,
        }
    }

    /// Writes raw bytes to the PTY, or fails when the session is not running.
    pub(crate) fn write(&self, data: &[u8]) -> Result<(), TerminalError> {
        let mut writer = self.writer.lock();
        match writer.as_mut() {
            Some(writer) => writer
                .write_all(data)
                .and_then(|()| writer.flush())
                .map_err(|error| TerminalError::Write {
                    terminal_id: self.id.terminal_id.clone(),
                    message: error.to_string(),
                }),
            None => Err(TerminalError::Write {
                terminal_id: self.id.terminal_id.clone(),
                message: "terminal is not running".into(),
            }),
        }
    }

    /// Clears the scrollback and marks all output produced so far stale, so
    /// chunks already queued for delivery cannot reappear after the `cleared`
    /// event. The `cleared` broadcast itself is routed through the pump so it
    /// is ordered after any pending output chunks.
    pub(crate) fn clear(&self) {
        {
            let mut ring = self.ring.lock();
            ring.clear();
            self.stale_below.store(ring.end_offset(), Ordering::Release);
        }
        self.advance_sequence();
        self.broadcast_marker(PumpItem::Clear, TerminalEvent::Cleared);
    }

    /// Sends a pump marker; falls back to a direct broadcast when the pump is
    /// unreachable (session teardown).
    fn broadcast_marker(&self, marker: PumpItem, fallback: TerminalEvent) {
        // `send` blocks only while the bounded pump channel drains; a
        // disconnected pump means no subscribers remain to order against.
        if self.pump_keepalive.send(marker).is_err() {
            self.broadcast(fallback);
        }
    }

    /// Tears the session down, terminating the exact spawned child.
    ///
    /// Order is platform-aware and every step is bounded so `close` can be called
    /// from a Tokio worker or from `Drop` without wedging: stop writes, detach
    /// the Unix master (SIGHUP to the shell's foreground group), wait briefly for
    /// a voluntary exit, then terminate the exact spawned child handle. On
    /// Windows the ConPTY master is released last, once its client is gone.
    ///
    /// No process enumeration or name matching is ever used: only the child
    /// handle captured at spawn is signalled.
    pub(crate) fn close(&self) {
        self.close_with_grace(self.close_grace);
    }

    fn close_with_grace(&self, grace: Duration) {
        // Closing the writer first prevents writes into a closing PTY. A write
        // already blocked on a full input buffer must not wedge teardown, so the
        // lock is taken with a bound instead of blocking forever.
        if let Some(mut writer) = self.writer.try_lock_for(WRITER_LOCK_TIMEOUT) {
            *writer = None;
        }

        // On Unix, dropping the master hangs up the controlling terminal, so the
        // shell's foreground process group gets SIGHUP and can shut down on its
        // own. ConPTY's close can block until its client is gone, so on Windows
        // the master is released only after the exact child was terminated.
        #[cfg(unix)]
        {
            *self.master.lock() = None;
        }

        self.wait_for_exit(grace);

        // Terminate only the handle captured at spawn: never a process matched
        // by name, path, or pattern.
        if let Some(mut killer) = self.killer.lock().take()
            && let Err(error) = killer.kill()
        {
            tracing::debug!(
                terminal_id = %self.id.terminal_id,
                "terminal child already terminated: {error}"
            );
        }

        #[cfg(windows)]
        {
            self.wait_for_exit(EXIT_AFTER_TERMINATION_TIMEOUT);
            *self.master.lock() = None;
        }
    }

    /// Waits, bounded by `timeout`, for the pump to record that the shell is no
    /// longer running.
    fn wait_for_exit(&self, timeout: Duration) {
        if timeout == Duration::ZERO {
            return;
        }
        let deadline = Instant::now() + timeout;
        let mut state = self.state.lock();
        while state.status == TerminalStatus::Running {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining == Duration::ZERO {
                break;
            }
            self.state_changed.wait_for(&mut state, remaining);
        }
    }

    /// Resizes the PTY master, returning a failure description on error.
    pub(crate) fn resize_master(&self, size: PtySize) -> Result<(), String> {
        let master = self.master.lock();
        match master.as_ref() {
            Some(master) => master.resize(size).map_err(|error| error.to_string()),
            None => Err("terminal is not running".into()),
        }
    }

    /// Subscribes to the live event stream.
    pub(crate) fn subscribe(&self) -> tokio::sync::broadcast::Receiver<TerminalEvent> {
        self.events.subscribe()
    }
}

/// One-shot input bundle for spawning a session.
pub(crate) struct SpawnRequest {
    pub(crate) cwd: PathBuf,
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
    pub(crate) dimensions: crate::protocol::TerminalDimensions,
    pub(crate) env: std::collections::HashMap<String, String>,
    pub(crate) capacity: usize,
    pub(crate) close_grace: Duration,
    pub(crate) broadcast_capacity: usize,
}

/// Spawns a shell in a fresh PTY and starts its reader, pump, and waiter threads.
///
/// # Errors
/// Returns [`TerminalError::Spawn`] when the PTY pair or child process cannot
/// be created, and [`TerminalError::Io`] when a session thread cannot start
/// (the partially built session is torn down first).
pub(crate) fn spawn_session(
    id: crate::manager::TerminalId,
    request: SpawnRequest,
) -> Result<std::sync::Arc<SessionCore>, TerminalError> {
    let pty_system = portable_pty::native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: request.dimensions.rows,
            cols: request.dimensions.cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|error| TerminalError::spawn(&id.terminal_id, &request.program, &error))?;

    let mut command = CommandBuilder::new(&request.program);
    command.args(request.args.iter());
    command.cwd(&request.cwd);
    for (key, value) in &request.env {
        command.env(key, value);
    }
    for key in ENV_BLOCKLIST {
        command.env_remove(key);
    }
    #[cfg(windows)]
    if command.get_env("TERM").is_none() {
        // ConPTY ignores the PTY name option; TERM must be set explicitly.
        command.env("TERM", "xterm-256color");
    }

    let child = pair
        .slave
        .spawn_command(command)
        .map_err(|error| TerminalError::spawn(&id.terminal_id, &request.program, &error))?;
    let pid = child.process_id();
    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|error| TerminalError::spawn(&id.terminal_id, &request.program, &error))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|error| TerminalError::spawn(&id.terminal_id, &request.program, &error))?;
    let killer = child.clone_killer();

    let (pump_sender, pump_receiver) =
        std::sync::mpsc::sync_channel::<PumpItem>(PUMP_CHANNEL_BOUND);
    let core = std::sync::Arc::new(SessionCore {
        id,
        cwd: request.cwd,
        ring: Mutex::new(ScrollbackRingBuffer::with_capacity(request.capacity)),
        state: Mutex::new(SessionState {
            status: TerminalStatus::Running,
            cols: request.dimensions.cols,
            rows: request.dimensions.rows,
            pid,
            exit_code: None,
            exit_signal: None,
            sequence: 0,
            updated_at_epoch_ms: epoch_ms_now(),
        }),
        state_changed: Condvar::new(),
        events: tokio::sync::broadcast::channel(request.broadcast_capacity).0,
        event_lock: Mutex::new(()),
        stale_below: AtomicU64::new(0),
        pump_keepalive: pump_sender.clone(),
        master: Mutex::new(Some(pair.master)),
        writer: Mutex::new(Some(writer)),
        killer: Mutex::new(Some(killer)),
        close_grace: request.close_grace,
    });

    if let Err(error) = start_threads(&core, reader, child, pump_receiver, pump_sender) {
        if let Some(mut killer) = core.killer.lock().take() {
            let _ = killer.kill();
        }
        core.close_with_grace(Duration::ZERO);
        return Err(error);
    }
    Ok(core)
}

/// Starts the three dedicated blocking threads backing one session.
fn start_threads(
    core: &std::sync::Arc<SessionCore>,
    reader: Box<dyn Read + Send>,
    mut child: Box<dyn Child + Send + Sync>,
    receiver: std::sync::mpsc::Receiver<PumpItem>,
    sender: SyncSender<PumpItem>,
) -> Result<(), TerminalError> {
    let reader_sender = sender.clone();
    let reader_core = std::sync::Arc::clone(core);
    let reader_result = std::thread::Builder::new()
        .name(format!("rom-terminal-reader-{}", core.id.terminal_id))
        .spawn(move || reader_loop(reader, reader_core, reader_sender));

    let waiter_sender = sender;
    let waiter_result = std::thread::Builder::new()
        .name(format!("rom-terminal-waiter-{}", core.id.terminal_id))
        .spawn(move || {
            let item = wait_for_exit(&mut child);
            let _ = waiter_sender.send(item);
        });

    let pump_core = std::sync::Arc::clone(core);
    let pump_result = std::thread::Builder::new()
        .name(format!("rom-terminal-pump-{}", core.id.terminal_id))
        .spawn(move || pump_loop(receiver, pump_core));

    match (reader_result, waiter_result, pump_result) {
        (Ok(_), Ok(_), Ok(_)) => Ok(()),
        (reader_result, waiter_result, pump_result) => {
            let error = reader_result
                .err()
                .or(waiter_result.err())
                .or(pump_result.err())
                .unwrap_or_else(|| {
                    std::io::Error::other("terminal session thread failed to start")
                });
            Err(TerminalError::Io {
                terminal_id: core.id.terminal_id.clone(),
                source: error,
            })
        }
    }
}

/// Waits for the exact spawned child and maps its status into a pump item.
fn wait_for_exit(child: &mut Box<dyn Child + Send + Sync>) -> PumpItem {
    match child.wait() {
        Ok(status) => PumpItem::Exit {
            exit_code: i32::try_from(status.exit_code()).ok(),
            signal: status.signal().map(str::to_owned),
        },
        Err(error) => PumpItem::Error(format!("failed to await terminal exit: {error}")),
    }
}

/// Blocking reader loop: appends PTY output into the scrollback ring buffer and
/// forwards chunks to the pump without ever blocking a Tokio worker thread.
fn reader_loop(
    mut reader: Box<dyn Read + Send>,
    core: std::sync::Arc<SessionCore>,
    sender: SyncSender<PumpItem>,
) {
    let mut buffer = vec![0u8; READER_BUFFER_BYTES];
    // On headless Windows Server / CI hosts, ConPTY emits CSI 6n (Device Status
    // Report) at startup and blocks child output until a cursor position report
    // is written back. Reply once for that initial handshake probe.
    #[cfg(windows)]
    let mut conpty_dsr_answered = false;
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                #[cfg(windows)]
                if !conpty_dsr_answered && buffer[..read].windows(4).any(|w| w == b"\x1b[6n") {
                    conpty_dsr_answered = true;
                    let _ = core.write(b"\x1b[1;1R");
                }
                let offset = core.ring.lock().append(&buffer[..read]);
                let data = buffer[..read].to_vec();
                if sender.send(PumpItem::Chunk { offset, data }).is_err() {
                    break;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                let _ = sender.send(PumpItem::Error(format!("terminal reader failed: {error}")));
                break;
            }
        }
    }
    let _ = sender.send(PumpItem::ReaderEof);
}

/// Pending child exit awaiting PTY reader EOF or drain timeout.
struct PendingExit {
    exit_code: Option<i32>,
    signal: Option<String>,
    deadline: Instant,
}

/// Pump loop: coalesces chunks into windowed output events and forwards them
/// into the Tokio broadcast channel.
fn pump_loop(receiver: std::sync::mpsc::Receiver<PumpItem>, core: std::sync::Arc<SessionCore>) {
    let mut window = OutputWindow::new();
    let mut decoder = Utf8StreamDecoder::new();
    let mut trace_limiter = TerminalTraceLimiter::default_bounded();
    let mut reader_eof = false;
    let mut pending_exit: Option<PendingExit> = None;

    loop {
        let next_deadline = match (window.deadline(), pending_exit.as_ref().map(|p| p.deadline)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        if let Some(deadline) = next_deadline {
            let now = Instant::now();
            if now < deadline {
                match receiver.recv_timeout(deadline - now) {
                    Ok(item) => {
                        if handle_pump_item(
                            &mut window,
                            &mut decoder,
                            &mut trace_limiter,
                            &core,
                            item,
                            &mut reader_eof,
                            &mut pending_exit,
                        ) {
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if window.deadline().is_some_and(|d| Instant::now() >= d) {
                            flush_window(&mut window, &core);
                        }
                        if pending_exit
                            .as_ref()
                            .is_some_and(|p| Instant::now() >= p.deadline)
                            && let Some(exit) = pending_exit.take()
                        {
                            finalize_exit(&mut window, &core, exit.exit_code, exit.signal);
                            break;
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        if let Some(exit) = pending_exit.take() {
                            finalize_exit(&mut window, &core, exit.exit_code, exit.signal);
                        }
                        break;
                    }
                }
                continue;
            }
            if window.deadline().is_some_and(|d| now >= d) {
                flush_window(&mut window, &core);
            }
            if pending_exit.as_ref().is_some_and(|p| now >= p.deadline)
                && let Some(exit) = pending_exit.take()
            {
                finalize_exit(&mut window, &core, exit.exit_code, exit.signal);
                break;
            }
            continue;
        }

        match receiver.recv() {
            Ok(item) => {
                if handle_pump_item(
                    &mut window,
                    &mut decoder,
                    &mut trace_limiter,
                    &core,
                    item,
                    &mut reader_eof,
                    &mut pending_exit,
                ) {
                    break;
                }
            }
            Err(_) => {
                if let Some(exit) = pending_exit.take() {
                    finalize_exit(&mut window, &core, exit.exit_code, exit.signal);
                }
                break;
            }
        }
    }
}

/// Handles one pump item; returns `true` when the pump should stop.
fn handle_pump_item(
    window: &mut OutputWindow,
    decoder: &mut Utf8StreamDecoder,
    trace_limiter: &mut TerminalTraceLimiter,
    core: &SessionCore,
    item: PumpItem,
    reader_eof: &mut bool,
    pending_exit: &mut Option<PendingExit>,
) -> bool {
    match item {
        PumpItem::Chunk { offset, data } => {
            if offset < core.stale_below.load(Ordering::Acquire) {
                return false;
            }
            let text = decoder.decode(&data).text;
            let event = TerminalEvent::Output {
                data: bytes::Bytes::from(data),
                text,
                offset,
            };
            if window.push(event) {
                flush_window(window, core);
            }
            false
        }
        PumpItem::Clear => {
            flush_window(window, core);
            core.broadcast(TerminalEvent::Cleared);
            false
        }
        PumpItem::Error(message) => {
            flush_window(window, core);
            if let TerminalTraceDecision::Emit {
                coalesced_events,
                coalesced_bytes,
            } = trace_limiter.record(Instant::now(), message.len() as u64)
            {
                tracing::debug!(
                    terminal_id = %core.id.terminal_id,
                    coalesced_events,
                    coalesced_bytes,
                    "terminal pump error: {message}"
                );
            }
            core.broadcast(TerminalEvent::Error { message });
            false
        }
        PumpItem::ReaderEof => {
            *reader_eof = true;
            if let Some(exit) = pending_exit.take() {
                finalize_exit(window, core, exit.exit_code, exit.signal);
                return true;
            }
            false
        }
        PumpItem::Exit { exit_code, signal } => {
            if *reader_eof {
                finalize_exit(window, core, exit_code, signal);
                return true;
            }
            *pending_exit = Some(PendingExit {
                exit_code,
                signal,
                deadline: Instant::now() + EXIT_DRAIN_WINDOW,
            });
            false
        }
    }
}

/// Flushes buffered output, updates terminal state to `Exited`, and broadcasts `Exited`.
fn finalize_exit(
    window: &mut OutputWindow,
    core: &SessionCore,
    exit_code: Option<i32>,
    signal: Option<String>,
) {
    flush_window(window, core);
    {
        let mut state = core.state.lock();
        state.status = TerminalStatus::Exited;
        state.exit_code = exit_code;
        state.exit_signal = signal.clone();
        state.sequence += 1;
        state.updated_at_epoch_ms = epoch_ms_now();
        core.state_changed.notify_all();
    }
    core.broadcast(TerminalEvent::Exited {
        exit_code,
        exit_signal: signal,
    });
}

/// Emits every pending window batch.
fn flush_window(window: &mut OutputWindow, core: &SessionCore) {
    while let Some(batch) = window.take_batch(Instant::now()) {
        core.broadcast(batch);
    }
}
