use crate::ToolError;
use serde::Deserialize;
use serde_json::{json, Value};

/// Registry identifier for read-only SQLite inspection.
pub const NAME: &str = "sqlite_inspect";
/// Description shown in the built-in tool catalog.
pub const DESCRIPTION: &str = "Inspect a workspace SQLite database read-only: list tables, show a definition, or run one bounded SELECT query using literal values";
/// Permission required to inspect a database file in the workspace.
pub const PERMISSIONS: &[evohime_permissions::Permission] =
    &[evohime_permissions::Permission::FilesystemRead];
/// Maximum runtime for one bounded database inspection.
pub const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(12);
/// Default number of rows returned by a query.
pub const DEFAULT_ROW_LIMIT: usize = 50;
/// Maximum number of rows returned by a query.
pub const MAX_ROW_LIMIT: usize = 100;

/// Supported read-only inspection operation.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// List user tables and views.
    Tables,
    /// Show the stored CREATE statement for one table or view.
    Schema,
    /// Execute one bounded read-only query.
    Query,
}

/// Validated input to the Core-owned SQLite inspector.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    /// Workspace-relative path to a SQLite database.
    pub path: String,
    /// Inspection operation.
    pub action: Action,
    /// Table or view name for the `schema` action.
    pub table: Option<String>,
    /// Read-only SQL query for the `query` action.
    pub query: Option<String>,
    /// Maximum number of query rows to return.
    pub limit: Option<usize>,
}

/// Parses and semantically validates a SQLite inspection request.
pub fn parse_input(value: Value) -> Result<Input, ToolError> {
    let mut input: Input =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: NAME.into(),
            message: error.to_string(),
        })?;
    if input.path.trim().is_empty() || input.path.len() > 4096 {
        return Err(invalid("path must contain 1 to 4096 bytes"));
    }
    match input.action {
        Action::Tables if input.table.is_some() || input.query.is_some() => {
            return Err(invalid("tables does not accept table or query"));
        }
        Action::Schema => {
            if input
                .table
                .as_deref()
                .map_or(true, |table| table.trim().is_empty())
            {
                return Err(invalid("schema requires a non-empty table name"));
            }
            if input.query.is_some() {
                return Err(invalid("schema does not accept query"));
            }
        }
        Action::Query => {
            let query = input.query.as_deref().unwrap_or_default().trim();
            if query.is_empty() {
                return Err(invalid("query requires a non-empty SELECT statement"));
            }
            if input.table.is_some() {
                return Err(invalid("query does not accept table"));
            }
            if query.len() > 32 * 1024 {
                return Err(invalid("query exceeds the 32 KiB limit"));
            }
        }
        _ => {}
    }
    let limit = input.limit.unwrap_or(DEFAULT_ROW_LIMIT);
    if !(1..=MAX_ROW_LIMIT).contains(&limit) {
        return Err(invalid("limit must be between 1 and 100"));
    }
    input.limit = Some(limit);
    Ok(input)
}

/// Returns the strict JSON input schema used by discovery and model calls.
pub fn input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {"type":"string", "minLength":1, "maxLength":4096, "description":"Workspace-relative SQLite database path"},
            "action": {"type":"string", "enum":["tables","schema","query"]},
            "table": {"type":"string", "maxLength":256, "description":"Table or view name for schema"},
            "query": {"type":"string", "maxLength":32768, "description":"One read-only SELECT query; query_only and SQLite authorizer enforce read-only access"},
            "limit": {"type":"integer", "minimum":1, "maximum":100, "default":50}
        },
        "required": ["path", "action"],
        "additionalProperties": false
    })
}

fn invalid(message: &str) -> ToolError {
    ToolError::InvalidInput {
        tool: NAME.into(),
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_action_requires_a_table() {
        let error = parse_input(json!({"path":"data.db","action":"schema"}))
            .expect_err("schema action must name a table");
        assert!(matches!(error, ToolError::InvalidInput { .. }));
    }

    #[test]
    fn query_action_rejects_oversized_sql_and_row_limits() {
        let long_query = format!("SELECT {}", "x".repeat(32 * 1024));
        assert!(
            parse_input(json!({"path":"data.db","action":"query","query":long_query})).is_err()
        );
        assert!(parse_input(
            json!({"path":"data.db","action":"query","query":"SELECT 1","limit":101})
        )
        .is_err());
    }
}
