use rusqlite::Transaction;

/// Adds durable metadata for user-configured MCP server connections.
pub(crate) fn apply(transaction: &Transaction<'_>, current: u32) -> rusqlite::Result<()> {
    if current < 185 {
        crate::mcp_server_store::install_schema(transaction)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
        transaction.execute_batch("PRAGMA user_version = 185;")?;
    }
    Ok(())
}
