//! Durable metadata for explicitly configured remote MCP servers.
//!
//! Endpoints and tool schemas are untrusted metadata. Authentication material
//! is intentionally not stored here.

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

/// Maximum number of configured remote MCP servers stored by Core.
pub const MAX_SERVERS: i64 = 32;
/// Maximum discovered tool records retained for one server.
pub const MAX_TOOLS_PER_SERVER: usize = 32;
const MAX_ENDPOINT_BYTES: usize = 2048;
const MAX_SCHEMA_BYTES: usize = 4 * 1024;

/// User-configured remote MCP server metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerRecord {
    /// Stable Core-owned server identifier.
    pub server_id: String,
    /// User-facing name shown in settings and agent tool descriptions.
    pub display_name: String,
    /// Remote Streamable HTTP endpoint.
    pub endpoint: String,
    /// Whether the connection is available to new agent tasks.
    pub enabled: bool,
    /// Last successful catalog refresh in Unix milliseconds, if any.
    pub refreshed_at_ms: Option<i64>,
}

/// One MCP tool discovered from a configured server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpToolRecord {
    /// Owning configured server.
    pub server_id: String,
    /// Case-sensitive upstream tool name.
    pub tool_name: String,
    /// Optional display title supplied by the server.
    pub title: String,
    /// Description supplied by the server; treated as untrusted text.
    pub description: String,
    /// Bounded JSON Schema object supplied by the server.
    pub input_schema_json: String,
    /// Whether the tool is exposed to the agent.
    pub enabled: bool,
}

/// Installs durable MCP server and discovered-tool metadata tables.
pub(crate) fn install_schema(connection: &Connection) -> Result<(), rusqlite::Error> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS mcp_servers (
           server_id TEXT PRIMARY KEY NOT NULL,
           display_name TEXT NOT NULL,
           endpoint TEXT NOT NULL,
           enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
           refreshed_at_ms INTEGER
         );
         CREATE TABLE IF NOT EXISTS mcp_server_tools (
           server_id TEXT NOT NULL,
           tool_name TEXT NOT NULL,
           title TEXT NOT NULL,
           description TEXT NOT NULL,
           input_schema_json TEXT NOT NULL,
           enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
           PRIMARY KEY(server_id, tool_name),
           FOREIGN KEY(server_id) REFERENCES mcp_servers(server_id) ON DELETE CASCADE
         );
         CREATE INDEX IF NOT EXISTS idx_mcp_server_tools_enabled
           ON mcp_server_tools(server_id, enabled);",
    )
}

/// Lists configured MCP servers in stable display order.
pub fn list_servers(connection: &Connection) -> Result<Vec<McpServerRecord>, rusqlite::Error> {
    let mut statement = connection.prepare(
        "SELECT server_id,display_name,endpoint,enabled,refreshed_at_ms
         FROM mcp_servers ORDER BY display_name COLLATE NOCASE,server_id LIMIT ?1",
    )?;
    let records = statement
        .query_map([MAX_SERVERS], |row| {
            Ok(McpServerRecord {
                server_id: row.get(0)?,
                display_name: row.get(1)?,
                endpoint: row.get(2)?,
                enabled: row.get::<_, i64>(3)? != 0,
                refreshed_at_ms: row.get(4)?,
            })
        })?
        .collect();
    records
}

/// Lists all discovered tools for one server, including disabled tools.
pub fn list_tools(
    connection: &Connection,
    server_id: &str,
) -> Result<Vec<McpToolRecord>, rusqlite::Error> {
    let mut statement = connection.prepare(
        "SELECT server_id,tool_name,title,description,input_schema_json,enabled
         FROM mcp_server_tools WHERE server_id=?1 ORDER BY tool_name LIMIT ?2",
    )?;
    let records = statement
        .query_map(params![server_id, MAX_TOOLS_PER_SERVER as i64], |row| {
            Ok(McpToolRecord {
                server_id: row.get(0)?,
                tool_name: row.get(1)?,
                title: row.get(2)?,
                description: row.get(3)?,
                input_schema_json: row.get(4)?,
                enabled: row.get::<_, i64>(5)? != 0,
            })
        })?
        .collect();
    records
}

/// Saves or updates one server without replacing its discovered tool choices.
///
/// # Errors
///
/// Returns a database error for invalid bounds or when the server limit is
/// reached.
pub fn save_server(
    connection: &Connection,
    server: &McpServerRecord,
) -> Result<(), rusqlite::Error> {
    validate_text("server_id", &server.server_id, 128)?;
    validate_text("display_name", &server.display_name, 256)?;
    validate_text("endpoint", &server.endpoint, MAX_ENDPOINT_BYTES)?;
    let transaction = connection.unchecked_transaction()?;
    let exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM mcp_servers WHERE server_id=?1)",
        [&server.server_id],
        |row| row.get(0),
    )?;
    let count: i64 =
        transaction.query_row("SELECT COUNT(*) FROM mcp_servers", [], |row| row.get(0))?;
    if !exists && count >= MAX_SERVERS {
        return Err(rusqlite::Error::InvalidParameterName(
            "mcp_server_limit".into(),
        ));
    }
    transaction.execute(
        "INSERT INTO mcp_servers(server_id,display_name,endpoint,enabled,refreshed_at_ms)
         VALUES (?1,?2,?3,?4,?5)
         ON CONFLICT(server_id) DO UPDATE SET display_name=excluded.display_name,
           endpoint=excluded.endpoint,enabled=excluded.enabled,
           refreshed_at_ms=excluded.refreshed_at_ms",
        params![
            server.server_id,
            server.display_name,
            server.endpoint,
            bool_to_sql(server.enabled),
            server.refreshed_at_ms
        ],
    )?;
    transaction.commit()
}

/// Replaces one server's discovered tools, preserving prior enable choices.
pub fn replace_tools(
    connection: &Connection,
    server_id: &str,
    tools: &[McpToolRecord],
    refreshed_at_ms: i64,
) -> Result<(), rusqlite::Error> {
    if tools.len() > MAX_TOOLS_PER_SERVER {
        return Err(rusqlite::Error::InvalidParameterName(
            "mcp_tool_limit".into(),
        ));
    }
    let transaction = connection.unchecked_transaction()?;
    let server_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM mcp_servers WHERE server_id=?1)",
        [server_id],
        |row| row.get(0),
    )?;
    if !server_exists {
        return Err(rusqlite::Error::InvalidParameterName(
            "mcp_server_not_found".into(),
        ));
    }
    let mut prior_enabled = std::collections::BTreeMap::new();
    {
        let mut statement = transaction
            .prepare("SELECT tool_name,enabled FROM mcp_server_tools WHERE server_id=?1")?;
        for row in statement.query_map([server_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? != 0))
        })? {
            let (name, enabled) = row?;
            prior_enabled.insert(name, enabled);
        }
    }
    for tool in tools {
        if tool.server_id != server_id {
            return Err(rusqlite::Error::InvalidParameterName(
                "mcp_tool_server_mismatch".into(),
            ));
        }
        validate_text("tool_name", &tool.tool_name, 128)?;
        validate_text("title", &tool.title, 256)?;
        validate_text("description", &tool.description, 4096)?;
        validate_text(
            "input_schema_json",
            &tool.input_schema_json,
            MAX_SCHEMA_BYTES,
        )?;
        let schema: serde_json::Value = serde_json::from_str(&tool.input_schema_json)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
        if !schema.is_object() {
            return Err(rusqlite::Error::InvalidParameterName(
                "mcp_tool_schema_invalid".into(),
            ));
        }
    }
    transaction.execute(
        "DELETE FROM mcp_server_tools WHERE server_id=?1",
        [server_id],
    )?;
    for tool in tools {
        transaction.execute(
            "INSERT INTO mcp_server_tools(server_id,tool_name,title,description,input_schema_json,enabled)
             VALUES (?1,?2,?3,?4,?5,?6)",
            params![
                tool.server_id,
                tool.tool_name,
                tool.title,
                tool.description,
                tool.input_schema_json,
                bool_to_sql(*prior_enabled.get(&tool.tool_name).unwrap_or(&tool.enabled))
            ],
        )?;
    }
    transaction.execute(
        "UPDATE mcp_servers SET refreshed_at_ms=?2 WHERE server_id=?1",
        params![server_id, refreshed_at_ms],
    )?;
    transaction.commit()
}

/// Enables or disables a discovered tool after checking its server identity.
pub fn set_tool_enabled(
    connection: &Connection,
    server_id: &str,
    tool_name: &str,
    enabled: bool,
) -> Result<bool, rusqlite::Error> {
    Ok(connection.execute(
        "UPDATE mcp_server_tools SET enabled=?3 WHERE server_id=?1 AND tool_name=?2",
        params![server_id, tool_name, bool_to_sql(enabled)],
    )? == 1)
}

/// Enables or disables a server. Disabled server tools are never callable.
pub fn set_server_enabled(
    connection: &Connection,
    server_id: &str,
    enabled: bool,
) -> Result<bool, rusqlite::Error> {
    Ok(connection.execute(
        "UPDATE mcp_servers SET enabled=?2 WHERE server_id=?1",
        params![server_id, bool_to_sql(enabled)],
    )? == 1)
}

/// Removes a configured server and its discovered tool catalog.
pub fn remove_server(connection: &Connection, server_id: &str) -> Result<bool, rusqlite::Error> {
    let transaction = connection.unchecked_transaction()?;
    transaction.execute(
        "DELETE FROM mcp_server_tools WHERE server_id=?1",
        [server_id],
    )?;
    let removed = transaction.execute("DELETE FROM mcp_servers WHERE server_id=?1", [server_id])?;
    transaction.commit()?;
    Ok(removed == 1)
}

fn validate_text(field: &str, value: &str, max_bytes: usize) -> Result<(), rusqlite::Error> {
    if value.trim().is_empty() || value.len() > max_bytes || value.contains('\0') {
        return Err(rusqlite::Error::ToSqlConversionFailure(
            format!("invalid {field}").into(),
        ));
    }
    Ok(())
}

fn bool_to_sql(value: bool) -> i64 {
    if value {
        1
    } else {
        0
    }
}
