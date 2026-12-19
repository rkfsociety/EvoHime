//! Contract for opt-in local observation managed by Core.
use crate::{ToolContext, ToolError, ToolResult};
use evohime_permissions::Permission;
use serde_json::{json, Value};
use std::time::Duration;

/// Stable identifier for local observation.
pub const NAME: &str = "local_observation";
/// Describes the persistent observation capability to chat agents.
pub const DESCRIPTION: &str = "Local observation and read-only window capture requested by the user. Use windows to list visible windows with app, pid, window_id, bounds and foreground. This is not a screenshot. Refresh before and after control. Use inspect for a single local OCR capture of a named process window: settings contains process, identity and labels (numeric field labels). Only matching numeric values and identity confirmation are returned. No image or full OCR text is returned. Start, pause, resume, stop or status manage persistent observation. For start supply settings with profile journal or markdown, mode folder or window, directory, process and target relative to the current workspace. Discover the source and destination before starting.";
/// Observation reads local files and writes the selected workspace.
pub const PERMISSIONS: &[Permission] = &[Permission::FilesystemRead, Permission::FilesystemWrite];
/// Maximum time for command validation and dispatch.
pub const TIMEOUT: Duration = Duration::from_secs(45);

/// Returns the tool's chat input schema.
pub fn input_schema() -> Value {
    json!({"type":"object","properties":{
        "operation":{"type":"string","enum":["windows","inspect","start","pause","resume","stop","status"]},
        "settings":{"type":"object","description":"Inspect settings: process (executable name without extension), identity (visible identifier), labels (array of numeric field labels). Start settings: profile journal or markdown, mode folder or window, directory, process, target. Core sets target.root to the task workspace. Journal target contains file. Markdown target contains identity, current, history, identity_column, primary_column, primary_labels, value_labels, unit and optional secondary or refresh."}
    },"required":["operation"],"additionalProperties":false})
}

/// Refuses execution outside Core's observation runtime.
pub async fn execute(_ctx: &ToolContext, _input: Value) -> Result<ToolResult, ToolError> {
    Err(ToolError::Execution(
        "local_observation requires Core".into(),
    ))
}
