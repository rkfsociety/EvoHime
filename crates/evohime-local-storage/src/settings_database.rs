//! Core-owned settings database kept separate from the event journal.

use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use rusqlite::{backup::Backup, backup::StepResult, Connection};

use crate::{
    image_generation_store::ImageGenerationStore,
    schema_driven_agent_configuration_store as configurations, LocalDatabase, StorageError,
};

const SETTINGS_DATABASE_SCHEMA_VERSION: u32 = 1;

/// SQLite database for configuration snapshots and user-selected model settings.
pub struct SettingsDatabase {
    path: PathBuf,
    connection: Connection,
}

impl SettingsDatabase {
    /// Opens the settings database, installing its small schema when needed.
    ///
    /// Existing settings databases are backed up through SQLite's online
    /// backup API before a schema version change.
    ///
    /// # Errors
    ///
    /// Returns a storage error if the database cannot be opened, migrated, or
    /// is newer than this build.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            fs::create_dir_all(parent)?;
        }

        let existed = path.is_file();
        let mut connection = Connection::open(&path)?;
        connection.pragma_update(None, "foreign_keys", true)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        let current_version =
            connection.query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))?;
        if current_version > SETTINGS_DATABASE_SCHEMA_VERSION {
            return Err(StorageError::UnsupportedSchema(current_version));
        }
        if current_version < SETTINGS_DATABASE_SCHEMA_VERSION && existed {
            backup_database(&connection, &path.with_extension("db.bak"))?;
        }
        let transaction = connection.transaction()?;
        configurations::install_schema(&transaction)?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS image_generation_settings (
                singleton_id INTEGER PRIMARY KEY CHECK(singleton_id = 1),
                route_id TEXT NOT NULL,
                model_id TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS local_assistant_hive_lifecycle_receipts (
                connection_id TEXT NOT NULL,
                operation_id TEXT NOT NULL,
                fingerprint TEXT NOT NULL,
                project_id TEXT NOT NULL,
                binding_digest TEXT NOT NULL,
                action TEXT NOT NULL CHECK(action IN ('pause', 'resume')),
                grant_revision INTEGER NOT NULL,
                expires_at_ms INTEGER NOT NULL,
                settings_revision INTEGER NOT NULL,
                observed_at_ms INTEGER NOT NULL,
                PRIMARY KEY(connection_id, operation_id)
             );",
        )?;
        // A separate additive receipt table survives app restarts without
        // making a prior settings database unreadable by rollback builds.
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS local_assistant_update_operations (
                connection_id TEXT NOT NULL,
                operation_id TEXT NOT NULL,
                fingerprint TEXT NOT NULL,
                grant_revision INTEGER NOT NULL,
                expires_at_ms INTEGER NOT NULL,
                action TEXT NOT NULL CHECK(action IN ('status', 'check')),
                state TEXT NOT NULL CHECK(state IN ('queued', 'running', 'completed', 'failed', 'unknown')),
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                shell_client_id TEXT,
                result_json BLOB,
                PRIMARY KEY(connection_id, operation_id)
             );",
        )?;
        if current_version < SETTINGS_DATABASE_SCHEMA_VERSION {
            transaction.execute_batch("PRAGMA user_version = 1;")?;
        }
        transaction.commit()?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        Ok(Self { path, connection })
    }

    /// Returns the path of this settings database.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Exposes the connection for Core-owned configuration stores.
    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Synchronizes the separate database with legacy settings in `events.db`.
    ///
    /// The settings database is authoritative when revisions match. A higher
    /// legacy revision is imported to support application rollback; otherwise
    /// the legacy copy is refreshed so existing database backups stay useful.
    ///
    /// # Errors
    ///
    /// Returns a storage error if either database cannot be read or updated.
    pub fn synchronize_legacy(&self, legacy: &LocalDatabase) -> Result<(), StorageError> {
        self.synchronize_schema_configurations(legacy)?;
        self.synchronize_image_generation_settings(legacy)
    }

    fn synchronize_schema_configurations(
        &self,
        legacy: &LocalDatabase,
    ) -> Result<(), StorageError> {
        let legacy_rows = configurations::list_all(legacy.connection())?;
        let settings_connection = &self.connection;
        let legacy_connection = legacy.connection();

        for (scope, schema, snapshot, revision, updated_at_ms) in legacy_rows {
            let current = configurations::load_record(settings_connection, &scope)?;
            if current
                .as_ref()
                .is_none_or(|(_, _, _, current_revision, _)| *current_revision < revision)
            {
                let expected = current
                    .as_ref()
                    .map(|(_, _, _, current_revision, _)| *current_revision)
                    .unwrap_or(0);
                if !configurations::save(
                    settings_connection,
                    &scope,
                    &schema,
                    &snapshot,
                    revision,
                    updated_at_ms,
                    expected,
                )? {
                    return Err(StorageError::InvalidInput(format!(
                        "settings migration revision conflict for scope {scope}"
                    )));
                }
            }
        }

        for (scope, schema, snapshot, revision, updated_at_ms) in
            configurations::list_all(settings_connection)?
        {
            let current = configurations::load_record(legacy_connection, &scope)?;
            let already_mirrored = current.as_ref().is_some_and(
                |(_, current_schema, current_snapshot, current_revision, _)| {
                    *current_revision == revision
                        && *current_schema == schema
                        && *current_snapshot == snapshot
                },
            );
            if !already_mirrored {
                let expected = current
                    .as_ref()
                    .map(|(_, _, _, current_revision, _)| *current_revision)
                    .unwrap_or(0);
                if !configurations::save(
                    legacy_connection,
                    &scope,
                    &schema,
                    &snapshot,
                    revision,
                    updated_at_ms,
                    expected,
                )? {
                    return Err(StorageError::InvalidInput(format!(
                        "legacy settings mirror revision conflict for scope {scope}"
                    )));
                }
            }
        }
        Ok(())
    }

    fn synchronize_image_generation_settings(
        &self,
        legacy: &LocalDatabase,
    ) -> Result<(), StorageError> {
        let legacy_connection = legacy.connection();
        let settings_store = ImageGenerationStore::new(&self.connection);
        let legacy_store = ImageGenerationStore::new(legacy_connection);
        let settings_value = settings_store.get_settings()?;
        let legacy_value = legacy_store.get_settings()?;

        match (settings_value, legacy_value) {
            (None, Some(value)) => settings_store.save_settings(&value)?,
            (Some(value), Some(legacy_value))
                if legacy_value.updated_at_ms > value.updated_at_ms =>
            {
                settings_store.save_settings(&legacy_value)?;
            }
            (Some(value), Some(legacy_value)) if value != legacy_value => {
                legacy_store.save_settings(&value)?;
            }
            (Some(_), None) => {
                if let Some(value) = settings_store.get_settings()? {
                    legacy_store.save_settings(&value)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn backup_database(source: &Connection, destination: &Path) -> Result<(), StorageError> {
    let mut backup_connection = Connection::open(destination)?;
    let backup = Backup::new(source, &mut backup_connection)?;
    let mut busy_steps = 0usize;
    for _ in 0..10_000 {
        match backup.step(32)? {
            StepResult::Done => return Ok(()),
            StepResult::More => busy_steps = 0,
            StepResult::Busy | StepResult::Locked => {
                busy_steps += 1;
                if busy_steps > 100 {
                    return Err(StorageError::Backup(
                        "settings database backup remained busy".into(),
                    ));
                }
                thread::sleep(Duration::from_millis(2));
            }
            _ => thread::sleep(Duration::from_millis(2)),
        }
    }
    Err(StorageError::Backup(
        "settings database backup exceeded the bounded step limit".into(),
    ))
}

#[cfg(test)]
mod tests {
    use crate::image_generation_store::ImageGenerationSettings;

    use super::*;

    #[test]
    fn existing_settings_are_copied_out_of_the_event_database() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let event_path = directory.path().join("events.db");
        let settings_path = directory.path().join("settings.db");
        let legacy = LocalDatabase::open(&event_path).expect("legacy event database");
        let legacy_settings = legacy.connection();
        let hive_snapshot = br#"{"schema_version":3,"proactive_evolution_enabled":true}"#;
        assert!(configurations::save(
            legacy_settings,
            "hive",
            br#"{"type":"object"}"#,
            hive_snapshot,
            7,
            100,
            0,
        )
        .expect("legacy Hive settings"));
        let image_settings = ImageGenerationSettings {
            route_id: "rout".to_owned(),
            model_id: "image-model".to_owned(),
            updated_at_ms: 101,
        };
        ImageGenerationStore::new(legacy_settings)
            .save_settings(&image_settings)
            .expect("legacy image settings");

        let settings = SettingsDatabase::open(&settings_path).expect("settings database");
        settings
            .synchronize_legacy(&legacy)
            .expect("migrate legacy settings");

        let stored_hive = configurations::load(settings.connection(), "hive")
            .expect("read settings database")
            .expect("Hive settings exist");
        assert_eq!(stored_hive.1.as_slice(), hive_snapshot.as_slice());
        assert_eq!(stored_hive.2, 7);
        assert_eq!(
            ImageGenerationStore::new(settings.connection())
                .get_settings()
                .expect("read image settings"),
            Some(image_settings)
        );

        legacy
            .connection()
            .execute("DELETE FROM events", [])
            .expect("clear event history");
        assert!(configurations::load(settings.connection(), "hive")
            .expect("settings survive log cleanup")
            .is_some());
        assert_eq!(
            settings
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='events'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .expect("inspect settings database"),
            0
        );
    }
}
