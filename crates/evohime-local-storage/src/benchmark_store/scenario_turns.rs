//! Metadata-only journal for bounded synthetic benchmark turns.
//! The existing Core execution owner computes observations and hashes;
//! this store grants neither tool access nor permission to dispatch a turn.

use rusqlite::{params, Connection, OptionalExtension};

use crate::StorageError;

const MAX_TURNS: u32 = 32;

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
#[derive(Debug, Clone, PartialEq, Eq)]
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

pub(super) fn install_schema(connection: &Connection) -> Result<(), StorageError> {
    // A standalone additive table, also installed on validated old backup copies.
    let ready: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='benchmark_scenario_turns')",
        [],
        |row| row.get(0),
    )?;
    if !ready {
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
                CHECK((transition_hash IS NULL AND trace_hash IS NULL AND next_turn_hash IS NULL)
                   OR (transition_hash IS NOT NULL AND trace_hash IS NOT NULL)),
                CHECK(position < 32 OR next_turn_hash IS NULL),
                PRIMARY KEY(run_id, attempt_id, position)
             );",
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
        evidence.next_turn_hash
    ];
    if connection.execute(
        "UPDATE benchmark_scenario_turns SET transition_hash=?7,trace_hash=?8,next_turn_hash=?9
         WHERE run_id=?1 AND attempt_id=?2 AND position=?3 AND snapshot_hash=?4 AND turn_hash=?5 AND input_hash=?6
           AND transition_hash IS NULL AND trace_hash IS NULL
           AND EXISTS(SELECT 1 FROM benchmark_runs WHERE run_id=?1 AND state='running')
           AND NOT EXISTS(SELECT 1 FROM benchmark_attempts WHERE run_id=?1 AND attempt_id=?2)",
        bindings,
    )? == 1 {
        return Ok(ScenarioTurnCommit::Committed);
    }
    let exact: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM benchmark_scenario_turns
         WHERE run_id=?1 AND attempt_id=?2 AND position=?3 AND snapshot_hash=?4 AND turn_hash=?5 AND input_hash=?6
           AND transition_hash=?7 AND trace_hash=?8 AND next_turn_hash IS ?9)",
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
        "SELECT position,snapshot_hash,turn_hash,input_hash,transition_hash,trace_hash,next_turn_hash
         FROM benchmark_scenario_turns WHERE run_id=?1 AND attempt_id=?2 ORDER BY position DESC LIMIT 1",
        params![run_id, attempt_id],
        |row| Ok(ScenarioTurnCheckpoint {
            position: row.get(0)?, snapshot_hash: row.get(1)?, turn_hash: row.get(2)?, input_hash: row.get(3)?,
            transition_hash: row.get(4)?, trace_hash: row.get(5)?, next_turn_hash: row.get(6)?,
        }),
    ).optional()?;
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
}
