//! Migration compatibility with Milestone 1's `statev2.sqlite`.
//!
//! This crate never replays the 159 individual migration files. On a brand-new empty database it
//! bootstraps the complete head schema (`crates/rom-storage/fixtures/schema-dump.sql`) and records
//! all 127 migration ledger rows in one transaction, so the result is schema-identical to a
//! database Milestone 1 migrated. On an existing database it verifies the recorded
//! `effect_sql_migrations` history and the presence of every schema object Milestone 1 expects.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use rusqlite::{Connection, OptionalExtension};

use crate::error::{StorageError, StorageResult};

/// Highest migration id this build knows, matching `migrations-manifest.json`.
pub const MIGRATION_HEAD: i64 = 127;

/// First migration id carrying the V2 orchestration schema. Recorded ids from here on must match
/// this build's names exactly, mirroring `assertV2MigrationsCanRun` in Milestone 1's Migrations.ts.
pub const FIRST_V2_MIGRATION_ID: i64 = 55;

/// The exact migration ledger Milestone 1 records, from
/// `crates/rom-storage/fixtures/migrations-manifest.json` (ground truth).
pub const MIGRATION_MANIFEST: &[(i64, &str)] = &[
    (1, "OrchestrationEvents"),
    (2, "OrchestrationCommandReceipts"),
    (3, "CheckpointDiffBlobs"),
    (4, "ProviderSessionRuntime"),
    (5, "Projections"),
    (6, "ProjectionThreadSessionRuntimeModeColumns"),
    (7, "ProjectionThreadMessageAttachments"),
    (8, "ProjectionThreadActivitySequence"),
    (9, "ProviderSessionRuntimeMode"),
    (10, "ProjectionThreadsRuntimeMode"),
    (11, "OrchestrationThreadCreatedRuntimeMode"),
    (12, "ProjectionThreadsInteractionMode"),
    (13, "ProjectionThreadProposedPlans"),
    (14, "ProjectionThreadProposedPlanImplementation"),
    (15, "ProjectionTurnsSourceProposedPlan"),
    (16, "CanonicalizeModelSelections"),
    (17, "ProjectionThreadsArchivedAt"),
    (18, "ProjectionThreadsArchivedAtIndex"),
    (19, "ProjectionSnapshotLookupIndexes"),
    (20, "AuthAccessManagement"),
    (21, "AuthSessionClientMetadata"),
    (22, "AuthSessionLastConnectedAt"),
    (23, "ProjectionThreadShellSummary"),
    (24, "BackfillProjectionThreadShellSummary"),
    (25, "CleanupInvalidProjectionPendingApprovals"),
    (26, "CanonicalizeModelSelectionOptions"),
    (27, "ProviderSessionRuntimeInstanceId"),
    (28, "ProjectionThreadSessionInstanceId"),
    (29, "ProjectionThreadDetailOrderingIndexes"),
    (30, "ProjectionThreadShellArchiveIndexes"),
    (31, "AuthAuthorizationScopes"),
    (32, "AuthPairingProofKeyThumbprint"),
    (33, "ProjectionThreadsSettled"),
    (34, "ProjectionThreadsSnoozed"),
    (35, "ProjectionThreadTitleRegeneration"),
    (36, "ProjectionThreadsPinned"),
    (37, "ProjectionTurnsKeysetIndex"),
    (38, "ProjectionThreadsPinOrderKey"),
    (39, "ProjectionProjectsDefaultThreadEnvMode"),
    (40, "ProjectionProjectFaviconPath"),
    (41, "AuthSessionClientConnection"),
    (42, "ProjectionThreadLinkedPullRequest"),
    (43, "ProjectionThreadsUnsettledAt"),
    (44, "ClearAutomaticProjectModelDefaults"),
    (45, "ProjectionProjectsAutoPull"),
    (46, "RepairAutomaticSettlementTimestamps"),
    (47, "ProjectionProjectIcon"),
    (48, "ProjectionThreadBranchPullRequest"),
    (49, "ProjectionThreadsActiveOrderKey"),
    (50, "ProjectionThreadPullRequests"),
    (51, "ProjectionThreadMessageContext"),
    (52, "ProjectionThreadTitleState"),
    (53, "PullRequestFilesViewed"),
    (54, "ProjectionThreadsAutoSettleDisabledAt"),
    (55, "OrchestrationV2"),
    (56, "RemoveRedundantProjectionIndexes"),
    (57, "ScheduledTaskWebhooks"),
    (58, "WebhookRelayDeliveries"),
    (59, "McpAppModelContext"),
    (60, "ThreadSnapshotWindowIndexes"),
    (61, "PullRequestReviewGuides"),
    (62, "ThreadFailureLookupIndex"),
    (63, "DropUnusedV1Projections"),
    (64, "CanonicalizeThreadPullRequestLinks"),
    (65, "CodexUsageNativeTurnIndex"),
    (66, "RepairClientSettlementTimestamps"),
    (67, "WebhookDedupe"),
    (68, "ShellStopRequestIndex"),
    (69, "ThreadMessageSearch"),
    (70, "PeerLinks"),
    (71, "PeerLinkFence"),
    (72, "WaitingLinkRequestIndex"),
    (73, "ActiveTurnItemIndexes"),
    (74, "ExcludeAttachmentPlaceholdersFromSearch"),
    (75, "SubagentDeliveryState"),
    (76, "ProjectionProjectsPinArchive"),
    (77, "RepairBooleanSettledOverride"),
    (78, "DropOrchestrationEventCorrelationIndex"),
    (79, "DelegatedRecoveryIndexes"),
    (80, "ScheduledTaskThreadMode"),
    (81, "ProjectionMessageSearchText"),
    (82, "TurnItemConversationIndex"),
    (83, "CommandReadIndexes"),
    (84, "LastExecutedRunIndex"),
    (85, "TurnItemCounts"),
    (86, "QueuedTurnInputIndex"),
    (87, "ProjectionProjectsCustomTitle"),
    (88, "TurnItemTypeStatusIndex"),
    (89, "ShellThreadReadIndexes"),
    (90, "AuthConnectDevices"),
    (91, "AuthConnectDeniedRequests"),
    (92, "QueuedTurnInputIndexJsonValid"),
    (93, "ProviderTurnAttemptIndex"),
    (94, "TurnItemMessageOrdinalIndex"),
    (95, "TurnItemInlineWorkOutput"),
    (96, "RepairStaleTitleRegeneration"),
    (97, "IssueTrackerBindings"),
    (98, "ActiveShellIndexIndexes"),
    (99, "BackgroundRecoveryIndexes"),
    (100, "TurnStartReadIndexes"),
    (101, "DelegatedTaskReadIndexes"),
    (102, "ThreadItemCounts"),
    (103, "IssueTrackerAdditionalScopes"),
    (104, "ProjectionProjectsTrackedFolders"),
    (105, "TaskFolders"),
    (106, "WorktreePathKeyIndex"),
    (107, "DeferredSlashCommandIndex"),
    (108, "AgentFeedback"),
    (109, "IssueTrackerAccounts"),
    (110, "Workflows"),
    (111, "SupersededRunAttemptIndex"),
    (112, "LayoutCommandApprovals"),
    (113, "WorkflowSkippedRuns"),
    (114, "WorkflowRunIndexes"),
    (115, "WorkflowRunTags"),
    (116, "ForkHistoryMembership"),
    (117, "WorkflowMailSender"),
    (118, "WorkflowPools"),
    (119, "WorkflowRunSubject"),
    (120, "PeerLinkReachabilityErrors"),
    (121, "AgentFeedbackErrorCode"),
    (122, "WorkflowOpenedRunReceipts"),
    (123, "WorkflowRunTagIndex"),
    (124, "PullRequestThreadIndex"),
    (125, "WorkflowRunReferenceLookup"),
    (126, "ScheduledTaskPendingOutcome"),
    (127, "ScheduledRunPromptIndex"),
];

/// The complete head-127 DDL, dumped from a real Milestone 1 `statev2.sqlite`.
const SCHEMA_DUMP_SQL: &str = include_str!("../fixtures/schema-dump.sql");

/// What a database's schema looks like from this build's point of view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaReport {
    /// Highest migration id recorded in the database (future builds may exceed [`MIGRATION_HEAD`]).
    pub migration_head: i64,
    /// Ledger rows recorded in the database.
    pub recorded_migrations: usize,
    /// Tables, indexes, and triggers the head schema expects (from the embedded dump).
    pub expected_objects: usize,
    /// Tables actually present in `sqlite_schema`, including auto-created ones.
    pub tables: usize,
    /// Indexes actually present in `sqlite_schema`, including auto-indexes.
    pub indexes: usize,
    /// Triggers actually present in `sqlite_schema`.
    pub triggers: usize,
    /// Ledger rows above [`MIGRATION_HEAD`], written by a newer build. Tolerated.
    pub future_migrations: Vec<String>,
    /// Legacy ids (below [`FIRST_V2_MIGRATION_ID`]) recorded under a different name. Milestone 1
    /// only warns about these, so this crate does too.
    pub divergent_migrations: Vec<String>,
}

/// What [`initialize`] did to a database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InitOutcome {
    /// The database was empty; the complete head schema and full migration ledger were created.
    Bootstrapped {
        /// The recorded head after bootstrapping: [`MIGRATION_HEAD`].
        migration_head: i64,
    },
    /// The database already existed and passed compatibility verification.
    Verified(SchemaReport),
}

/// Bootstraps an empty database or verifies an existing one.
pub fn initialize(connection: &Connection) -> StorageResult<InitOutcome> {
    let table_count = count_objects(connection, "table")?;
    if table_count == 0 {
        bootstrap(connection)?;
        return Ok(InitOutcome::Bootstrapped {
            migration_head: MIGRATION_HEAD,
        });
    }
    Ok(InitOutcome::Verified(verify_schema_compatibility(
        connection,
    )?))
}

/// Creates the complete head-127 schema and the full migration ledger in one transaction, then
/// runs the compatibility verifier over the result.
fn bootstrap(connection: &Connection) -> StorageResult<()> {
    let transaction = connection
        .unchecked_transaction()
        .map_err(|error| StorageError::sql("begin schema bootstrap", error))?;
    transaction
        .execute_batch(bootstrappable_dump())
        .map_err(|error| StorageError::sql("bootstrap head-127 schema", error))?;
    for (id, name) in MIGRATION_MANIFEST {
        transaction
            .execute(
                "INSERT INTO effect_sql_migrations (migration_id, name) VALUES (?1, ?2)",
                rusqlite::params![id, name],
            )
            .map_err(|error| StorageError::sql("record migration ledger row", error))?;
    }
    transaction
        .commit()
        .map_err(|error| StorageError::sql("commit schema bootstrap", error))?;
    Ok(())
}

/// Verifies an existing database: the migration ledger must not conflict with this build, and
/// every table, index, and trigger Milestone 1 expects must exist.
///
/// Future ledger rows (ids above [`MIGRATION_HEAD`]) are tolerated: a newer build may have
/// migrated the database further, and this build only needs the head-127 subset to be intact.
pub fn verify_schema_compatibility(connection: &Connection) -> StorageResult<SchemaReport> {
    let ledger_exists = object_exists(connection, "table", "effect_sql_migrations")?;
    if !ledger_exists {
        let table_count = count_objects(connection, "table")?;
        return Err(StorageError::ForeignDatabase { table_count });
    }

    let recorded = read_ledger(connection)?;
    let latest_recorded = recorded.iter().map(|(id, _)| *id).max().unwrap_or(0);
    if latest_recorded < MIGRATION_HEAD {
        return Err(StorageError::MigrationOutdated {
            recorded_head: latest_recorded,
            expected_head: MIGRATION_HEAD,
        });
    }

    let recorded_names: HashMap<i64, String> = recorded.iter().cloned().collect();
    let mut skipped: Vec<String> = Vec::new();
    for (id, name) in MIGRATION_MANIFEST {
        if *id < FIRST_V2_MIGRATION_ID || *id > MIGRATION_HEAD {
            continue;
        }
        match recorded_names.get(id) {
            Some(recorded_name) if recorded_name == name => {}
            Some(recorded_name) => {
                skipped.push(format!("{id}_{name} (recorded: {recorded_name})"));
            }
            None => skipped.push(format!("{id}_{name} (recorded: nothing)")),
        }
    }
    if !skipped.is_empty() {
        return Err(StorageError::MigrationConflict {
            detail: format!(
                "{}. The migrator skips every id up to the highest recorded id, regardless of \
                 name. The database was probably written by a different build. Start the build \
                 that wrote it, or report this migration history so an upgrade path can be added.",
                skipped.join(", ")
            ),
        });
    }

    let mut future_migrations = Vec::new();
    let mut divergent_migrations = Vec::new();
    for (id, name) in &recorded {
        match MIGRATION_MANIFEST
            .iter()
            .find(|(manifest_id, _)| manifest_id == id)
        {
            Some((_, expected_name)) => {
                if expected_name != name && *id < FIRST_V2_MIGRATION_ID {
                    divergent_migrations.push(format!("{id}:{name} (this build: {expected_name})"));
                }
            }
            None => future_migrations.push(format!("{id}:{name} (unknown to this build)")),
        }
    }

    let expected = expected_schema_objects();
    let mut present: HashSet<(&'static str, String)> = HashSet::new();
    {
        let mut statement = connection
            .prepare("SELECT type, name FROM sqlite_schema")
            .map_err(|error| StorageError::sql("read sqlite_schema", error))?;
        let mut rows = statement
            .query([])
            .map_err(|error| StorageError::sql("read sqlite_schema", error))?;
        while let Some(row) = rows
            .next()
            .map_err(|error| StorageError::sql("read sqlite_schema", error))?
        {
            let object_type: String = row
                .get(0)
                .map_err(|error| StorageError::sql("read sqlite_schema", error))?;
            let name: String = row
                .get(1)
                .map_err(|error| StorageError::sql("read sqlite_schema", error))?;
            let kind: &'static str = match object_type.as_str() {
                "table" => "table",
                "index" => "index",
                "trigger" => "trigger",
                "view" => "view",
                _ => "other",
            };
            present.insert((kind, name));
        }
    }

    let mut missing: Vec<String> = Vec::new();
    for (kind, names) in [
        ("table", &expected.tables),
        ("index", &expected.indexes),
        ("trigger", &expected.triggers),
    ] {
        for name in names {
            if !present.contains(&(kind, name.clone())) {
                missing.push(format!("{kind} {name}"));
            }
        }
    }

    let report = SchemaReport {
        migration_head: latest_recorded,
        recorded_migrations: recorded.len(),
        expected_objects: expected.total(),
        tables: present.iter().filter(|(kind, _)| *kind == "table").count(),
        indexes: present.iter().filter(|(kind, _)| *kind == "index").count(),
        triggers: present
            .iter()
            .filter(|(kind, _)| *kind == "trigger")
            .count(),
        future_migrations,
        divergent_migrations,
    };
    if !missing.is_empty() {
        let count = missing.len();
        return Err(StorageError::IncompatibleSchema {
            count,
            objects: missing.join(", "),
        });
    }
    Ok(report)
}

fn read_ledger(connection: &Connection) -> StorageResult<Vec<(i64, String)>> {
    let mut statement = connection
        .prepare("SELECT migration_id, name FROM effect_sql_migrations ORDER BY migration_id")
        .map_err(|error| StorageError::sql("read migration ledger", error))?;
    let mut rows = statement
        .query([])
        .map_err(|error| StorageError::sql("read migration ledger", error))?;
    let mut recorded = Vec::new();
    while let Some(row) = rows
        .next()
        .map_err(|error| StorageError::sql("read migration ledger", error))?
    {
        let id: i64 = row
            .get(0)
            .map_err(|error| StorageError::sql("read migration ledger", error))?;
        let name: String = row
            .get(1)
            .map_err(|error| StorageError::sql("read migration ledger", error))?;
        recorded.push((id, name));
    }
    Ok(recorded)
}

fn object_exists(connection: &Connection, kind: &str, name: &str) -> StorageResult<bool> {
    let found: Option<i64> = connection
        .query_row(
            "SELECT 1 FROM sqlite_schema WHERE type = ?1 AND name = ?2",
            rusqlite::params![kind, name],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| StorageError::sql("check schema object", error))?;
    Ok(found.is_some())
}

fn count_objects(connection: &Connection, kind: &str) -> StorageResult<usize> {
    let count: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM sqlite_schema WHERE type = ?1",
            rusqlite::params![kind],
            |row| row.get(0),
        )
        .map_err(|error| StorageError::sql("count schema objects", error))?;
    Ok(usize::try_from(count).unwrap_or(0))
}

/// The schema objects the head-127 dump creates, split by kind.
pub struct SchemaObjects {
    tables: Vec<String>,
    indexes: Vec<String>,
    triggers: Vec<String>,
}

impl SchemaObjects {
    /// Total object count the dump declares.
    #[must_use]
    pub fn total(&self) -> usize {
        self.tables.len() + self.indexes.len() + self.triggers.len()
    }

    /// Table names the dump creates, in dump order.
    #[must_use]
    pub fn tables(&self) -> &[String] {
        &self.tables
    }

    /// Index names the dump creates, in dump order.
    #[must_use]
    pub fn indexes(&self) -> &[String] {
        &self.indexes
    }

    /// Trigger names the dump creates, in dump order.
    #[must_use]
    pub fn triggers(&self) -> &[String] {
        &self.triggers
    }
}

/// Tables, indexes, and triggers the head schema creates, parsed from the embedded dump.
pub fn expected_schema_objects() -> &'static SchemaObjects {
    static EXPECTED: OnceLock<SchemaObjects> = OnceLock::new();
    EXPECTED.get_or_init(|| parse_schema_objects(SCHEMA_DUMP_SQL))
}

/// Parses the `CREATE ...` statements of a schema dump into named objects.
pub fn parse_schema_objects(dump: &str) -> SchemaObjects {
    let mut objects = SchemaObjects {
        tables: Vec::new(),
        indexes: Vec::new(),
        triggers: Vec::new(),
    };
    for line in dump.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("CREATE VIRTUAL TABLE ") {
            objects.tables.push(identifier_after(rest));
        } else if let Some(rest) = trimmed.strip_prefix("CREATE TABLE ") {
            objects.tables.push(identifier_after(rest));
        } else if let Some(rest) = trimmed.strip_prefix("CREATE UNIQUE INDEX ") {
            objects.indexes.push(identifier_after(rest));
        } else if let Some(rest) = trimmed.strip_prefix("CREATE INDEX ") {
            objects.indexes.push(identifier_after(rest));
        } else if let Some(rest) = trimmed.strip_prefix("CREATE TRIGGER ") {
            objects.triggers.push(identifier_after(rest));
        }
    }
    objects
}

/// Extracts the object name following a `CREATE <kind> ` keyword, unquoting
/// `"double"` and `'single'` SQL identifiers.
fn identifier_after(keyword: &str) -> String {
    let rest = keyword.trim_start();
    let Some(first) = rest.chars().next() else {
        return String::new();
    };
    if first == '"' || first == '\'' {
        let mut name = String::new();
        for character in rest.chars().skip(1) {
            if character == first {
                break;
            }
            name.push(character);
        }
        return name;
    }
    rest.chars()
        .take_while(|character| character.is_alphanumeric() || *character == '_')
        .collect()
}

/// The dump, minus the FTS5 shadow-table creates: creating the virtual table already makes them,
/// and the dump's explicit creates for them would collide.
fn bootstrappable_dump() -> &'static str {
    static DUMP: OnceLock<String> = OnceLock::new();
    DUMP.get_or_init(|| {
        SCHEMA_DUMP_SQL
            .lines()
            .filter(|line| {
                !line
                    .trim_start()
                    .starts_with("CREATE TABLE 'orchestration_v2_message_search_")
            })
            .collect::<Vec<&str>>()
            .join("\n")
    })
}
