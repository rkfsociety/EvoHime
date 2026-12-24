use super::*;
use crate::LocalDatabase;
use std::path::PathBuf;

fn paths(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!(
        "evohime-backup-{name}-{}-{}",
        std::process::id(),
        now_unix_ms()
    ));
    (
        root.join("events.db"),
        root.join("backup.evohime"),
        root.join("pre-restore.evohime"),
    )
}

fn cleanup(paths: &(PathBuf, PathBuf, PathBuf)) {
    if let Some(root) = paths.0.parent() {
        let _ = fs::remove_dir_all(root);
    }
}

#[test]
fn oversized_backup_is_not_published() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let payload = directory.path().join("payload");
    let staged = directory.path().join("staged");
    let destination = directory.path().join("backup.evohime");
    fs::write(&payload, b"payload").expect("payload writes");
    let manifest = BackupManifest {
        format_version: BACKUP_FORMAT_VERSION,
        app_version: "test".into(),
        schema_version: crate::SCHEMA_VERSION,
        created_at_unix_ms: 0,
        database_size_bytes: MAX_BACKUP_BYTES + 1,
        checksum_sha256: "0".repeat(64),
        objects: Vec::new(),
        source_name: "events.db".into(),
        backup_id: None,
        index_size_bytes: None,
        index_checksum_sha256: None,
    };
    write_container(&staged, &payload, None, &manifest, &mut || false)
        .expect("staged container writes");
    assert!(matches!(
        publish_container(&staged, &destination),
        Err(StorageError::BackupTooLarge(_))
    ));
    assert!(!destination.exists());
    assert!(staged.exists());
}

#[test]
fn publishing_never_overwrites_a_newly_existing_destination() {
    let paths = paths("publish-race");
    let database = LocalDatabase::open(&paths.0).expect("database opens");
    database
        .create_backup(&paths.1, "test", |_| {})
        .expect("backup created");
    fs::write(&paths.2, b"existing data").expect("destination created");
    assert!(publish_container(&paths.1, &paths.2).is_err());
    assert_eq!(
        fs::read(&paths.2).expect("destination reads"),
        b"existing data"
    );
    cleanup(&paths);
}

#[test]
fn chunked_backup_rejects_wrong_identity_and_reordered_chunks() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let source = directory.path().join("source");
    let protected = directory.path().join("protected");
    let restored = directory.path().join("restored");
    fs::write(&source, vec![7_u8; PROTECTION_CHUNK_BYTES + 32]).expect("source writes");
    let id = uuid::Uuid::now_v7();
    protect_file_chunked(&source, &protected, id, 0, &mut || false).expect("protection succeeds");
    assert!(
        unprotect_file_chunked(&protected, &restored, uuid::Uuid::now_v7(), 0, &mut || {
            false
        })
        .is_err()
    );
    let bytes = fs::read(&protected).expect("protected payload reads");
    let first_len = u32::from_le_bytes(bytes[..4].try_into().expect("length")) as usize + 4;
    let mut reordered = bytes[first_len..].to_vec();
    reordered.extend_from_slice(&bytes[..first_len]);
    fs::write(&protected, reordered).expect("reordered payload writes");
    assert!(unprotect_file_chunked(&protected, &restored, id, 0, &mut || false).is_err());
}

#[test]
fn corrupt_separate_index_backup_does_not_replace_journal() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("events.db");
    let backup = directory.path().join("backup.evohime");
    let safety = directory.path().join("safety.evohime");
    let mut database = LocalDatabase::open(&path).expect("database opens");
    database
        .append_event("task", "example", b"kept")
        .expect("event stored");
    database
        .separate_workspace_index()
        .expect("index separates");
    database
        .create_backup(&backup, "test", |_| {})
        .expect("backup created");
    let mut bytes = fs::read(&backup).expect("backup reads");
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    fs::write(&backup, bytes).expect("backup damaged");
    assert!(database
        .restore_backup(&backup, &safety, "test", |_| {})
        .is_err());
    assert!(!safety.exists());
    assert_eq!(
        database.latest_event_sequence().expect("journal readable"),
        1
    );
}

#[test]
fn startup_recovers_journal_interrupted_between_swap_renames() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("events.db");
    let database = LocalDatabase::open(&path).expect("database opens");
    database
        .append_event("task", "example", b"kept")
        .expect("event stored");
    drop(database);
    fs::write(restore_marker_path(&path), b"EVOHIME_RESTORE_SWAP_V1\n").expect("marker writes");
    fs::rename(&path, restore_swap_path(&path)).expect("simulate interrupted rename");
    let recovered = LocalDatabase::open(&path).expect("journal recovers");
    assert_eq!(
        recovered.latest_event_sequence().expect("events readable"),
        1
    );
    assert!(!restore_marker_path(&path).exists());
}

#[test]
fn startup_preserves_old_journal_after_interrupted_cleanup() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("events.db");
    drop(LocalDatabase::open(&path).expect("database opens"));
    fs::copy(&path, restore_swap_path(&path)).expect("old journal retained");
    fs::write(restore_marker_path(&path), b"EVOHIME_RESTORE_SWAP_V1\n").expect("marker writes");
    let _database = LocalDatabase::open(&path).expect("journal recovers");
    assert!(!restore_marker_path(&path).exists());
    assert!(fs::read_dir(directory.path())
        .expect("directory reads")
        .filter_map(Result::ok)
        .any(|entry| entry.file_name().to_string_lossy().contains(".recovered-")));
}

#[test]
fn startup_does_not_interfere_with_active_restore() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("events.db");
    drop(LocalDatabase::open(&path).expect("database opens"));
    let marker_path = restore_marker_path(&path);
    fs::write(&marker_path, b"EVOHIME_RESTORE_SWAP_V1\n").expect("marker writes");
    let marker = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&marker_path)
        .expect("marker opens");
    marker.try_lock().expect("restore owns marker");
    assert!(LocalDatabase::open(&path).is_err());
    assert!(marker_path.exists());
    drop(marker);
    LocalDatabase::open(&path).expect("startup resumes after restore");
}

#[test]
fn backup_rotation_drops_only_expired_evohime_containers() {
    let paths = paths("retention");
    let database = LocalDatabase::open(&paths.0).expect("database opens");
    database
        .create_backup(&paths.1, "1.0.0", |_| {})
        .expect("backup writes");
    let directory = paths.1.parent().expect("backup directory").to_path_buf();

    // A foreign file in the same directory is never ours to delete.
    let foreign = directory.join("notes.txt");
    fs::write(&foreign, b"user data").expect("foreign file writes");

    let created = LocalDatabase::preview_backup(&paths.1)
        .expect("preview reads")
        .created_at_unix_ms;
    let retention_ms = 7 * 24 * 60 * 60 * 1000;

    // Inside the retention window nothing is removed.
    assert!(LocalDatabase::purge_expired_backups(
        &directory,
        retention_ms,
        created + retention_ms - 1
    )
    .expect("sweep runs")
    .is_empty());
    assert!(paths.1.exists());

    // Once the container ages past the window it is rotated out.
    let removed =
        LocalDatabase::purge_expired_backups(&directory, retention_ms, created + retention_ms + 1)
            .expect("sweep runs");
    assert_eq!(removed, vec!["backup.evohime".to_owned()]);
    assert!(!paths.1.exists());
    assert!(foreign.exists(), "unrelated files must survive rotation");

    // A missing directory is not an error: there is nothing to rotate.
    assert!(
        LocalDatabase::purge_expired_backups(directory.join("absent"), retention_ms, 0)
            .expect("missing directory is fine")
            .is_empty()
    );
    cleanup(&paths);
}

#[test]
fn preview_reads_safe_manifest_without_database_rows() {
    let paths = paths("preview");
    let database = LocalDatabase::open(&paths.0).expect("database opens");
    database
        .connection()
        .execute("CREATE TABLE marker(value TEXT NOT NULL)", [])
        .expect("marker creates");
    database
        .connection()
        .execute("INSERT INTO marker VALUES ('not in preview')", [])
        .expect("marker writes");
    database
        .create_backup(&paths.1, "core-test", |_| {})
        .expect("backup creates");
    drop(database);

    let preview = LocalDatabase::preview_backup(&paths.1).expect("preview reads");
    assert_eq!(preview.format_version, BACKUP_FORMAT_VERSION);
    assert_eq!(preview.schema_version, crate::SCHEMA_VERSION);
    assert_eq!(preview.app_version, "core-test");
    assert_eq!(preview.source_name, "events.db");
    let serialized = serde_json::to_string(&preview).expect("preview serializes");
    assert!(!serialized.contains("not in preview"));
    assert_eq!(preview.checksum_sha256.len(), 64);
    cleanup(&paths);
}

#[test]
fn cancellation_does_not_publish_partial_backup() {
    let paths = paths("cancel");
    let database = LocalDatabase::open(&paths.0).expect("database opens");
    let error = database
        .create_backup_with_cancel(&paths.1, "core-test", |_| {}, || true)
        .expect_err("backup must be cancelled");
    assert!(matches!(error, StorageError::BackupCancelled));
    assert!(!paths.1.exists());
    let partials = fs::read_dir(paths.1.parent().expect("parent"))
        .expect("parent reads")
        .filter_map(Result::ok)
        .any(|entry| entry.file_name().to_string_lossy().contains("partial"));
    assert!(!partials);
    cleanup(&paths);
}

#[test]
fn checksum_failure_leaves_working_database_untouched() {
    let paths = paths("checksum");
    let database = LocalDatabase::open(&paths.0).expect("database opens");
    database
        .connection()
        .execute("CREATE TABLE marker(value TEXT NOT NULL)", [])
        .expect("marker creates");
    database
        .connection()
        .execute("INSERT INTO marker VALUES ('before')", [])
        .expect("marker writes");
    database
        .create_backup(&paths.1, "core-test", |_| {})
        .expect("backup creates");
    drop(database);
    let mut bytes = fs::read(&paths.1).expect("backup reads");
    let index = bytes.len() - 1;
    bytes[index] ^= 0x40;
    fs::write(&paths.1, bytes).expect("tampered backup writes");

    let mut database = LocalDatabase::open(&paths.0).expect("database reopens");
    let error = database
        .restore_backup(&paths.1, &paths.2, "core-test", |_| {})
        .expect_err("tampered backup rejects");
    assert!(matches!(error, StorageError::BackupChecksumMismatch { .. }));
    let marker: String = database
        .connection()
        .query_row("SELECT value FROM marker", [], |row| row.get(0))
        .expect("marker survives");
    assert_eq!(marker, "before");
    assert!(!paths.2.exists());
    cleanup(&paths);
}

#[test]
fn restore_repairs_older_same_version_estimate_schema_before_live_swap() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("events.db");
    let backup = directory.path().join("old.evohime");
    let safety = directory.path().join("safety.evohime");
    let mut database = LocalDatabase::open(&path).expect("open database");
    database
        .append_event("task", "example", b"before backup")
        .expect("event");
    database
        .connection()
        .execute_batch("DROP TABLE model_rate_limit_estimates;")
        .expect("simulate older backup");
    database
        .create_backup(&backup, "old", |_| {})
        .expect("backup created");
    let original = fs::read(&backup).expect("original backup");
    crate::model_rate_limit_estimates_store::install_schema(database.connection())
        .expect("current database");
    database
        .append_event("task", "example", b"after backup")
        .expect("second event");
    database
        .restore_backup(&backup, &safety, "new", |_| {})
        .expect("restore old archive");
    assert_eq!(
        database.latest_event_sequence().expect("restored journal"),
        1
    );
    assert_eq!(
        database.schema_version().expect("version"),
        crate::SCHEMA_VERSION
    );
    assert!(safety.exists());
    assert_eq!(fs::read(&backup).expect("unchanged archive"), original);
    let estimates = crate::model_rate_limit_estimates_store::load_estimates(
        database.connection(),
        "profile",
        "model",
        "chat",
    )
    .expect("restored table ready");
    assert!(estimates.is_empty());
}

#[test]
fn same_version_backup_without_scenario_turns_is_repaired_on_staging() {
    use crate::domains::evaluation::{
        begin_scenario_turn, latest_scenario_turn, save_run, ScenarioTurnKey,
    };
    let paths = paths("scenario-turn-restore");
    let mut database = LocalDatabase::open(&paths.0).expect("database opens");
    let hash = "a".repeat(64);
    let key = ScenarioTurnKey {
        run_id: "r",
        attempt_id: "a",
        position: 1,
        snapshot_hash: &hash,
        turn_hash: &hash,
        input_hash: &hash,
    };
    assert!(save_run(database.connection(), "r", "s", "v1", "{}", "running", 1).unwrap());
    database
        .connection()
        .execute_batch("DROP TABLE benchmark_scenario_turns;")
        .unwrap();
    database.create_backup(&paths.1, "old", |_| {}).unwrap();
    let original = fs::read(&paths.1).unwrap();
    database
        .restore_backup(&paths.1, &paths.2, "new", |_| {})
        .unwrap();
    assert_eq!(fs::read(&paths.1).unwrap(), original);
    assert!(latest_scenario_turn(database.connection(), "r", "a", &hash)
        .unwrap()
        .is_none());
    assert!(begin_scenario_turn(database.connection(), key).unwrap());
    assert!(!begin_scenario_turn(database.connection(), key).unwrap());
    drop(database);
    cleanup(&paths);
}

#[test]
fn old_scenario_turn_column_is_added_on_restore_without_losing_checkpoint() {
    use crate::domains::evaluation::{latest_scenario_turn, save_run};
    let paths = paths("scenario-proof-restore");
    let mut database = LocalDatabase::open(&paths.0).unwrap();
    let hash = "a".repeat(64);
    assert!(save_run(database.connection(), "r", "s", "v1", "{}", "running", 1).unwrap());
    database
        .connection()
        .execute_batch(
            "DROP TABLE benchmark_scenario_turns;
         CREATE TABLE benchmark_scenario_turns(
            run_id TEXT NOT NULL, attempt_id TEXT NOT NULL, position INTEGER NOT NULL,
            snapshot_hash TEXT NOT NULL, turn_hash TEXT NOT NULL, input_hash TEXT NOT NULL,
            transition_hash TEXT, trace_hash TEXT, next_turn_hash TEXT,
            PRIMARY KEY(run_id,attempt_id,position));",
        )
        .unwrap();
    database
        .connection()
        .execute(
            "INSERT INTO benchmark_scenario_turns VALUES ('r','a',1,?1,?1,?1,?1,?1,NULL)",
            [&hash],
        )
        .unwrap();
    database.create_backup(&paths.1, "old", |_| {}).unwrap();
    let original = fs::read(&paths.1).unwrap();
    database
        .restore_backup(&paths.1, &paths.2, "new", |_| {})
        .unwrap();
    let restored = latest_scenario_turn(database.connection(), "r", "a", &hash)
        .unwrap()
        .unwrap();
    assert_eq!(restored.transition_hash.as_deref(), Some(hash.as_str()));
    assert!(restored.evidence_json.is_none());
    assert_eq!(fs::read(&paths.1).unwrap(), original);
    drop(database);
    cleanup(&paths);
}

#[test]
fn restore_creates_safety_backup_and_replaces_database_state() {
    let paths = paths("restore");
    let mut database = LocalDatabase::open(&paths.0).expect("database opens");
    database
        .connection()
        .execute("CREATE TABLE marker(value TEXT NOT NULL)", [])
        .expect("marker creates");
    database
        .connection()
        .execute("INSERT INTO marker VALUES ('before')", [])
        .expect("marker writes");
    database
        .create_backup(&paths.1, "core-test", |_| {})
        .expect("backup creates");
    database
        .connection()
        .execute("UPDATE marker SET value = 'after'", [])
        .expect("marker changes");

    let result = database
        .restore_backup(&paths.1, &paths.2, "core-test", |_| {})
        .expect("restore succeeds");
    assert_eq!(result.safety_backup_name, "pre-restore.evohime");
    assert!(paths.2.exists());
    let marker: String = database
        .connection()
        .query_row("SELECT value FROM marker", [], |row| row.get(0))
        .expect("restored marker reads");
    assert_eq!(marker, "before");
    cleanup(&paths);
}
