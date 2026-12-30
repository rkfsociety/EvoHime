//! Explicit owner-authorized single directory root and immutable operation pins.
//! No target path is resolved from the signed submit or status route.
use super::{grant_allows, now, public_fingerprint, root_guard, Row};
use evohime_service_contract::remote_conversation_channels::ChannelConnection;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RootPin {
    pub root_id: String,
    pub root_revision: i64,
    connection_id: String,
    grant_revision: i64,
    grant_expires_at_ms: i64,
    fingerprint: String,
    pub canonical_root_path: String,
    pub directory_identity: String,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RootStatus {
    schema_version: u32,
    connection_id: String,
    grant_revision: u64,
    fingerprint: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RootApprove {
    schema_version: u32,
    connection_id: String,
    grant_revision: u64,
    fingerprint: String,
    expected_root_revision: u64,
    root_path: String,
    expected_root_directory_identity: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RootRevoke {
    schema_version: u32,
    connection_id: String,
    grant_revision: u64,
    fingerprint: String,
    expected_root_revision: u64,
}

pub(super) fn schema(db: &Connection) -> Result<(), &'static str> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS local_assistant_project_create_roots (
        connection_id TEXT PRIMARY KEY NOT NULL, root_id TEXT NOT NULL,
        root_revision INTEGER NOT NULL CHECK(root_revision>0), grant_revision INTEGER NOT NULL,
        grant_expires_at_ms INTEGER NOT NULL, fingerprint TEXT NOT NULL,
        canonical_root_path TEXT NOT NULL, directory_identity TEXT NOT NULL,
        enabled INTEGER NOT NULL CHECK(enabled IN (0,1))
    ); CREATE TABLE IF NOT EXISTS local_assistant_project_create_root_pins (
        connection_id TEXT NOT NULL, operation_id TEXT NOT NULL, root_id TEXT NOT NULL,
        root_revision INTEGER NOT NULL, grant_revision INTEGER NOT NULL,
        grant_expires_at_ms INTEGER NOT NULL, fingerprint TEXT NOT NULL,
        canonical_root_path TEXT NOT NULL, directory_identity TEXT NOT NULL,
        PRIMARY KEY(connection_id,operation_id)
    );",
    )
    .map_err(|_| "storage_failed")
}

fn decode(row: &rusqlite::Row<'_>) -> rusqlite::Result<RootPin> {
    Ok(RootPin {
        connection_id: row.get(0)?,
        root_id: row.get(1)?,
        root_revision: row.get(2)?,
        grant_revision: row.get(3)?,
        grant_expires_at_ms: row.get(4)?,
        fingerprint: row.get(5)?,
        canonical_root_path: row.get(6)?,
        directory_identity: row.get(7)?,
        enabled: row.get(8)?,
    })
}
fn root(db: &Connection, connection: &str) -> Result<Option<RootPin>, &'static str> {
    db.query_row("SELECT connection_id,root_id,root_revision,grant_revision,grant_expires_at_ms,
        fingerprint,canonical_root_path,directory_identity,enabled FROM local_assistant_project_create_roots
        WHERE connection_id=?1", [connection], decode).optional().map_err(|_| "storage_failed")
}

pub(super) fn pin(
    db: &Connection,
    connection: &str,
    operation: &str,
) -> Result<Option<RootPin>, &'static str> {
    db.query_row(
        "SELECT connection_id,root_id,root_revision,grant_revision,grant_expires_at_ms,fingerprint,
        canonical_root_path,directory_identity,1 FROM local_assistant_project_create_root_pins
        WHERE connection_id=?1 AND operation_id=?2",
        params![connection, operation],
        decode,
    )
    .optional()
    .map_err(|_| "storage_failed")
}

fn matches_grant(pin: &RootPin, grant: &ChannelConnection, current: i64) -> bool {
    pin.enabled
        && grant_allows(grant, current)
        && pin.connection_id == grant.connection_id
        && u64::try_from(pin.grant_revision).ok() == Some(grant.revision)
        && pin.grant_expires_at_ms == grant.expires_at_ms
        && public_fingerprint(&grant.external_identity)
            .is_ok_and(|fingerprint| fingerprint == pin.fingerprint)
}

/// The immutable pin must match the granted revision and current owner root, not
/// just the selected pathname; revoke/re-approve never migrates an operation.
pub(super) fn live_pin(
    db: &Connection,
    pin: &RootPin,
    row: &Row,
    grant: &ChannelConnection,
    current: i64,
) -> Result<bool, &'static str> {
    Ok(matches_grant(pin, grant, current)
        && pin.connection_id == row.connection_id
        && pin.grant_revision == row.grant_revision
        && pin.grant_expires_at_ms == row.grant_expires_at_ms
        && pin.fingerprint == row.fingerprint
        && root_guard::direct_child(&pin.canonical_root_path, &row.project_path_intent)
        && root(db, &pin.connection_id)?.as_ref() == Some(pin))
}

/// Called in the same SQL transaction as the signed operation insert. Only
/// lexical immediate-child intents receive a root pin; this never opens a path.
pub(super) fn pin_at_submit(
    db: &Connection,
    grant: &ChannelConnection,
    operation: &str,
    intent: &str,
    current: i64,
) -> Result<(), &'static str> {
    let Some(pin) = root(db, &grant.connection_id)? else {
        return Ok(());
    };
    if !matches_grant(&pin, grant, current)
        || !root_guard::direct_child(&pin.canonical_root_path, intent)
    {
        return Ok(());
    }
    db.execute("INSERT INTO local_assistant_project_create_root_pins
        (connection_id,operation_id,root_id,root_revision,grant_revision,grant_expires_at_ms,fingerprint,canonical_root_path,directory_identity)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",params![pin.connection_id,operation,pin.root_id,pin.root_revision,pin.grant_revision,pin.grant_expires_at_ms,pin.fingerprint,pin.canonical_root_path,pin.directory_identity])
        .map_err(|_| "storage_failed")?;
    Ok(())
}

/// Open the exact pinned root and immediate existing child. The returned guard
/// is retained until the caller's Core database effect or receipt commit ends.
pub(super) fn guard_child(
    pin: &RootPin,
    intent: &str,
) -> Result<(root_guard::GuardedPath, root_guard::GuardedPath), &'static str> {
    if !root_guard::direct_child(&pin.canonical_root_path, intent) {
        return Err("owner_path_unavailable");
    }
    let root = root_guard::GuardedPath::open(&pin.canonical_root_path)?;
    if root.canonical_path() != pin.canonical_root_path
        || root.directory_identity() != pin.directory_identity
    {
        return Err("owner_path_unavailable");
    }
    let child = root_guard::GuardedPath::open(intent)?;
    if child.canonical_path() != intent
        || !root_guard::direct_child(root.canonical_path(), child.canonical_path())
    {
        return Err("owner_path_unavailable");
    }
    // The child's held immediate parent must be the same native directory as
    // the approved root, not merely a case-insensitive spelling of its path.
    root.verify_immediate_child(&child)?;
    // Hold independently verified root and child chains until the caller commits.
    Ok((root, child))
}

fn exact_grant(
    db: &Connection,
    schema_version: u32,
    connection: &str,
    grant_revision: u64,
    fingerprint: &str,
    current: i64,
) -> Result<ChannelConnection, &'static str> {
    if schema_version != 1 || connection.is_empty() || connection.len() > 128 || grant_revision == 0
    {
        return Err("invalid_request");
    }
    let grant = super::load_active_connection(db, connection, current)?;
    if !grant_allows(&grant, current)
        || grant.revision != grant_revision
        || public_fingerprint(&grant.external_identity)? != fingerprint
    {
        return Err("permission_denied");
    }
    Ok(grant)
}
fn seen_revision(row: Option<&RootPin>) -> u64 {
    row.and_then(|row| u64::try_from(row.root_revision).ok())
        .unwrap_or_default()
}
fn project(row: Option<&RootPin>, grant: &ChannelConnection, current: i64) -> Value {
    let receipt=row.filter(|pin|matches_grant(pin,grant,current)).map(|pin|json!({"schema_version":1,"root_id":pin.root_id,"root_revision":pin.root_revision,
        "connection_id":pin.connection_id,"grant_revision":pin.grant_revision,"fingerprint":pin.fingerprint,"canonical_root_path":pin.canonical_root_path,
        "directory_identity":pin.directory_identity,"enabled":true}));
    json!({"schema_version":1,"root_revision":seen_revision(row),"root":receipt})
}
fn exact_owner(bridge: &super::super::IpcBridge, generation: &str) -> Result<(), &'static str> {
    if !generation.is_empty() && bridge.journal.owner_shell_is_live(generation) {
        Ok(())
    } else {
        Err("permission_denied")
    }
}

pub(crate) async fn owner_status(
    bridge: &super::super::IpcBridge,
    generation: &str,
    input: RootStatus,
) -> Result<Value, &'static str> {
    exact_owner(bridge, generation)?;
    let db = bridge.journal.database().lock().await;
    exact_owner(bridge, generation)?;
    schema(db.connection())?;
    let current = now();
    let grant = exact_grant(
        db.connection(),
        input.schema_version,
        &input.connection_id,
        input.grant_revision,
        &input.fingerprint,
        current,
    )?;
    Ok(project(
        root(db.connection(), &input.connection_id)?.as_ref(),
        &grant,
        current,
    ))
}

pub(crate) async fn owner_approve(
    bridge: &super::super::IpcBridge,
    generation: &str,
    input: RootApprove,
) -> Result<Value, &'static str> {
    exact_owner(bridge, generation)?;
    if !root_guard::valid_root_path(&input.root_path)
        || input.expected_root_directory_identity.is_empty()
        || input.expected_root_directory_identity.len() > 512
        || input
            .expected_root_directory_identity
            .chars()
            .any(char::is_control)
    {
        return Err("owner_path_unavailable");
    }
    let db = bridge.journal.database().lock().await;
    exact_owner(bridge, generation)?;
    schema(db.connection())?;
    let tx = db
        .connection()
        .unchecked_transaction()
        .map_err(|_| "storage_failed")?;
    let grant = exact_grant(
        &tx,
        input.schema_version,
        &input.connection_id,
        input.grant_revision,
        &input.fingerprint,
        now(),
    )?;
    let existing = root(&tx, &input.connection_id)?;
    if input.expected_root_revision >= 9_007_199_254_740_991
        || seen_revision(existing.as_ref()) != input.expected_root_revision
    {
        return Err("revision_conflict");
    }
    if existing.is_none() {
        let count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM local_assistant_project_create_roots",
                [],
                |row| row.get(0),
            )
            .map_err(|_| "storage_failed")?;
        if count >= 4096 {
            return Err("capacity_reached");
        }
    }
    let guarded = root_guard::GuardedPath::open(&input.root_path)?;
    if guarded.canonical_path() != input.root_path
        || guarded.directory_identity() != input.expected_root_directory_identity
    {
        return Err("owner_path_unavailable");
    }
    guarded.verification()?;
    let current = now();
    exact_owner(bridge, generation)?;
    let latest = exact_grant(
        &tx,
        input.schema_version,
        &input.connection_id,
        input.grant_revision,
        &input.fingerprint,
        current,
    )?;
    if latest != grant {
        return Err("grant_not_active");
    }
    let revision = i64::try_from(
        input
            .expected_root_revision
            .checked_add(1)
            .ok_or("revision_conflict")?,
    )
    .map_err(|_| "revision_conflict")?;
    let changed=tx.execute("INSERT INTO local_assistant_project_create_roots
        (connection_id,root_id,root_revision,grant_revision,grant_expires_at_ms,fingerprint,canonical_root_path,directory_identity,enabled)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,1) ON CONFLICT(connection_id) DO UPDATE SET
        root_id=excluded.root_id,root_revision=excluded.root_revision,grant_revision=excluded.grant_revision,
        grant_expires_at_ms=excluded.grant_expires_at_ms,fingerprint=excluded.fingerprint,canonical_root_path=excluded.canonical_root_path,
        directory_identity=excluded.directory_identity,enabled=1 WHERE local_assistant_project_create_roots.root_revision=?9",
        params![input.connection_id,uuid::Uuid::new_v4().to_string(),revision,grant.revision,grant.expires_at_ms,input.fingerprint,guarded.canonical_path(),guarded.directory_identity(),input.expected_root_revision])
        .map_err(|_|"storage_failed")?;
    if changed != 1 {
        return Err("revision_conflict");
    }
    guarded.verification()?;
    exact_owner(bridge, generation)?;
    let final_time = now();
    if exact_grant(
        &tx,
        input.schema_version,
        &input.connection_id,
        input.grant_revision,
        &input.fingerprint,
        final_time,
    )? != grant
    {
        return Err("grant_not_active");
    }
    let result = project(
        root(&tx, &input.connection_id)?.as_ref(),
        &grant,
        final_time,
    );
    tx.commit().map_err(|_| "storage_failed")?;
    Ok(result)
}

pub(crate) async fn owner_revoke(
    bridge: &super::super::IpcBridge,
    generation: &str,
    input: RootRevoke,
) -> Result<Value, &'static str> {
    exact_owner(bridge, generation)?;
    let db = bridge.journal.database().lock().await;
    exact_owner(bridge, generation)?;
    schema(db.connection())?;
    let tx = db
        .connection()
        .unchecked_transaction()
        .map_err(|_| "storage_failed")?;
    let current = now();
    let grant = exact_grant(
        &tx,
        input.schema_version,
        &input.connection_id,
        input.grant_revision,
        &input.fingerprint,
        current,
    )?;
    let existing = root(&tx, &input.connection_id)?;
    if input.expected_root_revision >= 9_007_199_254_740_991
        || seen_revision(existing.as_ref()) != input.expected_root_revision
    {
        return Err("revision_conflict");
    }
    if existing.is_none() {
        return Ok(project(None, &grant, current));
    }
    let revision = i64::try_from(
        input
            .expected_root_revision
            .checked_add(1)
            .ok_or("revision_conflict")?,
    )
    .map_err(|_| "revision_conflict")?;
    exact_owner(bridge, generation)?;
    if tx.execute("UPDATE local_assistant_project_create_roots SET enabled=0,root_revision=?2 WHERE connection_id=?1 AND root_revision=?3",
        params![input.connection_id,revision,input.expected_root_revision]).map_err(|_|"storage_failed")?!=1{return Err("revision_conflict")}
    let result = project(root(&tx, &input.connection_id)?.as_ref(), &grant, current);
    tx.commit().map_err(|_| "storage_failed")?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::super::super::{
        all_projects_scope, approve_pairing, request_pairing, store, update_grant_scope,
    };
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    #[test]
    fn root_pins_are_grant_revision_bound_and_never_renewed_by_reapproval() {
        let db = Connection::open_in_memory().unwrap();
        store::install_schema(&db).unwrap();
        schema(&db).unwrap();
        let bytes = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        let key = Ed25519KeyPair::from_pkcs8(bytes.as_ref()).unwrap();
        let pending = request_pairing(
            &db,
            &hex::encode(key.public_key().as_ref()),
            "root-request",
            10,
        )
        .unwrap();
        let connection = pending["connection_id"].as_str().unwrap();
        let fingerprint = pending["fingerprint"].as_str().unwrap();
        let legacy = all_projects_scope();
        approve_pairing(&db, connection, 1, "root-approve", fingerprint, &legacy, 11).unwrap();
        // Full control alone never grants project creation.
        assert_eq!(
            exact_grant(&db, 1, connection, 2, fingerprint, 12),
            Err("permission_denied")
        );
        let mut allowed = legacy;
        allowed.allow_project_create = true;
        update_grant_scope(&db, connection, 2, "root-grant", fingerprint, &allowed, 13).unwrap();
        let grant = exact_grant(&db, 1, connection, 3, fingerprint, 14).unwrap();
        assert!(exact_grant(&db, 1, connection, 2, fingerprint, 14).is_err());
        assert!(exact_grant(&db, 1, connection, 3, "other", 14).is_err());
        db.execute("INSERT INTO local_assistant_project_create_roots VALUES (?1,'root-first',1,?2,?3,?4,?5,'native-root',1)",params![connection,grant.revision,grant.expires_at_ms,fingerprint,r"C:\Projects"]).unwrap();
        pin_at_submit(&db, &grant, "direct", r"C:\Projects\Game", 14).unwrap();
        let original = pin(&db, connection, "direct").unwrap().unwrap();
        assert_eq!(original.root_id, "root-first");
        for path in [
            r"C:\Projects",
            r"C:\Projects\Game\nested",
            r"C:\Projects-old\Game",
            r"C:\projects\Game", // distinct sibling inside a case-sensitive directory
            r"C:\Projects\..\Game",
        ] {
            pin_at_submit(&db, &grant, path, path, 14).unwrap();
            assert!(pin(&db, connection, path).unwrap().is_none());
        }
        db.execute("UPDATE local_assistant_project_create_roots SET root_id='root-second',root_revision=2 WHERE connection_id=?1",[connection]).unwrap();
        assert_eq!(
            pin(&db, connection, "direct").unwrap(),
            Some(original.clone())
        );
        assert_ne!(root(&db, connection).unwrap().as_ref(), Some(&original));
        db.execute("UPDATE local_assistant_project_create_roots SET enabled=0,root_revision=3 WHERE connection_id=?1",[connection]).unwrap();
        assert!(project(root(&db, connection).unwrap().as_ref(), &grant, 14)["root"].is_null());
        assert_eq!(
            project(root(&db, connection).unwrap().as_ref(), &grant, 14)["root_revision"],
            3
        );
        pin_at_submit(&db, &grant, "after-revoke", r"C:\Projects\Game2", 14).unwrap();
        assert!(pin(&db, connection, "after-revoke").unwrap().is_none());
        update_grant_scope(
            &db,
            connection,
            3,
            "root-grant-v4",
            fingerprint,
            &allowed,
            15,
        )
        .unwrap();
        let revised = exact_grant(&db, 1, connection, 4, fingerprint, 16).unwrap();
        assert!(!matches_grant(&original, &revised, 16));
        assert_eq!(pin(&db, connection, "direct").unwrap(), Some(original));
    }
}
