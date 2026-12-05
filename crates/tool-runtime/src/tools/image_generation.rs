//! Chat tool contract for explicit image-generation requests.

use crate::{ToolContext, ToolError, ToolResult};
use serde_json::{json, Value};
use std::time::Duration;

/// Registry identifier for Core-owned image generation.
pub const NAME: &str = "image_generate";
/// Tool description shown to the chat model.
pub const DESCRIPTION: &str = "Generate an image only when the user explicitly asks for one. Core uses the provider and image-capable model selected in Settings.";
/// Image generation follows an explicit chat request and saved provider choice.
pub const PERMISSIONS: &[evohime_permissions::Permission] = &[];
/// Provider calls use the Core image runtime's bounded 120-second deadline.
pub const TIMEOUT: Duration = Duration::from_secs(125);
/// Maximum UTF-8 prompt bytes accepted by the image tool.
pub const MAX_PROMPT_BYTES: usize = 8 * 1024;

/// Returns the input schema exposed to chat models and tool catalogs.
pub fn input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "prompt": {
                "type": "string",
                "minLength": 1,
                "maxLength": MAX_PROMPT_BYTES,
                "description": "A clear description of the image to create"
            }
        },
        "required": ["prompt"],
        "additionalProperties": false
    })
}

/// Validates the bounded prompt before Core dispatches the provider call.
pub fn parse_prompt(input: &Value) -> Result<&str, ToolError> {
    let prompt =
        input
            .get("prompt")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidInput {
                tool: NAME.to_owned(),
                message: "prompt is required".into(),
            })?;
    if prompt.trim().is_empty() || prompt.len() > MAX_PROMPT_BYTES {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_owned(),
            message: "prompt is empty or exceeds the size limit".into(),
        });
    }
    if input.as_object().map_or(true, |object| object.len() != 1) {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_owned(),
            message: "unexpected input field".into(),
        });
    }
    Ok(prompt)
}

/// Fails closed when a non-Core caller attempts to execute the tool.
pub async fn execute(_context: &ToolContext, _input: Value) -> Result<ToolResult, ToolError> {
    Err(ToolError::Execution(
        "image_generate is executed by the Core image runtime".into(),
    ))
}
