//! Bounded read-only inspection of SQLite databases supplied by a workspace.

use rusqlite::{
    hooks::{AuthAction, AuthContext, Authorization},
    limits::Limit,
    params,
    types::ValueRef,
    Connection, OpenFlags, OptionalExtension,
};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

/// Maximum SQL query length accepted by the inspector.
pub const MAX_QUERY_BYTES: usize = 32 * 1024;
/// Maximum rows returned from a user query.
pub const MAX_QUERY_ROWS: usize = 100;
/// Maximum encoded result size returned by one inspection.
pub const MAX_RESULT_BYTES: usize = 256 * 1024;

const QUERY_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_CELL_BYTES: usize = 8 * 1024;
const MAX_VALUE_BYTES: i32 = 256 * 1024;
const MAX_COLUMNS: usize = 32;

/// Errors returned by bounded SQLite inspection.
#[derive(Debug, thiserror::Error)]
pub enum SqliteInspectionError {
    /// The requested action or its arguments are invalid.
    #[error("invalid SQLite inspection request: {0}")]
    InvalidRequest(String),
    /// SQLite rejected the read-only operation.
    #[error("SQLite inspection failed: {0}")]
    Database(#[from] rusqlite::Error),
    /// A bounded JSON result could not be encoded.
    #[error("SQLite inspection result encoding failed: {0}")]
    Json(#[from] serde_json::Error),
    /// The query exceeded the fixed execution deadline.
    #[error("SQLite query exceeded the 8 second time limit")]
    TimedOut,
    /// The invoking task was cancelled.
    #[error("SQLite inspection was cancelled")]
    Cancelled,
}

/// Inspects a SQLite database using a read-only connection and bounded output.
///
/// `action` must be `tables`, `schema`, or `query`. User queries are wrapped in
/// a row-limited SELECT, checked by SQLite as read-only, and guarded by an
/// authorizer that rejects writes, attachments, and file-reading functions.
pub fn inspect_read_only(
    path: &Path,
    action: &str,
    table: Option<&str>,
    query: Option<&str>,
    row_limit: usize,
    cancelled: Arc<AtomicBool>,
) -> Result<Value, SqliteInspectionError> {
    if row_limit == 0 || row_limit > MAX_QUERY_ROWS {
        return Err(SqliteInspectionError::InvalidRequest(format!(
            "row limit must be between 1 and {MAX_QUERY_ROWS}"
        )));
    }
    if cancelled.load(Ordering::Relaxed) {
        return Err(SqliteInspectionError::Cancelled);
    }

    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(Duration::from_millis(500))?;
    connection.pragma_update(None, "query_only", true)?;
    connection.pragma_update(None, "trusted_schema", false)?;
    connection.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_VALUE_BYTES)?;
    connection.set_limit(
        Limit::SQLITE_LIMIT_SQL_LENGTH,
        (MAX_QUERY_BYTES + 512) as i32,
    )?;
    connection.set_limit(Limit::SQLITE_LIMIT_COLUMN, MAX_COLUMNS as i32)?;
    connection.set_limit(Limit::SQLITE_LIMIT_EXPR_DEPTH, 100)?;
    connection.set_limit(Limit::SQLITE_LIMIT_COMPOUND_SELECT, 32)?;

    let deadline = Instant::now() + QUERY_TIMEOUT;
    let timed_out = Arc::new(AtomicBool::new(false));
    let timed_out_callback = Arc::clone(&timed_out);
    let cancelled_callback = Arc::clone(&cancelled);
    let mut connection = connection;
    connection.progress_handler(
        2_000,
        Some(move || {
            if cancelled_callback.load(Ordering::Relaxed) {
                return true;
            }
            if Instant::now() >= deadline {
                timed_out_callback.store(true, Ordering::Relaxed);
                return true;
            }
            false
        }),
    )?;
    connection.authorizer(Some(|context: AuthContext<'_>| match context.action {
        AuthAction::Select | AuthAction::Read { .. } | AuthAction::Recursive => {
            Authorization::Allow
        }
        AuthAction::Function { function_name }
            if !matches!(
                function_name.to_ascii_lowercase().as_str(),
                "load_extension" | "readfile" | "writefile" | "fts3_tokenizer"
            ) =>
        {
            Authorization::Allow
        }
        _ => Authorization::Deny,
    }))?;

    let result = match action {
        "tables" => inspect_tables(&connection),
        "schema" => inspect_schema(
            &connection,
            table.ok_or_else(|| {
                SqliteInspectionError::InvalidRequest("schema action requires a table name".into())
            })?,
        ),
        "query" => inspect_query(
            &connection,
            query.ok_or_else(|| {
                SqliteInspectionError::InvalidRequest("query action requires SQL".into())
            })?,
            row_limit,
        ),
        _ => Err(SqliteInspectionError::InvalidRequest(
            "action must be tables, schema, or query".into(),
        )),
    };

    result.map_err(|error| {
        if cancelled.load(Ordering::Relaxed) {
            SqliteInspectionError::Cancelled
        } else if timed_out.load(Ordering::Relaxed) {
            SqliteInspectionError::TimedOut
        } else {
            error
        }
    })
}

fn inspect_tables(connection: &Connection) -> Result<Value, SqliteInspectionError> {
    let mut statement = connection.prepare(
        "SELECT type, name, sql FROM sqlite_schema \
         WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' \
         ORDER BY type, name LIMIT ?1",
    )?;
    let mut rows = statement.query([MAX_QUERY_ROWS as i64 + 1])?;
    let mut entries = Vec::new();
    let mut truncated = false;
    while let Some(row) = rows.next()? {
        if entries.len() == MAX_QUERY_ROWS {
            truncated = true;
            break;
        }
        let entry = json!({
            "type": row.get::<_, String>(0)?,
            "name": row.get::<_, String>(1)?,
            "sql": row.get::<_, Option<String>>(2)?.map(|sql| bounded_text(sql.as_bytes()))
        });
        if would_exceed_output(&entries, &entry)? {
            truncated = true;
            break;
        }
        entries.push(entry);
    }
    Ok(json!({"action":"tables", "entries":entries, "truncated":truncated}))
}

fn inspect_schema(connection: &Connection, table: &str) -> Result<Value, SqliteInspectionError> {
    if table.len() > 256 {
        return Err(SqliteInspectionError::InvalidRequest(
            "table name exceeds 256 bytes".into(),
        ));
    }
    let mut statement = connection.prepare(
        "SELECT type, name, sql FROM sqlite_schema \
         WHERE name = ?1 AND type IN ('table', 'view') LIMIT 1",
    )?;
    let schema = statement
        .query_row(params![table], |row| {
            Ok(json!({
                "type": row.get::<_, String>(0)?,
                "name": row.get::<_, String>(1)?,
                "sql": row.get::<_, Option<String>>(2)?.map(|sql| bounded_text(sql.as_bytes()))
            }))
        })
        .optional()?;
    match schema {
        Some(schema) => Ok(json!({"action":"schema", "schema":schema})),
        None => Err(SqliteInspectionError::InvalidRequest(
            "table or view was not found".into(),
        )),
    }
}

fn inspect_query(
    connection: &Connection,
    query: &str,
    row_limit: usize,
) -> Result<Value, SqliteInspectionError> {
    let query = query.trim().trim_end_matches(';').trim();
    if query.is_empty() || query.len() > MAX_QUERY_BYTES {
        return Err(SqliteInspectionError::InvalidRequest(format!(
            "query must contain 1 to {MAX_QUERY_BYTES} bytes"
        )));
    }
    let wrapped = format!("SELECT * FROM ({query}) LIMIT {}", row_limit + 1);
    let mut statement = connection.prepare(&wrapped)?;
    if !statement.readonly() {
        return Err(SqliteInspectionError::InvalidRequest(
            "only read-only SELECT queries are allowed".into(),
        ));
    }
    if statement.parameter_count() != 0 {
        return Err(SqliteInspectionError::InvalidRequest(
            "query parameters are not supported; use literal values".into(),
        ));
    }
    let column_count = statement.column_count();
    if column_count == 0 || column_count > MAX_COLUMNS {
        return Err(SqliteInspectionError::InvalidRequest(format!(
            "query must return between 1 and {MAX_COLUMNS} columns"
        )));
    }
    let columns = statement
        .column_names()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut rows = statement.query([])?;
    let mut output_rows = Vec::new();
    let mut output_bytes = 0_usize;
    let mut truncated = false;
    while let Some(row) = rows.next()? {
        if output_rows.len() == row_limit {
            truncated = true;
            break;
        }
        let mut values = Vec::with_capacity(column_count);
        for column in 0..column_count {
            values.push(value_to_json(row.get_ref(column)?));
        }
        let value = Value::Array(values);
        let row_bytes = serde_json::to_vec(&value)?.len();
        if output_bytes.saturating_add(row_bytes) > MAX_RESULT_BYTES.saturating_sub(512) {
            truncated = true;
            break;
        }
        output_bytes = output_bytes.saturating_add(row_bytes);
        output_rows.push(value);
    }
    let rows_returned = output_rows.len();
    Ok(json!({
        "action":"query",
        "columns":columns,
        "rows":output_rows,
        "rows_returned":rows_returned,
        "truncated":truncated,
        "result_limit_bytes":MAX_RESULT_BYTES
    }))
}

fn value_to_json(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(value) => json!(value),
        ValueRef::Real(value) => json!(value),
        ValueRef::Text(value) => json!(bounded_text(value)),
        ValueRef::Blob(value) => json!({
            "blob_bytes":value.len(),
            "preview_hex":hex::encode(&value[..value.len().min(32)])
        }),
    }
}

fn bounded_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_CELL_BYTES)]);
    if bytes.len() > MAX_CELL_BYTES {
        format!("{text}… [value truncated; {} total bytes]", bytes.len())
    } else {
        text.into_owned()
    }
}

fn would_exceed_output(entries: &[Value], value: &Value) -> Result<bool, serde_json::Error> {
    let used = serde_json::to_vec(entries)?.len();
    let next = serde_json::to_vec(value)?.len();
    Ok(used.saturating_add(next) > MAX_RESULT_BYTES.saturating_sub(512))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use tempfile::tempdir;

    fn inspect(path: &Path, action: &str, table: Option<&str>, query: Option<&str>) -> Value {
        inspect_read_only(
            path,
            action,
            table,
            query,
            20,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("bounded database inspection succeeds")
    }

    #[test]
    fn lists_describes_and_queries_without_writing() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("sample.sqlite");
        let connection = Connection::open(&path).expect("database");
        connection
            .execute_batch("CREATE TABLE items(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO items(name) VALUES ('one'), ('two');")
            .expect("schema and rows");
        drop(connection);

        let tables = inspect(&path, "tables", None, None);
        assert_eq!(tables["entries"][0]["name"], "items");
        let schema = inspect(&path, "schema", Some("items"), None);
        assert!(schema["schema"]["sql"]
            .as_str()
            .unwrap_or_default()
            .contains("CREATE TABLE"));
        let query = inspect(
            &path,
            "query",
            None,
            Some("SELECT id, name FROM items ORDER BY id"),
        );
        assert_eq!(query["rows_returned"], 2);
        assert_eq!(query["rows"][0][1], "one");
        let still_readable = inspect(&path, "query", None, Some("SELECT count(*) FROM items"));
        assert_eq!(still_readable["rows"][0][0], 2);
    }

    #[test]
    fn rejects_writes_attachments_and_file_access_functions() {
        let dir = tempdir().expect("temp dir");
        let path = dir.path().join("readonly.sqlite");
        let connection = Connection::open(&path).expect("database");
        connection
            .execute_batch("CREATE TABLE items(id INTEGER);")
            .expect("schema");
        drop(connection);
        let cancelled = Arc::new(AtomicBool::new(false));

        assert!(inspect_read_only(
            &path,
            "query",
            None,
            Some("DELETE FROM items"),
            10,
            Arc::clone(&cancelled),
        )
        .is_err());
        assert!(inspect_read_only(
            &path,
            "query",
            None,
            Some("SELECT readfile('/Windows/win.ini')"),
            10,
            Arc::clone(&cancelled),
        )
        .is_err());
        assert_eq!(
            inspect(&path, "query", None, Some("SELECT count(*) FROM items"))["rows"][0][0],
            0
        );
    }
}
