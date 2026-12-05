use rusqlite::Transaction;

pub(crate) fn apply(transaction: &Transaction<'_>, current: u32) -> rusqlite::Result<()> {
    if current >= 187 {
        return Ok(());
    }
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS image_generation_settings (
           singleton_id INTEGER PRIMARY KEY CHECK(singleton_id = 1),
           route_id TEXT NOT NULL,
           model_id TEXT NOT NULL,
           updated_at_ms INTEGER NOT NULL
         );
         PRAGMA user_version = 187;",
    )
}
