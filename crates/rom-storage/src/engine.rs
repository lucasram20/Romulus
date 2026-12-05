//! SQLite WAL engine: one serialized writer, a read-only connection pool, and the exact
//! PRAGMA configuration Milestone 1's `apps/server/src/persistence/Sqlite.ts` applies.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use rusqlite::{Connection, OpenFlags, TransactionBehavior};

use crate::error::{SqlResultExt, StorageError, StorageResult};
use crate::migrations;

/// `128 MiB`, matching `WAL_SIZE_LIMIT_BYTES` in Milestone 1's `Sqlite.ts`.
const WAL_SIZE_LIMIT_BYTES: i64 = 128 * 1024 * 1024;

/// Read-only connections returned to the pool are kept up to this count.
const MAX_IDLE_READERS: usize = 4;

#[derive(Clone)]
pub struct StorageEngine {
    inner: Arc<EngineInner>,
}

struct EngineInner {
    writer: Mutex<Connection>,
    readers: Mutex<Vec<Connection>>,
    /// `None` for in-memory databases, whose reads fall back to the writer connection.
    path: Option<PathBuf>,
    /// What opening this database did: bootstrap on an empty file, or verify an existing one.
    initialization: migrations::InitOutcome,
}

/// What a `PRAGMA wal_checkpoint(TRUNCATE)` reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckpointResult {
    /// True when another reader or writer blocked the checkpoint from finishing.
    pub busy: bool,
    /// Pages the WAL held before the checkpoint.
    pub wal_pages: i64,
    /// Pages moved back into the database file.
    pub checkpointed_pages: i64,
}

impl std::fmt::Debug for StorageEngine {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StorageEngine")
            .field("path", &self.inner.path)
            .field("initialization", &self.inner.initialization)
            .finish_non_exhaustive()
    }
}

impl StorageEngine {
    /// Opens (creating when missing) the database at `path`, configures the WAL PRAGMAs exactly
    /// like Milestone 1's `Sqlite.ts`, and bootstraps or verifies the head-127 schema.
    ///
    /// Never point this at the live `~/.rom/userdata` from tests; use [`open_in_memory`] or a
    /// temporary directory instead.
    pub fn open(path: &Path) -> StorageResult<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|error| StorageError::Io {
                operation: "create database directory",
                source: error,
            })?;
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let connection = Connection::open_with_flags(path, flags)
            .map_err(|error| StorageError::sql("open database", error).with_path(path))?;
        Self::finish_setup(connection, Some(path))
    }

    /// Opens a private in-memory database with the same schema. Reads fall back to the writer
    /// connection because a second handle cannot attach to another handle's `:memory:` database.
    pub fn open_in_memory() -> StorageResult<Self> {
        let connection = Connection::open(":memory:")
            .map_err(|error| StorageError::sql("open in-memory database", error))?;
        Self::finish_setup(connection, None)
    }

    fn finish_setup(connection: Connection, path: Option<&Path>) -> StorageResult<Self> {
        configure_writer(&connection, path)?;
        // Touch the schema so truncated or non-SQLite files fail here with a typed error.
        let _: i64 = connection
            .query_row("SELECT COUNT(*) FROM sqlite_schema", [], |row| row.get(0))
            .sql("probe database schema")
            .map_err(|error| attach_path(error, path))?;
        let initialization = migrations::initialize(&connection)?;
        Ok(Self {
            inner: Arc::new(EngineInner {
                writer: Mutex::new(connection),
                readers: Mutex::new(Vec::new()),
                path: path.map(Path::to_path_buf),
                initialization,
            }),
        })
    }

    /// The database file, or `None` for an in-memory engine.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        self.inner.path.as_deref()
    }

    /// True for engines created with [`StorageEngine::open_in_memory`].
    #[must_use]
    pub fn is_in_memory(&self) -> bool {
        self.inner.path.is_none()
    }

    /// What [`StorageEngine::open`] did: [`migrations::InitOutcome::Bootstrapped`] on an empty
    /// database file, or [`migrations::InitOutcome::Verified`] with the compatibility report on an
    /// existing one.
    #[must_use]
    pub fn initialization(&self) -> &migrations::InitOutcome {
        &self.inner.initialization
    }

    /// Runs `write` on the serialized writer connection. Write transactions are the caller's job;
    /// use [`StorageEngine::with_write_tx`] when several statements must commit atomically.
    pub fn write<T>(
        &self,
        write: impl FnOnce(&mut Connection) -> StorageResult<T>,
    ) -> StorageResult<T> {
        let mut connection = self.inner.writer.lock();
        write(&mut connection)
    }

    /// Runs `write` inside one `BEGIN IMMEDIATE` transaction on the writer connection, committing
    /// on `Ok` and rolling back on `Err`. This is the atomic-commit seam the orchestrator's
    /// event sink builds on: every repository in this crate takes `&Connection`, so events,
    /// projections, receipts, and outbox rows can share one transaction.
    pub fn with_write_tx<T>(
        &self,
        write: impl FnOnce(&Connection) -> StorageResult<T>,
    ) -> StorageResult<T> {
        let mut connection = self.inner.writer.lock();
        let transaction = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| StorageError::sql("begin write transaction", error))?;
        match write(&transaction) {
            Ok(value) => {
                transaction
                    .commit()
                    .map_err(|error| StorageError::sql("commit write transaction", error))?;
                Ok(value)
            }
            Err(error) => {
                let _ = transaction.rollback();
                Err(error)
            }
        }
    }

    /// Runs `read` on a read-only connection (file databases) or on the writer connection
    /// (in-memory databases). Read-only connections come from a small idle pool.
    pub fn read<T>(&self, read: impl FnOnce(&Connection) -> StorageResult<T>) -> StorageResult<T> {
        match self.inner.path.as_deref() {
            // A second handle cannot attach to another handle's `:memory:` database, so reads
            // fall back to the serialized writer connection.
            None => {
                let connection = self.inner.writer.lock();
                read(&connection)
            }
            Some(path) => {
                let pooled = self.inner.readers.lock().pop();
                let connection = match pooled {
                    Some(connection) => connection,
                    None => open_reader(path)?,
                };
                let result = read(&connection);
                let mut readers = self.inner.readers.lock();
                if readers.len() < MAX_IDLE_READERS {
                    readers.push(connection);
                }
                result
            }
        }
    }

    /// Checkpoints the WAL in `TRUNCATE` mode, leaving a zero-length WAL file.
    pub fn checkpoint_truncate(&self) -> StorageResult<CheckpointResult> {
        let connection = self.inner.writer.lock();
        let (busy, wal_pages, checkpointed_pages): (i64, i64, i64) = connection
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .sql("PRAGMA wal_checkpoint(TRUNCATE)")?;
        Ok(CheckpointResult {
            busy: busy != 0,
            wal_pages,
            checkpointed_pages,
        })
    }

    /// Moves free-list pages out of the database file. Requires incremental auto-vacuum, which
    /// open() enables on empty databases exactly like Milestone 1.
    pub fn reclaim_space(&self) -> StorageResult<()> {
        let connection = self.inner.writer.lock();
        // Checkpoint first so pages freed into the WAL are not stranded behind WAL frames.
        connection
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);\nPRAGMA incremental_vacuum(-1);")
            .sql("PRAGMA incremental_vacuum")?;
        Ok(())
    }
}

fn open_reader(path: &Path) -> StorageResult<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(path, flags)
        .map_err(|error| StorageError::sql("open read-only connection", error).with_path(path))?;
    configure_reader(&connection)?;
    Ok(connection)
}

/// Names the database file in a [`StorageError::DamagedDatabase`], which is the only error that
/// tells the user which file to move aside.
fn attach_path(error: StorageError, path: Option<&Path>) -> StorageError {
    match path {
        Some(path) => error.with_path(path),
        None => error,
    }
}

fn configure_writer(connection: &Connection, path: Option<&Path>) -> StorageResult<()> {
    connection
        .execute_batch("PRAGMA busy_timeout = 5000;\nPRAGMA foreign_keys = ON;")
        .sql("PRAGMA busy_timeout / foreign_keys")
        .map_err(|error| attach_path(error, path))?;
    // Existing databases need an offline VACUUM to gain pointer maps for this mode, so only an
    // empty database picks it up — matching Milestone 1's Sqlite.ts.
    let table_count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_schema WHERE type = 'table'",
            [],
            |row| row.get(0),
        )
        .sql("count sqlite tables")
        .map_err(|error| attach_path(error, path))?;
    if table_count == 0 {
        connection
            .execute_batch("PRAGMA auto_vacuum = INCREMENTAL;")
            .sql("PRAGMA auto_vacuum")
            .map_err(|error| attach_path(error, path))?;
    }
    let journal_mode: String = connection
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .sql("PRAGMA journal_mode")
        .map_err(|error| attach_path(error, path))?;
    if path.is_some() && journal_mode != "wal" {
        tracing::warn!(journal_mode, "database journal mode is not WAL");
    }
    // FULL fsyncs every event commit; NORMAL syncs only at WAL checkpoints. App crashes lose
    // nothing; OS crashes can roll back post-checkpoint commits without corruption.
    // checkpoint_fullfsync covers macOS fsync misses; temp_store keeps spill files in memory.
    connection
        .execute_batch(&format!(
            "PRAGMA synchronous = NORMAL;\n\
             PRAGMA checkpoint_fullfsync = ON;\n\
             PRAGMA temp_store = MEMORY;\n\
             PRAGMA journal_size_limit = {WAL_SIZE_LIMIT_BYTES};"
        ))
        .sql("PRAGMA wal options")
        .map_err(|error| attach_path(error, path))?;
    Ok(())
}

fn configure_reader(connection: &Connection) -> StorageResult<()> {
    connection
        .execute_batch(
            "PRAGMA busy_timeout = 5000;\n\
             PRAGMA foreign_keys = ON;\n\
             PRAGMA synchronous = NORMAL;\n\
             PRAGMA temp_store = MEMORY;",
        )
        .sql("PRAGMA setup (reader)")?;
    Ok(())
}
