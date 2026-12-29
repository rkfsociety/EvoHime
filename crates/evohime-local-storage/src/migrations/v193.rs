use rusqlite::Transaction;

/// Installs Windows schedule presentation policies and durable workflow run links (plan 205).
pub(crate) fn apply(transaction: &Transaction<'_>, current: u32) -> rusqlite::Result<()> {
    if current < 193 {
        crate::automation_store::install_schedule_chat_policy_schema(transaction)?;
        transaction.execute_batch("PRAGMA user_version = 193;")?;
    }
    Ok(())
}
