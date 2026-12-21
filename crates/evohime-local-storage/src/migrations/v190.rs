use rusqlite::Transaction;

/// Stores durable learned model request-limit estimates per provider route,
/// model and traffic scope (plan 208.1).
pub(crate) fn apply(transaction: &Transaction<'_>, current: u32) -> rusqlite::Result<()> {
    if current < 190 {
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
                ON model_rate_limit_estimates (updated_at_ms);
            PRAGMA user_version = 190;",
        )?;
    }
    Ok(())
}
