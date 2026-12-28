//! Persistence operations for remote conversation channel state.
//!
//! The expected version fences concurrent updates; zero denotes the first
//! insert. Inbound messages and pairing claims are recorded with one-time
//! semantics.
//!
//! ```
//! use evohime_local_storage::remote_conversation_channels_store::{
//!     install_schema, save, ConnectionInput,
//! };
//! let connection = rusqlite::Connection::open_in_memory()?;
//! install_schema(&connection)?;
//! let inserted = save(&connection, ConnectionInput {
//!     id: "channel-1",
//!     owner_scope: "workspace-1",
//!     connection_json: br#"{}"#,
//!     content_hash: "sha256:abc",
//!     expected_version: 0,
//!     idempotency_key: "request-1",
//!     now_ms: 1,
//! })?;
//! assert!(inserted);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use rusqlite::{params, Connection, OptionalExtension};

const MAX_CONNECTION_JSON_BYTES: usize = 64 * 1024;

/// Input for a version-fenced channel connection save.
#[derive(Clone, Copy)]
pub struct ConnectionInput<'a> {
    /// Stable identifier of the remote channel connection.
    pub id: &'a str,
    /// Workspace or account scope that owns the connection.
    pub owner_scope: &'a str,
    /// Serialized connection configuration, limited to 64 KiB.
    pub connection_json: &'a [u8],
    /// Digest of the canonical connection configuration.
    pub content_hash: &'a str,
    /// Version the caller expects to replace; use zero for an insert.
    pub expected_version: u64,
    /// Key used to recognize an identical repeated save.
    pub idempotency_key: &'a str,
    /// Save timestamp in Unix milliseconds.
    pub now_ms: i64,
}

/// Creates the channel, pairing, deduplication and local proposal tables.
pub fn install_schema(c: &Connection) -> rusqlite::Result<()> {
    c.execute_batch("CREATE TABLE IF NOT EXISTS remote_conversation_channels (connection_id TEXT PRIMARY KEY, owner_scope TEXT NOT NULL, connection_json BLOB NOT NULL, content_hash TEXT NOT NULL, version INTEGER NOT NULL, idempotency_key TEXT NOT NULL, updated_at_ms INTEGER NOT NULL); CREATE TABLE IF NOT EXISTS remote_conversation_pairing_claims (connection_id TEXT PRIMARY KEY, code_hash TEXT NOT NULL, expires_at_ms INTEGER NOT NULL, consumed INTEGER NOT NULL DEFAULT 0, external_identity TEXT NOT NULL); CREATE TABLE IF NOT EXISTS remote_conversation_inbound_dedup (connection_id TEXT NOT NULL, message_id TEXT NOT NULL, created_at_ms INTEGER NOT NULL, PRIMARY KEY(connection_id,message_id)); CREATE TABLE IF NOT EXISTS local_assistant_proposals (connection_id TEXT NOT NULL, proposal_id TEXT NOT NULL, project_id TEXT NOT NULL, binding_digest TEXT NOT NULL, fingerprint TEXT NOT NULL, goal_digest TEXT NOT NULL, goal TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','reviewed','dismissed','cancelled')), created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL, PRIMARY KEY(connection_id,proposal_id)); CREATE UNIQUE INDEX IF NOT EXISTS local_assistant_proposals_one_pending ON local_assistant_proposals(connection_id) WHERE state='pending';")
}
/// Inserts or updates a channel connection using the supplied expected version.
///
/// Returns `false` for oversized payloads, a version conflict, or a changed
/// request using the current record's idempotency key. Identical replay at the
/// original or resulting version succeeds without incrementing the revision.
/// Earlier keys are fenced by their original expected versions.
pub fn save(c: &Connection, i: ConnectionInput<'_>) -> rusqlite::Result<bool> {
    if i.connection_json.len() > MAX_CONNECTION_JSON_BYTES {
        return Ok(false);
    }
    if let Some(old) = load(c, i.id)? {
        if old.idempotency_key == i.idempotency_key {
            return Ok((old.version == i.expected_version
                || i.expected_version.checked_add(1) == Some(old.version))
                && old.owner_scope == i.owner_scope
                && old.connection_json == i.connection_json
                && old.content_hash == i.content_hash);
        }
        if old.version != i.expected_version {
            return Ok(false);
        }
        return Ok(c.execute("UPDATE remote_conversation_channels SET owner_scope=?1,connection_json=?2,content_hash=?3,version=version+1,idempotency_key=?4,updated_at_ms=?5 WHERE connection_id=?6 AND version=?7",params![i.owner_scope,i.connection_json,i.content_hash,i.idempotency_key,i.now_ms,i.id,i.expected_version as i64])?==1);
    }
    if i.expected_version != 0 {
        return Ok(false);
    };
    c.execute("INSERT INTO remote_conversation_channels(connection_id,owner_scope,connection_json,content_hash,version,idempotency_key,updated_at_ms) VALUES(?1,?2,?3,?4,1,?5,?6)",params![i.id,i.owner_scope,i.connection_json,i.content_hash,i.idempotency_key,i.now_ms])?;
    Ok(true)
}
/// Claims an inbound message identifier once for a connection.
///
/// Returns `false` when the pair has already been recorded.
pub fn claim_message(
    c: &Connection,
    connection_id: &str,
    message_id: &str,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    Ok(c.execute("INSERT OR IGNORE INTO remote_conversation_inbound_dedup(connection_id,message_id,created_at_ms) VALUES(?1,?2,?3)",params![connection_id,message_id,now_ms])?==1)
}

/// Stored channel connection returned by [`load`].
#[derive(PartialEq, Eq)]
pub struct ConnectionRecord {
    /// Workspace or account scope that owns the connection.
    pub owner_scope: String,
    /// Serialized connection configuration.
    pub connection_json: Vec<u8>,
    /// Digest of the canonical connection configuration.
    pub content_hash: String,
    /// Current optimistic-concurrency version.
    pub version: u64,
    /// Key of the last successfully persisted management operation.
    pub idempotency_key: String,
}

/// Loads a channel connection by identifier, if it exists.
pub fn load(c: &Connection, id: &str) -> rusqlite::Result<Option<ConnectionRecord>> {
    c.query_row("SELECT owner_scope,connection_json,content_hash,version,idempotency_key FROM remote_conversation_channels WHERE connection_id=?1", [id], |r| Ok(ConnectionRecord { owner_scope: r.get(0)?, connection_json: r.get(1)?, content_hash: r.get(2)?, version: r.get::<_, i64>(3)? as u64, idempotency_key: r.get(4)? })).optional()
}

/// Creates or replaces an unconsumed pairing claim for a channel.
///
/// The caller stores only a hash of the pairing code; `expires_at_ms` is an
/// absolute Unix timestamp in milliseconds.
pub fn save_pairing(
    c: &Connection,
    id: &str,
    code_hash: &str,
    expires_at_ms: i64,
    external_identity: &str,
) -> rusqlite::Result<bool> {
    Ok(c.execute("INSERT OR REPLACE INTO remote_conversation_pairing_claims(connection_id,code_hash,expires_at_ms,consumed,external_identity) VALUES(?1,?2,?3,0,?4)", params![id,code_hash,expires_at_ms,external_identity])? == 1)
}
/// Atomically consumes a matching, unexpired pairing claim exactly once.
///
/// Returns `false` if the code hash or identity differs, the claim expired, or
/// another caller already consumed it.
pub fn consume_pairing(
    c: &Connection,
    id: &str,
    code_hash: &str,
    external_identity: &str,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    Ok(c.execute("UPDATE remote_conversation_pairing_claims SET consumed=1 WHERE connection_id=?1 AND code_hash=?2 AND external_identity=?3 AND consumed=0 AND expires_at_ms>?4", params![id,code_hash,external_identity,now_ms])? == 1)
}

/// Public-key local assistant pairing claim, not a reusable credential.
/// The claim hash is the public-key fingerprint; the identity is the
/// server-derived channel principal. No private key is stored here.
pub struct LocalAssistantClaim {
    /// Public-key fingerprint committed during the pairing request.
    pub fingerprint: String,
    /// Exact server-derived external identity.
    pub external_identity: String,
    /// Pairing deadline.
    pub expires_at_ms: i64,
    /// Whether owner approval consumed this claim.
    pub consumed: bool,
}

/// Retrieves the existing pairing claim without exposing it through IPC.
pub fn local_assistant_claim(
    c: &Connection,
    id: &str,
) -> rusqlite::Result<Option<LocalAssistantClaim>> {
    c.query_row(
        "SELECT code_hash, external_identity, expires_at_ms, consumed FROM remote_conversation_pairing_claims WHERE connection_id=?1",
        [id],
        |r| Ok(LocalAssistantClaim {
            fingerprint: r.get(0)?,
            external_identity: r.get(1)?,
            expires_at_ms: r.get(2)?,
            consumed: r.get::<_, i64>(3)? != 0,
        }),
    ).optional()
}

/// Lists only bounded reserved local assistant identities. The caller handles
/// expiration and rejects saturation rather than evicting active grants.
pub fn local_assistant_ids(c: &Connection, limit: usize) -> rusqlite::Result<Vec<String>> {
    let mut statement = c.prepare(
        "SELECT connection_id FROM remote_conversation_channels WHERE connection_id GLOB 'local-assistant-*' ORDER BY updated_at_ms DESC, connection_id LIMIT ?1",
    )?;
    let rows = statement.query_map([limit.min(65) as i64], |r| r.get(0))?;
    rows.collect()
}

/// Deletes an exact, previously validated expired local pairing row and claim.
/// Caller must hold a transaction, verify canonical grant identity and expiry,
/// and refuse records with unrelated inbound state.
pub fn remove_expired_local_assistant(
    c: &Connection,
    id: &str,
    version: u64,
) -> rusqlite::Result<bool> {
    if !id.starts_with("local-assistant-") {
        return Ok(false);
    }
    let inbound: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM remote_conversation_inbound_dedup WHERE connection_id=?1)",
        [id],
        |r| r.get(0),
    )?;
    if inbound {
        return Ok(false);
    }
    if c.execute(
        "DELETE FROM remote_conversation_channels WHERE connection_id=?1 AND version=?2",
        params![id, version as i64],
    )? != 1
    {
        return Ok(false);
    }
    if c.execute(
        "DELETE FROM remote_conversation_pairing_claims WHERE connection_id=?1",
        [id],
    )? != 1
    {
        return Ok(false);
    }
    c.execute(
        "DELETE FROM local_assistant_proposals WHERE connection_id=?1",
        [id],
    )?;
    Ok(true)
}

/// Maximum retained proposal identities per grant. Terminal entries are kept
/// until grant expiry, so retrying the same UUID never creates a second entry.
pub const MAX_LOCAL_PROPOSALS_PER_GRANT: usize = 64;

/// Maximum UTF-8 bytes accepted as an untrusted, plain-text proposal.
pub const MAX_LOCAL_PROPOSAL_GOAL_BYTES: usize = 2000;

/// Durable pending/terminal proposal in the authenticated local channel.
/// The goal is owner-visible only; external callers get metadata projections.
pub struct LocalAssistantProposal {
    /// Immutable channel (grant) identifier.
    pub connection_id: String,
    /// Stable caller-generated UUID; retries must reuse it.
    pub proposal_id: String,
    /// Approved project identity, never selected by the external request.
    pub project_id: String,
    /// Bound canonical project identity digest.
    pub binding_digest: String,
    /// Fingerprint of the approved public key (provenance).
    pub fingerprint: String,
    /// SHA-256 of exact UTF-8 goal bytes, for idempotent retry.
    pub goal_digest: String,
    /// Untrusted proposal content, not a command or accepted task.
    pub goal: String,
    /// Pending or terminal acknowledgement, dismissal or cancellation.
    pub state: String,
    /// Creation timestamp in Unix milliseconds.
    pub created_at_ms: i64,
    /// Last transition timestamp in Unix milliseconds.
    pub updated_at_ms: i64,
}

fn map_proposal(r: &rusqlite::Row<'_>) -> rusqlite::Result<LocalAssistantProposal> {
    Ok(LocalAssistantProposal {
        connection_id: r.get(0)?,
        proposal_id: r.get(1)?,
        project_id: r.get(2)?,
        binding_digest: r.get(3)?,
        fingerprint: r.get(4)?,
        goal_digest: r.get(5)?,
        goal: r.get(6)?,
        state: r.get(7)?,
        created_at_ms: r.get(8)?,
        updated_at_ms: r.get(9)?,
    })
}

/// Loads one proposal by both grant and proposal UUID.
pub fn local_assistant_proposal(
    c: &Connection,
    grant: &str,
    id: &str,
) -> rusqlite::Result<Option<LocalAssistantProposal>> {
    c.query_row("SELECT connection_id,proposal_id,project_id,binding_digest,fingerprint,goal_digest,goal,state,created_at_ms,updated_at_ms FROM local_assistant_proposals WHERE connection_id=?1 AND proposal_id=?2", params![grant,id], map_proposal).optional()
}

/// Lists a bounded grant's proposals for the local owner, pending first.
pub fn local_assistant_proposals(
    c: &Connection,
    grant: &str,
) -> rusqlite::Result<Vec<LocalAssistantProposal>> {
    let mut statement = c.prepare("SELECT connection_id,proposal_id,project_id,binding_digest,fingerprint,goal_digest,goal,state,created_at_ms,updated_at_ms FROM local_assistant_proposals WHERE connection_id=?1 ORDER BY state='pending' DESC, updated_at_ms DESC, proposal_id LIMIT ?2")?;
    let rows = statement.query_map(
        params![grant, (MAX_LOCAL_PROPOSALS_PER_GRANT + 1) as i64],
        map_proposal,
    )?;
    rows.collect()
}

/// Inserts a new pending proposal if both the retained bound and the single
/// pending slot permit it. Caller holds the transaction and has validated the
/// authenticated active grant, scope and digest. No separate dedup claim is
/// written, and a conflicting identity is not replaced.
pub fn insert_local_assistant_proposal(
    c: &Connection,
    p: &LocalAssistantProposal,
) -> rusqlite::Result<bool> {
    if p.goal.is_empty() || p.goal.len() > MAX_LOCAL_PROPOSAL_GOAL_BYTES || p.state != "pending" {
        return Ok(false);
    }
    Ok(c.execute("INSERT INTO local_assistant_proposals(connection_id,proposal_id,project_id,binding_digest,fingerprint,goal_digest,goal,state,created_at_ms,updated_at_ms) SELECT ?1,?2,?3,?4,?5,?6,?7,'pending',?8,?8 WHERE (SELECT COUNT(*) FROM local_assistant_proposals WHERE connection_id=?1) < ?9 AND NOT EXISTS(SELECT 1 FROM local_assistant_proposals WHERE connection_id=?1 AND state='pending') ON CONFLICT(connection_id,proposal_id) DO NOTHING", params![p.connection_id,p.proposal_id,p.project_id,p.binding_digest,p.fingerprint,p.goal_digest,p.goal,p.created_at_ms,MAX_LOCAL_PROPOSALS_PER_GRANT as i64])? == 1)
}

/// Transitions only a pending proposal into one of three terminal states.
/// Replays/competing decisions are resolved by inspecting the exact row.
pub fn resolve_local_assistant_proposal(
    c: &Connection,
    grant: &str,
    id: &str,
    state: &str,
    now: i64,
) -> rusqlite::Result<bool> {
    if !matches!(state, "reviewed" | "dismissed" | "cancelled") {
        return Ok(false);
    }
    Ok(c.execute("UPDATE local_assistant_proposals SET state=?1,updated_at_ms=?2 WHERE connection_id=?3 AND proposal_id=?4 AND state='pending'", params![state,now,grant,id])? == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_assistant_namespace_listing_is_binary_exact() {
        let c = Connection::open_in_memory().unwrap();
        install_schema(&c).unwrap();
        for id in [
            "local-assistant-lower",
            "LOCAL-ASSISTANT-UPPER",
            "Local-assistant-mixed",
            "ordinary",
        ] {
            assert!(save(
                &c,
                ConnectionInput {
                    id,
                    owner_scope: "owner",
                    connection_json: b"{}",
                    content_hash: "hash",
                    expected_version: 0,
                    idempotency_key: "key",
                    now_ms: 1
                }
            )
            .unwrap());
        }
        assert_eq!(
            local_assistant_ids(&c, 64).unwrap(),
            vec!["local-assistant-lower".to_owned()]
        );
    }

    #[test]
    fn save_and_dedup_are_fenced() {
        let c = Connection::open_in_memory().unwrap();
        install_schema(&c).unwrap();
        let i = ConnectionInput {
            id: "c",
            owner_scope: "o",
            connection_json: b"{}",
            content_hash: "h",
            expected_version: 0,
            idempotency_key: "k",
            now_ms: 1,
        };
        assert!(save(&c, i).unwrap());
        assert!(save(
            &c,
            ConnectionInput {
                expected_version: 1,
                ..i
            }
        )
        .unwrap());
        assert!(claim_message(&c, "c", "m", 1).unwrap());
        assert!(!claim_message(&c, "c", "m", 2).unwrap());
    }

    #[test]
    fn replay_does_not_change_version_and_changed_payload_is_rejected() {
        let c = Connection::open_in_memory().unwrap();
        install_schema(&c).unwrap();
        let initial = ConnectionInput {
            id: "c",
            owner_scope: "owner",
            connection_json: br#"{"state":"pairing"}"#,
            content_hash: "hash-pairing",
            expected_version: 0,
            idempotency_key: "create",
            now_ms: 1,
        };
        assert!(save(&c, initial).unwrap());
        let snapshot = load(&c, "c").unwrap().unwrap();
        assert_eq!(snapshot.version, 1);
        assert!(save(&c, initial).unwrap()); // replay original request
        assert!(!save(
            &c,
            ConnectionInput {
                expected_version: 1,
                connection_json: br#"{"state":"revoked"}"#,
                content_hash: "hash-revoked",
                ..initial
            }
        )
        .unwrap());
        assert!(!save(
            &c,
            ConnectionInput {
                expected_version: 1,
                owner_scope: "other",
                ..initial
            }
        )
        .unwrap());
        assert!(load(&c, "c").unwrap().unwrap() == snapshot);
        let revoked = ConnectionInput {
            expected_version: 1,
            connection_json: br#"{"state":"revoked"}"#,
            content_hash: "hash-revoked",
            idempotency_key: "revoke",
            ..initial
        };
        assert!(save(&c, revoked).unwrap());
        assert!(save(&c, revoked).unwrap());
        assert_eq!(load(&c, "c").unwrap().unwrap().version, 2);
        assert!(!save(&c, initial).unwrap()); // stale original request
    }

    #[test]
    fn oversized_connection_json_is_rejected_before_storage() {
        let c = Connection::open_in_memory().unwrap();
        install_schema(&c).unwrap();
        assert!(!save(
            &c,
            ConnectionInput {
                id: "channel",
                owner_scope: "scope",
                connection_json: &vec![b'x'; MAX_CONNECTION_JSON_BYTES + 1],
                content_hash: "hash",
                expected_version: 0,
                idempotency_key: "key",
                now_ms: 1,
            }
        )
        .unwrap());
        assert!(load(&c, "channel").unwrap().is_none());
    }
}
