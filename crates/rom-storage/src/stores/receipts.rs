//! Command idempotency receipts: `orchestration_v2_command_receipts` plus the Milestone 1
//! `orchestration_command_receipts`.
//!
//! A receipt is written in the same transaction as the command's events, so a client that retries
//! a command can read back the sequence the first attempt produced instead of replaying it.

use rusqlite::{Connection, OptionalExtension};

use crate::error::{SqlResultExt, StorageResult};

/// One V2 command outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandReceipt {
    /// Client-supplied command id (`PRIMARY KEY`, so one row per command).
    pub command_id: String,
    /// Thread the command targeted.
    pub thread_id: String,
    /// Concrete command type, e.g. `thread.archive`.
    pub command_type: String,
    /// ISO-8601 acceptance time.
    pub accepted_at: String,
    /// Event log position the command's events end at.
    pub result_sequence: i64,
    /// `accepted`, `applied`, or `error`.
    pub status: String,
    /// Failure detail for `error` receipts.
    pub error: Option<String>,
}

/// One Milestone 1 command outcome (`orchestration_command_receipts`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyCommandReceipt {
    /// Client-supplied command id.
    pub command_id: String,
    /// Aggregate kind, e.g. `thread`.
    pub aggregate_kind: String,
    /// Aggregate the command targeted.
    pub aggregate_id: String,
    /// ISO-8601 acceptance time.
    pub accepted_at: String,
    /// Event log position the command's events end at.
    pub result_sequence: i64,
    /// `accepted`, `applied`, or `error`.
    pub status: String,
    /// Failure detail for `error` receipts.
    pub error: Option<String>,
    /// V1 command type; defaults to `legacy` in the schema.
    pub command_type: String,
}

/// Writes a V2 receipt, returning `false` when the command was already recorded.
///
/// The insert is `OR IGNORE` so a redelivered command keeps its original sequence instead of
/// overwriting a completed result.
pub fn record(connection: &Connection, receipt: &CommandReceipt) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "INSERT OR IGNORE INTO orchestration_v2_command_receipts (
                 command_id, thread_id, command_type, accepted_at, result_sequence, status, error
             ) VALUES (:command_id, :thread_id, :command_type, :accepted_at, :result_sequence,
                       :status, :error)",
            rusqlite::named_params! {
                ":command_id": receipt.command_id,
                ":thread_id": receipt.thread_id,
                ":command_type": receipt.command_type,
                ":accepted_at": receipt.accepted_at,
                ":result_sequence": receipt.result_sequence,
                ":status": receipt.status,
                ":error": receipt.error,
            },
        )
        .sql("record command receipt")?;
    Ok(changed == 1)
}

/// Reads a V2 receipt by command id.
pub fn find(connection: &Connection, command_id: &str) -> StorageResult<Option<CommandReceipt>> {
    connection
        .query_row(
            "SELECT command_id, thread_id, command_type, accepted_at, result_sequence, status, error
             FROM orchestration_v2_command_receipts
             WHERE command_id = ?1",
            [command_id],
            |row| {
                Ok(CommandReceipt {
                    command_id: row.get("command_id")?,
                    thread_id: row.get("thread_id")?,
                    command_type: row.get("command_type")?,
                    accepted_at: row.get("accepted_at")?,
                    result_sequence: row.get("result_sequence")?,
                    status: row.get("status")?,
                    error: row.get("error")?,
                })
            },
        )
        .optional()
        .sql("read command receipt")
}

/// Rewrites the outcome of an already-accepted V2 command (used when an accepted command fails
/// later in the same turn).
pub fn update_status(
    connection: &Connection,
    command_id: &str,
    status: &str,
    result_sequence: i64,
    error: Option<&str>,
) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "UPDATE orchestration_v2_command_receipts
             SET status = :status, result_sequence = :result_sequence, error = :error
             WHERE command_id = :command_id",
            rusqlite::named_params! {
                ":command_id": command_id,
                ":status": status,
                ":result_sequence": result_sequence,
                ":error": error,
            },
        )
        .sql("update command receipt")?;
    Ok(changed == 1)
}

/// Number of recorded V2 receipts.
pub fn count(connection: &Connection) -> StorageResult<i64> {
    let count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM orchestration_v2_command_receipts",
            [],
            |row| row.get(0),
        )
        .sql("count command receipts")?;
    Ok(count)
}

/// Writes a Milestone 1 receipt, returning `false` when the command was already recorded.
pub fn record_legacy(
    connection: &Connection,
    receipt: &LegacyCommandReceipt,
) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "INSERT OR IGNORE INTO orchestration_command_receipts (
                 command_id, aggregate_kind, aggregate_id, accepted_at, result_sequence, status,
                 error, command_type
             ) VALUES (:command_id, :aggregate_kind, :aggregate_id, :accepted_at,
                       :result_sequence, :status, :error, :command_type)",
            rusqlite::named_params! {
                ":command_id": receipt.command_id,
                ":aggregate_kind": receipt.aggregate_kind,
                ":aggregate_id": receipt.aggregate_id,
                ":accepted_at": receipt.accepted_at,
                ":result_sequence": receipt.result_sequence,
                ":status": receipt.status,
                ":error": receipt.error,
                ":command_type": receipt.command_type,
            },
        )
        .sql("record legacy command receipt")?;
    Ok(changed == 1)
}

/// Reads a Milestone 1 receipt by command id.
pub fn find_legacy(
    connection: &Connection,
    command_id: &str,
) -> StorageResult<Option<LegacyCommandReceipt>> {
    connection
        .query_row(
            "SELECT command_id, aggregate_kind, aggregate_id, accepted_at, result_sequence, status,
                    error, command_type
             FROM orchestration_command_receipts
             WHERE command_id = ?1",
            [command_id],
            |row| {
                Ok(LegacyCommandReceipt {
                    command_id: row.get("command_id")?,
                    aggregate_kind: row.get("aggregate_kind")?,
                    aggregate_id: row.get("aggregate_id")?,
                    accepted_at: row.get("accepted_at")?,
                    result_sequence: row.get("result_sequence")?,
                    status: row.get("status")?,
                    error: row.get("error")?,
                    command_type: row.get("command_type")?,
                })
            },
        )
        .optional()
        .sql("read legacy command receipt")
}
