use crate::{ToolContext, ToolError, ToolResult};
use evohime_permissions::Permission;
use regex::{Regex, RegexBuilder};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{fs, io::ErrorKind, path::Path, process::Stdio, time::Duration};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use unicode_normalization::UnicodeNormalization;

/// Registry identifier for workspace text search.
pub const NAME: &str = "grep";
/// Short user-facing summary shown in tool catalogs.
pub const DESCRIPTION: &str =
    "Search text in workspace files (ripgrep when available, built-in walk fallback otherwise)";
/// Permission required to inspect workspace file contents.
pub const PERMISSIONS: &[Permission] = &[Permission::FilesystemRead];
/// Maximum time allowed for a search request.
pub const TIMEOUT: Duration = Duration::from_secs(15);

const SKIP_DIR_NAMES: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".launcher-logs",
    "dist",
    "build",
    ".venv",
    "venv",
];
const HARD_SKIP_DIR_NAMES: &[&str] = &[
    ".git", ".svn", ".aws", ".azure", ".docker", ".gnupg", ".kube",
];
const HARD_SKIP_FILE_NAMES: &[&str] = &[
    "id_rsa",
    "id_ed25519",
    "secrets.yml",
    "secrets.yaml",
    ".netrc",
    ".npmrc",
    "credentials",
    "credentials.json",
    "token",
    "token.json",
    "auth.json",
];
const MAX_RG_STDOUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_RG_STDERR_BYTES: usize = 64 * 1024;
const MAX_FALLBACK_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_FALLBACK_LINE_CHARS: usize = 16 * 1024;

#[derive(Deserialize)]
struct Input {
    #[serde(alias = "pattern", alias = "text")]
    query: super::StringOrVec,
    path: Option<String>,
    glob: Option<super::StringOrVec>,
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    limit: Option<usize>,
    /// Treat `query` as a regular expression. Defaults to a literal substring
    /// match, which behaves identically with and without ripgrep.
    #[serde(default, deserialize_with = "super::deserialize_flexible_bool")]
    regex: bool,
    /// Match case-insensitively.
    #[serde(default, deserialize_with = "super::deserialize_flexible_bool")]
    ignore_case: bool,
}

/// Searches workspace text using ripgrep when available and a local walker as
/// fallback.
///
/// Search remains rooted in the workspace sandbox, skips sensitive names and
/// common generated directories, and bounds both file and output sizes.
///
/// # Errors
///
/// Returns [`ToolError`] for invalid queries or paths, denied access, timeout,
/// and search or filesystem failures.
pub async fn execute(ctx: &ToolContext, value: Value) -> Result<ToolResult, ToolError> {
    let input: Input = serde_json::from_value(value).map_err(|e| ToolError::InvalidInput {
        tool: NAME.into(),
        message: e.to_string(),
    })?;
    let queries: Vec<String> = input
        .query
        .into_vec()
        .into_iter()
        .filter(|query| !query.is_empty())
        .collect();
    if queries.is_empty() {
        return Err(ToolError::InvalidInput {
            tool: NAME.into(),
            message: "query must not be empty".into(),
        });
    }
    let sandbox = ctx.sandbox()?;
    let base = match input.path.as_deref() {
        Some(path) => sandbox.resolve_existing(path)?,
        None => sandbox.root().to_path_buf(),
    };
    let globs: Vec<String> = input
        .glob
        .map(super::StringOrVec::into_vec)
        .unwrap_or_default()
        .into_iter()
        .filter(|glob| !glob.trim().is_empty())
        .collect();
    if globs.iter().any(|glob| glob.starts_with('-')) {
        return Err(ToolError::InvalidInput {
            tool: NAME.into(),
            message: "invalid glob".into(),
        });
    }
    let limit = input.limit.unwrap_or(100).min(1000);
    let force_fallback = std::env::var("EVOHIME_SEARCH_FORCE_FALLBACK")
        .ok()
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false);

    if !force_fallback {
        match ripgrep_search(
            sandbox.root(),
            &base,
            &queries,
            &globs,
            limit,
            input.regex,
            input.ignore_case,
        )
        .await
        {
            Ok(matches) => {
                return Ok(search_result(matches, "ripgrep"));
            }
            Err(RgFailure::Missing) => {
                // fall through to walk fallback
            }
            Err(RgFailure::Failed(message)) => {
                return Err(ToolError::Execution(message));
            }
        }
    }
    let regexes = if input.regex {
        Some(
            compile_regexes(&queries, input.ignore_case).map_err(|error| {
                ToolError::InvalidInput {
                    tool: NAME.into(),
                    message: format!("invalid regular expression: {error}"),
                }
            })?,
        )
    } else {
        None
    };
    let root = sandbox.root().to_path_buf();
    let ignore_case = input.ignore_case;
    let matches = tokio::task::spawn_blocking(move || {
        fallback_search(
            &root,
            &base,
            &queries,
            &globs,
            limit,
            ignore_case,
            regexes.as_deref(),
        )
    })
    .await
    .map_err(|error| ToolError::Execution(format!("search worker failed: {error}")))?;

    Ok(search_result(matches, "fallback"))
}

enum RgFailure {
    Missing,
    Failed(String),
}

async fn ripgrep_search(
    workspace_root: &Path,
    base: &Path,
    queries: &[String],
    globs: &[String],
    limit: usize,
    regex: bool,
    ignore_case: bool,
) -> Result<Vec<Value>, RgFailure> {
    if limit == 0 || queries.is_empty() {
        return Ok(Vec::new());
    }
    let mut command = Command::new("rg");
    command.args([
        "--no-config",
        "--json",
        "--no-heading",
        "--color",
        "never",
        "--no-follow",
        "--max-filesize",
        "4M",
    ]);
    if !regex {
        command.arg("--fixed-strings");
    }
    if ignore_case {
        command.arg("--ignore-case");
    }
    // `-e` keeps queries that start with `-` from being parsed as flags.
    for query in queries {
        command.args(["-e", query.as_str()]);
    }
    command
        .arg(base)
        .current_dir(workspace_root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for glob in globs {
        command.args(["--glob", glob.as_str()]);
    }
    for pattern in [
        "!.env*",
        "!*.pem",
        "!*.key",
        "!**/id_rsa",
        "!**/id_ed25519",
        "!**/secrets.yml",
        "!**/secrets.yaml",
    ] {
        command.args(["--glob", pattern]);
    }
    for dir in HARD_SKIP_DIR_NAMES {
        let pattern = format!("!**/{dir}/**");
        command.args(["--glob", pattern.as_str()]);
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == ErrorKind::NotFound => return Err(RgFailure::Missing),
        Err(error) => {
            return Err(RgFailure::Failed(format!("ripgrep failed: {error}")));
        }
    };
    match read_rg_matches(&mut child, workspace_root, limit).await {
        Ok(matches) => Ok(matches),
        Err(message) => Err(RgFailure::Failed(message)),
    }
}

async fn read_rg_matches(
    child: &mut Child,
    workspace_root: &Path,
    limit: usize,
) -> Result<Vec<Value>, String> {
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "ripgrep stdout unavailable".to_owned())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "ripgrep stderr unavailable".to_owned())?;
    let stderr_task = tokio::spawn(async move {
        let mut reader = tokio::io::BufReader::new(stderr);
        read_bounded(&mut reader, MAX_RG_STDERR_BYTES).await
    });
    let mut reader = tokio::io::BufReader::new(stdout);
    let mut chunk = [0_u8; 16 * 1024];
    let mut pending = Vec::new();
    let mut processed_bytes = 0_usize;
    let mut matches = Vec::new();
    let mut reached_limit = false;
    let mut failure = None;

    loop {
        let read = match reader.read(&mut chunk).await {
            Ok(read) => read,
            Err(error) => {
                failure = Some(format!("ripgrep output read failed: {error}"));
                break;
            }
        };
        if read == 0 {
            if !pending.is_empty() {
                if processed_bytes.saturating_add(pending.len()) > MAX_RG_STDOUT_BYTES {
                    failure = Some("ripgrep output exceeds 4 MiB".into());
                    break;
                }
                parse_rg_line(&pending, workspace_root, &mut matches, limit);
            }
            break;
        }
        pending.extend_from_slice(&chunk[..read]);

        let mut consumed = 0;
        while let Some(relative_newline) =
            pending[consumed..].iter().position(|byte| *byte == b'\n')
        {
            let newline = consumed + relative_newline;
            if processed_bytes.saturating_add(newline + 1) > MAX_RG_STDOUT_BYTES {
                failure = Some("ripgrep output exceeds 4 MiB".into());
                break;
            }
            parse_rg_line(
                &pending[consumed..newline],
                workspace_root,
                &mut matches,
                limit,
            );
            consumed = newline + 1;
            if matches.len() >= limit {
                reached_limit = true;
                break;
            }
        }
        if consumed > 0 {
            pending.drain(..consumed);
            processed_bytes += consumed;
        }
        if failure.is_some() || reached_limit {
            break;
        }
        if processed_bytes.saturating_add(pending.len()) > MAX_RG_STDOUT_BYTES {
            failure = Some("ripgrep output exceeds 4 MiB".into());
            break;
        }
    }

    if reached_limit || failure.is_some() {
        let _ = child.kill().await;
    }
    let status = child
        .wait()
        .await
        .map_err(|error| format!("ripgrep failed: {error}"))?;
    let stderr = stderr_task
        .await
        .map_err(|error| format!("ripgrep stderr reader failed: {error}"))?
        .map_err(|error| format!("ripgrep stderr read failed: {error}"))?;

    if let Some(message) = failure {
        return Err(message);
    }
    if !reached_limit && !status.success() && status.code() != Some(1) {
        return Err(String::from_utf8_lossy(&stderr).to_string());
    }
    Ok(matches)
}

fn parse_rg_line(line: &[u8], workspace_root: &Path, matches: &mut Vec<Value>, limit: usize) {
    if let Ok(item) = serde_json::from_slice::<Value>(line) {
        if item["type"] != "match" {
            return;
        }
        let reported = item["data"]["path"]["text"].as_str().unwrap_or("");
        if is_hard_excluded(Path::new(reported)) {
            return;
        }
        let relative = Path::new(reported)
            .strip_prefix(workspace_root)
            .unwrap_or_else(|_| Path::new(reported))
            .to_string_lossy()
            .replace('\\', "/");
        for sub in item["data"]["lines"]["text"].as_str().unwrap_or("").lines() {
            matches.push(json!({
                "path": relative,
                "line": item["data"]["line_number"],
                "text": sub.chars().take(MAX_FALLBACK_LINE_CHARS).collect::<String>()
            }));
            if matches.len() >= limit {
                break;
            }
        }
    }
}

async fn read_bounded<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
    limit: usize,
) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::with_capacity(limit.min(16 * 1024));
    let mut chunk = [0_u8; 16 * 1024];
    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        if output.len() <= limit {
            output.extend_from_slice(&chunk[..read.min(limit + 1 - output.len())]);
        }
    }
    Ok(output)
}

fn fallback_search(
    workspace_root: &Path,
    base: &Path,
    queries: &[String],
    globs: &[String],
    limit: usize,
    ignore_case: bool,
    regexes: Option<&[Regex]>,
) -> Vec<Value> {
    let mut matches = Vec::new();
    let mut stack = vec![base.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if is_hard_excluded(&path) {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                if SKIP_DIR_NAMES.contains(&name.as_str()) || is_hard_excluded(&path) {
                    continue;
                }
                stack.push(path);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            if !globs.is_empty() && !globs.iter().any(|glob| path_matches_glob(&path, glob)) {
                continue;
            }
            if let Some(file_matches) = scan_file(
                workspace_root,
                &path,
                queries,
                limit - matches.len(),
                ignore_case,
                regexes,
            ) {
                matches.extend(file_matches);
                if matches.len() >= limit {
                    return matches;
                }
            }
        }
    }
    matches
}

fn scan_file(
    workspace_root: &Path,
    path: &Path,
    queries: &[String],
    remaining: usize,
    ignore_case: bool,
    regexes: Option<&[Regex]>,
) -> Option<Vec<Value>> {
    if remaining == 0 || queries.is_empty() || is_hard_excluded(path) {
        return None;
    }
    if fs::metadata(path).ok()?.len() > MAX_FALLBACK_FILE_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    let rel = path
        .strip_prefix(workspace_root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    let mut out = Vec::new();
    let needles: Vec<String> = if ignore_case {
        queries.iter().map(|query| query.to_lowercase()).collect()
    } else {
        queries.to_vec()
    };
    for (index, line) in text.lines().enumerate() {
        let hit = if let Some(regexes) = regexes {
            regexes.iter().any(|regex| regex.is_match(line))
        } else if ignore_case {
            let lowered = line.to_lowercase();
            needles.iter().any(|needle| lowered.contains(needle))
        } else {
            needles.iter().any(|needle| line.contains(needle))
        };
        if hit {
            out.push(json!({
                "path": rel,
                "line": index + 1,
                "text": line.chars().take(MAX_FALLBACK_LINE_CHARS).collect::<String>()
            }));
            if out.len() >= remaining {
                break;
            }
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn compile_regexes(queries: &[String], ignore_case: bool) -> Result<Vec<Regex>, regex::Error> {
    queries
        .iter()
        .map(|query| {
            RegexBuilder::new(query)
                .case_insensitive(ignore_case)
                .build()
        })
        .collect()
}

fn is_hard_excluded(path: &Path) -> bool {
    let components = path
        .components()
        .filter_map(|component| component.as_os_str().to_str())
        .map(|name| name.nfc().collect::<String>().to_lowercase())
        .collect::<Vec<_>>();
    if components
        .iter()
        .any(|component| has_alternate_data_stream(component))
    {
        return true;
    }
    if components
        .iter()
        .any(|component| HARD_SKIP_DIR_NAMES.iter().any(|name| component == name))
    {
        return true;
    }
    let Some(name) = components.last() else {
        return false;
    };
    name.starts_with(".env")
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || HARD_SKIP_FILE_NAMES.iter().any(|blocked| name == blocked)
}

fn has_alternate_data_stream(component: &str) -> bool {
    let Some((index, _)) = component
        .char_indices()
        .find(|(_, character)| *character == ':')
    else {
        return false;
    };
    if index == 1
        && component
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_alphabetic())
    {
        return false;
    }
    if index == 5 && component.starts_with(r"\\?\") {
        return false;
    }
    true
}

fn path_matches_glob(path: &Path, pattern: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return true;
    }
    let pattern = pattern.strip_prefix("**/").unwrap_or(pattern);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if let Some(ext) = pattern.strip_prefix("*.") {
        return path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case(ext));
    }
    if pattern.contains('*') {
        return wildcard_match(file_name, pattern);
    }
    file_name == pattern || path.to_string_lossy().replace('\\', "/").ends_with(pattern)
}

fn wildcard_match(text: &str, pattern: &str) -> bool {
    if !pattern.contains('*') {
        return text == pattern;
    }

    let starts_wildcard = pattern.starts_with('*');
    let ends_wildcard = pattern.ends_with('*');
    let segments = pattern
        .split('*')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    if segments.is_empty() {
        return true;
    }

    let mut cursor = 0;
    for (index, segment) in segments.iter().enumerate() {
        let remaining = &text[cursor..];
        if index == 0 && !starts_wildcard {
            if !remaining.starts_with(segment) {
                return false;
            }
            cursor += segment.len();
            continue;
        }
        let Some(offset) = remaining.find(segment) else {
            return false;
        };
        cursor += offset + segment.len();
    }
    ends_wildcard || cursor == text.len()
}

fn search_result(matches: Vec<Value>, engine: &str) -> ToolResult {
    ToolResult {
        output: serde_json::to_string(&matches).unwrap_or_default(),
        structured: json!({
            "matches": matches,
            "count": matches.len(),
            "engine": engine,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::tempdir;
    use uuid::Uuid;

    fn ctx(dir: &tempfile::TempDir) -> ToolContext {
        ToolContext {
            workspace_root: dir.path().to_path_buf(),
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
    async fn searches_recursively_and_honors_limit() {
        let dir = tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("nested")).expect("nested");
        std::fs::write(dir.path().join("a.txt"), "needle one").expect("write a");
        std::fs::write(dir.path().join("nested").join("b.md"), "needle two").expect("write b");

        let result = execute(
            &ctx(&dir),
            json!({
                "query": "needle",
                "limit": 1
            }),
        )
        .await
        .expect("search succeeds");

        assert_eq!(result.structured["count"], 1);
        assert_eq!(result.structured["matches"].as_array().unwrap().len(), 1);
        assert!(
            result.structured["engine"] == "ripgrep" || result.structured["engine"] == "fallback"
        );
    }

    #[tokio::test]
    async fn search_can_filter_by_glob() {
        let dir = tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("nested")).expect("nested");
        std::fs::write(dir.path().join("a.txt"), "needle one").expect("write a");
        std::fs::write(dir.path().join("nested").join("b.md"), "needle two").expect("write b");

        let result = execute(
            &ctx(&dir),
            json!({
                "query": "needle",
                "glob": "*.md"
            }),
        )
        .await
        .expect("search succeeds");

        let matches = result.structured["matches"].as_array().unwrap();
        assert_eq!(matches.len(), 1);
        assert!(matches[0]["path"].as_str().unwrap().ends_with("b.md"));
    }

    #[tokio::test]
    async fn search_rejects_path_traversal() {
        let dir = tempdir().expect("tempdir");
        let error = execute(
            &ctx(&dir),
            json!({
                "query": "needle",
                "path": ".."
            }),
        )
        .await
        .expect_err("traversal rejected");

        assert!(matches!(
            error,
            ToolError::WorkspaceBoundaryDenied(Permission::FilesystemRead)
        ));
    }

    #[test]
    fn fallback_search_finds_matches_and_skips_binary() {
        let dir = tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("nested")).expect("nested");
        std::fs::write(dir.path().join("a.txt"), "needle one").expect("write a");
        std::fs::write(dir.path().join("nested").join("b.md"), "needle two").expect("write b");
        std::fs::write(dir.path().join("skip.bin"), b"needle\0binary").expect("binary");

        let matches = fallback_search(
            dir.path(),
            dir.path(),
            &["needle".into()],
            &["*.md".into()],
            10,
            false,
            None,
        );
        assert_eq!(matches.len(), 1);
        assert!(matches[0]["path"].as_str().unwrap().ends_with("b.md"));
        assert_eq!(matches[0]["line"], 1);
    }

    #[test]
    fn fallback_search_can_ignore_case() {
        let dir = tempdir().expect("tempdir");
        std::fs::write(dir.path().join("a.txt"), "Needle One").expect("write a");

        assert!(fallback_search(
            dir.path(),
            dir.path(),
            &["needle".into()],
            &[],
            10,
            false,
            None,
        )
        .is_empty());
        assert_eq!(
            fallback_search(
                dir.path(),
                dir.path(),
                &["needle".into()],
                &[],
                10,
                true,
                None,
            )
            .len(),
            1
        );
    }

    #[test]
    fn rg_matches_are_workspace_relative_and_bounded() {
        let root = Path::new("/ws");
        let line = br#"{"type":"match","data":{"path":{"text":"/ws/src/a.rs"},"lines":{"text":"hit\n"},"line_number":3}}"#;
        let mut matches = Vec::new();
        parse_rg_line(line, root, &mut matches, 10);
        assert_eq!(matches[0]["path"], "src/a.rs");
        assert_eq!(matches[0]["line"], 3);
    }

    #[test]
    fn fallback_search_skips_oversized_files_before_reading() {
        let dir = tempdir().expect("tempdir");
        let file = dir.path().join("large.txt");
        std::fs::write(&file, vec![b'n'; MAX_FALLBACK_FILE_BYTES as usize + 1]).expect("write");

        assert!(scan_file(dir.path(), &file, &["n".into()], 10, false, None).is_none());
    }

    #[test]
    fn glob_and_wildcard_helpers() {
        assert!(path_matches_glob(Path::new("docs/a.md"), "*.md"));
        assert!(!path_matches_glob(Path::new("docs/a.txt"), "*.md"));
        assert!(path_matches_glob(Path::new("foo.rs"), "foo.*"));
        assert!(wildcard_match("readme.md", "read*.md"));
        assert!(!wildcard_match("readme.txt", "read*.md"));
        assert!(wildcard_match("日本語.md", "日*語.md"));
        assert!(wildcard_match("read?e.md", "read?e.md"));
        assert!(!wildcard_match("readme.md", "read?e.md"));
        let text = "a".repeat(1_000) + "b";
        let pattern = "*a".repeat(80) + "c";
        assert!(!wildcard_match(&text, &pattern));
    }

    #[test]
    fn hard_defaults_cover_unicode_auth_names_and_alternate_data_streams() {
        assert!(is_hard_excluded(Path::new(".env.production")));
        assert!(is_hard_excluded(Path::new(".git/config")));
        assert!(is_hard_excluded(Path::new("credentials.json")));
        assert!(is_hard_excluded(Path::new("token.txt:secret")));
        assert!(!is_hard_excluded(Path::new("src/tokenizer.rs")));
    }

    #[tokio::test]
    async fn ripgrep_reader_keeps_output_bounded() {
        let (mut writer, mut reader) = tokio::io::duplex(64);
        let payload = vec![b'x'; MAX_RG_STDOUT_BYTES + 1_024];
        let writer_task = tokio::spawn(async move {
            tokio::io::AsyncWriteExt::write_all(&mut writer, &payload)
                .await
                .unwrap();
            tokio::io::AsyncWriteExt::shutdown(&mut writer)
                .await
                .unwrap();
        });
        let output = read_bounded(&mut reader, MAX_RG_STDOUT_BYTES)
            .await
            .unwrap();
        writer_task.await.unwrap();
        assert_eq!(output.len(), MAX_RG_STDOUT_BYTES + 1);
    }

    #[test]
    fn fallback_search_does_not_return_secret_or_ads_paths() {
        let dir = tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join(".aws")).expect("auth dir");
        std::fs::write(dir.path().join(".aws").join("config"), "needle").expect("auth file");
        std::fs::write(dir.path().join("credentials.json"), "needle").expect("credential file");
        std::fs::write(dir.path().join("safe.txt"), "needle").expect("safe file");

        let matches = fallback_search(
            dir.path(),
            dir.path(),
            &["needle".into()],
            &[],
            10,
            false,
            None,
        );
        assert_eq!(matches.len(), 1);
        assert!(matches[0]["path"].as_str().unwrap().ends_with("safe.txt"));
    }

    #[tokio::test]
    async fn search_accepts_pattern_alias_and_array_query_and_glob() {
        let dir = tempdir().expect("tempdir");
        std::fs::write(dir.path().join("a.rs"), "alpha hit").expect("write a");
        std::fs::write(dir.path().join("b.md"), "beta hit").expect("write b");
        std::fs::write(dir.path().join("c.txt"), "alpha skip").expect("write c");

        let by_pattern = execute(
            &ctx(&dir),
            json!({
                "pattern": "BETA",
                "limit": "10",
                "ignore_case": "true",
                "path": "."
            }),
        )
        .await
        .expect("pattern alias and stringified limit/bool succeed");
        assert_eq!(by_pattern.structured["count"], 1);

        let by_arrays = execute(
            &ctx(&dir),
            json!({
                "query": ["alpha", "beta"],
                "glob": ["*.rs", "*.md"],
                "path": "."
            }),
        )
        .await
        .expect("array query and glob succeed");
        assert_eq!(by_arrays.structured["count"], 2);

        let empty_array = execute(
            &ctx(&dir),
            json!({
                "query": [],
                "path": "."
            }),
        )
        .await
        .expect_err("empty query array rejected");
        assert!(matches!(empty_array, ToolError::InvalidInput { .. }));
    }

    #[test]
    fn fallback_search_supports_multiple_queries_and_globs() {
        let dir = tempdir().expect("tempdir");
        std::fs::write(dir.path().join("a.rs"), "alpha hit").expect("write a");
        std::fs::write(dir.path().join("b.md"), "beta hit").expect("write b");
        std::fs::write(dir.path().join("c.txt"), "alpha skip").expect("write c");

        let matches = fallback_search(
            dir.path(),
            dir.path(),
            &["alpha".into(), "beta".into()],
            &["*.rs".into(), "*.md".into()],
            10,
            false,
            None,
        );
        assert_eq!(matches.len(), 2);
    }

    #[test]
    fn fallback_search_supports_regular_expressions_and_case_insensitivity() {
        let dir = tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("matches.txt"),
            "alpha-123\nBETA-456\nnot a match\n",
        )
        .expect("write matches");
        let queries = vec![r"alpha-\d+".to_owned(), r"beta-\d+".to_owned()];
        let regexes = compile_regexes(&queries, true).expect("valid regexes");

        let matches = fallback_search(
            dir.path(),
            dir.path(),
            &queries,
            &[],
            10,
            true,
            Some(&regexes),
        );

        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0]["line"], 1);
        assert_eq!(matches[1]["line"], 2);
    }

    #[test]
    fn invalid_regular_expression_is_rejected_before_search() {
        assert!(compile_regexes(&["(".into()], false).is_err());
    }
}
