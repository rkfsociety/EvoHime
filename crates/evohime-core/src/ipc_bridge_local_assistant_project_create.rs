//! Signed ordinary project creation routed through the existing owner Shell.
//! A signed request records intent only; project identity is authoritative only
//! after Shell saves its exact workspace binding and acknowledges it.
use super::{
    active_scope, load_active_connection, public_fingerprint, valid_hex, valid_proposal_id,
};
use evohime_service_contract::remote_conversation_channels::ChannelConnection;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicI64, Ordering};

#[path = "owner_project_create_root_authority.rs"]
mod approved_root;
#[path = "owner_project_create_root_guard.rs"]
mod root_guard;
pub(super) use approved_root::{
    owner_approve, owner_revoke, owner_status, RootApprove, RootRevoke, RootStatus,
};

// The native directory guard is implemented only on Windows.
pub(super) const OWNER_ROOT_CAPABILITY_ENABLED: bool = cfg!(windows);
pub(super) const OWNER_ROOT_CAPABILITY: &str = "ordinary_project_create_owner_root_v1";

const REQUEST_TTL_MS: i64 = 120_000;
const OWNER_LEASE_MS: i64 = 15_000;
const MAX_RECORDS: i64 = 4096;
const MAX_PER_GRANT: i64 = 128;
static OWNER_SEEN_AT_MS: AtomicI64 = AtomicI64::new(0);

fn now() -> i64 {
    crate::task_memory::now_millis() as i64
}

pub(super) fn owner_ready() -> bool {
    let seen = OWNER_SEEN_AT_MS.load(Ordering::Relaxed);
    seen > 0 && now().saturating_sub(seen) < 10_000
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateRequest {
    pub(super) schema_version: u32,
    pub(super) operation_id: String,
    pub(super) project_path_intent: String,
    pub(super) project_name: String,
    pub(super) signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StatusRequest {
    pub(super) schema_version: u32,
    pub(super) operation_id: String,
    pub(super) signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OwnerAck {
    pub(super) connection_id: String,
    pub(super) grant_revision: u64,
    pub(super) operation_id: String,
    pub(super) request_digest: String,
    pub(super) generation: String,
    pub(super) lease: String,
    pub(super) outcome: String,
    #[serde(default)]
    pub(super) project_id: Option<String>,
    #[serde(default)]
    pub(super) project_title: Option<String>,
    #[serde(default)]
    pub(super) workspace_path: Option<String>,
    #[serde(default)]
    pub(super) project_version: Option<i64>,
    #[serde(default)]
    pub(super) identity_digest: Option<String>,
    #[serde(default)]
    pub(super) canonical_path: Option<String>,
    #[serde(default)]
    pub(super) directory_identity: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OwnerCommit {
    pub(super) connection_id: String,
    pub(super) grant_revision: u64,
    pub(super) operation_id: String,
    pub(super) request_digest: String,
    pub(super) generation: String,
    pub(super) lease: String,
    pub(super) workspace_path: String,
    #[serde(default)]
    pub(super) canonical_path: Option<String>,
    #[serde(default)]
    pub(super) directory_identity: Option<String>,
    #[serde(default)]
    pub(super) root_authorization_id: Option<String>,
    #[serde(default)]
    pub(super) root_revision: Option<u64>,
}

#[derive(Serialize)]
struct CanonicalIntent<'a> {
    schema_version: u32,
    operation_id: &'a str,
    project_path_intent: &'a str,
    project_name: &'a str,
}

fn valid_path_intent(value: &str) -> bool {
    let path = std::path::Path::new(value);
    let lexical = !value.is_empty()
        && value.len() <= 1024
        && !value.chars().any(char::is_control)
        && path.is_absolute()
        && !path.components().any(|component| {
            matches!(
                component,
                std::path::Component::CurDir | std::path::Component::ParentDir
            )
        });
    #[cfg(windows)]
    let local = {
        let normalized = value.replace('/', "\\");
        normalized.as_bytes().get(1) == Some(&b':')
            && normalized
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphabetic)
            && !normalized[2..].contains(':')
            && !normalized.starts_with(r"\\")
    };
    #[cfg(not(windows))]
    let local = value.starts_with('/') && !value.starts_with("//");
    lexical && local
}

fn owner_path_matches(intent: &str, owner_path: &str) -> bool {
    #[cfg(windows)]
    {
        intent
            .replace('/', "\\")
            .eq_ignore_ascii_case(&owner_path.replace('/', "\\"))
    }
    #[cfg(not(windows))]
    {
        intent == owner_path
    }
}

fn canonical_owner_path(path: &str) -> Result<String, &'static str> {
    let canonical = std::fs::canonicalize(path).map_err(|_| "owner_path_unavailable")?;
    if !canonical.is_dir() {
        return Err("owner_path_unavailable");
    }
    let rendered = canonical.to_str().ok_or("owner_path_unavailable")?;
    #[cfg(windows)]
    let rendered = if let Some(stripped) = rendered.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{stripped}")
    } else if let Some(stripped) = rendered.strip_prefix(r"\\?\") {
        stripped.to_owned()
    } else {
        rendered.to_owned()
    };
    #[cfg(not(windows))]
    let rendered = rendered.to_owned();
    if rendered.is_empty() || rendered.len() > 1024 || rendered.chars().any(char::is_control) {
        return Err("owner_path_unavailable");
    }
    Ok(rendered)
}

fn path_has_native_identity(path: &str, expected: &str) -> bool {
    let normalized_path = {
        #[cfg(windows)]
        {
            match path.strip_prefix(r"\\?\") {
                Some(local) if valid_path_intent(local) => local,
                Some(_) => return false,
                None if valid_path_intent(path) => path,
                None => return false,
            }
        }
        #[cfg(not(windows))]
        {
            if !valid_path_intent(path) {
                return false;
            }
            path
        }
    };
    if normalized_path.is_empty() {
        return false;
    }
    std::fs::canonicalize(normalized_path)
        .ok()
        .and_then(|canonical| {
            crate::hive_project_specialists::native_directory_identity(&canonical).ok()
        })
        .is_some_and(|identity| identity == expected)
}

fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.chars().count() <= 120
        && !value.chars().any(char::is_control)
}

pub(super) fn request_digest(request: &CreateRequest) -> Result<String, &'static str> {
    if request.schema_version != 1
        || !valid_proposal_id(&request.operation_id)
        || !valid_path_intent(&request.project_path_intent)
        || !valid_name(&request.project_name)
    {
        return Err("invalid_request");
    }
    let bytes = serde_json::to_vec(&CanonicalIntent {
        schema_version: request.schema_version,
        operation_id: &request.operation_id,
        project_path_intent: &request.project_path_intent,
        project_name: &request.project_name,
    })
    .map_err(|_| "invalid_request")?;
    Ok(crate::sha256_hex(&bytes))
}

pub(super) fn schema(db: &Connection) -> Result<(), &'static str> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS local_assistant_project_create_operations (
            connection_id TEXT NOT NULL,
            operation_id TEXT NOT NULL,
            grant_revision INTEGER NOT NULL,
            grant_expires_at_ms INTEGER NOT NULL,
            fingerprint TEXT NOT NULL,
            request_digest TEXT NOT NULL,
            project_path_intent TEXT NOT NULL,
            project_name TEXT NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('pending','leased','core_registered','completed','rejected','expired','unknown')),
            error_code TEXT,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            owner_generation TEXT,
            lease TEXT,
            lease_expires_at_ms INTEGER,
            owner_workspace_path TEXT,
            canonical_workspace_path TEXT,
            directory_identity TEXT,
            project_id TEXT,
            project_version INTEGER,
            identity_digest TEXT,
            PRIMARY KEY(connection_id,operation_id)
        )",
    )
    .map_err(|_| "storage_failed")?;
    approved_root::schema(db)
}

/// Hide project rows created by this flow until the exact Shell binding ACK is
/// durable and its native directory still matches. Legacy native registrations
/// have no operation row and retain their existing admission behavior.
pub(crate) fn project_admitted(db: &Connection, project_id: &str) -> Result<bool, &'static str> {
    let table_exists: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='local_assistant_project_create_operations')",
            [],
            |row| row.get(0),
        )
        .map_err(|_| "storage_failed")?;
    if !table_exists {
        return Ok(true);
    }
    let mut statement = db
        .prepare(
            "SELECT state,owner_workspace_path,canonical_workspace_path,directory_identity
             FROM local_assistant_project_create_operations WHERE project_id=?1 LIMIT 2",
        )
        .map_err(|_| "storage_failed")?;
    let receipts = statement
        .query_map([project_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|_| "storage_failed")?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "storage_failed")?;
    let [receipt] = receipts.as_slice() else {
        return Ok(receipts.is_empty());
    };
    let (state, Some(owner_path), Some(canonical), Some(native)) = receipt else {
        return Ok(false);
    };
    if state != "completed" || !valid_path_intent(owner_path) || !valid_path_intent(canonical) {
        return Ok(false);
    }
    let workspace: Option<String> = db
        .query_row(
            "SELECT workspace_path FROM projects WHERE id=?1",
            [project_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| "storage_failed")?;
    if workspace.as_deref() != Some(owner_path.as_str()) {
        return Ok(false);
    }
    let root_table_exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='local_assistant_project_create_root_pins')",
        [], |row| row.get(0),
    ).map_err(|_| "storage_failed")?;
    if root_table_exists {
        let operation: (String,String) = db.query_row(
            "SELECT connection_id,operation_id FROM local_assistant_project_create_operations WHERE project_id=?1",
            [project_id], |row| Ok((row.get(0)?,row.get(1)?)),
        ).map_err(|_| "storage_failed")?;
        if let Some(pin) = approved_root::pin(db, &operation.0, &operation.1)? {
            return Ok(
                approved_root::guard_child(&pin, owner_path).is_ok_and(|guards| {
                    guards.1.canonical_path() == canonical
                        && guards.1.directory_identity() == native
                        && guards.0.verify_immediate_child(&guards.1).is_ok()
                }),
            );
        }
    }
    // Probe the named directory itself, not just its canonical target: on
    // Windows the native identity helper rejects final-component reparse points.
    // Re-check the canonical name and identity to reject observed replacements.
    let directory_matches = || {
        canonical_owner_path(owner_path).ok().as_deref() == Some(canonical.as_str())
            && crate::hive_project_specialists::native_directory_identity(std::path::Path::new(
                owner_path,
            ))
            .ok()
            .as_deref()
                == Some(native.as_str())
    };
    Ok(directory_matches() && directory_matches())
}

#[derive(Clone, Debug)]
struct Row {
    connection_id: String,
    operation_id: String,
    grant_revision: i64,
    grant_expires_at_ms: i64,
    fingerprint: String,
    request_digest: String,
    project_path_intent: String,
    project_name: String,
    state: String,
    error_code: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
    expires_at_ms: i64,
    owner_generation: Option<String>,
    lease: Option<String>,
    lease_expires_at_ms: Option<i64>,
    owner_workspace_path: Option<String>,
    canonical_workspace_path: Option<String>,
    directory_identity: Option<String>,
    project_id: Option<String>,
    project_version: Option<i64>,
    identity_digest: Option<String>,
}

fn load(db: &Connection, connection: &str, operation: &str) -> Result<Option<Row>, &'static str> {
    db.query_row(
        "SELECT connection_id,operation_id,grant_revision,grant_expires_at_ms,fingerprint,
                request_digest,project_path_intent,project_name,state,error_code,created_at_ms,
                updated_at_ms,expires_at_ms,owner_generation,lease,lease_expires_at_ms,
                owner_workspace_path,canonical_workspace_path,directory_identity,
                project_id,project_version,identity_digest
         FROM local_assistant_project_create_operations
         WHERE connection_id=?1 AND operation_id=?2",
        params![connection, operation],
        |r| {
            Ok(Row {
                connection_id: r.get(0)?,
                operation_id: r.get(1)?,
                grant_revision: r.get(2)?,
                grant_expires_at_ms: r.get(3)?,
                fingerprint: r.get(4)?,
                request_digest: r.get(5)?,
                project_path_intent: r.get(6)?,
                project_name: r.get(7)?,
                state: r.get(8)?,
                error_code: r.get(9)?,
                created_at_ms: r.get(10)?,
                updated_at_ms: r.get(11)?,
                expires_at_ms: r.get(12)?,
                owner_generation: r.get(13)?,
                lease: r.get(14)?,
                lease_expires_at_ms: r.get(15)?,
                owner_workspace_path: r.get(16)?,
                canonical_workspace_path: r.get(17)?,
                directory_identity: r.get(18)?,
                project_id: r.get(19)?,
                project_version: r.get(20)?,
                identity_digest: r.get(21)?,
            })
        },
    )
    .optional()
    .map_err(|_| "storage_failed")
}

fn grant_allows(grant: &ChannelConnection, current: i64) -> bool {
    active_scope(grant, current)
        .is_ok_and(|scope| scope.scope_kind.has_all_projects() && scope.allow_project_create)
}

fn same_grant(row: &Row, grant: &ChannelConnection, current: i64) -> bool {
    grant_allows(grant, current)
        && grant.connection_id == row.connection_id
        && u64::try_from(row.grant_revision).ok() == Some(grant.revision)
        && grant.expires_at_ms == row.grant_expires_at_ms
        && public_fingerprint(&grant.external_identity).is_ok_and(|fp| fp == row.fingerprint)
}

fn validate_replay_digest(stored: &str, submitted: &str) -> Result<(), &'static str> {
    if stored == submitted {
        Ok(())
    } else {
        Err("idempotency_conflict")
    }
}

fn projection(row: &Row) -> Value {
    let mut value = json!({
        "schema_version": 1,
        "operation_id": row.operation_id,
        "state": row.state,
        "error_code": row.error_code,
        "created_at_ms": row.created_at_ms,
        "updated_at_ms": row.updated_at_ms
    });
    if row.state == "completed" {
        value["project_id"] = json!(row.project_id);
        value["project_version"] = json!(row.project_version);
        value["identity_digest"] = json!(row.identity_digest);
    }
    value
}

fn public_projection(row: &Row) -> Value {
    let mut value = projection(row);
    if row.state == "core_registered" {
        value["state"] = json!("pending");
    }
    if row.state == "unknown"
        && matches!(
            row.error_code.as_deref(),
            Some("core_receipt_changed")
                | Some("grant_changed_before_commit")
                | Some("grant_or_lease_expired_before_commit")
        )
    {
        value["error_code"] = json!("owner_outcome_unknown");
    }
    value
}

const OWNER_POLL_CANDIDATE_SQL: &str = "SELECT connection_id,operation_id,state FROM local_assistant_project_create_operations o
    WHERE ((state='pending' AND expires_at_ms>?1)
       OR (state='core_registered' AND (owner_generation IS NULL OR owner_generation<>?2 OR lease_expires_at_ms<=?1)))
      AND (?3 OR NOT EXISTS (SELECT 1 FROM local_assistant_project_create_root_pins p
          WHERE p.connection_id=o.connection_id AND p.operation_id=o.operation_id))
    ORDER BY CASE state WHEN 'pending' THEN 0 ELSE 1 END,created_at_ms,operation_id LIMIT 1";

fn expire(db: &Connection, current: i64) -> Result<(), &'static str> {
    db.execute(
        "UPDATE local_assistant_project_create_operations
         SET state='expired',error_code='owner_shell_unavailable',updated_at_ms=?1
         WHERE state='pending' AND expires_at_ms<=?1",
        [current],
    )
    .map_err(|_| "storage_failed")?;
    db.execute(
        "UPDATE local_assistant_project_create_operations
         SET state='unknown',error_code='owner_outcome_unknown',updated_at_ms=?1,
             owner_generation=NULL,lease=NULL,lease_expires_at_ms=NULL
         WHERE state='leased' AND (expires_at_ms<=?1 OR lease_expires_at_ms<=?1)",
        [current],
    )
    .map_err(|_| "storage_failed")?;
    Ok(())
}

/// Persists signed intent only. No path is resolved or registered here.
pub(super) async fn submit(
    bridge: &super::IpcBridge,
    grant: &ChannelConnection,
    request: &CreateRequest,
    digest: &str,
) -> Result<Value, &'static str> {
    let database = bridge.journal.database().lock().await;
    let current = now();
    let latest = load_active_connection(database.connection(), &grant.connection_id, current)?;
    if latest != *grant || !grant_allows(&latest, current) {
        return Err("permission_denied");
    }
    schema(database.connection())?;
    expire(database.connection(), current)?;
    if let Some(row) = load(
        database.connection(),
        &grant.connection_id,
        &request.operation_id,
    )? {
        validate_replay_digest(&row.request_digest, digest)?;
        if !same_grant(&row, &latest, current) {
            return Err("grant_not_active");
        }
        return Ok(public_projection(&row));
    }
    let (all, own): (i64, i64) = database
        .connection()
        .query_row(
            "SELECT COUNT(*),COUNT(CASE WHEN connection_id=?1 THEN 1 END)
             FROM local_assistant_project_create_operations",
            [&grant.connection_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| "storage_failed")?;
    if all >= MAX_RECORDS || own >= MAX_PER_GRANT {
        return Err("capacity_reached");
    }
    let fingerprint = public_fingerprint(&grant.external_identity)?;
    let expires = current
        .saturating_add(REQUEST_TTL_MS)
        .min(grant.expires_at_ms);
    let transaction = database
        .connection()
        .unchecked_transaction()
        .map_err(|_| "storage_failed")?;
    transaction
        .execute(
            "INSERT INTO local_assistant_project_create_operations
             (connection_id,operation_id,grant_revision,grant_expires_at_ms,fingerprint,
              request_digest,project_path_intent,project_name,state,created_at_ms,updated_at_ms,expires_at_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,'pending',?9,?9,?10)",
            params![
                grant.connection_id,
                request.operation_id,
                grant.revision,
                grant.expires_at_ms,
                fingerprint,
                digest,
                request.project_path_intent,
                request.project_name,
                current,
                expires,
            ],
        )
        .map_err(|_| "storage_failed")?;
    approved_root::pin_at_submit(
        &transaction,
        grant,
        &request.operation_id,
        &request.project_path_intent,
        current,
    )?;
    let receipt =
        load(&transaction, &grant.connection_id, &request.operation_id)?.ok_or("storage_failed")?;
    transaction.commit().map_err(|_| "storage_failed")?;
    Ok(public_projection(&receipt))
}

/// Reads an exact operation receipt under the same explicit project-create grant.
pub(super) async fn status(
    bridge: &super::IpcBridge,
    grant: &ChannelConnection,
    operation_id: &str,
) -> Result<Value, &'static str> {
    let database = bridge.journal.database().lock().await;
    let current = now();
    let latest = load_active_connection(database.connection(), &grant.connection_id, current)?;
    if latest != *grant || !grant_allows(&latest, current) {
        return Err("permission_denied");
    }
    schema(database.connection())?;
    expire(database.connection(), current)?;
    let row = load(database.connection(), &grant.connection_id, operation_id)?
        .ok_or("operation_not_available")?;
    if !same_grant(&row, &latest, current) {
        return Err("grant_not_active");
    }
    Ok(public_projection(&row))
}

/// Leases one pending project-create intent to this exact authenticated owner
/// connection generation. Lease expiration becomes unknown and is never retried.
pub(super) async fn owner_poll(
    bridge: &super::IpcBridge,
    generation: &str,
    root_aware: bool,
) -> Result<Value, &'static str> {
    OWNER_SEEN_AT_MS.store(now(), Ordering::Relaxed);
    let database = bridge.journal.database().lock().await;
    let current = now();
    schema(database.connection())?;
    expire(database.connection(), current)?;
    let candidate: Option<(String, String, String)> = database
        .connection()
        .query_row(
            OWNER_POLL_CANDIDATE_SQL,
            params![current, generation, root_aware],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|_| "storage_failed")?;
    let Some((connection, operation, state)) = candidate else {
        return Ok(json!({"schema_version":1,"request":null}));
    };
    let row = load(database.connection(), &connection, &operation)?.ok_or("storage_failed")?;
    let root_pin = approved_root::pin(database.connection(), &connection, &operation)?;
    if root_pin.is_some() && (!root_aware || !bridge.journal.owner_shell_is_live(generation)) {
        return Err("permission_denied");
    }
    let grant = if state == "pending" {
        load_active_connection(database.connection(), &connection, current).ok()
    } else {
        None
    };
    if state == "pending" && grant.is_none() {
        database.connection().execute(
            "UPDATE local_assistant_project_create_operations SET state='rejected',
             error_code='grant_not_active',updated_at_ms=?3 WHERE connection_id=?1 AND operation_id=?2 AND state='pending'",
            params![connection,operation,current],
        ).map_err(|_|"storage_failed")?;
        return Ok(json!({"schema_version":1,"request":null}));
    };
    if state == "pending" && !same_grant(&row, grant.as_ref().ok_or("grant_not_active")?, current) {
        database.connection().execute(
            "UPDATE local_assistant_project_create_operations SET state='rejected',
             error_code='grant_not_active',updated_at_ms=?3 WHERE connection_id=?1 AND operation_id=?2 AND state='pending'",
            params![connection,operation,current],
        ).map_err(|_|"storage_failed")?;
        return Ok(json!({"schema_version":1,"request":null}));
    }
    if let Some(pin) = root_pin.as_ref() {
        if state == "pending"
            && !approved_root::live_pin(
                database.connection(),
                pin,
                &row,
                grant.as_ref().ok_or("grant_not_active")?,
                current,
            )?
        {
            database.connection().execute("UPDATE local_assistant_project_create_operations SET state='rejected',error_code='owner_path_unavailable',updated_at_ms=?3 WHERE connection_id=?1 AND operation_id=?2 AND state='pending'",params![connection,operation,current]).map_err(|_| "storage_failed")?;
            return Ok(json!({"schema_version":1,"request":null}));
        }
    }
    // A Core-registered effect is immutable even if its root authorization was revoked.
    // Recovery may re-open the exact pinned directory, not arbitrary Shell paths.
    let recovery_guard = if state == "core_registered" {
        root_pin
            .as_ref()
            .map(|pin| approved_root::guard_child(pin, &row.project_path_intent))
            .transpose()
    } else {
        Ok(None)
    };
    let project_title = if state == "core_registered" {
        let verified = (recovery_guard.is_ok()).then_some(()).and_then(|_| {
            row.project_id
                .as_deref()
                .and_then(|id| database.get_project(id).ok().flatten())
                .filter(|record| {
                    row.owner_workspace_path.as_deref() == Some(record.workspace_path.as_str())
                })
                .and_then(|record| {
                    crate::typed_agent_handoff_contract::resolve_project_identity(&record)
                        .ok()
                        .filter(|identity| {
                            Some(identity.project_version) == row.project_version
                                && Some(identity.identity_digest.as_str())
                                    == row.identity_digest.as_deref()
                                && row.owner_workspace_path.as_deref()
                                    == Some(record.workspace_path.as_str())
                                && canonical_owner_path(&identity.canonical_workspace)
                                    .ok()
                                    .as_deref()
                                    == row.canonical_workspace_path.as_deref()
                                && crate::hive_project_specialists::native_directory_identity(
                                    std::path::Path::new(&identity.canonical_workspace),
                                )
                                .ok()
                                .as_deref()
                                    == row.directory_identity.as_deref()
                        })
                        .map(|identity| identity.project_title)
                })
        });
        let Some(title) = verified else {
            database.connection().execute(
                "UPDATE local_assistant_project_create_operations SET state='unknown',error_code='core_receipt_changed',
                 updated_at_ms=?3,owner_generation=NULL,lease=NULL,lease_expires_at_ms=NULL
                 WHERE connection_id=?1 AND operation_id=?2 AND state='core_registered'",
                params![connection,operation,current],
            ).map_err(|_| "storage_failed")?;
            return Ok(json!({"schema_version":1,"request":null}));
        };
        if let Ok(Some(guards)) = recovery_guard.as_ref() {
            guards.0.verify_immediate_child(&guards.1)?;
        }
        Some(title)
    } else {
        None
    };
    let lease = uuid::Uuid::new_v4().to_string();
    let deadline = current
        .saturating_add(OWNER_LEASE_MS)
        .min(if state == "pending" {
            row.expires_at_ms
        } else {
            i64::MAX
        });
    let next_state = if state == "pending" {
        "leased"
    } else {
        "core_registered"
    };
    if database.connection().execute(
        "UPDATE local_assistant_project_create_operations SET state=?7,owner_generation=?3,
         lease=?4,lease_expires_at_ms=?5,updated_at_ms=?6
         WHERE connection_id=?1 AND operation_id=?2 AND state=?8
           AND (state='pending' OR owner_generation IS NULL OR owner_generation<>?3 OR lease_expires_at_ms<=?9)",
        params![connection,operation,generation,lease,deadline,current,next_state,state,current],
    ).map_err(|_|"storage_failed")? != 1 {
        return Err("owner_lease_stale");
    }
    let mut request = json!({
        "schema_version":1,"state":next_state,"connection_id":connection,"grant_revision":row.grant_revision,
        "operation_id":operation,"request_digest":row.request_digest,"project_path_intent":row.project_path_intent,
        "project_name":row.project_name,"generation":generation,"lease":lease,
        "lease_expires_at_ms":deadline,
        "workspace_path":row.owner_workspace_path,
        "project_title":project_title,
        "canonical_path":row.canonical_workspace_path,
        "directory_identity":row.directory_identity,
        "project_id":row.project_id,"project_version":row.project_version,"identity_digest":row.identity_digest
    });
    if let Some(pin) = root_pin {
        request["authority_kind"] = json!("approved_root");
        request["root_authorization_id"] = json!(pin.root_id);
        request["root_revision"] = json!(pin.root_revision);
        request["canonical_root_path"] = json!(pin.canonical_root_path);
        request["root_directory_identity"] = json!(pin.directory_identity);
    }
    Ok(json!({"schema_version":1,"request":request}))
}

#[derive(Clone, Copy)]
enum RootRefusal {
    PathUnavailable,
    ProjectConflict,
    GrantNotActive,
}

impl RootRefusal {
    fn code(self) -> &'static str {
        match self {
            Self::PathUnavailable => "owner_path_unavailable",
            Self::ProjectConflict => "project_conflict",
            Self::GrantNotActive => "grant_not_active",
        }
    }
}

// Only known pre-effect refusals may become terminal rejections. Never use this
// after attempting project registration; ambiguous effects remain recoverable or unknown.
fn reject_root_before_effect(
    transaction: rusqlite::Transaction<'_>,
    input: &OwnerCommit,
    generation: &str,
    root_aware: bool,
    owner_live: bool,
    current: i64,
    refusal: RootRefusal,
) -> Result<Value, &'static str> {
    if !root_aware
        || !owner_live
        || input.generation != generation
        || input.canonical_path.is_some()
        || input.directory_identity.is_some()
    {
        return Err("owner_lease_stale");
    }
    let root_id = input
        .root_authorization_id
        .as_deref()
        .ok_or("owner_lease_stale")?;
    let root_revision = input.root_revision.ok_or("owner_lease_stale")?;
    let changed = transaction.execute(
        "UPDATE local_assistant_project_create_operations
         SET state='rejected',error_code=?3,updated_at_ms=?4,owner_generation=NULL,lease=NULL,lease_expires_at_ms=NULL
         WHERE connection_id=?1 AND operation_id=?2 AND state='leased' AND request_digest=?5
           AND grant_revision=?6 AND owner_generation=?7 AND lease=?8 AND project_path_intent=?9
           AND lease_expires_at_ms>?4 AND grant_expires_at_ms>?4 AND expires_at_ms>?4
           AND project_id IS NULL AND project_version IS NULL AND identity_digest IS NULL
           AND owner_workspace_path IS NULL AND canonical_workspace_path IS NULL AND directory_identity IS NULL
           AND EXISTS (SELECT 1 FROM local_assistant_project_create_root_pins p
             WHERE p.connection_id=?1 AND p.operation_id=?2 AND p.root_id=?10 AND p.root_revision=?11
               AND p.grant_revision=local_assistant_project_create_operations.grant_revision
               AND p.grant_expires_at_ms=local_assistant_project_create_operations.grant_expires_at_ms
               AND p.fingerprint=local_assistant_project_create_operations.fingerprint)",
        params![input.connection_id,input.operation_id,refusal.code(),current,input.request_digest,
            input.grant_revision,generation,input.lease,input.workspace_path,root_id,root_revision],
    ).map_err(|_| "storage_failed")?;
    if changed != 1 {
        return Err("owner_lease_stale");
    }
    let receipt =
        load(&transaction, &input.connection_id, &input.operation_id)?.ok_or("storage_failed")?;
    let result = projection(&receipt);
    transaction.commit().map_err(|_| "storage_failed")?;
    Ok(result)
}

/// Performs the Core project mutation under the exact live signed grant and
/// owner lease. The project row and `core_registered` receipt commit together.
pub(super) async fn owner_commit(
    bridge: &super::IpcBridge,
    generation: &str,
    root_aware: bool,
    input: OwnerCommit,
) -> Result<Value, &'static str> {
    if input.connection_id.is_empty()
        || input.connection_id.len() > 128
        || !valid_proposal_id(&input.operation_id)
        || !valid_hex(&input.request_digest, 32)
        || input.generation != generation
        || !valid_proposal_id(&input.lease)
        || !valid_path_intent(&input.workspace_path)
        || input
            .canonical_path
            .as_ref()
            .is_some_and(|path| !valid_path_intent(path))
        || input.directory_identity.as_ref().is_some_and(|identity| {
            identity.is_empty() || identity.len() > 512 || identity.chars().any(char::is_control)
        })
    {
        return Err("invalid_request");
    }
    let database = bridge.journal.database().lock().await;
    let before = now();
    schema(database.connection())?;
    expire(database.connection(), before)?;
    let transaction = database
        .connection()
        .unchecked_transaction()
        .map_err(|_| "storage_failed")?;
    let row = load(&transaction, &input.connection_id, &input.operation_id)?
        .ok_or("owner_lease_stale")?;
    if row.state != "leased"
        || row.request_digest != input.request_digest
        || row.owner_generation.as_deref() != Some(generation)
        || u64::try_from(row.grant_revision).ok() != Some(input.grant_revision)
        || row.lease.as_deref() != Some(input.lease.as_str())
        || row
            .lease_expires_at_ms
            .is_none_or(|expires| expires <= before)
        || !owner_path_matches(&row.project_path_intent, &input.workspace_path)
    {
        return Err("owner_lease_stale");
    }
    let root_pin = approved_root::pin(&transaction, &input.connection_id, &input.operation_id)?;
    if let Some(pin) = root_pin.as_ref() {
        if !root_aware
            || !bridge.journal.owner_shell_is_live(generation)
            || input.root_authorization_id.as_deref() != Some(pin.root_id.as_str())
            || input.root_revision != u64::try_from(pin.root_revision).ok()
            || input.workspace_path != row.project_path_intent
            || input.canonical_path.is_some()
            || input.directory_identity.is_some()
        {
            return Err("owner_lease_stale");
        }
    }
    macro_rules! reject_root {
        ($reason:expr) => {
            return reject_root_before_effect(
                transaction,
                &input,
                generation,
                root_aware,
                bridge.journal.owner_shell_is_live(generation),
                now(),
                $reason,
            )
        };
    }
    let grant = match load_active_connection(&transaction, &input.connection_id, before) {
        Ok(grant) => grant,
        Err("grant_not_active" | "connection_not_available") if root_pin.is_some() => {
            reject_root!(RootRefusal::GrantNotActive)
        }
        Err(error) => return Err(error),
    };
    if !same_grant(&row, &grant, before) {
        if root_pin.is_some() {
            reject_root!(RootRefusal::GrantNotActive);
        }
        let changed = transaction.execute(
            "UPDATE local_assistant_project_create_operations SET state='unknown',error_code='grant_changed_before_commit',
             updated_at_ms=?3,owner_generation=NULL,lease=NULL,lease_expires_at_ms=NULL
             WHERE connection_id=?1 AND operation_id=?2 AND state='leased' AND lease=?4 AND owner_generation=?5",
            params![input.connection_id,input.operation_id,before,input.lease,generation],
        ).map_err(|_| "storage_failed")?;
        if changed != 1 {
            return Err("owner_lease_stale");
        }
        transaction.commit().map_err(|_| "storage_failed")?;
        return Err("grant_not_active");
    }

    let root_guard = if let Some(pin) = root_pin.as_ref() {
        if !approved_root::live_pin(&transaction, pin, &row, &grant, before)? {
            reject_root!(RootRefusal::PathUnavailable);
        }
        match approved_root::guard_child(pin, &row.project_path_intent) {
            Ok(guards) => Some(guards),
            Err("owner_path_unavailable") => reject_root!(RootRefusal::PathUnavailable),
            Err(error) => return Err(error),
        }
    } else {
        if input.root_authorization_id.is_some()
            || input.root_revision.is_some()
            || input.canonical_path.is_none()
            || input.directory_identity.is_none()
        {
            return Err("owner_path_unavailable");
        }
        None
    };
    // Root-owned paths are derived from the verified native chain; exact-folder
    // callers retain the original independent native directory proof.
    let (canonical_path, canonical_fs, native_identity) = if let Some(guards) = root_guard.as_ref()
    {
        let path = guards.1.canonical_path().to_owned();
        let Ok(fs) = std::fs::canonicalize(&path) else {
            reject_root!(RootRefusal::PathUnavailable);
        };
        (path, fs, guards.1.directory_identity().to_owned())
    } else {
        let canonical_path = canonical_owner_path(&input.workspace_path)?;
        let canonical_fs =
            std::fs::canonicalize(&input.workspace_path).map_err(|_| "owner_path_unavailable")?;
        let native_identity =
            crate::hive_project_specialists::native_directory_identity(&canonical_fs)?;
        if input.canonical_path.as_deref() != Some(canonical_path.as_str())
            || input.directory_identity.as_deref() != Some(native_identity.as_str())
        {
            return Err("owner_path_changed");
        }
        (canonical_path, canonical_fs, native_identity)
    };
    let after_probe = now();
    let latest = match load_active_connection(&transaction, &input.connection_id, after_probe) {
        Ok(grant) => grant,
        Err("grant_not_active" | "connection_not_available") if root_pin.is_some() => {
            reject_root!(RootRefusal::GrantNotActive)
        }
        Err(error) => return Err(error),
    };
    if latest != grant
        || !same_grant(&row, &latest, after_probe)
        || row
            .lease_expires_at_ms
            .is_none_or(|expires| expires <= after_probe)
    {
        if root_pin.is_some() {
            reject_root!(RootRefusal::GrantNotActive);
        }
        let changed = transaction.execute(
            "UPDATE local_assistant_project_create_operations SET state='unknown',error_code='grant_or_lease_expired_before_commit',
             updated_at_ms=?3,owner_generation=NULL,lease=NULL,lease_expires_at_ms=NULL
             WHERE connection_id=?1 AND operation_id=?2 AND state='leased' AND lease=?4 AND owner_generation=?5",
            params![input.connection_id,input.operation_id,after_probe,input.lease,generation],
        ).map_err(|_| "storage_failed")?;
        if changed != 1 {
            return Err("owner_lease_stale");
        }
        transaction.commit().map_err(|_| "storage_failed")?;
        return Err("owner_lease_stale");
    }
    if let Some(guards) = root_guard.as_ref() {
        if guards.0.verify_immediate_child(&guards.1).is_err() {
            reject_root!(RootRefusal::PathUnavailable);
        }
        if !bridge.journal.owner_shell_is_live(generation) {
            return Err("owner_lease_stale");
        }
    } else if std::fs::canonicalize(&input.workspace_path).ok().as_ref() != Some(&canonical_fs)
        || crate::hive_project_specialists::native_directory_identity(&canonical_fs)?
            != native_identity
    {
        return Err("owner_path_changed");
    }

    let project_id = format!(
        "shell-project-{}",
        crate::task_memory::project_scope_id(&input.workspace_path)
    );
    if database
        .get_project(&project_id)
        .map_err(|_| "storage_failed")?
        .is_some()
    {
        if root_pin.is_some() {
            reject_root!(RootRefusal::ProjectConflict);
        }
        let changed = transaction.execute(
            "UPDATE local_assistant_project_create_operations SET state='rejected',error_code='project_conflict',updated_at_ms=?3,
             owner_generation=NULL,lease=NULL,lease_expires_at_ms=NULL
             WHERE connection_id=?1 AND operation_id=?2 AND state='leased' AND lease=?4 AND owner_generation=?5",
            params![input.connection_id,input.operation_id,now(),input.lease,generation],
        ).map_err(|_| "storage_failed")?;
        if changed != 1 {
            return Err("owner_lease_stale");
        }
        transaction.commit().map_err(|_| "storage_failed")?;
        return Ok(
            json!({"schema_version":1,"state":"rejected","operation_id":input.operation_id,"error_code":"project_conflict"}),
        );
    }
    let canonical_storage_path = match canonical_fs.to_str() {
        Some(path) => path,
        None if root_pin.is_some() => reject_root!(RootRefusal::PathUnavailable),
        None => return Err("owner_path_unavailable"),
    };
    let fingerprint = format!(
        "shell-native-directory:v1:{}",
        crate::sha256_hex(canonical_storage_path.as_bytes())
    );
    let mut statement = transaction
        .prepare("SELECT id,workspace_path,source_ref FROM projects")
        .map_err(|_| "storage_failed")?;
    let existing_paths = statement
        .query_map([], |record| {
            Ok((
                record.get::<_, String>(0)?,
                record.get::<_, String>(1)?,
                record.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(|_| "storage_failed")?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "storage_failed")?;
    drop(statement);
    let native_conflict: bool = if root_guard.is_some() {
        transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_assistant_project_create_operations WHERE directory_identity=?1 AND project_id IS NOT NULL)",
        [&native_identity],|row|row.get(0),
    ).map_err(|_| "storage_failed")?
    } else {
        false
    };
    if native_conflict {
        reject_root!(RootRefusal::ProjectConflict);
    }
    for (existing_id, existing_path, existing_source) in existing_paths {
        let conflict = if root_guard.is_some() {
            // Never canonicalize an unrelated registered path on root authority.
            // Legacy rows without trusted canonical fingerprint remain ambiguous.
            owner_path_matches(&existing_path, &input.workspace_path)
                || existing_source.as_deref() == Some(fingerprint.as_str())
                || existing_id
                    != format!(
                        "shell-project-{}",
                        crate::task_memory::project_scope_id(&existing_path)
                    )
                || existing_source.as_deref().is_none_or(|value| {
                    !value
                        .strip_prefix("shell-native-directory:v1:")
                        .is_some_and(|digest| valid_hex(digest, 32))
                })
        } else {
            valid_path_intent(&existing_path)
                && path_has_native_identity(&existing_path, &native_identity)
        };
        if conflict {
            if root_pin.is_some() {
                reject_root!(RootRefusal::ProjectConflict);
            }
            let changed = transaction.execute(
                "UPDATE local_assistant_project_create_operations SET state='rejected',error_code='project_conflict',updated_at_ms=?3,
                 owner_generation=NULL,lease=NULL,lease_expires_at_ms=NULL
                 WHERE connection_id=?1 AND operation_id=?2 AND state='leased' AND lease=?4 AND owner_generation=?5",
                params![input.connection_id,input.operation_id,now(),input.lease,generation],
            ).map_err(|_| "storage_failed")?;
            if changed != 1 {
                return Err("owner_lease_stale");
            }
            transaction.commit().map_err(|_| "storage_failed")?;
            return Ok(
                json!({"schema_version":1,"state":"rejected","operation_id":input.operation_id,"error_code":"project_conflict"}),
            );
        }
    }
    let record = database
        .create_shell_project_idempotent(
            &project_id,
            &row.project_name,
            &input.workspace_path,
            &fingerprint,
        )
        .map_err(|_| "project_conflict")?;
    let identity = crate::typed_agent_handoff_contract::resolve_project_identity(&record)
        .map_err(|_| "owner_path_changed")?;
    if canonical_owner_path(&identity.canonical_workspace)? != canonical_path
        || crate::hive_project_specialists::native_directory_identity(std::path::Path::new(
            &identity.canonical_workspace,
        ))? != native_identity
    {
        return Err("owner_path_changed");
    }
    if let Some(guards) = root_guard.as_ref() {
        guards.0.verify_immediate_child(&guards.1)?;
        if !bridge.journal.owner_shell_is_live(generation) {
            return Err("owner_path_unavailable");
        }
        let pin = root_pin.as_ref().ok_or("owner_path_unavailable")?;
        let latest = load_active_connection(&transaction, &input.connection_id, now())?;
        if !approved_root::live_pin(&transaction, pin, &row, &latest, now())? {
            return Err("owner_path_unavailable");
        }
    }
    let committed_at = now();
    let changed = transaction.execute(
        "UPDATE local_assistant_project_create_operations SET state='core_registered',error_code=NULL,
         updated_at_ms=?3,owner_workspace_path=?4,canonical_workspace_path=?5,directory_identity=?6,
         project_id=?7,project_version=?8,identity_digest=?9
         WHERE connection_id=?1 AND operation_id=?2 AND state='leased' AND lease=?10
           AND owner_generation=?11 AND lease_expires_at_ms>?3 AND grant_revision=?12
           AND grant_expires_at_ms>?3 AND expires_at_ms>?3",
        params![input.connection_id,input.operation_id,committed_at,input.workspace_path,canonical_path,native_identity,
            identity.project_id,identity.project_version,identity.identity_digest,input.lease,generation,input.grant_revision],
    ).map_err(|_| "storage_failed")?;
    if changed != 1 {
        return Err("owner_lease_stale");
    }
    transaction.commit().map_err(|_| "storage_failed")?;
    Ok(json!({
        "schema_version": 1,
        "state": "core_registered",
        "operation_id": input.operation_id,
        "project_id": identity.project_id,
        "project_title": identity.project_title,
        "project_version": identity.project_version,
        "workspace_path": input.workspace_path,
        "canonical_path": canonical_path,
        "directory_identity": native_identity,
        "identity_digest": identity.identity_digest
    }))
}

/// Completes only after Shell has durably stored and read back the exact Core
/// receipt. A grant revoked after `core_registered` does not undo that effect.
pub(super) async fn owner_ack(
    bridge: &super::IpcBridge,
    generation: &str,
    root_aware: bool,
    input: OwnerAck,
) -> Result<Value, &'static str> {
    if !valid_proposal_id(&input.operation_id)
        || input.connection_id.is_empty()
        || input.connection_id.len() > 128
        || !valid_hex(&input.request_digest, 32)
        || input.generation != generation
        || !valid_proposal_id(&input.lease)
        || !matches!(
            input.outcome.as_str(),
            "registered" | "owner_path_unavailable" | "project_conflict" | "owner_cancelled"
        )
    {
        return Err("invalid_request");
    }
    let database = bridge.journal.database().lock().await;
    let current = now();
    schema(database.connection())?;
    expire(database.connection(), current)?;
    let connection = &input.connection_id;
    let row =
        load(database.connection(), connection, &input.operation_id)?.ok_or("owner_lease_stale")?;
    let root_pin = approved_root::pin(database.connection(), connection, &input.operation_id)?;
    if root_pin.is_some() && (!root_aware || !bridge.journal.owner_shell_is_live(generation)) {
        return Err("permission_denied");
    }
    if row.state == "completed"
        && row.owner_generation.as_deref() == Some(generation)
        && u64::try_from(row.grant_revision).ok() == Some(input.grant_revision)
        && row.request_digest == input.request_digest
        && row.lease.as_deref() == Some(input.lease.as_str())
        && input.outcome == "registered"
    {
        return Ok(projection(&row));
    }
    if row.owner_generation.as_deref() != Some(generation)
        || row.request_digest != input.request_digest
        || u64::try_from(row.grant_revision).ok() != Some(input.grant_revision)
        || row.lease.as_deref() != Some(input.lease.as_str())
        || row
            .lease_expires_at_ms
            .is_none_or(|expires| expires <= current)
    {
        return Err("owner_lease_stale");
    }
    if row.state == "leased" && input.outcome != "registered" {
        if input.project_id.is_some()
            || input.project_title.is_some()
            || input.workspace_path.is_some()
            || input.project_version.is_some()
            || input.identity_digest.is_some()
            || input.canonical_path.is_some()
            || input.directory_identity.is_some()
        {
            return Err("invalid_request");
        }
        let state = match load_active_connection(database.connection(), connection, current) {
            Ok(grant) if same_grant(&row, &grant, current) => "rejected",
            _ => "unknown",
        };
        let error = if state == "rejected" {
            input.outcome.as_str()
        } else {
            "owner_outcome_unknown"
        };
        let changed = database.connection().execute(
            "UPDATE local_assistant_project_create_operations SET state=?3,error_code=?4,
             updated_at_ms=?5,owner_generation=NULL,lease=NULL,lease_expires_at_ms=NULL
             WHERE connection_id=?1 AND operation_id=?2 AND state='leased' AND lease=?6 AND owner_generation=?7",
            params![connection,input.operation_id,state,error,current,input.lease,generation],
        ).map_err(|_| "storage_failed")?;
        if changed != 1 {
            return Err("owner_lease_stale");
        }
        return Ok(projection(
            &load(database.connection(), connection, &input.operation_id)?
                .ok_or("storage_failed")?,
        ));
    }
    if row.state != "core_registered" || input.outcome != "registered" {
        return Err("owner_effect_already_committed");
    }
    let (
        project_id,
        project_title,
        workspace_path,
        project_version,
        identity_digest,
        canonical_path,
        directory_identity,
    ) = match (
        input.project_id.as_deref(),
        input.project_title.as_deref(),
        input.workspace_path.as_deref(),
        input.project_version,
        input.identity_digest.as_deref(),
        input.canonical_path.as_deref(),
        input.directory_identity.as_deref(),
    ) {
        (
            Some(project_id),
            Some(title),
            Some(workspace),
            Some(version),
            Some(digest),
            Some(path),
            Some(identity),
        ) if version > 0
            && valid_hex(digest, 32)
            && !title.is_empty()
            && valid_path_intent(workspace)
            && valid_path_intent(path)
            && !identity.is_empty()
            && identity.len() <= 512 =>
        {
            (
                project_id, title, workspace, version, digest, path, identity,
            )
        }
        _ => return Err("invalid_request"),
    };
    if row.project_id.as_deref() != Some(project_id)
        || row.project_version != Some(project_version)
        || row.identity_digest.as_deref() != Some(identity_digest)
        || row.project_name != project_title
        || row.owner_workspace_path.as_deref() != Some(workspace_path)
        || row.canonical_workspace_path.as_deref() != Some(canonical_path)
        || row.directory_identity.as_deref() != Some(directory_identity)
    {
        return Err("project_identity_mismatch");
    }
    let owner_workspace_path = row
        .owner_workspace_path
        .as_deref()
        .ok_or("project_identity_mismatch")?;
    let canonical_workspace_path = row
        .canonical_workspace_path
        .as_deref()
        .ok_or("project_identity_mismatch")?;
    let directory_identity = row
        .directory_identity
        .as_deref()
        .ok_or("project_identity_mismatch")?;
    let root_guard = root_pin
        .as_ref()
        .map(|pin| approved_root::guard_child(pin, owner_workspace_path))
        .transpose()?;
    if let Some(guards) = root_guard.as_ref() {
        if guards.1.canonical_path() != canonical_workspace_path
            || guards.1.directory_identity() != directory_identity
        {
            return Err("project_identity_mismatch");
        }
        guards.0.verify_immediate_child(&guards.1)?;
    }
    let record = database
        .get_project(project_id)
        .map_err(|_| "storage_failed")?
        .ok_or("project_identity_mismatch")?;
    if record.title != project_title
        || record.title != row.project_name
        || record.workspace_path != owner_workspace_path
        || record.version != project_version
    {
        return Err("project_identity_mismatch");
    }
    let identity = match crate::typed_agent_handoff_contract::resolve_project_identity(&record) {
        Ok(identity) => identity,
        Err(_) => {
            let changed = database.connection().execute(
                "UPDATE local_assistant_project_create_operations SET state='unknown',error_code='owner_outcome_unknown',
                 updated_at_ms=?3,owner_generation=NULL,lease=NULL,lease_expires_at_ms=NULL
                 WHERE connection_id=?1 AND operation_id=?2 AND state='core_registered' AND lease=?4 AND owner_generation=?5",
                params![connection,input.operation_id,current,input.lease,generation],
            ).map_err(|_|"storage_failed")?;
            if changed != 1 {
                return Err("owner_lease_stale");
            }
            return Ok(projection(
                &load(database.connection(), connection, &input.operation_id)?
                    .ok_or("storage_failed")?,
            ));
        }
    };
    if identity.identity_digest != identity_digest
        || canonical_owner_path(&identity.canonical_workspace)? != canonical_workspace_path
        || crate::hive_project_specialists::native_directory_identity(std::path::Path::new(
            &identity.canonical_workspace,
        ))? != directory_identity
    {
        return Err("project_identity_mismatch");
    }
    if let Some(guards) = root_guard.as_ref() {
        guards.0.verify_immediate_child(&guards.1)?;
    }
    let changed = database.connection().execute(
        "UPDATE local_assistant_project_create_operations SET state='completed',error_code=NULL,
         updated_at_ms=?3
         WHERE connection_id=?1 AND operation_id=?2 AND state='core_registered' AND lease=?4 AND owner_generation=?5",
        params![connection,input.operation_id,current,input.lease,generation],
    ).map_err(|_|"storage_failed")?;
    if changed != 1 {
        return Err("owner_lease_stale");
    }
    Ok(projection(
        &load(database.connection(), connection, &input.operation_id)?.ok_or("storage_failed")?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_path() -> String {
        if cfg!(windows) {
            r"C:\owner\workspaces\evo".into()
        } else {
            "/owner/workspaces/evo".into()
        }
    }

    fn request() -> CreateRequest {
        CreateRequest {
            schema_version: 1,
            operation_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into(),
            project_path_intent: fixture_path(),
            project_name: "Evo".into(),
            signature: "0".repeat(128),
        }
    }

    #[test]
    fn request_digest_binds_every_create_field_and_rejects_bad_bounds() {
        let original = request();
        let digest = request_digest(&original).unwrap();
        assert_eq!(digest.len(), 64);
        assert_eq!(request_digest(&request()).unwrap(), digest);

        let mut changed = request();
        changed.project_path_intent.push_str("-other");
        assert_ne!(request_digest(&changed).unwrap(), digest);
        let mut changed = request();
        changed.project_name.push('!');
        assert_ne!(request_digest(&changed).unwrap(), digest);
        let mut changed = request();
        changed.operation_id = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb".into();
        assert_ne!(request_digest(&changed).unwrap(), digest);

        let mut bad = request();
        bad.schema_version = 2;
        assert_eq!(request_digest(&bad), Err("invalid_request"));
        let mut bad = request();
        bad.project_path_intent = if cfg!(windows) {
            r"C:\owner\..\outside"
        } else {
            "/owner/../outside"
        }
        .into();
        assert_eq!(request_digest(&bad), Err("invalid_request"));
        let mut bad = request();
        bad.project_name = "x".repeat(121);
        assert_eq!(request_digest(&bad), Err("invalid_request"));
    }

    #[test]
    fn operation_uuid_replay_with_changed_intent_is_an_error_not_a_success_receipt() {
        assert_eq!(
            validate_replay_digest(&"a".repeat(64), &"a".repeat(64)),
            Ok(())
        );
        assert_eq!(
            validate_replay_digest(&"a".repeat(64), &"b".repeat(64)),
            Err("idempotency_conflict")
        );
    }

    #[test]
    fn core_registered_receipt_survives_lost_ack_for_readback_reconciliation() {
        let database = Connection::open_in_memory().unwrap();
        schema(&database).unwrap();
        database.execute(
            "INSERT INTO local_assistant_project_create_operations
             (connection_id,operation_id,grant_revision,grant_expires_at_ms,fingerprint,request_digest,
              project_path_intent,project_name,state,created_at_ms,updated_at_ms,expires_at_ms,
              owner_generation,lease,lease_expires_at_ms,owner_workspace_path,canonical_workspace_path,
              directory_identity,project_id,project_version,identity_digest)
             VALUES ('connection',?1,3,5000,'fingerprint',?2,?3,'Evo','core_registered',1000,1100,3000,
              'generation-1','lease-1',1300,?3,?3,'identity','shell-project-id',1,?4)",
            params![
                request().operation_id,
                "a".repeat(64),
                request().project_path_intent,
                "b".repeat(64)
            ],
        ).unwrap();
        // The Shell may have saved its binding and lost the ACK. A new owner
        // generation receives a readback lease while Core's receipt stays put.
        database.execute(
            "UPDATE local_assistant_project_create_operations
             SET owner_generation='generation-2',lease='lease-2',lease_expires_at_ms=1400,updated_at_ms=1200
             WHERE connection_id='connection' AND operation_id=?1 AND state='core_registered'",
            [request().operation_id],
        ).unwrap();
        let row = load(&database, "connection", &request().operation_id)
            .unwrap()
            .unwrap();
        assert_eq!(row.state, "core_registered");
        assert!(projection(&row).get("project_id").is_none());
        assert_eq!(row.lease.as_deref(), Some("lease-2"));
        assert_eq!(row.project_id.as_deref(), Some("shell-project-id"));
        assert_eq!(
            row.identity_digest.as_deref(),
            Some("b".repeat(64).as_str())
        );
        let pending: i64 = database.query_row(
            "SELECT COUNT(*) FROM local_assistant_project_create_operations WHERE state='pending'",
            [],
            |record| record.get(0),
        ).unwrap();
        assert_eq!(pending, 0);
    }

    #[test]
    fn core_project_is_not_admitted_until_shell_receipt_ack_is_completed() {
        let database = Connection::open_in_memory().unwrap();
        schema(&database).unwrap();
        database
            .execute_batch("CREATE TABLE projects(id TEXT PRIMARY KEY);")
            .unwrap();
        database
            .execute(
                "INSERT INTO projects(id) VALUES ('shell-project-hidden')",
                [],
            )
            .unwrap();
        assert!(project_admitted(&database, "shell-project-hidden").unwrap());
        database.execute(
            "INSERT INTO local_assistant_project_create_operations
             (connection_id,operation_id,grant_revision,grant_expires_at_ms,fingerprint,request_digest,
              project_path_intent,project_name,state,created_at_ms,updated_at_ms,expires_at_ms,project_id)
             VALUES ('connection',?1,1,5000,'fingerprint',?2,?3,'Evo','core_registered',1000,1000,3000,'shell-project-hidden')",
            params![request().operation_id,"a".repeat(64),request().project_path_intent],
        ).unwrap();
        assert!(!project_admitted(&database, "shell-project-hidden").unwrap());
        let row = load(&database, "connection", &request().operation_id)
            .unwrap()
            .unwrap();
        let hidden_status = public_projection(&row);
        assert_eq!(hidden_status["state"], "pending");
        assert!(hidden_status.get("project_id").is_none());
        database.execute(
            "UPDATE local_assistant_project_create_operations SET state='completed' WHERE connection_id='connection' AND operation_id=?1",
            [request().operation_id],
        ).unwrap();
        // Completion without the exact persisted native receipt remains hidden.
        assert!(!project_admitted(&database, "shell-project-hidden").unwrap());
        let row = load(&database, "connection", &request().operation_id)
            .unwrap()
            .unwrap();
        assert_eq!(
            public_projection(&row)["project_id"],
            "shell-project-hidden"
        );
        database.execute(
            "UPDATE local_assistant_project_create_operations SET state='unknown',error_code='core_receipt_changed'
             WHERE connection_id='connection' AND operation_id=?1",
            [request().operation_id],
        ).unwrap();
        let row = load(&database, "connection", &request().operation_id)
            .unwrap()
            .unwrap();
        assert_eq!(row.error_code.as_deref(), Some("core_receipt_changed"));
        assert_eq!(
            public_projection(&row)["error_code"],
            "owner_outcome_unknown"
        );
    }

    #[cfg(windows)]
    #[test]
    fn completed_project_admission_rejects_replaced_directory_at_same_path() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("project");
        std::fs::create_dir(&path).unwrap();
        let owner_path = canonical_owner_path(path.to_str().unwrap()).unwrap();
        let canonical = canonical_owner_path(&owner_path).unwrap();
        let native = crate::hive_project_specialists::native_directory_identity(
            std::path::Path::new(&owner_path),
        )
        .unwrap();
        let database = Connection::open_in_memory().unwrap();
        schema(&database).unwrap();
        database
            .execute_batch("CREATE TABLE projects(id TEXT PRIMARY KEY, workspace_path TEXT);")
            .unwrap();
        database
            .execute(
                "INSERT INTO projects(id,workspace_path) VALUES ('shell-project-replacement',?1)",
                [&owner_path],
            )
            .unwrap();
        database.execute(
            "INSERT INTO local_assistant_project_create_operations
             (connection_id,operation_id,grant_revision,grant_expires_at_ms,fingerprint,request_digest,
              project_path_intent,project_name,state,created_at_ms,updated_at_ms,expires_at_ms,
              owner_workspace_path,canonical_workspace_path,directory_identity,project_id,project_version,identity_digest)
             VALUES ('connection',?1,1,5000,'fingerprint',?2,?3,'Evo','core_registered',1000,1000,3000,
              ?3,?4,?5,'shell-project-replacement',1,?6)",
            params![request().operation_id,"a".repeat(64),owner_path,canonical,native,"b".repeat(64)],
        ).unwrap();
        assert!(!project_admitted(&database, "shell-project-replacement").unwrap());
        database
            .execute(
                "UPDATE local_assistant_project_create_operations SET state='completed'
             WHERE project_id='shell-project-replacement'",
                [],
            )
            .unwrap();
        assert!(project_admitted(&database, "shell-project-replacement").unwrap());

        // Preserve the original directory so Windows cannot immediately reuse
        // its file identity for the new directory occupying the same name.
        std::fs::rename(&path, directory.path().join("original")).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert_eq!(canonical_owner_path(&owner_path).unwrap(), canonical);
        assert_ne!(
            crate::hive_project_specialists::native_directory_identity(&path).unwrap(),
            native
        );
        assert!(!project_admitted(&database, "shell-project-replacement").unwrap());
        let row = load(&database, "connection", &request().operation_id)
            .unwrap()
            .unwrap();
        assert_eq!(row.state, "completed");
    }

    #[test]
    fn known_root_refusal_is_exact_terminal_and_cannot_reject_stale_or_committed_lease() {
        for (reason, code) in [
            (RootRefusal::PathUnavailable, "owner_path_unavailable"),
            (RootRefusal::ProjectConflict, "project_conflict"),
            (RootRefusal::GrantNotActive, "grant_not_active"),
        ] {
            let db = Connection::open_in_memory().unwrap();
            schema(&db).unwrap();
            let mut input = OwnerCommit {
                connection_id: "connection".into(),
                grant_revision: 3,
                operation_id: request().operation_id,
                request_digest: "a".repeat(64),
                generation: "generation".into(),
                lease: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb".into(),
                workspace_path: fixture_path(),
                canonical_path: None,
                directory_identity: None,
                root_authorization_id: Some("cccccccc-cccc-4ccc-8ccc-cccccccccccc".into()),
                root_revision: Some(2),
            };
            db.execute(
                "INSERT INTO local_assistant_project_create_operations
                 (connection_id,operation_id,grant_revision,grant_expires_at_ms,fingerprint,request_digest,
                  project_path_intent,project_name,state,created_at_ms,updated_at_ms,expires_at_ms,
                  owner_generation,lease,lease_expires_at_ms)
                 VALUES (?1,?2,3,5000,'fp',?3,?4,'Evo','leased',1000,1000,3000,?5,?6,2000)",
                params![input.connection_id,input.operation_id,input.request_digest,input.workspace_path,input.generation,input.lease],
            ).unwrap();
            db.execute(
                "INSERT INTO local_assistant_project_create_root_pins VALUES (?1,?2,?3,2,3,5000,'fp','root-path','native')",
                params![input.connection_id,input.operation_id,input.root_authorization_id],
            ).unwrap();
            let attempt = |input: &OwnerCommit, aware: bool, live: bool, current: i64| {
                reject_root_before_effect(
                    db.unchecked_transaction().unwrap(),
                    input,
                    "generation",
                    aware,
                    live,
                    current,
                    reason,
                )
            };
            assert_eq!(attempt(&input, false, true, 1500), Err("owner_lease_stale"));
            assert_eq!(attempt(&input, true, false, 1500), Err("owner_lease_stale"));
            assert_eq!(attempt(&input, true, true, 2000), Err("owner_lease_stale"));
            input.root_revision = Some(1);
            assert_eq!(attempt(&input, true, true, 1500), Err("owner_lease_stale"));
            input.root_revision = Some(2);
            let lease = input.lease.clone();
            input.lease = "wrong".into();
            assert_eq!(attempt(&input, true, true, 1500), Err("owner_lease_stale"));
            input.lease = lease;
            let digest = input.request_digest.clone();
            input.request_digest = "b".repeat(64);
            assert_eq!(attempt(&input, true, true, 1500), Err("owner_lease_stale"));
            input.request_digest = digest;
            let path = input.workspace_path.clone();
            input.workspace_path = "other-path".into();
            assert_eq!(attempt(&input, true, true, 1500), Err("owner_lease_stale"));
            input.workspace_path = path;
            input.directory_identity = Some("untrusted".into());
            assert_eq!(attempt(&input, true, true, 1500), Err("owner_lease_stale"));
            input.directory_identity = None;
            let row = load(&db, &input.connection_id, &input.operation_id)
                .unwrap()
                .unwrap();
            assert_eq!(row.state, "leased");
            let receipt = attempt(&input, true, true, 1500).unwrap();
            assert_eq!(receipt["state"], "rejected");
            assert_eq!(receipt["error_code"], code);
            assert!(receipt.get("project_id").is_none());
            assert_eq!(attempt(&input, true, true, 1501), Err("owner_lease_stale"));
            let row = load(&db, &input.connection_id, &input.operation_id)
                .unwrap()
                .unwrap();
            assert_eq!(projection(&row), receipt);
            db.execute(
                "UPDATE local_assistant_project_create_operations SET state='core_registered',project_id='native-project',
                 owner_generation=?3,lease=?4,lease_expires_at_ms=2000 WHERE connection_id=?1 AND operation_id=?2",
                params![input.connection_id,input.operation_id,input.generation,input.lease],
            ).unwrap();
            assert_eq!(attempt(&input, true, true, 1501), Err("owner_lease_stale"));
            let row = load(&db, &input.connection_id, &input.operation_id)
                .unwrap()
                .unwrap();
            assert_eq!(row.state, "core_registered");
            assert_eq!(row.project_id.as_deref(), Some("native-project"));
        }
    }

    #[test]
    fn old_shell_cannot_lease_a_root_pinned_operation() {
        let db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        db.execute("INSERT INTO local_assistant_project_create_operations (connection_id,operation_id,grant_revision,grant_expires_at_ms,fingerprint,request_digest,project_path_intent,project_name,state,created_at_ms,updated_at_ms,expires_at_ms) VALUES ('connection','root-op',1,5000,'fp','digest','path','Title','pending',1000,1000,3000)",[]).unwrap();
        db.execute("INSERT INTO local_assistant_project_create_root_pins VALUES ('connection','root-op','root-id',1,1,5000,'fp','root-path','native')",[]).unwrap();
        let candidate = |root_aware: bool| {
            db.query_row(
                OWNER_POLL_CANDIDATE_SQL,
                params![1000, "generation", root_aware],
                |row| row.get::<_, String>(1),
            )
            .optional()
            .unwrap()
        };
        assert_eq!(candidate(false), None);
        assert_eq!(candidate(true), Some("root-op".to_owned()));
    }

    #[test]
    fn completed_receipt_is_terminal_after_workspace_rename() {
        let directory = tempfile::tempdir().unwrap();
        let old_path = directory.path().join("workspace");
        let renamed_path = directory.path().join("renamed");
        std::fs::create_dir(&old_path).expect("workspace creates");
        let database = Connection::open_in_memory().unwrap();
        schema(&database).unwrap();
        database.execute(
            "INSERT INTO local_assistant_project_create_operations
             (connection_id,operation_id,grant_revision,grant_expires_at_ms,fingerprint,request_digest,
              project_path_intent,project_name,state,created_at_ms,updated_at_ms,expires_at_ms,
              owner_generation,lease,lease_expires_at_ms,owner_workspace_path,canonical_workspace_path,
              directory_identity,project_id,project_version,identity_digest)
             VALUES ('connection',?1,1,5000,'fingerprint',?2,?3,'Evo','completed',1000,1000,3000,
              'generation-1','lease-1',1000,?3,?3,'identity','shell-project-terminal',1,?4)",
            params![request().operation_id,"a".repeat(64),old_path.to_string_lossy(),"b".repeat(64)],
        ).unwrap();
        // Antivirus/indexing on Windows CI may briefly hold a new directory.
        // Retry only sharing/lock violations, keeping the rename mandatory.
        let mut retries = 0;
        loop {
            match std::fs::rename(&old_path, &renamed_path) {
                Ok(()) => break,
                Err(error)
                    if cfg!(windows)
                        && matches!(error.raw_os_error(), Some(32 | 33))
                        && retries < 50 =>
                {
                    retries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                Err(error) => panic!("workspace rename failed: {error}"),
            }
        }
        assert!(!old_path.exists());
        assert!(renamed_path.is_dir());
        let candidate: Option<String> = database
            .query_row(
                OWNER_POLL_CANDIDATE_SQL,
                params![now(), "generation-2", false],
                |row| row.get(1),
            )
            .optional()
            .unwrap();
        let state: String = database
            .query_row(
                "SELECT state FROM local_assistant_project_create_operations WHERE operation_id=?1",
                [request().operation_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(candidate.is_none());
        assert_eq!(state, "completed");
    }

    #[cfg(windows)]
    #[test]
    fn existing_windows_case_alias_matches_native_directory_identity() {
        let directory = tempfile::tempdir().unwrap();
        let path = std::fs::canonicalize(directory.path()).unwrap();
        let rendered = canonical_owner_path(path.to_str().unwrap()).unwrap();
        let identity = crate::hive_project_specialists::native_directory_identity(&path).unwrap();
        assert!(path_has_native_identity(
            &rendered.to_lowercase(),
            &identity
        ));
        assert!(path_has_native_identity(
            &format!(r"\\?\{rendered}"),
            &identity
        ));
        assert!(!path_has_native_identity(
            r"\\server\share\denied",
            &identity
        ));
    }
}
