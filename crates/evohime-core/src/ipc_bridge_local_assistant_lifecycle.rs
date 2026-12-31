//! Typed, idempotent project participation changes for the local assistant.
//! The caller owns both DB locks and validates the active signed grant before
//! entering this helper. No task launch, cancellation or permission mutation.

use evohime_local_storage::schema_driven_agent_configuration_store as configurations;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

const MAX_RECEIPTS_PER_GRANT: i64 = 64;
const MAX_RECEIPTS_TOTAL: i64 = 4096;

#[derive(Debug)]
struct Receipt {
    fingerprint: String,
    project_id: String,
    binding_digest: String,
    action: String,
    grant_revision: i64,
    expires_at_ms: i64,
    settings_revision: i64,
    observed_at_ms: i64,
}

fn receipt_result(operation_id: &str, receipt: &Receipt) -> Value {
    json!({
        "schema_version": 1,
        "operation_id": operation_id,
        "project_id": receipt.project_id,
        "action": receipt.action,
        "paused": receipt.action == "pause",
        "settings_revision": receipt.settings_revision,
        "observed_at_ms": receipt.observed_at_ms,
    })
}

fn lower_hex_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

// Mirrors the authoritative current snapshot, not an old receipt's historical
// state. Like the ordinary settings writer, failure of the legacy mirror
// cannot turn a committed canonical change into a reported failure.
fn mirror_current_settings(
    legacy: &Connection,
    schema: &[u8],
    snapshot: &[u8],
    revision: u64,
    now: i64,
) -> rusqlite::Result<()> {
    let scope = crate::hive_settings::HIVE_SETTINGS_SCOPE;
    let current = configurations::load(legacy, scope)?;
    let expected = current
        .as_ref()
        .map(|(_, _, revision)| *revision)
        .unwrap_or(0);
    if expected > revision {
        return Ok(());
    }
    if current
        .as_ref()
        .is_some_and(|(old_schema, old_snapshot, old_revision)| {
            *old_revision == revision
                && old_schema.as_slice() == schema
                && old_snapshot.as_slice() == snapshot
        })
    {
        return Ok(());
    }
    if !configurations::save(legacy, scope, schema, snapshot, revision, now, expected)? {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    Ok(())
}

/// Applies the single approved pause/resume intent and its replay receipt in the
/// same authoritative settings transaction. An exact replay returns the prior
/// acknowledgement, never overwriting later local owner or assistant changes.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_hive_lifecycle(
    settings_db: &Connection,
    legacy_db: &Connection,
    connection_id: &str,
    fingerprint: &str,
    project_id: &str,
    binding_digest: &str,
    operation_id: &str,
    action: &str,
    grant_revision: u64,
    grant_expires_at_ms: i64,
    now: i64,
) -> Result<Value, &'static str> {
    let paused = match action {
        "pause" => true,
        "resume" => false,
        _ => return Err("invalid_request"),
    };
    let grant_revision = i64::try_from(grant_revision).map_err(|_| "invalid_request")?;
    if !super::valid_id(connection_id)
        || !super::valid_proposal_id(operation_id)
        || !lower_hex_digest(fingerprint)
        || !lower_hex_digest(binding_digest)
        || grant_revision <= 0
        || now < 0
        || grant_expires_at_ms <= now
    {
        return Err("invalid_request");
    }
    let scope = crate::hive_settings::HIVE_SETTINGS_SCOPE;
    let tx = settings_db
        .unchecked_transaction()
        .map_err(|_| "storage_failed")?;
    let (schema, snapshot, revision) = configurations::load(&tx, scope)
        .map_err(|_| "storage_failed")?
        .ok_or("project_not_available")?;
    let mut settings =
        crate::hive_settings::HiveSettings::from_json(&snapshot).map_err(|_| "storage_failed")?;
    // Re-read and canonicalize the exact registered project under the same DB
    // transaction; never use caller-supplied paths or silently match by name.
    let current_scope = super::project_scope(&settings, project_id, false)?;
    if current_scope.binding_digest != binding_digest {
        return Err("project_binding_changed");
    }
    tx.execute(
        "DELETE FROM local_assistant_hive_lifecycle_receipts WHERE expires_at_ms <= ?1",
        [now],
    )
    .map_err(|_| "storage_failed")?;
    let existing = tx.query_row(
        "SELECT fingerprint, project_id, binding_digest, action, grant_revision, expires_at_ms, settings_revision, observed_at_ms
         FROM local_assistant_hive_lifecycle_receipts WHERE connection_id=?1 AND operation_id=?2",
        params![connection_id, operation_id],
        |row| Ok(Receipt {
            fingerprint: row.get(0)?, project_id: row.get(1)?,
            binding_digest: row.get(2)?, action: row.get(3)?,
            grant_revision: row.get(4)?, expires_at_ms: row.get(5)?,
            settings_revision: row.get(6)?, observed_at_ms: row.get(7)?,
        }),
    ).optional().map_err(|_| "storage_failed")?;
    let (receipt, mirror_schema, mirror_snapshot, mirror_revision) = if let Some(receipt) = existing
    {
        if receipt.fingerprint != fingerprint
            || receipt.project_id != project_id
            || receipt.binding_digest != binding_digest
            || receipt.action != action
            || receipt.grant_revision != grant_revision
            || receipt.expires_at_ms != grant_expires_at_ms
        {
            return Err("operation_id_conflict");
        }
        (receipt, schema, snapshot, revision)
    } else {
        let count: i64 = tx.query_row(
            "SELECT count(*) FROM local_assistant_hive_lifecycle_receipts WHERE connection_id=?1",
            [connection_id], |row| row.get(0),
        ).map_err(|_| "storage_failed")?;
        let total: i64 = tx
            .query_row(
                "SELECT count(*) FROM local_assistant_hive_lifecycle_receipts",
                [],
                |row| row.get(0),
            )
            .map_err(|_| "storage_failed")?;
        if count >= MAX_RECEIPTS_PER_GRANT || total >= MAX_RECEIPTS_TOTAL {
            return Err("operation_capacity");
        }
        let (schema, snapshot, revision) = if settings.is_project_paused(project_id) == paused {
            (schema, snapshot, revision)
        } else {
            settings
                .set_project_paused(project_id, paused)
                .map_err(|_| "project_not_available")?;
            settings.validate().map_err(|_| "invalid_settings")?;
            let next = revision
                .checked_add(1)
                .filter(|value| *value <= i64::MAX as u64)
                .ok_or("revision_conflict")?;
            let schema = crate::hive_settings::HiveSettings::schema_json();
            let snapshot = settings.to_json().map_err(|_| "storage_failed")?;
            if !configurations::save(&tx, scope, &schema, &snapshot, next, now, revision)
                .map_err(|_| "storage_failed")?
            {
                return Err("revision_conflict");
            }
            (schema, snapshot, next)
        };
        let settings_revision = i64::try_from(revision).map_err(|_| "revision_conflict")?;
        let receipt = Receipt {
            fingerprint: fingerprint.to_owned(),
            project_id: project_id.to_owned(),
            binding_digest: binding_digest.to_owned(),
            action: action.to_owned(),
            grant_revision,
            expires_at_ms: grant_expires_at_ms,
            settings_revision,
            observed_at_ms: now,
        };
        tx.execute(
            "INSERT INTO local_assistant_hive_lifecycle_receipts
             (connection_id, operation_id, fingerprint, project_id, binding_digest, action,
              grant_revision, expires_at_ms, settings_revision, observed_at_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                connection_id,
                operation_id,
                fingerprint,
                project_id,
                binding_digest,
                action,
                grant_revision,
                grant_expires_at_ms,
                settings_revision,
                now
            ],
        )
        .map_err(|_| "storage_failed")?;
        (receipt, schema, snapshot, revision)
    };
    tx.commit().map_err(|_| "storage_failed")?;
    if mirror_current_settings(
        legacy_db,
        &mirror_schema,
        &mirror_snapshot,
        mirror_revision,
        now,
    )
    .is_err()
    {
        tracing::warn!("local assistant lifecycle settings committed; legacy mirror unavailable");
    }
    Ok(receipt_result(operation_id, &receipt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hive_settings::{HiveSettings, HIVE_SETTINGS_SCOPE};
    use evohime_local_storage::settings_database::SettingsDatabase;

    const CONN: &str = "local-assistant-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const PAUSE_ID: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    const RESUME_ID: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";

    fn read_settings(db: &Connection) -> (HiveSettings, u64) {
        let (_, snapshot, rev) = configurations::load(db, HIVE_SETTINGS_SCOPE)
            .unwrap()
            .unwrap();
        (HiveSettings::from_json(&snapshot).unwrap(), rev)
    }

    #[test]
    fn exact_replay_after_restart_does_not_override_newer_resume_or_grant() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("settings.db");
        let project_path = dir.path().join("project");
        std::fs::create_dir(&project_path).unwrap();
        let mut settings = HiveSettings::default();
        let project_id = settings
            .register_project(
                &project_path.to_string_lossy(),
                Some("test"),
                Default::default(),
            )
            .unwrap()
            .project_id
            .clone();
        let digest = super::super::project_scope(&settings, &project_id, false)
            .unwrap()
            .binding_digest;
        let fingerprint = "a".repeat(64);
        let legacy = Connection::open_in_memory().unwrap();
        configurations::install_schema(&legacy).unwrap();
        let db = SettingsDatabase::open(&db_path).unwrap();
        assert!(configurations::save(
            db.connection(),
            HIVE_SETTINGS_SCOPE,
            &HiveSettings::schema_json(),
            &settings.to_json().unwrap(),
            1,
            1,
            0
        )
        .unwrap());

        let act = |db: &Connection, id, action, rev, expiry, now| {
            apply_hive_lifecycle(
                db,
                &legacy,
                CONN,
                &fingerprint,
                &project_id,
                &digest,
                id,
                action,
                rev,
                expiry,
                now,
            )
        };
        let paused = act(db.connection(), PAUSE_ID, "pause", 2, 1000, 10).unwrap();
        assert_eq!(paused["paused"], true);
        assert_eq!(read_settings(db.connection()).1, 2);
        assert!(read_settings(db.connection())
            .0
            .is_project_paused(&project_id));
        let resumed = act(db.connection(), RESUME_ID, "resume", 2, 1000, 20).unwrap();
        assert_eq!(resumed["paused"], false);
        assert_eq!(read_settings(db.connection()).1, 3);
        assert!(
            !read_settings(db.connection())
                .0
                .projects()
                .iter()
                .find(|project| project.project_id == project_id)
                .unwrap()
                .permissions
                .allow_autonomous_pulse
        );
        drop(db);
        let db = SettingsDatabase::open(&db_path).unwrap();
        assert_eq!(
            act(db.connection(), PAUSE_ID, "pause", 2, 1000, 30).unwrap(),
            paused
        );
        assert!(!read_settings(db.connection())
            .0
            .is_project_paused(&project_id));
        assert!(
            !read_settings(db.connection())
                .0
                .projects()
                .iter()
                .find(|project| project.project_id == project_id)
                .unwrap()
                .permissions
                .allow_autonomous_pulse
        );
        assert_eq!(read_settings(db.connection()).1, 3);
        assert_eq!(read_settings(&legacy).1, 3);
        assert_eq!(
            act(db.connection(), PAUSE_ID, "resume", 2, 1000, 31),
            Err("operation_id_conflict")
        );
        assert_eq!(
            act(db.connection(), PAUSE_ID, "pause", 3, 1000, 32),
            Err("operation_id_conflict")
        );
        assert_eq!(
            act(db.connection(), PAUSE_ID, "pause", 2, 1000, 1000),
            Err("invalid_request")
        );

        // A failed receipt insert must roll back a real settings change, not
        // leave an unacknowledged pause that could later be repeated.
        db.connection().execute_batch(
            "CREATE TRIGGER reject_lifecycle_receipt BEFORE INSERT ON local_assistant_hive_lifecycle_receipts
             BEGIN SELECT RAISE(ABORT, 'fixture insert failed'); END;"
        ).unwrap();
        assert_eq!(
            act(
                db.connection(),
                "dddddddd-dddd-4ddd-8ddd-dddddddddddd",
                "pause",
                2,
                1000,
                33
            ),
            Err("storage_failed")
        );
        assert_eq!(read_settings(db.connection()).1, 3);
        assert!(!read_settings(db.connection())
            .0
            .is_project_paused(&project_id));
        db.connection()
            .execute_batch("DROP TRIGGER reject_lifecycle_receipt;")
            .unwrap();

        let mut changed = read_settings(db.connection()).0;
        let new_path = dir.path().join("other");
        std::fs::create_dir(&new_path).unwrap();
        changed
            .update_project(&project_id, Some(&new_path.to_string_lossy()), None, None)
            .unwrap();
        assert!(configurations::save(
            db.connection(),
            HIVE_SETTINGS_SCOPE,
            &HiveSettings::schema_json(),
            &changed.to_json().unwrap(),
            4,
            33,
            3
        )
        .unwrap());
        assert_eq!(
            act(db.connection(), PAUSE_ID, "pause", 2, 1000, 34),
            Err("project_binding_changed")
        );
        assert!(!read_settings(db.connection())
            .0
            .is_project_paused(&project_id));
    }
}
