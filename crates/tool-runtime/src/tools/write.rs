use crate::{ToolContext, ToolError, ToolResult};
use evohime_permissions::Permission;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

/// Stable registry identifier for workspace file writes.
pub const NAME: &str = "write";
/// User-facing description of the write operation.
pub const DESCRIPTION: &str = "Write UTF-8 text inside the workspace; ordinary owner source-write scope permits only bounded primary-root writes and edits, never delete";
/// Permission required to modify workspace files.
pub const PERMISSIONS: &[Permission] = &[Permission::FilesystemWrite];
/// Default maximum runtime for a file write.
pub const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Deserialize)]
struct Input {
    path: String,
    content: String,
    #[serde(default)]
    expected_hash: Option<String>,
}

/// Writes complete UTF-8 content and reports the resulting revision metadata.
///
/// An optional `expected_hash` enforces that the file has not changed since the
/// caller last read it. Writes are constrained to the workspace and require
/// filesystem-write permission.
pub async fn execute(ctx: &ToolContext, value: Value) -> Result<ToolResult, ToolError> {
    let input: Input = serde_json::from_value(value).map_err(|e| ToolError::InvalidInput {
        tool: NAME.into(),
        message: e.to_string(),
    })?;
    let existed = {
        let (_, _, resolved) =
            crate::revision_safe_workspace_files::resolve_logical(ctx, &input.path, true).map_err(
                |error| {
                    crate::revision_safe_workspace_files::permission(
                        error,
                        NAME,
                        Permission::FilesystemWrite,
                    )
                },
            )?;
        tokio::fs::try_exists(&resolved).await.unwrap_or(false)
    };
    let file_ref = crate::revision_safe_workspace_files::write(
        ctx,
        &input.path,
        input.content.as_bytes(),
        input.expected_hash.as_deref(),
    )
    .await
    .map_err(|error| {
        crate::revision_safe_workspace_files::permission(error, NAME, Permission::FilesystemWrite)
    })?;
    let change = if existed { "updated" } else { "created" };
    Ok(ToolResult {
        output: format!("{change} {}", input.path),
        structured: json!({"path": input.path, "bytes": input.content.len(), "change": change, "content_hash": file_ref.content_hash, "new_hash": file_ref.content_hash, "revision": file_ref.revision, "namespace": file_ref.namespace.as_str(), "change_set": {"status": "observed", "path": file_ref.path}}),
    })
}
