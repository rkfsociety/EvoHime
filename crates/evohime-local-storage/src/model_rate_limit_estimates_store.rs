//! Durable learned request-limit estimates for model traffic (plan 208.1).
//!
//! Core owns this state: auto-calibrated RPM/RPH/RP4H/RPD estimates per
//! provider route, model and traffic scope survive process restarts. Manual
//! configuration stays authoritative and is never weakened here.

use rusqlite::{params, Connection, OptionalExtension};

const MAX_ROWS_PER_SCOPE: usize = 256;

/// Creates the durable estimate table.
///
/// # Errors
///
/// Returns the underlying SQLite schema error.
pub fn install_schema(connection: &Connection) -> Result<(), rusqlite::Error> {
    connection.execute_batch(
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
    )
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
///
/// # Errors
///
/// Returns the underlying SQLite read or write error.
pub fn save_estimate(
    connection: &Connection,
    estimate: &LimitEstimate,
) -> Result<bool, rusqlite::Error> {
    if estimate.limit_value <= 0 {
        return Ok(false);
    }
    let tx = connection.unchecked_transaction()?;
    let current: Option<i64> = tx
        .query_row(
            "SELECT updated_at_ms FROM model_rate_limit_estimates
             WHERE provider_profile_id = ?1 AND model = ?2 AND traffic_scope = ?3 AND window_kind = ?4",
            params![
                estimate.provider_profile_id,
                estimate.model,
                estimate.traffic_scope,
                estimate.window_kind
            ],
            |row| row.get::<_, i64>(0),
        )
        .optional()?;
    if current.is_some_and(|updated_at_ms| updated_at_ms > estimate.updated_at_ms) {
        return Ok(false);
    }
    tx.execute(
        "INSERT INTO model_rate_limit_estimates (
            provider_profile_id, model, traffic_scope, window_kind,
            limit_value, confidence, source, updated_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        ON CONFLICT(provider_profile_id, model, traffic_scope, window_kind) DO UPDATE SET
            limit_value = excluded.limit_value,
            confidence = excluded.confidence,
            source = excluded.source,
            updated_at_ms = excluded.updated_at_ms",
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
    tx.commit()?;
    Ok(true)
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
}
