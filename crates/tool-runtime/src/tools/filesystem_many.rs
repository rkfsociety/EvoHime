use crate::{ToolContext, ToolError, ToolResult};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

/// Registry identifier for the bounded multi-file workspace reader.
pub const NAME: &str = "read_many";
/// Short user-facing summary shown in tool catalogs.
pub const DESCRIPTION: &str = "Read multiple UTF-8 workspace files or line ranges in one call";
/// Permission required before the tool can read workspace files.
pub const PERMISSIONS: &[evohime_permissions::Permission] =
    &[evohime_permissions::Permission::FilesystemRead];
/// Default execution deadline for one batch read request.
pub const TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum encoded size of the complete structured batch response.
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const MAX_FILES: usize = 16;
const MAX_PATH_BYTES: usize = 256;
const MAX_ERROR_CHARS: usize = 128;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    files: Vec<FileRequest>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRequest {
    path: String,
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    offset: Option<usize>,
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    limit: Option<usize>,
}

/// Reads multiple files by delegating every item to the normal `read` tool.
///
/// Each item independently uses the read tool's workspace sandbox, permission
/// enforcement, revision-safe content hash, and line-window rules. Results
/// retain request order. The complete structured response is capped at
/// [`MAX_RESPONSE_BYTES`]; content that does not fit is omitted and marked
/// `truncated` without dropping its path, line range, hash, or per-item error.
///
/// # Errors
///
/// Returns [`ToolError`] when the batch shape or bounds are invalid. Individual
/// file failures are returned in the corresponding result instead.
pub async fn execute(
    ctx: &ToolContext,
    input: Value,
    registry: &crate::ToolRegistry,
) -> Result<ToolResult, ToolError> {
    let input: Input = serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
        tool: NAME.to_string(),
        message: error.to_string(),
    })?;
    if input.files.is_empty() || input.files.len() > MAX_FILES {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: format!("files must contain between 1 and {MAX_FILES} entries"),
        });
    }
    if let Some(file) = input
        .files
        .iter()
        .find(|file| file.path.len() > MAX_PATH_BYTES)
    {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: format!("path exceeds {MAX_PATH_BYTES} UTF-8 bytes"),
        });
    }

    let mut results = Vec::with_capacity(input.files.len());
    let mut contents = Vec::with_capacity(input.files.len());
    for file in input.files {
        let file_input = json!({"path": file.path, "offset": file.offset, "limit": file.limit});
        let sandbox = match ctx.sandbox() {
            Ok(sandbox) => sandbox,
            Err(error) => {
                results
                    .push(json!({"path": file.path, "error": bounded_error(&error.to_string())}));
                contents.push(None);
                continue;
            }
        };
        let read = match sandbox.resolve_existing_for_tool(&file.path, NAME) {
            Ok(resolved) => {
                let subject = resolved.to_string_lossy().replace('\\', "/");
                let scope = file.path.replace('\\', "/");
                let check = evohime_permissions::PermissionCheck {
                    session_id: ctx.session_id,
                    path: Some(scope.as_str()),
                    command: None,
                };
                let decision = registry
                    .permissions()
                    .check_scoped_with_subject(
                        evohime_permissions::Permission::FilesystemRead,
                        &check,
                        &subject,
                    )
                    .await;
                match decision {
                    // The encompassing read_many call has already passed the
                    // normal approval gate; retain hard per-path denials here.
                    evohime_permissions::PermissionDecision::Allowed
                    | evohime_permissions::PermissionDecision::NeedsApproval => {
                        crate::tools::filesystem::execute(ctx, file_input).await
                    }
                    evohime_permissions::PermissionDecision::Denied => {
                        Err(ToolError::PermissionDenied(
                            evohime_permissions::Permission::FilesystemRead,
                        ))
                    }
                }
            }
            Err(error) => Err(error),
        };

        let (result, content) = match read {
            Ok(read) => {
                let source = read.structured["preview"].as_str().unwrap_or_default();
                let line_truncated = read.structured["truncated"].as_bool().unwrap_or(false);
                (
                    json!({
                        "path": file.path,
                        "range": {
                            "start_line": read.structured["start_line"],
                            "end_line": read.structured["end_line"],
                        },
                        "content_hash": read.structured["content_hash"],
                        "content": "",
                        "total_lines": read.structured["total_lines"],
                        "truncated": line_truncated,
                    }),
                    Some((source.to_owned(), line_truncated)),
                )
            }
            Err(error) => (
                json!({"path": file.path, "error": bounded_error(&error.to_string())}),
                None,
            ),
        };
        results.push(result);
        contents.push(content);
    }

    // Reserve all result metadata first, then allocate the shared content
    // budget in request order. Later item metadata is therefore never lost
    // merely because the first file was large.
    for index in 0..results.len() {
        let Some((source, line_truncated)) = contents[index].as_ref() else {
            continue;
        };
        let mut low = 0usize;
        let mut high = source.len();
        while low < high {
            let target = low + (high - low + 1) / 2;
            let prefix_end = utf8_prefix_end(source, target);
            results[index]["content"] = Value::String(source[..prefix_end].to_owned());
            results[index]["truncated"] = Value::Bool(*line_truncated || prefix_end < source.len());
            if encoded_response_size(&results) <= MAX_RESPONSE_BYTES {
                low = target;
            } else {
                high = target - 1;
            }
        }
        let prefix_end = utf8_prefix_end(source, low);
        results[index]["content"] = Value::String(source[..prefix_end].to_owned());
        results[index]["truncated"] = Value::Bool(*line_truncated || prefix_end < source.len());
    }

    let batch_truncated = results_truncated(&results);
    let result_count = results.len();
    let structured = json!({
        "results": results,
        "truncated": batch_truncated,
        "max_response_bytes": MAX_RESPONSE_BYTES,
    });
    let output = format!("Read {result_count} workspace file(s)");
    Ok(ToolResult { output, structured })
}

fn encoded_response_size(results: &[Value]) -> usize {
    let response = json!({
        "results": results,
        // Reserve the longer representation so setting this flag at the end
        // cannot push an otherwise full response over its byte budget.
        "truncated": true,
        "max_response_bytes": MAX_RESPONSE_BYTES,
    });
    serde_json::to_vec(&response)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX)
}

fn results_truncated(results: &[Value]) -> bool {
    results
        .iter()
        .any(|result| result.get("truncated").and_then(Value::as_bool) == Some(true))
}

fn bounded_error(message: &str) -> String {
    let mut bounded = message.chars().take(MAX_ERROR_CHARS).collect::<String>();
    if message.chars().count() > MAX_ERROR_CHARS {
        bounded.push_str("…");
    }
    bounded
}

fn utf8_prefix_end(text: &str, max_bytes: usize) -> usize {
    let mut end = max_bytes.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn context(root: &std::path::Path) -> ToolContext {
        ToolContext {
            workspace_root: root.to_path_buf(),
            task_id: uuid::Uuid::nil(),
            session_id: None,
            progress_tx: None,
            eva_workspace_root: None,
            self_development_profile: None,
            agent_depth: 1,
            self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
                crate::tools::self_development::TestGate::default(),
            )),
        }
    }

    #[tokio::test]
    async fn reads_files_and_requested_line_ranges_in_order_with_edit_hashes() {
        let dir = tempdir().expect("tempdir");
        fs::write(dir.path().join("one.txt"), "alpha\nbeta\ngamma").expect("write one");
        fs::write(dir.path().join("two.txt"), "test\nsecond").expect("write two");
        let registry = crate::ToolRegistry::bootstrap();
        let result = execute(
            &context(dir.path()),
            json!({"files":[
                {"path":"one.txt","offset":2,"limit":1},
                {"path":"two.txt"}
            ]}),
            &registry,
        )
        .await
        .expect("batch read");
        let rows = result.structured["results"].as_array().expect("results");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["path"], "one.txt");
        assert_eq!(rows[0]["range"], json!({"start_line":2,"end_line":2}));
        assert_eq!(
            rows[0]["content"],
            "2: beta\n... [lines 2-2 of 3; continue with offset=3]"
        );
        assert!(rows[0]["content_hash"].as_str().is_some());
        assert_eq!(rows[1]["path"], "two.txt");
        assert!(rows[1]["content_hash"].as_str().is_some());
    }

    #[tokio::test]
    async fn one_failed_file_does_not_hide_successful_neighbors() {
        let dir = tempdir().expect("tempdir");
        fs::write(dir.path().join("present.txt"), "visible").expect("write");
        let registry = crate::ToolRegistry::bootstrap();
        let result = execute(
            &context(dir.path()),
            json!({"files":[
                {"path":"present.txt"},
                {"path":"missing.txt"},
                {"path":"present.txt","offset":1,"limit":1}
            ]}),
            &registry,
        )
        .await
        .expect("batch itself succeeds");
        let rows = result.structured["results"].as_array().expect("results");
        assert_eq!(rows.len(), 3);
        assert!(rows[0].get("content_hash").is_some());
        assert!(rows[1]["error"]
            .as_str()
            .unwrap_or_default()
            .contains("missing.txt"));
        assert!(rows[2].get("content_hash").is_some());
    }

    #[tokio::test]
    async fn reports_workspace_escape_as_an_item_error() {
        let dir = tempdir().expect("tempdir");
        let registry = crate::ToolRegistry::bootstrap();
        let result = execute(
            &context(dir.path()),
            json!({"files":[{"path":"../outside.txt"}]}),
            &registry,
        )
        .await
        .expect("item failures are results");
        // A non-existent escaped path fails resolution (NotFound names the
        // requested path) before the workspace-boundary check can run; either
        // way the failure must stay a per-item error, not fail the batch.
        let error = result.structured["results"][0]["error"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(
            error.contains("outside.txt") || error.contains("workspace boundary denied"),
            "unexpected per-item error: {error}"
        );
    }

    #[tokio::test]
    async fn shared_response_limit_marks_content_as_truncated() {
        let dir = tempdir().expect("tempdir");
        let content = "🙂".repeat(MAX_RESPONSE_BYTES);
        fs::write(dir.path().join("large.txt"), content).expect("write");
        fs::write(dir.path().join("small.txt"), "kept").expect("write");
        let registry = crate::ToolRegistry::bootstrap();
        let result = execute(
            &context(dir.path()),
            json!({"files":[
                {"path":"large.txt","limit":2000},
                {"path":"small.txt"}
            ]}),
            &registry,
        )
        .await
        .expect("bounded batch read");
        let encoded = serde_json::to_vec(&result.structured).expect("serialize response");
        assert!(encoded.len() <= MAX_RESPONSE_BYTES);
        assert_eq!(result.structured["results"][0]["truncated"], true);
        assert!(result.structured["results"][0]["content_hash"]
            .as_str()
            .is_some());
        // Content is allocated in request order: the large first file may
        // consume nearly the whole budget, so the small later file is
        // truncated too, but keeps its prefix and truncated flag.
        let small_content = result.structured["results"][1]["content"]
            .as_str()
            .unwrap_or_default();
        assert!(small_content.starts_with("1:"));
        assert!(small_content.len() < "1: kept".len());
        assert_eq!(result.structured["results"][1]["truncated"], true);
        assert_eq!(result.structured["truncated"], true);
    }
}
