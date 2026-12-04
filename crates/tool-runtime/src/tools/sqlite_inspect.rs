use crate::ToolError;
use serde::Deserialize;
use serde_json::{json, Value};

/// Registry identifier for read-only SQLite inspection.
pub const NAME: &str = "sqlite_inspect";
/// Description shown in the built-in tool catalog for table listing.
pub const DESCRIPTION: &str =
    "List tables and views in a workspace SQLite database without modifying it";
/// Registry identifier for read-only SQLite schema inspection.
pub const SCHEMA_NAME: &str = "sqlite_schema";
/// Description shown in the built-in tool catalog for schema inspection.
pub const SCHEMA_DESCRIPTION: &str =
    "Show the stored definition of one table or view in a workspace SQLite database";
/// Registry identifier for bounded read-only SQLite queries.
pub const QUERY_NAME: &str = "sqlite_query";
/// Description shown in the built-in tool catalog for bounded SQL queries.
pub const QUERY_DESCRIPTION: &str =
    "Run one bounded read-only SELECT query on a workspace SQLite database";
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
    /// Table or view name for the `schema` action.
    pub table: Option<String>,
    /// Read-only SQL query for the `query` action.
    pub query: Option<String>,
    /// Maximum number of query rows to return.
    pub limit: Option<usize>,
}

/// Parses and semantically validates a SQLite inspection request.
pub fn parse_input(value: Value, action: Action) -> Result<Input, ToolError> {
    let tool_name = match action {
        Action::Tables => NAME,
        Action::Schema => SCHEMA_NAME,
        Action::Query => QUERY_NAME,
    };
    let mut input: Input =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: tool_name.into(),
            message: error.to_string(),
        })?;
    if input.path.trim().is_empty() || input.path.len() > 4096 {
        return Err(invalid(tool_name, "path must contain 1 to 4096 bytes"));
    }
    match action {
        Action::Tables
            if input.table.is_some() || input.query.is_some() || input.limit.is_some() =>
        {
            return Err(invalid(tool_name, "tables accepts only a database path"));
        }
        Action::Schema => {
            if input
                .table
                .as_deref()
                .map_or(true, |table| table.trim().is_empty())
            {
                return Err(invalid(tool_name, "schema requires a non-empty table name"));
            }
            if input.query.is_some() || input.limit.is_some() {
                return Err(invalid(tool_name, "schema accepts only path and table"));
            }
        }
        Action::Query => {
            let query = input.query.as_deref().unwrap_or_default().trim();
            if query.is_empty() {
                return Err(invalid(
                    tool_name,
                    "query requires a non-empty SELECT statement",
                ));
            }
            if input.table.is_some() {
                return Err(invalid(tool_name, "query does not accept table"));
            }
            if query.len() > 32 * 1024 {
                return Err(invalid(tool_name, "query exceeds the 32 KiB limit"));
            }
        }
        _ => {}
    }
    let limit = input.limit.unwrap_or(DEFAULT_ROW_LIMIT);
    if !(1..=MAX_ROW_LIMIT).contains(&limit) {
        return Err(invalid(tool_name, "limit must be between 1 and 100"));
    }
    input.limit = Some(limit);
    Ok(input)
}

/// Returns the strict JSON input schema used by discovery and model calls.
pub fn input_schema(action: Action) -> Value {
    let mut properties = serde_json::Map::new();
    properties.insert(
        "path".into(),
        json!({"type":"string", "minLength":1, "maxLength":4096, "description":"Workspace-relative SQLite database path"}),
    );
    let mut required = vec!["path"];
    match action {
        Action::Tables => {}
        Action::Schema => {
            properties.insert(
                "table".into(),
                json!({"type":"string", "minLength":1, "maxLength":256, "description":"Table or view name"}),
            );
            required.push("table");
        }
        Action::Query => {
            properties.insert(
                "query".into(),
                json!({"type":"string", "minLength":1, "maxLength":32768, "description":"One read-only SELECT query; query_only and SQLite authorizer enforce read-only access"}),
            );
            properties.insert(
                "limit".into(),
                json!({"type":"integer", "minimum":1, "maximum":100, "default":50}),
            );
            required.push("query");
        }
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

fn invalid(tool: &str, message: &str) -> ToolError {
    ToolError::InvalidInput {
        tool: tool.into(),
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_action_requires_a_table() {
        let error = parse_input(json!({"path":"data.db"}), Action::Schema)
            .expect_err("schema action must name a table");
        assert!(matches!(error, ToolError::InvalidInput { .. }));
    }

    #[test]
    fn tables_action_rejects_query_only_fields() {
        let error = parse_input(json!({"path":"data.db","limit":10}), Action::Tables)
            .expect_err("table listing does not accept query limits");
        assert!(matches!(error, ToolError::InvalidInput { .. }));
    }

    #[test]
    fn query_action_rejects_oversized_sql_and_row_limits() {
        let long_query = format!("SELECT {}", "x".repeat(32 * 1024));
        assert!(parse_input(json!({"path":"data.db","query":long_query}), Action::Query).is_err());
        assert!(parse_input(
            json!({"path":"data.db","query":"SELECT 1","limit":101}),
            Action::Query
        )
        .is_err());
    }
}
