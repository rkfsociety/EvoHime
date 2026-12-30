//! Signed global Hive autonomy changes with durable idempotent owner receipts.
use evohime_local_storage::schema_driven_agent_configuration_store as configurations;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

const MAX_PER_GRANT: i64 = 64;
const MAX_GLOBAL: i64 = 4096;

#[derive(Debug)]
struct Receipt {
    fingerprint: String,
    action: String,
    grant_revision: i64,
    expires_at_ms: i64,
    expected_revision: i64,
    settings_revision: i64,
    observed_at_ms: i64,
}

fn ensure_schema(db: &Connection) -> Result<(), &'static str> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS local_assistant_hive_autonomy_receipts (
            connection_id TEXT NOT NULL,
            operation_id TEXT NOT NULL,
            fingerprint TEXT NOT NULL,
            action TEXT NOT NULL CHECK(action IN ('run','drain','stop')),
            grant_revision INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            expected_revision INTEGER NOT NULL,
            settings_revision INTEGER NOT NULL,
            observed_at_ms INTEGER NOT NULL,
            PRIMARY KEY(connection_id, operation_id)
        );",
    )
    .map_err(|_| "storage_failed")
}

fn receipt_json(operation_id: &str, receipt: &Receipt, replayed: bool) -> Value {
    json!({
        "schema_version": 1,
        "operation_id": operation_id,
        "action": receipt.action,
        "state": "applied",
        "expected_settings_revision": receipt.expected_revision,
        "settings_revision": receipt.settings_revision,
        "observed_at_ms": receipt.observed_at_ms,
        "replayed": replayed
    })
}

fn mirror(legacy: &Connection, schema: &[u8], snapshot: &[u8], revision: u64, now: i64) {
    let scope = crate::hive_settings::HIVE_SETTINGS_SCOPE;
    let result = (|| -> rusqlite::Result<()> {
        let current = configurations::load(legacy, scope)?;
        let expected = current.as_ref().map_or(0, |(_, _, version)| *version);
        if expected > revision {
            return Ok(());
        }
        if !configurations::save(legacy, scope, schema, snapshot, revision, now, expected)? {
            return Err(rusqlite::Error::QueryReturnedNoRows);
        }
        Ok(())
    })();
    if result.is_err() {
        tracing::warn!("local assistant global autonomy committed; legacy mirror unavailable");
    }
}

/// Applies or replays one globally scoped, signed owner autonomy operation.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply(
    settings_db: &Connection,
    legacy_db: &Connection,
    connection_id: &str,
    fingerprint: &str,
    operation_id: &str,
    action: &str,
    grant_revision: u64,
    grant_expires_at_ms: i64,
    expected_settings_revision: u64,
    now: i64,
) -> Result<Value, &'static str> {
    if !matches!(action, "run" | "drain" | "stop")
        || !super::valid_id(connection_id)
        || !super::valid_proposal_id(operation_id)
        || fingerprint.len() != 64
        || !fingerprint
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || now < 0
        || grant_expires_at_ms <= now
    {
        return Err("invalid_request");
    }
    let grant_revision = i64::try_from(grant_revision).map_err(|_| "invalid_request")?;
    let expected = i64::try_from(expected_settings_revision).map_err(|_| "revision_conflict")?;
    if grant_revision <= 0 {
        return Err("invalid_request");
    }
    let tx = settings_db
        .unchecked_transaction()
        .map_err(|_| "storage_failed")?;
    ensure_schema(&tx)?;
    tx.execute(
        "DELETE FROM local_assistant_hive_autonomy_receipts WHERE expires_at_ms<=?1",
        [now],
    )
    .map_err(|_| "storage_failed")?;
    let existing = tx.query_row(
        "SELECT fingerprint,action,grant_revision,expires_at_ms,expected_revision,settings_revision,observed_at_ms
         FROM local_assistant_hive_autonomy_receipts WHERE connection_id=?1 AND operation_id=?2",
        params![connection_id, operation_id],
        |row| Ok(Receipt {
            fingerprint: row.get(0)?, action: row.get(1)?, grant_revision: row.get(2)?,
            expires_at_ms: row.get(3)?, expected_revision: row.get(4)?,
            settings_revision: row.get(5)?, observed_at_ms: row.get(6)?,
        }),
    ).optional().map_err(|_| "storage_failed")?;
    if let Some(receipt) = existing {
        if receipt.fingerprint != fingerprint
            || receipt.action != action
            || receipt.grant_revision != grant_revision
            || receipt.expires_at_ms != grant_expires_at_ms
            || receipt.expected_revision != expected
        {
            return Err("operation_id_conflict");
        }
        let value = receipt_json(operation_id, &receipt, true);
        tx.commit().map_err(|_| "storage_failed")?;
        return Ok(value);
    }
    let per_grant: i64 = tx
        .query_row(
            "SELECT count(*) FROM local_assistant_hive_autonomy_receipts WHERE connection_id=?1",
            [connection_id],
            |row| row.get(0),
        )
        .map_err(|_| "storage_failed")?;
    let total: i64 = tx
        .query_row(
            "SELECT count(*) FROM local_assistant_hive_autonomy_receipts",
            [],
            |row| row.get(0),
        )
        .map_err(|_| "storage_failed")?;
    if per_grant >= MAX_PER_GRANT || total >= MAX_GLOBAL {
        return Err("operation_capacity");
    }
    let stored = configurations::load(&tx, crate::hive_settings::HIVE_SETTINGS_SCOPE)
        .map_err(|_| "storage_failed")?;
    let (snapshot, revision) = match stored {
        Some((_, snapshot, revision)) => (snapshot, revision),
        None => (
            crate::hive_settings::HiveSettings::default()
                .to_json()
                .map_err(|_| "storage_failed")?,
            0,
        ),
    };
    if revision != expected as u64 {
        return Err("revision_conflict");
    }
    // There is no durable commit/push/CI delivery snapshot or epoch in this
    // owner that can prove a global drain is idle. Check the current settings
    // revision first, then refuse stop until independent evidence exists.
    if action == "stop" {
        return Err("hive_autonomy_idle_unverified");
    }
    let mut settings =
        crate::hive_settings::HiveSettings::from_json(&snapshot).map_err(|_| "storage_failed")?;
    let mode = match action {
        "run" => crate::hive_settings::HiveAutonomyMode::Run,
        "drain" => crate::hive_settings::HiveAutonomyMode::Drain,
        "stop" => crate::hive_settings::HiveAutonomyMode::Stop,
        _ => return Err("invalid_request"),
    };
    if !settings.apply_autonomy_mode(mode) {
        return Err("hive_autonomy_drain_requires_enabled");
    }
    settings.validate().map_err(|_| "invalid_settings")?;
    let new_revision = revision
        .checked_add(1)
        .filter(|v| *v <= i64::MAX as u64)
        .ok_or("revision_conflict")?;
    let schema = crate::hive_settings::HiveSettings::schema_json();
    let snapshot = settings.to_json().map_err(|_| "storage_failed")?;
    if !configurations::save(
        &tx,
        crate::hive_settings::HIVE_SETTINGS_SCOPE,
        &schema,
        &snapshot,
        new_revision,
        now,
        revision,
    )
    .map_err(|_| "storage_failed")?
    {
        return Err("revision_conflict");
    }
    let receipt = Receipt {
        fingerprint: fingerprint.to_owned(),
        action: action.to_owned(),
        grant_revision,
        expires_at_ms: grant_expires_at_ms,
        expected_revision: expected,
        settings_revision: new_revision as i64,
        observed_at_ms: now,
    };
    tx.execute(
        "INSERT INTO local_assistant_hive_autonomy_receipts
         (connection_id,operation_id,fingerprint,action,grant_revision,expires_at_ms,expected_revision,settings_revision,observed_at_ms)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![connection_id, operation_id, fingerprint, action, grant_revision, grant_expires_at_ms, expected, new_revision as i64, now],
    ).map_err(|_| "storage_failed")?;
    let result = receipt_json(operation_id, &receipt, false);
    tx.commit().map_err(|_| "storage_failed")?;
    mirror(legacy_db, &schema, &snapshot, new_revision, now);
    Ok(result)
}

/// Reads current global autonomy settings from their durable settings owner.
pub(super) fn status(db: &Connection) -> Result<Value, &'static str> {
    let stored = configurations::load(db, crate::hive_settings::HIVE_SETTINGS_SCOPE)
        .map_err(|_| "storage_failed")?;
    let (settings, revision) = match stored {
        Some((_, snapshot, revision)) => (
            crate::hive_settings::HiveSettings::from_json(&snapshot)
                .map_err(|_| "storage_failed")?,
            revision,
        ),
        None => (crate::hive_settings::HiveSettings::default(), 0),
    };
    let mode = if !settings.proactive_evolution_enabled {
        "stop"
    } else if settings.autonomous_admission_paused {
        "drain"
    } else {
        "run"
    };
    Ok(json!({
        "schema_version": 1,
        "mode": mode,
        "settings_revision": revision,
        "autonomous_admission_enabled": settings.can_admit_autonomous_cycle(),
        "proactive_evolution_enabled": settings.proactive_evolution_enabled,
        "autonomous_admission_paused": settings.autonomous_admission_paused
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_local_storage::settings_database::SettingsDatabase;

    const CONNECTION: &str = "local-assistant-11111111-1111-4111-8111-111111111111";
    const FINGERPRINT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    #[test]
    fn global_modes_are_revision_guarded_idempotent_and_durable() {
        let temp = tempfile::tempdir().expect("tempdir");
        let settings_path = temp.path().join("settings.db");
        let settings = SettingsDatabase::open(&settings_path).expect("settings db");
        let legacy = Connection::open_in_memory().expect("legacy db");
        configurations::install_schema(&legacy).expect("legacy schema");
        assert_eq!(
            apply(
                settings.connection(),
                &legacy,
                CONNECTION,
                FINGERPRINT,
                "55555555-5555-4555-8555-555555555555",
                "drain",
                1,
                100_000,
                0,
                9
            ),
            Err("hive_autonomy_drain_requires_enabled")
        );

        let first = apply(
            settings.connection(),
            &legacy,
            CONNECTION,
            FINGERPRINT,
            "11111111-1111-4111-8111-111111111111",
            "run",
            1,
            100_000,
            0,
            10,
        )
        .expect("run");
        assert_eq!(first["settings_revision"], 1);
        drop(settings);
        let settings = SettingsDatabase::open(&settings_path).expect("reopened settings db");
        let replay = apply(
            settings.connection(),
            &legacy,
            CONNECTION,
            FINGERPRINT,
            "11111111-1111-4111-8111-111111111111",
            "run",
            1,
            100_000,
            0,
            11,
        )
        .expect("replay");
        assert_eq!(replay["replayed"], true);
        assert_eq!(
            apply(
                settings.connection(),
                &legacy,
                CONNECTION,
                FINGERPRINT,
                "11111111-1111-4111-8111-111111111111",
                "stop",
                1,
                100_000,
                0,
                11
            ),
            Err("operation_id_conflict")
        );
        assert_eq!(
            status(settings.connection()).expect("status")["settings_revision"],
            1
        );

        let drain = apply(
            settings.connection(),
            &legacy,
            CONNECTION,
            FINGERPRINT,
            "22222222-2222-4222-8222-222222222222",
            "drain",
            1,
            100_000,
            1,
            12,
        )
        .expect("drain");
        assert_eq!(drain["settings_revision"], 2);
        let observed = status(settings.connection()).expect("status");
        assert_eq!(observed["mode"], "drain");
        assert_eq!(
            apply(
                settings.connection(),
                &legacy,
                CONNECTION,
                FINGERPRINT,
                "77777777-7777-4777-8777-777777777777",
                "stop",
                1,
                100_000,
                2,
                13
            ),
            Err("hive_autonomy_idle_unverified")
        );
        assert_eq!(
            apply(
                settings.connection(),
                &legacy,
                CONNECTION,
                FINGERPRINT,
                "33333333-3333-4333-8333-333333333333",
                "run",
                1,
                100_000,
                1,
                13
            ),
            Err("revision_conflict")
        );
        let repeated_drain = apply(
            settings.connection(),
            &legacy,
            CONNECTION,
            FINGERPRINT,
            "55555555-5555-4555-8555-555555555555",
            "drain",
            1,
            100_000,
            2,
            15,
        )
        .expect("drain of enabled but already paused autonomy is allowed");
        assert_eq!(repeated_drain["settings_revision"], 3);
        let resumed = apply(
            settings.connection(),
            &legacy,
            CONNECTION,
            FINGERPRINT,
            "66666666-6666-4666-8666-666666666666",
            "run",
            1,
            100_000,
            3,
            16,
        )
        .expect("explicit run");
        assert_eq!(resumed["settings_revision"], 4);
        assert_eq!(
            status(settings.connection()).expect("status")["mode"],
            "run"
        );
    }
}
