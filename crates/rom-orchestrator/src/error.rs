//! Typed errors for `rom-orchestrator`.

use rom_storage::StorageError;
use thiserror::Error;

/// Convenience alias for results returned by `rom-orchestrator`.
pub type OrchestratorResult<T> = Result<T, OrchestratorError>;

/// Everything a decision, commit, stream read, or effect run can fail with.
#[derive(Debug, Error)]
pub enum OrchestratorError {
    /// The command names an aggregate this environment does not have.
    #[error("{entity} {id} does not exist")]
    NotFound {
        /// Aggregate kind, such as `thread`.
        entity: &'static str,
        /// Aggregate id from the command.
        id: String,
    },

    /// The command would create an aggregate id that is already taken.
    #[error("{entity} {id} already exists")]
    AlreadyExists {
        /// Aggregate kind, such as `project`.
        entity: &'static str,
        /// Aggregate id from the command.
        id: String,
    },

    /// The command asks for a lifecycle step the current state does not allow.
    #[error("cannot move {entity} {id} from {from} to {to}")]
    InvalidTransition {
        /// Aggregate kind, such as `run`.
        entity: &'static str,
        /// Aggregate id from the command.
        id: String,
        /// Current lifecycle state.
        from: String,
        /// State the command asked for.
        to: String,
    },

    /// A server-internal command arrived over the client dispatch path.
    #[error("command {command_type} is server internal and cannot be dispatched by a client")]
    ServerInternalCommand {
        /// Wire command type that was refused.
        command_type: String,
    },

    /// The command's own fields do not describe an applicable operation.
    #[error("invalid {command_type} command: {detail}")]
    InvalidCommand {
        /// Wire command type that was refused.
        command_type: String,
        /// What about the command is unusable.
        detail: String,
    },

    /// The thread is soft-deleted, so nothing can be written to it any more.
    #[error("thread {thread_id} was deleted and cannot accept {command_type}")]
    ThreadDeleted {
        /// Deleted thread id.
        thread_id: String,
        /// Wire command type that was refused.
        command_type: String,
    },

    /// A replay cursor points past the live stream head.
    #[error("replay cursor {cursor} is ahead of the live stream head {head}")]
    StreamCursorAhead {
        /// Cursor the subscriber asked for.
        cursor: u64,
        /// Highest sequence the hub has emitted.
        head: u64,
    },

    /// An outbox row could not be settled, so the worker must stop claiming.
    #[error("effect {effect_id} could not be settled: {detail}")]
    EffectSettlement {
        /// Effect the worker was holding.
        effect_id: String,
        /// Why the settlement did not apply.
        detail: String,
    },

    /// JSON encoding or decoding of a payload failed.
    #[error("serializing {operation} failed: {source}")]
    Serialization {
        /// What was being encoded.
        operation: &'static str,
        /// Underlying serde failure.
        #[source]
        source: serde_json::Error,
    },

    /// The database rejected a read or a commit.
    #[error(transparent)]
    Storage(#[from] StorageError),
}
