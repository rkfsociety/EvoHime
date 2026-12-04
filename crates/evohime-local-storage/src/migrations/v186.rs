use rusqlite::Transaction;

/// Indexes the durable event journal for time-scoped Hive activity queries.
pub(crate) fn apply(transaction: &Transaction<'_>, current: u32) -> rusqlite::Result<()> {
    if current < 186 {
        transaction.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_events_type_created_sequence
                 ON events(event_type, created_at, sequence_id);
             PRAGMA user_version = 186;",
        )?;
    }
    Ok(())
}
