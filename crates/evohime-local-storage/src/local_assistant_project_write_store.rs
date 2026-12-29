//! Closed persistence prerequisite for a future owner-authorized project write
//! capability. No external operation or runtime permission consumes this store.
//! A matching receipt is necessary, never sufficient, for a filesystem write.

use rusqlite::{params, Connection, OptionalExtension, Transaction};

const MAX_PER_CONNECTION: u32 = 64;
const MAX_RECORDS: u32 = 4096;

/// Exact identity and policy snapshot independently verified by trusted Core.
/// The caller must attest the current owner Shell membership and permission,
/// validate the active parent grant, and establish the policy epoch under the
/// same synchronization used by policy changes and filesystem mutation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteBinding<'a> {
    /// Exact ordinary local assistant connection, not a model identity.
    pub connection_id: &'a str,
    /// Current parent full-control grant revision.
    pub parent_revision: u64,
    /// Native registered Shell project, not a workspace path supplied by a model.
    pub project_id: &'a str,
    /// Version of the native project registration.
    pub project_version: i64,
    /// Canonical native project identity digest.
    pub identity_digest: &'a str,
    /// Durable, monotone owner-policy generation (prevents an ABA mode change).
    pub owner_policy_epoch: u64,
    /// Digest of the canonical, owner-attested bounded source-write policy.
    pub owner_policy_digest: &'a str,
}

fn positive(value: u64) -> bool {
    value > 0 && value <= i64::MAX as u64
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn valid_key(connection: &str, project: &str) -> bool {
    let Some(suffix) = connection.strip_prefix("local-assistant-") else {
        return false;
    };
    uuid::Uuid::parse_str(suffix).ok().is_some_and(|id| {
        id.get_version_num() == 4
            && id.get_variant() == uuid::Variant::RFC4122
            && id.to_string() == suffix
    }) && project
        .strip_prefix("shell-project-")
        .is_some_and(valid_digest)
}

fn valid_binding(binding: WriteBinding<'_>) -> bool {
    valid_key(binding.connection_id, binding.project_id)
        && positive(binding.parent_revision)
        && binding.project_version > 0
        && positive(binding.owner_policy_epoch)
        && valid_digest(binding.identity_digest)
        && valid_digest(binding.owner_policy_digest)
}

/// Creates only the dedicated capability table. Installation does not grant
/// anything, migrate old scopes, or enable any operation.
pub fn install_schema(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS local_assistant_project_write_grants (
            connection_id TEXT NOT NULL,
            project_id TEXT NOT NULL,
            revision INTEGER NOT NULL CHECK(revision > 0),
            enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
            parent_revision INTEGER,
            project_version INTEGER,
            identity_digest TEXT,
            owner_policy_epoch INTEGER,
            owner_policy_digest TEXT,
            expires_at_ms INTEGER,
            updated_at_ms INTEGER NOT NULL,
            PRIMARY KEY(connection_id,project_id),
            CHECK(
                (enabled=0 AND parent_revision IS NULL AND project_version IS NULL
                    AND identity_digest IS NULL AND owner_policy_epoch IS NULL
                    AND owner_policy_digest IS NULL AND expires_at_ms IS NULL)
                OR
                (enabled=1 AND parent_revision IS NOT NULL AND parent_revision>0
                    AND project_version IS NOT NULL AND project_version>0
                    AND identity_digest IS NOT NULL AND length(identity_digest)=64
                    AND owner_policy_epoch IS NOT NULL AND owner_policy_epoch>0
                    AND owner_policy_digest IS NOT NULL AND length(owner_policy_digest)=64
                    AND expires_at_ms IS NOT NULL AND expires_at_ms>updated_at_ms)
            )
        )",
    )
}

/// Returns the stored capability revision, including revoked tombstones.
/// Zero denotes no prior revision. Invalid identifiers cannot be looked up.
pub fn revision(db: &Connection, connection: &str, project: &str) -> rusqlite::Result<Option<u64>> {
    if !valid_key(connection, project) {
        return Ok(None);
    }
    let stored = db
        .query_row(
            "SELECT revision FROM local_assistant_project_write_grants
             WHERE connection_id=?1 AND project_id=?2",
            params![connection, project],
            |row| row.get::<_, u64>(0),
        )
        .optional()?;
    Ok(Some(stored.unwrap_or(0)))
}

fn capacity_available(db: &Connection, connection: &str) -> rusqlite::Result<bool> {
    let (all, own): (u32, u32) = db.query_row(
        "SELECT COUNT(*),COUNT(CASE WHEN connection_id=?1 THEN 1 END)
         FROM local_assistant_project_write_grants",
        [connection],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(all < MAX_RECORDS && own < MAX_PER_CONNECTION)
}

/// Records an explicit trusted owner decision with compare-and-set semantics.
/// The caller must use an immediate transaction, under the owner-policy gate,
/// after independently verifying the live parent grant, current membership and
/// a separately attested source-write permission. Policy expiry cannot extend
/// the parent grant. This function intentionally has no external IPC route.
pub fn grant(
    tx: &Transaction<'_>,
    binding: WriteBinding<'_>,
    expected_revision: u64,
    now_ms: i64,
    expires_at_ms: i64,
    parent_expires_at_ms: i64,
) -> rusqlite::Result<Option<u64>> {
    let Some(next) = expected_revision.checked_add(1).filter(|n| positive(*n)) else {
        return Ok(None);
    };
    if !valid_binding(binding)
        || now_ms < 0
        || expires_at_ms <= now_ms
        || expires_at_ms > parent_expires_at_ms
        || revision(tx, binding.connection_id, binding.project_id)? != Some(expected_revision)
    {
        return Ok(None);
    }
    if expected_revision == 0 && !capacity_available(tx, binding.connection_id)? {
        return Ok(None);
    }
    // A changed/missing parent storage record must fail even if the caller
    // accidentally supplies a stale parent snapshot. Active state, key and
    // attestation are additionally checked by Core, not by this storage layer.
    let affected = tx.execute(
        "INSERT INTO local_assistant_project_write_grants
         (connection_id,project_id,revision,enabled,parent_revision,project_version,identity_digest,
          owner_policy_epoch,owner_policy_digest,expires_at_ms,updated_at_ms)
         SELECT ?1,?2,?3,1,?4,?5,?6,?7,?8,?9,?10
         WHERE EXISTS(SELECT 1 FROM remote_conversation_channels
                      WHERE connection_id=?1 AND version=?4)
         ON CONFLICT(connection_id,project_id) DO UPDATE SET
          revision=excluded.revision,enabled=1,parent_revision=excluded.parent_revision,
          project_version=excluded.project_version,identity_digest=excluded.identity_digest,
          owner_policy_epoch=excluded.owner_policy_epoch,owner_policy_digest=excluded.owner_policy_digest,
          expires_at_ms=excluded.expires_at_ms,updated_at_ms=excluded.updated_at_ms
         WHERE local_assistant_project_write_grants.revision=?11
           AND local_assistant_project_write_grants.updated_at_ms<=excluded.updated_at_ms",
        params![
            binding.connection_id, binding.project_id, next, binding.parent_revision,
            binding.project_version, binding.identity_digest, binding.owner_policy_epoch,
            binding.owner_policy_digest, expires_at_ms, now_ms, expected_revision,
        ],
    )?;
    Ok((affected == 1).then_some(next))
}

/// Revokes the exact project capability revision. No live parent grant is
/// required to revoke. Tombstones intentionally remain, including a decision
/// made before the first grant, so old expected revisions cannot be revived.
/// Use an immediate transaction under the same owner-policy gate as grants.
pub fn revoke(
    tx: &Transaction<'_>,
    connection: &str,
    project: &str,
    expected_revision: u64,
    now_ms: i64,
) -> rusqlite::Result<Option<u64>> {
    let Some(next) = expected_revision.checked_add(1).filter(|n| positive(*n)) else {
        return Ok(None);
    };
    if now_ms < 0 || revision(tx, connection, project)? != Some(expected_revision) {
        return Ok(None);
    }
    if expected_revision == 0 && !capacity_available(tx, connection)? {
        return Ok(None);
    }
    let affected = tx.execute(
        "INSERT INTO local_assistant_project_write_grants
         (connection_id,project_id,revision,enabled,updated_at_ms)
         VALUES (?1,?2,?3,0,?4)
         ON CONFLICT(connection_id,project_id) DO UPDATE SET revision=excluded.revision,
          enabled=0,parent_revision=NULL,project_version=NULL,identity_digest=NULL,
          owner_policy_epoch=NULL,owner_policy_digest=NULL,expires_at_ms=NULL,
          updated_at_ms=excluded.updated_at_ms
         WHERE local_assistant_project_write_grants.revision=?5
           AND local_assistant_project_write_grants.updated_at_ms<=excluded.updated_at_ms",
        params![connection, project, next, now_ms, expected_revision],
    )?;
    Ok((affected == 1).then_some(next))
}

/// Checks an immutable admitted receipt against the independently re-attested
/// current binding and the current parent storage revision. This is a storage
/// consistency check, NOT an authorization function. A future caller must
/// also validate the signed request, active parent grant, actual project policy,
/// canonical path and exact permitted tool, and hold the mutation/owner-policy
/// gate through the filesystem operation.
pub fn receipt_matches(
    db: &Connection,
    binding: WriteBinding<'_>,
    receipt_revision: u64,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    if !valid_binding(binding) || !positive(receipt_revision) || now_ms < 0 {
        return Ok(false);
    }
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_assistant_project_write_grants AS g
         JOIN remote_conversation_channels AS p ON p.connection_id=g.connection_id
         WHERE g.connection_id=?1 AND g.project_id=?2 AND g.revision=?3 AND g.enabled=1
           AND g.parent_revision=?4 AND p.version=?4 AND g.project_version=?5
           AND g.identity_digest=?6 AND g.owner_policy_epoch=?7 AND g.owner_policy_digest=?8
           AND g.expires_at_ms>?9 AND g.updated_at_ms<=?9)",
        params![
            binding.connection_id,
            binding.project_id,
            receipt_revision,
            binding.parent_revision,
            binding.project_version,
            binding.identity_digest,
            binding.owner_policy_epoch,
            binding.owner_policy_digest,
            now_ms,
        ],
        |row| row.get(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::TransactionBehavior;

    const CONNECTION: &str = "local-assistant-5fc0f28f-e093-4cf1-8d03-1d92b2ad1584";
    const PROJECT: &str =
        "shell-project-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OTHER_PROJECT: &str =
        "shell-project-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const ID: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    const POLICY: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
    const DIFFERENT: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

    fn binding() -> WriteBinding<'static> {
        WriteBinding {
            connection_id: CONNECTION,
            parent_revision: 3,
            project_id: PROJECT,
            project_version: 7,
            identity_digest: ID,
            owner_policy_epoch: 2,
            owner_policy_digest: POLICY,
        }
    }

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        crate::remote_conversation_channels_store::install_schema(&db).unwrap();
        install_schema(&db).unwrap();
        db.execute(
            "INSERT INTO remote_conversation_channels
             (connection_id,owner_scope,connection_json,content_hash,version,idempotency_key,updated_at_ms)
             VALUES (?1,'fixture',X'00','fixture',3,'fixture',1)",
            [CONNECTION],
        ).unwrap();
        db
    }

    fn set(db: &mut Connection, b: WriteBinding<'_>, expected: u64) -> Option<u64> {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        let now = if expected >= 3 { 12 } else { 10 };
        let result = grant(&tx, b, expected, now, 100, 200).unwrap();
        tx.commit().unwrap();
        result
    }

    #[test]
    fn old_grants_and_wrong_project_have_no_write_receipt() {
        let mut db = db();
        let b = binding();
        assert_eq!(revision(&db, CONNECTION, PROJECT).unwrap(), Some(0));
        assert!(!receipt_matches(&db, b, 1, 10).unwrap());
        assert_eq!(set(&mut db, b, 0), Some(1));
        assert!(receipt_matches(&db, b, 1, 10).unwrap());
        assert!(!receipt_matches(
            &db,
            WriteBinding {
                project_id: OTHER_PROJECT,
                ..b
            },
            1,
            10
        )
        .unwrap());
        assert!(!receipt_matches(&db, b, 1, 100).unwrap());
        assert!(!receipt_matches(&db, b, 1, 9).unwrap());
    }

    #[test]
    fn cas_revocation_tombstone_and_regrant_never_revive_old_receipt() {
        let mut db = db();
        let b = binding();
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(revoke(&tx, CONNECTION, PROJECT, 0, 1).unwrap(), Some(1));
        tx.commit().unwrap();
        assert_eq!(set(&mut db, b, 0), None);
        assert_eq!(set(&mut db, b, 1), Some(2));
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(revoke(&tx, CONNECTION, PROJECT, 1, 11).unwrap(), None);
        assert_eq!(revoke(&tx, CONNECTION, PROJECT, 2, 11).unwrap(), Some(3));
        tx.commit().unwrap();
        assert!(!receipt_matches(&db, b, 2, 12).unwrap());
        assert_eq!(set(&mut db, b, 2), None);
        assert_eq!(set(&mut db, b, 3), Some(4));
        assert!(!receipt_matches(&db, b, 2, 12).unwrap());
        assert!(receipt_matches(&db, b, 4, 12).unwrap());
    }

    #[test]
    fn changed_parent_project_or_policy_epoch_invalidates_exact_receipt() {
        let mut db = db();
        let b = binding();
        assert_eq!(set(&mut db, b, 0), Some(1));
        for other in [
            WriteBinding {
                parent_revision: 4,
                ..b
            },
            WriteBinding {
                project_version: 8,
                ..b
            },
            WriteBinding {
                identity_digest: DIFFERENT,
                ..b
            },
            WriteBinding {
                owner_policy_epoch: 3,
                ..b
            },
            WriteBinding {
                owner_policy_digest: DIFFERENT,
                ..b
            },
        ] {
            assert!(!receipt_matches(&db, other, 1, 10).unwrap());
        }
        db.execute(
            "UPDATE remote_conversation_channels SET version=4 WHERE connection_id=?1",
            [CONNECTION],
        )
        .unwrap();
        assert!(!receipt_matches(&db, b, 1, 10).unwrap());
        assert_eq!(set(&mut db, b, 1), None);
        let fresh = WriteBinding {
            parent_revision: 4,
            owner_policy_epoch: 3,
            ..b
        };
        assert_eq!(set(&mut db, fresh, 1), Some(2));
        assert!(!receipt_matches(&db, fresh, 1, 10).unwrap());
        assert!(receipt_matches(&db, fresh, 2, 10).unwrap());
    }

    #[test]
    fn rejects_bad_identity_expiry_overflow_and_missing_parent() {
        let mut db = db();
        let b = binding();
        assert_eq!(
            set(
                &mut db,
                WriteBinding {
                    identity_digest: "bad",
                    ..b
                },
                0
            ),
            None
        );
        assert_eq!(
            set(
                &mut db,
                WriteBinding {
                    project_id: "foo",
                    ..b
                },
                0
            ),
            None
        );
        assert_eq!(
            set(
                &mut db,
                WriteBinding {
                    owner_policy_epoch: 0,
                    ..b
                },
                0
            ),
            None
        );
        assert_eq!(set(&mut db, b, u64::MAX), None);
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(grant(&tx, b, 0, 10, 201, 200).unwrap(), None);
        assert_eq!(grant(&tx, b, 0, 10, 10, 200).unwrap(), None);
        tx.commit().unwrap();
        db.execute(
            "DELETE FROM remote_conversation_channels WHERE connection_id=?1",
            [CONNECTION],
        )
        .unwrap();
        assert_eq!(set(&mut db, b, 0), None);
    }

    #[test]
    fn bound_tombstones_are_retained_without_eviction() {
        let mut db = db();
        for index in 0..MAX_PER_CONNECTION {
            let project = format!("shell-project-{index:064x}");
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            assert_eq!(revoke(&tx, CONNECTION, &project, 0, 1).unwrap(), Some(1));
            tx.commit().unwrap();
        }
        assert_eq!(set(&mut db, binding(), 0), None);
        let project = format!("shell-project-{:064x}", 0);
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(revoke(&tx, CONNECTION, &project, 1, 2).unwrap(), Some(2));
        tx.commit().unwrap();
        assert_eq!(revision(&db, CONNECTION, &project).unwrap(), Some(2));
    }
}
