use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

/// Version of the browser session metadata schema.
pub const STORE_SCHEMA_VERSION: u32 = 1;

/// Bounded browser-session state used for revision-safe recovery and policy checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserSessionMetadata {
    /// Stable browser session identifier.
    pub session_id: String,
    /// Conversation that owns the session.
    pub conversation_id: String,
    /// Optional active run identifier.
    pub run_id: Option<String>,
    /// Browser session lifecycle state.
    pub state: String,
    /// Monotonically increasing metadata revision.
    pub revision: u64,
    /// Generation of the current browser control lease.
    pub control_generation: u64,
    /// Owner of browser control for this session.
    pub control_owner: String,
    /// Profile isolation policy selected for the session.
    pub profile_policy: String,
    /// Network policy selected for the session.
    pub network_policy: String,
    /// Digest of the effective session policy.
    pub policy_hash: String,
    /// Last metadata update time in Unix milliseconds.
    pub updated_at_ms: i64,
}

/// Creates the session metadata table and its conversation lookup index.
pub fn install_schema(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute_batch("CREATE TABLE IF NOT EXISTS browser_session_metadata (session_id TEXT PRIMARY KEY NOT NULL, conversation_id TEXT NOT NULL, run_id TEXT, state TEXT NOT NULL, revision INTEGER NOT NULL, control_generation INTEGER NOT NULL, control_owner TEXT NOT NULL DEFAULT 'agent', profile_policy TEXT NOT NULL, network_policy TEXT NOT NULL, policy_hash TEXT NOT NULL, updated_at_ms INTEGER NOT NULL);")?;
    match connection.execute("ALTER TABLE browser_session_metadata ADD COLUMN control_owner TEXT NOT NULL DEFAULT 'agent'", []) {
        Ok(_) => {}
        Err(error) if error.to_string().contains("duplicate column name") => {}
        Err(error) => return Err(error),
    }
    connection.execute_batch("CREATE INDEX IF NOT EXISTS idx_browser_session_conversation ON browser_session_metadata(conversation_id, updated_at_ms);")
}

/// Inserts session metadata or updates its mutable fields only for a newer revision.
pub fn upsert(connection: &Connection, record: &BrowserSessionMetadata) -> rusqlite::Result<()> {
    connection.execute("INSERT INTO browser_session_metadata(session_id,conversation_id,run_id,state,revision,control_generation,control_owner,profile_policy,network_policy,policy_hash,updated_at_ms) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11) ON CONFLICT(session_id) DO UPDATE SET state=excluded.state, revision=excluded.revision, control_generation=excluded.control_generation, control_owner=excluded.control_owner, updated_at_ms=excluded.updated_at_ms WHERE excluded.revision > browser_session_metadata.revision", rusqlite::params![record.session_id, record.conversation_id, record.run_id, record.state, record.revision, record.control_generation, record.control_owner, record.profile_policy, record.network_policy, record.policy_hash, record.updated_at_ms])?;
    Ok(())
}

/// Reserved human-owned browser that has not been attached to a conversation.
pub const DRAFT_BROWSER_OWNER: &str = "__eva_browser_draft__";

/// Transfers a live draft to a conversation only if its persisted revision and
/// human control still agree with the caller. Other metadata is not replaced.
pub fn adopt_draft(
    connection: &Connection,
    session_id: &str,
    expected_revision: u64,
    conversation_id: &str,
    revision: u64,
    control_generation: u64,
    updated_at_ms: i64,
) -> rusqlite::Result<bool> {
    if conversation_id.is_empty()
        || conversation_id == DRAFT_BROWSER_OWNER
        || expected_revision.checked_add(1) != Some(revision)
    {
        return Ok(false);
    }
    let count = connection.execute(
        "UPDATE browser_session_metadata SET conversation_id=?1, revision=?2, control_generation=?3, control_owner='agent', updated_at_ms=?4 WHERE session_id=?5 AND conversation_id=?6 AND revision=?7 AND control_owner='human'",
        rusqlite::params![conversation_id, revision, control_generation, updated_at_ms, session_id, DRAFT_BROWSER_OWNER, expected_revision],
    )?;
    Ok(count == 1)
}

/// Loads session metadata by identifier, returning `None` when it does not exist.
pub fn get(
    connection: &Connection,
    session_id: &str,
) -> rusqlite::Result<Option<BrowserSessionMetadata>> {
    connection.query_row("SELECT session_id,conversation_id,run_id,state,revision,control_generation,control_owner,profile_policy,network_policy,policy_hash,updated_at_ms FROM browser_session_metadata WHERE session_id=?1", [session_id], |row| Ok(BrowserSessionMetadata { session_id: row.get(0)?, conversation_id: row.get(1)?, run_id: row.get(2)?, state: row.get(3)?, revision: row.get(4)?, control_generation: row.get(5)?, control_owner: row.get(6)?, profile_policy: row.get(7)?, network_policy: row.get(8)?, policy_hash: row.get(9)?, updated_at_ms: row.get(10)? })).optional()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_current_human_draft_can_be_adopted_once() {
        let connection = Connection::open_in_memory().unwrap();
        install_schema(&connection).unwrap();
        let draft = BrowserSessionMetadata {
            session_id: "draft-session".into(),
            conversation_id: DRAFT_BROWSER_OWNER.into(),
            run_id: None,
            state: "active".into(),
            revision: 3,
            control_generation: 1,
            control_owner: "human".into(),
            profile_policy: "ephemeral_clean".into(),
            network_policy: "public_internet".into(),
            policy_hash: "hash".into(),
            updated_at_ms: 3,
        };
        upsert(&connection, &draft).unwrap();
        assert!(!adopt_draft(&connection, "draft-session", 2, "chat", 3, 2, 4).unwrap());
        assert_eq!(
            get(&connection, "draft-session").unwrap(),
            Some(draft.clone())
        );
        assert!(adopt_draft(&connection, "draft-session", 3, "chat", 4, 2, 4).unwrap());
        let attached = BrowserSessionMetadata {
            conversation_id: "chat".into(),
            revision: 4,
            control_generation: 2,
            control_owner: "agent".into(),
            updated_at_ms: 4,
            ..draft.clone()
        };
        assert_eq!(
            get(&connection, "draft-session").unwrap(),
            Some(attached.clone())
        );
        assert!(!adopt_draft(&connection, "draft-session", 4, "other-chat", 5, 3, 5).unwrap());
        upsert(&connection, &draft).unwrap();
        assert_eq!(get(&connection, "draft-session").unwrap(), Some(attached));
    }

    #[test]
    fn metadata_round_trip_is_bounded_and_does_not_store_payloads() {
        let connection = Connection::open_in_memory().unwrap();
        install_schema(&connection).unwrap();
        let record = BrowserSessionMetadata {
            session_id: "session-1".into(),
            conversation_id: "conversation-1".into(),
            run_id: Some("run-1".into()),
            state: "starting".into(),
            revision: 0,
            control_generation: 0,
            control_owner: "agent".into(),
            profile_policy: "ephemeral_clean".into(),
            network_policy: "public_internet".into(),
            policy_hash: "hash".into(),
            updated_at_ms: 1,
        };
        upsert(&connection, &record).unwrap();
        assert_eq!(get(&connection, "session-1").unwrap(), Some(record));
        assert_eq!(
            connection
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE '%payload%'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
    }

    #[test]
    fn stale_revision_cannot_rewind_session_state() {
        let connection = Connection::open_in_memory().unwrap();
        install_schema(&connection).unwrap();
        let current = BrowserSessionMetadata {
            session_id: "session-1".into(),
            conversation_id: "conversation-1".into(),
            run_id: Some("run-1".into()),
            state: "running".into(),
            revision: 4,
            control_generation: 2,
            control_owner: "agent".into(),
            profile_policy: "ephemeral_clean".into(),
            network_policy: "public_internet".into(),
            policy_hash: "new".into(),
            updated_at_ms: 4,
        };
        upsert(&connection, &current).unwrap();
        let stale = BrowserSessionMetadata {
            state: "starting".into(),
            revision: 3,
            policy_hash: "old".into(),
            updated_at_ms: 5,
            ..current.clone()
        };
        upsert(&connection, &stale).unwrap();
        assert_eq!(get(&connection, "session-1").unwrap(), Some(current));
    }

    #[test]
    fn duplicate_revision_cannot_replace_session_state() {
        let connection = Connection::open_in_memory().unwrap();
        install_schema(&connection).unwrap();
        let current = BrowserSessionMetadata {
            session_id: "session-1".into(),
            conversation_id: "conversation-1".into(),
            run_id: Some("run-1".into()),
            state: "running".into(),
            revision: 4,
            control_generation: 2,
            control_owner: "agent".into(),
            profile_policy: "ephemeral_clean".into(),
            network_policy: "public_internet".into(),
            policy_hash: "new".into(),
            updated_at_ms: 4,
        };
        upsert(&connection, &current).unwrap();
        let duplicate = BrowserSessionMetadata {
            state: "failed".into(),
            policy_hash: "replacement".into(),
            updated_at_ms: 5,
            ..current.clone()
        };
        upsert(&connection, &duplicate).unwrap();
        assert_eq!(get(&connection, "session-1").unwrap(), Some(current));
    }
}
