//! Durable learned request-limit estimates for model traffic (plan 208.1).
//!
//! Core owns this state: auto-calibrated RPM/RPH/RP4H/RPD estimates per
//! provider route, model and traffic scope survive process restarts. Manual
//! configuration stays authoritative and is never weakened here.

use crate::model_provenance::{DispatchTrafficScope, ScopedDispatchBinding};
use rusqlite::{params, Connection, Transaction, TransactionBehavior};

const MAX_ROWS_PER_SCOPE: usize = 256;

/// Ensures the additive durable estimate table and index exist, including
/// databases already at the current schema version. Ready schemas take no
/// writer lock; missing objects are installed atomically.
///
/// # Errors
///
/// Returns the underlying SQLite schema error.
pub fn install_schema(connection: &Connection) -> Result<(), rusqlite::Error> {
    let ready: bool = connection.query_row(
        "SELECT COUNT(*) = 2 FROM sqlite_master
         WHERE (type='table' AND name='model_rate_limit_estimates')
            OR (type='index' AND name='idx_model_rate_limit_estimates_updated'
                AND tbl_name='model_rate_limit_estimates')",
        [],
        |row| row.get(0),
    )?;
    if ready {
        return Ok(());
    }
    // Acquire the writer slot before DDL rather than upgrading a deferred
    // read transaction. IF NOT EXISTS handles a concurrent startup repair.
    let transaction = Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS model_rate_limit_estimates (
            provider_profile_id TEXT NOT NULL,
            model TEXT NOT NULL,
            traffic_scope TEXT NOT NULL CHECK (traffic_scope IN ('chat', 'hive')),
            window_kind TEXT NOT NULL CHECK (window_kind IN ('rpm', 'rph', 'rp4h', 'rpd')),
            limit_value INTEGER NOT NULL,
            confidence REAL NOT NULL,
            source TEXT NOT NULL CHECK (source IN ('observed', 'provider_reported', 'manual_seed')),
            updated_at_ms INTEGER NOT NULL,
            PRIMARY KEY (provider_profile_id, model, traffic_scope, window_kind)
        );
        CREATE INDEX IF NOT EXISTS idx_model_rate_limit_estimates_updated
            ON model_rate_limit_estimates (updated_at_ms);",
    )?;
    transaction.commit()
}

/// A single learned limit estimate for one window of one route/scope.
#[derive(Debug, Clone, PartialEq)]
pub struct LimitEstimate {
    /// Provider profile that owns the estimate.
    pub provider_profile_id: String,
    /// Model identifier.
    pub model: String,
    /// Traffic category used for the estimate.
    pub traffic_scope: String,
    /// Rate-limit window category.
    pub window_kind: String,
    /// Estimated limit in units of the window.
    pub limit_value: i64,
    /// Confidence assigned to the estimate.
    pub confidence: f64,
    /// Origin of the estimate.
    pub source: String,
    /// Last observation time in Unix milliseconds.
    pub updated_at_ms: i64,
}

/// Upserts one learned estimate. Older observations never overwrite newer
/// values for the same key: writes are last-writer-wins by `updated_at_ms`.
/// The freshness guard is part of the single SQLite write, not a read-to-write
/// transaction upgrade. Invalid non-positive caps or confidence values are ignored.
///
/// # Errors
///
/// Returns the underlying SQLite read or write error.
pub fn save_estimate(
    connection: &Connection,
    estimate: &LimitEstimate,
) -> Result<bool, rusqlite::Error> {
    if estimate.limit_value <= 0
        || !estimate.confidence.is_finite()
        || !(0.0..=1.0).contains(&estimate.confidence)
        || estimate.updated_at_ms < 0
    {
        return Ok(false);
    }
    let changed = connection.execute(
        "INSERT INTO model_rate_limit_estimates (
            provider_profile_id, model, traffic_scope, window_kind,
            limit_value, confidence, source, updated_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        ON CONFLICT(provider_profile_id, model, traffic_scope, window_kind) DO UPDATE SET
            limit_value = excluded.limit_value,
            confidence = excluded.confidence,
            source = excluded.source,
            updated_at_ms = excluded.updated_at_ms
        WHERE model_rate_limit_estimates.updated_at_ms <= excluded.updated_at_ms
          AND (model_rate_limit_estimates.updated_at_ms < excluded.updated_at_ms
            OR model_rate_limit_estimates.limit_value != excluded.limit_value
            OR model_rate_limit_estimates.confidence != excluded.confidence
            OR model_rate_limit_estimates.source != excluded.source)",
        params![
            estimate.provider_profile_id,
            estimate.model,
            estimate.traffic_scope,
            estimate.window_kind,
            estimate.limit_value,
            estimate.confidence,
            estimate.source,
            estimate.updated_at_ms
        ],
    )?;
    Ok(changed != 0)
}

fn route_estimate_key(binding: ScopedDispatchBinding<'_>) -> Option<String> {
    binding.validate().ok()?;
    // The existing column owns a versioned, length-prefixed identity. Legacy
    // unscoped profile-only rows never get silently assigned to an exact route.
    // No endpoint, API key, credential digest or prompt contributes to the key.
    let profile = binding.profile.unwrap_or_default();
    Some(format!(
        "route-v1:{}:{}:{}:{}:{}:{}",
        binding.provider.len(),
        binding.provider,
        binding.route.len(),
        binding.route,
        profile.len(),
        profile,
    ))
}

fn scope_name(scope: DispatchTrafficScope) -> &'static str {
    match scope {
        DispatchTrafficScope::Chat => "chat",
        DispatchTrafficScope::Hive => "hive",
    }
}

/// Records a freshly observed exact per-model provider cap under the
/// authoritative Core route and traffic binding. This is diagnostic evidence,
/// not an applied local or physical admission limit.
///
/// # Errors
/// Returns underlying SQLite errors.
pub fn save_reported_route_estimate(
    connection: &Connection,
    binding: ScopedDispatchBinding<'_>,
    window_kind: &str,
    limit_value: i64,
    observed_at_ms: i64,
) -> Result<bool, rusqlite::Error> {
    let Some(route_key) = route_estimate_key(binding) else {
        return Ok(false);
    };
    if !matches!(window_kind, "rpm" | "rph" | "rp4h" | "rpd") {
        return Ok(false);
    }
    save_estimate(
        connection,
        &LimitEstimate {
            provider_profile_id: route_key,
            model: binding.model.to_owned(),
            traffic_scope: scope_name(binding.scope).to_owned(),
            window_kind: window_kind.to_owned(),
            limit_value,
            confidence: 1.0,
            source: "provider_reported".into(),
            updated_at_ms: observed_at_ms,
        },
    )
}

/// Loads exact route/model/scope estimates without guessing legacy ownership.
///
/// # Errors
/// Returns the underlying SQLite query error.
pub fn load_route_estimates(
    connection: &Connection,
    binding: ScopedDispatchBinding<'_>,
) -> Result<Vec<LimitEstimate>, rusqlite::Error> {
    let Some(route_key) = route_estimate_key(binding) else {
        return Ok(Vec::new());
    };
    load_estimates(
        connection,
        &route_key,
        binding.model,
        scope_name(binding.scope),
    )
}

/// Loads all learned estimates for one provider route, model and scope.
///
/// # Errors
///
/// Returns the underlying SQLite query error.
pub fn load_estimates(
    connection: &Connection,
    provider_profile_id: &str,
    model: &str,
    traffic_scope: &str,
) -> Result<Vec<LimitEstimate>, rusqlite::Error> {
    let mut statement = connection.prepare(
        "SELECT provider_profile_id, model, traffic_scope, window_kind,
                limit_value, confidence, source, updated_at_ms
         FROM model_rate_limit_estimates
         WHERE provider_profile_id = ?1 AND model = ?2 AND traffic_scope = ?3
           AND limit_value > 0 AND confidence >= 0.0 AND confidence <= 1.0
           AND updated_at_ms >= 0
         ORDER BY window_kind LIMIT ?4",
    )?;
    let rows = statement
        .query_map(
            params![
                provider_profile_id,
                model,
                traffic_scope,
                MAX_ROWS_PER_SCOPE as i64
            ],
            |row| {
                Ok(LimitEstimate {
                    provider_profile_id: row.get(0)?,
                    model: row.get(1)?,
                    traffic_scope: row.get(2)?,
                    window_kind: row.get(3)?,
                    limit_value: row.get(4)?,
                    confidence: row.get(5)?,
                    source: row.get(6)?,
                    updated_at_ms: row.get(7)?,
                })
            },
        )?
        .collect();
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn estimate(window: &str, value: i64, updated_at_ms: i64) -> LimitEstimate {
        LimitEstimate {
            provider_profile_id: "literouter".into(),
            model: "glm-5.3-flash:free".into(),
            traffic_scope: "chat".into(),
            window_kind: window.into(),
            limit_value: value,
            confidence: 0.75,
            source: "observed".into(),
            updated_at_ms,
        }
    }

    #[test]
    fn current_version_startup_repairs_missing_table_and_preserves_old_data() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("events.db");
        {
            let database = crate::LocalDatabase::open(&path).expect("initial database");
            database
                .append_event("existing-task", "example", b"existing event")
                .expect("event");
            database
                .connection()
                .execute_batch("DROP TABLE model_rate_limit_estimates;")
                .expect("simulate old current-version database");
            assert_eq!(
                database.schema_version().expect("version"),
                crate::SCHEMA_VERSION
            );
        }
        let database = crate::LocalDatabase::open(&path).expect("startup repair");
        assert_eq!(
            database.latest_event_sequence().expect("existing events"),
            1
        );
        assert!(
            save_estimate(database.connection(), &estimate("rpm", 5, 100))
                .expect("estimate stored")
        );
        drop(database);
        let prepared = crate::LocalDatabase::open_prepared(&path).expect("prepared open");
        let saved = load_estimates(
            prepared.connection(),
            "literouter",
            "glm-5.3-flash:free",
            "chat",
        )
        .expect("estimate readable");
        assert_eq!(saved, vec![estimate("rpm", 5, 100)]);
        prepared
            .connection()
            .execute_batch("DROP INDEX idx_model_rate_limit_estimates_updated;")
            .expect("simulate missing index");
        drop(prepared);
        let reopened = crate::LocalDatabase::open(&path).expect("repeat startup");
        assert_eq!(
            load_estimates(
                reopened.connection(),
                "literouter",
                "glm-5.3-flash:free",
                "chat"
            )
            .expect("saved data"),
            saved
        );
        assert_eq!(reopened.latest_event_sequence().expect("event retained"), 1);
        let index_exists: bool = reopened.connection().query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name='idx_model_rate_limit_estimates_updated')",
            [], |row| row.get(0),
        ).expect("index query");
        assert!(index_exists);
    }

    #[test]
    fn ready_estimate_schema_does_not_need_writer_lock() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("limits.db");
        let writer = Connection::open(&path).expect("writer");
        writer
            .pragma_update(None, "journal_mode", "WAL")
            .expect("wal");
        install_schema(&writer).expect("schema");
        let other = Connection::open(&path).expect("reader");
        other
            .busy_timeout(std::time::Duration::ZERO)
            .expect("no retry");
        writer
            .execute_batch("BEGIN IMMEDIATE;")
            .expect("writer slot");
        install_schema(&other).expect("ready schema read only");
        writer.execute_batch("ROLLBACK;").expect("release writer");
    }

    #[test]
    fn estimates_are_durable_and_last_writer_wins() {
        let connection = Connection::open_in_memory().expect("sqlite opens");
        install_schema(&connection).expect("schema installs");
        assert!(save_estimate(&connection, &estimate("rpm", 20, 100)).expect("first save"));
        assert!(!save_estimate(&connection, &estimate("rpm", 30, 50)).expect("stale save"));
        assert!(save_estimate(&connection, &estimate("rpm", 30, 200)).expect("newer save"));
        let loaded = load_estimates(&connection, "literouter", "glm-5.3-flash:free", "chat")
            .expect("estimates load");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].limit_value, 30);
        assert_eq!(loaded[0].updated_at_ms, 200);
    }

    #[test]
    fn scopes_and_windows_are_independent() {
        let connection = Connection::open_in_memory().expect("sqlite opens");
        install_schema(&connection).expect("schema installs");
        assert!(save_estimate(&connection, &estimate("rpm", 20, 100)).expect("chat rpm"));
        let mut hive = estimate("rpm", 40, 100);
        hive.traffic_scope = "hive".into();
        assert!(save_estimate(&connection, &hive).expect("hive rpm"));
        assert!(save_estimate(&connection, &estimate("rpd", 500, 100)).expect("chat rpd"));
        assert_eq!(
            load_estimates(&connection, "literouter", "glm-5.3-flash:free", "chat")
                .expect("chat loads")
                .len(),
            2
        );
        assert_eq!(
            load_estimates(&connection, "literouter", "glm-5.3-flash:free", "hive")
                .expect("hive loads")
                .len(),
            1
        );
    }

    #[test]
    fn non_positive_limits_are_rejected() {
        let connection = Connection::open_in_memory().expect("sqlite opens");
        install_schema(&connection).expect("schema installs");
        assert!(!save_estimate(&connection, &estimate("rpm", 0, 100)).expect("zero handled"));
        assert!(!save_estimate(&connection, &estimate("rpm", -5, 100)).expect("negative handled"));
    }

    #[test]
    fn confidence_and_observation_time_must_be_valid() {
        let connection = Connection::open_in_memory().expect("sqlite opens");
        install_schema(&connection).expect("schema installs");
        for confidence in [f64::NAN, f64::INFINITY, -0.1, 1.1] {
            let mut row = estimate("rpm", 20, 100);
            row.confidence = confidence;
            assert!(!save_estimate(&connection, &row).expect("invalid confidence ignored"));
        }
        assert!(
            !save_estimate(&connection, &estimate("rpm", 20, -1)).expect("invalid time ignored")
        );
        assert!(
            load_estimates(&connection, "literouter", "glm-5.3-flash:free", "chat")
                .expect("estimates load")
                .is_empty()
        );
    }

    #[test]
    fn legacy_invalid_rows_are_not_loaded_as_estimates() {
        let connection = Connection::open_in_memory().expect("sqlite opens");
        install_schema(&connection).expect("schema installs");
        connection
            .execute_batch(
                "INSERT INTO model_rate_limit_estimates VALUES
             ('literouter','glm-5.3-flash:free','chat','rpm',0,0.5,'observed',100),
             ('literouter','glm-5.3-flash:free','chat','rph',20,2.0,'observed',100),
             ('literouter','glm-5.3-flash:free','chat','rp4h',20,0.5,'observed',-1)",
            )
            .expect("legacy rows");
        assert!(save_estimate(&connection, &estimate("rpd", 100, 100)).expect("valid observation"));
        let loaded = load_estimates(&connection, "literouter", "glm-5.3-flash:free", "chat")
            .expect("estimates load");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].window_kind, "rpd");
        assert_eq!(
            connection
                .query_row(
                    "SELECT COUNT(*) FROM model_rate_limit_estimates",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .expect("retained rows"),
            4
        );
    }

    #[test]
    fn concurrent_estimate_writers_keep_the_newest_observation() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("learned-limits.sqlite");
        let db = Connection::open(&path).expect("open database");
        db.pragma_update(None, "journal_mode", "WAL")
            .expect("enable WAL");
        install_schema(&db).expect("schema installs");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
        let workers: Vec<_> = (1..=4)
            .map(|sequence| {
                let path = path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let connection = Connection::open(path).expect("open worker");
                    barrier.wait();
                    save_estimate(&connection, &estimate("rpm", sequence * 10, sequence * 100))
                        .expect("concurrent write");
                })
            })
            .collect();
        for worker in workers {
            worker.join().expect("worker finished");
        }
        let rows = load_estimates(&db, "literouter", "glm-5.3-flash:free", "chat")
            .expect("load learned window");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].limit_value, 40);
        assert_eq!(rows[0].updated_at_ms, 400);
    }

    #[test]
    fn exact_route_evidence_does_not_cross_scope_profile_model_or_legacy_rows() {
        let connection = Connection::open_in_memory().expect("sqlite opens");
        install_schema(&connection).expect("schema installs");
        let binding = ScopedDispatchBinding {
            scope: DispatchTrafficScope::Chat,
            provider: "literouter",
            route: "cloud:a",
            profile: Some("lr"),
            model: "glm-5.3-flash:free",
        };
        assert!(save_estimate(&connection, &estimate("rph", 999, 100)).expect("legacy"));
        assert!(save_reported_route_estimate(&connection, binding, "rph", 30, 200).expect("new"));
        assert!(
            !save_reported_route_estimate(&connection, binding, "rph", 30, 200)
                .expect("same evidence")
        );
        assert!(
            !save_reported_route_estimate(&connection, binding, "rph", 40, 100)
                .expect("old evidence")
        );
        let loaded = load_route_estimates(&connection, binding).expect("exact");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].limit_value, 30);
        assert_eq!(loaded[0].source, "provider_reported");
        for other in [
            ScopedDispatchBinding {
                scope: DispatchTrafficScope::Hive,
                ..binding
            },
            ScopedDispatchBinding {
                route: "cloud:b",
                ..binding
            },
            ScopedDispatchBinding {
                provider: "other",
                ..binding
            },
            ScopedDispatchBinding {
                profile: None,
                ..binding
            },
            ScopedDispatchBinding {
                model: "other:free",
                ..binding
            },
        ] {
            assert!(load_route_estimates(&connection, other)
                .expect("isolated")
                .is_empty());
        }
        let invalid = ScopedDispatchBinding {
            route: "https://example.org",
            ..binding
        };
        assert!(
            !save_reported_route_estimate(&connection, invalid, "rph", 20, 200).expect("invalid")
        );
    }
}
