//! Core adapter for bounded, read-only SQLite workspace inspection.

use evohime_tool_runtime::{ToolContext, ToolError, ToolResult};
use serde_json::Value;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tokio_util::sync::CancellationToken;

/// Executes a workspace-scoped SQLite inspection in a blocking worker.
pub(crate) async fn execute(
    context: &ToolContext,
    value: Value,
    cancellation: CancellationToken,
) -> Result<ToolResult, ToolError> {
    let input = evohime_tool_runtime::tools::sqlite_inspect::parse_input(value)?;
    let path = context.sandbox()?.resolve_existing_for_tool(
        &input.path,
        evohime_tool_runtime::tools::sqlite_inspect::NAME,
    )?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = Arc::clone(&cancelled);
    let action = match input.action {
        evohime_tool_runtime::tools::sqlite_inspect::Action::Tables => "tables",
        evohime_tool_runtime::tools::sqlite_inspect::Action::Schema => "schema",
        evohime_tool_runtime::tools::sqlite_inspect::Action::Query => "query",
    };
    let table = input.table;
    let query = input.query;
    let row_limit = input
        .limit
        .unwrap_or(evohime_tool_runtime::tools::sqlite_inspect::DEFAULT_ROW_LIMIT);
    let worker = tokio::task::spawn_blocking(move || {
        evohime_local_storage::sqlite_inspection::inspect_read_only(
            &path,
            action,
            table.as_deref(),
            query.as_deref(),
            row_limit,
            worker_cancelled,
        )
    });

    let result = tokio::select! {
        _ = cancellation.cancelled() => {
            cancelled.store(true, Ordering::Relaxed);
            return Err(ToolError::Execution("SQLite inspection cancelled".into()));
        }
        result = worker => result.map_err(|error| {
            ToolError::Execution(format!("SQLite inspection worker failed: {error}"))
        })?,
    }
    .map_err(|error| ToolError::Execution(error.to_string()))?;
    let output = result.to_string();
    Ok(ToolResult {
        output,
        structured: result,
    })
}
