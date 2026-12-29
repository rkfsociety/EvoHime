//! Durable definition/run boundary for automation contract 16.1.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::Digest;

/// Version of the durable automation persistence schema.
pub const AUTOMATION_STORE_SCHEMA: u32 = 1;
/// Maximum archived automation runs retained in the archive table.
pub const MAX_ARCHIVE_RUNS: u32 = 10_000;
/// Maximum archive retention window in milliseconds.
pub const MAX_ARCHIVE_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1_000;
/// Maximum serialized archive size in bytes.
pub const MAX_ARCHIVE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum number of events stored in one archive.
pub const MAX_ARCHIVE_EVENTS: usize = 256;
/// Maximum number of snapshots stored in one archive.
pub const MAX_ARCHIVE_SNAPSHOTS: usize = 64;

/// Persisted schedule definition and its current scheduling cursor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationScheduleRecord {
    /// Stable schedule identifier.
    pub schedule_id: String,
    /// Definition invoked when the schedule fires.
    pub definition_id: String,
    /// Monotonically increasing schedule revision.
    pub revision: u64,
    /// Scope that owns the schedule.
    pub owner_scope: String,
    /// Scheduled hour in the schedule's local time zone.
    pub hour: u8,
    /// Scheduled minute in the schedule's local time zone.
    pub minute: u8,
    /// Time-zone offset in minutes.
    pub timezone_minutes: i32,
    /// Grace period for processing a missed scheduled occurrence.
    pub missed_grace_ms: i64,
    /// Whether the scheduler may trigger this schedule.
    pub enabled: bool,
    /// Last processed recurrence slot, if any.
    pub last_slot: Option<String>,
    /// Optional invocation preset identifier.
    pub preset_id: Option<String>,
    /// Revision of the invocation preset captured by this schedule.
    pub preset_revision: Option<u64>,
    /// Content hash of the captured preset revision.
    pub preset_content_hash: Option<String>,
    /// Workspace path associated with scheduled runs.
    pub workspace_path: String,
}

/// Immutable automation definition revision and its canonical serialized content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationDefinitionRecord {
    /// Stable definition identifier.
    pub definition_id: String,
    /// Definition revision number.
    pub revision: u64,
    /// Scope that owns the definition.
    pub owner_scope: String,
    /// Serialized definition payload.
    pub definition_json: String,
    /// Digest of the definition payload.
    pub definition_hash: String,
}

/// Durable automation run snapshot including authority snapshots captured at admission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationRunRecord {
    /// Stable run identifier.
    pub run_id: String,
    /// Definition that created the run.
    pub definition_id: String,
    /// Definition revision used by this run.
    pub revision: u64,
    /// Scope that owns the run.
    pub owner_scope: String,
    /// Trigger idempotency key within its owner and definition scope.
    pub idempotency_key: String,
    /// Digest of the triggering payload.
    pub payload_hash: String,
    /// Current durable run state.
    pub state: String,
    /// Fencing generation used to reject stale workers.
    pub generation: u64,
    /// Serialized permission snapshot captured for the run.
    pub permission_snapshot: String,
    /// Serialized approval snapshot captured for the run.
    pub approval_snapshot: String,
}

/// Ordered event emitted by an automation run transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationRunEventRecord {
    /// Monotonic sequence number within the run.
    pub run_sequence: u64,
    /// Stable event type identifier.
    pub event_type: String,
    /// Run generation that emitted the event.
    pub generation: u64,
    /// Serialized event payload.
    pub payload_json: String,
    /// Event creation time in Unix milliseconds.
    pub created_at_ms: i64,
}

/// Checksummed, expiring archive containing a run and its bounded event history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationArchiveRecord {
    /// Stable archive identifier.
    pub archive_id: String,
    /// Identifier of the archived run.
    pub run_id: String,
    /// Serialized archive payload.
    pub archive_json: String,
    /// SHA-256 digest of `archive_json`.
    pub checksum_sha256: String,
    /// Archive creation time in Unix milliseconds.
    pub created_at_ms: i64,
    /// Time after which the archive is no longer restorable.
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct AutomationSnapshotRecord {
    snapshot_id: String,
    run_id: String,
    definition_revision: u64,
    generation: u64,
    event_sequence: u64,
    snapshot_json: String,
    checksum_sha256: String,
    created_at_ms: i64,
}

/// Outcome of admitting a run under a scoped idempotency key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitRunResult {
    /// A new run was inserted.
    Inserted,
    /// An equivalent run already existed for the idempotency key.
    Existing(AutomationRunRecord),
    /// The idempotency key was reused with a different payload digest.
    IdempotencyConflict {
        /// Digest of the payload stored by the existing run.
        existing_payload_hash: String,
    },
}

/// Compare-and-swap inputs for a durable run state transition and event append.
pub struct RunTransition<'a> {
    /// Run whose state is changing.
    pub run_id: &'a str,
    /// Required current state.
    pub from_state: &'a str,
    /// State to persist if the compare-and-swap succeeds.
    pub to_state: &'a str,
    /// Required fencing generation.
    pub generation: u64,
    /// Event type to append in the same transaction.
    pub event_type: &'a str,
    /// Serialized event body.
    pub payload_json: &'a str,
    /// Transition time in Unix milliseconds.
    pub now_ms: i64,
}

/// Values required to persist an immutable automation run snapshot.
pub struct SnapshotInsert<'a> {
    /// Unique snapshot identifier.
    pub snapshot_id: &'a str,
    /// Run associated with the snapshot.
    pub run_id: &'a str,
    /// Definition revision captured by the snapshot.
    pub definition_revision: u64,
    /// Run fencing generation captured by the snapshot.
    pub generation: u64,
    /// Last event sequence included in the snapshot.
    pub event_sequence: u64,
    /// Serialized snapshot body.
    pub snapshot_json: &'a str,
    /// SHA-256 digest of the snapshot body.
    pub checksum_sha256: &'a str,
    /// Snapshot creation time in Unix milliseconds.
    pub now_ms: i64,
}

/// Creates the automation definition, run, event, lease, snapshot, schedule, and archive tables.
pub fn install_schema(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute_batch("CREATE TABLE IF NOT EXISTS automation_definitions (definition_id TEXT NOT NULL, revision INTEGER NOT NULL, owner_scope TEXT NOT NULL, definition_json TEXT NOT NULL, definition_hash TEXT NOT NULL, created_at_ms INTEGER NOT NULL, PRIMARY KEY(definition_id, revision, owner_scope)); CREATE TABLE IF NOT EXISTS automation_runs (run_id TEXT PRIMARY KEY, definition_id TEXT NOT NULL, revision INTEGER NOT NULL, owner_scope TEXT NOT NULL, idempotency_key TEXT NOT NULL, payload_hash TEXT NOT NULL, state TEXT NOT NULL, generation INTEGER NOT NULL, permission_snapshot TEXT NOT NULL, approval_snapshot TEXT NOT NULL, created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL, UNIQUE(owner_scope, definition_id, revision, idempotency_key)); CREATE INDEX IF NOT EXISTS idx_automation_runs_state ON automation_runs(state, updated_at_ms); CREATE TABLE IF NOT EXISTS automation_run_events (run_id TEXT NOT NULL REFERENCES automation_runs(run_id) ON DELETE CASCADE, run_sequence INTEGER NOT NULL, event_type TEXT NOT NULL, generation INTEGER NOT NULL, payload_json TEXT NOT NULL, created_at_ms INTEGER NOT NULL, PRIMARY KEY(run_id, run_sequence)); CREATE TABLE IF NOT EXISTS automation_leases (run_id TEXT PRIMARY KEY REFERENCES automation_runs(run_id) ON DELETE CASCADE, owner_id TEXT NOT NULL, generation INTEGER NOT NULL, expires_at_ms INTEGER NOT NULL); CREATE TABLE IF NOT EXISTS automation_snapshots (snapshot_id TEXT PRIMARY KEY, run_id TEXT NOT NULL REFERENCES automation_runs(run_id) ON DELETE CASCADE, definition_revision INTEGER NOT NULL, generation INTEGER NOT NULL, event_sequence INTEGER NOT NULL, snapshot_json TEXT NOT NULL, checksum_sha256 TEXT NOT NULL, created_at_ms INTEGER NOT NULL); CREATE TABLE IF NOT EXISTS automation_schedules (schedule_id TEXT PRIMARY KEY, definition_id TEXT NOT NULL, revision INTEGER NOT NULL, owner_scope TEXT NOT NULL, hour INTEGER NOT NULL, minute INTEGER NOT NULL, timezone_minutes INTEGER NOT NULL, missed_grace_ms INTEGER NOT NULL, enabled INTEGER NOT NULL, last_slot TEXT, updated_at_ms INTEGER NOT NULL, preset_id TEXT, preset_revision INTEGER, preset_content_hash TEXT, FOREIGN KEY(definition_id, revision, owner_scope) REFERENCES automation_definitions(definition_id, revision, owner_scope)); CREATE TABLE IF NOT EXISTS automation_archives (archive_id TEXT PRIMARY KEY, run_id TEXT NOT NULL UNIQUE, archive_json TEXT NOT NULL, checksum_sha256 TEXT NOT NULL, created_at_ms INTEGER NOT NULL, expires_at_ms INTEGER NOT NULL);")?;
    install_schedule_chat_policy_schema(connection)?;
    for (column, definition) in [
        ("preset_id", "TEXT"),
        ("preset_revision", "INTEGER"),
        ("preset_content_hash", "TEXT"),
        ("workspace_path", "TEXT NOT NULL DEFAULT ''"),
        ("background_spec_json", "TEXT"),
        ("background_missed_fire_policy", "TEXT"),
        ("background_overlap_policy", "TEXT"),
    ] {
        let exists: bool = connection.query_row(
            "SELECT COUNT(*) > 0 FROM pragma_table_info('automation_schedules') WHERE name=?1",
            [column],
            |row| row.get(0),
        )?;
        if !exists {
            connection.execute(
                &format!("ALTER TABLE automation_schedules ADD COLUMN {column} {definition}"),
                [],
            )?;
        }
    }
    let mode_exists: bool=connection.query_row(
        "SELECT COUNT(*) > 0 FROM pragma_table_info('automation_definitions') WHERE name='android_chat_mode'",
        [],|row|row.get(0))?;
    if !mode_exists {
        connection.execute(
            "ALTER TABLE automation_definitions ADD COLUMN android_chat_mode TEXT",
            [],
        )?;
    }
    let epoch_exists:bool=connection.query_row("SELECT COUNT(*) > 0 FROM pragma_table_info('automation_definitions') WHERE name='android_chat_epoch'",[],|row|row.get(0))?;
    if !epoch_exists {
        connection.execute("ALTER TABLE automation_definitions ADD COLUMN android_chat_epoch INTEGER NOT NULL DEFAULT 0",[])?;
    }
    // This metadata relation survives removal of the scheduler/run. Real
    // prompts, responses and activity remain in the conversation journal.
    connection.execute_batch("CREATE TABLE IF NOT EXISTS android_hive_chat_links (
        run_id TEXT PRIMARY KEY, schedule_id TEXT NOT NULL, project TEXT NOT NULL,
        chat_id TEXT NOT NULL, turn_id TEXT NOT NULL UNIQUE,
        chat_mode TEXT NOT NULL CHECK(chat_mode IN ('new_per_run','shared')), chat_mode_epoch INTEGER NOT NULL,
        created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL, projected_activity_sequence INTEGER);
        CREATE INDEX IF NOT EXISTS idx_android_hive_chat_links_chat
        ON android_hive_chat_links(chat_id,created_at_ms,run_id);
        CREATE INDEX IF NOT EXISTS idx_android_hive_chat_links_schedule
        ON android_hive_chat_links(schedule_id,chat_mode);
        CREATE INDEX IF NOT EXISTS idx_android_hive_chat_links_updated
        ON android_hive_chat_links(chat_id,updated_at_ms DESC);")?;
    Ok(())
}

/// Immutable relationship between an actual Android run and a real chat turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndroidHiveChatLink {
    /// Actual durable run.
    pub run_id: String,
    /// Owning schedule.
    pub schedule_id: String,
    /// Exact logical project.
    pub project: String,
    /// Real Android conversation ID.
    pub chat_id: String,
    /// Stable run-specific turn.
    pub turn_id: String,
    /// Frozen presentation mode.
    pub chat_mode: String,
    /// Presentation epoch captured at claim.
    pub chat_mode_epoch: u64,
    /// Actual claim timestamp.
    pub created_at_ms: i64,
    /// Last materialized activity timestamp.
    pub updated_at_ms: i64,
}

fn android_chat_link_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AndroidHiveChatLink> {
    Ok(AndroidHiveChatLink {
        run_id: row.get(0)?,
        schedule_id: row.get(1)?,
        project: row.get(2)?,
        chat_id: row.get(3)?,
        turn_id: row.get(4)?,
        chat_mode: row.get(5)?,
        chat_mode_epoch: row.get::<_, i64>(6)? as u64,
        created_at_ms: row.get(7)?,
        updated_at_ms: row.get(8)?,
    })
}

/// Initialize presentation metadata before a new schedule exists. Initial
/// selection uses epoch zero; it is not an edit or a task authorization.
pub fn initialize_android_chat_mode(
    connection: &Connection,
    definition: &str,
    revision: u64,
    mode: &str,
) -> rusqlite::Result<bool> {
    if !matches!(mode, "new_per_run" | "shared") {
        return Ok(false);
    }
    Ok(connection.execute("UPDATE automation_definitions SET android_chat_mode=?1
        WHERE definition_id=?2 AND revision=?3 AND owner_scope='android-hive' AND android_chat_mode IS NULL
        AND android_chat_epoch=0 AND NOT EXISTS(SELECT 1 FROM automation_schedules s
            WHERE s.definition_id=?2 AND s.revision=?3 AND s.owner_scope='android-hive')",
        params![mode,definition,revision as i64])?==1)
}

/// Persist a current schedule's presentation mode without changing the
/// immutable definition hash. Same-mode saves do not advance the epoch.
pub fn set_android_chat_mode(
    connection: &Connection,
    definition: &str,
    revision: u64,
    mode: &str,
) -> rusqlite::Result<bool> {
    if !matches!(mode, "new_per_run" | "shared") {
        return Ok(false);
    }
    Ok(connection.execute("UPDATE automation_definitions SET android_chat_epoch=android_chat_epoch+
        CASE WHEN COALESCE(android_chat_mode,'new_per_run')<>?1 THEN 1 ELSE 0 END,android_chat_mode=?1
        WHERE definition_id=?2 AND revision=?3 AND owner_scope='android-hive'
        AND EXISTS(SELECT 1 FROM automation_schedules s WHERE s.schedule_id=?2 AND s.definition_id=?2 AND s.revision=?3 AND s.owner_scope='android-hive')",
        params![mode,definition,revision as i64])?==1)
}

/// Read current presentation mode (old schedules default to a new chat per future run).
pub fn android_chat_mode(
    connection: &Connection,
    definition: &str,
    revision: u64,
) -> rusqlite::Result<Option<(String, u64)>> {
    connection.query_row("SELECT COALESCE(android_chat_mode,'new_per_run'),android_chat_epoch FROM automation_definitions
        WHERE definition_id=?1 AND revision=?2 AND owner_scope='android-hive'",
        params![definition,revision as i64],|row|Ok((row.get(0)?,row.get::<_,i64>(1)? as u64))).optional()
}

/// Read one exact historical run linkage, independent of recent run pagination.
pub fn android_chat_link(
    connection: &Connection,
    run: &str,
) -> rusqlite::Result<Option<AndroidHiveChatLink>> {
    connection.query_row("SELECT run_id,schedule_id,project,chat_id,turn_id,chat_mode,chat_mode_epoch,created_at_ms,updated_at_ms
        FROM android_hive_chat_links WHERE run_id=?1",[run],android_chat_link_row).optional()
}

/// Is a real conversation reserved for scheduled task history?
pub fn android_chat_owned(connection: &Connection, chat: &str) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM android_hive_chat_links WHERE chat_id=?1)",
        [chat],
        |row| row.get(0),
    )
}

/// Whether this managed chat has an actual linked running occurrence.
pub fn android_chat_running(connection: &Connection, chat: &str) -> rusqlite::Result<bool> {
    connection.query_row("SELECT EXISTS(SELECT 1 FROM android_hive_chat_links l
        JOIN automation_runs r ON r.run_id=l.run_id AND r.definition_id=l.schedule_id AND r.owner_scope='android-hive'
        WHERE l.chat_id=?1 AND r.state='running')",[chat],|row|row.get(0))
}

/// Latest actual shared chat for a schedule, if it has ever been created.
pub fn android_shared_chat(
    connection: &Connection,
    schedule: &str,
) -> rusqlite::Result<Option<String>> {
    connection.query_row("SELECT chat_id FROM android_hive_chat_links WHERE schedule_id=?1 AND chat_mode='shared'
        ORDER BY created_at_ms DESC,run_id DESC LIMIT 1",[schedule],|row|row.get(0)).optional()
}

/// Bounded keyset page with one latest run descriptor per real conversation.
pub fn list_android_chats(
    connection: &Connection,
    after: &str,
    limit: u32,
) -> rusqlite::Result<Vec<AndroidHiveChatLink>> {
    let mut statement=connection.prepare("WITH chat_page AS (
        SELECT DISTINCT l.chat_id FROM android_hive_chat_links l
        JOIN conversation_log_metadata m ON m.conversation_id=l.chat_id AND m.workspace_id='android-local'
        WHERE l.chat_id>?1 ORDER BY l.chat_id LIMIT ?2
        ) SELECT l.run_id,l.schedule_id,l.project,l.chat_id,l.turn_id,l.chat_mode,l.chat_mode_epoch,l.created_at_ms,
        (SELECT MAX(u.updated_at_ms) FROM android_hive_chat_links u WHERE u.chat_id=l.chat_id)
        FROM chat_page p JOIN android_hive_chat_links l ON l.run_id=(
            SELECT n.run_id FROM android_hive_chat_links n WHERE n.chat_id=p.chat_id
                ORDER BY n.created_at_ms DESC,n.run_id DESC LIMIT 1)
        ORDER BY p.chat_id")?;
    let rows = statement.query_map(params![after, limit.clamp(1, 201)], android_chat_link_row)?;
    rows.collect()
}

/// Claim-time exact chat materialization input. Message bytes are passed into
/// the existing conversation log, never retained in the mapping table.
pub struct AndroidHiveChatClaim<'a> {
    /// Exact logical project from immutable validated definition.
    pub project: &'a str,
    /// Stable ID candidate for the schedule's shared history.
    pub shared_chat_id: &'a str,
    /// Stable ID candidate for this run's separate history.
    pub run_chat_id: &'a str,
    /// Stable distinct turn ID (both modes).
    pub turn_id: &'a str,
    /// Accepted message's canonical bytes.
    pub authoritative_payload: &'a [u8],
    /// Renderer-safe message bytes.
    pub renderer_payload: &'a [u8],
    /// Exact content digest for ordinary message idempotency.
    pub content_hash: &'a str,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ArchivePayload {
    run: AutomationRunRecord,
    events: Vec<AutomationRunEventRecord>,
    snapshots: Vec<AutomationSnapshotRecord>,
}

/// Archives a run with bounded events and snapshots, then removes its live rows atomically.
///
/// Returns `false` when the run is absent or archive capacity, size, or retention bounds fail.
pub fn archive_run(
    connection: &mut Connection,
    archive_id: &str,
    run_id: &str,
    now_ms: i64,
    expires_at_ms: i64,
) -> rusqlite::Result<bool> {
    let tx = connection.transaction()?;
    let archive_count: i64 =
        tx.query_row("SELECT COUNT(*) FROM automation_archives", [], |row| {
            row.get(0)
        })?;
    if archive_count >= i64::from(MAX_ARCHIVE_RUNS) {
        tx.rollback()?;
        return Ok(false);
    }
    let run = tx
        .query_row(
            "SELECT run_id, definition_id, revision, owner_scope, idempotency_key, payload_hash, state, generation, permission_snapshot, approval_snapshot FROM automation_runs WHERE run_id=?1",
            [run_id],
            map_run,
        )
        .optional()?;
    let Some(run) = run else {
        tx.rollback()?;
        return Ok(false);
    };
    let mut event_statement = tx.prepare(
        "SELECT run_sequence, event_type, generation, payload_json, created_at_ms FROM automation_run_events WHERE run_id=?1 ORDER BY run_sequence",
    )?;
    let events = event_statement
        .query_map([run_id], |row| {
            Ok(AutomationRunEventRecord {
                run_sequence: row.get::<_, i64>(0)? as u64,
                event_type: row.get(1)?,
                generation: row.get::<_, i64>(2)? as u64,
                payload_json: row.get(3)?,
                created_at_ms: row.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(event_statement);
    let mut snapshot_statement = tx.prepare(
        "SELECT snapshot_id, run_id, definition_revision, generation, event_sequence, snapshot_json, checksum_sha256, created_at_ms FROM automation_snapshots WHERE run_id=?1 ORDER BY snapshot_id",
    )?;
    let snapshots = snapshot_statement
        .query_map([run_id], |row| {
            Ok(AutomationSnapshotRecord {
                snapshot_id: row.get(0)?,
                run_id: row.get(1)?,
                definition_revision: row.get::<_, i64>(2)? as u64,
                generation: row.get::<_, i64>(3)? as u64,
                event_sequence: row.get::<_, i64>(4)? as u64,
                snapshot_json: row.get(5)?,
                checksum_sha256: row.get(6)?,
                created_at_ms: row.get(7)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(snapshot_statement);
    if expires_at_ms < now_ms
        || expires_at_ms > now_ms.saturating_add(MAX_ARCHIVE_RETENTION_MS)
        || events.len() > MAX_ARCHIVE_EVENTS
        || snapshots.len() > MAX_ARCHIVE_SNAPSHOTS
    {
        tx.rollback()?;
        return Ok(false);
    }
    let payload = serde_json::to_string(&ArchivePayload {
        run,
        events,
        snapshots,
    })
    .map_err(|_| rusqlite::Error::InvalidQuery)?;
    let checksum = hex::encode(sha2::Sha256::digest(payload.as_bytes()));
    if payload.len() > MAX_ARCHIVE_BYTES {
        tx.rollback()?;
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO automation_archives (archive_id, run_id, archive_json, checksum_sha256, created_at_ms, expires_at_ms) VALUES (?1,?2,?3,?4,?5,?6)",
        params![archive_id, run_id, payload, checksum, now_ms, expires_at_ms],
    )?;
    tx.execute("DELETE FROM automation_runs WHERE run_id=?1", [run_id])?;
    tx.commit()?;
    Ok(true)
}

/// Restores an unexpired archive after validating its checksum and event/snapshot bounds.
///
/// Returns `false` when the archive is expired, corrupt, oversized, or its run already exists.
pub fn restore_archive(
    connection: &mut Connection,
    archive_id: &str,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    let tx = connection.transaction()?;
    let (run_id, archive_json, checksum, expires_at_ms): (String, String, String, i64) = tx.query_row(
        "SELECT run_id, archive_json, checksum_sha256, expires_at_ms FROM automation_archives WHERE archive_id=?1",
        [archive_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    let observed = hex::encode(sha2::Sha256::digest(archive_json.as_bytes()));
    if observed != checksum
        || now_ms >= expires_at_ms
        || archive_json.len() > MAX_ARCHIVE_BYTES
        || tx.query_row::<i64, _, _>(
            "SELECT COUNT(*) FROM automation_runs WHERE run_id=?1",
            [&run_id],
            |row| row.get(0),
        )? != 0
    {
        tx.rollback()?;
        return Ok(false);
    }
    let payload: ArchivePayload =
        serde_json::from_str(&archive_json).map_err(|_| rusqlite::Error::InvalidQuery)?;
    if payload.events.len() > MAX_ARCHIVE_EVENTS || payload.snapshots.len() > MAX_ARCHIVE_SNAPSHOTS
    {
        tx.rollback()?;
        return Ok(false);
    }
    let run = payload.run;
    tx.execute(
        "INSERT INTO automation_runs (run_id, definition_id, revision, owner_scope, idempotency_key, payload_hash, state, generation, permission_snapshot, approval_snapshot, created_at_ms, updated_at_ms) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?11)",
        params![run.run_id, run.definition_id, run.revision as i64, run.owner_scope, run.idempotency_key, run.payload_hash, run.state, run.generation as i64, run.permission_snapshot, run.approval_snapshot, now_ms],
    )?;
    let mut insert_event = tx.prepare_cached(
        "INSERT INTO automation_run_events
         (run_id, run_sequence, event_type, generation, payload_json, created_at_ms)
         VALUES (?1,?2,?3,?4,?5,?6)",
    )?;
    for event in payload.events {
        insert_event.execute(params![
            run_id,
            event.run_sequence as i64,
            event.event_type,
            event.generation as i64,
            event.payload_json,
            event.created_at_ms,
        ])?;
    }
    drop(insert_event);
    let mut insert_snapshot = tx.prepare_cached(
        "INSERT INTO automation_snapshots
         (snapshot_id, run_id, definition_revision, generation, event_sequence,
          snapshot_json, checksum_sha256, created_at_ms)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
    )?;
    for snapshot in payload.snapshots {
        insert_snapshot.execute(params![
            snapshot.snapshot_id,
            snapshot.run_id,
            snapshot.definition_revision as i64,
            snapshot.generation as i64,
            snapshot.event_sequence as i64,
            snapshot.snapshot_json,
            snapshot.checksum_sha256,
            snapshot.created_at_ms,
        ])?;
    }
    drop(insert_snapshot);
    tx.commit()?;
    Ok(true)
}

/// Deletes archives whose expiry time is at or before `now_ms` and returns the number removed.
pub fn sweep_expired_archives(connection: &Connection, now_ms: i64) -> rusqlite::Result<u32> {
    Ok(connection.execute(
        "DELETE FROM automation_archives WHERE expires_at_ms <= ?1",
        [now_ms],
    )? as u32)
}

/// Inserts a schedule or replaces it only when the supplied revision is newer.
pub fn upsert_schedule(
    connection: &Connection,
    record: &AutomationScheduleRecord,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    let changed = connection.execute(
        "INSERT INTO automation_schedules (schedule_id, definition_id, revision, owner_scope, hour, minute, timezone_minutes, missed_grace_ms, enabled, last_slot, updated_at_ms, preset_id, preset_revision, preset_content_hash, workspace_path) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15) ON CONFLICT(schedule_id) DO UPDATE SET definition_id=excluded.definition_id, revision=excluded.revision, owner_scope=excluded.owner_scope, hour=excluded.hour, minute=excluded.minute, timezone_minutes=excluded.timezone_minutes, missed_grace_ms=excluded.missed_grace_ms, enabled=excluded.enabled, preset_id=excluded.preset_id, preset_revision=excluded.preset_revision, preset_content_hash=excluded.preset_content_hash, workspace_path=excluded.workspace_path, updated_at_ms=excluded.updated_at_ms WHERE excluded.revision > automation_schedules.revision AND excluded.owner_scope=automation_schedules.owner_scope AND excluded.preset_id IS NULL AND automation_schedules.preset_id IS NULL",
        params![
            record.schedule_id,
            record.definition_id,
            record.revision as i64,
            record.owner_scope,
            record.hour as i64,
            record.minute as i64,
            record.timezone_minutes,
            record.missed_grace_ms,
            record.enabled as i64,
            record.last_slot,
            now_ms,
            record.preset_id,
            record.preset_revision.map(|v| v as i64),
            record.preset_content_hash,
            record.workspace_path,
        ],
    )?;
    Ok(changed == 1)
}

/// Installs the additive Windows schedule presentation policy and immutable run links.
/// The automation scheduler and workflow run store remain the execution owners.
pub fn install_schedule_chat_policy_schema(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS automation_schedule_chat_policies (
            schedule_id TEXT PRIMARY KEY REFERENCES automation_schedules(schedule_id) ON DELETE CASCADE,
            chat_mode TEXT NOT NULL CHECK(chat_mode IN ('new_per_run','shared')),
            updated_at_ms INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS automation_scheduled_workflow_links (
            run_id TEXT PRIMARY KEY,
            schedule_id TEXT NOT NULL,
            start_payload_json TEXT NOT NULL,
            terminal_emitted INTEGER NOT NULL DEFAULT 0 CHECK(terminal_emitted IN (0,1))
         );
         CREATE INDEX IF NOT EXISTS idx_automation_scheduled_workflow_pending
         ON automation_scheduled_workflow_links(terminal_emitted,run_id);",
    )
}

fn same_schedule_identity(
    left: &AutomationScheduleRecord,
    right: &AutomationScheduleRecord,
) -> bool {
    left.schedule_id == right.schedule_id
        && left.definition_id == right.definition_id
        && left.revision == right.revision
        && left.owner_scope == right.owner_scope
        && left.preset_id == right.preset_id
        && left.preset_revision == right.preset_revision
        && left.preset_content_hash == right.preset_content_hash
        && left.workspace_path == right.workspace_path
}

/// Saves an invocation-preset schedule and its optional presentation policy atomically.
/// A legacy omitted mode preserves the saved selection; only a new row defaults.
/// An existing ID cannot be rebound, and a stale recurrence cursor cannot overwrite it.
pub fn upsert_invocation_preset_schedule(
    connection: &mut Connection,
    record: &AutomationScheduleRecord,
    chat_mode: Option<&str>,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    if chat_mode.is_some_and(|mode| !matches!(mode, "new_per_run" | "shared"))
        || record.preset_id.is_none()
        || record.preset_revision.is_none()
        || record.preset_content_hash.is_none()
        || record.workspace_path.is_empty()
        || record.owner_scope != record.workspace_path
    {
        return Ok(false);
    }
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if let Some(previous) = get_schedule(&transaction, &record.schedule_id)? {
        if !same_schedule_identity(&previous, record) || previous.last_slot != record.last_slot {
            return Ok(false);
        }
        // Always validate persisted policy, even when the new client requests a change.
        let saved_mode = get_schedule_chat_mode(&transaction, &record.schedule_id)?;
        let mode = chat_mode.unwrap_or(&saved_mode);
        let changed = transaction.execute(
            "UPDATE automation_schedules SET hour=?1,minute=?2,timezone_minutes=?3,
             missed_grace_ms=?4,enabled=?5,updated_at_ms=?6 WHERE schedule_id=?7",
            params![
                record.hour as i64,
                record.minute as i64,
                record.timezone_minutes,
                record.missed_grace_ms,
                record.enabled as i64,
                now_ms,
                record.schedule_id
            ],
        )?;
        if changed != 1 {
            return Ok(false);
        }
        if chat_mode.is_some() {
            transaction.execute(
                "INSERT INTO automation_schedule_chat_policies(schedule_id,chat_mode,updated_at_ms)
                 VALUES(?1,?2,?3) ON CONFLICT(schedule_id) DO UPDATE SET
                 chat_mode=excluded.chat_mode,updated_at_ms=excluded.updated_at_ms",
                params![record.schedule_id, mode, now_ms],
            )?;
        }
    } else {
        if record.last_slot.is_some() {
            return Ok(false);
        }
        if !upsert_schedule(&transaction, record, now_ms)? {
            return Ok(false);
        }
        transaction.execute(
            "INSERT INTO automation_schedule_chat_policies(schedule_id,chat_mode,updated_at_ms)
             VALUES(?1,?2,?3)",
            params![
                record.schedule_id,
                chat_mode.unwrap_or("new_per_run"),
                now_ms
            ],
        )?;
    }
    transaction.commit()?;
    Ok(true)
}

/// Loads one schedule's chat policy. Only an absent legacy row defaults;
/// corrupted policy data or a storage failure is not an implicit mode switch.
pub fn get_schedule_chat_mode(
    connection: &Connection,
    schedule_id: &str,
) -> rusqlite::Result<String> {
    let mode = connection
        .query_row(
            "SELECT chat_mode FROM automation_schedule_chat_policies WHERE schedule_id=?1",
            [schedule_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    match mode.as_deref() {
        None | Some("new_per_run") => Ok("new_per_run".into()),
        Some("shared") => Ok("shared".into()),
        _ => Err(rusqlite::Error::InvalidParameterName(
            "invalid_schedule_chat_policy".into(),
        )),
    }
}

/// Claims exactly the schedule snapshot observed by the caller and freezes
/// the chat mode in the same transaction. Any edit, disable, cursor advance
/// or policy read failure stops this admission rather than guessing.
pub fn claim_schedule_slot_with_chat_mode(
    connection: &mut Connection,
    expected: &AutomationScheduleRecord,
    next_slot: &str,
    now_ms: i64,
) -> rusqlite::Result<Option<String>> {
    let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let Some(actual) = get_schedule(&tx, &expected.schedule_id)? else {
        return Ok(None);
    };
    if !actual.enabled
        || actual != *expected
        || next_slot.is_empty()
        || actual.last_slot.as_deref() == Some(next_slot)
    {
        return Ok(None);
    }
    let mode = get_schedule_chat_mode(&tx, &actual.schedule_id)?;
    if !advance_schedule_slot(
        &tx,
        &actual.schedule_id,
        actual.last_slot.as_deref(),
        next_slot,
        now_ms,
    )? {
        return Ok(None);
    }
    tx.commit()?;
    Ok(Some(mode))
}

/// Frozen attribution of an admitted scheduled workflow, not an execution grant.
/// No preset input values, credential bindings, or tool output enter this link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduledWorkflowLink {
    /// Existing durable workflow run ID.
    pub run_id: String,
    /// Exact schedule ID.
    pub schedule_id: String,
    /// Schedule owner scope, equal to the exact Windows workspace binding.
    pub owner_scope: String,
    /// Immutable automation definition ID.
    pub definition_id: String,
    /// Immutable automation definition revision.
    pub definition_revision: u64,
    /// Invocation preset ID.
    pub preset_id: String,
    /// Frozen preset revision.
    pub preset_revision: u64,
    /// Frozen preset hash.
    pub preset_content_hash: String,
    /// The recurrence slot already claimed by the scheduler.
    pub slot: String,
    /// Exact workspace, never inferred from the current selected project.
    pub workspace_path: String,
    /// Frozen presentation mode from the atomic slot claim.
    pub chat_mode: String,
    /// Bounded user-facing preset label, not raw invocation inputs.
    pub prompt: String,
}

fn invalid_link() -> rusqlite::Error {
    rusqlite::Error::InvalidParameterName("scheduled_workflow_binding_mismatch".into())
}

fn link_matches_workflow(
    link: &ScheduledWorkflowLink,
    run: &crate::workflow_store::WorkflowRunRecord,
) -> bool {
    let policy = serde_json::from_str::<serde_json::Value>(&run.policy_json).ok();
    link.run_id == run.run_id
        && run.task_id == run.run_id
        && policy
            .as_ref()
            .and_then(|value| value.get("workspace_path"))
            .and_then(serde_json::Value::as_str)
            == Some(link.workspace_path.as_str())
}

/// Inserts the exact schedule attribution and its start event in the workflow
/// owner's existing run/node transaction. The caller has already claimed the slot.
pub fn insert_scheduled_workflow_link(
    tx: &rusqlite::Transaction<'_>,
    run: &crate::workflow_store::WorkflowRunRecord,
    link: &ScheduledWorkflowLink,
) -> rusqlite::Result<()> {
    if link.owner_scope != link.workspace_path
        || link.prompt.is_empty()
        || link.prompt.len() > 1024
        || !matches!(link.chat_mode.as_str(), "new_per_run" | "shared")
        || !link_matches_workflow(link, run)
    {
        return Err(invalid_link());
    }
    let schedule = get_schedule(tx, &link.schedule_id)?.ok_or_else(invalid_link)?;
    if !schedule.enabled
        || schedule.owner_scope != link.owner_scope
        || schedule.workspace_path != link.workspace_path
        || schedule.definition_id != link.definition_id
        || schedule.revision != link.definition_revision
        || schedule.preset_id.as_deref() != Some(link.preset_id.as_str())
        || schedule.preset_revision != Some(link.preset_revision)
        || schedule.preset_content_hash.as_deref() != Some(link.preset_content_hash.as_str())
        || schedule.last_slot.as_deref() != Some(link.slot.as_str())
    {
        return Err(invalid_link());
    }
    let payload = serde_json::to_string(link).map_err(|_| invalid_link())?;
    tx.execute("INSERT INTO automation_scheduled_workflow_links(run_id,schedule_id,start_payload_json) VALUES(?1,?2,?3)",
        params![link.run_id,link.schedule_id,payload])?;
    crate::LocalDatabase::append_event_in_transaction(
        tx,
        &link.run_id,
        "automation.run_started",
        payload.as_bytes(),
    )
    .map_err(|_| invalid_link())?;
    Ok(())
}

/// Reads only the exact frozen attribution; an unrelated Workflow ID is not a match.
pub fn get_scheduled_workflow_link(
    connection: &Connection,
    run_id: &str,
) -> rusqlite::Result<Option<ScheduledWorkflowLink>> {
    let row: Option<(String, String)> = connection.query_row(
        "SELECT schedule_id,start_payload_json FROM automation_scheduled_workflow_links WHERE run_id=?1",
        [run_id], |row| Ok((row.get(0)?,row.get(1)?)),
    ).optional()?;
    let Some((schedule_id, payload)) = row else {
        return Ok(None);
    };
    let link: ScheduledWorkflowLink = serde_json::from_str(&payload).map_err(|_| invalid_link())?;
    if link.run_id != run_id || link.schedule_id != schedule_id {
        return Err(invalid_link());
    }
    Ok(Some(link))
}

/// Projects only persisted terminal workflow states, atomically with an
/// immutable delivery marker. Waiting/running/interrupted are not terminal.
/// Reconciliation can run after CI, approval, cancellation, or process restart;
/// it does not execute or retry a workflow, and emits each terminal event once.
pub fn reconcile_scheduled_workflow_terminals(
    connection: &mut Connection,
) -> rusqlite::Result<usize> {
    use crate::workflow_store::RunState;
    let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let ids = {
        let mut statement = tx.prepare("SELECT l.run_id FROM automation_scheduled_workflow_links l
             JOIN workflow_runs w ON w.run_id=l.run_id WHERE l.terminal_emitted=0
             AND w.state IN ('completed','failed','cancelled','degraded') ORDER BY l.run_id LIMIT 256")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for id in &ids {
        let link = get_scheduled_workflow_link(&tx, id)?.ok_or_else(invalid_link)?;
        let run = crate::workflow_store::get_run(&tx, id)
            .map_err(|_| invalid_link())?
            .ok_or_else(invalid_link)?;
        if !link_matches_workflow(&link, &run) {
            return Err(invalid_link());
        }
        let (outcome, error_code) = match run.state {
            RunState::Completed => ("succeeded", None),
            RunState::Failed => ("failed", Some("workflow_failed")),
            RunState::Cancelled => ("cancelled", Some("workflow_cancelled")),
            RunState::Degraded => ("failed", Some("workflow_degraded")),
            _ => return Err(invalid_link()),
        };
        let mut payload = serde_json::to_value(&link).map_err(|_| invalid_link())?;
        payload["outcome"] = serde_json::json!(outcome);
        payload["workflow_state"] = serde_json::json!(run.state.as_str());
        if let Some(code) = error_code {
            payload["error_code"] = serde_json::json!(code);
        }
        let bytes = serde_json::to_vec(&payload).map_err(|_| invalid_link())?;
        crate::LocalDatabase::append_event_in_transaction(
            &tx,
            id,
            "automation.run_finished",
            &bytes,
        )
        .map_err(|_| invalid_link())?;
        if tx.execute("UPDATE automation_scheduled_workflow_links SET terminal_emitted=1 WHERE run_id=?1 AND terminal_emitted=0", [id])? != 1 { return Err(invalid_link()); }
    }
    tx.commit()?;
    Ok(ids.len())
}

/// Loads a schedule by identifier, returning `None` when it does not exist.
pub fn get_schedule(
    connection: &Connection,
    schedule_id: &str,
) -> rusqlite::Result<Option<AutomationScheduleRecord>> {
    connection
        .query_row(
            "SELECT schedule_id, definition_id, revision, owner_scope, hour, minute, timezone_minutes, missed_grace_ms, enabled, last_slot, preset_id, preset_revision, preset_content_hash, workspace_path FROM automation_schedules WHERE schedule_id=?1",
            [schedule_id],
            |row| {
                Ok(AutomationScheduleRecord {
                    schedule_id: row.get(0)?,
                    definition_id: row.get(1)?,
                    revision: row.get::<_, i64>(2)? as u64,
                    owner_scope: row.get(3)?,
                    hour: row.get::<_, i64>(4)? as u8,
                    minute: row.get::<_, i64>(5)? as u8,
                    timezone_minutes: row.get(6)?,
                    missed_grace_ms: row.get(7)?,
                    enabled: row.get::<_, i64>(8)? != 0,
                    last_slot: row.get(9)?,
                    preset_id: row.get(10)?,
                    preset_revision: row.get::<_, Option<i64>>(11)?.map(|v| v as u64),
                    preset_content_hash: row.get(12)?,
                    workspace_path: row.get(13)?,
                })
            },
        )
        .optional()
}

/// Lists schedules for one owner scope in identifier order, capped at 256 rows.
pub fn list_schedules(
    connection: &Connection,
    owner_scope: &str,
    limit: u32,
) -> rusqlite::Result<Vec<AutomationScheduleRecord>> {
    let mut statement = connection.prepare(
        "SELECT schedule_id, definition_id, revision, owner_scope, hour, minute, timezone_minutes, missed_grace_ms, enabled, last_slot, preset_id, preset_revision, preset_content_hash, workspace_path FROM automation_schedules WHERE owner_scope=?1 ORDER BY schedule_id LIMIT ?2",
    )?;
    let rows = statement.query_map(params![owner_scope, limit.clamp(1, 256)], |row| {
        Ok(AutomationScheduleRecord {
            schedule_id: row.get(0)?,
            definition_id: row.get(1)?,
            revision: row.get::<_, i64>(2)? as u64,
            owner_scope: row.get(3)?,
            hour: row.get::<_, i64>(4)? as u8,
            minute: row.get::<_, i64>(5)? as u8,
            timezone_minutes: row.get(6)?,
            missed_grace_ms: row.get(7)?,
            enabled: row.get::<_, i64>(8)? != 0,
            last_slot: row.get(9)?,
            preset_id: row.get(10)?,
            preset_revision: row.get::<_, Option<i64>>(11)?.map(|v| v as u64),
            preset_content_hash: row.get(12)?,
            workspace_path: row.get(13)?,
        })
    })?;
    rows.collect()
}

/// Lists enabled schedules handled by the simple hourly scheduler.
///
/// Schedules using a background recurrence specification are excluded.
pub fn list_enabled_schedules(
    connection: &Connection,
) -> rusqlite::Result<Vec<AutomationScheduleRecord>> {
    let mut statement = connection.prepare(
        "SELECT schedule_id, definition_id, revision, owner_scope, hour, minute, timezone_minutes, missed_grace_ms, enabled, last_slot, preset_id, preset_revision, preset_content_hash, workspace_path FROM automation_schedules WHERE enabled=1 AND background_spec_json IS NULL ORDER BY schedule_id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(AutomationScheduleRecord {
            schedule_id: row.get(0)?,
            definition_id: row.get(1)?,
            revision: row.get::<_, i64>(2)? as u64,
            owner_scope: row.get(3)?,
            hour: row.get::<_, i64>(4)? as u8,
            minute: row.get::<_, i64>(5)? as u8,
            timezone_minutes: row.get(6)?,
            missed_grace_ms: row.get(7)?,
            enabled: row.get::<_, i64>(8)? != 0,
            last_slot: row.get(9)?,
            preset_id: row.get(10)?,
            preset_revision: row.get::<_, Option<i64>>(11)?.map(|v| v as u64),
            preset_content_hash: row.get(12)?,
            workspace_path: row.get(13)?,
        })
    })?;
    rows.collect()
}

/// Advances a schedule cursor only if it still points at `expected_last_slot`.
/// The compare-and-swap makes scheduler polling safe across Core generations.
pub fn advance_schedule_slot(
    connection: &Connection,
    schedule_id: &str,
    expected_last_slot: Option<&str>,
    next_slot: &str,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    let changed = match expected_last_slot {
        Some(expected) => connection.execute(
            "UPDATE automation_schedules SET last_slot=?1, updated_at_ms=?2 WHERE schedule_id=?3 AND last_slot=?4",
            params![next_slot, now_ms, schedule_id, expected],
        )?,
        None => connection.execute(
            "UPDATE automation_schedules SET last_slot=?1, updated_at_ms=?2 WHERE schedule_id=?3 AND last_slot IS NULL",
            params![next_slot, now_ms, schedule_id],
        )?,
    };
    Ok(changed == 1)
}

/// Inserts an immutable definition revision, leaving an existing revision unchanged.
pub fn insert_definition(
    connection: &Connection,
    record: &AutomationDefinitionRecord,
    now_ms: i64,
) -> rusqlite::Result<()> {
    connection.execute("INSERT INTO automation_definitions (definition_id, revision, owner_scope, definition_json, definition_hash, created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT(definition_id, revision, owner_scope) DO NOTHING", params![record.definition_id, record.revision as i64, record.owner_scope, record.definition_json, record.definition_hash, now_ms])?;
    Ok(())
}

/// Loads a definition revision within its owner scope, if present.
pub fn get_definition(
    connection: &Connection,
    definition_id: &str,
    revision: u64,
    owner_scope: &str,
) -> rusqlite::Result<Option<AutomationDefinitionRecord>> {
    connection.query_row("SELECT definition_id, revision, owner_scope, definition_json, definition_hash FROM automation_definitions WHERE definition_id=?1 AND revision=?2 AND owner_scope=?3", params![definition_id, revision as i64, owner_scope], |row| Ok(AutomationDefinitionRecord { definition_id: row.get(0)?, revision: row.get::<_, i64>(1)? as u64, owner_scope: row.get(2)?, definition_json: row.get(3)?, definition_hash: row.get(4)? })).optional()
}

/// Finds a run by its owner-scoped definition revision and idempotency key.
pub fn find_run_by_idempotency(
    connection: &Connection,
    owner_scope: &str,
    definition_id: &str,
    revision: u64,
    idempotency_key: &str,
) -> rusqlite::Result<Option<AutomationRunRecord>> {
    connection.query_row("SELECT run_id, definition_id, revision, owner_scope, idempotency_key, payload_hash, state, generation, permission_snapshot, approval_snapshot FROM automation_runs WHERE owner_scope=?1 AND definition_id=?2 AND revision=?3 AND idempotency_key=?4", params![owner_scope, definition_id, revision as i64, idempotency_key], map_run).optional()
}

/// Loads a run by identifier, returning `None` when it does not exist.
pub fn get_run(
    connection: &Connection,
    run_id: &str,
) -> rusqlite::Result<Option<AutomationRunRecord>> {
    connection
        .query_row(
            "SELECT run_id, definition_id, revision, owner_scope, idempotency_key, payload_hash, state, generation, permission_snapshot, approval_snapshot FROM automation_runs WHERE run_id=?1",
            [run_id],
            map_run,
        )
        .optional()
}

/// Lists runs for an owner scope, optionally filtered by definition, newest update first.
pub fn list_runs(
    connection: &Connection,
    owner_scope: &str,
    definition_id: &str,
    limit: u32,
) -> rusqlite::Result<Vec<AutomationRunRecord>> {
    let mut statement = connection.prepare(
        "SELECT run_id, definition_id, revision, owner_scope, idempotency_key, payload_hash, state, generation, permission_snapshot, approval_snapshot FROM automation_runs WHERE owner_scope=?1 AND (?2='' OR definition_id=?2) ORDER BY updated_at_ms DESC, run_id DESC LIMIT ?3",
    )?;
    let rows = statement.query_map(
        params![owner_scope, definition_id, limit.clamp(1, 256)],
        map_run,
    )?;
    rows.collect()
}

/// Returns a bounded exact-schedule history in immutable creation order.
/// Updating a terminal run or appending an owner retry receipt does not reorder it.
pub fn list_runs_by_creation(
    connection: &Connection,
    owner_scope: &str,
    definition_id: &str,
    limit: u32,
) -> rusqlite::Result<Vec<AutomationRunRecord>> {
    let mut statement = connection.prepare(
        "SELECT run_id, definition_id, revision, owner_scope, idempotency_key, payload_hash, state, generation, permission_snapshot, approval_snapshot FROM automation_runs WHERE owner_scope=?1 AND definition_id=?2 ORDER BY created_at_ms DESC, run_id DESC LIMIT ?3",
    )?;
    let rows = statement.query_map(
        params![owner_scope, definition_id, limit.clamp(1, 256)],
        map_run,
    )?;
    rows.collect()
}

/// Bounded exact-schedule history of decisive Android Hive records only.
/// Cheap observation/deferred wakes cannot push failures or owner/publication
/// boundaries out of this window. A revision of None includes all revisions.
pub fn list_android_preflight_history(
    connection: &Connection,
    owner_scope: &str,
    definition_id: &str,
    revision: Option<u64>,
    boundary_only: bool,
    limit: u32,
) -> rusqlite::Result<Vec<AutomationRunRecord>> {
    let events = if boundary_only {
        "'android_hive.retry_requested','android_hive.publish_intent'"
    } else {
        "'android_hive.retry_requested','android_hive.publish_intent','android_hive.preflight_attempt_result'"
    };
    let sql=format!("SELECT run_id,definition_id,revision,owner_scope,idempotency_key,payload_hash,state,generation,permission_snapshot,approval_snapshot FROM automation_runs r WHERE owner_scope=?1 AND definition_id=?2 AND (?3 IS NULL OR revision=?3) AND EXISTS(SELECT 1 FROM automation_run_events e WHERE e.run_id=r.run_id AND e.event_type IN ({events})) ORDER BY created_at_ms DESC,run_id DESC LIMIT ?4");
    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map(
        params![
            owner_scope,
            definition_id,
            revision.map(|value| value as i64),
            limit.clamp(1, 256)
        ],
        map_run,
    )?;
    rows.collect()
}

/// Fetch the latest exact event type regardless of total history length.
pub fn latest_run_event(
    connection: &Connection,
    run_id: &str,
    event_type: &str,
) -> rusqlite::Result<Option<AutomationRunEventRecord>> {
    connection.query_row("SELECT run_sequence,event_type,generation,payload_json,created_at_ms FROM automation_run_events WHERE run_id=?1 AND event_type=?2 ORDER BY run_sequence DESC LIMIT 1", params![run_id,event_type], |row| {
        Ok(AutomationRunEventRecord {run_sequence:row.get::<_,i64>(0)? as u64,event_type:row.get(1)?,generation:row.get::<_,i64>(2)? as u64,payload_json:row.get(3)?,created_at_ms:row.get(4)?})
    }).optional()
}

/// Lists events after `after_sequence`, ordered by sequence and capped at 256 rows.
pub fn list_run_events(
    connection: &Connection,
    run_id: &str,
    after_sequence: i64,
    limit: u32,
) -> rusqlite::Result<Vec<AutomationRunEventRecord>> {
    let mut statement = connection.prepare(
        "SELECT run_sequence, event_type, generation, payload_json, created_at_ms FROM automation_run_events WHERE run_id=?1 AND run_sequence>?2 ORDER BY run_sequence LIMIT ?3",
    )?;
    let rows = statement.query_map(
        params![run_id, after_sequence.max(-1), limit.clamp(1, 256)],
        |row| {
            Ok(AutomationRunEventRecord {
                run_sequence: row.get::<_, i64>(0)? as u64,
                event_type: row.get(1)?,
                generation: row.get::<_, i64>(2)? as u64,
                payload_json: row.get(3)?,
                created_at_ms: row.get(4)?,
            })
        },
    )?;
    rows.collect()
}

/// Cancels a run in a cancellable state and appends a cancellation event atomically.
pub fn cancel_run(
    connection: &mut Connection,
    run_id: &str,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    let tx = connection.transaction()?;
    let changed = tx.execute(
        "UPDATE automation_runs SET state='cancelled', updated_at_ms=?1 WHERE run_id=?2 AND state IN ('admitted','queued','starting','running','waiting_approval','retrying','paused','cancelling')",
        params![now_ms, run_id],
    )?;
    if changed == 0 {
        tx.rollback()?;
        return Ok(false);
    }
    let sequence: i64 = tx.query_row(
        "SELECT COALESCE(MAX(run_sequence), -1) + 1 FROM automation_run_events WHERE run_id=?1",
        [run_id],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO automation_run_events (run_id, run_sequence, event_type, generation, payload_json, created_at_ms) SELECT run_id, ?1, 'cancelled', generation, '{}', ?2 FROM automation_runs WHERE run_id=?3",
        params![sequence, now_ms, run_id],
    )?;
    tx.commit()?;
    Ok(true)
}

/// Enables or disables a schedule and returns whether a matching row was updated.
pub fn set_schedule_enabled(
    connection: &Connection,
    schedule_id: &str,
    enabled: bool,
    now_ms: i64,
) -> rusqlite::Result<bool> {
    Ok(connection.execute(
        "UPDATE automation_schedules SET enabled=?1, updated_at_ms=?2 WHERE schedule_id=?3",
        params![enabled as i64, now_ms, schedule_id],
    )? == 1)
}

/// Deletes a schedule while retaining its run history for auditability.
pub fn delete_schedule(connection: &Connection, schedule_id: &str) -> rusqlite::Result<bool> {
    Ok(connection.execute(
        "DELETE FROM automation_schedules WHERE schedule_id=?1",
        [schedule_id],
    )? == 1)
}

/// Inserts a run record with its creation and update timestamps set to `now_ms`.
pub fn insert_run(
    connection: &Connection,
    record: &AutomationRunRecord,
    now_ms: i64,
) -> rusqlite::Result<()> {
    connection.execute("INSERT INTO automation_runs (run_id, definition_id, revision, owner_scope, idempotency_key, payload_hash, state, generation, permission_snapshot, approval_snapshot, created_at_ms, updated_at_ms) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?11)", params![record.run_id, record.definition_id, record.revision as i64, record.owner_scope, record.idempotency_key, record.payload_hash, record.state, record.generation as i64, record.permission_snapshot, record.approval_snapshot, now_ms])?;
    Ok(())
}

/// Atomically applies trigger idempotency.  Callers must compare the payload
/// hash before treating a repeated key as the same request.
pub fn admit_run(
    connection: &Connection,
    record: &AutomationRunRecord,
    now_ms: i64,
) -> rusqlite::Result<AdmitRunResult> {
    if let Some(existing) = find_run_by_idempotency(
        connection,
        &record.owner_scope,
        &record.definition_id,
        record.revision,
        &record.idempotency_key,
    )? {
        return if existing.payload_hash == record.payload_hash {
            Ok(AdmitRunResult::Existing(existing))
        } else {
            Ok(AdmitRunResult::IdempotencyConflict {
                existing_payload_hash: existing.payload_hash,
            })
        };
    }
    insert_run(connection, record, now_ms)?;
    Ok(AdmitRunResult::Inserted)
}

/// Fenced durable transition. The guarded UPDATE and event insert share one
/// SQLite transaction, so stale runners cannot publish a transition.
pub fn transition_run(
    connection: &mut Connection,
    transition: RunTransition<'_>,
) -> rusqlite::Result<bool> {
    let tx = connection.transaction()?;
    let changed = transition_run_in_transaction(&tx, &transition)?;
    if changed {
        tx.commit()?;
    } else {
        tx.rollback()?;
    }
    Ok(changed)
}

fn transition_run_in_transaction(
    tx: &rusqlite::Transaction<'_>,
    transition: &RunTransition<'_>,
) -> rusqlite::Result<bool> {
    let changed = tx.execute("UPDATE automation_runs SET state=?1, updated_at_ms=?2 WHERE run_id=?3 AND state=?4 AND generation=?5", params![transition.to_state, transition.now_ms, transition.run_id, transition.from_state, transition.generation as i64])?;
    if changed == 0 {
        return Ok(false);
    }
    let sequence: i64 = tx.query_row(
        "SELECT COALESCE(MAX(run_sequence), -1) + 1 FROM automation_run_events WHERE run_id=?1",
        [transition.run_id],
        |row| row.get(0),
    )?;
    tx.execute("INSERT INTO automation_run_events (run_id, run_sequence, event_type, generation, payload_json, created_at_ms) VALUES (?1,?2,?3,?4,?5,?6)", params![transition.run_id, sequence, transition.event_type, transition.generation as i64, transition.payload_json, transition.now_ms])?;
    Ok(true)
}

/// Atomically enter the actual running state, freeze chat mode, register its
/// scoped link and accept the real user task as an ordinary conversation turn.
pub fn transition_android_hive_claim(
    connection: &mut Connection,
    transition: RunTransition<'_>,
    chat: AndroidHiveChatClaim<'_>,
) -> rusqlite::Result<bool> {
    if transition.from_state != "queued" || transition.to_state != "running" {
        return Ok(false);
    }
    let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let scope:Option<(String,String,i64,String,String)>=tx.query_row("SELECT r.definition_id,COALESCE(d.android_chat_mode,'new_per_run'),d.android_chat_epoch,d.definition_json,d.definition_hash
        FROM automation_runs r JOIN automation_definitions d ON d.definition_id=r.definition_id
        AND d.revision=r.revision AND d.owner_scope=r.owner_scope
        JOIN automation_schedules s ON s.schedule_id=r.definition_id AND s.definition_id=r.definition_id
        AND s.revision=r.revision AND s.owner_scope=r.owner_scope
        WHERE r.run_id=?1 AND r.owner_scope='android-hive' AND s.enabled=1 AND r.state='queued' AND r.generation=?2",
        params![transition.run_id,transition.generation as i64],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?))).optional()?;
    let Some((schedule, mode, epoch, definition, hash)) = scope else {
        return Ok(false);
    };
    let Ok(definition_data) = serde_json::from_str::<serde_json::Value>(&definition) else {
        return Ok(false);
    };
    let Some(task) = definition_data["task"].as_str() else {
        return Ok(false);
    };
    let valid_chat = |id: &str| {
        id.strip_prefix("android-chat-")
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
    };
    if hex::encode(sha2::Sha256::digest(definition.as_bytes())) != hash
        || definition_data["project"].as_str() != Some(chat.project)
        || hex::encode(sha2::Sha256::digest(task.as_bytes())) != chat.content_hash
        || !serde_json::from_slice::<serde_json::Value>(chat.authoritative_payload)
            .is_ok_and(|value| value["content"].as_str() == Some(task))
        || !valid_chat(chat.shared_chat_id)
        || !valid_chat(chat.run_chat_id)
        || chat.shared_chat_id == chat.run_chat_id
        || !chat
            .turn_id
            .strip_prefix("hive-run-")
            .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
    {
        return Ok(false);
    }
    let chat_id = match mode.as_str() {
        "shared" => chat.shared_chat_id,
        "new_per_run" => chat.run_chat_id,
        _ => return Ok(false),
    };
    let inconsistent: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM android_hive_chat_links
        WHERE chat_id=?1 AND (schedule_id<>?2 OR project<>?3 OR chat_mode<>?4 OR ?4<>'shared'))",
        params![chat_id, schedule, chat.project, mode],
        |row| row.get(0),
    )?;
    let existing: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM conversation_log_metadata WHERE conversation_id=?1)",
        [chat_id],
        |row| row.get(0),
    )?;
    let owned = android_chat_owned(&tx, chat_id)?;
    if inconsistent || existing != owned || android_chat_link(&tx, transition.run_id)?.is_some() {
        return Ok(false);
    }
    let starting = RunTransition {
        run_id: transition.run_id,
        from_state: "queued",
        to_state: "starting",
        generation: transition.generation,
        event_type: transition.event_type,
        payload_json: transition.payload_json,
        now_ms: transition.now_ms,
    };
    let running = RunTransition {
        run_id: transition.run_id,
        from_state: "starting",
        to_state: "running",
        generation: transition.generation,
        event_type: transition.event_type,
        payload_json: transition.payload_json,
        now_ms: transition.now_ms,
    };
    if !transition_run_in_transaction(&tx, &starting)?
        || !transition_run_in_transaction(&tx, &running)?
    {
        return Ok(false);
    }
    tx.execute("INSERT INTO android_hive_chat_links (run_id,schedule_id,project,chat_id,turn_id,chat_mode,chat_mode_epoch,created_at_ms,updated_at_ms)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8)",params![transition.run_id,schedule,chat.project,chat_id,chat.turn_id,mode,epoch,transition.now_ms])?;
    crate::conversation_event_log_store::accept_scheduled_message_in_transaction(
        &tx,
        transition.run_id,
        crate::conversation_event_log_store::AcceptMessageInput {
            conversation_id: chat_id,
            workspace_id: "android-local",
            task_id: chat.turn_id,
            client_message_id: chat.turn_id,
            authoritative_payload: chat.authoritative_payload,
            renderer_payload: chat.renderer_payload,
            content_hash: chat.content_hash,
            timestamp_ms: transition.now_ms,
        },
    )
    .map_err(|_| rusqlite::Error::InvalidQuery)?;
    let started = br#"{"state":"running","steps":[]}"#;
    crate::conversation_event_log_store::append_scheduled_event_in_transaction(
        &tx,
        crate::conversation_event_log_store::NewConversationEvent {
            conversation_id: chat_id,
            workspace_id: "android-local",
            kind: "android_turn_activity",
            category: "android_activity",
            authoritative_payload: started,
            renderer_payload: started,
            correlation_id: Some(chat.turn_id),
            causation_id: None,
            task_id: Some(chat.turn_id),
            run_id: Some(transition.run_id),
            turn_id: Some(chat.turn_id),
            client_message_id: None,
            persistence_class: "durable",
            sensitivity: "user_content",
            timestamp_ms: transition.now_ms,
        },
    )
    .map_err(|_| rusqlite::Error::InvalidQuery)?;
    tx.commit()?;
    Ok(true)
}

/// Store one late observed activity snapshot for an actually claimed, cancelled
/// Android occurrence. No run state, timestamp, lease, result or attempt is
/// changed; identical replay is accepted without inserting another event.
pub fn append_cancelled_android_activity(
    connection: &mut Connection,
    run: &str,
    generation: u64,
    payload: &str,
    at: i64,
) -> rusqlite::Result<bool> {
    let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let allowed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM automation_runs r
        JOIN android_hive_chat_links l ON l.run_id=r.run_id AND l.schedule_id=r.definition_id
        WHERE r.run_id=?1 AND r.owner_scope='android-hive' AND r.state='cancelled' AND r.generation=?2)",
        params![run,generation as i64],|row|row.get(0))?;
    if !allowed {
        return Ok(false);
    }
    if let Some(previous) = latest_run_event(&tx, run, "android_hive.activity")? {
        return Ok(previous.payload_json == payload);
    }
    let sequence: i64 = tx.query_row(
        "SELECT COALESCE(MAX(run_sequence),-1)+1 FROM automation_run_events WHERE run_id=?1",
        [run],
        |row| row.get(0),
    )?;
    tx.execute("INSERT INTO automation_run_events(run_id,run_sequence,event_type,generation,payload_json,created_at_ms)
        VALUES(?1,?2,'android_hive.activity',?3,?4,?5)",params![run,sequence,generation as i64,payload,at])?;
    tx.commit()?;
    Ok(true)
}

/// Mark the metadata timestamp after a terminal real chat projection.
pub fn update_android_chat_timestamp(
    connection: &Connection,
    run: &str,
    at: i64,
    activity_sequence: i64,
) -> rusqlite::Result<bool> {
    Ok(connection.execute("UPDATE android_hive_chat_links SET updated_at_ms=MAX(updated_at_ms,?2),projected_activity_sequence=?3 WHERE run_id=?1",
        params![run,at,activity_sequence])?==1)
}

/// Acquires a run lease when none exists or the existing lease has expired.
///
/// The lease expires at `now_ms + ttl_ms`; an unexpired lease cannot be replaced.
pub fn acquire_lease(
    connection: &Connection,
    run_id: &str,
    owner_id: &str,
    generation: u64,
    now_ms: i64,
    ttl_ms: i64,
) -> rusqlite::Result<bool> {
    let changed = connection.execute("INSERT INTO automation_leases (run_id, owner_id, generation, expires_at_ms) VALUES (?1,?2,?3,?4) ON CONFLICT(run_id) DO UPDATE SET owner_id=excluded.owner_id, generation=excluded.generation, expires_at_ms=excluded.expires_at_ms WHERE automation_leases.expires_at_ms <= ?5", params![run_id, owner_id, generation as i64, now_ms + ttl_ms, now_ms])?;
    Ok(changed == 1)
}

/// Inserts an immutable run snapshot, leaving an existing snapshot identifier unchanged.
pub fn save_snapshot(
    connection: &Connection,
    snapshot: SnapshotInsert<'_>,
) -> rusqlite::Result<()> {
    connection.execute("INSERT OR IGNORE INTO automation_snapshots (snapshot_id, run_id, definition_revision, generation, event_sequence, snapshot_json, checksum_sha256, created_at_ms) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)", params![snapshot.snapshot_id, snapshot.run_id, snapshot.definition_revision as i64, snapshot.generation as i64, snapshot.event_sequence as i64, snapshot.snapshot_json, snapshot.checksum_sha256, snapshot.now_ms])?;
    Ok(())
}

fn map_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<AutomationRunRecord> {
    Ok(AutomationRunRecord {
        run_id: row.get(0)?,
        definition_id: row.get(1)?,
        revision: row.get::<_, i64>(2)? as u64,
        owner_scope: row.get(3)?,
        idempotency_key: row.get(4)?,
        payload_hash: row.get(5)?,
        state: row.get(6)?,
        generation: row.get::<_, i64>(7)? as u64,
        permission_snapshot: row.get(8)?,
        approval_snapshot: row.get(9)?,
    })
}

#[cfg(test)]
#[path = "automation_store_tests.rs"]
mod tests;
