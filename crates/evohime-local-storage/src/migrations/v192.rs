use rusqlite::Transaction;

/// Installs the additive project specialist membership, revisions and operation receipts.
pub(crate) fn apply(transaction: &Transaction<'_>, current: u32) -> rusqlite::Result<()> {
    if current < 192 {
        crate::hive_project_specialist_store::install_schema(transaction)?;
        transaction.execute_batch("PRAGMA user_version = 192;")?;
    }
    Ok(())
}
