use rusqlite::Transaction;

/// Indexes the durable event journal for time-scoped Hive activity queries.
pub(crate) fn apply(transaction: &Transaction<'_>, current: u32) -> rusqlite::Result<()> {
    if current < 186 {
        let events_table_exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'events')",
            [],
            |row| row.get(0),
        )?;
        if events_table_exists {
            transaction.execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_events_type_created_sequence
                     ON events(event_type, created_at, sequence_id);",
            )?;
        }
        transaction.pragma_update(None, "user_version", 186_u32)?;
    }
    Ok(())
}
