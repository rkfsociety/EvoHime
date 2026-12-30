use rusqlite::OptionalExtension;

use crate::{LocalDatabase, ProjectPolicyRecord, ProjectRecord, StorageError};

impl LocalDatabase {
    /// Creates or updates a project identified by `id` and returns its stored record.
    pub fn create_project(
        &self,
        id: &str,
        title: &str,
        workspace_path: &str,
        source_ref: Option<&str>,
    ) -> Result<ProjectRecord, StorageError> {
        if id.starts_with("shell-project-") {
            return Err(StorageError::InvalidInput(
                "reserved shell project id".into(),
            ));
        }
        self.connection.execute(
            "INSERT INTO projects(id, title, workspace_path, source_ref) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET title = excluded.title,
             workspace_path = excluded.workspace_path, source_ref = excluded.source_ref",
            rusqlite::params![id, title, workspace_path, source_ref],
        )?;
        self.get_project(id)?
            .ok_or_else(|| rusqlite::Error::QueryReturnedNoRows.into())
    }

    /// Registers a native-picker project without changing its workspace identity.
    ///
    /// The reserved namespace is inaccessible to generic project upserts.
    /// The caller must validate the authenticated Shell request and canonical
    /// directory fingerprint before invoking this storage operation. An exact
    /// replay is harmless; a rename requires the observed project version.
    ///
    /// # Errors
    /// Rejects conflicting identity, stale version, duplicate legacy project,
    /// or any failed SQLite operation.
    pub fn register_shell_project(
        &self,
        id: &str,
        title: &str,
        workspace_path: &str,
        directory_fingerprint: &str,
        expected_version: i64,
    ) -> Result<ProjectRecord, StorageError> {
        if !id.starts_with("shell-project-")
            || !directory_fingerprint.starts_with("shell-native-directory:v1:")
            || expected_version < 0
        {
            return Err(StorageError::InvalidInput(
                "invalid shell project identity".into(),
            ));
        }
        if let Some(record) = self.get_project(id)? {
            if record.workspace_path != workspace_path
                || record.source_ref.as_deref() != Some(directory_fingerprint)
            {
                return Err(StorageError::InvalidInput(
                    "shell project directory changed".into(),
                ));
            }
            if record.title == title {
                return Ok(record);
            }
            if record.version != expected_version {
                return Err(StorageError::VersionConflict {
                    entity: "shell_project",
                    id: id.into(),
                    expected: expected_version,
                    current: record.version,
                });
            }
            let changed = self.connection.execute(
                "UPDATE projects SET title=?2, version=version+1 WHERE id=?1 AND version=?3 AND workspace_path=?4 AND source_ref=?5",
                rusqlite::params![id, title, expected_version, workspace_path, directory_fingerprint],
            )?;
            if changed != 1 {
                return Err(StorageError::InvalidInput(
                    "shell project changed concurrently".into(),
                ));
            }
        } else {
            if expected_version != 0 {
                return Err(StorageError::InvalidInput(
                    "stale shell project create".into(),
                ));
            }
            self.create_shell_project_idempotent(id, title, workspace_path, directory_fingerprint)?;
        }
        self.get_project(id)?
            .ok_or_else(|| rusqlite::Error::QueryReturnedNoRows.into())
    }

    /// Creates a native Shell project once, or returns the identical record on
    /// an exact replay. The caller must validate the authenticated owner
    /// confirmation and canonical directory fingerprint before calling this.
    /// This operation never renames, repoints, or overwrites a legacy project.
    ///
    /// # Errors
    /// Returns an input error when the ID or workspace is already bound to a
    /// different project, the supplied identity is malformed, or storage fails.
    pub fn create_shell_project_idempotent(
        &self,
        id: &str,
        title: &str,
        workspace_path: &str,
        directory_fingerprint: &str,
    ) -> Result<ProjectRecord, StorageError> {
        let project_prefix = "shell-project-";
        let Some(project_digest) = id.strip_prefix(project_prefix) else {
            return Err(StorageError::InvalidInput(
                "invalid shell project identity".into(),
            ));
        };
        if !id.starts_with("shell-project-")
            || project_digest.len() != 64
            || !project_digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
            || title.is_empty()
            || title.chars().count() > 120
            || title.trim() != title
            || title.chars().any(char::is_control)
            || workspace_path.is_empty()
            || workspace_path.len() > 1024
            || workspace_path.chars().any(char::is_control)
            || !std::path::Path::new(workspace_path).is_absolute()
            || id
                != format!(
                    "shell-project-{}",
                    crate::device_hub_store::sha256_hex(
                        workspace_path.to_lowercase().replace('\\', "/").as_bytes()
                    )
                )
            || !directory_fingerprint.starts_with("shell-native-directory:v1:")
            || directory_fingerprint.len() != "shell-native-directory:v1:".len() + 64
            || !directory_fingerprint["shell-native-directory:v1:".len()..]
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return Err(StorageError::InvalidInput(
                "invalid shell project identity".into(),
            ));
        }
        self.connection.execute(
            "INSERT INTO projects(id,title,workspace_path,source_ref)
             SELECT ?1,?2,?3,?4 WHERE NOT EXISTS (
                 SELECT 1 FROM projects WHERE workspace_path=?3 OR id=?1
             ) ON CONFLICT(id) DO NOTHING",
            rusqlite::params![id, title, workspace_path, directory_fingerprint],
        )?;
        let Some(record) = self.get_project(id)? else {
            return Err(StorageError::InvalidInput(
                "workspace already registered".into(),
            ));
        };
        if record.title != title
            || record.workspace_path != workspace_path
            || record.source_ref.as_deref() != Some(directory_fingerprint)
        {
            return Err(StorageError::InvalidInput(
                "shell project identity conflict".into(),
            ));
        }
        Ok(record)
    }

    /// Loads a project by ID, returning `None` when it is absent.
    pub fn get_project(&self, id: &str) -> Result<Option<ProjectRecord>, StorageError> {
        let mut statement = self.connection.prepare(
            "SELECT id, title, workspace_path, source_ref, version FROM projects WHERE id = ?1",
        )?;
        Ok(statement
            .query_row([id], |row| {
                Ok(ProjectRecord {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    workspace_path: row.get(2)?,
                    source_ref: row.get(3)?,
                    version: row.get(4)?,
                })
            })
            .optional()?)
    }

    /// Finds the project whose workspace path exactly matches `workspace_path`.
    pub fn get_project_by_workspace_path(
        &self,
        workspace_path: &str,
    ) -> Result<Option<ProjectRecord>, StorageError> {
        let mut statement = self.connection.prepare(
            "SELECT id, title, workspace_path, source_ref, version FROM projects WHERE workspace_path = ?1 LIMIT 1",
        )?;
        Ok(statement
            .query_row([workspace_path], |row| {
                Ok(ProjectRecord {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    workspace_path: row.get(2)?,
                    source_ref: row.get(3)?,
                    version: row.get(4)?,
                })
            })
            .optional()?)
    }

    /// Loads the versioned policy for a project, if one has been stored.
    pub fn get_project_policy(
        &self,
        project_id: &str,
    ) -> Result<Option<ProjectPolicyRecord>, StorageError> {
        Ok(self
            .connection
            .query_row(
                "SELECT project_id, policy_json, version, updated_at FROM project_policies WHERE project_id = ?1",
                [project_id],
                |row| {
                    Ok(ProjectPolicyRecord {
                        project_id: row.get(0)?,
                        policy_json: row.get(1)?,
                        version: row.get(2)?,
                        updated_at: row.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// Creates or updates a project policy, checking `expected_version` when supplied.
    pub fn upsert_project_policy(
        &self,
        project_id: &str,
        policy_json: &[u8],
        expected_version: Option<i64>,
    ) -> Result<ProjectPolicyRecord, StorageError> {
        let current = self.get_project_policy(project_id)?;
        match (current, expected_version) {
            (Some(record), Some(expected)) if record.version != expected => {
                return Err(StorageError::VersionConflict {
                    entity: "project_policy",
                    id: project_id.into(),
                    expected,
                    current: record.version,
                });
            }
            _ => {}
        }
        self.connection.execute(
            "INSERT INTO project_policies(project_id, policy_json, version) VALUES (?1, ?2, 1)
             ON CONFLICT(project_id) DO UPDATE SET policy_json = excluded.policy_json, version = project_policies.version + 1,
             updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
            rusqlite::params![project_id, policy_json],
        )?;
        self.get_project_policy(project_id)?
            .ok_or_else(|| rusqlite::Error::QueryReturnedNoRows.into())
    }
}
