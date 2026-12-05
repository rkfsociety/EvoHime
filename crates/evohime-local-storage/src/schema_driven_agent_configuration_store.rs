//! Durable metadata-only configuration snapshots (schema v65).
use rusqlite::{params, Connection, OptionalExtension};

/// Schema bytes, configuration snapshot bytes, and monotonically managed revision.
pub type ConfigurationStorageRow = (Vec<u8>, Vec<u8>, u64);

/// Scope, schema, snapshot, revision, and update time for a stored configuration.
pub type ConfigurationStorageRecord = (String, Vec<u8>, Vec<u8>, u64, i64);

/// Creates the metadata-only schema and snapshot table.
pub fn install_schema(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS schema_agent_configurations (scope TEXT PRIMARY KEY NOT NULL, schema_json BLOB NOT NULL, snapshot_json BLOB NOT NULL, revision INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL);")
}

/// Saves a configuration snapshot only if the stored revision equals `expected`.
pub fn save(
    c: &Connection,
    scope: &str,
    schema: &[u8],
    snapshot: &[u8],
    revision: u64,
    now: i64,
    expected: u64,
) -> rusqlite::Result<bool> {
    Ok(c.execute("INSERT INTO schema_agent_configurations(scope,schema_json,snapshot_json,revision,updated_at_ms) VALUES (?1,?2,?3,?4,?5) ON CONFLICT(scope) DO UPDATE SET schema_json=excluded.schema_json,snapshot_json=excluded.snapshot_json,revision=excluded.revision,updated_at_ms=excluded.updated_at_ms WHERE revision=?6", params![scope, schema, snapshot, revision as i64, now, expected as i64])? == 1)
}

/// Loads the schema bytes, snapshot bytes, and revision for a scope.
pub fn load(c: &Connection, scope: &str) -> rusqlite::Result<Option<ConfigurationStorageRow>> {
    Ok(load_record(c, scope)?.map(|(_, schema, snapshot, revision, _)| {
        (schema, snapshot, revision)
    }))
}

/// Loads a configuration snapshot together with its scope and update time.
pub fn load_record(
    c: &Connection,
    scope: &str,
) -> rusqlite::Result<Option<ConfigurationStorageRecord>> {
    c.query_row(
        "SELECT scope,schema_json,snapshot_json,revision,updated_at_ms
         FROM schema_agent_configurations WHERE scope=?1",
        [scope],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get::<_, i64>(3)? as u64,
                r.get(4)?,
            ))
        },
    )
    .optional()
}

/// Lists all stored configuration snapshots for startup migration and repair.
pub fn list_all(c: &Connection) -> rusqlite::Result<Vec<ConfigurationStorageRecord>> {
    let mut statement = c.prepare(
        "SELECT scope,schema_json,snapshot_json,revision,updated_at_ms
         FROM schema_agent_configurations ORDER BY scope",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get::<_, i64>(3)? as u64,
            row.get(4)?,
        ))
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optimistic_revision_is_atomic() {
        let c = Connection::open_in_memory().unwrap();
        install_schema(&c).unwrap();
        assert!(save(&c, "app", b"s", b"v", 1, 1, 0).unwrap());
        assert!(!save(&c, "app", b"s", b"v2", 2, 2, 0).unwrap());
        assert!(save(&c, "app", b"s", b"v2", 2, 2, 1).unwrap());
        assert_eq!(load(&c, "app").unwrap().unwrap().2, 2);
    }
}
