//! Core-first SQLite backup/restore contract.
//!
//! The container deliberately keeps the manifest separate from the database
//! bytes.  Preview can therefore inspect format/schema/checksum metadata
//! without opening or exposing table contents.  Database bytes are produced
//! with SQLite's Online Backup API, never by copying an open `.db` file.

use crate::{LocalDatabase, StorageError};
use rusqlite::{backup::Backup, backup::StepResult, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(windows)]
use std::ptr;

/// Version of the serialized SQLite backup container format.
pub const BACKUP_FORMAT_VERSION: u32 = 1;
/// Backup format carrying both the journal and the separate workspace index.
pub const MULTI_DATABASE_BACKUP_FORMAT_VERSION: u32 = 2;
/// Maximum accepted size of a complete backup container.
pub const MAX_BACKUP_BYTES: u64 = 512 * 1024 * 1024;
const MAX_MULTI_DATABASE_BACKUP_BYTES: u64 = 64 * 1024 * 1024 * 1024;
const PROTECTION_CHUNK_BYTES: usize = 1024 * 1024;
const MAX_PROTECTED_CHUNK_BYTES: usize = 2 * 1024 * 1024;
const MAGIC: &[u8] = b"EVOHIME_SQLITE_BACKUP_V1\n";
const MAX_MANIFEST_BYTES: u32 = 64 * 1024;
const COPY_BUFFER_BYTES: usize = 64 * 1024;

/// Phase reported while creating or restoring a database backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupProgressPhase {
    /// Preparing paths and checkpointing the live database.
    Prepare,
    /// Copying the SQLite database through the online backup API.
    Backup,
    /// Checking backup format, schema, and checksum.
    Validate,
    /// Replacing the database from the selected backup.
    Restore,
    /// Reopening the restored database.
    Reopen,
    /// Removing temporary backup or restore files.
    Cleanup,
}

/// Progress snapshot emitted by backup and restore operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupProgress {
    /// Current operation phase.
    pub phase: BackupProgressPhase,
    /// Amount of work completed in the current phase.
    pub completed: u64,
    /// Total work in the current phase when known.
    pub total: Option<u64>,
    /// Human-readable status for the current operation.
    pub message: String,
}

/// Count of one object category represented in a backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupObjectSummary {
    /// Stable category name.
    pub object_type: String,
    /// Number of objects of that category.
    pub count: u64,
}

/// Public metadata extracted from a backup container without opening its database contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupPreview {
    /// Container format version.
    pub format_version: u32,
    /// EvoHime version that created the backup.
    pub app_version: String,
    /// Database schema version recorded in the backup.
    pub schema_version: u32,
    /// Creation time as Unix milliseconds.
    pub created_at_unix_ms: u64,
    /// Full container size in bytes.
    pub container_size_bytes: u64,
    /// Embedded SQLite database size in bytes.
    pub database_size_bytes: u64,
    /// SHA-256 checksum of the protected database payload.
    pub checksum_sha256: String,
    /// Object counts included in the backup.
    pub objects: Vec<BackupObjectSummary>,
    /// Source database name recorded at creation.
    pub source_name: String,
}

/// Result of creating a backup container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupResult {
    /// Metadata preview of the created backup.
    pub preview: BackupPreview,
    /// Destination file name, without exposing a machine-specific full path.
    pub destination_name: String,
}

/// Result of restoring a backup and retaining a safety copy of the prior database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreResult {
    /// Metadata preview of the restored backup.
    pub preview: BackupPreview,
    /// Name of the safety backup made from the database before restore.
    pub safety_backup_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupManifest {
    format_version: u32,
    app_version: String,
    schema_version: u32,
    created_at_unix_ms: u64,
    database_size_bytes: u64,
    checksum_sha256: String,
    objects: Vec<BackupObjectSummary>,
    source_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    backup_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    index_size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    index_checksum_sha256: Option<String>,
}

impl BackupManifest {
    fn preview(&self, container_size_bytes: u64) -> BackupPreview {
        BackupPreview {
            format_version: self.format_version,
            app_version: self.app_version.clone(),
            schema_version: self.schema_version,
            created_at_unix_ms: self.created_at_unix_ms,
            container_size_bytes,
            database_size_bytes: self.database_size_bytes,
            checksum_sha256: self.checksum_sha256.clone(),
            objects: self.objects.clone(),
            source_name: self.source_name.clone(),
        }
    }
}

struct ExtractedDatabase {
    path: PathBuf,
    index_path: Option<PathBuf>,
    preview: BackupPreview,
}

struct StagedJournal(PathBuf);

impl Drop for StagedJournal {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        remove_sqlite_sidecars(&self.0);
    }
}

impl Drop for ExtractedDatabase {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        remove_sqlite_sidecars(&self.path);
        if let Some(path) = &self.index_path {
            let _ = fs::remove_file(path);
            remove_sqlite_sidecars(path);
        }
    }
}

impl LocalDatabase {
    /// Reads only the bounded JSON manifest. Database contents are not opened.
    pub fn preview_backup(path: impl AsRef<Path>) -> Result<BackupPreview, StorageError> {
        let path = path.as_ref();
        let (manifest, container_size_bytes) = read_manifest(path)?;
        validate_manifest(&manifest)?;
        Ok(manifest.preview(container_size_bytes))
    }

    /// Creates an atomic, checksum-protected backup container.
    pub fn create_backup(
        &self,
        destination: impl AsRef<Path>,
        app_version: &str,
        progress: impl FnMut(BackupProgress),
    ) -> Result<BackupResult, StorageError> {
        self.create_backup_with_cancel(destination, app_version, progress, || false)
    }

    /// Creates an atomic backup and checks `cancelled` between bounded copy steps.
    pub fn create_backup_with_cancel(
        &self,
        destination: impl AsRef<Path>,
        app_version: &str,
        mut progress: impl FnMut(BackupProgress),
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<BackupResult, StorageError> {
        let destination = destination.as_ref();
        reject_existing_destination(destination)?;
        ensure_parent(destination)?;
        report_progress(
            &mut progress,
            &mut cancelled,
            progress_event(
                BackupProgressPhase::Prepare,
                0,
                Some(5),
                "preparing SQLite backup",
            ),
        )?;

        checkpoint(&self.connection)?;
        let sqlite_path = temporary_sibling(destination, "sqlite");
        let protected_path = temporary_sibling(destination, "protected");
        let index_path = temporary_sibling(destination, "index-sqlite");
        let protected_index_path = temporary_sibling(destination, "index-protected");
        let container_path = temporary_sibling(destination, "container");
        let result = (|| {
            let objects = object_summary(&self.connection)?;
            let has_index: bool = self.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='workspace_index')",
                [],
                |row| row.get(0),
            )?;
            let sqlite_size = online_backup(
                &self.connection,
                "main",
                &sqlite_path,
                &mut progress,
                &mut cancelled,
            )?;
            if !has_index && sqlite_size > MAX_BACKUP_BYTES {
                return Err(StorageError::BackupTooLarge(sqlite_size));
            }
            if has_index && sqlite_size >= MAX_MULTI_DATABASE_BACKUP_BYTES {
                return Err(StorageError::BackupTooLarge(sqlite_size));
            }
            report_progress(
                &mut progress,
                &mut cancelled,
                progress_event(
                    BackupProgressPhase::Validate,
                    2,
                    Some(5),
                    "validating SQLite backup",
                ),
            )?;
            validate_sqlite(&sqlite_path, self.schema_version()?)?;
            if has_index {
                let index_size = online_backup(
                    &self.connection,
                    "workspace_index",
                    &index_path,
                    &mut progress,
                    &mut cancelled,
                )?;
                let combined_size = sqlite_size.saturating_add(index_size);
                if combined_size >= MAX_MULTI_DATABASE_BACKUP_BYTES {
                    return Err(StorageError::BackupTooLarge(combined_size));
                }
                validate_index_snapshot(&sqlite_path, &index_path)?;
            }
            if cancelled() {
                return Err(StorageError::BackupCancelled);
            }
            let backup_id = has_index.then(uuid::Uuid::now_v7);
            let protected_size = if let Some(id) = backup_id {
                protect_file_chunked(&sqlite_path, &protected_path, id, 0, &mut cancelled)?
            } else {
                protect_file(&sqlite_path, &protected_path)?
            };
            let checksum = sha256_file(&protected_path, &mut cancelled)?;
            let (index_size_bytes, index_checksum_sha256) = if let Some(id) = backup_id {
                let size = protect_file_chunked(
                    &index_path,
                    &protected_index_path,
                    id,
                    1,
                    &mut cancelled,
                )?;
                (
                    Some(size),
                    Some(sha256_file(&protected_index_path, &mut cancelled)?),
                )
            } else {
                (None, None)
            };
            let manifest = BackupManifest {
                format_version: if has_index {
                    MULTI_DATABASE_BACKUP_FORMAT_VERSION
                } else {
                    BACKUP_FORMAT_VERSION
                },
                app_version: bounded_text(app_version),
                schema_version: self.schema_version()?,
                created_at_unix_ms: now_unix_ms(),
                database_size_bytes: protected_size,
                checksum_sha256: checksum,
                objects,
                source_name: file_name(self.path()),
                backup_id: backup_id.map(|id| id.to_string()),
                index_size_bytes,
                index_checksum_sha256,
            };
            report_progress(
                &mut progress,
                &mut cancelled,
                progress_event(
                    BackupProgressPhase::Backup,
                    3,
                    Some(5),
                    "writing backup container",
                ),
            )?;
            write_container(
                &container_path,
                &protected_path,
                has_index.then_some(protected_index_path.as_path()),
                &manifest,
                &mut cancelled,
            )?;
            report_progress(
                &mut progress,
                &mut cancelled,
                progress_event(
                    BackupProgressPhase::Cleanup,
                    4,
                    Some(5),
                    "committing backup container",
                ),
            )?;
            publish_container(&container_path, destination)?;
            let container_size = fs::metadata(destination)?.len();
            report_progress(
                &mut progress,
                &mut cancelled,
                progress_event(BackupProgressPhase::Cleanup, 5, Some(5), "backup completed"),
            )?;
            Ok(BackupResult {
                preview: manifest.preview(container_size),
                destination_name: file_name(destination),
            })
        })();
        let _ = fs::remove_file(&sqlite_path);
        let _ = fs::remove_file(&protected_path);
        let _ = fs::remove_file(&index_path);
        let _ = fs::remove_file(&protected_index_path);
        remove_sqlite_sidecars(&index_path);
        let _ = fs::remove_file(&container_path);
        result
    }

    /// Validates a backup and restores it through SQLite's Online Backup API.
    /// Deletes EvoHime backup containers in `directory` older than
    /// `retention_ms`, returning the names removed.
    ///
    /// This is the rotation a memory `forget` relies on: a logically deleted
    /// statement still lives inside every backup taken before it was erased,
    /// so those containers must age out on a bounded schedule.
    ///
    /// Only files carrying the EvoHime backup magic and a readable manifest
    /// are considered, and the age comes from that manifest rather than from
    /// filesystem timestamps, which a copy or a restore would reset. Anything
    /// else in the directory is left untouched.
    pub fn purge_expired_backups(
        directory: impl AsRef<Path>,
        retention_ms: u64,
        now_unix_ms: u64,
    ) -> Result<Vec<String>, StorageError> {
        let directory = directory.as_ref();
        if !directory.is_dir() {
            return Ok(Vec::new());
        }
        let cutoff = now_unix_ms.saturating_sub(retention_ms);
        let mut removed = Vec::new();
        for entry in fs::read_dir(directory)? {
            let path = entry?.path();
            if !path.is_file() {
                continue;
            }
            // An unreadable or foreign file is not ours to delete.
            let Ok((manifest, _)) = read_manifest(&path) else {
                continue;
            };
            if validate_manifest(&manifest).is_err() || manifest.created_at_unix_ms > cutoff {
                continue;
            }
            if fs::remove_file(&path).is_ok() {
                removed.push(file_name(&path));
            }
        }
        removed.sort();
        Ok(removed)
    }

    /// The caller holds the EventJournal lock, which is the Core connection
    /// drain boundary. A safety backup is created before touching the target.
    pub fn restore_backup(
        &mut self,
        backup_path: impl AsRef<Path>,
        safety_backup_path: impl AsRef<Path>,
        app_version: &str,
        progress: impl FnMut(BackupProgress),
    ) -> Result<RestoreResult, StorageError> {
        self.restore_backup_with_cancel(
            backup_path,
            safety_backup_path,
            app_version,
            progress,
            || false,
        )
    }

    /// Restores a backup with cancellation checks and a safety copy of the current database.
    pub fn restore_backup_with_cancel(
        &mut self,
        backup_path: impl AsRef<Path>,
        safety_backup_path: impl AsRef<Path>,
        app_version: &str,
        mut progress: impl FnMut(BackupProgress),
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<RestoreResult, StorageError> {
        let backup_path = backup_path.as_ref();
        let safety_backup_path = safety_backup_path.as_ref();
        reject_existing_destination(safety_backup_path)?;
        ensure_parent(safety_backup_path)?;
        report_progress(
            &mut progress,
            &mut cancelled,
            progress_event(
                BackupProgressPhase::Prepare,
                0,
                Some(6),
                "preparing restore",
            ),
        )?;
        let expected_schema = self.schema_version()?;
        let extracted =
            extract_database(backup_path, expected_schema, &mut progress, &mut cancelled)?;
        if extracted.preview.app_version.is_empty() || app_version.trim().is_empty() {
            return Err(StorageError::BackupFormat(
                "backup and application versions must be present".into(),
            ));
        }
        report_progress(
            &mut progress,
            &mut cancelled,
            progress_event(
                BackupProgressPhase::Backup,
                2,
                Some(6),
                "creating pre-restore safety backup",
            ),
        )?;
        self.create_backup_with_cancel(safety_backup_path, app_version, |_| {}, &mut cancelled)?;

        let mut swapped = false;
        let restore_result = (|| {
            report_progress(
                &mut progress,
                &mut cancelled,
                progress_event(
                    BackupProgressPhase::Restore,
                    3,
                    Some(6),
                    "restoring validated SQLite image",
                ),
            )?;
            if cancelled() {
                return Err(StorageError::BackupCancelled);
            }
            materialize_restored_index(&extracted, self.path(), &mut cancelled)?;
            let staged = stage_restored_journal(
                &extracted.path,
                self.path(),
                expected_schema,
                &mut cancelled,
            )?;
            atomic_swap_database(self, &staged.0, expected_schema)?;
            swapped = true;
            report_progress(
                &mut progress,
                &mut cancelled,
                progress_event(
                    BackupProgressPhase::Reopen,
                    4,
                    Some(6),
                    "reopening restored SQLite state",
                ),
            )?;
            validate_sqlite_connection(&self.connection, expected_schema)?;
            report_progress(
                &mut progress,
                &mut cancelled,
                progress_event(
                    BackupProgressPhase::Cleanup,
                    5,
                    Some(6),
                    "restore completed",
                ),
            )?;
            Ok(RestoreResult {
                preview: extracted.preview.clone(),
                safety_backup_name: file_name(safety_backup_path),
            })
        })();

        if restore_result.is_err() && swapped {
            let rollback = rollback_from_safety(self, safety_backup_path);
            if let Err(error) = rollback {
                return Err(StorageError::Backup(format!(
                    "restore failed and rollback failed: {error}"
                )));
            }
        }
        restore_result
    }
}

/// Replaces the live database only after the extracted image has passed all
/// integrity/schema checks. The old file remains available until the new
/// connection has reopened and validated successfully.
fn atomic_swap_database(
    database: &mut LocalDatabase,
    replacement: &Path,
    expected_schema: u32,
) -> Result<(), StorageError> {
    let database_path = database.path().to_path_buf();
    let old_path = restore_swap_path(&database_path);
    let marker_path = restore_marker_path(&database_path);
    reject_existing_destination(&old_path)?;
    checkpoint(&database.connection)?;
    let marker_stage = temporary_sibling(&marker_path, "marker");
    let mut marker = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker_stage)?;
    let marker_result = (|| {
        marker.try_lock().map_err(|error| {
            StorageError::Backup(format!("cannot lock restore marker: {error}"))
        })?;
        marker.write_all(b"EVOHIME_RESTORE_SWAP_V1\n")?;
        marker.sync_all()?;
        install_replacement_without_overwrite(&marker_stage, &marker_path)?;
        Ok::<(), StorageError>(())
    })();
    if let Err(error) = marker_result {
        drop(marker);
        let _ = fs::remove_file(&marker_stage);
        return Err(error);
    }
    let _ = fs::remove_file(&marker_stage);

    let placeholder = Connection::open_in_memory()?;
    let current = std::mem::replace(&mut database.connection, placeholder);
    drop(current);
    remove_sqlite_sidecars(&database_path);

    if let Err(error) = fs::rename(&database_path, &old_path) {
        database.connection = reopen_connection(&database_path)?;
        database.attach_workspace_index()?;
        drop(marker);
        let _ = fs::remove_file(&marker_path);
        return Err(error.into());
    }

    let mut replacement_installed = false;
    let swap_result = (|| {
        install_replacement_without_overwrite(replacement, &database_path)?;
        replacement_installed = true;
        let reopened = reopen_connection(&database_path)?;
        validate_sqlite_connection(&reopened, expected_schema)?;
        crate::workspace_index_usage_store::install_schema(&reopened)?;
        let mut restored = LocalDatabase {
            path: database_path.clone(),
            connection: reopened,
        };
        restored.prepare_workspace_index_after_restore()?;
        database.connection = restored.connection;
        // Cleanup is deliberately best-effort after the new connection has
        // been validated. A cleanup failure must not roll back a valid swap
        // and must never turn into data loss.
        let _ = fs::remove_file(&old_path);
        Ok::<(), StorageError>(())
    })();

    if let Err(error) = swap_result {
        if replacement_installed {
            fs::remove_file(&database_path)?;
            remove_sqlite_sidecars(&database_path);
        } else if database_path.try_exists()? {
            return Err(StorageError::Backup(
                "restore destination appeared during swap; prior journal was preserved".into(),
            ));
        }
        fs::rename(&old_path, &database_path)?;
        database.connection = reopen_connection(&database_path)?;
        database.attach_workspace_index()?;
        drop(marker);
        let _ = fs::remove_file(&marker_path);
        return Err(error);
    }
    drop(marker);
    if matches!(old_path.try_exists(), Ok(false)) {
        let _ = fs::remove_file(&marker_path);
    }
    Ok(())
}

fn install_replacement_without_overwrite(
    source: &Path,
    destination: &Path,
) -> Result<(), StorageError> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
        let destination: Vec<u16> = destination
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        // MoveFileW fails when the destination already exists. Both paths are
        // siblings, so this is a same-volume, atomic publication.
        // SAFETY: both buffers are NUL-terminated and live through the call.
        if unsafe { MoveFileW(source.as_ptr(), destination.as_ptr()) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    #[cfg(not(windows))]
    fs::hard_link(source, destination)?;
    Ok(())
}

fn restore_swap_path(path: &Path) -> PathBuf {
    path.with_file_name(format!(".{}.pre-swap.db", file_name(path)))
}

fn restore_marker_path(path: &Path) -> PathBuf {
    path.with_file_name(format!(".{}.restore-in-progress", file_name(path)))
}

/// Recovers the old journal when a process stopped during a database swap.
pub(crate) fn recover_interrupted_swap(path: &Path) -> Result<(), StorageError> {
    let marker = restore_marker_path(path);
    if !marker.try_exists()? {
        return Ok(());
    }
    let mut marker_file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&marker)?;
    marker_file
        .try_lock()
        .map_err(|error| StorageError::Backup(format!("restore is active: {error}")))?;
    let mut marker_contents = Vec::new();
    std::io::Read::take(&mut marker_file, 64).read_to_end(&mut marker_contents)?;
    if marker_contents != b"EVOHIME_RESTORE_SWAP_V1\n" {
        return Err(StorageError::Backup(
            "invalid restore recovery marker".into(),
        ));
    }
    let old = restore_swap_path(path);
    let old_exists = old.try_exists()?;
    let journal_exists = path.try_exists()?;
    if old_exists && !journal_exists {
        fs::rename(&old, path)?;
    } else if old_exists {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let version: u32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let integrity: String = connection.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
        if version != crate::SCHEMA_VERSION || integrity != "ok" {
            return Err(StorageError::Backup(
                "interrupted restore requires recovery from the preserved journal".into(),
            ));
        }
        let database = LocalDatabase {
            path: path.to_path_buf(),
            connection,
        };
        database.attach_workspace_index()?;
        drop(database);
        let archived = path.with_file_name(format!(
            ".{}.recovered-{}.db",
            file_name(path),
            uuid::Uuid::now_v7()
        ));
        fs::rename(&old, archived)?;
    }
    drop(marker_file);
    fs::remove_file(marker)?;
    Ok(())
}

fn reopen_connection(path: &Path) -> Result<Connection, StorageError> {
    let connection = Connection::open(path)?;
    connection.pragma_update(None, "foreign_keys", true)?;
    connection.pragma_update(None, "journal_mode", "WAL")?;
    Ok(connection)
}

fn online_backup(
    source: &Connection,
    source_name: &str,
    destination: &Path,
    progress: &mut impl FnMut(BackupProgress),
    cancelled: &mut impl FnMut() -> bool,
) -> Result<u64, StorageError> {
    let mut destination_connection = Connection::open(destination)?;
    let backup = Backup::new_with_names(source, source_name, &mut destination_connection, "main")?;
    loop {
        let step = backup.step(16)?;
        let current = backup.progress();
        let completed = current.pagecount.saturating_sub(current.remaining).max(0) as u64;
        let total = (current.pagecount > 0).then_some(current.pagecount as u64);
        report_progress(
            progress,
            cancelled,
            progress_event(
                BackupProgressPhase::Backup,
                completed,
                total,
                "copying SQLite pages",
            ),
        )?;
        match step {
            StepResult::Done => break,
            StepResult::More | StepResult::Busy | StepResult::Locked => {
                thread::sleep(Duration::from_millis(2));
            }
            _ => thread::sleep(Duration::from_millis(2)),
        }
    }
    drop(backup);
    destination_connection.execute_batch("PRAGMA journal_mode = DELETE;")?;
    drop(destination_connection);
    Ok(fs::metadata(destination)?.len())
}

fn extract_database(
    backup_path: &Path,
    expected_schema: u32,
    progress: &mut impl FnMut(BackupProgress),
    cancelled: &mut impl FnMut() -> bool,
) -> Result<ExtractedDatabase, StorageError> {
    let (manifest, container_size) = read_manifest(backup_path)?;
    validate_manifest(&manifest)?;
    if manifest.schema_version != expected_schema {
        return Err(StorageError::BackupSchemaMismatch {
            expected: expected_schema,
            actual: manifest.schema_version,
        });
    }
    report_progress(
        progress,
        cancelled,
        progress_event(
            BackupProgressPhase::Validate,
            1,
            Some(6),
            "validating backup checksum",
        ),
    )?;
    let extracted_path = temporary_sibling(backup_path, "restore");
    let encrypted_path = temporary_sibling(backup_path, "encrypted");
    let extracted_index_path = temporary_sibling(backup_path, "restore-index");
    let encrypted_index_path = temporary_sibling(backup_path, "encrypted-index");
    let result = (|| {
        let mut file = BufReader::new(File::open(backup_path)?);
        skip_container_header(&mut file)?;
        copy_protected_segment(
            &mut file,
            &encrypted_path,
            manifest.database_size_bytes,
            &manifest.checksum_sha256,
            cancelled,
        )?;
        if let (Some(size), Some(checksum)) = (
            manifest.index_size_bytes,
            manifest.index_checksum_sha256.as_deref(),
        ) {
            copy_protected_segment(&mut file, &encrypted_index_path, size, checksum, cancelled)?;
        }
        if file.read(&mut [0_u8; 1])? != 0 {
            return Err(StorageError::BackupFormat(
                "backup contains trailing bytes".into(),
            ));
        }
        let extracted_index =
            if manifest.format_version == MULTI_DATABASE_BACKUP_FORMAT_VERSION {
                let id =
                    uuid::Uuid::parse_str(manifest.backup_id.as_deref().ok_or_else(|| {
                        StorageError::BackupFormat("missing backup identity".into())
                    })?)
                    .map_err(|_| StorageError::BackupFormat("invalid backup identity".into()))?;
                unprotect_file_chunked(&encrypted_path, &extracted_path, id, 0, cancelled)?;
                unprotect_file_chunked(
                    &encrypted_index_path,
                    &extracted_index_path,
                    id,
                    1,
                    cancelled,
                )?;
                Some(extracted_index_path.clone())
            } else {
                unprotect_file(&encrypted_path, &extracted_path)?;
                None
            };
        let _ = fs::remove_file(&encrypted_path);
        let _ = fs::remove_file(&encrypted_index_path);
        validate_sqlite(&extracted_path, expected_schema)?;
        if let Some(index) = &extracted_index {
            validate_index_snapshot(&extracted_path, index)?;
        }
        Ok(ExtractedDatabase {
            path: extracted_path.clone(),
            index_path: extracted_index,
            preview: manifest.preview(container_size),
        })
    })();
    if result.is_err() {
        let _ = fs::remove_file(&extracted_path);
        let _ = fs::remove_file(&encrypted_path);
        let _ = fs::remove_file(&extracted_index_path);
        let _ = fs::remove_file(&encrypted_index_path);
    }
    result
}

fn copy_protected_segment(
    input: &mut impl Read,
    destination: &Path,
    mut remaining: u64,
    expected: &str,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), StorageError> {
    let mut output = BufWriter::new(File::create(destination)?);
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
    while remaining > 0 {
        if cancelled() {
            return Err(StorageError::BackupCancelled);
        }
        let wanted = remaining.min(buffer.len() as u64) as usize;
        let count = input.read(&mut buffer[..wanted])?;
        if count == 0 {
            return Err(StorageError::BackupFormat(
                "backup ended before database payload".into(),
            ));
        }
        output.write_all(&buffer[..count])?;
        hasher.update(&buffer[..count]);
        remaining -= count as u64;
    }
    output.flush()?;
    let actual = hex_digest(hasher.finalize());
    if actual != expected {
        return Err(StorageError::BackupChecksumMismatch {
            expected: expected.to_owned(),
            actual,
        });
    }
    Ok(())
}

fn protect_file(source: &Path, destination: &Path) -> Result<u64, StorageError> {
    let input = fs::read(source)?;
    let protected = protect_bytes(&input)?;
    fs::write(destination, &protected)?;
    Ok(protected.len() as u64)
}

fn unprotect_file(source: &Path, destination: &Path) -> Result<(), StorageError> {
    let input = fs::read(source)?;
    let plaintext = unprotect_bytes(&input)?;
    fs::write(destination, plaintext)?;
    Ok(())
}

fn protect_file_chunked(
    source: &Path,
    destination: &Path,
    backup_id: uuid::Uuid,
    kind: u8,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<u64, StorageError> {
    let mut input = BufReader::new(File::open(source)?);
    let mut output = BufWriter::new(File::create(destination)?);
    let mut buffer = vec![0_u8; PROTECTION_CHUNK_BYTES];
    let mut sequence = 0_u64;
    loop {
        if cancelled() {
            return Err(StorageError::BackupCancelled);
        }
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        let mut block = Vec::with_capacity(25 + count);
        block.extend_from_slice(backup_id.as_bytes());
        block.push(kind);
        block.extend_from_slice(&sequence.to_le_bytes());
        block.extend_from_slice(&buffer[..count]);
        let protected = protect_bytes(&block)?;
        if protected.is_empty() || protected.len() > MAX_PROTECTED_CHUNK_BYTES {
            return Err(StorageError::BackupFormat(
                "protected backup chunk is too large".into(),
            ));
        }
        output.write_all(&(protected.len() as u32).to_le_bytes())?;
        output.write_all(&protected)?;
        sequence = sequence
            .checked_add(1)
            .ok_or_else(|| StorageError::BackupFormat("too many backup chunks".into()))?;
    }
    output.flush()?;
    output.get_ref().sync_all()?;
    Ok(fs::metadata(destination)?.len())
}

fn unprotect_file_chunked(
    source: &Path,
    destination: &Path,
    backup_id: uuid::Uuid,
    kind: u8,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), StorageError> {
    let mut input = BufReader::new(File::open(source)?);
    let mut output = BufWriter::new(File::create(destination)?);
    let mut sequence = 0_u64;
    loop {
        if cancelled() {
            return Err(StorageError::BackupCancelled);
        }
        let mut length = [0_u8; 4];
        if input.read(&mut length[..1])? == 0 {
            break;
        }
        input.read_exact(&mut length[1..])?;
        let size = u32::from_le_bytes(length) as usize;
        if size == 0 || size > MAX_PROTECTED_CHUNK_BYTES {
            return Err(StorageError::BackupFormat(
                "invalid protected backup chunk size".into(),
            ));
        }
        let mut protected = vec![0_u8; size];
        input.read_exact(&mut protected)?;
        let block = unprotect_bytes(&protected)?;
        if block.len() <= 25
            || block.len() > 25 + PROTECTION_CHUNK_BYTES
            || &block[..16] != backup_id.as_bytes()
            || block[16] != kind
            || block[17..25] != sequence.to_le_bytes()
        {
            return Err(StorageError::BackupFormat(
                "invalid protected backup chunk identity".into(),
            ));
        }
        output.write_all(&block[25..])?;
        sequence = sequence
            .checked_add(1)
            .ok_or_else(|| StorageError::BackupFormat("too many backup chunks".into()))?;
    }
    if sequence == 0 {
        return Err(StorageError::BackupFormat(
            "empty protected backup payload".into(),
        ));
    }
    output.flush()?;
    output.get_ref().sync_all()?;
    Ok(())
}

#[cfg(not(windows))]
fn protect_bytes(input: &[u8]) -> Result<Vec<u8>, StorageError> {
    // Native product support is Windows-only; retain portable Rust test
    // coverage on Unix where DPAPI does not exist.
    Ok(input.to_vec())
}

#[cfg(not(windows))]
fn unprotect_bytes(input: &[u8]) -> Result<Vec<u8>, StorageError> {
    Ok(input.to_vec())
}

#[cfg(windows)]
#[repr(C)]
struct DataBlob {
    cb_data: u32,
    pb_data: *mut u8,
}

#[cfg(windows)]
#[link(name = "crypt32")]
extern "system" {
    fn CryptProtectData(
        data_in: *const DataBlob,
        description: *const u16,
        entropy: *const DataBlob,
        reserved: *mut core::ffi::c_void,
        prompt: *mut core::ffi::c_void,
        flags: u32,
        data_out: *mut DataBlob,
    ) -> i32;
    fn CryptUnprotectData(
        data_in: *const DataBlob,
        description: *mut *mut u16,
        entropy: *const DataBlob,
        reserved: *mut core::ffi::c_void,
        prompt: *mut core::ffi::c_void,
        flags: u32,
        data_out: *mut DataBlob,
    ) -> i32;
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn LocalFree(memory: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    fn MoveFileW(existing: *const u16, destination: *const u16) -> i32;
}

#[cfg(windows)]
fn protect_bytes(input: &[u8]) -> Result<Vec<u8>, StorageError> {
    crypt_bytes(input, true)
}

#[cfg(windows)]
fn unprotect_bytes(input: &[u8]) -> Result<Vec<u8>, StorageError> {
    crypt_bytes(input, false)
}

#[cfg(windows)]
fn crypt_bytes(input: &[u8], protect: bool) -> Result<Vec<u8>, StorageError> {
    let input_blob = DataBlob {
        cb_data: input.len() as u32,
        pb_data: input.as_ptr() as *mut u8,
    };
    let mut output_blob = DataBlob {
        cb_data: 0,
        pb_data: ptr::null_mut(),
    };
    let success = unsafe {
        if protect {
            CryptProtectData(
                &input_blob,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                0,
                &mut output_blob,
            )
        } else {
            CryptUnprotectData(
                &input_blob,
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                0,
                &mut output_blob,
            )
        }
    };
    if success == 0 || output_blob.pb_data.is_null() {
        return Err(StorageError::Backup(
            "Windows DPAPI rejected the backup payload".into(),
        ));
    }
    let result = unsafe {
        std::slice::from_raw_parts(output_blob.pb_data, output_blob.cb_data as usize).to_vec()
    };
    unsafe { LocalFree(output_blob.pb_data.cast()) };
    Ok(result)
}

fn rollback_from_safety(
    database: &mut LocalDatabase,
    safety_path: &Path,
) -> Result<(), StorageError> {
    let schema = database.schema_version()?;
    let extracted = extract_database(safety_path, schema, &mut |_| {}, &mut || false)?;
    materialize_restored_index(&extracted, database.path(), &mut || false)?;
    let staged = stage_restored_journal(&extracted.path, database.path(), schema, &mut || false)?;
    atomic_swap_database(database, &staged.0, schema)
}

fn stage_restored_journal(
    source: &Path,
    journal_path: &Path,
    expected_schema: u32,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<StagedJournal, StorageError> {
    let path = temporary_sibling(journal_path, "restore-stage");
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    let staged = StagedJournal(path);
    let mut output = BufWriter::new(file);
    let mut input = BufReader::new(File::open(source)?);
    copy_with_cancel(&mut input, &mut output, cancelled)?;
    output.flush()?;
    output.get_ref().sync_all()?;
    drop(output);
    validate_sqlite(&staged.0, expected_schema)?;
    // Older backups at the same schema version may lack this additive table.
    // Repair only the validated staging image, never the source archive or live journal.
    {
        let connection = Connection::open(&staged.0)?;
        crate::model_rate_limit_estimates_store::install_schema(&connection)?;
        crate::benchmark_store::install_scenario_turn_schema(&connection)?;
        crate::device_hub_store::install_schema(&connection)?;
    }
    validate_sqlite(&staged.0, expected_schema)?;
    Ok(staged)
}

fn materialize_restored_index(
    extracted: &ExtractedDatabase,
    journal_path: &Path,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), StorageError> {
    let Some(index_path) = extracted.index_path.as_ref() else {
        return Ok(());
    };
    let file_name = format!("workspace-index-{}.db", uuid::Uuid::now_v7());
    let destination = journal_path.with_file_name(&file_name);
    {
        let index = Connection::open(index_path)?;
        if index.execute(
            "UPDATE workspace_index_metadata SET file_name=?1 WHERE version=1",
            [&file_name],
        )? != 1
        {
            return Err(StorageError::BackupFormat(
                "invalid workspace index identity".into(),
            ));
        }
    }
    {
        let journal = Connection::open(&extracted.path)?;
        if journal.execute(
            "UPDATE workspace_index_location SET file_name=?1 WHERE id=1",
            [&file_name],
        )? != 1
        {
            return Err(StorageError::BackupFormat(
                "invalid workspace index location".into(),
            ));
        }
    }
    validate_index_snapshot(&extracted.path, index_path)?;
    let mut created = false;
    let result = (|| {
        let mut input = BufReader::new(File::open(index_path)?);
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&destination)?;
        created = true;
        let mut output = BufWriter::new(file);
        let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
        loop {
            if cancelled() {
                return Err(StorageError::BackupCancelled);
            }
            let count = input.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            output.write_all(&buffer[..count])?;
        }
        output.flush()?;
        output.get_ref().sync_all()?;
        drop(output);
        let connection = Connection::open(&destination)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        Ok::<(), StorageError>(())
    })();
    if result.is_err() && created {
        let _ = fs::remove_file(&destination);
        remove_sqlite_sidecars(&destination);
    }
    result
}

fn report_progress(
    progress: &mut impl FnMut(BackupProgress),
    cancelled: &mut impl FnMut() -> bool,
    item: BackupProgress,
) -> Result<(), StorageError> {
    if cancelled() {
        return Err(StorageError::BackupCancelled);
    }
    progress(item);
    if cancelled() {
        return Err(StorageError::BackupCancelled);
    }
    Ok(())
}

fn read_manifest(path: &Path) -> Result<(BackupManifest, u64), StorageError> {
    let container_size = fs::metadata(path)?.len();
    if container_size > MAX_MULTI_DATABASE_BACKUP_BYTES {
        return Err(StorageError::BackupTooLarge(container_size));
    }
    let mut file = BufReader::new(File::open(path)?);
    let mut magic = vec![0_u8; MAGIC.len()];
    file.read_exact(&mut magic)?;
    if magic != MAGIC {
        return Err(StorageError::BackupFormat("invalid backup magic".into()));
    }
    let mut length = [0_u8; 4];
    file.read_exact(&mut length)?;
    let manifest_len = u32::from_le_bytes(length);
    if manifest_len > MAX_MANIFEST_BYTES {
        return Err(StorageError::BackupFormat("manifest is too large".into()));
    }
    let mut bytes = vec![0_u8; manifest_len as usize];
    file.read_exact(&mut bytes)?;
    let manifest: BackupManifest = serde_json::from_slice(&bytes)?;
    if manifest.format_version == BACKUP_FORMAT_VERSION && container_size > MAX_BACKUP_BYTES {
        return Err(StorageError::BackupTooLarge(container_size));
    }
    validate_manifest(&manifest)?;
    let expected_size = (MAGIC.len() as u64 + 4 + u64::from(manifest_len))
        .checked_add(manifest.database_size_bytes)
        .and_then(|size| size.checked_add(manifest.index_size_bytes.unwrap_or(0)))
        .ok_or_else(|| StorageError::BackupFormat("backup size overflow".into()))?;
    if expected_size != container_size {
        return Err(StorageError::BackupFormat(
            "backup size does not match manifest".into(),
        ));
    }
    Ok((manifest, container_size))
}

fn publish_container(path: &Path, destination: &Path) -> Result<(), StorageError> {
    let (manifest, _) = read_manifest(path)?;
    validate_manifest(&manifest)?;
    install_replacement_without_overwrite(path, destination)?;
    Ok(())
}

fn skip_container_header(file: &mut impl Read) -> Result<(), StorageError> {
    let mut magic = vec![0_u8; MAGIC.len()];
    file.read_exact(&mut magic)?;
    if magic != MAGIC {
        return Err(StorageError::BackupFormat("invalid backup magic".into()));
    }
    let mut length = [0_u8; 4];
    file.read_exact(&mut length)?;
    let manifest_len = u32::from_le_bytes(length);
    if manifest_len > MAX_MANIFEST_BYTES {
        return Err(StorageError::BackupFormat("manifest is too large".into()));
    }
    io::copy(&mut file.take(manifest_len as u64), &mut io::sink())?;
    Ok(())
}

fn write_container(
    destination: &Path,
    sqlite_path: &Path,
    index_path: Option<&Path>,
    manifest: &BackupManifest,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), StorageError> {
    let manifest_bytes = serde_json::to_vec(manifest)?;
    if manifest_bytes.len() > MAX_MANIFEST_BYTES as usize {
        return Err(StorageError::BackupFormat("manifest is too large".into()));
    }
    let mut output = BufWriter::new(File::create(destination)?);
    output.write_all(MAGIC)?;
    output.write_all(&(manifest_bytes.len() as u32).to_le_bytes())?;
    output.write_all(&manifest_bytes)?;
    let mut input = BufReader::new(File::open(sqlite_path)?);
    copy_with_cancel(&mut input, &mut output, cancelled)?;
    if let Some(path) = index_path {
        let mut input = BufReader::new(File::open(path)?);
        copy_with_cancel(&mut input, &mut output, cancelled)?;
    }
    output.flush()?;
    output.get_ref().sync_all()?;
    Ok(())
}

fn copy_with_cancel(
    input: &mut impl Read,
    output: &mut impl Write,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<(), StorageError> {
    let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
    loop {
        if cancelled() {
            return Err(StorageError::BackupCancelled);
        }
        let count = input.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        output.write_all(&buffer[..count])?;
    }
}

fn validate_sqlite(path: &Path, expected_schema: u32) -> Result<(), StorageError> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    validate_sqlite_connection(&connection, expected_schema)
}

fn validate_index_snapshot(journal_path: &Path, index_path: &Path) -> Result<(), StorageError> {
    let journal = Connection::open_with_flags(journal_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let expected: String = journal.query_row(
        "SELECT file_name FROM workspace_index_location WHERE id=1",
        [],
        |row| row.get(0),
    )?;
    // Both arguments are private snapshots: FTS5 validates its own shadow
    // structures through a control command that requires a writable connection.
    let index = Connection::open(index_path)?;
    let integrity: String = index.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    let valid: bool = index.query_row(
        "SELECT EXISTS(SELECT 1 FROM workspace_index_metadata WHERE version=1 AND file_name=?1)",
        [&expected],
        |row| row.get(0),
    )?;
    if integrity != "ok" || !valid {
        return Err(StorageError::BackupFormat(
            "workspace index snapshot is invalid".into(),
        ));
    }
    index.execute(
        "INSERT INTO workspace_chunks_fts(workspace_chunks_fts) VALUES('integrity-check')",
        [],
    )?;
    let broken_fk: bool = index.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
        [],
        |row| row.get(0),
    )?;
    if broken_fk {
        return Err(StorageError::BackupFormat(
            "workspace index has invalid references".into(),
        ));
    }
    Ok(())
}

fn validate_sqlite_connection(
    connection: &Connection,
    expected_schema: u32,
) -> Result<(), StorageError> {
    let integrity: String = connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(StorageError::BackupFormat(format!(
            "SQLite integrity check failed: {integrity}"
        )));
    }
    let schema: u32 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if schema != expected_schema {
        return Err(StorageError::BackupSchemaMismatch {
            expected: expected_schema,
            actual: schema,
        });
    }
    Ok(())
}

fn validate_manifest(manifest: &BackupManifest) -> Result<(), StorageError> {
    if manifest.format_version != BACKUP_FORMAT_VERSION
        && manifest.format_version != MULTI_DATABASE_BACKUP_FORMAT_VERSION
    {
        return Err(StorageError::BackupFormat(format!(
            "unsupported backup format version {}",
            manifest.format_version
        )));
    }
    let limit = if manifest.format_version == BACKUP_FORMAT_VERSION {
        MAX_BACKUP_BYTES
    } else {
        MAX_MULTI_DATABASE_BACKUP_BYTES
    };
    if manifest.database_size_bytes == 0 || manifest.database_size_bytes > limit {
        return Err(StorageError::BackupTooLarge(manifest.database_size_bytes));
    }
    if manifest.format_version == MULTI_DATABASE_BACKUP_FORMAT_VERSION {
        let id = manifest
            .backup_id
            .as_deref()
            .ok_or_else(|| StorageError::BackupFormat("missing backup identity".into()))?;
        uuid::Uuid::parse_str(id)
            .map_err(|_| StorageError::BackupFormat("invalid backup identity".into()))?;
        let size = manifest
            .index_size_bytes
            .ok_or_else(|| StorageError::BackupFormat("missing workspace index payload".into()))?;
        let checksum = manifest
            .index_checksum_sha256
            .as_deref()
            .ok_or_else(|| StorageError::BackupFormat("missing workspace index checksum".into()))?;
        if size == 0
            || manifest
                .database_size_bytes
                .checked_add(size)
                .is_none_or(|total| total > limit)
            || checksum.len() != 64
            || !checksum.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(StorageError::BackupFormat(
                "invalid workspace index metadata".into(),
            ));
        }
    } else if manifest.backup_id.is_some()
        || manifest.index_size_bytes.is_some()
        || manifest.index_checksum_sha256.is_some()
    {
        return Err(StorageError::BackupFormat(
            "unexpected index metadata in legacy backup".into(),
        ));
    }
    if manifest.checksum_sha256.len() != 64
        || !manifest
            .checksum_sha256
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(StorageError::BackupFormat(
            "invalid checksum metadata".into(),
        ));
    }
    Ok(())
}

fn object_summary(connection: &Connection) -> Result<Vec<BackupObjectSummary>, StorageError> {
    let mut statement = connection.prepare(
        "SELECT type, COUNT(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' GROUP BY type ORDER BY type",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(BackupObjectSummary {
            object_type: row.get(0)?,
            count: row.get::<_, i64>(1)?.max(0) as u64,
        })
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn checkpoint(connection: &Connection) -> Result<(), StorageError> {
    let (busy, _, _): (i64, i64, i64) =
        connection.query_row("PRAGMA main.wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
    if busy != 0 {
        return Err(StorageError::Backup("database checkpoint is busy".into()));
    }
    Ok(())
}

fn sha256_file(path: &Path, cancelled: &mut impl FnMut() -> bool) -> Result<String, StorageError> {
    let mut input = BufReader::new(File::open(path)?);
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
    loop {
        if cancelled() {
            return Err(StorageError::BackupCancelled);
        }
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex_digest(hasher.finalize()))
}

fn hex_digest(digest: impl AsRef<[u8]>) -> String {
    digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn progress_event(
    phase: BackupProgressPhase,
    completed: u64,
    total: Option<u64>,
    message: &str,
) -> BackupProgress {
    BackupProgress {
        phase,
        completed,
        total,
        message: message.into(),
    }
}

fn reject_existing_destination(path: &Path) -> Result<(), StorageError> {
    if path.exists() {
        return Err(StorageError::BackupDestinationExists(file_name(path)));
    }
    Ok(())
}

fn ensure_parent(path: &Path) -> Result<(), StorageError> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

fn temporary_sibling(path: &Path, suffix: &str) -> PathBuf {
    let name = format!(".{}.{}.partial", file_name(path), uuid::Uuid::now_v7());
    path.with_file_name(format!("{name}.{suffix}"))
}

fn remove_sqlite_sidecars(path: &Path) {
    for suffix in ["-wal", "-shm"] {
        let _ = fs::remove_file(PathBuf::from(format!("{}{}", path.display(), suffix)));
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
        .unwrap_or_else(|| "database-backup".into())
}

fn bounded_text(value: &str) -> String {
    value.trim().chars().take(128).collect()
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

#[cfg(test)]
#[path = "backup_tests.rs"]
mod tests;
