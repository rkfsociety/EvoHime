//! Durable metadata-only catalog for Agent Role Profiles (schema v47).

use rusqlite::{params, Connection, OptionalExtension};

const MAX_LIST_ROWS: usize = 32;
const MAX_PROFILE_BYTES: usize = 64 * 1024;

/// Creates current-profile and immutable historical-revision tables.
///
/// # Errors
///
/// Returns the underlying SQLite schema error.
pub fn install_schema(connection: &Connection) -> Result<(), rusqlite::Error> {
    connection.execute_batch("CREATE TABLE IF NOT EXISTS agent_role_profiles (id TEXT PRIMARY KEY NOT NULL, revision INTEGER NOT NULL, content_hash TEXT NOT NULL, profile_json BLOB NOT NULL, updated_at_ms INTEGER NOT NULL); CREATE TABLE IF NOT EXISTS agent_role_profile_revisions (profile_id TEXT NOT NULL, revision INTEGER NOT NULL, content_hash TEXT NOT NULL, profile_json BLOB NOT NULL, created_at_ms INTEGER NOT NULL, PRIMARY KEY(profile_id, revision));")
}

/// Stores a new role-profile revision and updates its current projection.
///
/// Profile JSON is limited to 64 KiB. Older or equal revisions and duplicate
/// revision rows return `false` without changing the stored profile.
///
/// # Errors
///
/// Returns the underlying SQLite read or write error.
pub fn save_revision(
    connection: &Connection,
    id: &str,
    revision: u64,
    content_hash: &str,
    profile_json: &[u8],
    now_ms: i64,
) -> Result<bool, rusqlite::Error> {
    if profile_json.len() > MAX_PROFILE_BYTES {
        return Ok(false);
    }
    let tx = connection.unchecked_transaction()?;
    if crate::hive_project_specialist_store::is_managed_profile(&tx, id)? {
        return Err(rusqlite::Error::InvalidParameterName(
            "managed_specialist_owner_required".into(),
        ));
    }
    let current: Option<u64> = tx
        .query_row(
            "SELECT revision FROM agent_role_profiles WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    if current.is_some_and(|value| value >= revision) {
        return Ok(false);
    }
    let inserted = tx.execute("INSERT INTO agent_role_profile_revisions(profile_id, revision, content_hash, profile_json, created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(profile_id, revision) DO NOTHING", params![id, revision as i64, content_hash, profile_json, now_ms])?;
    if inserted == 0 {
        return Ok(false);
    }
    tx.execute("INSERT INTO agent_role_profiles(id, revision, content_hash, profile_json, updated_at_ms) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(id) DO UPDATE SET revision=excluded.revision, content_hash=excluded.content_hash, profile_json=excluded.profile_json, updated_at_ms=excluded.updated_at_ms", params![id, revision as i64, content_hash, profile_json, now_ms])?;
    tx.commit()?;
    Ok(true)
}

/// Loads one immutable historical profile revision by ID and revision number.
///
/// # Errors
///
/// Returns the underlying SQLite query error.
pub fn load_json(
    connection: &Connection,
    id: &str,
    revision: u64,
) -> Result<Option<Vec<u8>>, rusqlite::Error> {
    connection.query_row("SELECT profile_json FROM agent_role_profile_revisions WHERE profile_id = ?1 AND revision = ?2", params![id, revision as i64], |row| row.get(0)).optional()
}

/// Loads current role profiles ordered by ID, capped at 32 rows.
///
/// # Errors
///
/// Returns the underlying SQLite query error.
pub fn load_all_json(connection: &Connection) -> Result<Vec<Vec<u8>>, rusqlite::Error> {
    let managed_table: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='hive_project_specialists')", [], |row| row.get(0),
    )?;
    let sql = if managed_table {
        "SELECT p.profile_json FROM agent_role_profiles p WHERE NOT EXISTS (SELECT 1 FROM hive_project_specialists s WHERE s.profile_id=p.id) ORDER BY p.id LIMIT ?1"
    } else {
        "SELECT profile_json FROM agent_role_profiles ORDER BY id LIMIT ?1"
    };
    let mut statement = connection.prepare(sql)?;
    let rows = statement
        .query_map([MAX_LIST_ROWS as i64], |row| row.get(0))?
        .collect();
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_revisions_are_immutable_and_idempotent() {
        let connection = Connection::open_in_memory().expect("sqlite opens");
        install_schema(&connection).expect("schema installs");
        assert!(save_revision(&connection, "role", 1, "hash-1", b"first", 10).expect("first save"));
        assert!(
            !save_revision(&connection, "role", 1, "hash-2", b"second", 20)
                .expect("duplicate save")
        );
        assert_eq!(
            load_json(&connection, "role", 1).expect("revision loads"),
            Some(b"first".to_vec())
        );
    }

    #[test]
    fn oversized_profile_is_rejected_before_storage() {
        let connection = Connection::open_in_memory().expect("sqlite opens");
        install_schema(&connection).expect("schema installs");
        assert!(!save_revision(
            &connection,
            "role",
            1,
            "hash",
            &vec![b'x'; MAX_PROFILE_BYTES + 1],
            1,
        )
        .expect("oversized profile is handled"));
        assert!(load_json(&connection, "role", 1)
            .expect("revision loads")
            .is_none());
    }

    #[test]
    fn loading_profiles_is_bounded_by_the_core_contract() {
        let connection = Connection::open_in_memory().expect("sqlite opens");
        install_schema(&connection).expect("schema installs");
        for revision in 1..=40_u64 {
            let id = format!("role-{revision:02}");
            save_revision(&connection, &id, revision, "hash", b"{}", 1).expect("profile saves");
        }
        assert_eq!(load_all_json(&connection).expect("profiles load").len(), 32);
    }
}
