//! Typed errors for every fallible operation in the crate.

use std::io;
use std::path::PathBuf;

/// Why a Git process could not do what was asked.
#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("`{operation}` failed in {}: git exited with {exit_code:?}: {detail}", cwd.display())]
    Command {
        operation: &'static str,
        cwd: PathBuf,
        exit_code: Option<i32>,
        detail: String,
    },

    #[error("`{operation}` could not start git in {}: {source}", cwd.display())]
    Spawn {
        operation: &'static str,
        cwd: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("`{operation}` could not use {}: {source}", path.display())]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("`{operation}` timed out in {} after {seconds}s", cwd.display())]
    Timeout {
        operation: &'static str,
        cwd: PathBuf,
        seconds: u64,
    },

    #[error("`{operation}` produced more than {limit_bytes} bytes of output")]
    OutputLimit {
        operation: &'static str,
        limit_bytes: usize,
    },

    #[error("`{path}` is not a safe location: {reason}")]
    UnsafePath { path: PathBuf, reason: &'static str },

    #[error("{} is not inside a Git repository", path.display())]
    NotARepository { path: PathBuf },

    #[error("`{operation}` could not read {field} as UTF-8")]
    Encoding {
        operation: &'static str,
        field: &'static str,
    },

    #[error("`{operation}` returned output this crate cannot parse: {detail}")]
    Parse {
        operation: &'static str,
        detail: String,
    },

    #[error("ref `{refname}` does not exist in {}", cwd.display())]
    RefNotFound { refname: String, cwd: PathBuf },

    #[error("`{refname}` is not a valid Git ref name: {reason}")]
    InvalidRef {
        refname: String,
        reason: &'static str,
    },
}

/// Why a project file could not be read or understood.
#[derive(Debug, thiserror::Error)]
pub enum ProjectConfigError {
    #[error("could not read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("{} is not valid JSON: {source}", path.display())]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error("{} has an invalid `{field}`: {reason}", path.display())]
    Invalid {
        path: PathBuf,
        field: &'static str,
        reason: String,
    },
}

/// Why a hidden-ref checkpoint could not be captured, read, or restored.
#[derive(Debug, thiserror::Error)]
pub enum CheckpointError {
    #[error(transparent)]
    Git(#[from] GitError),

    #[error("checkpoint `{checkpoint_id}` does not exist for thread `{thread_id}`")]
    NotFound {
        thread_id: String,
        checkpoint_id: String,
    },

    #[error("`{value}` is not a usable checkpoint {kind}: {reason}")]
    InvalidName {
        kind: &'static str,
        value: String,
        reason: &'static str,
    },

    #[error("could not prepare the isolated checkpoint index at {}: {source}", path.display())]
    ScratchIndex {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("could not read or write {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("checkpoint `{reference}` produced no commit")]
    EmptyCommit { reference: String },

    #[error("`{operation}` produced more output than a checkpoint can trust")]
    Truncated { operation: &'static str },

    #[error(transparent)]
    Diff(#[from] DiffError),
}

/// Why a diff could not be produced.
#[derive(Debug, thiserror::Error)]
pub enum DiffError {
    #[error(transparent)]
    Git(#[from] GitError),

    #[error("`{operation}` returned output this crate cannot parse: {detail}")]
    Parse {
        operation: &'static str,
        detail: String,
    },
}

/// The coarse reason a source host refused or could not serve a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForgeFailureReason {
    Unauthenticated,
    Forbidden,
    RateLimited,
    NotFound,
    Unreachable,
    Invalid,
}

impl ForgeFailureReason {
    /// The wire name used by `packages/contracts/src/sourceControl.ts`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unauthenticated => "unauthenticated",
            Self::Forbidden => "forbidden",
            Self::RateLimited => "rate-limited",
            Self::NotFound => "not-found",
            Self::Unreachable => "unreachable",
            Self::Invalid => "invalid",
        }
    }
}

/// Why a forge or issue tracker call failed.
#[derive(Debug, thiserror::Error)]
pub enum ForgeError {
    #[error("`{provider}` rejected the configured base URL `{base_url}`: {detail}")]
    InvalidBaseUrl {
        provider: &'static str,
        base_url: String,
        detail: String,
    },

    #[error("`{provider}` cannot build a request for `{operation}`: {detail}")]
    InvalidRequest {
        provider: &'static str,
        operation: &'static str,
        detail: String,
    },

    #[error("`{provider}` could not reach the host for `{operation}`: {source}")]
    Transport {
        provider: &'static str,
        operation: &'static str,
        #[source]
        source: reqwest::Error,
    },

    #[error("`{provider}` answered `{operation}` with HTTP {status}: {message}")]
    Status {
        provider: &'static str,
        operation: &'static str,
        status: u16,
        message: String,
    },

    #[error("`{provider}` sent a `{operation}` response this crate cannot read: {detail}")]
    Decode {
        provider: &'static str,
        operation: &'static str,
        detail: String,
    },

    #[error("`{provider}` does not support `{operation}`")]
    Unsupported {
        provider: &'static str,
        operation: &'static str,
    },

    #[error("`{provider}` is not configured to perform `{operation}`")]
    NotConfigured {
        provider: &'static str,
        operation: &'static str,
    },

    #[error("`{value}` is not a valid repository slug: {reason}")]
    InvalidRepository { value: String, reason: &'static str },
}

impl ForgeError {
    /// The failure reason reported to clients, where the host makes it clear.
    pub fn failure_reason(&self) -> Option<ForgeFailureReason> {
        match self {
            Self::Status { status, .. } => Some(match status {
                401 => ForgeFailureReason::Unauthenticated,
                403 => ForgeFailureReason::Forbidden,
                404 => ForgeFailureReason::NotFound,
                429 => ForgeFailureReason::RateLimited,
                _ => ForgeFailureReason::Invalid,
            }),
            Self::Transport { .. } => Some(ForgeFailureReason::Unreachable),
            Self::Decode { .. } => Some(ForgeFailureReason::Invalid),
            Self::InvalidBaseUrl { .. }
            | Self::InvalidRequest { .. }
            | Self::InvalidRepository { .. } => Some(ForgeFailureReason::Invalid),
            Self::Unsupported { .. } | Self::NotConfigured { .. } => None,
        }
    }
}

/// Any error this crate can return from a top-level operation.
#[derive(Debug, thiserror::Error)]
pub enum VcsError {
    #[error(transparent)]
    Git(#[from] GitError),

    #[error(transparent)]
    ProjectConfig(#[from] ProjectConfigError),

    #[error(transparent)]
    Checkpoint(#[from] CheckpointError),

    #[error(transparent)]
    Diff(#[from] DiffError),

    #[error(transparent)]
    Forge(#[from] ForgeError),
}
