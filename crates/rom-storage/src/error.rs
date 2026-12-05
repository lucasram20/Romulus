//! Typed errors for `rom-storage`.

use std::path::Path;

/// Convenience alias for results returned by `rom-storage`.
pub type StorageResult<T> = Result<T, StorageError>;

/// Everything that can go wrong while opening, verifying, or writing the Romulus database.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    /// `SQLITE_CORRUPT` (11) or `SQLITE_NOTADB` (26): the file cannot be used as a database.
    #[error(
        "the Romulus database{} is damaged or is not a SQLite database, so it cannot be opened. \
         To recover, move that file and any -wal and -shm files next to it out of the folder, or \
         replace them with a backup; a new database is created on the next start",
        at.as_ref().map(|at| format!(" at {at}")).unwrap_or_default()
    )]
    DamagedDatabase {
        /// Where the database lives, when known at the failure point.
        at: Option<String>,
        #[source]
        source: rusqlite::Error,
    },

    /// Any other SQLite failure, tagged with the operation that ran.
    #[error("sqlite failure during {operation}: {source}")]
    Sql {
        operation: &'static str,
        #[source]
        source: rusqlite::Error,
    },

    /// The database records an older migration head than this build knows. Running the older
    /// build once finishes the migration; this build must not invent the missing schema.
    #[error(
        "the database was written by an older Romulus build (recorded migration head {recorded_head}, \
         this build expects {expected_head}); start that build first so it can finish migrating"
    )]
    MigrationOutdated {
        recorded_head: i64,
        expected_head: i64,
    },

    /// A required V2 migration is missing from the ledger or recorded under another name, so the
    /// migrator would silently skip the schema it carries.
    #[error("the database's migration history would skip required schema migrations: {detail}")]
    MigrationConflict { detail: String },

    /// The file holds tables but no `effect_sql_migrations` ledger, so it was not created by
    /// Romulus and its history is unknown.
    #[error(
        "the database has {table_count} table(s) but no effect_sql_migrations ledger; it was not \
         created by Romulus and cannot be adopted"
    )]
    ForeignDatabase { table_count: usize },

    /// The database is Romulus's, but objects Milestone 1 guarantees are missing.
    #[error("the database schema is missing {count} expected object(s): {objects}")]
    IncompatibleSchema { count: usize, objects: String },

    /// A settings file could not be parsed as JSON.
    #[error("the settings file {path} is not valid JSON: {source}")]
    InvalidSettings {
        path: String,
        #[source]
        source: serde_json::Error,
    },

    /// JSON encoding or decoding of a stored value failed.
    #[error("json handling failed for {operation}: {source}")]
    Json {
        operation: &'static str,
        #[source]
        source: serde_json::Error,
    },

    /// A row held a value outside the domain the schema guarantees.
    #[error("could not decode {operation} from the database: {detail}")]
    Decode {
        operation: &'static str,
        detail: String,
    },

    /// Filesystem failure while reading or atomically replacing a settings file.
    #[error("{operation} failed: {source}")]
    Io {
        operation: &'static str,
        #[source]
        source: std::io::Error,
    },
}

impl StorageError {
    /// Tags a `rusqlite` failure with the operation that ran, classifying damaged databases.
    pub fn sql(operation: &'static str, error: rusqlite::Error) -> Self {
        if is_damaged_database_error(&error) {
            return Self::DamagedDatabase {
                at: None,
                source: error,
            };
        }
        Self::Sql {
            operation,
            source: error,
        }
    }

    /// Attaches the database path to a [`StorageError::DamagedDatabase`] raised inside the engine,
    /// where the path is known.
    #[must_use]
    pub fn with_path(mut self, path: &Path) -> Self {
        if let Self::DamagedDatabase { at, .. } = &mut self {
            *at = Some(path.display().to_string());
        }
        self
    }
}

/// `SQLITE_CORRUPT` and `SQLITE_NOTADB`; the primary code is the low byte of any extended code.
fn is_damaged_database_error(error: &rusqlite::Error) -> bool {
    match error {
        rusqlite::Error::SqliteFailure(failure, _) => matches!(
            failure.code,
            rusqlite::ffi::ErrorCode::DatabaseCorrupt | rusqlite::ffi::ErrorCode::NotADatabase
        ),
        _ => false,
    }
}

pub(crate) trait SqlResultExt<T> {
    /// Tags a `rusqlite` result with the operation that produced it.
    fn sql(self, operation: &'static str) -> StorageResult<T>;
}

impl<T> SqlResultExt<T> for Result<T, rusqlite::Error> {
    fn sql(self, operation: &'static str) -> StorageResult<T> {
        self.map_err(|error| StorageError::sql(operation, error))
    }
}
