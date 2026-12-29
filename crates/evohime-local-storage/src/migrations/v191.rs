use rusqlite::Transaction;

/// Installs Eva Device Hub local registry, separated discovery candidates,
/// scoped grants, idempotency, settings, and bounded redacted journal tables
/// (plan 210.1).
pub(crate) fn apply(transaction: &Transaction<'_>, current: u32) -> rusqlite::Result<()> {
    if current < 191 {
        crate::device_hub_store::install_schema(transaction)?;
        transaction.execute_batch("PRAGMA user_version = 191;")?;
    }
    Ok(())
}
