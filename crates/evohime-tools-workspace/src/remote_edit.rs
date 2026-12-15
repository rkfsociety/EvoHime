//! Bounded remote file transformations. No filesystem, credentials or network.

use serde_json::{json, Value};
use std::collections::HashSet;

/// Maximum files in one remote change proposal.
pub const MAX_FILES: usize = 5;
/// Maximum UTF-8 bytes in one normalized plan.
pub const MAX_PLAN_CONTENT: usize = 96 * 1024;
/// Maximum exact replacements in a proposal.
pub const MAX_PATCH_EDITS: usize = 20;
/// Maximum total lines in a preview.
pub const MAX_REVIEW_LINES: usize = 12_000;
const MAX_DIFF_CELLS: usize = 250_000;

fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str, &'static str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or("github_invalid_input")
}

/// Validates repository-relative file paths without permitting traversal.
pub fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 512
        && path.split('/').all(|segment| {
            !segment.is_empty()
                && !matches!(segment, "." | ".." | ".git")
                && !segment.contains(['\\', '\0', '%'])
                && !segment.chars().any(char::is_control)
        })
}

/// Produces a bounded normalized proposal, discarding untrusted extra fields.
pub fn normalize_plan(input: &Value) -> Result<Value, &'static str> {
    let base = string(input, "base_sha")?;
    let message = string(input, "message")?;
    if base.len() != 40
        || !base.bytes().all(|b| b.is_ascii_hexdigit())
        || message.trim().is_empty()
        || message.len() > 500
        || message.chars().any(|c| c.is_control() && c != '\n')
    {
        return Err("github_invalid_plan");
    }
    let files = input["files"].as_array().ok_or("github_invalid_plan")?;
    if files.is_empty() || files.len() > MAX_FILES {
        return Err("github_invalid_plan");
    }
    let mut total = 0usize;
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    for file in files {
        let path = string(file, "path")?;
        if !valid_path(path) || !seen.insert(path) {
            return Err("github_invalid_path");
        }
        if file.get("delete").is_some_and(|v| !v.is_boolean()) {
            return Err("github_invalid_plan");
        }
        let delete = file["delete"].as_bool().unwrap_or(false);
        if delete {
            if file.get("content").is_some() {
                return Err("github_invalid_plan");
            }
            rows.push(json!({"path": path, "delete": true}));
        } else {
            let content = string(file, "content")?;
            total = total.saturating_add(content.len());
            if total > MAX_PLAN_CONTENT || content.contains('\0') {
                return Err("github_plan_too_large");
            }
            rows.push(json!({"path": path, "content": content, "delete": false}));
        }
    }
    // A file cannot also be an ancestor of another proposed file.
    for a in &seen {
        for b in &seen {
            if a != b && b.starts_with(&format!("{a}/")) {
                return Err("github_invalid_path");
            }
        }
    }
    Ok(json!({"base_sha": base, "message": message, "files": rows}))
}

/// Checks that a replacement is text without binary control characters.
pub fn safe_text(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

/// Applies exact unique non-overlapping replacements against the original text.
pub fn exact_edits(original: &str, edits: &[Value]) -> Result<String, &'static str> {
    if original.len() > MAX_PLAN_CONTENT {
        return Err("github_review_too_large");
    }
    if edits.is_empty() || edits.len() > MAX_PATCH_EDITS {
        return Err("github_invalid_patch");
    }
    let mut spans = Vec::new();
    for edit in edits {
        let old = string(edit, "old")?;
        let new = string(edit, "new")?;
        if old.is_empty() || old == new || !safe_text(old) || !safe_text(new) {
            return Err("github_invalid_patch");
        }
        let start = original.find(old).ok_or("github_patch_not_found")?;
        // Overlapping occurrences are ambiguous too.
        let advance = old.chars().next().ok_or("github_invalid_patch")?.len_utf8();
        if original[start + advance..].contains(old) {
            return Err("github_patch_ambiguous");
        }
        spans.push((start, start + old.len(), new));
    }
    spans.sort_unstable_by_key(|s| s.0);
    if spans.windows(2).any(|s| s[0].1 > s[1].0) {
        return Err("github_patch_overlap");
    }
    let mut result = String::new();
    let mut cursor = 0;
    for (start, end, new) in spans {
        result.push_str(&original[cursor..start]);
        if result.len().saturating_add(new.len()) > MAX_PLAN_CONTENT {
            return Err("github_plan_too_large");
        }
        result.push_str(new);
        cursor = end;
    }
    result.push_str(&original[cursor..]);
    if result.len() > MAX_PLAN_CONTENT {
        return Err("github_plan_too_large");
    }
    if result == original {
        return Err("github_no_changes");
    }
    Ok(result)
}

/// Computes an exact bounded review diff, including original line terminators.
pub fn diff_lines(before: &str, after: &str) -> Result<Value, &'static str> {
    if before.len() > MAX_PLAN_CONTENT || after.len() > MAX_PLAN_CONTENT {
        return Err("github_review_too_large");
    }
    let a: Vec<&str> = before.split_inclusive('\n').collect();
    let b: Vec<&str> = after.split_inclusive('\n').collect();
    if a.len().saturating_add(b.len()) > MAX_REVIEW_LINES {
        return Err("github_review_too_large");
    }
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let left = &a[prefix..a.len() - suffix];
    let right = &b[prefix..b.len() - suffix];
    let (n, m) = (left.len(), right.len());
    let coarse = (n + 1).saturating_mul(m + 1) > MAX_DIFF_CELLS;
    let mut rows = Vec::new();
    let mut additions = 0usize;
    let mut deletions = 0usize;
    if coarse {
        for (i, line) in left.iter().enumerate() {
            rows.push(json!({"kind": "-", "old": prefix + i + 1, "text": line}));
            deletions += 1;
        }
        for (j, line) in right.iter().enumerate() {
            rows.push(json!({"kind": "+", "new": prefix + j + 1, "text": line}));
            additions += 1;
        }
    } else {
        let width = m + 1;
        let mut lcs = vec![0u32; (n + 1) * width];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                lcs[i * width + j] = if left[i] == right[j] {
                    1 + lcs[(i + 1) * width + j + 1]
                } else {
                    lcs[(i + 1) * width + j].max(lcs[i * width + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && left[i] == right[j] {
                i += 1;
                j += 1;
            } else if i < n && (j == m || lcs[(i + 1) * width + j] >= lcs[i * width + j + 1]) {
                rows.push(json!({"kind": "-", "old": prefix + i + 1, "text": left[i]}));
                i += 1;
                deletions += 1;
            } else {
                rows.push(json!({"kind": "+", "new": prefix + j + 1, "text": right[j]}));
                j += 1;
                additions += 1;
            }
        }
    }
    Ok(json!({
        "lines": rows,
        "additions": additions,
        "deletions": deletions,
        "coarse": coarse
    }))
}

pub(crate) fn invoke(capability: &str, payload: &Value) -> Result<Value, &'static str> {
    match capability {
        "workspace.remote_plan" => normalize_plan(payload),
        "workspace.remote_patch" => {
            let original = string(payload, "original")?;
            let edits = payload["edits"].as_array().ok_or("github_invalid_patch")?;
            Ok(json!({"content": exact_edits(original, edits)?}))
        }
        "workspace.remote_diff" => {
            diff_lines(string(payload, "before")?, string(payload, "after")?)
        }
        _ => Err("tool_not_allowed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolsWorkspaceService;
    use evohime_service_contract::ServiceHandler;

    #[test]
    fn actual_service_normalizes_and_rejects_unsafe_plans() {
        let service = ToolsWorkspaceService::new();
        let mut plan = json!({
            "base_sha": "a".repeat(40),
            "message": "Edit",
            "files": [{"path": "src/lib.rs", "content": "new"}],
            "token": "not part of the normalized plan"
        });
        let result = service
            .invoke("workspace.remote_plan", plan.clone(), None)
            .expect("normalized");
        assert_eq!(result["files"][0]["delete"], false);
        assert!(result.get("token").is_none());
        plan["files"][0]["path"] = json!("../escape");
        let rejected = service.invoke("workspace.remote_plan", plan, None);
        assert!(rejected.is_err());
    }

    #[test]
    fn actual_service_applies_exact_edits_and_preserves_line_endings() {
        let service = ToolsWorkspaceService::new();
        let result = service
            .invoke(
                "workspace.remote_patch",
                json!({"original": "a\r\nb\r\n", "edits": [{"old": "b", "new": "c"}]}),
                None,
            )
            .expect("patched");
        assert_eq!(result["content"], "a\r\nc\r\n");
        assert_eq!(
            exact_edits("aaa", &[json!({"old": "aa", "new": "x"})]),
            Err("github_patch_ambiguous")
        );
        let diff = service
            .invoke(
                "workspace.remote_diff",
                json!({"before": "a\r\n", "after": "a\n"}),
                None,
            )
            .expect("diff");
        assert_eq!(diff["deletions"], 1);
        assert_eq!(diff["additions"], 1);
    }
}
