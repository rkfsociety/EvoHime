//! Durable, metadata-only storage for the persistent agent organization registry.
//!
//! The Core owns the contract and validation.  This module deliberately stores
//! opaque bounded JSON plus indexed metadata so SQLite cannot become a second
//! authority for runtime, grants, prompts, credentials, or transcripts.

use rusqlite::{params, Connection, OptionalExtension};

/// Maximum serialized agent, binding, assignment, or command-outcome payload size.
pub const MAX_RECORD_BYTES: usize = 64 * 1024;

/// Revision, optional parent, event type, actor, and creation time for reporting history.
pub type ReportingHistoryRow = (u64, Option<String>, String, String, i64);

/// Creates persistent-agent revision, reporting, goal-binding, assignment, and command tables.
pub fn install_schema(connection: &Connection) -> Result<(), rusqlite::Error> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS persistent_agents (
            id TEXT PRIMARY KEY NOT NULL,
            revision INTEGER NOT NULL,
            status TEXT NOT NULL,
            content_hash TEXT NOT NULL,
            agent_json BLOB NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS persistent_agent_revisions (
            agent_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            content_hash TEXT NOT NULL,
            agent_json BLOB NOT NULL,
            actor TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL,
            PRIMARY KEY(agent_id, revision)
        );
        CREATE TABLE IF NOT EXISTS persistent_agent_reporting_history (
            agent_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            parent_agent_id TEXT,
            event_type TEXT NOT NULL,
            actor TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL,
            PRIMARY KEY(agent_id, revision)
        );
        CREATE TABLE IF NOT EXISTS persistent_agent_goal_bindings (
            agent_id TEXT NOT NULL,
            goal_id TEXT NOT NULL,
            goal_revision INTEGER NOT NULL,
            responsibility TEXT NOT NULL,
            scope_json BLOB,
            binding_json BLOB NOT NULL,
            created_at_ms INTEGER NOT NULL,
            PRIMARY KEY(agent_id, goal_id, goal_revision, responsibility)
        );
        CREATE TABLE IF NOT EXISTS persistent_agent_assignments (
            id TEXT PRIMARY KEY NOT NULL,
            revision INTEGER NOT NULL,
            agent_id TEXT NOT NULL,
            status TEXT NOT NULL,
            source_kind TEXT NOT NULL,
            source_ref TEXT NOT NULL,
            assignment_json BLOB NOT NULL,
            updated_at_ms INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS persistent_agent_commands (
            idempotency_key TEXT PRIMARY KEY NOT NULL,
            command_hash TEXT NOT NULL,
            outcome_json BLOB NOT NULL,
            created_at_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_persistent_agent_revisions_agent
            ON persistent_agent_revisions(agent_id, revision DESC);
        CREATE INDEX IF NOT EXISTS idx_persistent_agent_assignments_agent
            ON persistent_agent_assignments(agent_id, updated_at_ms DESC);
        CREATE INDEX IF NOT EXISTS idx_persistent_agent_assignments_source
            ON persistent_agent_assignments(source_kind, source_ref);
        CREATE INDEX IF NOT EXISTS idx_persistent_agent_goal_bindings_agent
            ON persistent_agent_goal_bindings(agent_id, created_at_ms DESC);",
    )
}

/// Values for inserting a new persistent-agent revision.
#[derive(Clone, Copy)]
pub struct SaveAgentRevisionInput<'a> {
    /// Stable agent identifier.
    pub id: &'a str,
    /// Monotonically increasing agent revision.
    pub revision: u64,
    /// Lifecycle status associated with this revision.
    pub status: &'a str,
    /// Hash of the serialized agent definition.
    pub content_hash: &'a str,
    /// Serialized agent definition, capped at [`MAX_RECORD_BYTES`].
    pub agent_json: &'a [u8],
    /// Actor responsible for creating the revision.
    pub actor: &'a str,
    /// Revision creation timestamp in milliseconds.
    pub now_ms: i64,
}

/// Appends an agent revision and updates the current record when it is newer.
pub fn save_agent_revision(
    connection: &Connection,
    input: SaveAgentRevisionInput<'_>,
) -> Result<bool, rusqlite::Error> {
    if input.agent_json.len() > MAX_RECORD_BYTES {
        return Ok(false);
    }
    let tx = connection.unchecked_transaction()?;
    if crate::hive_project_specialist_store::is_managed_specialist(&tx, input.id)? {
        return Err(rusqlite::Error::InvalidParameterName(
            "managed_specialist_owner_required".into(),
        ));
    }
    let current: Option<u64> = tx
        .query_row(
            "SELECT revision FROM persistent_agents WHERE id = ?1",
            [input.id],
            |row| row.get(0),
        )
        .optional()?;
    if current.is_some_and(|value| value >= input.revision) {
        return Ok(false);
    }
    let inserted = tx.execute(
        "INSERT INTO persistent_agent_revisions(agent_id, revision, content_hash, agent_json, actor, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(agent_id, revision) DO NOTHING",
        params![input.id, input.revision as i64, input.content_hash, input.agent_json, input.actor, input.now_ms],
    )?;
    if inserted == 0 {
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO persistent_agents(id, revision, status, content_hash, agent_json, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(id) DO UPDATE SET revision=excluded.revision, status=excluded.status,
           content_hash=excluded.content_hash, agent_json=excluded.agent_json,
           updated_at_ms=excluded.updated_at_ms",
        params![input.id, input.revision as i64, input.status, input.content_hash, input.agent_json, input.now_ms],
    )?;
    tx.commit()?;
    Ok(true)
}

/// Loads the current serialized agent definition by ID.
pub fn load_agent(connection: &Connection, id: &str) -> Result<Option<Vec<u8>>, rusqlite::Error> {
    connection
        .query_row(
            "SELECT agent_json FROM persistent_agents WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()
}

/// Lists serialized agent definitions by ID, capped at 256 rows.
pub fn load_agents(connection: &Connection, limit: usize) -> Result<Vec<Vec<u8>>, rusqlite::Error> {
    let mut statement =
        connection.prepare("SELECT agent_json FROM persistent_agents ORDER BY id LIMIT ?1")?;
    let rows = statement
        .query_map(params![limit.min(256) as i64], |row| row.get(0))?
        .collect();
    rows
}

/// Loads one immutable serialized agent revision, if present.
pub fn load_agent_revision(
    connection: &Connection,
    id: &str,
    revision: u64,
) -> Result<Option<Vec<u8>>, rusqlite::Error> {
    connection
        .query_row(
            "SELECT agent_json FROM persistent_agent_revisions WHERE agent_id = ?1 AND revision = ?2",
            params![id, revision as i64],
            |row| row.get(0),
        )
        .optional()
}

/// Appends reporting history once for an agent revision.
pub fn save_reporting_history(
    connection: &Connection,
    agent_id: &str,
    revision: u64,
    parent_agent_id: Option<&str>,
    event_type: &str,
    actor: &str,
    now_ms: i64,
) -> Result<(), rusqlite::Error> {
    let tx = connection.unchecked_transaction()?;
    if crate::hive_project_specialist_store::is_managed_specialist(&tx, agent_id)? {
        return Err(rusqlite::Error::InvalidParameterName(
            "managed_specialist_owner_required".into(),
        ));
    }
    tx.execute(
        "INSERT INTO persistent_agent_reporting_history
         (agent_id, revision, parent_agent_id, event_type, actor, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(agent_id, revision) DO NOTHING",
        params![
            agent_id,
            revision as i64,
            parent_agent_id,
            event_type,
            actor,
            now_ms
        ],
    )?;
    tx.commit()?;
    Ok(())
}

/// Loads an agent's reporting history newest revision first, capped at 256 rows.
pub fn load_reporting_history(
    connection: &Connection,
    agent_id: &str,
    limit: usize,
) -> Result<Vec<ReportingHistoryRow>, rusqlite::Error> {
    let mut statement = connection.prepare(
        "SELECT revision, parent_agent_id, event_type, actor, created_at_ms
         FROM persistent_agent_reporting_history WHERE agent_id = ?1
         ORDER BY revision DESC LIMIT ?2",
    )?;
    let rows = statement
        .query_map(params![agent_id, limit.min(256) as i64], |row| {
            Ok((
                row.get::<_, i64>(0)? as u64,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?
        .collect();
    rows
}

/// Values for storing an agent's responsibility binding to a goal revision.
#[derive(Clone, Copy)]
pub struct SaveGoalBindingInput<'a> {
    /// Agent receiving the goal responsibility.
    pub agent_id: &'a str,
    /// Bound goal identifier.
    pub goal_id: &'a str,
    /// Immutable goal revision.
    pub goal_revision: u64,
    /// Responsibility assigned to the agent.
    pub responsibility: &'a str,
    /// Optional serialized scope constraint.
    pub scope_json: Option<&'a [u8]>,
    /// Serialized binding metadata.
    pub binding_json: &'a [u8],
    /// Binding creation/update timestamp in milliseconds.
    pub now_ms: i64,
}

/// Saves a bounded goal binding; an existing key is updated only with identical binding content.
pub fn save_goal_binding(
    connection: &Connection,
    input: SaveGoalBindingInput<'_>,
) -> Result<bool, rusqlite::Error> {
    if input.binding_json.len() > MAX_RECORD_BYTES {
        return Ok(false);
    }
    let tx = connection.unchecked_transaction()?;
    if crate::hive_project_specialist_store::is_managed_specialist(&tx, input.agent_id)? {
        return Err(rusqlite::Error::InvalidParameterName(
            "managed_specialist_owner_required".into(),
        ));
    }
    let changed = tx.execute(
        "INSERT INTO persistent_agent_goal_bindings
         (agent_id, goal_id, goal_revision, responsibility, scope_json, binding_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(agent_id, goal_id, goal_revision, responsibility) DO UPDATE SET
           scope_json=excluded.scope_json, binding_json=excluded.binding_json,
           created_at_ms=excluded.created_at_ms
         WHERE persistent_agent_goal_bindings.binding_json = excluded.binding_json",
        params![
            input.agent_id,
            input.goal_id,
            input.goal_revision as i64,
            input.responsibility,
            input.scope_json,
            input.binding_json,
            input.now_ms
        ],
    )? == 1;
    tx.commit()?;
    Ok(changed)
}

/// Removes one goal binding and reports whether a row was deleted.
pub fn remove_goal_binding(
    connection: &Connection,
    agent_id: &str,
    goal_id: &str,
    goal_revision: u64,
    responsibility: &str,
) -> Result<bool, rusqlite::Error> {
    let tx = connection.unchecked_transaction()?;
    if crate::hive_project_specialist_store::is_managed_specialist(&tx, agent_id)? {
        return Err(rusqlite::Error::InvalidParameterName(
            "managed_specialist_owner_required".into(),
        ));
    }
    let changed = tx.execute(
        "DELETE FROM persistent_agent_goal_bindings
         WHERE agent_id=?1 AND goal_id=?2 AND goal_revision=?3 AND responsibility=?4",
        params![agent_id, goal_id, goal_revision as i64, responsibility],
    )? == 1;
    tx.commit()?;
    Ok(changed)
}

/// Lists an agent's serialized goal bindings in stable goal order, capped at 256 rows.
pub fn load_goal_bindings(
    connection: &Connection,
    agent_id: &str,
    limit: usize,
) -> Result<Vec<Vec<u8>>, rusqlite::Error> {
    let mut statement = connection.prepare(
        "SELECT binding_json FROM persistent_agent_goal_bindings WHERE agent_id=?1
         ORDER BY goal_id, goal_revision, responsibility LIMIT ?2",
    )?;
    let rows = statement
        .query_map(params![agent_id, limit.min(256) as i64], |row| row.get(0))?
        .collect();
    rows
}

/// Values for inserting or advancing an agent assignment.
#[derive(Clone, Copy)]
pub struct SaveAssignmentInput<'a> {
    /// Stable assignment identifier.
    pub id: &'a str,
    /// Assignment revision; only higher revisions replace stored content.
    pub revision: u64,
    /// Agent responsible for the assignment.
    pub agent_id: &'a str,
    /// Assignment lifecycle state.
    pub status: &'a str,
    /// Category of the assignment source.
    pub source_kind: &'a str,
    /// Identifier of the source object.
    pub source_ref: &'a str,
    /// Serialized assignment payload, capped at [`MAX_RECORD_BYTES`].
    pub assignment_json: &'a [u8],
    /// Last update timestamp in milliseconds.
    pub now_ms: i64,
}

/// Inserts an assignment or replaces it only with a higher revision.
pub fn save_assignment(
    connection: &Connection,
    input: SaveAssignmentInput<'_>,
) -> Result<bool, rusqlite::Error> {
    if input.assignment_json.len() > MAX_RECORD_BYTES {
        return Ok(false);
    }
    let tx = connection.unchecked_transaction()?;
    let previous_agent: Option<String> = tx
        .query_row(
            "SELECT agent_id FROM persistent_agent_assignments WHERE id=?1",
            [input.id],
            |row| row.get(0),
        )
        .optional()?;
    if crate::hive_project_specialist_store::is_managed_specialist(&tx, input.agent_id)?
        || previous_agent
            .as_deref()
            .map(|id| crate::hive_project_specialist_store::is_managed_specialist(&tx, id))
            .transpose()?
            .unwrap_or(false)
    {
        return Err(rusqlite::Error::InvalidParameterName(
            "managed_specialist_owner_required".into(),
        ));
    }
    let changed = tx.execute(
        "INSERT INTO persistent_agent_assignments
         (id, revision, agent_id, status, source_kind, source_ref, assignment_json, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(id) DO UPDATE SET revision=excluded.revision, agent_id=excluded.agent_id,
           status=excluded.status, source_kind=excluded.source_kind, source_ref=excluded.source_ref,
           assignment_json=excluded.assignment_json, updated_at_ms=excluded.updated_at_ms
         WHERE excluded.revision > persistent_agent_assignments.revision",
        params![
            input.id,
            input.revision as i64,
            input.agent_id,
            input.status,
            input.source_kind,
            input.source_ref,
            input.assignment_json,
            input.now_ms
        ],
    )? == 1;
    tx.commit()?;
    Ok(changed)
}

/// Loads one serialized assignment by ID.
pub fn load_assignment(
    connection: &Connection,
    id: &str,
) -> Result<Option<Vec<u8>>, rusqlite::Error> {
    connection
        .query_row(
            "SELECT assignment_json FROM persistent_agent_assignments WHERE id=?1",
            [id],
            |row| row.get(0),
        )
        .optional()
}

/// Lists an agent's assignments newest first, capped at 256 rows.
pub fn load_assignments_for_agent(
    connection: &Connection,
    agent_id: &str,
    limit: usize,
) -> Result<Vec<Vec<u8>>, rusqlite::Error> {
    let mut statement = connection.prepare(
        "SELECT assignment_json FROM persistent_agent_assignments WHERE agent_id=?1
         ORDER BY updated_at_ms DESC, id LIMIT ?2",
    )?;
    let rows = statement
        .query_map(params![agent_id, limit.min(256) as i64], |row| row.get(0))?
        .collect();
    rows
}

/// Lists assignments across all agents newest first, capped at 512 rows.
pub fn load_assignments(
    connection: &Connection,
    limit: usize,
) -> Result<Vec<Vec<u8>>, rusqlite::Error> {
    let mut statement = connection.prepare(
        "SELECT assignment_json FROM persistent_agent_assignments ORDER BY updated_at_ms DESC, id LIMIT ?1",
    )?;
    let rows = statement
        .query_map(params![limit.min(512) as i64], |row| row.get(0))?
        .collect();
    rows
}

/// Loads a previously recorded command hash and outcome by idempotency key.
pub fn load_command_outcome(
    connection: &Connection,
    idempotency_key: &str,
) -> Result<Option<(String, Vec<u8>)>, rusqlite::Error> {
    connection
        .query_row(
            "SELECT command_hash, outcome_json FROM persistent_agent_commands WHERE idempotency_key=?1",
            [idempotency_key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
}

/// Records the first bounded command outcome for a key, or returns the prior outcome on replay.
pub fn record_command_outcome(
    connection: &Connection,
    idempotency_key: &str,
    command_hash: &str,
    outcome_json: &[u8],
    now_ms: i64,
) -> Result<Option<(String, Vec<u8>)>, rusqlite::Error> {
    if outcome_json.len() > MAX_RECORD_BYTES {
        return Ok(None);
    }
    let inserted = connection.execute(
        "INSERT INTO persistent_agent_commands(idempotency_key, command_hash, outcome_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(idempotency_key) DO NOTHING",
        params![idempotency_key, command_hash, outcome_json, now_ms],
    )?;
    if inserted == 1 {
        return Ok(None);
    }
    connection
        .query_row(
            "SELECT command_hash, outcome_json FROM persistent_agent_commands WHERE idempotency_key=?1",
            [idempotency_key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
}

#[cfg(test)]
#[path = "persistent_agent_registry_store_tests.rs"]
mod tests;
