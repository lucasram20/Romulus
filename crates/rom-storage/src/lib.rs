//! SQLite WAL persistence engine compatible with Milestone 1 `statev2.sqlite` (127 registered
//! migrations / 159 migration files).
//!
//! The engine mirrors `apps/server/src/persistence/Sqlite.ts`: one serialized writer connection, a
//! small read-only pool, and the exact WAL PRAGMAs Milestone 1 applies. [`migrations`] bootstraps
//! a brand-new database from `fixtures/schema-dump.sql` and verifies existing ones against the
//! Milestone 1 migration ledger, so an in-place upgrade never loses data.
//!
//! Repositories live in [`stores`] and all take `&rusqlite::Connection`, so a caller can share one
//! transaction across events, projections, receipts, and outbox rows via
//! [`StorageEngine::with_write_tx`].

pub mod engine;
pub mod error;
pub mod migrations;
pub mod stores;

pub use engine::{CheckpointResult, StorageEngine};
pub use error::{StorageError, StorageResult};
pub use migrations::{InitOutcome, MIGRATION_HEAD as MIGRATION_HEAD_ID, SchemaReport};

/// Highest migration id this build understands (127 registered V2 migrations, from
/// `fixtures/migrations-manifest.json`).
pub const MIGRATION_HEAD: u32 = 127;

const _: () = assert!(
    MIGRATION_HEAD as i64 == crate::migrations::MIGRATION_HEAD,
    "lib.rs MIGRATION_HEAD must match migrations::MIGRATION_HEAD"
);
