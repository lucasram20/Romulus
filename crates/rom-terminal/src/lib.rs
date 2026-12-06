//! Cross-platform PTY lifecycle, scrollback ring buffer, and output streaming
//! protocol for Romulus terminals.
//!
//! - [`ring_buffer`] — byte-bounded scrollback with monotonic stream offsets.
//! - [`protocol`] — wire-compatible [`TerminalEvent`] stream, UTF-8 carry
//!   decoding, and bounded windowed output delivery.
//! - [`pty`] — portable PTY sessions (`portable-pty`: ConPTY on Windows, Unix
//!   PTY on macOS/Linux) with a dedicated blocking reader thread and clean
//!   teardown of the exact spawned child.
//! - [`manager`] — [`TerminalManager`], the registry front-end.
//!
//! Raw output never blocks a Tokio worker thread: a dedicated reader thread
//! appends to the scrollback buffer and forwards chunks through a bounded
//! channel to a pump thread, which coalesces them and feeds a
//! `tokio::sync::broadcast` channel.

pub mod error;
pub mod manager;
pub mod protocol;
pub mod pty;
pub mod ring_buffer;

pub use error::TerminalError;
pub use manager::{OpenTerminalRequest, TerminalId, TerminalManager, TerminalManagerConfig};
pub use protocol::{
    DecodedChunk, MAX_TRACE_EVENTS_PER_WINDOW, OutputWindow, TRACE_COALESCE_INTERVAL,
    TerminalDimensions, TerminalEvent, TerminalSnapshot, TerminalStatus, TerminalTraceDecision,
    TerminalTraceLimiter, Utf8StreamDecoder, iso8601_from_epoch_ms,
};
pub use ring_buffer::{
    DEFAULT_SCROLLBACK_CAPACITY, MAX_REPLAY_BYTES, ScrollbackRingBuffer, cap_replay_utf8,
};
