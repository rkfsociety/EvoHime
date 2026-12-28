//! Durable, owner-Shell-mediated update observation/check requests.
//! No path, URL, command, installer argument, or apply action is accepted.
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const MAX_PER_GRANT: i64 = 32;
const MAX_GLOBAL: i64 = 2048;
const CLAIM_TTL_MS: i64 = 5 * 60 * 1000;
const QUEUE_TTL_MS: i64 = 60 * 1000;

#[derive(Debug)]
struct Operation {
    connection_id: String,
    operation_id: String,
    fingerprint: String,
    grant_revision: i64,
    expires_at_ms: i64,
    action: String,
    state: String,
    created: i64,
    updated: i64,
    shell_client_id: Option<String>,
    result: Option<Vec<u8>>,
}

const SELECT: &str = "SELECT connection_id,operation_id,fingerprint,grant_revision,expires_at_ms,action,state,created_at_ms,updated_at_ms,shell_client_id,result_json FROM local_assistant_update_operations";

fn decode(row: &rusqlite::Row<'_>) -> rusqlite::Result<Operation> {
    Ok(Operation {
        connection_id: row.get(0)?,
        operation_id: row.get(1)?,
        fingerprint: row.get(2)?,
        grant_revision: row.get(3)?,
        expires_at_ms: row.get(4)?,
        action: row.get(5)?,
        state: row.get(6)?,
        created: row.get(7)?,
        updated: row.get(8)?,
        shell_client_id: row.get(9)?,
        result: row.get(10)?,
    })
}

fn load(
    db: &Connection,
    connection: &str,
    operation: &str,
) -> Result<Option<Operation>, &'static str> {
    db.query_row(
        &format!("{SELECT} WHERE connection_id=?1 AND operation_id=?2"),
        params![connection, operation],
        decode,
    )
    .optional()
    .map_err(|_| "storage_failed")
}

fn project(row: &Operation) -> Result<Value, &'static str> {
    let result: Option<UpdateSnapshot> = row
        .result
        .as_deref()
        .map(serde_json::from_slice)
        .transpose()
        .map_err(|_| "storage_failed")?;
    Ok(
        json!({"schema_version":1,"operation_id":row.operation_id,"action":row.action,
        "state":row.state,"created_at_ms":row.created,"updated_at_ms":row.updated,"result":result}),
    )
}

fn prune(db: &Connection, now: i64) -> Result<(), &'static str> {
    // Unknown claimed work is never replayed, even after an application crash.
    db.execute(
        "UPDATE local_assistant_update_operations SET state='unknown',updated_at_ms=?1
        WHERE state='running' AND (updated_at_ms<=?2 OR expires_at_ms<=?1)",
        params![now, now.saturating_sub(CLAIM_TTL_MS)],
    )
    .map_err(|_| "storage_failed")?;
    db.execute(
        "UPDATE local_assistant_update_operations SET state='failed',updated_at_ms=?1
        WHERE state='queued' AND (created_at_ms<=?2 OR expires_at_ms<=?1)",
        params![now, now.saturating_sub(QUEUE_TTL_MS)],
    )
    .map_err(|_| "storage_failed")?;
    db.execute(
        "DELETE FROM local_assistant_update_operations WHERE expires_at_ms<=?1",
        [now],
    )
    .map_err(|_| "storage_failed")?;
    Ok(())
}

pub(super) fn submit_or_inspect(
    db: &Connection,
    record: &super::channel::ChannelConnection,
    operation: &str,
    action: Option<&str>,
    now: i64,
) -> Result<Value, &'static str> {
    if !super::valid_proposal_id(operation)
        || action.is_some_and(|a| !matches!(a, "status" | "check"))
    {
        return Err("invalid_request");
    }
    let fingerprint = super::public_fingerprint(&record.external_identity)?;
    let revision = i64::try_from(record.revision).map_err(|_| "revision_conflict")?;
    let tx = db.unchecked_transaction().map_err(|_| "storage_failed")?;
    prune(&tx, now)?;
    let row = if let Some(row) = load(&tx, &record.connection_id, operation)? {
        if row.fingerprint != fingerprint
            || row.grant_revision != revision
            || row.expires_at_ms != record.expires_at_ms
            || action.is_some_and(|a| a != row.action)
        {
            return Err("operation_id_conflict");
        }
        row
    } else {
        let action = action.ok_or("operation_not_available")?;
        let count: i64 = tx
            .query_row(
                "SELECT count(*) FROM local_assistant_update_operations WHERE connection_id=?1",
                [&record.connection_id],
                |r| r.get(0),
            )
            .map_err(|_| "storage_failed")?;
        let total: i64 = tx
            .query_row(
                "SELECT count(*) FROM local_assistant_update_operations",
                [],
                |r| r.get(0),
            )
            .map_err(|_| "storage_failed")?;
        if count >= MAX_PER_GRANT || total >= MAX_GLOBAL {
            return Err("operation_capacity");
        }
        let pending:i64=tx.query_row("SELECT count(*) FROM local_assistant_update_operations WHERE connection_id=?1 AND state IN ('queued','running')",
            [&record.connection_id],|r|r.get(0)).map_err(|_| "storage_failed")?;
        if pending > 0 {
            return Err("operation_busy");
        }
        tx.execute("INSERT INTO local_assistant_update_operations
            (connection_id,operation_id,fingerprint,grant_revision,expires_at_ms,action,state,created_at_ms,updated_at_ms)
            VALUES (?1,?2,?3,?4,?5,?6,'queued',?7,?7)",
            params![record.connection_id,operation,fingerprint,revision,record.expires_at_ms,action,now])
            .map_err(|_| "storage_failed")?;
        load(&tx, &record.connection_id, operation)?.ok_or("storage_failed")?
    };
    let value = project(&row)?;
    tx.commit().map_err(|_| "storage_failed")?;
    Ok(value)
}

fn still_authorized(grants: &Connection, row: &Operation, now: i64) -> bool {
    super::load_active_connection(grants, &row.connection_id, now)
        .ok()
        .is_some_and(|record| {
            i64::try_from(record.revision).ok() == Some(row.grant_revision)
                && record.expires_at_ms == row.expires_at_ms
                && super::public_fingerprint(&record.external_identity)
                    .ok()
                    .as_deref()
                    == Some(row.fingerprint.as_str())
                && super::active_scope(&record, now).ok().is_some_and(|scope| {
                    scope.scope_kind.has_all_projects() && scope.allow_app_updates
                })
        })
}

/// The verified owner Shell claims at most one command. A prior claim is never
/// recycled for another Shell. No effect is implied by marking it running.
pub(super) fn claim(
    db: &Connection,
    grants: &Connection,
    shell_client_id: &str,
    now: i64,
) -> Result<Value, &'static str> {
    // The main process polls while connected. Avoid even a write transaction
    // on the overwhelmingly common idle path with no executable request.
    let pending: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_assistant_update_operations WHERE state IN ('queued','running'))",
        [], |row| row.get(0),
    ).map_err(|_| "storage_failed")?;
    if !pending {
        return Ok(json!({"owner_update_control":true,"command":null}));
    }
    let tx = db.unchecked_transaction().map_err(|_| "storage_failed")?;
    prune(&tx, now)?;
    let busy: i64 = tx
        .query_row(
            "SELECT count(*) FROM local_assistant_update_operations WHERE state='running'",
            [],
            |r| r.get(0),
        )
        .map_err(|_| "storage_failed")?;
    let mut command = None;
    if busy == 0 {
        let candidates = {
            let mut statement = tx
                .prepare(&format!(
                    "{SELECT} WHERE state='queued' ORDER BY created_at_ms,operation_id LIMIT 64"
                ))
                .map_err(|_| "storage_failed")?;
            let rows = statement
                .query_map([], decode)
                .map_err(|_| "storage_failed")?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|_| "storage_failed")?
        };
        for row in candidates {
            if !still_authorized(grants, &row, now) {
                tx.execute(
                    "UPDATE local_assistant_update_operations SET state='failed',updated_at_ms=?1
                    WHERE connection_id=?2 AND operation_id=?3 AND state='queued'",
                    params![now, row.connection_id, row.operation_id],
                )
                .map_err(|_| "storage_failed")?;
                continue;
            }
            if tx.execute("UPDATE local_assistant_update_operations SET state='running',updated_at_ms=?1,shell_client_id=?2
                WHERE connection_id=?3 AND operation_id=?4 AND state='queued'",
                params![now,shell_client_id,row.connection_id,row.operation_id]).map_err(|_| "storage_failed")? != 1 {
                return Err("operation_conflict");
            }
            command = Some(
                json!({"connection_id":row.connection_id,"operation_id":row.operation_id,
                "grant_revision":row.grant_revision,"action":row.action,"claim_expires_at_ms":now.saturating_add(CLAIM_TTL_MS).min(row.expires_at_ms)}),
            );
            break;
        }
    }
    tx.commit().map_err(|_| "storage_failed")?;
    Ok(json!({"owner_update_control":true,"command":command}))
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ModuleVersion {
    module: String,
    version: String,
}
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct UpdateSnapshot {
    phase: String,
    installed_modules: Vec<ModuleVersion>,
    available_modules: Vec<ModuleVersion>,
    restart_required: bool,
    observed_at_ms: i64,
    check_outcome: String,
}
impl UpdateSnapshot {
    fn valid(&self, action: &str, now: i64, claimed_at: i64) -> bool {
        fn modules_valid(modules: &[ModuleVersion]) -> bool {
            let mut seen = std::collections::BTreeSet::new();
            modules.len() <= 64
                && modules.iter().all(|m| {
                    !m.module.is_empty()
                        && m.module.len() <= 48
                        && m.module
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                        && seen.insert(&m.module)
                        && m.version.len() <= 32
                        && m.version.split('.').count() == 3
                        && m.version.split('.').all(|part| {
                            !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())
                        })
                })
        }
        matches!(
            self.phase.as_str(),
            "disabled"
                | "idle"
                | "checking"
                | "up-to-date"
                | "available"
                | "preparing"
                | "ready"
                | "applying"
                | "failed"
        ) && modules_valid(&self.installed_modules)
            && modules_valid(&self.available_modules)
            && self.observed_at_ms >= claimed_at
            && self.observed_at_ms <= now.saturating_add(5000)
            && match action {
                "status" => self.check_outcome == "not_requested",
                "check" => matches!(
                    self.check_outcome.as_str(),
                    "observed" | "busy" | "unavailable"
                ),
                _ => false,
            }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Acknowledge {
    connection_id: String,
    operation_id: String,
    grant_revision: i64,
    result: UpdateSnapshot,
}
pub(super) fn acknowledge(
    db: &Connection,
    grants: &Connection,
    shell_client_id: &str,
    ack: Acknowledge,
    now: i64,
) -> Result<Value, &'static str> {
    let tx = db.unchecked_transaction().map_err(|_| "storage_failed")?;
    prune(&tx, now)?;
    let row = load(&tx, &ack.connection_id, &ack.operation_id)?.ok_or("operation_not_available")?;
    let bytes = serde_json::to_vec(&ack.result).map_err(|_| "invalid_request")?;
    if row.grant_revision != ack.grant_revision
        || row.shell_client_id.as_deref() != Some(shell_client_id)
        || !still_authorized(grants, &row, now)
    {
        return Err("operation_conflict");
    }
    if matches!(row.state.as_str(), "completed" | "failed") && row.result.as_ref() == Some(&bytes) {
        return Ok(json!({"owner_update_control":true,"acknowledged":true}));
    }
    if row.state != "running" || !ack.result.valid(&row.action, now, row.updated) {
        return Err("operation_conflict");
    }
    let state = if ack.result.phase == "failed" || ack.result.check_outcome == "unavailable" {
        "failed"
    } else {
        "completed"
    };
    if tx
        .execute(
            "UPDATE local_assistant_update_operations SET state=?1,updated_at_ms=?2,result_json=?3
        WHERE connection_id=?4 AND operation_id=?5 AND state='running'",
            params![state, now, bytes, ack.connection_id, ack.operation_id],
        )
        .map_err(|_| "storage_failed")?
        != 1
    {
        return Err("operation_conflict");
    }
    tx.commit().map_err(|_| "storage_failed")?;
    Ok(json!({"owner_update_control":true,"acknowledged":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_local_storage::settings_database::SettingsDatabase;

    const FIRST: &str = "11111111-1111-4111-8111-111111111111";
    const SECOND: &str = "22222222-2222-4222-8222-222222222222";
    const THIRD: &str = "33333333-3333-4333-8333-333333333333";

    #[test]
    fn owner_claim_is_bound_and_unknown_is_not_replayed_after_restart() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("settings.db");
        let db = SettingsDatabase::open(&db_path).unwrap();
        let grants = Connection::open_in_memory().unwrap();
        super::super::store::install_schema(&grants).unwrap();
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        let key = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let pending = super::super::request_pairing(
            &grants,
            &hex::encode(key.public_key().as_ref()),
            &uuid::Uuid::new_v4().to_string(),
            1,
        )
        .unwrap();
        let id = pending["connection_id"].as_str().unwrap();
        let fingerprint = pending["fingerprint"].as_str().unwrap();
        let mut scope = super::super::all_projects_scope();
        scope.allow_app_updates = true;
        super::super::approve_pairing(
            &grants,
            id,
            1,
            &uuid::Uuid::new_v4().to_string(),
            fingerprint,
            &scope,
            2,
        )
        .unwrap();
        let record = super::super::load_active_connection(&grants, id, 3).unwrap();
        assert_eq!(
            submit_or_inspect(db.connection(), &record, FIRST, Some("check"), 3).unwrap()["state"],
            "queued"
        );
        assert_eq!(
            submit_or_inspect(db.connection(), &record, FIRST, Some("status"), 4),
            Err("operation_id_conflict")
        );
        assert_eq!(
            submit_or_inspect(db.connection(), &record, SECOND, Some("check"), 4),
            Err("operation_busy")
        );
        let claimed = claim(db.connection(), &grants, "owner-one", 5).unwrap();
        assert_eq!(claimed["command"]["operation_id"], FIRST);
        assert!(claim(db.connection(), &grants, "owner-two", 6).unwrap()["command"].is_null());
        let ack = || {
            serde_json::from_value::<Acknowledge>(json!({
            "connection_id":id,"operation_id":FIRST,"grant_revision":record.revision,
            "result":{"phase":"available","installed_modules":[{"module":"core","version":"0.0.999"}],
                "available_modules":[],"restart_required":false,"observed_at_ms":7,"check_outcome":"observed"}
        })).unwrap()
        };
        assert_eq!(
            acknowledge(db.connection(), &grants, "owner-two", ack(), 7),
            Err("operation_conflict")
        );
        assert!(acknowledge(db.connection(), &grants, "owner-one", ack(), 7).is_ok());
        assert_eq!(
            submit_or_inspect(db.connection(), &record, FIRST, None, 8).unwrap()["state"],
            "completed"
        );
        assert_eq!(
            submit_or_inspect(db.connection(), &record, FIRST, Some("check"), 9).unwrap()["state"],
            "completed"
        );
        assert_eq!(
            submit_or_inspect(db.connection(), &record, SECOND, Some("status"), 10).unwrap()
                ["state"],
            "queued"
        );
        claim(db.connection(), &grants, "owner-one", 11).unwrap();
        drop(db);
        let db = SettingsDatabase::open(&db_path).unwrap();
        let after = 12 + CLAIM_TTL_MS;
        assert!(claim(db.connection(), &grants, "owner-two", after).unwrap()["command"].is_null());
        assert_eq!(
            submit_or_inspect(db.connection(), &record, SECOND, Some("status"), after).unwrap()
                ["state"],
            "unknown"
        );
        assert_eq!(
            submit_or_inspect(db.connection(), &record, THIRD, Some("check"), after).unwrap()
                ["state"],
            "queued"
        );
        super::super::revoke_grant(
            &grants,
            id,
            record.revision,
            &uuid::Uuid::new_v4().to_string(),
            after + 1,
        )
        .unwrap();
        assert!(
            claim(db.connection(), &grants, "owner-two", after + 2).unwrap()["command"].is_null()
        );
    }
}
