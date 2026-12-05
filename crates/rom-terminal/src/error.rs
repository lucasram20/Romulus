//! Typed errors for PTY session lifecycle, I/O, and protocol operations.

use std::io;

use thiserror::Error;

/// Errors returned by [`crate::TerminalManager`] and PTY session operations.
#[derive(Debug, Error)]
pub enum TerminalError {
    /// No session is registered under the requested terminal id.
    #[error("unknown terminal: thread {thread_id}, terminal {terminal_id}")]
    Unknown {
        /// Thread part of the requested id.
        thread_id: String,
        /// Terminal part of the requested id.
        terminal_id: String,
    },

    /// A requested terminal id violates the protocol constraints (trimmed,
    /// non-empty, at most 128 characters).
    #[error(
        "invalid terminal id: thread and terminal ids must be trimmed, non-empty, and at most 128 characters"
    )]
    InvalidId {
        /// Thread part of the requested id.
        thread_id: String,
        /// Terminal part of the requested id.
        terminal_id: String,
    },

    /// A session is already registered under the requested terminal id.
    #[error("terminal already open: thread {thread_id}, terminal {terminal_id}")]
    AlreadyOpen {
        /// Thread part of the requested id.
        thread_id: String,
        /// Terminal part of the requested id.
        terminal_id: String,
    },

    /// The working directory does not exist or is not a directory.
    #[error("terminal cwd is not an accessible directory: {cwd}")]
    CwdInvalid {
        /// Offending working directory.
        cwd: String,
    },

    /// The PTY pair could not be opened or the child process could not be spawned.
    #[error("failed to spawn terminal shell {shell} for terminal {terminal_id}: {message}")]
    Spawn {
        /// Terminal that failed to start.
        terminal_id: String,
        /// Shell program that was requested.
        shell: String,
        /// Underlying failure description.
        message: String,
    },

    /// Writing to the PTY failed, or the session is no longer running.
    #[error("failed to write to terminal {terminal_id}: {message}")]
    Write {
        /// Terminal whose write failed.
        terminal_id: String,
        /// Underlying failure description.
        message: String,
    },

    /// The requested window size violates the protocol bounds.
    #[error("invalid terminal dimensions {cols}x{rows}: cols must be 1..=1000 and rows 1..=500")]
    InvalidDimensions {
        /// Requested column count.
        cols: u16,
        /// Requested row count.
        rows: u16,
    },

    /// Resizing the PTY failed.
    #[error("failed to resize terminal {terminal_id} to {cols}x{rows}: {message}")]
    Resize {
        /// Terminal whose resize failed.
        terminal_id: String,
        /// Requested column count.
        cols: u16,
        /// Requested row count.
        rows: u16,
        /// Underlying failure description.
        message: String,
    },

    /// Generic I/O failure while operating a session.
    #[error("terminal I/O error for {terminal_id}: {source}")]
    Io {
        /// Terminal the operation belonged to.
        terminal_id: String,
        /// Underlying I/O error.
        #[source]
        source: io::Error,
    },
}

impl TerminalError {
    /// Builds a [`TerminalError::Spawn`] from an opaque backend error.
    pub fn spawn(
        terminal_id: impl Into<String>,
        shell: impl Into<String>,
        cause: &(impl std::fmt::Display + ?Sized),
    ) -> Self {
        Self::Spawn {
            terminal_id: terminal_id.into(),
            shell: shell.into(),
            message: cause.to_string(),
        }
    }
}
