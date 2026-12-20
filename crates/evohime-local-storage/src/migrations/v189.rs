use rusqlite::Transaction;

/// Stores optional provider-reported charges for actual usage records.
pub(crate) fn apply(transaction: &Transaction<'_>, current: u32) -> rusqlite::Result<()> {
    if current < 189 {
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'context_ledger_usage')",
            [], |row| row.get(0),
        )?;
        if exists {
            transaction.execute_batch(
                "ALTER TABLE context_ledger_usage ADD COLUMN billed_cost_nano_usd INTEGER;",
            )?;
        }
        transaction.execute_batch("PRAGMA user_version = 189;")?;
    }
    Ok(())
}
