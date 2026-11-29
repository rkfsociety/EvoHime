use crate::{ToolContext, ToolError, ToolResult};
use evohime_permissions::Permission;
use serde::Deserialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::fs;

/// Registry identifier for workspace file discovery by glob mask.
pub const NAME: &str = "glob";
/// Short user-facing summary shown in tool catalogs.
pub const DESCRIPTION: &str = "Find workspace files by glob pattern (for example `**/*.rs`). Use list_dir for a plain directory listing; use glob only when you have a mask like **/*.rs.";
/// Permission required to inspect workspace entries.
pub const PERMISSIONS: &[Permission] = &[Permission::FilesystemRead];
/// Maximum time allowed for one discovery request.
pub const TIMEOUT: Duration = Duration::from_secs(15);

/// Registry identifier for listing one workspace directory.
pub const LIST_NAME: &str = "list_dir";
/// Short user-facing summary of directory listing.
pub const LIST_DESCRIPTION: &str = "List the entries of one workspace directory. Use this for 'show folder contents'. For pattern-based search use glob.";
/// Permission required to list workspace entries.
pub const LIST_PERMISSIONS: &[Permission] = &[Permission::FilesystemRead];
/// Maximum time allowed for one directory listing.
pub const LIST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ENTRIES: usize = 4_096;
const MAX_WALK_ENTRIES: usize = 200_000;
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_PATTERNS: usize = 16;
const MAX_PATTERN_CHARS: usize = 512;

/// Directories that are never walked while resolving a mask. They hold
/// generated content or a separate repository database, so walking them would
/// only bury the real matches.
const SKIP_DIR_NAMES: &[&str] = &[
    ".git",
    ".svn",
    "node_modules",
    "target",
    ".launcher-logs",
    "dist",
    "build",
    ".venv",
    "venv",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GlobInput {
    #[serde(default = "default_path")]
    path: String,
    /// One glob mask or a list of masks.
    #[serde(default, alias = "globs", alias = "glob", alias = "mask")]
    pattern: Option<super::StringOrVec>,
    /// Maximum number of matches to return (default 200, hard maximum 4096).
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListDirInput {
    #[serde(default = "default_path")]
    path: String,
    /// Maximum number of entries to return (default 4096, hard maximum 4096).
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    limit: Option<usize>,
}

fn default_path() -> String {
    ".".to_string()
}

/// Finds workspace files by one or more glob masks.
///
/// The pattern is matched against the workspace-relative path; `*` and `?`
/// never cross a `/` boundary while `**` matches any number of segments. Every
/// traversal stays inside [`crate::WorkspaceSandbox`] and skips generated or
/// sensitive directories. Directory listing is a separate `list_dir` tool so
/// the name always states which operation the model is asking for.
///
/// # Errors
///
/// Returns [`ToolError`] for invalid input, missing paths, denied access, or
/// filesystem failures.
pub async fn execute(ctx: &ToolContext, value: serde_json::Value) -> Result<ToolResult, ToolError> {
    let input: GlobInput =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: error.to_string(),
        })?;
    let patterns = normalize_patterns(
        &input
            .pattern
            .map(super::StringOrVec::into_vec)
            .unwrap_or_default(),
    )?;
    if patterns.is_empty() {
        return Err(ToolError::InvalidInput {
            tool: NAME.to_string(),
            message: "glob requires at least one pattern; use list_dir to list a directory".into(),
        });
    }
    list_entries(ctx, NAME, input.path, Some(patterns), input.limit).await
}

/// Lists the entries of one workspace directory.
///
/// # Errors
///
/// Returns [`ToolError`] for invalid input, missing paths, denied access, or
/// filesystem failures.
pub async fn list_dir(
    ctx: &ToolContext,
    value: serde_json::Value,
) -> Result<ToolResult, ToolError> {
    let input: ListDirInput =
        serde_json::from_value(value).map_err(|error| ToolError::InvalidInput {
            tool: LIST_NAME.to_string(),
            message: error.to_string(),
        })?;
    list_entries(ctx, LIST_NAME, input.path, None, input.limit).await
}

async fn list_entries(
    ctx: &ToolContext,
    tool: &str,
    path: String,
    patterns: Option<Vec<String>>,
    requested_limit: Option<usize>,
) -> Result<ToolResult, ToolError> {
    let sandbox = ctx.sandbox()?;
    let base = sandbox.resolve_existing(&path)?;
    if !base.is_dir() {
        return Err(ToolError::InvalidInput {
            tool: tool.to_string(),
            message: "path must be a directory".to_string(),
        });
    }
    let relative_base = base
        .strip_prefix(sandbox.root())
        .unwrap_or(Path::new(""))
        .to_string_lossy()
        .replace('\\', "/");

    let default_limit = if patterns.is_some() { 200 } else { MAX_ENTRIES };
    let limit = requested_limit
        .filter(|limit| *limit > 0)
        .unwrap_or(default_limit)
        .min(MAX_ENTRIES);

    let mut items = match &patterns {
        Some(patterns) => find_matches(&sandbox, &base, patterns, limit).await?,
        None => list_directory(&base, &relative_base).await?,
    };
    items.sort_by(|left, right| left.relative.cmp(&right.relative));

    let mut output_bytes: usize = 0;
    let mut bounded = Vec::new();
    let mut truncated = items.len() > limit;
    for item in items.into_iter().take(limit) {
        let rendered = if item.is_dir {
            format!("{}/", item.relative)
        } else {
            item.relative.clone()
        };
        let cost = rendered.len() + 1;
        if output_bytes.saturating_add(cost) > MAX_OUTPUT_BYTES {
            truncated = true;
            break;
        }
        output_bytes += cost;
        bounded.push((item, rendered));
    }

    let mut output = bounded
        .iter()
        .map(|(_, rendered)| rendered.clone())
        .collect::<Vec<_>>()
        .join("\n");
    if truncated {
        output.push_str("\n... [listing truncated]");
    }

    let entries = bounded
        .iter()
        .map(|(item, _)| item.relative.clone())
        .collect::<Vec<_>>();
    let details = bounded
        .iter()
        .map(|(item, _)| {
            json!({
                "path": item.relative,
                "type": if item.is_dir { "dir" } else { "file" },
                "size": item.size,
            })
        })
        .collect::<Vec<_>>();

    let mut structured = json!({
        "path": path,
        "entries": entries.clone(),
        "details": details,
        "truncated": truncated,
    });
    if patterns.is_some() {
        structured["matches"] = json!(entries);
    }
    Ok(ToolResult { output, structured })
}

struct Entry {
    relative: String,
    is_dir: bool,
    size: Option<u64>,
}

async fn list_directory(base: &Path, relative_base: &str) -> Result<Vec<Entry>, ToolError> {
    let mut entries = fs::read_dir(base)
        .await
        .map_err(|error| ToolError::Execution(format!("list failed: {error}")))?;
    let mut items = Vec::new();
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|error| ToolError::Execution(format!("list failed: {error}")))?
    {
        if items.len() >= MAX_ENTRIES {
            break;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry
            .file_type()
            .await
            .map(|file_type| file_type.is_dir())
            .unwrap_or(false);
        let size = if is_dir {
            None
        } else {
            entry.metadata().await.ok().map(|metadata| metadata.len())
        };
        items.push(Entry {
            relative: join_relative(relative_base, &name),
            is_dir,
            size,
        });
    }
    Ok(items)
}

async fn find_matches(
    sandbox: &crate::WorkspaceSandbox,
    base: &Path,
    patterns: &[String],
    limit: usize,
) -> Result<Vec<Entry>, ToolError> {
    let mut items = Vec::new();
    let mut pending = vec![base.to_path_buf()];
    let mut visited = 0_usize;
    while let Some(directory) = pending.pop() {
        let mut entries = match fs::read_dir(&directory).await {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|error| ToolError::Execution(format!("glob failed: {error}")))?
        {
            visited = visited.saturating_add(1);
            if visited > MAX_WALK_ENTRIES {
                return Err(ToolError::Execution(
                    "glob walk exceeded the workspace entry budget".into(),
                ));
            }
            let path = entry.path();
            let Ok(file_type) = entry.file_type().await else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let relative = path
                .strip_prefix(sandbox.root())
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            // A mask is resolved both against the workspace-relative path and
            // against the path inside the requested directory, so `glob` with
            // `path: "crates"` accepts both `crates/*/Cargo.toml` and
            // `*/Cargo.toml`.
            let inside_base = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let is_dir = file_type.is_dir();
            let matched = patterns.iter().any(|pattern| {
                glob_match_path(pattern, &relative) || glob_match_path(pattern, &inside_base)
            });
            if is_dir {
                // A generated directory is pruned only when no mask names it
                // explicitly: `build/*.js` must still reach `build/`. A plain
                // `**/*.rs` keeps skipping generated trees, which is why the
                // filter exists at all.
                let explicitly_named = patterns.iter().any(|pattern| {
                    pattern_names_directory(pattern, &relative)
                        || pattern_names_directory(pattern, &inside_base)
                });
                let unreachable = patterns.iter().all(|pattern| {
                    !pattern_can_match_below(pattern, &relative)
                        && !pattern_can_match_below(pattern, &inside_base)
                });
                if unreachable || (SKIP_DIR_NAMES.contains(&name.as_str()) && !explicitly_named) {
                    continue;
                }
            }
            if matched {
                let size = if is_dir {
                    None
                } else {
                    entry.metadata().await.ok().map(|metadata| metadata.len())
                };
                items.push(Entry {
                    relative,
                    is_dir,
                    size,
                });
                if items.len() >= limit {
                    return Ok(items);
                }
            }
            if is_dir {
                pending.push(path);
            }
        }
    }
    Ok(items)
}

fn join_relative(base: &str, name: &str) -> String {
    if base.is_empty() || base == "." {
        name.to_string()
    } else {
        format!("{base}/{name}")
    }
}

fn normalize_patterns(patterns: &[String]) -> Result<Vec<String>, ToolError> {
    let mut normalized = Vec::new();
    for pattern in patterns {
        let pattern = pattern.trim().replace('\\', "/");
        if pattern.is_empty() {
            continue;
        }
        if pattern.starts_with('/') || pattern.split('/').any(|segment| segment == "..") {
            return Err(ToolError::InvalidInput {
                tool: NAME.to_string(),
                message: "pattern must stay inside the workspace".to_string(),
            });
        }
        if pattern.chars().count() > MAX_PATTERN_CHARS {
            return Err(ToolError::InvalidInput {
                tool: NAME.to_string(),
                message: format!("pattern exceeds {MAX_PATTERN_CHARS} characters"),
            });
        }
        let pattern = pattern.strip_prefix("./").unwrap_or(&pattern).to_string();
        normalized.push(pattern);
        if normalized.len() > MAX_PATTERNS {
            return Err(ToolError::InvalidInput {
                tool: NAME.to_string(),
                message: format!("at most {MAX_PATTERNS} patterns are accepted"),
            });
        }
    }
    Ok(normalized)
}

/// Returns `true` when a mask names this directory before any wildcard, so an
/// explicit request such as `build/*.js` is not pruned by the generated-folder
/// filter.
fn pattern_names_directory(pattern: &str, directory: &str) -> bool {
    let prefix = pattern
        .split(['*', '?'])
        .next()
        .unwrap_or(pattern)
        .trim_end_matches('/');
    if prefix.is_empty() {
        return false;
    }
    prefix == directory || prefix.starts_with(&format!("{directory}/"))
}

/// Cheap pruning test: `false` when a directory can never contain a match, so
/// the walk does not descend into it.
fn pattern_can_match_below(pattern: &str, directory: &str) -> bool {
    if pattern.starts_with("**") {
        return true;
    }
    let prefix = pattern.split('*').next().unwrap_or(pattern);
    if prefix.is_empty() {
        return true;
    }
    let trimmed = prefix.trim_end_matches('/');
    if trimmed.is_empty() {
        return true;
    }
    let directory = directory.replace('\\', "/");
    let mut candidate = trimmed.to_string();
    loop {
        if directory == candidate || directory.starts_with(&format!("{candidate}/")) {
            return true;
        }
        let candidate_path = PathBuf::from(&candidate);
        match candidate_path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => {
                candidate = parent.to_string_lossy().replace('\\', "/");
            }
            _ => return false,
        }
    }
}

/// Matches a workspace-relative path against a glob mask.
///
/// `**` matches any number of path segments, `*` and `?` stay inside one
/// segment. A mask without a separator also matches the bare file name at any
/// depth, so `*.rs` behaves the way models expect.
pub fn glob_match_path(pattern: &str, path: &str) -> bool {
    let pattern = pattern.trim_matches('/');
    let path = path.strip_prefix("./").unwrap_or(path);
    if pattern.is_empty() {
        return true;
    }
    if glob_match_segments(pattern, path) {
        return true;
    }
    if !pattern.contains('/') {
        let name = path.rsplit('/').next().unwrap_or(path);
        return glob_match_segment(pattern, name);
    }
    false
}

fn glob_match_segments(pattern: &str, path: &str) -> bool {
    let pattern_segments = pattern.split('/').collect::<Vec<_>>();
    let path_segments = path.split('/').collect::<Vec<_>>();
    match_segments(&pattern_segments, &path_segments)
}

fn match_segments(patterns: &[&str], paths: &[&str]) -> bool {
    let Some((head, rest)) = patterns.split_first() else {
        return paths.is_empty();
    };
    if *head == "**" {
        if match_segments(rest, paths) {
            return true;
        }
        let mut index = 0;
        while index < paths.len() {
            index += 1;
            if match_segments(rest, &paths[index..]) {
                return true;
            }
        }
        return false;
    }
    let Some((first, tail)) = paths.split_first() else {
        return false;
    };
    if !glob_match_segment(head, first) {
        return false;
    }
    match_segments(rest, tail)
}

/// Matches one path segment: `*` and `?` stay inside it, character classes in
/// brackets are not interpreted.
pub fn glob_match_segment(pattern: &str, value: &str) -> bool {
    let pattern = pattern.chars().collect::<Vec<_>>();
    let value = value.chars().collect::<Vec<_>>();
    let (mut p, mut v) = (0usize, 0usize);
    let (mut star, mut retry) = (None, 0usize);
    while v < value.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == value[v]) {
            p += 1;
            v += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            retry = v;
            p += 1;
        } else if let Some(star_pos) = star {
            p = star_pos + 1;
            retry += 1;
            v = retry;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs as std_fs;
    use tempfile::tempdir;
    use uuid::Uuid;

    fn context(dir: &std::path::Path) -> ToolContext {
        ToolContext {
            workspace_root: dir.to_path_buf(),
            task_id: Uuid::nil(),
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
    async fn lists_files_in_directory() {
        let dir = tempdir().expect("tempdir");
        std_fs::write(dir.path().join("file1.txt"), "content1").expect("write");
        std_fs::write(dir.path().join("file2.txt"), "content2").expect("write");

        let result = list_dir(&context(dir.path()), json!({}))
            .await
            .expect("list succeeds");

        assert!(result.output.contains("file1.txt"));
        assert!(result.output.contains("file2.txt"));
        assert!(result.structured.get("matches").is_none());
    }

    #[tokio::test]
    async fn list_dir_rejects_a_glob_pattern() {
        let dir = tempdir().expect("tempdir");
        let error = list_dir(&context(dir.path()), json!({"pattern": "**/*.rs"}))
            .await
            .expect_err("list_dir must not accept a mask");
        assert!(matches!(error, ToolError::InvalidInput { .. }));
    }

    #[tokio::test]
    async fn glob_requires_a_pattern_and_points_to_list_dir() {
        let dir = tempdir().expect("tempdir");
        std_fs::write(dir.path().join("file1.txt"), "content1").expect("write");

        let error = execute(&context(dir.path()), json!({}))
            .await
            .expect_err("glob without a pattern is rejected");
        match error {
            ToolError::InvalidInput { message, .. } => {
                assert!(message.contains("list_dir"));
                assert!(message.contains("pattern"));
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[tokio::test]
    async fn finds_files_by_recursive_masks() {
        let dir = tempdir().expect("tempdir");
        std_fs::create_dir_all(dir.path().join("crates/demo/src")).expect("dirs");
        std_fs::write(dir.path().join("crates/demo/src/main.rs"), "fn main() {}").expect("rs");
        std_fs::write(dir.path().join("crates/demo/Cargo.toml"), "[package]").expect("toml");
        std_fs::write(dir.path().join("README.md"), "# demo").expect("md");

        let rs = execute(&context(dir.path()), json!({"pattern": "**/*.rs"}))
            .await
            .expect("glob succeeds");
        assert_eq!(rs.structured["matches"], json!(["crates/demo/src/main.rs"]));

        let toml = execute(
            &context(dir.path()),
            json!({"pattern": "crates/*/Cargo.toml"}),
        )
        .await
        .expect("glob succeeds");
        assert_eq!(
            toml.structured["matches"],
            json!(["crates/demo/Cargo.toml"])
        );
    }

    #[tokio::test]
    async fn bare_masks_match_file_names_at_any_depth() {
        let dir = tempdir().expect("tempdir");
        std_fs::create_dir_all(dir.path().join("deep/nested")).expect("dirs");
        std_fs::write(dir.path().join("deep/nested/plan.md"), "plan").expect("md");

        let result = execute(&context(dir.path()), json!({"pattern": "*.md"}))
            .await
            .expect("glob succeeds");
        assert_eq!(result.structured["matches"], json!(["deep/nested/plan.md"]));
    }

    #[tokio::test]
    async fn glob_stays_inside_the_workspace() {
        let dir = tempdir().expect("tempdir");
        std_fs::write(dir.path().join("a.txt"), "a").expect("write");

        let error = execute(&context(dir.path()), json!({"pattern": "../**/*.txt"}))
            .await
            .expect_err("traversal rejected");
        assert!(matches!(error, ToolError::InvalidInput { .. }));

        let error = list_dir(&context(dir.path()), json!({"path": ".."}))
            .await
            .expect_err("path traversal rejected");
        assert!(matches!(
            error,
            ToolError::WorkspaceBoundaryDenied(Permission::FilesystemRead)
        ));
    }

    #[tokio::test]
    async fn skips_generated_directories() {
        let dir = tempdir().expect("tempdir");
        std_fs::create_dir_all(dir.path().join("target/debug")).expect("target");
        std_fs::write(dir.path().join("target/debug/app.rs"), "x").expect("rs");
        std_fs::write(dir.path().join("main.rs"), "x").expect("rs");

        let result = execute(&context(dir.path()), json!({"pattern": "**/*.rs"}))
            .await
            .expect("glob succeeds");
        assert_eq!(result.structured["matches"], json!(["main.rs"]));
    }

    #[tokio::test]
    async fn masks_match_relative_to_the_requested_directory() {
        let dir = tempdir().expect("tempdir");
        std_fs::create_dir_all(dir.path().join("crates/demo/src")).expect("dirs");
        std_fs::write(dir.path().join("crates/demo/Cargo.toml"), "[package]").expect("toml");

        let result = execute(
            &context(dir.path()),
            json!({"path": "crates", "pattern": "*/Cargo.toml"}),
        )
        .await
        .expect("glob succeeds");
        assert_eq!(
            result.structured["matches"],
            json!(["crates/demo/Cargo.toml"])
        );
    }

    #[tokio::test]
    async fn explicit_pattern_reaches_a_generated_directory_name() {
        let dir = tempdir().expect("tempdir");
        std_fs::create_dir_all(dir.path().join("build")).expect("build");
        std_fs::write(dir.path().join("build/app.js"), "x").expect("js");
        std_fs::write(dir.path().join("src.js"), "x").expect("js");

        let result = execute(&context(dir.path()), json!({"pattern": "build/*.js"}))
            .await
            .expect("glob succeeds");
        assert_eq!(result.structured["matches"], json!(["build/app.js"]));

        let recursive = execute(&context(dir.path()), json!({"pattern": "**/*.js"}))
            .await
            .expect("glob succeeds");
        assert_eq!(
            recursive.structured["matches"],
            json!(["src.js"]),
            "a generic mask still skips generated folders"
        );
    }

    #[test]
    fn dotted_file_names_keep_their_leading_dot() {
        assert!(glob_match_path(".github/*.yml", ".github/ci.yml"));
        assert!(glob_match_path("**/*.yml", ".github/workflows/ci.yml"));
    }

    #[test]
    fn segment_matching_does_not_cross_separators() {
        assert!(glob_match_path("**/*.rs", "a/b/c.rs"));
        assert!(glob_match_path(
            "crates/*/Cargo.toml",
            "crates/demo/Cargo.toml"
        ));
        assert!(!glob_match_path(
            "crates/*/Cargo.toml",
            "crates/a/b/Cargo.toml"
        ));
        assert!(glob_match_path("**/*.rs", "top.rs"));
        assert!(glob_match_segment("read?e.md", "readme.md"));
        assert!(!glob_match_segment("read?e.md", "readmee.md"));
    }

    #[test]
    fn directory_pruning_keeps_reachable_prefixes() {
        assert!(pattern_can_match_below("crates/*/Cargo.toml", "crates"));
        assert!(pattern_can_match_below(
            "crates/*/Cargo.toml",
            "crates/demo"
        ));
        assert!(!pattern_can_match_below("crates/*/Cargo.toml", "docs"));
        assert!(pattern_can_match_below("**/*.rs", "anything"));
    }
}
