//! Separate, explicitly consented, one-shot appearance snapshot bridge.
use super::snapshot_transfer::{SnapshotBinding, SnapshotTransfer};
use super::{active_scope, load_active_connection, public_fingerprint, valid_proposal_id};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use evohime_local_storage::LocalDatabase;
use evohime_service_contract::remote_conversation_channels::ChannelConnection;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};

const TTL: i64 = 30_000;
const LEASE: i64 = 15_000;
const AUTHORIZED: i64 = 5_000;
const MAX_REQUESTS: i64 = 4096;
const MAX_PER_CONNECTION: i64 = 128;
const MAX_CHUNK_BASE64: usize = 5464;
const REGION: &str = "appearance_theme_cards";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Target {
    navigation_operation_id: String,
    view_generation: String,
}

impl Target {
    pub fn digest(&self) -> Result<String, &'static str> {
        if !valid_proposal_id(&self.navigation_operation_id)
            || !valid_proposal_id(&self.view_generation)
        {
            return Err("invalid_request");
        }
        serde_json::to_vec(self)
            .map(|v| crate::sha256_hex(&v))
            .map_err(|_| "invalid_request")
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SnapshotRequest {
    pub operation_id: String,
    navigation_operation_id: String,
    view_generation: String,
    pub signature: String,
}

impl SnapshotRequest {
    pub fn target(&self) -> Target {
        Target {
            navigation_operation_id: self.navigation_operation_id.clone(),
            view_generation: self.view_generation.clone(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SnapshotReceipt {
    pub operation_id: String,
    pub signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OwnerLease {
    operation_id: String,
    lease: String,
    view_generation: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OwnerBegin {
    operation_id: String,
    lease: String,
    view_generation: String,
    width: u32,
    height: u32,
    total_bytes: usize,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OwnerChunk {
    operation_id: String,
    lease: String,
    view_generation: String,
    index: usize,
    chunk_base64: String,
    final_chunk: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OwnerFinish {
    operation_id: String,
    lease: String,
    view_generation: String,
    outcome: String,
}

#[derive(Debug)]
struct Row {
    connection: String,
    operation: String,
    revision: u64,
    fingerprint: String,
    navigation: String,
    generation: String,
    state: String,
    expires: i64,
    lease: Option<String>,
    owner: Option<String>,
    lease_expires: Option<i64>,
}

static TRANSFER: OnceLock<Mutex<Option<(String, String, SnapshotTransfer)>>> = OnceLock::new();
fn transfer() -> &'static Mutex<Option<(String, String, SnapshotTransfer)>> {
    TRANSFER.get_or_init(|| Mutex::new(None))
}
fn now() -> i64 {
    crate::task_memory::now_millis() as i64
}

fn schema(db: &Connection) -> Result<(), &'static str> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS local_assistant_ui_snapshots (
         connection_id TEXT NOT NULL, operation_id TEXT NOT NULL, grant_revision INTEGER NOT NULL,
         fingerprint TEXT NOT NULL, navigation_operation_id TEXT NOT NULL, view_generation TEXT NOT NULL,
         state TEXT NOT NULL CHECK(state IN ('pending','leased','authorized','captured','blocked','stale','expired','unknown','consumed')),
         expires_at INTEGER NOT NULL, lease TEXT, owner_session TEXT, lease_expires INTEGER,
         PRIMARY KEY(connection_id,operation_id), UNIQUE(connection_id,navigation_operation_id,view_generation))"
    ).map_err(|_| "storage_failed")
}

fn load(db: &Connection, connection: &str, operation: &str) -> Result<Option<Row>, &'static str> {
    db.query_row(
        "SELECT connection_id,operation_id,grant_revision,fingerprint,navigation_operation_id,view_generation,
         state,expires_at,lease,owner_session,lease_expires FROM local_assistant_ui_snapshots WHERE connection_id=?1 AND operation_id=?2",
        params![connection,operation],
        |r| Ok(Row { connection:r.get(0)?, operation:r.get(1)?, revision:r.get(2)?, fingerprint:r.get(3)?,
            navigation:r.get(4)?, generation:r.get(5)?, state:r.get(6)?, expires:r.get(7)?, lease:r.get(8)?, owner:r.get(9)?, lease_expires:r.get(10)? })
    ).optional().map_err(|_| "storage_failed")
}

fn authorized(grant: &ChannelConnection, current: i64) -> bool {
    active_scope(grant, current)
        .is_ok_and(|scope| scope.scope_kind.has_all_projects() && scope.allow_ui_snapshot)
}

fn nav_applied(
    db: &Connection,
    grant: &ChannelConnection,
    navigation: &str,
    generation: &str,
    current: i64,
) -> bool {
    if !authorized(grant, current) {
        return false;
    }
    // Only the safe appearance tab navigation operation of this exact grant.
    // Other views, historical permissions, or a stale navigation are denied.
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_assistant_ui_views WHERE connection_id=?1
         AND operation_id=?2 AND view_generation=?3 AND grant_revision=?4 AND fingerprint=?5
         AND view='settings' AND chat_id IS NULL AND project_id IS NULL AND state='applied'
         AND updated_at<=?6 AND updated_at>=?7)",
        params![
            grant.connection_id,
            navigation,
            generation,
            grant.revision,
            match public_fingerprint(&grant.external_identity) {
                Ok(v) => v,
                Err(_) => return false,
            },
            current,
            current.saturating_sub(TTL)
        ],
        |r| r.get::<_, bool>(0),
    )
    .unwrap_or(false)
}

fn row_authorized(db: &Connection, row: &Row, current: i64) -> bool {
    load_active_connection(db, &row.connection, current).is_ok_and(|grant| {
        grant.revision == row.revision
            && public_fingerprint(&grant.external_identity).is_ok_and(|v| v == row.fingerprint)
            && nav_applied(db, &grant, &row.navigation, &row.generation, current)
    })
}

fn discard(row: &Row) {
    if let Ok(mut slot) = transfer().lock() {
        if slot.as_ref().is_some_and(|(connection, operation, _)| {
            connection == &row.connection && operation == &row.operation
        }) {
            *slot = None;
        }
    }
}

fn expire(db: &Connection, current: i64) -> Result<(), &'static str> {
    db.execute(
        "UPDATE local_assistant_ui_snapshots SET state=CASE WHEN state IN ('authorized','captured') THEN 'unknown' ELSE 'expired' END,
         lease=NULL,owner_session=NULL,lease_expires=NULL WHERE state IN ('pending','leased','authorized','captured')
         AND (expires_at<=?1 OR (state IN ('leased','authorized','captured') AND lease_expires<=?1))",
        [current]
    ).map_err(|_| "storage_failed")?;
    // Check RAM transfer even if no signed caller consumes it; every poll
    // sweeps expiry or regrant. A restarted Core never reconstructs pixels.
    let mut slot = transfer().lock().map_err(|_| "storage_failed")?;
    if let Some((connection, operation, _)) = slot.as_ref() {
        let live = load(db, connection, operation)?.is_some_and(|row| {
            matches!(row.state.as_str(), "authorized" | "captured")
                && row_authorized(db, &row, current)
                && row.lease_expires.is_some_and(|v| v > current)
        });
        if !live {
            *slot = None;
        }
    }
    Ok(())
}

fn project(row: &Row) -> Value {
    json!({"schema_version":1,"operation_id":row.operation,"navigation_operation_id":row.navigation,
        "view_generation":row.generation,"state":row.state,"region":REGION})
}

fn public_metadata(row: &Row) -> Value {
    let mut value = project(row);
    // Only the signed one-time consume may return a captured state and bytes.
    if row.state == "captured" {
        value["state"] = json!("authorized");
    }
    value
}

fn change(db: &Connection, row: &Row, state: &str) -> Result<Value, &'static str> {
    if db.execute("UPDATE local_assistant_ui_snapshots SET state=?3,lease=NULL,owner_session=NULL,lease_expires=NULL
        WHERE connection_id=?1 AND operation_id=?2 AND state=?4",
        params![row.connection,row.operation,state,row.state]).map_err(|_|"storage_failed")? != 1 {
        return Err("snapshot_stale");
    }
    Ok(project(
        &load(db, &row.connection, &row.operation)?.ok_or("storage_failed")?,
    ))
}

fn binding(row: &Row) -> Result<SnapshotBinding, &'static str> {
    Ok(SnapshotBinding {
        connection_id: row.connection.clone(),
        grant_revision: row.revision,
        owner_session: row.owner.clone().ok_or("snapshot_stale")?,
        operation_id: row.operation.clone(),
        navigation_operation_id: row.navigation.clone(),
        view_generation: row.generation.clone(),
        expires_at_ms: row.lease_expires.ok_or("snapshot_stale")?,
    })
}

pub(super) fn submit_or_receipt(
    database: &LocalDatabase,
    grant: &ChannelConnection,
    operation: &str,
    target: Option<&Target>,
    current: i64,
) -> Result<Value, &'static str> {
    if !valid_proposal_id(operation) || !authorized(grant, current) {
        return Err("permission_denied");
    }
    let db = database.connection();
    schema(db)?;
    expire(db, current)?;
    let previous = load(db, &grant.connection_id, operation)?;
    if let Some(row) = previous {
        if row.revision != grant.revision
            || public_fingerprint(&grant.external_identity)? != row.fingerprint
        {
            return Err("snapshot_not_available");
        }
        if let Some(target) = target {
            if target.navigation_operation_id != row.navigation
                || target.view_generation != row.generation
            {
                return Err("snapshot_conflict");
            }
            // Replaying the request never consumes or retries image capture.
            return Ok(public_metadata(&row));
        }
        if !row_authorized(db, &row, current)
            && matches!(
                row.state.as_str(),
                "pending" | "leased" | "authorized" | "captured"
            )
        {
            discard(&row);
            return change(db, &row, "stale");
        }
        if row.state != "captured" {
            return Ok(project(&row));
        }
        let mut slot = transfer().lock().map_err(|_| "storage_failed")?;
        let Some((connection, stored_operation, mut stored)) = slot.take() else {
            return change(db, &row, "unknown");
        };
        if connection != row.connection || stored_operation != row.operation {
            *slot = Some((connection, stored_operation, stored));
            return change(db, &row, "unknown");
        }
        let binding = binding(&row)?;
        // Persist consumed first. A loss after this transition never retries.
        change(db, &row, "consumed")?;
        let image = stored
            .consume(&binding, current, true)
            .map_err(|_| "snapshot_unavailable")?;
        let mut receipt = project(&row);
        receipt["mime_type"] = json!("image/png");
        receipt["width"] = json!(image.width);
        receipt["height"] = json!(image.height);
        receipt["image_base64"] = json!(STANDARD.encode(image.bytes));
        return Ok(receipt);
    }
    let target = target.ok_or("snapshot_not_available")?;
    target.digest()?;
    if !nav_applied(
        db,
        grant,
        &target.navigation_operation_id,
        &target.view_generation,
        current,
    ) {
        return Err("snapshot_navigation_unavailable");
    }
    let (total,own):(i64,i64)=db.query_row("SELECT count(*),count(CASE WHEN connection_id=?1 THEN 1 END) FROM local_assistant_ui_snapshots",
        [&grant.connection_id], |r|Ok((r.get(0)?,r.get(1)?))).map_err(|_|"storage_failed")?;
    if total >= MAX_REQUESTS || own >= MAX_PER_CONNECTION {
        return Err("snapshot_capacity");
    }
    let used:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM local_assistant_ui_snapshots WHERE connection_id=?1 AND navigation_operation_id=?2 AND view_generation=?3)",
        params![grant.connection_id,target.navigation_operation_id,target.view_generation],|r|r.get(0)).map_err(|_|"storage_failed")?;
    if used {
        return Err("snapshot_conflict");
    }
    // Single outstanding capture, no background queue or replay.
    let active:i64=db.query_row("SELECT count(*) FROM local_assistant_ui_snapshots WHERE state IN ('pending','leased','authorized','captured')",[],|r|r.get(0)).map_err(|_|"storage_failed")?;
    if active != 0 {
        return Err("snapshot_busy");
    }
    db.execute("INSERT INTO local_assistant_ui_snapshots(connection_id,operation_id,grant_revision,fingerprint,navigation_operation_id,view_generation,state,expires_at)
        VALUES(?1,?2,?3,?4,?5,?6,'pending',?7)",params![grant.connection_id,operation,grant.revision,public_fingerprint(&grant.external_identity)?,target.navigation_operation_id,target.view_generation,
        current.saturating_add(TTL).min(grant.expires_at_ms)]).map_err(|_|"storage_failed")?;
    Ok(project(
        &load(db, &grant.connection_id, operation)?.ok_or("storage_failed")?,
    ))
}

pub(super) fn owner_request(database: &LocalDatabase, owner: &str) -> Result<Value, &'static str> {
    if owner.is_empty() {
        return Err("permission_denied");
    }
    let db = database.connection();
    schema(db)?;
    let current = now();
    expire(db, current)?;
    let next:Option<(String,String)>=db.query_row("SELECT connection_id,operation_id FROM local_assistant_ui_snapshots WHERE state='pending' LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(|_|"storage_failed")?;
    let Some((c, o)) = next else {
        return Ok(json!({"schema_version":1,"request":null}));
    };
    let row = load(db, &c, &o)?.ok_or("storage_failed")?;
    if !row_authorized(db, &row, current) {
        change(db, &row, "stale")?;
        return Ok(json!({"schema_version":1,"request":null}));
    }
    let lease = uuid::Uuid::new_v4().to_string();
    let deadline = current.saturating_add(LEASE).min(row.expires);
    if db.execute("UPDATE local_assistant_ui_snapshots SET state='leased',lease=?3,owner_session=?4,lease_expires=?5 WHERE connection_id=?1 AND operation_id=?2 AND state='pending'",
        params![c,o,lease,owner,deadline]).map_err(|_|"storage_failed")?!=1 { return Err("snapshot_stale"); }
    Ok(
        json!({"schema_version":1,"request":{"connection_id":c,"grant_revision":row.revision,"operation_id":o,
        "navigation_operation_id":row.navigation,"view_generation":row.generation,"lease":lease,"lease_expires_at_ms":deadline}}),
    )
}

struct OwnerRowLease<'a> {
    operation: &'a str,
    lease: &'a str,
    generation: &'a str,
}

fn owner_row(
    db: &Connection,
    owner: &str,
    connection: &str,
    revision: u64,
    binding: OwnerRowLease<'_>,
    state: &str,
    current: i64,
) -> Result<Row, &'static str> {
    let OwnerRowLease {
        operation,
        lease,
        generation,
    } = binding;
    schema(db)?;
    expire(db, current)?;
    let row = load(db, connection, operation)?.ok_or("snapshot_not_available")?;
    if row.state != state
        || row.revision != revision
        || row.owner.as_deref() != Some(owner)
        || row.lease.as_deref() != Some(lease)
        || row.generation != generation
        || row.lease_expires.is_none_or(|v| v <= current)
        || !row_authorized(db, &row, current)
    {
        return Err("snapshot_stale");
    }
    Ok(row)
}

pub(super) fn owner_authorize(
    database: &LocalDatabase,
    owner: &str,
    connection: &str,
    revision: u64,
    input: OwnerLease,
) -> Result<Value, &'static str> {
    let db = database.connection();
    let current = now();
    let row = owner_row(
        db,
        owner,
        connection,
        revision,
        OwnerRowLease {
            operation: &input.operation_id,
            lease: &input.lease,
            generation: &input.view_generation,
        },
        "leased",
        current,
    )?;
    let deadline = current
        .saturating_add(AUTHORIZED)
        .min(row.expires)
        .min(row.lease_expires.ok_or("snapshot_stale")?);
    if db.execute("UPDATE local_assistant_ui_snapshots SET state='authorized',lease_expires=?3 WHERE connection_id=?1 AND operation_id=?2 AND state='leased'",
        params![row.connection,row.operation,deadline]).map_err(|_|"storage_failed")?!=1 { return Err("snapshot_stale"); }
    Ok(
        json!({"schema_version":1,"operation_id":row.operation,"view_generation":row.generation,"state":"authorized","lease_expires_at_ms":deadline}),
    )
}

pub(super) fn owner_begin(
    database: &LocalDatabase,
    owner: &str,
    connection: &str,
    revision: u64,
    input: OwnerBegin,
) -> Result<Value, &'static str> {
    let db = database.connection();
    let current = now();
    let row = owner_row(
        db,
        owner,
        connection,
        revision,
        OwnerRowLease {
            operation: &input.operation_id,
            lease: &input.lease,
            generation: &input.view_generation,
        },
        "authorized",
        current,
    )?;
    let mut slot = transfer().lock().map_err(|_| "storage_failed")?;
    if slot.is_some() {
        return Err("snapshot_busy");
    }
    let stored = SnapshotTransfer::new(
        binding(&row)?,
        current,
        input.total_bytes,
        &input.sha256,
        input.width,
        input.height,
    )?;
    *slot = Some((row.connection.clone(), row.operation.clone(), stored));
    // Expire volatile image bytes even if the owner disconnects and no poll
    // occurs. A tombstone remains; a later receipt can only be unknown.
    let c = row.connection.clone();
    let o = row.operation.clone();
    let remaining = row
        .lease_expires
        .ok_or("snapshot_stale")?
        .saturating_sub(current) as u64;
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(remaining)).await;
        if let Ok(mut slot) = transfer().lock() {
            if slot
                .as_ref()
                .is_some_and(|(connection, operation, _)| connection == &c && operation == &o)
            {
                *slot = None;
            }
        }
    });
    Ok(project(&row))
}

pub(super) fn owner_chunk(
    database: &LocalDatabase,
    owner: &str,
    connection: &str,
    revision: u64,
    input: OwnerChunk,
) -> Result<Value, &'static str> {
    let db = database.connection();
    let current = now();
    let row = owner_row(
        db,
        owner,
        connection,
        revision,
        OwnerRowLease {
            operation: &input.operation_id,
            lease: &input.lease,
            generation: &input.view_generation,
        },
        "authorized",
        current,
    )?;
    if input.chunk_base64.len() > MAX_CHUNK_BASE64 {
        discard(&row);
        change(db, &row, "unknown")?;
        return Err("snapshot_transfer_bounds");
    }
    let bytes = match STANDARD.decode(&input.chunk_base64) {
        Ok(bytes) if STANDARD.encode(&bytes) == input.chunk_base64 => bytes,
        _ => {
            discard(&row);
            change(db, &row, "unknown")?;
            return Err("snapshot_image_invalid");
        }
    };
    let mut slot = transfer().lock().map_err(|_| "storage_failed")?;
    let Some((c, o, stored)) = slot.as_mut() else {
        return Err("snapshot_unavailable");
    };
    if c.as_str() != row.connection.as_str() || o.as_str() != row.operation.as_str() {
        return Err("snapshot_stale");
    }
    if let Err(code) = stored.append(
        &binding(&row)?,
        current,
        true,
        input.index,
        &bytes,
        input.final_chunk,
    ) {
        *slot = None;
        change(db, &row, "unknown")?;
        return Err(code);
    }
    if input.final_chunk
        && db.execute("UPDATE local_assistant_ui_snapshots SET state='captured' WHERE connection_id=?1 AND operation_id=?2 AND state='authorized'",
            params![row.connection,row.operation]).map_err(|_|"storage_failed")?!=1
    {
        *slot = None;
        return Err("snapshot_stale");
    }
    Ok(project(
        &load(db, &row.connection, &row.operation)?.ok_or("storage_failed")?,
    ))
}

pub(super) fn owner_finish(
    database: &LocalDatabase,
    owner: &str,
    connection: &str,
    revision: u64,
    input: OwnerFinish,
) -> Result<Value, &'static str> {
    if !matches!(input.outcome.as_str(), "blocked" | "stale") {
        return Err("invalid_request");
    }
    let db = database.connection();
    let current = now();
    // A renderer may fail before redeeming the lease as well as after.
    let row = owner_row(
        db,
        owner,
        connection,
        revision,
        OwnerRowLease {
            operation: &input.operation_id,
            lease: &input.lease,
            generation: &input.view_generation,
        },
        "authorized",
        current,
    )
    .or_else(|_| {
        owner_row(
            db,
            owner,
            connection,
            revision,
            OwnerRowLease {
                operation: &input.operation_id,
                lease: &input.lease,
                generation: &input.view_generation,
            },
            "leased",
            current,
        )
    })?;
    discard(&row);
    change(db, &row, &input.outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_service_contract::remote_conversation_channels::{ConnectionState, Provider};

    fn grant(snapshot: bool) -> ChannelConnection {
        ChannelConnection {
            schema_version: 1,
            connection_id: "connection".into(),
            owner_scope: json!({"scope_kind":"full_control","project_id":"","binding_digest":"",
                "allow_proposals":true,"allow_ui_snapshot":snapshot})
            .to_string(),
            provider: Provider::Generic,
            external_identity: "a".repeat(64),
            state: ConnectionState::Active,
            revision: 7,
            queue_limit: 1,
            attachment_limit_bytes: 0,
            expires_at_ms: 100_000,
        }
    }

    #[test]
    fn exact_current_appearance_navigation_and_explicit_scope_only() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE local_assistant_ui_views(connection_id TEXT,operation_id TEXT,view_generation TEXT,
            grant_revision INTEGER,fingerprint TEXT,view TEXT,chat_id TEXT,project_id TEXT,state TEXT,updated_at INTEGER)").unwrap();
        let fingerprint = public_fingerprint(&grant(true).external_identity).unwrap();
        let navigation = "f6b6ac8b-f328-4e31-b9be-ebe418fae79d";
        let generation = "b4aa29b8-bae4-43c6-b2e0-afe30ad037d1";
        db.execute("INSERT INTO local_assistant_ui_views VALUES('connection',?1,?2,7,?3,'settings',NULL,NULL,'applied',1000)",
            params![navigation,generation,fingerprint]).unwrap();
        assert!(nav_applied(&db, &grant(true), navigation, generation, 2000));
        assert!(!nav_applied(
            &db,
            &grant(false),
            navigation,
            generation,
            2000
        ));
        assert!(!nav_applied(&db, &grant(true), "other", generation, 2000));
        assert!(!nav_applied(&db, &grant(true), navigation, "other", 2000));
        assert!(!nav_applied(
            &db,
            &grant(true),
            navigation,
            generation,
            31_001
        ));
        let mut regrant = grant(true);
        regrant.revision = 8;
        assert!(!nav_applied(&db, &regrant, navigation, generation, 2000));
        db.execute("UPDATE local_assistant_ui_views SET view='chat'", [])
            .unwrap();
        assert!(!nav_applied(
            &db,
            &grant(true),
            navigation,
            generation,
            2000
        ));
    }
}
