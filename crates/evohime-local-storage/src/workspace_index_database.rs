//! Separation of the rebuildable workspace search index from the Core journal.
//!
//! The journal retains the authoritative location of its index.  A new index is
//! fully copied and verified before a single journal transaction removes the
//! original tables and records that location.  A crash before that commit can
//! leave an unused index file, but cannot select a partially copied index.

use std::{
    fs::{self, OpenOptions},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use rusqlite::{Connection, TransactionBehavior};

use crate::{LocalDatabase, StorageError};

const TABLES: [&str; 7] = [
    "workspace_index_runs",
    "workspace_documents",
    "document_chunks",
    "workspace_chunks_fts",
    "workspace_vector_indexes",
    "workspace_chunk_vectors",
    "workspace_index_usage",
];

struct PendingIndexFile {
    path: PathBuf,
    committed: bool,
}

impl Drop for PendingIndexFile {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let _ = fs::remove_file(&self.path);
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut name = self.path.as_os_str().to_os_string();
            name.push(suffix);
            let _ = fs::remove_file(PathBuf::from(name));
        }
    }
}

fn index_path(journal_path: &Path, file_name: &str) -> Result<PathBuf, StorageError> {
    let path = Path::new(file_name);
    if path.components().count() != 1
        || path.file_name().and_then(|v| v.to_str()) != Some(file_name)
        || !file_name.starts_with("workspace-index-")
        || !file_name.ends_with(".db")
    {
        return Err(StorageError::InvalidInput(
            "invalid workspace index location".into(),
        ));
    }
    Ok(journal_path.with_file_name(file_name))
}

fn path_text(path: &Path) -> Result<&str, StorageError> {
    path.to_str().ok_or_else(|| {
        StorageError::InvalidInput("workspace index path is not valid Unicode".into())
    })
}

fn location(connection: &Connection) -> Result<Option<String>, StorageError> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_master WHERE type='table' AND name='workspace_index_location')",
        [], |row| row.get(0),
    )?;
    if !exists {
        return Ok(None);
    }
    let name = connection.query_row(
        "SELECT file_name FROM main.workspace_index_location WHERE id = 1",
        [],
        |row| row.get(0),
    )?;
    Ok(Some(name))
}

fn attach(connection: &Connection, path: &Path) -> Result<(), StorageError> {
    let already_attached: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='workspace_index')",
        [],
        |row| row.get(0),
    )?;
    if already_attached {
        return Ok(());
    }
    if !path.is_file() {
        return Err(StorageError::InvalidInput(
            "workspace index database is missing".into(),
        ));
    }
    connection.execute("ATTACH DATABASE ?1 AS workspace_index", [path_text(path)?])?;
    let valid: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM workspace_index.workspace_index_metadata WHERE version=1 AND file_name=?1)",
        [path.file_name().and_then(|v| v.to_str()).ok_or_else(|| StorageError::InvalidInput("invalid workspace index file name".into()))?],
        |row| row.get(0),
    )?;
    if !valid {
        return Err(StorageError::InvalidInput(
            "workspace index database is incomplete".into(),
        ));
    }
    Ok(())
}

impl LocalDatabase {
    /// Attaches a previously separated workspace index to this connection.
    ///
    /// # Errors
    /// Returns an error if the recorded index is missing, invalid, or cannot be attached.
    pub fn attach_workspace_index(&self) -> Result<(), StorageError> {
        if let Some(name) = location(&self.connection)? {
            attach(&self.connection, &index_path(&self.path, &name)?)?;
        }
        Ok(())
    }

    /// Prepares the workspace index after restoring a journal backup.
    ///
    /// A legacy backup contains its index and is migrated normally. New-format
    /// backups materialize their index before this method is called.
    ///
    /// # Errors
    /// Returns an error if the index cannot be created or attached.
    pub fn prepare_workspace_index_after_restore(&mut self) -> Result<(), StorageError> {
        self.separate_workspace_index()
    }

    /// Copies the legacy workspace index into an independent SQLite database.
    ///
    /// The original remains authoritative until the verified copy is durable and
    /// the journal commits its new location and removes the old tables together.
    /// The method must run before the journal is made available to other writers.
    ///
    /// # Errors
    /// Returns an error without removing the legacy tables if copying or validation fails.
    pub fn separate_workspace_index(&mut self) -> Result<(), StorageError> {
        self.separate_workspace_index_with_cancel(Arc::new(AtomicBool::new(false)))
    }

    /// Separates the workspace index while allowing cancellation before the
    /// journal's final switch to the new database.
    ///
    /// # Errors
    /// Returns an error on cancellation or if copying or validation fails.
    pub fn separate_workspace_index_with_cancel(
        &mut self,
        cancelled: Arc<AtomicBool>,
    ) -> Result<(), StorageError> {
        self.separate_workspace_index_with_progress(cancelled, |_, _| {})
    }

    /// Separates the index and reports elapsed time for its major phases.
    ///
    /// # Errors
    /// Returns an error on cancellation or when copy, validation, or switching fails.
    pub fn separate_workspace_index_with_progress(
        &mut self,
        cancelled: Arc<AtomicBool>,
        mut progress: impl FnMut(&'static str, std::time::Duration),
    ) -> Result<(), StorageError> {
        if self.path == Path::new(":memory:") {
            return Ok(());
        }
        if location(&self.connection)?.is_some() {
            return self.attach_workspace_index();
        }
        let migration_started = std::time::Instant::now();
        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        let name = format!("workspace-index-{}.db", uuid::Uuid::now_v7());
        let destination = parent.join(&name);
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&destination)?;
        let mut pending = PendingIndexFile {
            path: destination.clone(),
            committed: false,
        };
        let mut target = Connection::open(&destination)?;
        let progress_cancelled = Arc::clone(&cancelled);
        target.progress_handler(
            1_000,
            Some(move || progress_cancelled.load(Ordering::Relaxed)),
        )?;
        target.pragma_update(None, "foreign_keys", true)?;
        target.execute("ATTACH DATABASE ?1 AS legacy", [path_text(&self.path)?])?;
        {
            let copy_started = std::time::Instant::now();
            let copy = target.transaction()?;
            crate::migrations::v019::apply(&copy, 0)?;
            crate::workspace_index_usage_store::install_schema(&copy)?;
            copy.execute_batch("DROP TABLE rag_context_ledger")?;
            for table in TABLES {
                let sql = if table == "workspace_chunks_fts" {
                    "INSERT INTO main.workspace_chunks_fts(rowid, chunk_text, symbol_normalized, path, parent_context, chunk_id, workspace_key, generation) SELECT rowid, chunk_text, symbol_normalized, path, parent_context, chunk_id, workspace_key, generation FROM legacy.workspace_chunks_fts".to_owned()
                } else {
                    format!("INSERT INTO main.{table} SELECT * FROM legacy.{table}")
                };
                copy.execute_batch(&sql)?;
                let before: i64 =
                    copy.query_row(&format!("SELECT count(*) FROM legacy.{table}"), [], |row| {
                        row.get(0)
                    })?;
                let after: i64 =
                    copy.query_row(&format!("SELECT count(*) FROM main.{table}"), [], |row| {
                        row.get(0)
                    })?;
                if before != after {
                    return Err(StorageError::InvalidInput(format!(
                        "workspace index copy count mismatch: {table}"
                    )));
                }
            }
            copy.execute_batch("INSERT INTO workspace_chunks_fts(workspace_chunks_fts) VALUES('integrity-check'); CREATE TABLE workspace_index_metadata(version INTEGER NOT NULL, file_name TEXT NOT NULL);")?;
            copy.execute(
                "INSERT INTO workspace_index_metadata VALUES(1, ?1)",
                [&name],
            )?;
            let broken_fk: bool = copy.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
                [],
                |row| row.get(0),
            )?;
            if broken_fk {
                return Err(StorageError::InvalidInput(
                    "workspace index contains invalid references".into(),
                ));
            }
            copy.commit()?;
            progress("copy", copy_started.elapsed());
        }
        let validation_started = std::time::Instant::now();
        let integrity: String =
            target.query_row("PRAGMA main.quick_check", [], |row| row.get(0))?;
        if integrity != "ok" {
            return Err(StorageError::InvalidInput(
                "workspace index integrity check failed".into(),
            ));
        }
        target.pragma_update(None, "journal_mode", "WAL")?;
        progress("validate", validation_started.elapsed());
        drop(target);
        if cancelled.load(Ordering::Relaxed) {
            return Err(StorageError::InvalidInput(
                "workspace index separation cancelled".into(),
            ));
        }
        transaction.execute_batch(
            "DROP TABLE main.workspace_chunks_fts;
             DROP TABLE main.workspace_chunk_vectors;
             DROP TABLE main.document_chunks;
             DROP TABLE main.workspace_documents;
             DROP TABLE main.workspace_vector_indexes;
             DROP TABLE main.workspace_index_runs;
             DROP TABLE main.workspace_index_usage;
             CREATE TABLE main.workspace_index_location(id INTEGER PRIMARY KEY CHECK(id=1), file_name TEXT NOT NULL);",
        )?;
        transaction.execute(
            "INSERT INTO main.workspace_index_location VALUES(1, ?1)",
            [&name],
        )?;
        transaction.commit()?;
        pending.committed = true;
        progress("switch", migration_started.elapsed());
        self.attach_workspace_index()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seed(database: &LocalDatabase) {
        database.connection.execute_batch(
            "INSERT INTO workspace_index_runs(run_id,workspace_key,generation,status,started_at,scanner_version,chunker_version,tokenizer_version) VALUES('run','workspace',1,'published',1,'s','c','t');
             INSERT INTO workspace_documents(document_id,workspace_key,path,generation,language,mime,file_hash,size_bytes,encoding,decode_status,last_modified,indexed_at,status,redaction_status) VALUES('doc','workspace','file.txt',1,'text','text/plain','hash',6,'utf8','ok',1,1,'active','none');
             INSERT INTO document_chunks(chunk_id,document_id,workspace_key,generation,ordinal,chunk_hash,byte_start,byte_end,parent_context,chunk_text,token_count,byte_count,strategy_version) VALUES('chunk','doc','workspace',1,0,'hash',0,6,'','needle',1,6,'v1');
             INSERT INTO workspace_chunks_fts(chunk_text,symbol_normalized,path,parent_context,chunk_id,workspace_key,generation) VALUES('needle','','file.txt','','chunk','workspace',1);
             INSERT INTO workspace_vector_indexes(index_id,workspace_key,source_generation,embedding_model_id,embedding_model_version,vector_dimension,distance_metric,normalization,chunker_version,build_status,created_at) VALUES('vector','workspace',1,'model','1',1,'cosine','none','v1','published',1);
             INSERT INTO workspace_chunk_vectors(index_id,chunk_id,vector) VALUES('vector','chunk',X'0000803F');
             INSERT INTO workspace_index_usage VALUES('workspace',1);"
        ).expect("legacy workspace index seeded");
        database
            .append_event("task", "example", b"kept")
            .expect("event stored");
    }

    #[test]
    fn separates_index_and_reopens_prepared_connections() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("events.db");
        let mut database = LocalDatabase::open(&path).expect("database opens");
        seed(&database);
        database
            .separate_workspace_index()
            .expect("index separates");
        let main_table: bool = database
            .connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM main.sqlite_master WHERE name='workspace_chunks_fts')",
                [],
                |row| row.get(0),
            )
            .expect("main schema queried");
        assert!(!main_table);
        let matches: i64 = database.connection.query_row(
            "SELECT count(*) FROM workspace_chunks_fts WHERE workspace_chunks_fts MATCH 'needle'", [], |row| row.get(0)
        ).expect("search works");
        assert_eq!(matches, 1);
        assert_eq!(
            database.latest_event_sequence().expect("journal readable"),
            1
        );
        drop(database);
        let reopened =
            LocalDatabase::open_prepared(&path).expect("prepared connection attaches index");
        let documents: i64 = reopened
            .connection
            .query_row("SELECT count(*) FROM workspace_documents", [], |row| {
                row.get(0)
            })
            .expect("index readable");
        assert_eq!(documents, 1);
    }

    #[test]
    fn failed_copy_keeps_legacy_tables_and_events() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let mut database =
            LocalDatabase::open(directory.path().join("events.db")).expect("database opens");
        seed(&database);
        database
            .connection
            .execute_batch("DROP TABLE workspace_chunk_vectors")
            .expect("simulate incomplete source");
        assert!(database.separate_workspace_index().is_err());
        let documents: i64 = database
            .connection
            .query_row("SELECT count(*) FROM main.workspace_documents", [], |row| {
                row.get(0)
            })
            .expect("legacy table retained");
        assert_eq!(documents, 1);
        assert!(location(&database.connection)
            .expect("location queried")
            .is_none());
        assert_eq!(
            database.latest_event_sequence().expect("journal readable"),
            1
        );
    }

    #[test]
    fn cancelled_separation_keeps_legacy_index_and_removes_partial_copy() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let mut database =
            LocalDatabase::open(directory.path().join("events.db")).expect("database opens");
        seed(&database);
        let cancelled = Arc::new(AtomicBool::new(true));
        assert!(database
            .separate_workspace_index_with_cancel(cancelled)
            .is_err());
        let documents: i64 = database
            .connection
            .query_row("SELECT count(*) FROM main.workspace_documents", [], |row| {
                row.get(0)
            })
            .expect("legacy index readable");
        assert_eq!(documents, 1);
        assert!(location(&database.connection)
            .expect("location queried")
            .is_none());
        assert!(!fs::read_dir(directory.path())
            .expect("directory reads")
            .filter_map(Result::ok)
            .any(|entry| entry
                .file_name()
                .to_string_lossy()
                .starts_with("workspace-index-")));
    }

    #[test]
    fn missing_index_does_not_replace_journal_or_location() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("events.db");
        let mut database = LocalDatabase::open(&path).expect("database opens");
        seed(&database);
        database
            .separate_workspace_index()
            .expect("index separates");
        let name = location(&database.connection)
            .expect("location queried")
            .expect("location exists");
        drop(database);
        std::fs::remove_file(index_path(&path, &name).expect("safe path"))
            .expect("simulate missing cache");
        assert!(
            LocalDatabase::open(&path).is_err(),
            "normal startup must not silently replace a missing index"
        );
        let connection = Connection::open(&path).expect("restored journal opens");
        assert_eq!(location(&connection).expect("location queried"), Some(name));
        let events: i64 = connection
            .query_row("SELECT count(*) FROM events", [], |row| row.get(0))
            .expect("journal readable");
        assert_eq!(events, 1);
    }

    #[test]
    fn legacy_backup_restores_index_and_journal() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("events.db");
        let backup = directory.path().join("legacy.evohime");
        let safety = directory.path().join("safety.evohime");
        let mut database = LocalDatabase::open(&path).expect("database opens");
        seed(&database);
        database
            .create_backup(&backup, "test", |_| {})
            .expect("legacy backup created");
        database
            .separate_workspace_index()
            .expect("index separates");
        database
            .restore_backup(&backup, &safety, "test", |_| {})
            .expect("legacy backup restored");
        let matches: i64 = database.connection.query_row(
            "SELECT count(*) FROM workspace_chunks_fts WHERE workspace_chunks_fts MATCH 'needle'", [], |row| row.get(0)
        ).expect("restored index searchable");
        assert_eq!(matches, 1);
        assert_eq!(
            database.latest_event_sequence().expect("journal readable"),
            1
        );
    }

    #[test]
    fn split_backup_restores_index_without_original_files() {
        let source = tempfile::tempdir().expect("source directory");
        let target = tempfile::tempdir().expect("target directory");
        let mut original =
            LocalDatabase::open(source.path().join("events.db")).expect("source opens");
        seed(&original);
        original
            .separate_workspace_index()
            .expect("index separates");
        let backup = source.path().join("backup.evohime");
        original
            .create_backup(&backup, "test", |_| {})
            .expect("backup created");
        assert_eq!(
            LocalDatabase::preview_backup(&backup)
                .expect("backup preview")
                .format_version,
            2
        );
        let mut restored =
            LocalDatabase::open(target.path().join("events.db")).expect("target opens");
        restored
            .restore_backup(
                &backup,
                target.path().join("safety.evohime"),
                "test",
                |_| {},
            )
            .expect("backup restored");
        let documents: i64 = restored
            .connection
            .query_row("SELECT count(*) FROM workspace_documents", [], |row| {
                row.get(0)
            })
            .expect("index usable");
        assert_eq!(documents, 1);
        let matches: i64 = restored.connection.query_row(
            "SELECT count(*) FROM workspace_chunks_fts WHERE workspace_chunks_fts MATCH 'needle'", [], |row| row.get(0)
        ).expect("restored index searchable");
        assert_eq!(matches, 1);
        let vectors: i64 = restored
            .connection
            .query_row("SELECT count(*) FROM workspace_chunk_vectors", [], |row| {
                row.get(0)
            })
            .expect("vectors restored");
        assert_eq!(vectors, 1);
        assert_eq!(
            restored.latest_event_sequence().expect("journal readable"),
            1
        );
    }

    #[test]
    fn cancelled_restore_after_swap_recovers_both_databases() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let mut database =
            LocalDatabase::open(directory.path().join("events.db")).expect("database opens");
        seed(&database);
        database
            .separate_workspace_index()
            .expect("index separates");
        let backup = directory.path().join("backup.evohime");
        database
            .create_backup(&backup, "test", |_| {})
            .expect("backup created");
        database
            .append_event("task", "later", b"kept")
            .expect("later event stored");
        database
            .connection
            .execute("INSERT INTO workspace_index_usage VALUES('later', 2)", [])
            .expect("later index state stored");
        let cancelled = std::cell::Cell::new(false);
        let result = database.restore_backup_with_cancel(
            &backup,
            directory.path().join("safety.evohime"),
            "test",
            |progress| {
                if progress.phase == crate::BackupProgressPhase::Reopen {
                    cancelled.set(true);
                }
            },
            || cancelled.get(),
        );
        assert!(matches!(result, Err(StorageError::BackupCancelled)));
        assert_eq!(
            database.latest_event_sequence().expect("journal readable"),
            2
        );
        let retained: i64 = database
            .connection
            .query_row(
                "SELECT count(*) FROM workspace_index_usage WHERE workspace_key='later'",
                [],
                |row| row.get(0),
            )
            .expect("index readable");
        assert_eq!(retained, 1);
    }

    #[test]
    fn idle_compaction_reclaims_index_pages() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let mut database =
            LocalDatabase::open(directory.path().join("events.db")).expect("database opens");
        database
            .separate_workspace_index()
            .expect("index separates");
        database.connection.execute_batch("CREATE TABLE workspace_index.compact_probe(payload BLOB); INSERT INTO workspace_index.compact_probe VALUES(zeroblob(1048576)); DELETE FROM workspace_index.compact_probe;").expect("free pages created");
        let before: i64 = database
            .connection
            .query_row("PRAGMA workspace_index.freelist_count", [], |row| {
                row.get(0)
            })
            .expect("free pages counted");
        assert!(before > 0);
        assert_eq!(
            database
                .compact_if_reclaimable(1)
                .expect("compaction succeeds"),
            crate::workspace_index_usage_store::DatabaseCompactionResult::Compacted
        );
        let after: i64 = database
            .connection
            .query_row("PRAGMA workspace_index.freelist_count", [], |row| {
                row.get(0)
            })
            .expect("free pages counted");
        assert!(after < before);
    }
}
