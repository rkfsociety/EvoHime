//! Contract for opt-in local observation managed by Core.
use crate::{ToolContext, ToolError, ToolResult};
use evohime_permissions::Permission;
use serde_json::{json, Value};
use std::time::Duration;

/// Stable identifier for local observation.
pub const NAME: &str = "local_observation";
/// Describes the persistent observation capability to chat agents.
pub const DESCRIPTION: &str = "Start, pause, resume, stop or inspect local observation requested by the user. For a journal, supply settings with mode folder or window, directory, process, and target.file relative to the current workspace. For structured Markdown supply target identity, current, history, identity_column, primary_column, primary_labels, value_labels, unit, and optional secondary and refresh. OCR stays on the computer. Discover the source and destination from the user or workspace before starting.";
/// Observation reads local files and writes the selected workspace.
pub const PERMISSIONS: &[Permission] = &[Permission::FilesystemRead, Permission::FilesystemWrite];
/// Maximum time for command validation and dispatch.
pub const TIMEOUT: Duration = Duration::from_secs(15);

/// Returns the tool's chat input schema.
pub fn input_schema() -> Value {
    json!({"type":"object","properties":{
        "operation":{"type":"string","enum":["start","pause","resume","stop","status"]},
        "settings":{"type":"object","description":"Start settings: profile journal or markdown, mode folder or window, directory, process, target. Core sets target.root to the task workspace. Journal target contains file. Markdown target contains identity, current, history, identity_column, primary_column, primary_labels, value_labels, unit and optional secondary or refresh."}
    },"required":["operation"],"additionalProperties":false})
}

/// Refuses execution outside Core's observation runtime.
pub async fn execute(_ctx: &ToolContext, _input: Value) -> Result<ToolResult, ToolError> {
    Err(ToolError::Execution(
        "local_observation requires Core".into(),
    ))
}
