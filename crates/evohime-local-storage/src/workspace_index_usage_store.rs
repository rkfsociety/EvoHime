//! Rebuildable workspace-index usage metadata and retention.

use rusqlite::{Connection, TransactionBehavior};

use crate::{LocalDatabase, StorageError};

/// Summary of workspace indexes removed by idle retention.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkspaceIndexPurgeSummary {
    /// Number of workspace indexes removed.
    pub workspaces_removed: usize,
    /// Number of indexed document rows removed.
    pub documents_removed: usize,
    /// Number of indexed chunk rows removed.
    pub chunks_removed: usize,
    /// Number of full-text search rows removed.
    pub fts_rows_removed: usize,
    /// Number of vector rows removed.
    pub vector_rows_removed: usize,
}

/// Result of an idle compaction attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatabaseCompactionResult {
    /// The database did not contain enough free pages to justify a rewrite.
    NotNeeded,
    /// SQLite reported an active reader or writer during the WAL checkpoint.
    Busy,
    /// The database was checkpointed and rewritten successfully.
    Compacted,
}

/// Creates the derived usage table and seeds it from the last successful index publication.
///
/// This is intentionally an idempotent store installer rather than a numbered migration:
/// the usage table is reconstructible, and a versioned migration would copy the full journal
/// before updating a large local database.
pub(crate) fn install_schema(connection: &Connection) -> Result<(), StorageError> {
    let separated: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_master WHERE type='table' AND name='workspace_index_location')",
        [],
        |row| row.get(0),
    )?;
    if separated {
        return Ok(());
    }
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS workspace_index_usage (
             workspace_key TEXT PRIMARY KEY NOT NULL,
             last_used_at_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_workspace_index_usage_last_used
             ON workspace_index_usage(last_used_at_ms);",
    )?;
    let workspace_index_runs_exists = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'workspace_index_runs')",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if workspace_index_runs_exists {
        connection.execute(
            "INSERT OR IGNORE INTO workspace_index_usage(workspace_key, last_used_at_ms)
             SELECT workspace_key,
                    COALESCE(MAX(COALESCE(published_at, finished_at, started_at)), 0)
             FROM workspace_index_runs
             WHERE status = 'published'
             GROUP BY workspace_key",
            [],
        )?;
    }
    Ok(())
}

impl LocalDatabase {
    /// Records use of a workspace index for idle-retention decisions.
    ///
    /// Repeated touches are coalesced to at most one write per hour per workspace.
    ///
    /// # Errors
    ///
    /// Returns [`rusqlite::Error`] if the usage row cannot be written.
    pub fn record_workspace_index_use(
        &self,
        workspace_key: &str,
        used_at_ms: i64,
    ) -> rusqlite::Result<()> {
        // UI status refreshes and repeated retrievals should not create a write each time.
        self.connection.execute(
            "INSERT INTO workspace_index_usage(workspace_key, last_used_at_ms)
             VALUES (?1, ?2)
             ON CONFLICT(workspace_key) DO UPDATE SET
                 last_used_at_ms = MAX(workspace_index_usage.last_used_at_ms, excluded.last_used_at_ms)
             WHERE excluded.last_used_at_ms - workspace_index_usage.last_used_at_ms >= 3600000",
            rusqlite::params![workspace_key, used_at_ms],
        )?;
        Ok(())
    }

    /// Removes indexes for workspaces unused since `cutoff_ms`.
    ///
    /// Source files and workspace-index run metadata are preserved. Index rows are derived
    /// data and are rebuilt by the normal indexing path when the workspace is used again.
    /// A recent index or vector build is excluded even if its usage timestamp is old.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if the cleanup transaction fails.
    pub fn purge_unused_workspace_indexes(
        &mut self,
        cutoff_ms: i64,
    ) -> Result<WorkspaceIndexPurgeSummary, StorageError> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let workspace_keys = {
            let mut statement = transaction.prepare(
                "SELECT usage.workspace_key
                 FROM workspace_index_usage AS usage
                 WHERE usage.last_used_at_ms <= ?1
                   AND (
                       EXISTS (SELECT 1 FROM workspace_documents AS documents
                               WHERE documents.workspace_key = usage.workspace_key)
                       OR EXISTS (SELECT 1 FROM document_chunks AS chunks
                                  WHERE chunks.workspace_key = usage.workspace_key)
                       OR EXISTS (SELECT 1 FROM workspace_vector_indexes AS vectors
                                  WHERE vectors.workspace_key = usage.workspace_key)
                       OR EXISTS (SELECT 1 FROM workspace_index_runs AS published
                                  WHERE published.workspace_key = usage.workspace_key
                                    AND published.status = 'published')
                   )
                   AND NOT EXISTS (
                       SELECT 1 FROM workspace_index_runs AS runs
                       WHERE runs.workspace_key = usage.workspace_key
                         AND runs.status = 'running' AND runs.started_at > ?1
                   )
                   AND NOT EXISTS (
                       SELECT 1 FROM workspace_index_runs AS runs
                       WHERE runs.workspace_key = usage.workspace_key
                         AND runs.status = 'published' AND runs.published_at > ?1
                   )
                   AND NOT EXISTS (
                       SELECT 1 FROM workspace_vector_indexes AS vectors
                       WHERE vectors.workspace_key = usage.workspace_key
                         AND vectors.build_status IN ('building', 'ready', 'published')
                         AND COALESCE(vectors.published_at, vectors.created_at) > ?1
                   )
                 ORDER BY usage.last_used_at_ms, usage.workspace_key",
            )?;
            let rows = statement
                .query_map([cutoff_ms], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            rows
        };

        let mut summary = WorkspaceIndexPurgeSummary::default();
        for workspace_key in workspace_keys {
            let now_ms = now_unix_millis();
            transaction.execute(
                "UPDATE workspace_index_runs
                 SET status = 'failed', finished_at = ?2, dirty = 1,
                     error_summary = json_array('expired_by_retention')
                 WHERE workspace_key = ?1 AND status = 'running' AND started_at <= ?3",
                rusqlite::params![workspace_key, now_ms, cutoff_ms],
            )?;
            summary.fts_rows_removed += transaction.execute(
                "DELETE FROM workspace_chunks_fts WHERE workspace_key = ?1",
                [&workspace_key],
            )?;
            summary.vector_rows_removed += transaction.query_row(
                "SELECT COUNT(*)
                 FROM workspace_chunk_vectors AS chunks
                 JOIN workspace_vector_indexes AS indexes ON indexes.index_id = chunks.index_id
                 WHERE indexes.workspace_key = ?1",
                [&workspace_key],
                |row| row.get::<_, i64>(0),
            )? as usize;
            summary.chunks_removed += transaction.execute(
                "DELETE FROM document_chunks WHERE workspace_key = ?1",
                [&workspace_key],
            )?;
            summary.documents_removed += transaction.execute(
                "DELETE FROM workspace_documents WHERE workspace_key = ?1",
                [&workspace_key],
            )?;
            transaction.execute(
                "DELETE FROM workspace_vector_indexes WHERE workspace_key = ?1",
                [&workspace_key],
            )?;
            transaction.execute(
                "UPDATE workspace_index_runs
                 SET status = 'superseded', dirty = 1
                 WHERE workspace_key = ?1 AND status = 'published'",
                [&workspace_key],
            )?;
            transaction.execute(
                "DELETE FROM workspace_index_usage
                 WHERE workspace_key = ?1 AND last_used_at_ms <= ?2",
                rusqlite::params![workspace_key, cutoff_ms],
            )?;
            summary.workspaces_removed += 1;
        }
        transaction.commit()?;
        Ok(summary)
    }

    /// Rewrites each database with enough free pages, shrinking its on-disk file.
    ///
    /// Call only while the Core database and read pool are exclusively idle. `VACUUM` rebuilds
    /// the whole SQLite file, so callers should run it on a blocking worker.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if SQLite cannot checkpoint or compact the database.
    pub fn compact_if_reclaimable(
        &mut self,
        minimum_free_bytes: u64,
    ) -> Result<DatabaseCompactionResult, StorageError> {
        let attached: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='workspace_index')",
            [],
            |row| row.get(0),
        )?;
        let mut result = DatabaseCompactionResult::NotNeeded;
        for (page_sql, free_sql, checkpoint_sql, vacuum_sql) in [
            (
                "PRAGMA main.page_size",
                "PRAGMA main.freelist_count",
                "PRAGMA main.wal_checkpoint(TRUNCATE)",
                "VACUUM main",
            ),
            (
                "PRAGMA workspace_index.page_size",
                "PRAGMA workspace_index.freelist_count",
                "PRAGMA workspace_index.wal_checkpoint(TRUNCATE)",
                "VACUUM workspace_index",
            ),
        ]
        .into_iter()
        .take(if attached { 2 } else { 1 })
        {
            let page_size: u64 = self.connection.query_row(page_sql, [], |row| row.get(0))?;
            let free_pages: u64 = self.connection.query_row(free_sql, [], |row| row.get(0))?;
            if free_pages == 0 || page_size.saturating_mul(free_pages) < minimum_free_bytes {
                continue;
            }
            let busy: i64 = self
                .connection
                .query_row(checkpoint_sql, [], |row| row.get(0))?;
            if busy != 0 {
                if result == DatabaseCompactionResult::NotNeeded {
                    result = DatabaseCompactionResult::Busy;
                }
                continue;
            }
            self.connection.execute_batch(vacuum_sql)?;
            if result != DatabaseCompactionResult::Busy {
                result = DatabaseCompactionResult::Compacted;
            }
        }
        Ok(result)
    }
}

fn now_unix_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn insert_run(
        database: &LocalDatabase,
        workspace_key: &str,
        status: &str,
        started_at: i64,
        published_at: Option<i64>,
    ) {
        database
            .connection()
            .execute(
                "INSERT INTO workspace_index_runs
                 (run_id, workspace_key, generation, status, started_at, published_at,
                  scanner_version, chunker_version, tokenizer_version, file_count,
                  chunk_count, dirty)
                 VALUES (?1, ?2, 1, ?3, ?4, ?5, 'scanner', 'chunker', 'tokenizer', 1, 1, 0)",
                rusqlite::params![
                    format!("run-{workspace_key}"),
                    workspace_key,
                    status,
                    started_at,
                    published_at,
                ],
            )
            .expect("workspace run inserted");
    }

    fn insert_document(database: &LocalDatabase, workspace_key: &str, suffix: &str) {
        let document_id = format!("document-{suffix}");
        database
            .connection()
            .execute(
                "INSERT INTO workspace_documents
                 (document_id, workspace_key, path, generation, language, mime, file_hash,
                  size_bytes, encoding, decode_status, last_modified, indexed_at, status,
                  redaction_status, is_secret_path)
                 VALUES (?1, ?2, 'src/main.rs', 1, 'rust', 'text/plain', 'hash', 16,
                         'utf-8', 'valid', 1, 1, 'active', 'none', 0)",
                rusqlite::params![document_id, workspace_key],
            )
            .expect("workspace document inserted");
        database
            .connection()
            .execute(
                "INSERT INTO document_chunks
                 (chunk_id, document_id, workspace_key, generation, ordinal, chunk_hash,
                  byte_start, byte_end, line_start, line_end, parent_context, chunk_text,
                  symbol_normalized, token_count, byte_count, strategy_version)
                 VALUES (?1, ?2, ?3, 1, 0, 'chunk-hash', 0, 16, 1, 1, '', 'fn main() {}',
                         '', 4, 12, 'test')",
                rusqlite::params![format!("chunk-{suffix}"), document_id, workspace_key],
            )
            .expect("workspace chunk inserted");
        database
            .connection()
            .execute(
                "INSERT INTO workspace_chunks_fts
                 (chunk_text, symbol_normalized, path, parent_context, chunk_id, workspace_key, generation)
                 VALUES ('fn main() {}', '', 'src/main.rs', '', ?1, ?2, 1)",
                rusqlite::params![format!("chunk-{suffix}"), workspace_key],
            )
            .expect("workspace FTS row inserted");
    }

    #[test]
    fn usage_timestamp_is_monotonic_and_seeded_from_published_indexes() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let database =
            LocalDatabase::open(directory.path().join("usage.db")).expect("database opens");
        insert_run(&database, "workspace-seeded", "published", 10, Some(20));

        install_schema(database.connection()).expect("schema installer is idempotent");
        database
            .record_workspace_index_use("workspace-seeded", 3_600_030)
            .expect("usage recorded");
        database
            .record_workspace_index_use("workspace-seeded", 3_600_025)
            .expect("older access ignored");

        let used_at: i64 = database
            .connection()
            .query_row(
                "SELECT last_used_at_ms FROM workspace_index_usage WHERE workspace_key = ?1",
                ["workspace-seeded"],
                |row| row.get(0),
            )
            .expect("usage row exists");
        assert_eq!(used_at, 3_600_030);
    }

    #[test]
    fn installer_tolerates_workspace_runs_not_created_yet() {
        let connection = Connection::open_in_memory().expect("in-memory database opens");

        install_schema(&connection).expect("usage schema installs before workspace runs");

        let usage_table_exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'workspace_index_usage')",
                [],
                |row| row.get(0),
            )
            .expect("usage table can be queried");
        assert!(usage_table_exists);
    }

    #[test]
    fn missing_usage_table_is_installed_without_copying_the_database() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("install.db");
        let schema_version = {
            let database = LocalDatabase::open(&path).expect("database opens");
            let version = database.schema_version().expect("schema version read");
            database
                .connection()
                .execute_batch("DROP TABLE workspace_index_usage")
                .expect("usage table dropped for upgrade simulation");
            version
        };

        let database = LocalDatabase::open(&path).expect("database reopens");

        assert_eq!(
            database.schema_version().expect("schema version read"),
            schema_version
        );
        assert!(database
            .connection()
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'workspace_index_usage'",
                [],
                |_| Ok(()),
            )
            .is_ok());
        assert!(!path.with_extension("db.bak").exists());
    }

    #[test]
    fn purge_removes_only_expired_workspace_index_data() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let mut database =
            LocalDatabase::open(directory.path().join("purge.db")).expect("database opens");
        insert_run(&database, "workspace-expired", "published", 100, Some(100));
        insert_run(&database, "workspace-current", "published", 200, Some(200));
        insert_run(
            &database,
            "workspace-recent-published",
            "published",
            200,
            Some(200),
        );
        insert_run(&database, "workspace-building", "running", 200, None);
        insert_document(&database, "workspace-expired", "expired");
        insert_document(&database, "workspace-current", "current");
        insert_document(&database, "workspace-recent-published", "recent");
        insert_document(&database, "workspace-building", "building");
        database
            .record_workspace_index_use("workspace-expired", 100)
            .expect("expired usage recorded");
        database
            .record_workspace_index_use("workspace-current", 200)
            .expect("current usage recorded");
        database
            .record_workspace_index_use("workspace-recent-published", 100)
            .expect("recent publication usage recorded");
        database
            .record_workspace_index_use("workspace-building", 100)
            .expect("building usage recorded");
        database
            .connection()
            .execute(
                "INSERT INTO events(task_id, event_type, payload)
                 VALUES ('kept-task', 'task.completed', '{}')",
                [],
            )
            .expect("unrelated event inserted");

        let summary = database
            .purge_unused_workspace_indexes(150)
            .expect("expired workspace index is purged");

        assert_eq!(summary.workspaces_removed, 1);
        assert_eq!(summary.documents_removed, 1);
        assert_eq!(summary.chunks_removed, 1);
        assert_eq!(summary.fts_rows_removed, 1);
        assert_eq!(summary.vector_rows_removed, 0);
        let (run_status, file_count, chunk_count, published_at, dirty): (
            String,
            i64,
            i64,
            Option<i64>,
            i64,
        ) = database
            .connection()
            .query_row(
                "SELECT status, file_count, chunk_count, published_at, dirty
                 FROM workspace_index_runs WHERE workspace_key = 'workspace-expired'",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .expect("expired run metadata retained");
        assert_eq!(run_status, "superseded");
        assert_eq!(
            (file_count, chunk_count, published_at, dirty),
            (1, 1, Some(100), 1)
        );
        for (workspace_key, expected_documents) in [
            ("workspace-expired", 0),
            ("workspace-current", 1),
            ("workspace-recent-published", 1),
            ("workspace-building", 1),
        ] {
            let count: i64 = database
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM workspace_documents WHERE workspace_key = ?1",
                    [workspace_key],
                    |row| row.get(0),
                )
                .expect("document count queried");
            assert_eq!(count, expected_documents);
        }
        let old_fts_rows: i64 = database
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM workspace_chunks_fts WHERE workspace_key = 'workspace-expired'",
                [],
                |row| row.get(0),
            )
            .expect("old FTS rows queried");
        assert_eq!(old_fts_rows, 0);
        let events: i64 = database
            .connection()
            .query_row("SELECT COUNT(*) FROM events", [], |row| row.get(0))
            .expect("event count queried");
        assert_eq!(events, 1);
    }

    #[test]
    fn compaction_rewrites_reclaimable_pages() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let mut database =
            LocalDatabase::open(directory.path().join("compact.db")).expect("database opens");
        database
            .connection()
            .execute_batch("CREATE TABLE compact_probe (payload BLOB NOT NULL);")
            .expect("probe table created");
        database
            .connection()
            .execute(
                "INSERT INTO compact_probe(payload) VALUES (zeroblob(1048576))",
                [],
            )
            .expect("probe payload inserted");
        database
            .connection()
            .execute("DELETE FROM compact_probe", [])
            .expect("probe payload deleted");
        let before: u64 = database
            .connection()
            .pragma_query_value(None, "page_count", |row| row.get(0))
            .expect("page count queried");

        assert_eq!(
            database
                .compact_if_reclaimable(1)
                .expect("database compacted"),
            DatabaseCompactionResult::Compacted
        );

        let after: u64 = database
            .connection()
            .pragma_query_value(None, "page_count", |row| row.get(0))
            .expect("page count queried after compaction");
        assert!(after < before);
    }
}
