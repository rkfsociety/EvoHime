use crate::{ToolContext, ToolError, ToolResult};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

/// Registry identifier for lexical search of the authorized tool catalog.
pub const SEARCH_NAME: &str = "tool_search";
/// Description shown to the model for tool discovery.
pub const SEARCH_DESCRIPTION: &str =
    "Search the authorized tool catalog by lexical query; use tool_describe for full schema";
/// Registry identifier for inspecting one authorized tool.
pub const DESCRIBE_NAME: &str = "tool_describe";
/// Description shown to the model for tool inspection.
pub const DESCRIBE_DESCRIPTION: &str =
    "Show the full schema and description of one authorized tool returned by tool_search";
/// Meta-tools have no filesystem, network, shell, or mutation authority.
pub const PERMISSIONS: &[evohime_permissions::Permission] = &[];
/// Bounded catalog lookup deadline.
pub const TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchInput {
    query: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DescribeInput {
    id: String,
}

/// This adapter is intercepted by Core, where the authorized catalog snapshot
/// is available. Direct registry execution fails closed rather than exposing a
/// process-global catalog.
#[allow(dead_code)]
pub async fn execute(_ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let _ = input;
    Err(ToolError::Execution(
        "tool meta-tools require the Core catalog runtime".into(),
    ))
}

/// Parses and validates the `tool_search` input: a non-empty query of at most
/// 512 characters, returned as the trimmed catalog lookup query.
pub fn parse_search(value: Value) -> Result<String, ToolError> {
    let input: SearchInput =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: SEARCH_NAME.into(),
            message: error.to_string(),
        })?;
    if input.query.trim().is_empty() || input.query.len() > 512 {
        return Err(ToolError::InvalidInput {
            tool: SEARCH_NAME.into(),
            message: "query must contain 1..512 characters".into(),
        });
    }
    Ok(input.query)
}

/// Parses and validates the `tool_describe` input: a non-empty identifier of
/// at most 128 characters, returned as the catalog tool id to inspect.
pub fn parse_describe(value: Value) -> Result<String, ToolError> {
    let input: DescribeInput =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: DESCRIBE_NAME.into(),
            message: error.to_string(),
        })?;
    if input.id.trim().is_empty() || input.id.len() > 128 {
        return Err(ToolError::InvalidInput {
            tool: DESCRIBE_NAME.into(),
            message: "id must contain 1..128 characters".into(),
        });
    }
    Ok(input.id)
}

/// Constructs a bounded error result for an unknown authorized tool.
pub fn not_found(id: &str) -> ToolResult {
    ToolResult {
        output: format!("Tool not found in the authorized catalog: {id}"),
        structured: json!({"id": id, "found": false}),
    }
}
