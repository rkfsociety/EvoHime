//! Redacted metadata and bounded proof journal for synthetic benchmark turns.
//! The existing Core execution owner computes observations and hashes;
//! this store grants neither tool access nor permission to dispatch a turn.

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

use crate::StorageError;

const MAX_TURNS: u32 = 32;

/// Maximum serialized redacted evidence retained per committed turn.
pub const MAX_SCENARIO_EVIDENCE_BYTES: usize = 64 * 1024;

/// Frozen identity of a synthetic turn. Only opaque IDs and digests are retained.
#[derive(Debug, Clone, Copy)]
pub struct ScenarioTurnKey<'a> {
    /// Existing benchmark run identifier.
    pub run_id: &'a str,
    /// Attempt identifier within that run.
    pub attempt_id: &'a str,
    /// One-based sequential position (including repeats of a graph node).
    pub position: u32,
    /// SHA-256 of the entire frozen scenario snapshot.
    pub snapshot_hash: &'a str,
    /// SHA-256 of the graph node identifier.
    pub turn_hash: &'a str,
    /// SHA-256 of the exact turn input/envelope supplied by the owner.
    pub input_hash: &'a str,
}

/// Immutable evidence of completion; no raw messages or tool outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScenarioTurnEvidence<'a> {
    /// Digest of the committed, typed observation and selected transition.
    pub transition_hash: &'a str,
    /// Digest of the authoritative scoped trace evidence.
    pub trace_hash: &'a str,
    /// Expected next node digest, or None for a terminal transition.
    pub next_turn_hash: Option<&'a str>,
}

/// Latest durable checkpoint for an attempt. A pending turn is ambiguous,
/// not a retry invitation. A committed turn without a next node is terminal.
#[derive(Clone, PartialEq, Eq)]
pub struct ScenarioTurnCheckpoint {
    /// Position of the latest reserved turn.
    pub position: u32,
    /// Frozen snapshot digest.
    pub snapshot_hash: String,
    /// Graph node digest.
    pub turn_hash: String,
    /// Input envelope digest.
    pub input_hash: String,
    /// Committed transition digest, absent for pending.
    pub transition_hash: Option<String>,
    /// Trace evidence digest, absent for pending.
    pub trace_hash: Option<String>,
    /// Expected next node digest; usable only when committed.
    pub next_turn_hash: Option<String>,
    /// Immutable, bounded redacted proof material; legacy rows may lack it.
    pub evidence_json: Option<String>,
}

impl std::fmt::Debug for ScenarioTurnCheckpoint {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ScenarioTurnCheckpoint")
            .field("position", &self.position)
            .field("snapshot_hash", &self.snapshot_hash)
            .field("turn_hash", &self.turn_hash)
            .field("input_hash", &self.input_hash)
            .field("transition_hash", &self.transition_hash)
            .field("trace_hash", &self.trace_hash)
            .field("next_turn_hash", &self.next_turn_hash)
            .field(
                "evidence_bytes",
                &self.evidence_json.as_ref().map(String::len),
            )
            .finish()
    }
}

/// Outcome of an immutable completion write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScenarioTurnCommit {
    /// A pending row transitioned to committed.
    Committed,
    /// The exact completion already exists; no row was changed.
    ExactReplay,
    /// The row is absent, closed, or has different identity/evidence.
    Rejected,
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

fn validate_key(key: ScenarioTurnKey<'_>) -> Result<(), StorageError> {
    if !valid_id(key.run_id)
        || !valid_id(key.attempt_id)
        || !(1..=MAX_TURNS).contains(&key.position)
        || ![key.snapshot_hash, key.turn_hash, key.input_hash]
            .iter()
            .all(|v| valid_digest(v))
    {
        return Err(StorageError::InvalidInput("scenario_turn_identity".into()));
    }
    Ok(())
}

fn evidence_column_ready(connection: &Connection) -> Result<bool, StorageError> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('benchmark_scenario_turns') WHERE name='evidence_json')",
        [], |row| row.get(0),
    )?)
}

pub(super) fn install_schema(connection: &Connection) -> Result<(), StorageError> {
    // Ready schemas take no writer lock. Older current-version installations
    // and validated backup copies gain one nullable column without rewriting rows.
    if evidence_column_ready(connection)? {
        return Ok(());
    }
    // Historical migrations already own a transaction. Preserve that boundary:
    // do not begin or commit a nested transaction on the same connection.
    if !connection.is_autocommit() {
        return install_missing_schema(connection);
    }
    let transaction = Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    install_missing_schema(&transaction)?;
    transaction.commit()?;
    Ok(())
}

fn install_missing_schema(connection: &Connection) -> Result<(), StorageError> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS benchmark_scenario_turns (
            run_id TEXT NOT NULL REFERENCES benchmark_runs(run_id) ON DELETE CASCADE,
            attempt_id TEXT NOT NULL,
            position INTEGER NOT NULL CHECK(position BETWEEN 1 AND 32),
            snapshot_hash TEXT NOT NULL,
            turn_hash TEXT NOT NULL,
            input_hash TEXT NOT NULL,
            transition_hash TEXT,
            trace_hash TEXT,
            next_turn_hash TEXT,
            evidence_json TEXT CHECK(evidence_json IS NULL OR
                (transition_hash IS NOT NULL AND length(CAST(evidence_json AS BLOB)) <= 65536)),
            CHECK((transition_hash IS NULL AND trace_hash IS NULL AND next_turn_hash IS NULL)
               OR (transition_hash IS NOT NULL AND trace_hash IS NOT NULL)),
            CHECK(position < 32 OR next_turn_hash IS NULL),
            PRIMARY KEY(run_id, attempt_id, position)
         );",
    )?;
    // Recheck under the writer lock: another startup may have installed it.
    if !evidence_column_ready(connection)? {
        connection.execute_batch(
            "ALTER TABLE benchmark_scenario_turns ADD COLUMN evidence_json TEXT
             CHECK(evidence_json IS NULL OR
                (transition_hash IS NOT NULL AND length(CAST(evidence_json AS BLOB)) <= 65536));",
        )?;
    }
    Ok(())
}

/// Atomically reserves the next turn before dispatch. Only a true return
/// authorizes the caller to proceed with its already-authorized synthetic turn.
/// A false return (including an exact duplicate pending row) must not dispatch.
pub fn begin_scenario_turn(
    connection: &Connection,
    key: ScenarioTurnKey<'_>,
) -> Result<bool, StorageError> {
    validate_key(key)?;
    Ok(connection.execute(
        "INSERT INTO benchmark_scenario_turns(run_id,attempt_id,position,snapshot_hash,turn_hash,input_hash)
         SELECT ?1,?2,?3,?4,?5,?6
         WHERE EXISTS(SELECT 1 FROM benchmark_runs WHERE run_id=?1 AND state='running')
           AND NOT EXISTS(SELECT 1 FROM benchmark_attempts WHERE run_id=?1 AND attempt_id=?2)
           AND (?3=1 OR EXISTS(
             SELECT 1 FROM benchmark_scenario_turns
             WHERE run_id=?1 AND attempt_id=?2 AND position=?3-1 AND snapshot_hash=?4
               AND transition_hash IS NOT NULL AND trace_hash IS NOT NULL AND next_turn_hash=?5))
           AND (SELECT COUNT(*) FROM benchmark_scenario_turns WHERE run_id=?1 AND attempt_id=?2)=?3-1
         ON CONFLICT(run_id,attempt_id,position) DO NOTHING",
        params![key.run_id,key.attempt_id,key.position,key.snapshot_hash,key.turn_hash,key.input_hash],
    )? == 1)
}

/// Commits evidence exactly once. A changed replay is rejected; a closed run
/// or finalized attempt cannot acquire new evidence. Call only for a turn the
/// current owner successfully reserved and executed, never to resolve a crash.
pub fn commit_scenario_turn(
    connection: &Connection,
    key: ScenarioTurnKey<'_>,
    evidence: ScenarioTurnEvidence<'_>,
) -> Result<ScenarioTurnCommit, StorageError> {
    commit_inner(connection, key, evidence, None)
}

/// Atomically commits redacted proof material with its immutable digests.
/// The trusted Core owner validates the typed payload and provenance; this
/// storage boundary limits bytes and rejects non-object JSON. Metadata-only
/// legacy commits cannot be retroactively populated or replaced.
pub fn commit_scenario_turn_with_evidence(
    connection: &Connection,
    key: ScenarioTurnKey<'_>,
    evidence: ScenarioTurnEvidence<'_>,
    evidence_json: &str,
) -> Result<ScenarioTurnCommit, StorageError> {
    if evidence_json.len() > MAX_SCENARIO_EVIDENCE_BYTES
        || !serde_json::from_str::<serde_json::Value>(evidence_json)
            .is_ok_and(|value| value.is_object())
    {
        return Err(StorageError::InvalidInput(
            "scenario_evidence_payload".into(),
        ));
    }
    commit_inner(connection, key, evidence, Some(evidence_json))
}

fn commit_inner(
    connection: &Connection,
    key: ScenarioTurnKey<'_>,
    evidence: ScenarioTurnEvidence<'_>,
    evidence_json: Option<&str>,
) -> Result<ScenarioTurnCommit, StorageError> {
    validate_key(key)?;
    if !valid_digest(evidence.transition_hash)
        || !valid_digest(evidence.trace_hash)
        || evidence
            .next_turn_hash
            .is_some_and(|hash| !valid_digest(hash))
        || (key.position == MAX_TURNS && evidence.next_turn_hash.is_some())
    {
        return Err(StorageError::InvalidInput("scenario_turn_evidence".into()));
    }
    let bindings = params![
        key.run_id,
        key.attempt_id,
        key.position,
        key.snapshot_hash,
        key.turn_hash,
        key.input_hash,
        evidence.transition_hash,
        evidence.trace_hash,
        evidence.next_turn_hash,
        evidence_json
    ];
    if connection.execute(
        "UPDATE benchmark_scenario_turns SET transition_hash=?7,trace_hash=?8,next_turn_hash=?9,evidence_json=?10
         WHERE run_id=?1 AND attempt_id=?2 AND position=?3 AND snapshot_hash=?4 AND turn_hash=?5 AND input_hash=?6
           AND transition_hash IS NULL AND trace_hash IS NULL AND evidence_json IS NULL
           AND EXISTS(SELECT 1 FROM benchmark_runs WHERE run_id=?1 AND state='running')
           AND NOT EXISTS(SELECT 1 FROM benchmark_attempts WHERE run_id=?1 AND attempt_id=?2)",
        bindings,
    )? == 1 {
        return Ok(ScenarioTurnCommit::Committed);
    }
    let exact: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM benchmark_scenario_turns
         WHERE run_id=?1 AND attempt_id=?2 AND position=?3 AND snapshot_hash=?4 AND turn_hash=?5 AND input_hash=?6
           AND transition_hash=?7 AND trace_hash=?8 AND next_turn_hash IS ?9 AND evidence_json IS ?10)",
        bindings,
        |row| row.get(0),
    )?;
    Ok(if exact {
        ScenarioTurnCommit::ExactReplay
    } else {
        ScenarioTurnCommit::Rejected
    })
}

/// Reads the latest checkpoint of precisely one attempt, rejecting snapshot
/// mismatch instead of presenting it as an empty/new attempt.
pub fn latest_scenario_turn(
    connection: &Connection,
    run_id: &str,
    attempt_id: &str,
    snapshot_hash: &str,
) -> Result<Option<ScenarioTurnCheckpoint>, StorageError> {
    if !valid_id(run_id) || !valid_id(attempt_id) || !valid_digest(snapshot_hash) {
        return Err(StorageError::InvalidInput("scenario_turn_identity".into()));
    }
    let latest = connection.query_row(
        "SELECT position,snapshot_hash,turn_hash,input_hash,transition_hash,trace_hash,next_turn_hash,
                CASE WHEN length(CAST(evidence_json AS BLOB)) <= 65536 THEN evidence_json END,
                COALESCE(length(CAST(evidence_json AS BLOB)) > 65536,0)
         FROM benchmark_scenario_turns WHERE run_id=?1 AND attempt_id=?2 ORDER BY position DESC LIMIT 1",
        params![run_id, attempt_id],
        |row| Ok((ScenarioTurnCheckpoint {
            position: row.get(0)?, snapshot_hash: row.get(1)?, turn_hash: row.get(2)?, input_hash: row.get(3)?,
            transition_hash: row.get(4)?, trace_hash: row.get(5)?, next_turn_hash: row.get(6)?,
            evidence_json: row.get(7)?,
        }, row.get::<_, bool>(8)?)),
    ).optional()?;
    if latest.as_ref().is_some_and(|(_, oversized)| *oversized) {
        return Err(StorageError::InvalidRecovery(
            "scenario_evidence_payload".into(),
        ));
    }
    let latest = latest.map(|(row, _)| row);
    if latest
        .as_ref()
        .is_some_and(|row| row.snapshot_hash != snapshot_hash)
    {
        return Err(StorageError::InvalidRecovery(
            "scenario_snapshot_mismatch".into(),
        ));
    }
    Ok(latest)
}

/// Reads one attempt's bounded, contiguous history in a single SQLite query.
/// No row from another run/attempt is consulted, and a mismatched snapshot,
/// gap or oversized payload fails closed rather than truncating the chain.
pub fn scenario_turn_history(
    connection: &Connection,
    run_id: &str,
    attempt_id: &str,
    snapshot_hash: &str,
) -> Result<Vec<ScenarioTurnCheckpoint>, StorageError> {
    if !valid_id(run_id) || !valid_id(attempt_id) || !valid_digest(snapshot_hash) {
        return Err(StorageError::InvalidInput("scenario_turn_identity".into()));
    }
    let mut statement = connection.prepare(
        "SELECT position,snapshot_hash,turn_hash,input_hash,transition_hash,trace_hash,next_turn_hash,
                CASE WHEN length(CAST(evidence_json AS BLOB)) <= 65536 THEN evidence_json END,
                COALESCE(length(CAST(evidence_json AS BLOB)) > 65536,0)
         FROM benchmark_scenario_turns WHERE run_id=?1 AND attempt_id=?2
         ORDER BY position ASC LIMIT 33",
    )?;
    let mut rows = statement.query(params![run_id, attempt_id])?;
    let mut history = Vec::new();
    while let Some(row) = rows.next()? {
        let checkpoint = ScenarioTurnCheckpoint {
            position: row.get(0)?,
            snapshot_hash: row.get(1)?,
            turn_hash: row.get(2)?,
            input_hash: row.get(3)?,
            transition_hash: row.get(4)?,
            trace_hash: row.get(5)?,
            next_turn_hash: row.get(6)?,
            evidence_json: row.get(7)?,
        };
        if history.len() >= MAX_TURNS as usize
            || checkpoint.position as usize != history.len() + 1
            || checkpoint.snapshot_hash != snapshot_hash
            || row.get::<_, bool>(8)?
        {
            return Err(StorageError::InvalidRecovery(
                "scenario_turn_history".into(),
            ));
        }
        history.push(checkpoint);
    }
    Ok(history)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::benchmark_store::{install_schema, save_report, save_run};

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const C: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    const D: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
    fn key(position: u32, turn_hash: &str) -> ScenarioTurnKey<'_> {
        ScenarioTurnKey {
            run_id: "run",
            attempt_id: "attempt",
            position,
            snapshot_hash: A,
            turn_hash,
            input_hash: C,
        }
    }
    fn evidence(next: Option<&str>) -> ScenarioTurnEvidence<'_> {
        ScenarioTurnEvidence {
            transition_hash: D,
            trace_hash: C,
            next_turn_hash: next,
        }
    }
    fn setup(connection: &Connection) {
        install_schema(connection).unwrap();
        assert!(save_run(connection, "run", "suite", "v1", "{}", "running", 1).unwrap());
    }

    #[test]
    fn pending_survives_reopen_and_cannot_be_redispatched() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("turns.db");
        let connection = Connection::open(&path).unwrap();
        setup(&connection);
        assert!(begin_scenario_turn(&connection, key(1, B)).unwrap());
        drop(connection);
        let reopened = Connection::open(&path).unwrap();
        let row = latest_scenario_turn(&reopened, "run", "attempt", A)
            .unwrap()
            .unwrap();
        assert_eq!(row.position, 1);
        assert!(row.transition_hash.is_none());
        assert!(!begin_scenario_turn(&reopened, key(1, B)).unwrap());
        assert!(!begin_scenario_turn(&reopened, key(2, C)).unwrap());
        assert!(latest_scenario_turn(&reopened, "run", "attempt", D).is_err());
    }

    #[test]
    fn only_exact_commit_replays_and_next_turn_requires_matching_identity() {
        let connection = Connection::open_in_memory().unwrap();
        setup(&connection);
        assert!(!begin_scenario_turn(&connection, key(2, C)).unwrap());
        assert!(begin_scenario_turn(&connection, key(1, B)).unwrap());
        assert_eq!(
            commit_scenario_turn(&connection, key(1, B), evidence(Some(C))).unwrap(),
            ScenarioTurnCommit::Committed
        );
        assert_eq!(
            commit_scenario_turn(&connection, key(1, B), evidence(Some(C))).unwrap(),
            ScenarioTurnCommit::ExactReplay
        );
        assert_eq!(
            commit_scenario_turn(&connection, key(1, B), evidence(Some(D))).unwrap(),
            ScenarioTurnCommit::Rejected
        );
        assert_eq!(
            commit_scenario_turn(&connection, key(1, C), evidence(Some(C))).unwrap(),
            ScenarioTurnCommit::Rejected
        );
        assert!(!begin_scenario_turn(&connection, key(2, D)).unwrap());
        assert!(!begin_scenario_turn(
            &connection,
            ScenarioTurnKey {
                snapshot_hash: D,
                ..key(2, C)
            }
        )
        .unwrap());
        assert!(begin_scenario_turn(&connection, key(2, C)).unwrap());
        assert_eq!(
            commit_scenario_turn(&connection, key(2, C), evidence(None)).unwrap(),
            ScenarioTurnCommit::Committed
        );
        assert!(!begin_scenario_turn(&connection, key(3, C)).unwrap());
        assert!(latest_scenario_turn(&connection, "run", "other", A)
            .unwrap()
            .is_none());
    }

    #[test]
    fn bounded_sequence_and_closed_run_cannot_gain_new_evidence() {
        let connection = Connection::open_in_memory().unwrap();
        setup(&connection);
        for position in 1..=32 {
            assert!(begin_scenario_turn(&connection, key(position, B)).unwrap());
            if position == 32 {
                assert!(
                    commit_scenario_turn(&connection, key(position, B), evidence(Some(B))).is_err()
                );
            }
            assert_eq!(
                commit_scenario_turn(
                    &connection,
                    key(position, B),
                    evidence((position < 32).then_some(B))
                )
                .unwrap(),
                ScenarioTurnCommit::Committed
            );
        }
        assert!(begin_scenario_turn(&connection, key(33, B)).is_err());
        let other = ScenarioTurnKey {
            attempt_id: "other",
            ..key(1, B)
        };
        assert!(begin_scenario_turn(&connection, other).unwrap());
        assert!(save_report(&connection, "run", "{}", "cancelled", 2).unwrap());
        assert_eq!(
            commit_scenario_turn(&connection, other, evidence(None)).unwrap(),
            ScenarioTurnCommit::Rejected
        );
        assert!(!begin_scenario_turn(
            &connection,
            ScenarioTurnKey {
                attempt_id: "third",
                ..key(1, B)
            }
        )
        .unwrap());
    }
    #[test]
    fn retained_payload_commit_is_atomic_bounded_and_immutable() {
        let connection = Connection::open_in_memory().unwrap();
        setup(&connection);
        assert!(begin_scenario_turn(&connection, key(1, B)).unwrap());
        let too_large = format!(
            "{{\"trace\":\"{}\"}}",
            "x".repeat(MAX_SCENARIO_EVIDENCE_BYTES)
        );
        assert!(commit_scenario_turn_with_evidence(
            &connection,
            key(1, B),
            evidence(Some(C)),
            &too_large
        )
        .is_err());
        let pending = latest_scenario_turn(&connection, "run", "attempt", A)
            .unwrap()
            .unwrap();
        assert!(pending.transition_hash.is_none());
        assert!(pending.evidence_json.is_none());
        assert_eq!(
            commit_scenario_turn_with_evidence(&connection, key(1, B), evidence(Some(C)), "{}")
                .unwrap(),
            ScenarioTurnCommit::Committed
        );
        assert_eq!(
            commit_scenario_turn_with_evidence(&connection, key(1, B), evidence(Some(C)), "{}")
                .unwrap(),
            ScenarioTurnCommit::ExactReplay
        );
        assert_eq!(
            commit_scenario_turn_with_evidence(
                &connection,
                key(1, B),
                evidence(Some(C)),
                "{\"changed\":true}"
            )
            .unwrap(),
            ScenarioTurnCommit::Rejected
        );
        assert_eq!(
            commit_scenario_turn(&connection, key(1, B), evidence(Some(C))).unwrap(),
            ScenarioTurnCommit::Rejected
        );
        assert_eq!(
            latest_scenario_turn(&connection, "run", "attempt", A)
                .unwrap()
                .unwrap()
                .evidence_json
                .as_deref(),
            Some("{}")
        );
    }

    #[test]
    fn additive_column_migrates_existing_digest_only_rows_without_overwriting() {
        let connection = Connection::open_in_memory().unwrap();
        setup(&connection);
        connection
            .execute_batch(
                "DROP TABLE benchmark_scenario_turns;
            CREATE TABLE benchmark_scenario_turns(
              run_id TEXT NOT NULL, attempt_id TEXT NOT NULL, position INTEGER NOT NULL,
              snapshot_hash TEXT NOT NULL, turn_hash TEXT NOT NULL, input_hash TEXT NOT NULL,
              transition_hash TEXT, trace_hash TEXT, next_turn_hash TEXT,
              PRIMARY KEY(run_id,attempt_id,position));",
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO benchmark_scenario_turns VALUES ('run','attempt',1,?1,?2,?3,?4,?3,?3)",
                params![A, B, C, D],
            )
            .unwrap();
        install_schema(&connection).unwrap();
        install_schema(&connection).unwrap();
        let row = latest_scenario_turn(&connection, "run", "attempt", A)
            .unwrap()
            .unwrap();
        assert_eq!(row.transition_hash.as_deref(), Some(D));
        assert_eq!(row.evidence_json, None);
        assert_eq!(
            commit_scenario_turn_with_evidence(&connection, key(1, B), evidence(Some(C)), "{}")
                .unwrap(),
            ScenarioTurnCommit::Rejected
        );
        assert!(begin_scenario_turn(&connection, key(2, C)).unwrap());
    }
    #[test]
    fn caller_owned_migration_transaction_can_install_new_schema_and_commit() {
        let connection = Connection::open_in_memory().unwrap();
        connection.pragma_update(None, "user_version", 41).unwrap();
        let migration = connection.unchecked_transaction().unwrap();
        crate::migrations::v042::apply(&migration, 41).unwrap();
        assert!(!migration.is_autocommit());
        assert!(save_run(&migration, "run", "suite", "v1", "{}", "running", 1).unwrap());
        migration.commit().unwrap();
        let version: u32 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 42);
        assert!(evidence_column_ready(&connection).unwrap());
        assert!(begin_scenario_turn(&connection, key(1, B)).unwrap());
    }

    #[test]
    fn schema_install_respects_caller_rollback_instead_of_committing_it() {
        let connection = Connection::open_in_memory().unwrap();
        connection.pragma_update(None, "user_version", 41).unwrap();
        {
            let migration = connection.unchecked_transaction().unwrap();
            crate::migrations::v042::apply(&migration, 41).unwrap();
            assert!(evidence_column_ready(&migration).unwrap());
            assert!(!migration.is_autocommit());
            migration.rollback().unwrap();
        }
        let version: u32 = connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 41);
        assert!(!evidence_column_ready(&connection).unwrap());
        setup(&connection);
        assert!(begin_scenario_turn(&connection, key(1, B)).unwrap());
    }

    #[test]
    fn additive_column_in_caller_transaction_rolls_back_without_losing_old_rows() {
        let connection = Connection::open_in_memory().unwrap();
        setup(&connection);
        connection
            .execute_batch(
                "DROP TABLE benchmark_scenario_turns;
            CREATE TABLE benchmark_scenario_turns(
              run_id TEXT NOT NULL, attempt_id TEXT NOT NULL, position INTEGER NOT NULL,
              snapshot_hash TEXT NOT NULL, turn_hash TEXT NOT NULL, input_hash TEXT NOT NULL,
              transition_hash TEXT, trace_hash TEXT, next_turn_hash TEXT,
              PRIMARY KEY(run_id,attempt_id,position));",
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO benchmark_scenario_turns VALUES ('run','attempt',1,?1,?2,?3,?4,?3,?3)",
                params![A, B, C, D],
            )
            .unwrap();
        {
            let migration = connection.unchecked_transaction().unwrap();
            install_schema(&migration).unwrap();
            assert!(evidence_column_ready(&migration).unwrap());
            migration.rollback().unwrap();
        }
        assert!(!evidence_column_ready(&connection).unwrap());
        install_schema(&connection).unwrap();
        let row = latest_scenario_turn(&connection, "run", "attempt", A)
            .unwrap()
            .unwrap();
        assert_eq!(row.transition_hash.as_deref(), Some(D));
        assert!(row.evidence_json.is_none());
    }
    #[test]
    fn history_is_contiguous_and_checks_every_snapshot_not_only_latest() {
        let connection = Connection::open_in_memory().unwrap();
        setup(&connection);
        assert!(begin_scenario_turn(&connection, key(1, B)).unwrap());
        assert_eq!(
            commit_scenario_turn(&connection, key(1, B), evidence(Some(C))).unwrap(),
            ScenarioTurnCommit::Committed
        );
        assert!(begin_scenario_turn(&connection, key(2, C)).unwrap());
        assert_eq!(
            scenario_turn_history(&connection, "run", "attempt", A)
                .unwrap()
                .len(),
            2
        );
        assert!(scenario_turn_history(&connection, "run", "other", A)
            .unwrap()
            .is_empty());
        connection
            .execute(
                "UPDATE benchmark_scenario_turns SET snapshot_hash=?1 WHERE position=1",
                [D],
            )
            .unwrap();
        assert!(scenario_turn_history(&connection, "run", "attempt", A).is_err());
        connection
            .execute("DELETE FROM benchmark_scenario_turns WHERE position=1", [])
            .unwrap();
        assert!(scenario_turn_history(&connection, "run", "attempt", A).is_err());
    }
}
