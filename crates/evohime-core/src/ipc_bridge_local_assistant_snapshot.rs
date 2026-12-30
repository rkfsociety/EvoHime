//! Separate, explicitly consented, one-shot UI snapshot bridge.
use super::snapshot_transfer::{SnapshotBinding, SnapshotTransfer};
use super::{active_scope, load_active_connection, public_fingerprint, valid_proposal_id};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use evohime_local_storage::LocalDatabase;
use evohime_service_contract::remote_conversation_channels::ChannelConnection;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};

const APPEARANCE_TTL: i64 = 30_000;
const WINDOW_TTL: i64 = 45_000;
const WINDOW_LEASE: i64 = 20_000;
const WINDOW_AUTHORIZED: i64 = 15_000;
const WINDOW_SCOPE_VERSION: i64 = 1;
const LEASE: i64 = 15_000;
const AUTHORIZED: i64 = 5_000;
const MAX_REQUESTS: i64 = 4096;
const MAX_PER_CONNECTION: i64 = 128;
const MAX_CHUNK_BASE64: usize = 5464;
const REGION_APPEARANCE: &str = "appearance_theme_cards";
const REGION_WINDOW: &str = "app_window";

#[derive(Serialize)]
struct AppearanceTargetDigest<'a> {
    navigation_operation_id: &'a str,
    view_generation: &'a str,
}

#[derive(Serialize)]
struct WindowTargetDigest<'a> {
    region: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Appearance {
        navigation_operation_id: String,
        view_generation: String,
    },
    AppWindow,
}

impl Target {
    pub fn digest(&self) -> Result<String, &'static str> {
        match self {
            Self::Appearance {
                navigation_operation_id,
                view_generation,
            } => {
                if !valid_proposal_id(navigation_operation_id)
                    || !valid_proposal_id(view_generation)
                {
                    return Err("invalid_request");
                }
                serde_json::to_vec(&AppearanceTargetDigest {
                    navigation_operation_id,
                    view_generation,
                })
                .map(|v| crate::sha256_hex(&v))
                .map_err(|_| "invalid_request")
            }
            Self::AppWindow => serde_json::to_vec(&WindowTargetDigest {
                region: REGION_WINDOW,
            })
            .map(|v| crate::sha256_hex(&v))
            .map_err(|_| "invalid_request"),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SnapshotRequest {
    pub operation_id: String,
    #[serde(default)]
    navigation_operation_id: Option<String>,
    #[serde(default)]
    view_generation: Option<String>,
    #[serde(default)]
    region: Option<String>,
    pub signature: String,
}

impl SnapshotRequest {
    pub fn target(&self) -> Result<Target, &'static str> {
        match (
            self.navigation_operation_id.as_deref(),
            self.view_generation.as_deref(),
            self.region.as_deref(),
        ) {
            (Some(navigation), Some(generation), None | Some(REGION_APPEARANCE)) => {
                let target = Target::Appearance {
                    navigation_operation_id: navigation.to_owned(),
                    view_generation: generation.to_owned(),
                };
                target.digest()?;
                Ok(target)
            }
            (None, None, Some(REGION_WINDOW)) => Ok(Target::AppWindow),
            _ => Err("invalid_request"),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SnapshotReceipt {
    pub operation_id: String,
    #[serde(default)]
    region: Option<String>,
    pub signature: String,
}

impl SnapshotReceipt {
    pub fn window_requested(&self) -> Result<bool, &'static str> {
        match self.region.as_deref() {
            None => Ok(false),
            Some(REGION_WINDOW) => Ok(true),
            _ => Err("invalid_request"),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OwnerLease {
    operation_id: String,
    lease: String,
    #[serde(default)]
    view_generation: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OwnerBegin {
    operation_id: String,
    lease: String,
    #[serde(default)]
    view_generation: Option<String>,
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
    #[serde(default)]
    view_generation: Option<String>,
    index: usize,
    chunk_base64: String,
    final_chunk: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OwnerFinish {
    operation_id: String,
    lease: String,
    #[serde(default)]
    view_generation: Option<String>,
    outcome: String,
    #[serde(default)]
    diagnostic_reason: Option<SnapshotDiagnosticReason>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum SnapshotDiagnosticReason {
    WindowPreconditionRejected,
    RendererAttestationRejected,
    PresentationChanged,
    CaptureFailed,
    ImageTooLarge,
}

#[derive(Debug)]
struct Row {
    connection: String,
    operation: String,
    revision: u64,
    fingerprint: String,
    region: String,
    window_scope_version: i64,
    navigation: Option<String>,
    generation: Option<String>,
    state: String,
    expires: i64,
    lease: Option<String>,
    owner: Option<String>,
    lease_expires: Option<i64>,
    diagnostic_reason: Option<String>,
}

impl Row {
    fn is_window(&self) -> bool {
        self.region == REGION_WINDOW
    }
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
         diagnostic_reason TEXT,
         PRIMARY KEY(connection_id,operation_id), UNIQUE(connection_id,navigation_operation_id,view_generation));
         CREATE TABLE IF NOT EXISTS local_assistant_ui_window_snapshots (
         connection_id TEXT NOT NULL, operation_id TEXT NOT NULL, grant_revision INTEGER NOT NULL,
         fingerprint TEXT NOT NULL,
         state TEXT NOT NULL CHECK(state IN ('pending','leased','authorized','captured','blocked','stale','expired','unknown','consumed')),
         expires_at INTEGER NOT NULL, lease TEXT, owner_session TEXT, lease_expires INTEGER,
         scope_version INTEGER NOT NULL DEFAULT 0,
         diagnostic_reason TEXT,
         PRIMARY KEY(connection_id,operation_id));"
    ).map_err(|_| "storage_failed")?;
    // Rows from the earlier appearance-only experiment are not a grant. A
    // newly approved window scope never upgrades a historical request.
    let has_scope_version: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('local_assistant_ui_window_snapshots') WHERE name='scope_version')",
        [],
        |row| row.get(0),
    ).map_err(|_| "storage_failed")?;
    if !has_scope_version {
        db.execute(
            "ALTER TABLE local_assistant_ui_window_snapshots ADD COLUMN scope_version INTEGER NOT NULL DEFAULT 0",
            [],
        ).map_err(|_| "storage_failed")?;
    }
    for table in [
        "local_assistant_ui_snapshots",
        "local_assistant_ui_window_snapshots",
    ] {
        let has_reason: bool = db
            .query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name='diagnostic_reason')"
                ),
                [],
                |row| row.get(0),
            )
            .map_err(|_| "storage_failed")?;
        if !has_reason {
            db.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN diagnostic_reason TEXT"
            ))
            .map_err(|_| "storage_failed")?;
        }
    }
    Ok(())
}

fn load_window(
    db: &Connection,
    connection: &str,
    operation: &str,
) -> Result<Option<Row>, &'static str> {
    db.query_row(
        "SELECT connection_id,operation_id,grant_revision,fingerprint,
         state,expires_at,lease,owner_session,lease_expires,scope_version,diagnostic_reason FROM local_assistant_ui_window_snapshots WHERE connection_id=?1 AND operation_id=?2",
        params![connection, operation],
        |r| Ok(Row {
            connection: r.get(0)?,
            operation: r.get(1)?,
            revision: r.get(2)?,
            fingerprint: r.get(3)?,
            region: REGION_WINDOW.to_owned(),
            window_scope_version: r.get(9)?,
            navigation: None,
            generation: None,
            state: r.get(4)?,
            expires: r.get(5)?,
            lease: r.get(6)?,
            owner: r.get(7)?,
            lease_expires: r.get(8)?,
            diagnostic_reason: r.get(10)?,
        }),
    ).optional().map_err(|_| "storage_failed")
}

fn load_appearance(
    db: &Connection,
    connection: &str,
    operation: &str,
) -> Result<Option<Row>, &'static str> {
    db.query_row(
        "SELECT connection_id,operation_id,grant_revision,fingerprint,navigation_operation_id,view_generation,
         state,expires_at,lease,owner_session,lease_expires,diagnostic_reason FROM local_assistant_ui_snapshots WHERE connection_id=?1 AND operation_id=?2",
        params![connection, operation],
        |r| Ok(Row {
            connection: r.get(0)?,
            operation: r.get(1)?,
            revision: r.get(2)?,
            fingerprint: r.get(3)?,
            region: REGION_APPEARANCE.to_owned(),
            window_scope_version: 0,
            navigation: Some(r.get(4)?),
            generation: Some(r.get(5)?),
            state: r.get(6)?,
            expires: r.get(7)?,
            lease: r.get(8)?,
            owner: r.get(9)?,
            lease_expires: r.get(10)?,
            diagnostic_reason: r.get(11)?,
        }),
    ).optional().map_err(|_| "storage_failed")
}

fn load(db: &Connection, connection: &str, operation: &str) -> Result<Option<Row>, &'static str> {
    if let Some(row) = load_window(db, connection, operation)? {
        return Ok(Some(row));
    }
    load_appearance(db, connection, operation)
}

fn authorized(grant: &ChannelConnection, current: i64) -> bool {
    active_scope(grant, current)
        .is_ok_and(|scope| scope.scope_kind.has_all_projects() && scope.allow_ui_snapshot)
}

fn window_authorized(grant: &ChannelConnection, current: i64) -> bool {
    active_scope(grant, current)
        .is_ok_and(|scope| scope.scope_kind.has_all_projects() && scope.allow_ui_window_snapshot)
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
            current.saturating_sub(APPEARANCE_TTL)
        ],
        |r| r.get::<_, bool>(0),
    )
    .unwrap_or(false)
}

fn row_authorized(db: &Connection, row: &Row, current: i64) -> bool {
    load_active_connection(db, &row.connection, current).is_ok_and(|grant| {
        if grant.revision != row.revision
            || !public_fingerprint(&grant.external_identity).is_ok_and(|v| v == row.fingerprint)
        {
            return false;
        }
        if row.is_window() {
            return row.window_scope_version == WINDOW_SCOPE_VERSION
                && row.navigation.is_none()
                && row.generation.is_none()
                && window_authorized(&grant, current);
        }
        match (row.navigation.as_deref(), row.generation.as_deref()) {
            (Some(navigation), Some(generation)) => {
                nav_applied(db, &grant, navigation, generation, current)
            }
            _ => false,
        }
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
        [current],
    ).map_err(|_| "storage_failed")?;
    db.execute(
        "UPDATE local_assistant_ui_window_snapshots SET state=CASE WHEN state IN ('authorized','captured') THEN 'unknown' ELSE 'stale' END,
         lease=NULL,owner_session=NULL,lease_expires=NULL WHERE state IN ('pending','leased','authorized','captured')
         AND (scope_version<>?1 OR expires_at<=?2 OR (state IN ('leased','authorized','captured') AND lease_expires<=?2))",
        params![WINDOW_SCOPE_VERSION, current],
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
    let mut value = json!({
        "schema_version": 1,
        "operation_id": row.operation,
        "navigation_operation_id": row.navigation,
        "view_generation": row.generation,
        "state": row.state,
        "region": row.region
    });
    if let Some(reason) = row.diagnostic_reason.as_deref() {
        value["diagnostic_reason"] = json!(reason);
    }
    value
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
    let sql = if row.is_window() {
        "UPDATE local_assistant_ui_window_snapshots SET state=?3,lease=NULL,owner_session=NULL,lease_expires=NULL
         WHERE connection_id=?1 AND operation_id=?2 AND state=?4"
    } else {
        "UPDATE local_assistant_ui_snapshots SET state=?3,lease=NULL,owner_session=NULL,lease_expires=NULL
         WHERE connection_id=?1 AND operation_id=?2 AND state=?4"
    };
    if db
        .execute(
            sql,
            params![row.connection, row.operation, state, row.state],
        )
        .map_err(|_| "storage_failed")?
        != 1
    {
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
        region: row.region.clone(),
        navigation_operation_id: row.navigation.clone(),
        view_generation: row.generation.clone(),
        expires_at_ms: row.lease_expires.ok_or("snapshot_stale")?,
    })
}

fn target_matches_row(target: &Target, row: &Row) -> bool {
    match target {
        Target::AppWindow => row.is_window(),
        Target::Appearance {
            navigation_operation_id,
            view_generation,
        } => {
            !row.is_window()
                && row.navigation.as_deref() == Some(navigation_operation_id.as_str())
                && row.generation.as_deref() == Some(view_generation.as_str())
        }
    }
}

pub(super) fn submit_or_receipt(
    database: &LocalDatabase,
    grant: &ChannelConnection,
    operation: &str,
    target: Option<&Target>,
    receipt_window: bool,
    current: i64,
) -> Result<Value, &'static str> {
    if target.is_some() && receipt_window {
        return Err("invalid_request");
    }
    let scope_allowed = match target {
        Some(Target::AppWindow) => window_authorized(grant, current),
        Some(Target::Appearance { .. }) => authorized(grant, current),
        None if receipt_window => window_authorized(grant, current),
        None => authorized(grant, current),
    };
    if !valid_proposal_id(operation) || !scope_allowed {
        return Err("permission_denied");
    }
    let db = database.connection();
    schema(db)?;
    expire(db, current)?;
    let previous = load(db, &grant.connection_id, operation)?;
    if let Some(row) = previous {
        if target.is_none() && row.is_window() != receipt_window {
            return Err("snapshot_not_available");
        }
        if row.is_window() {
            if row.window_scope_version != WINDOW_SCOPE_VERSION
                || !window_authorized(grant, current)
            {
                discard(&row);
                return Err("snapshot_not_available");
            }
        } else if !authorized(grant, current) {
            discard(&row);
            return Err("snapshot_not_available");
        }
        if row.revision != grant.revision
            || public_fingerprint(&grant.external_identity)? != row.fingerprint
        {
            return Err("snapshot_not_available");
        }
        if let Some(target) = target {
            if !target_matches_row(target, &row) {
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
    let (total_appearance, own_appearance): (i64, i64) = db
        .query_row(
            "SELECT count(*),count(CASE WHEN connection_id=?1 THEN 1 END) FROM local_assistant_ui_snapshots",
            [&grant.connection_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| "storage_failed")?;
    let (total_window, own_window): (i64, i64) = db
        .query_row(
            "SELECT count(*),count(CASE WHEN connection_id=?1 THEN 1 END) FROM local_assistant_ui_window_snapshots WHERE scope_version=?2",
            params![grant.connection_id, WINDOW_SCOPE_VERSION],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| "storage_failed")?;
    if total_appearance.saturating_add(total_window) >= MAX_REQUESTS
        || own_appearance.saturating_add(own_window) >= MAX_PER_CONNECTION
    {
        return Err("snapshot_capacity");
    }
    // Single outstanding capture across both independently approved regions.
    let active_appearance: i64 = db
        .query_row(
            "SELECT count(*) FROM local_assistant_ui_snapshots WHERE state IN ('pending','leased','authorized','captured')",
            [],
            |r| r.get(0),
        )
        .map_err(|_| "storage_failed")?;
    let active_window: i64 = db
        .query_row(
            "SELECT count(*) FROM local_assistant_ui_window_snapshots WHERE scope_version=?1 AND state IN ('pending','leased','authorized','captured')",
            [WINDOW_SCOPE_VERSION],
            |r| r.get(0),
        )
        .map_err(|_| "storage_failed")?;
    if active_appearance != 0 || active_window != 0 {
        return Err("snapshot_busy");
    }
    let fingerprint = public_fingerprint(&grant.external_identity)?;
    match target {
        Target::Appearance {
            navigation_operation_id,
            view_generation,
        } => {
            if !nav_applied(db, grant, navigation_operation_id, view_generation, current) {
                return Err("snapshot_navigation_unavailable");
            }
            let used: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM local_assistant_ui_snapshots WHERE connection_id=?1 AND navigation_operation_id=?2 AND view_generation=?3)",
                    params![grant.connection_id, navigation_operation_id, view_generation],
                    |r| r.get(0),
                )
                .map_err(|_| "storage_failed")?;
            if used {
                return Err("snapshot_conflict");
            }
            db.execute(
                "INSERT INTO local_assistant_ui_snapshots(connection_id,operation_id,grant_revision,fingerprint,navigation_operation_id,view_generation,state,expires_at)
                 VALUES(?1,?2,?3,?4,?5,?6,'pending',?7)",
                params![
                    grant.connection_id,
                    operation,
                    grant.revision,
                    fingerprint,
                    navigation_operation_id,
                    view_generation,
                    current.saturating_add(APPEARANCE_TTL).min(grant.expires_at_ms)
                ],
            )
            .map_err(|_| "storage_failed")?;
        }
        Target::AppWindow => {
            db.execute(
                "INSERT INTO local_assistant_ui_window_snapshots(connection_id,operation_id,grant_revision,fingerprint,state,expires_at,scope_version)
                 VALUES(?1,?2,?3,?4,'pending',?5,?6)",
                params![
                    grant.connection_id,
                    operation,
                    grant.revision,
                    fingerprint,
                    current.saturating_add(WINDOW_TTL).min(grant.expires_at_ms),
                    WINDOW_SCOPE_VERSION,
                ],
            )
            .map_err(|_| "storage_failed")?;
        }
    }
    Ok(project(
        &load(db, &grant.connection_id, operation)?.ok_or("storage_failed")?,
    ))
}

fn next_pending(
    db: &Connection,
    supports_window: bool,
) -> Result<Option<(String, String, bool)>, &'static str> {
    if supports_window {
        if let Some((c, o)) = db
            .query_row(
                "SELECT connection_id,operation_id FROM local_assistant_ui_window_snapshots WHERE scope_version=?1 AND state='pending' LIMIT 1",
                [WINDOW_SCOPE_VERSION],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|_| "storage_failed")?
        {
            return Ok(Some((c, o, true)));
        }
    }
    let next = db
        .query_row(
            "SELECT connection_id,operation_id FROM local_assistant_ui_snapshots WHERE state='pending' LIMIT 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(|_| "storage_failed")?;
    Ok(next.map(|(c, o)| (c, o, false)))
}

pub(super) fn owner_request(
    database: &LocalDatabase,
    owner: &str,
    supports_window: bool,
) -> Result<Value, &'static str> {
    if owner.is_empty() {
        return Err("permission_denied");
    }
    let db = database.connection();
    schema(db)?;
    let current = now();
    expire(db, current)?;
    let Some((c, o, is_window)) = next_pending(db, supports_window)? else {
        return Ok(json!({"schema_version": 1, "request": null}));
    };
    let row = if is_window {
        load_window(db, &c, &o)?
    } else {
        load_appearance(db, &c, &o)?
    }
    .ok_or("storage_failed")?;
    if !row_authorized(db, &row, current) {
        change(db, &row, "stale")?;
        return Ok(json!({"schema_version": 1, "request": null}));
    }
    let lease = uuid::Uuid::new_v4().to_string();
    let lease_duration = if row.is_window() { WINDOW_LEASE } else { LEASE };
    let deadline = current.saturating_add(lease_duration).min(row.expires);
    let sql = if is_window {
        "UPDATE local_assistant_ui_window_snapshots SET state='leased',lease=?3,owner_session=?4,lease_expires=?5 WHERE connection_id=?1 AND operation_id=?2 AND state='pending'"
    } else {
        "UPDATE local_assistant_ui_snapshots SET state='leased',lease=?3,owner_session=?4,lease_expires=?5 WHERE connection_id=?1 AND operation_id=?2 AND state='pending'"
    };
    if db
        .execute(sql, params![c, o, lease, owner, deadline])
        .map_err(|_| "storage_failed")?
        != 1
    {
        return Err("snapshot_stale");
    }
    let request = if is_window {
        json!({
            "connection_id": c,
            "grant_revision": row.revision,
            "operation_id": o,
            "region": REGION_WINDOW,
            "navigation_operation_id": null,
            "view_generation": null,
            "lease": lease,
            "lease_expires_at_ms": deadline
        })
    } else {
        // Legacy exact shape for older Shells expecting 7 keys.
        json!({
            "connection_id": c,
            "grant_revision": row.revision,
            "operation_id": o,
            "navigation_operation_id": row.navigation,
            "view_generation": row.generation,
            "lease": lease,
            "lease_expires_at_ms": deadline
        })
    };
    Ok(json!({"schema_version": 1, "request": request}))
}

struct OwnerRowLease<'a> {
    supports_window: bool,
    operation: &'a str,
    lease: &'a str,
    generation: Option<&'a str>,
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
        supports_window,
        operation,
        lease,
        generation,
    } = binding;
    schema(db)?;
    expire(db, current)?;
    let row = load(db, connection, operation)?.ok_or("snapshot_not_available")?;
    if row.is_window() && !supports_window {
        return Err("permission_denied");
    }
    let generation_matches = if row.is_window() {
        generation.is_none()
    } else {
        generation.is_some() && row.generation.as_deref() == generation
    };
    if row.state != state
        || row.revision != revision
        || row.owner.as_deref() != Some(owner)
        || row.lease.as_deref() != Some(lease)
        || !generation_matches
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
    supports_window: bool,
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
            supports_window,
            operation: &input.operation_id,
            lease: &input.lease,
            generation: input.view_generation.as_deref(),
        },
        "leased",
        current,
    )?;
    let authorization_duration = if row.is_window() {
        WINDOW_AUTHORIZED
    } else {
        AUTHORIZED
    };
    let deadline = current
        .saturating_add(authorization_duration)
        .min(row.expires)
        .min(row.lease_expires.ok_or("snapshot_stale")?);
    let sql = if row.is_window() {
        "UPDATE local_assistant_ui_window_snapshots SET state='authorized',lease_expires=?3 WHERE connection_id=?1 AND operation_id=?2 AND state='leased'"
    } else {
        "UPDATE local_assistant_ui_snapshots SET state='authorized',lease_expires=?3 WHERE connection_id=?1 AND operation_id=?2 AND state='leased'"
    };
    if db
        .execute(sql, params![row.connection, row.operation, deadline])
        .map_err(|_| "storage_failed")?
        != 1
    {
        return Err("snapshot_stale");
    }
    Ok(json!({
        "schema_version": 1,
        "operation_id": row.operation,
        "view_generation": row.generation,
        "region": row.region,
        "state": "authorized",
        "lease_expires_at_ms": deadline
    }))
}

pub(super) fn owner_begin(
    database: &LocalDatabase,
    owner: &str,
    supports_window: bool,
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
            supports_window,
            operation: &input.operation_id,
            lease: &input.lease,
            generation: input.view_generation.as_deref(),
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
    supports_window: bool,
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
            supports_window,
            operation: &input.operation_id,
            lease: &input.lease,
            generation: input.view_generation.as_deref(),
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
    let sql = if row.is_window() {
        "UPDATE local_assistant_ui_window_snapshots SET state='captured' WHERE connection_id=?1 AND operation_id=?2 AND state='authorized'"
    } else {
        "UPDATE local_assistant_ui_snapshots SET state='captured' WHERE connection_id=?1 AND operation_id=?2 AND state='authorized'"
    };
    if input.final_chunk
        && db
            .execute(sql, params![row.connection, row.operation])
            .map_err(|_| "storage_failed")?
            != 1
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
    supports_window: bool,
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
            supports_window,
            operation: &input.operation_id,
            lease: &input.lease,
            generation: input.view_generation.as_deref(),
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
                supports_window,
                operation: &input.operation_id,
                lease: &input.lease,
                generation: input.view_generation.as_deref(),
            },
            "leased",
            current,
        )
    })?;
    discard(&row);
    if let Some(reason) = input.diagnostic_reason {
        let reason = serde_json::to_value(reason).map_err(|_| "invalid_request")?;
        let reason = reason.as_str().ok_or("invalid_request")?;
        let table = if row.is_window() {
            "local_assistant_ui_window_snapshots"
        } else {
            "local_assistant_ui_snapshots"
        };
        db.execute(
            &format!(
                "UPDATE {table} SET diagnostic_reason=?3 WHERE connection_id=?1 AND operation_id=?2"
            ),
            params![row.connection, row.operation, reason],
        )
        .map_err(|_| "storage_failed")?;
    }
    change(db, &row, &input.outcome)
}

#[cfg(test)]
mod tests {
    use super::super::{all_projects_scope, approve_pairing, request_pairing, revoke_grant};
    use super::*;
    use evohime_service_contract::remote_conversation_channels::{ConnectionState, Provider};

    // The production transport is process-global. Keep synthetic databases
    // isolated when these tests exercise that one RAM slot.
    static SNAPSHOT_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

    fn png_fixture(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
        bytes.resize(57, 0);
        bytes.extend_from_slice(b"\x00\x00\x00\x00IEND\xaeB\x60\x82");
        bytes
    }

    fn make_active_grant(
        db: &LocalDatabase,
        snapshot: bool,
        window: bool,
        key: char,
    ) -> ChannelConnection {
        let mut scope = all_projects_scope();
        scope.allow_ui_snapshot = snapshot;
        scope.allow_ui_window_snapshot = window;
        let pending = request_pairing(
            db.connection(),
            &key.to_string().repeat(64),
            &uuid::Uuid::new_v4().to_string(),
            now(),
        )
        .unwrap();
        let connection = pending["connection_id"].as_str().unwrap();
        approve_pairing(
            db.connection(),
            connection,
            pending["version"].as_u64().unwrap(),
            &uuid::Uuid::new_v4().to_string(),
            pending["fingerprint"].as_str().unwrap(),
            &scope,
            now(),
        )
        .unwrap();
        load_active_connection(db.connection(), connection, now()).unwrap()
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

    #[test]
    fn window_request_digest_and_validation_reject_unknown_regions_and_partial_targets() {
        assert_eq!(
            Target::AppWindow.digest().unwrap(),
            crate::sha256_hex(br#"{"region":"app_window"}"#)
        );
        let op = "11111111-1111-4111-8111-111111111111";
        let nav = "22222222-2222-4222-8222-222222222222";
        let gen = "33333333-3333-4333-8333-333333333333";
        let req: SnapshotRequest =
            serde_json::from_value(json!({"operation_id": op, "signature": "aa"})).unwrap();
        assert_eq!(req.target(), Err("invalid_request"));
        let legacy_receipt: SnapshotReceipt =
            serde_json::from_value(json!({"operation_id": op, "signature": "aa"})).unwrap();
        assert_eq!(legacy_receipt.window_requested(), Ok(false));
        let window_receipt: SnapshotReceipt = serde_json::from_value(
            json!({"operation_id": op, "region": "app_window", "signature": "aa"}),
        )
        .unwrap();
        assert_eq!(window_receipt.window_requested(), Ok(true));
        let invalid_receipt: SnapshotReceipt = serde_json::from_value(
            json!({"operation_id": op, "region": "desktop", "signature": "aa"}),
        )
        .unwrap();
        assert_eq!(invalid_receipt.window_requested(), Err("invalid_request"));
        let explicit: SnapshotRequest = serde_json::from_value(
            json!({"operation_id": op, "region": "app_window", "signature": "aa"}),
        )
        .unwrap();
        assert_eq!(explicit.target().unwrap(), Target::AppWindow);
        let desktop: SnapshotRequest = serde_json::from_value(
            json!({"operation_id": op, "region": "desktop", "signature": "aa"}),
        )
        .unwrap();
        assert_eq!(desktop.target(), Err("invalid_request"));
        let partial: SnapshotRequest = serde_json::from_value(
            json!({"operation_id": op, "navigation_operation_id": nav, "signature": "aa"}),
        )
        .unwrap();
        assert_eq!(partial.target(), Err("invalid_request"));
        let legacy: SnapshotRequest = serde_json::from_value(json!({
            "operation_id": op, "navigation_operation_id": nav, "view_generation": gen, "signature": "aa"
        }))
        .unwrap();
        assert_eq!(
            legacy.target().unwrap(),
            Target::Appearance {
                navigation_operation_id: nav.into(),
                view_generation: gen.into()
            }
        );
    }

    #[tokio::test]
    async fn legacy_window_table_migrates_without_granting_new_scope() {
        let _guard = SNAPSHOT_TEST_LOCK.lock().await;
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE local_assistant_ui_window_snapshots (
             connection_id TEXT NOT NULL, operation_id TEXT NOT NULL, grant_revision INTEGER NOT NULL,
             fingerprint TEXT NOT NULL, state TEXT NOT NULL, expires_at INTEGER NOT NULL,
             lease TEXT, owner_session TEXT, lease_expires INTEGER,
             PRIMARY KEY(connection_id,operation_id));
             INSERT INTO local_assistant_ui_window_snapshots VALUES('connection','old',7,'fingerprint','pending',90000,NULL,NULL,NULL);",
        )
        .unwrap();
        schema(&db).unwrap();
        schema(&db).unwrap();
        let row = load_window(&db, "connection", "old").unwrap().unwrap();
        assert_eq!(row.window_scope_version, 0);
        expire(&db, 1_000).unwrap();
        let row = load_window(&db, "connection", "old").unwrap().unwrap();
        assert_eq!(row.state, "stale");
    }

    #[tokio::test]
    async fn app_window_requires_distinct_scope_and_never_adopts_legacy_rows() {
        let _guard = SNAPSHOT_TEST_LOCK.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let journal = crate::EventJournal::open(dir.path().join("events.db")).unwrap();
        let db = journal.database().lock().await;
        let denied = make_active_grant(&db, false, false, 'a');
        let appearance_only = make_active_grant(&db, true, false, 'b');
        let allowed = make_active_grant(&db, false, true, 'c');
        let op = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            submit_or_receipt(&db, &denied, &op, Some(&Target::AppWindow), false, now()),
            Err("permission_denied")
        );
        assert_eq!(
            submit_or_receipt(
                &db,
                &appearance_only,
                &op,
                Some(&Target::AppWindow),
                false,
                now()
            ),
            Err("permission_denied")
        );
        assert_eq!(
            owner_request(&db, "legacy-shell", false).unwrap()["request"],
            Value::Null
        );
        assert_eq!(
            owner_request(&db, "window-shell", true).unwrap()["request"],
            Value::Null
        );

        // A previously stored full-window operation cannot be re-leased,
        // authorized, uploaded or consumed even under a newly granted scope.
        let fingerprint = public_fingerprint(&allowed.external_identity).unwrap();
        let token = uuid::Uuid::new_v4().to_string();
        let deadline = now() + 30_000;
        for state in ["pending", "leased", "authorized", "captured"] {
            let legacy = uuid::Uuid::new_v4().to_string();
            db.connection()
                .execute(
                    "INSERT INTO local_assistant_ui_window_snapshots
                    (connection_id,operation_id,grant_revision,fingerprint,state,expires_at,lease,owner_session,lease_expires)
                    VALUES(?1,?2,?3,?4,?5,?6,?7,'window-shell',?6)",
                    params![allowed.connection_id, legacy, allowed.revision, fingerprint, state, deadline, token],
                )
                .unwrap();
            assert_eq!(
                owner_request(&db, "window-shell", true).unwrap()["request"],
                Value::Null
            );
            assert_eq!(
                submit_or_receipt(&db, &allowed, &legacy, None, true, now()),
                Err("snapshot_not_available")
            );
            assert!(owner_authorize(
                &db,
                "window-shell",
                true,
                &allowed.connection_id,
                allowed.revision,
                OwnerLease {
                    operation_id: legacy.clone(),
                    lease: token.clone(),
                    view_generation: None,
                },
            )
            .is_err());
            let png = png_fixture(1280, 800);
            assert!(owner_begin(
                &db,
                "window-shell",
                true,
                &allowed.connection_id,
                allowed.revision,
                OwnerBegin {
                    operation_id: legacy.clone(),
                    lease: token.clone(),
                    view_generation: None,
                    width: 1280,
                    height: 800,
                    total_bytes: png.len(),
                    sha256: crate::sha256_hex(&png),
                },
            )
            .is_err());
            assert!(owner_chunk(
                &db,
                "window-shell",
                true,
                &allowed.connection_id,
                allowed.revision,
                OwnerChunk {
                    operation_id: legacy,
                    lease: token.clone(),
                    view_generation: None,
                    index: 0,
                    chunk_base64: STANDARD.encode(&png),
                    final_chunk: true,
                },
            )
            .is_err());
        }
    }

    #[tokio::test]
    async fn explicit_window_scope_uses_window_shell_and_one_time_receipt() {
        let _guard = SNAPSHOT_TEST_LOCK.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let journal = crate::EventJournal::open(dir.path().join("events.db")).unwrap();
        let db = journal.database().lock().await;
        let allowed = make_active_grant(&db, false, true, 'd');
        let op = uuid::Uuid::new_v4().to_string();
        let nav = uuid::Uuid::new_v4().to_string();
        let appearance = Target::Appearance {
            navigation_operation_id: nav,
            view_generation: uuid::Uuid::new_v4().to_string(),
        };
        assert_eq!(
            submit_or_receipt(&db, &allowed, &op, Some(&appearance), false, now()),
            Err("permission_denied")
        );
        let pending =
            submit_or_receipt(&db, &allowed, &op, Some(&Target::AppWindow), false, now()).unwrap();
        assert_eq!(pending["state"], "pending");
        assert_eq!(pending["region"], REGION_WINDOW);
        assert!(pending["navigation_operation_id"].is_null());
        assert_eq!(
            owner_request(&db, "legacy-shell", false).unwrap()["request"],
            Value::Null
        );
        let request = owner_request(&db, "window-shell", true).unwrap()["request"].clone();
        assert_eq!(request["operation_id"], op);
        assert_eq!(request["region"], REGION_WINDOW);
        let token = request["lease"].as_str().unwrap().to_owned();
        assert_eq!(
            owner_authorize(
                &db,
                "legacy-shell",
                false,
                &allowed.connection_id,
                allowed.revision,
                OwnerLease {
                    operation_id: op.clone(),
                    lease: token.clone(),
                    view_generation: None,
                },
            ),
            Err("permission_denied")
        );
        let auth = owner_authorize(
            &db,
            "window-shell",
            true,
            &allowed.connection_id,
            allowed.revision,
            OwnerLease {
                operation_id: op.clone(),
                lease: token.clone(),
                view_generation: None,
            },
        )
        .unwrap();
        assert_eq!(auth["state"], "authorized");
        // Transport fixture only: desktop integration tests exercise actual pixels.
        let png = png_fixture(1280, 800);
        owner_begin(
            &db,
            "window-shell",
            true,
            &allowed.connection_id,
            allowed.revision,
            OwnerBegin {
                operation_id: op.clone(),
                lease: token.clone(),
                view_generation: None,
                width: 1280,
                height: 800,
                total_bytes: png.len(),
                sha256: crate::sha256_hex(&png),
            },
        )
        .unwrap();
        owner_chunk(
            &db,
            "window-shell",
            true,
            &allowed.connection_id,
            allowed.revision,
            OwnerChunk {
                operation_id: op.clone(),
                lease: token,
                view_generation: None,
                index: 0,
                chunk_base64: STANDARD.encode(&png),
                final_chunk: true,
            },
        )
        .unwrap();
        let replay =
            submit_or_receipt(&db, &allowed, &op, Some(&Target::AppWindow), false, now()).unwrap();
        assert!(replay.get("image_base64").is_none());
        assert_eq!(
            submit_or_receipt(&db, &allowed, &op, None, false, now()),
            Err("permission_denied")
        );
        let receipt = submit_or_receipt(&db, &allowed, &op, None, true, now()).unwrap();
        assert_eq!(receipt["region"], REGION_WINDOW);
        assert_eq!(receipt["image_base64"], STANDARD.encode(&png));
        let consumed = submit_or_receipt(&db, &allowed, &op, None, true, now()).unwrap();
        assert_eq!(consumed["state"], "consumed");
        assert!(consumed.get("image_base64").is_none());

        let blocked_op = uuid::Uuid::new_v4().to_string();
        submit_or_receipt(
            &db,
            &allowed,
            &blocked_op,
            Some(&Target::AppWindow),
            false,
            now(),
        )
        .unwrap();
        let blocked_lease = owner_request(&db, "window-shell", true).unwrap()["request"].clone();
        owner_finish(
            &db,
            "window-shell",
            true,
            &allowed.connection_id,
            allowed.revision,
            OwnerFinish {
                operation_id: blocked_op.clone(),
                lease: blocked_lease["lease"].as_str().unwrap().to_owned(),
                view_generation: None,
                outcome: "blocked".into(),
                diagnostic_reason: Some(SnapshotDiagnosticReason::RendererAttestationRejected),
            },
        )
        .unwrap();
        let blocked = submit_or_receipt(&db, &allowed, &blocked_op, None, true, now()).unwrap();
        assert_eq!(blocked["state"], "blocked");
        assert_eq!(
            blocked["diagnostic_reason"],
            "renderer_attestation_rejected"
        );

        let combined = make_active_grant(&db, true, true, 'e');
        let second = uuid::Uuid::new_v4().to_string();
        submit_or_receipt(
            &db,
            &combined,
            &second,
            Some(&Target::AppWindow),
            false,
            now(),
        )
        .unwrap();
        assert_eq!(
            submit_or_receipt(&db, &combined, &second, None, false, now()),
            Err("snapshot_not_available")
        );
        let lease = owner_request(&db, "window-shell", true).unwrap()["request"].clone();
        assert_eq!(lease["operation_id"], second);
        let token = lease["lease"].as_str().unwrap().to_owned();
        owner_authorize(
            &db,
            "window-shell",
            true,
            &combined.connection_id,
            combined.revision,
            OwnerLease {
                operation_id: second.clone(),
                lease: token.clone(),
                view_generation: None,
            },
        )
        .unwrap();
        owner_begin(
            &db,
            "window-shell",
            true,
            &combined.connection_id,
            combined.revision,
            OwnerBegin {
                operation_id: second.clone(),
                lease: token.clone(),
                view_generation: None,
                width: 1280,
                height: 800,
                total_bytes: png.len(),
                sha256: crate::sha256_hex(&png),
            },
        )
        .unwrap();
        owner_chunk(
            &db,
            "window-shell",
            true,
            &combined.connection_id,
            combined.revision,
            OwnerChunk {
                operation_id: second.clone(),
                lease: token.clone(),
                view_generation: None,
                index: 0,
                chunk_base64: STANDARD.encode(&png),
                final_chunk: true,
            },
        )
        .unwrap();
        assert_eq!(
            submit_or_receipt(&db, &combined, &second, None, false, now()),
            Err("snapshot_not_available")
        );
        revoke_grant(
            db.connection(),
            &combined.connection_id,
            combined.revision,
            &uuid::Uuid::new_v4().to_string(),
            now(),
        )
        .unwrap();
        assert!(owner_authorize(
            &db,
            "window-shell",
            true,
            &combined.connection_id,
            combined.revision,
            OwnerLease {
                operation_id: second.clone(),
                lease: token,
                view_generation: None,
            },
        )
        .is_err());
        let stale = submit_or_receipt(&db, &combined, &second, None, true, now()).unwrap();
        assert_eq!(stale["state"], "stale");
        assert!(stale.get("image_base64").is_none());
    }
}
