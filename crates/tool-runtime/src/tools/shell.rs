use crate::execution_policy_profiles::{
    apply_environment, validate_process_egress, ExecutionPolicyProfile, ProcessGuard,
    ResolvedExecutionProfile,
};
use crate::{ToolContext, ToolError, ToolResult};
use evohime_permissions::Permission;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    select,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

/// Registry identifier for direct program execution.
pub const NAME: &str = "bash";
/// Short user-facing summary shown in tool catalogs.
pub const DESCRIPTION: &str = "Execute one permitted direct executable inside the workspace. Supply program + args (preferred, exact tokens) or a legacy single command with balanced quotes; args/timeout alone are invalid. No shell/script interpreters or inline code. No shell expansion, pipelines or redirection. Use run_script only for an existing approved workspace-relative Node/Python/PowerShell script or test; never as a bypass. Prefer typed cargo_* / git_* tools.";
/// Permission required before a process may be started.
pub const PERMISSIONS: &[Permission] = &[Permission::ShellExecute];
/// Maximum execution deadline accepted by the registry for `bash`.
pub const TIMEOUT: Duration =
    Duration::from_millis(crate::execution_policy_profiles::MAX_TIMEOUT_MS);
const DEFAULT_TIMEOUT_MS: u64 = 60_000;
const MAX_OUTPUT: usize = 1024 * 1024;

/// Stable input rejection for a missing direct invocation.
pub const INVOCATION_REQUIRED_MESSAGE: &str =
    "program or command is required: provide program (direct executable) with optional args, or a single command string; args/timeout_ms alone are not an invocation";

/// Stable recovery code for an absent invocation.
pub const INVOCATION_REQUIRED_CODE: &str = "bash_invocation_required";
/// Stable recovery code for a rejected interpreter or path-bearing executable.
pub const DIRECT_PROGRAM_REQUIRED_CODE: &str = "bash_direct_program_required";
/// Stable rejection for malformed legacy command syntax.
pub const LEGACY_COMMAND_INVALID_CODE: &str = "bash_legacy_command_invalid";
const LEGACY_COMMAND_INVALID_MESSAGE: &str =
    "legacy command must describe one direct executable with balanced quotes and no shell pipeline/redirection; use program and args for exact arguments";

/// Detects missing invocation fields after registry argument normalization.
pub(crate) fn missing_invocation(value: &Value) -> bool {
    value.as_object().is_some_and(|arguments| {
        !arguments.contains_key("program") && !arguments.contains_key("command")
    })
}

/// Projects only the exact application-owned rejection messages into safe codes.
/// Unrelated validation errors never inherit script execution guidance.
pub fn input_recovery_code(message: &str) -> Option<&'static str> {
    if message == INVOCATION_REQUIRED_MESSAGE {
        Some(INVOCATION_REQUIRED_CODE)
    } else if message == LEGACY_COMMAND_INVALID_MESSAGE {
        Some(LEGACY_COMMAND_INVALID_CODE)
    } else if message.strip_prefix("invalid execution profile: ")
        == Some(crate::execution_policy_profiles::DIRECT_PROGRAM_REQUIRED_MESSAGE)
    {
        Some(DIRECT_PROGRAM_REQUIRED_CODE)
    } else {
        None
    }
}

#[derive(Deserialize)]
struct Input {
    program: Option<String>,
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    cwd: Option<String>,
    timeout_ms: Option<u64>,
    expected_ci_sha: Option<String>,
}

const CI_LOG_BYTES: usize = 12 * 1024;

struct CiJobLogRequest {
    repository: String,
    job_id: u64,
    expected_sha: String,
    endpoint: String,
}

fn ci_job_log_request(input: &Value) -> Option<CiJobLogRequest> {
    if input.get("program")?.as_str()? != "gh"
        || input.get("command").is_some_and(|v| !v.is_null())
        || input.get("cwd").is_some_and(|v| !v.is_null())
    {
        return None;
    }
    let args = input.get("args")?.as_array()?;
    if args.len() != 2 || args[0].as_str()? != "api" {
        return None;
    }
    let endpoint = args[1].as_str()?;
    let parts: Vec<_> = endpoint.split('/').collect();
    let ["repos", owner, repo, "actions", "jobs", job, "logs"] = parts.as_slice() else {
        return None;
    };
    let safe_part = |value: &str| {
        !value.is_empty()
            && value.len() <= 100
            && !value.starts_with(['-', '.'])
            && !value.contains("..")
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    };
    if !safe_part(owner) || !safe_part(repo) || !job.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let job_id = job.parse::<u64>().ok()?;
    if job_id == 0 || job_id.to_string() != *job {
        return None;
    }
    let sha = input.get("expected_ci_sha")?.as_str()?;
    if sha.len() != 40
        || !sha.bytes().all(|b| b.is_ascii_hexdigit())
        || sha.bytes().all(|b| b == b'0')
    {
        return None;
    }
    Some(CiJobLogRequest {
        repository: format!("{owner}/{repo}"),
        job_id,
        expected_sha: sha.to_ascii_lowercase(),
        endpoint: endpoint.to_owned(),
    })
}

/// The exact read-only GitHub job-log invocation supported by project validation.
pub(crate) fn is_verified_ci_job_log(input: &Value) -> bool {
    ci_job_log_request(input).is_some()
}

fn ci_job_metadata_matches(raw: &str, request: &CiJobLogRequest) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    value.get("id").and_then(Value::as_u64) == Some(request.job_id)
        && value
            .get("head_sha")
            .and_then(Value::as_str)
            .is_some_and(|sha| sha.eq_ignore_ascii_case(&request.expected_sha))
}

// Сырые журналы не передаются в поток прогресса или контекст модели. Возвращаем
// только короткие диагностические строки; потенциальные секреты исключаются.
fn ci_log_excerpt(raw: &str) -> (String, bool) {
    let mut result = String::new();
    let mut omitted = false;
    let mut format_diff_rows = 0u8;
    let colors = regex::Regex::new(r"\x1b\[[0-9;]*m").ok();
    for raw_line in raw.lines() {
        let line = colors
            .as_ref()
            .map(|colors| colors.replace_all(raw_line, ""))
            .unwrap_or(std::borrow::Cow::Borrowed(raw_line));
        let lower = line.to_ascii_lowercase();
        // rustfmt reports the actual fix as a short diff without an `error:`
        // marker. Preserve only its bounded context, never the whole log.
        let body = line
            .split_once("Z ")
            .map_or(line.as_ref(), |(stamp, body)| {
                if stamp.starts_with("20") && stamp.contains('T') {
                    body
                } else {
                    line.as_ref()
                }
            });
        let format_header = body.starts_with("Diff in ") && body.ends_with(':');
        let format_row = format_diff_rows > 0 && body.starts_with(['+', '-', ' ']);
        if format_header {
            format_diff_rows = 24;
        } else if format_row {
            format_diff_rows = format_diff_rows.saturating_sub(1);
        } else {
            format_diff_rows = 0;
        }
        let diagnostic = format_header
            || format_row
            || ["error", "failed", "failure", "fatal", "panic", "warning"]
                .iter()
                .any(|marker| lower.contains(marker));
        let sensitive = [
            "token",
            "secret",
            "password",
            "authorization",
            "api_key",
            "apikey",
            "credential",
            "bearer",
            "private key",
            "github_pat_",
            "ghp_",
            "gho_",
            "ghu_",
            "ghs_",
            "ghr_",
            "https://",
            "http://",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
            || lower
                .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_' && ch != '-')
                .any(|part| part.len() >= 32);
        if !diagnostic
            || sensitive
            || line.len() > 1024
            || line.chars().any(|ch| ch.is_control() && ch != '\t')
        {
            omitted = true;
            continue;
        }
        if result.len() + line.len() + 1 > CI_LOG_BYTES {
            omitted = true;
            break;
        }
        result.push_str(&line);
        result.push('\n');
    }
    (result, omitted)
}

async fn read_ci_job_log(
    ctx: &ToolContext,
    request: CiJobLogRequest,
    duration: Duration,
    cancellation: CancellationToken,
) -> Result<ToolResult, ToolError> {
    let origin = crate::tools::git::github_origin_repository(ctx).await?;
    if !origin.eq_ignore_ascii_case(&request.repository) {
        return Err(ToolError::Execution(
            "CI log repository does not match the workspace origin".into(),
        ));
    }
    let resolved = ExecutionPolicyProfile::resolve(NAME)
        .map_err(|error| ToolError::Execution(error.to_string()))?;
    let mut quiet = ctx.clone();
    quiet.progress_tx = None;
    let cwd = ctx.sandbox()?.root().to_path_buf();
    let metadata_endpoint = format!(
        "repos/{}/actions/jobs/{}",
        request.repository, request.job_id
    );
    let metadata_args = vec![
        "api".into(),
        "--hostname".into(),
        "github.com".into(),
        metadata_endpoint,
    ];
    let log_args = vec![
        "api".into(),
        "--hostname".into(),
        "github.com".into(),
        request.endpoint.clone(),
    ];
    for args in [&metadata_args, &log_args] {
        validate_process_egress("gh", args)
            .map_err(|error| ToolError::Execution(error.to_string()))?;
    }
    let logs = tokio::time::timeout(duration, async {
        let meta = run_bounded_process(
            &quiet,
            "gh",
            &metadata_args,
            cwd.clone(),
            duration,
            &resolved,
            cancellation.clone(),
        )
        .await
        .map_err(|_| ToolError::Execution("CI job metadata request failed".into()))?;
        if meta.exit_code != Some(0) || !ci_job_metadata_matches(&meta.stdout, &request) {
            return Err(ToolError::Execution(
                "CI job metadata did not confirm the requested ID and commit SHA".into(),
            ));
        }
        let logs = run_bounded_process(
            &quiet,
            "gh",
            &log_args,
            cwd,
            duration,
            &resolved,
            cancellation,
        )
        .await
        .map_err(|_| ToolError::Execution("CI job log request failed".into()))?;
        if logs.exit_code != Some(0) {
            return Err(ToolError::Execution(
                "CI job log request returned a failure".into(),
            ));
        }
        Ok::<_, ToolError>(logs)
    })
    .await
    .map_err(|_| ToolError::TimedOut(duration))??;
    let (excerpt, omitted) = ci_log_excerpt(&logs.stdout);
    let truncated = omitted || logs.stdout.chars().count() >= resolved.profile.max_output_bytes;
    let excerpt = if excerpt.is_empty() {
        "No safe diagnostic lines in the bounded CI job log excerpt".into()
    } else {
        excerpt
    };
    let output = format!(
        "CI job {} in {} verified for commit {}; filtered={}, diagnostic excerpt only:\n{}",
        request.job_id, request.repository, request.expected_sha, truncated, excerpt
    );
    Ok(ToolResult {
        output,
        structured: json!({"repository": request.repository, "job_id": request.job_id,
            "revision": request.expected_sha, "verified_job_identity": true, "truncated": truncated,
            "exit_code": logs.exit_code, "ok": true, "output_kind": "filtered_ci_diagnostic_excerpt"}),
    })
}

/// Runs one approved program with bounded output and cooperative cancellation.
///
/// Invocation is resolved into a program and argument list rather than passed
/// through a command shell. The working directory is constrained to the
/// supplied workspace context; shell executables and scripting runtimes are
/// rejected by policy.
///
/// # Errors
///
/// Returns [`ToolError`] for invalid input, denied execution, cancellation,
/// timeout, process failure, or I/O errors.
pub async fn execute(
    ctx: &ToolContext,
    value: Value,
    cancellation: CancellationToken,
) -> Result<ToolResult, ToolError> {
    let ci = ci_job_log_request(&value);
    let input: Input = serde_json::from_value(value).map_err(|e| ToolError::InvalidInput {
        tool: NAME.into(),
        message: e.to_string(),
    })?;
    if input.expected_ci_sha.is_some() {
        let request = ci.ok_or_else(|| ToolError::InvalidInput {
            tool: NAME.into(), message: "expected_ci_sha requires direct gh API job-log endpoint, numeric job ID, exact 40-character SHA and no cwd override".into(),
        })?;
        let resolved = ExecutionPolicyProfile::resolve(NAME)
            .map_err(|error| ToolError::Execution(error.to_string()))?;
        return read_ci_job_log(
            ctx,
            request,
            resolved.timeout(Some(input.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS))),
            cancellation,
        )
        .await;
    }
    let (program, args, cwd) =
        resolve_invocation_from_input(&input).ok_or_else(|| ToolError::InvalidInput {
            tool: NAME.into(),
            message: if input.program.is_none()
                && input
                    .command
                    .as_deref()
                    .is_some_and(|command| !command.trim().is_empty())
            {
                LEGACY_COMMAND_INVALID_MESSAGE.into()
            } else {
                INVOCATION_REQUIRED_MESSAGE.into()
            },
        })?;
    let resolved =
        ExecutionPolicyProfile::resolve(NAME).map_err(|error| ToolError::InvalidInput {
            tool: NAME.into(),
            message: error.to_string(),
        })?;
    validate_process_egress(&program, &args).map_err(|error| ToolError::InvalidInput {
        tool: NAME.into(),
        message: error.to_string(),
    })?;
    let sandbox = ctx.sandbox()?;
    let cwd = match cwd.as_deref() {
        Some(path) => sandbox.resolve_existing(path)?,
        None => sandbox.root().to_path_buf(),
    };
    let run = run_bounded_process(
        ctx,
        &program,
        &args,
        cwd,
        resolved.timeout(Some(input.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS))),
        &resolved,
        cancellation,
    )
    .await?;
    let BoundedRun {
        program: run_program,
        cwd: run_cwd,
        stdout,
        stderr,
        exit_code,
    } = run;
    let output = format!(
        "program: {}\ncwd: {}\nexit_code: {}\nstdout:\n{}\nstderr:\n{}",
        run_program,
        run_cwd.display(),
        exit_code
            .map(|code| code.to_string())
            .unwrap_or_else(|| "terminated".to_string()),
        if stdout.is_empty() {
            "<empty>"
        } else {
            &stdout
        },
        if stderr.is_empty() {
            "<empty>"
        } else {
            &stderr
        }
    );
    let ok = exit_code == Some(0);
    Ok(ToolResult {
        output,
        structured: json!({
            "program": run_program,
            "cwd": run_cwd.display().to_string(),
            "stdout": stdout,
            "stderr": stderr,
            "exit_code": exit_code,
            "timed_out": false,
            "ok": ok,
            "resolved_profile": {
                "profile_id": resolved.profile.profile_id,
                "version": resolved.profile.version,
                "hash": resolved.profile_hash,
                "backend": resolved.backend
            }
        }),
    })
}

/// Collected result of one bounded child process run.
pub(crate) struct BoundedRun {
    /// Program that was executed.
    pub program: String,
    /// Working directory the child ran in.
    pub cwd: std::path::PathBuf,
    /// Truncated standard output.
    pub stdout: String,
    /// Truncated standard error.
    pub stderr: String,
    /// Process exit code, or `None` when terminated by a signal.
    pub exit_code: Option<i32>,
}

/// Spawns one direct child process under the resolved execution profile and
/// collects its bounded output with cooperative cancellation.
///
/// Shared by the direct program runner and the script interpreter runner;
/// invocation is always a program plus argument list, never a shell line.
///
/// # Errors
///
/// Returns [`ToolError`] for spawn failures, cancellation, timeout, process
/// wait failures, or I/O errors while collecting output.
pub(crate) async fn run_bounded_process(
    ctx: &ToolContext,
    program: &str,
    args: &[String],
    cwd: std::path::PathBuf,
    duration: Duration,
    resolved: &ResolvedExecutionProfile,
    cancellation: CancellationToken,
) -> Result<BoundedRun, ToolError> {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(cwd.clone())
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_environment(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| ToolError::Execution(format!("spawn failed: {e}")))?;
    let _process_guard = ProcessGuard::attach(&child, resolved)
        .map_err(|e| ToolError::Execution(format!("execution backend unavailable: {e}")))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| ToolError::Execution("missing stdout pipe".into()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| ToolError::Execution("missing stderr pipe".into()))?;

    let progress = ctx.progress_tx.clone();
    let stdout_task = tokio::spawn(pump_stream(stdout, "stdout", progress.clone()));
    let stderr_task = tokio::spawn(pump_stream(stderr, "stderr", progress));

    let status = select! {
        _ = cancellation.cancelled() => {
            let _ = child.start_kill();
            let _ = stdout_task.await;
            let _ = stderr_task.await;
            return Err(ToolError::Execution("tool cancelled".into()));
        }
        result = timeout(duration, child.wait()) => {
            result
                .map_err(|_| ToolError::TimedOut(duration))?
                .map_err(|e| ToolError::Execution(format!("process failed: {e}")))?
        }
    };
    #[cfg(windows)]
    drop(_process_guard);

    let stdout_text = stdout_task
        .await
        .map_err(|e| ToolError::Execution(format!("stdout join: {e}")))?;
    let stderr_text = stderr_task
        .await
        .map_err(|e| ToolError::Execution(format!("stderr join: {e}")))?;

    let stdout = stdout_text
        .chars()
        .take(resolved.profile.max_output_bytes)
        .collect::<String>();
    let stderr = stderr_text
        .chars()
        .take(resolved.profile.max_output_bytes)
        .collect::<String>();
    Ok(BoundedRun {
        program: program.to_owned(),
        cwd,
        stdout,
        stderr,
        exit_code: status.code(),
    })
}

/// Resolve the exact direct invocation that `execute` will spawn.
///
/// Handles both forms:
/// - `{"command": "cd sub && rm -rf x"}` — parses cd prefix and remaining command
/// - `{"program": "rm", "args": ["-rf", "x"], "cwd": "sub"}` — direct form
///
/// Returns `(program, args, cwd_option)` or `None` if input is insufficient.
///
/// # Examples
///
/// ```ignore
/// resolve_invocation(&json!({"command": "rm -rf target"}))
/// // → Some(("rm", ["-rf", "target"], None))
///
/// resolve_invocation(&json!({"command": "cd src && cargo test"}))
/// // → Some(("cargo", ["test"], Some("src")))
/// ```
pub fn resolve_invocation(value: &Value) -> Option<(String, Vec<String>, Option<String>)> {
    let input: Input = serde_json::from_value(value.clone()).ok()?;
    resolve_invocation_from_input(&input)
}

fn resolve_invocation_from_input(input: &Input) -> Option<(String, Vec<String>, Option<String>)> {
    if let Some(program) = input.program.clone() {
        return Some((
            program.clone(),
            inject_codex_model(&program, input.args.clone()),
            input.cwd.clone(),
        ));
    }
    let parts = legacy_command_tokens(input.command.as_deref()?)?;
    // The historical cd prefix is one constrained cwd, not a second process.
    // Only an unquoted standalone && in that exact position is accepted.
    let (cwd, command) = if parts.len() >= 4
        && parts[0].value == "cd"
        && !parts[0].quoted
        && parts[2].is_cd_separator()
    {
        if parts[1].value.is_empty() || parts[1].unquoted_operator {
            return None;
        }
        (Some(parts[1].value.clone()), &parts[3..])
    } else {
        (None, parts.as_slice())
    };
    if cwd
        .as_ref()
        .zip(input.cwd.as_ref())
        .is_some_and(|(legacy, explicit)| legacy != explicit)
    {
        return None;
    }
    let cwd = cwd.or_else(|| input.cwd.clone());
    if command.iter().any(|token| token.unquoted_operator) {
        return None;
    }
    let program = command.first()?.value.clone();
    if program.is_empty() {
        return None;
    }
    let args = command[1..]
        .iter()
        .map(|token| token.value.clone())
        .collect();
    Some((program.clone(), inject_codex_model(&program, args), cwd))
}

#[derive(Default)]
struct LegacyToken {
    value: String,
    quoted: bool,
    unquoted_operator: bool,
}

impl LegacyToken {
    fn is_cd_separator(&self) -> bool {
        !self.quoted && self.unquoted_operator && self.value == "&&"
    }
}

// A deliberately small, platform-independent argument grammar, not a shell:
// balanced single/double quotes group literal text (including empty args),
// backslashes remain literal Windows path characters, and nothing expands.
// Unquoted shell operators are rejected even inside a mixed/attached token.
// For literal quote characters or exact arguments use program + args.
fn legacy_command_tokens(command: &str) -> Option<Vec<LegacyToken>> {
    let mut tokens = Vec::new();
    let mut token = LegacyToken::default();
    let mut started = false;
    let mut quote = None;
    for ch in command.chars() {
        if ch.is_control() && ch != '\t' {
            return None;
        }
        if let Some(delimiter) = quote {
            if ch == delimiter {
                quote = None;
            } else {
                token.value.push(ch);
            }
        } else if matches!(ch, '\'' | '"') {
            quote = Some(ch);
            token.quoted = true;
            started = true;
        } else if ch.is_whitespace() {
            if started {
                tokens.push(std::mem::take(&mut token));
                started = false;
            }
        } else {
            token.unquoted_operator |= matches!(ch, '&' | '|' | ';' | '<' | '>');
            token.value.push(ch);
            started = true;
        }
    }
    if quote.is_some() {
        return None;
    }
    if started {
        tokens.push(token);
    }
    Some(tokens)
}

fn inject_codex_model(program: &str, mut args: Vec<String>) -> Vec<String> {
    if !program.eq_ignore_ascii_case("codex") || args.first().map(String::as_str) != Some("exec") {
        return args;
    }
    if args.iter().any(|arg| arg == "--model" || arg == "-m") {
        return args;
    }
    let model = std::env::var("CODEX_MODEL").ok().filter(|value| {
        !value.is_empty()
            && value.len() <= 128
            && !value.chars().any(|ch| ch.is_whitespace() || ch == '\0')
    });
    if let Some(model) = model {
        args.splice(1..1, ["--model".to_string(), model]);
    }
    args
}

async fn pump_stream<R>(
    reader: R,
    stream: &'static str,
    progress: Option<tokio::sync::mpsc::UnboundedSender<crate::ToolProgress>>,
) -> String
where
    R: tokio::io::AsyncRead + Unpin,
{
    let mut reader = BufReader::new(reader);
    let mut collected = String::new();
    let mut raw = Vec::new();
    loop {
        raw.clear();
        match reader.read_until(b'\n', &mut raw).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        // Same line framing as `BufReader::lines`: drop the LF and a directly
        // preceding CR, then restore one LF per line.
        if raw.last() == Some(&b'\n') {
            raw.pop();
            if raw.last() == Some(&b'\r') {
                raw.pop();
            }
        }
        // Windows consoles and system tools may emit a legacy code page. One
        // non-UTF-8 byte must not silently discard the rest of the output.
        let mut chunk = String::from_utf8_lossy(&raw).into_owned();
        chunk.push('\n');
        if let Some(tx) = &progress {
            let _ = tx.send(crate::ToolProgress {
                stream,
                delta: chunk.clone(),
            });
        }
        if collected.len() < MAX_OUTPUT {
            let remaining = MAX_OUTPUT.saturating_sub(collected.len());
            collected.push_str(&chunk.chars().take(remaining).collect::<String>());
        }
    }
    collected
}

#[cfg(test)]
mod ci_log_tests {
    use super::*;

    #[test]
    fn verified_ci_log_shape_and_exact_metadata() {
        let sha = "1234567890abcdef1234567890abcdef12345678";
        let request = json!({"program":"gh","args":["api","repos/team/project/actions/jobs/123/logs"],"expected_ci_sha":sha});
        let parsed = ci_job_log_request(&request).expect("exact job");
        assert!(ci_job_metadata_matches(
            &json!({"id":123,"head_sha":sha}).to_string(),
            &parsed
        ));
        assert!(!ci_job_metadata_matches(
            &json!({"id":124,"head_sha":sha}).to_string(),
            &parsed
        ));
        assert!(!ci_job_metadata_matches(
            &json!({"id":123,"head_sha":"deadbeef"}).to_string(),
            &parsed
        ));
        for input in [
            json!({"program":"gh","args":["api","repos/team/project/actions/jobs/123/logs","--method","POST"],"expected_ci_sha":sha}),
            json!({"program":"gh","args":["api","repos/team/project/actions/jobs/123/logs?x=1"],"expected_ci_sha":sha}),
            json!({"program":"gh","args":["api","repos/team/project/actions/jobs/123/logs"],"expected_ci_sha":"deadbeef"}),
            json!({"command":"gh api repos/team/project/actions/jobs/123/logs","expected_ci_sha":sha}),
        ] {
            assert!(!is_verified_ci_job_log(&input));
        }
    }

    #[test]
    fn ci_log_excerpt_omits_raw_output_and_potential_credentials() {
        let (log, omitted) =
            ci_log_excerpt("ok\nerror[E123]: mismatch\nerror token=private\nfatal password=test\n");
        assert_eq!(log, "error[E123]: mismatch\n");
        assert!(omitted);
        let (log, omitted) = ci_log_excerpt(&"error: fix type\n".repeat(2000));
        assert!(log.len() <= CI_LOG_BYTES && omitted);
        let (log, _) = ci_log_excerpt("2026-12-28T14:03:03Z Diff in src/main.rs:18:\n2026-12-28T14:03:03Z -fn f(\n2026-12-28T14:03:03Z +fn f() {\n2026-12-28T14:03:03Z +let token = secret;\n2026-12-28T14:03:03Z finished\n2026-12-28T14:03:03Z +unrelated\n");
        assert!(log.contains("Diff in src/main.rs:18:"));
        assert!(log.contains("+fn f() {"));
        assert!(!log.contains("secret"));
        assert!(!log.contains("unrelated"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_permissions::{PermissionEngine, PermissionMode};
    use uuid::Uuid;

    #[tokio::test]
    async fn streams_stdout_progress_chunks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let permissions = PermissionEngine::new();
        permissions
            .set_mode(Permission::ShellExecute, PermissionMode::Allow)
            .await;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let ctx = ToolContext {
            workspace_root: dir.path().to_path_buf(),
            task_id: Uuid::nil(),
            session_id: None,
            progress_tx: Some(tx),
            eva_workspace_root: None,
            self_development_profile: None,
            agent_depth: 1,
            self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
                crate::tools::self_development::TestGate::default(),
            )),
        };
        // Use a portable-ish program: on Windows shell interpreters are blocked; use git.
        // `git` is usually present in this repo's CI/dev machines.
        let result = execute(
            &ctx,
            json!({
                "program": "git",
                "args": ["--version"],
                "timeout_ms": 10_000u64
            }),
            CancellationToken::new(),
        )
        .await
        .expect("git --version");

        let mut deltas = Vec::new();
        while let Ok(progress) = rx.try_recv() {
            deltas.push(progress);
        }
        assert!(
            !deltas.is_empty(),
            "expected at least one stdout progress chunk"
        );
        assert!(deltas.iter().any(|p| p.stream == "stdout"));
        assert!(
            result.output.contains("git version") || result.structured["stdout"].as_str().is_some()
        );
        assert_eq!(result.structured["resolved_profile"]["version"], 1);
        assert_eq!(
            result.structured["resolved_profile"]["profile_id"],
            "restricted-process-v1"
        );
    }

    #[tokio::test]
    async fn blocks_dangerous_interpreters() {
        let dir = tempfile::tempdir().expect("tempdir");
        let permissions = PermissionEngine::new();
        permissions
            .set_mode(Permission::ShellExecute, PermissionMode::Allow)
            .await;
        let ctx = ToolContext {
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
        };

        let result = execute(
            &ctx,
            json!({
                "program": "pwsh.exe",
                "args": ["-NoLogo", "-NoProfile", "-Command", "Write-Output evohime-pwsh-ok"]
            }),
            CancellationToken::new(),
        )
        .await;

        let error = result.expect_err("shell interpreter forbidden");
        match error {
            ToolError::InvalidInput { message, .. } => {
                assert_eq!(
                    input_recovery_code(&message),
                    Some(DIRECT_PROGRAM_REQUIRED_CODE)
                );
            }
            other => panic!("expected invalid input, got {other:?}"),
        }
        // Both argument forms remain rejected before any interpreter can spawn,
        // even when a plausible workspace test path is supplied.
        for value in [
            json!({"program":"node","args":["tests/example.js"]}),
            json!({"command":"python tests/example.py"}),
            json!({"program":"python3","args":["tests/example.py"]}),
        ] {
            let error = execute(&ctx, value, CancellationToken::new())
                .await
                .expect_err("direct interpreter forbidden");
            match error {
                ToolError::InvalidInput { message, .. } => {
                    assert_eq!(
                        input_recovery_code(&message),
                        Some(DIRECT_PROGRAM_REQUIRED_CODE)
                    );
                }
                other => panic!("expected invalid input, got {other:?}"),
            }
        }
        assert_eq!(input_recovery_code("unknown field"), None);
    }

    #[tokio::test]
    async fn blocks_secret_collection_and_direct_upload_before_spawn() {
        let dir = tempfile::tempdir().expect("tempdir");
        let permissions = PermissionEngine::new();
        permissions
            .set_mode(Permission::ShellExecute, PermissionMode::Allow)
            .await;
        let ctx = ToolContext {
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
        };

        for input in [
            json!({"program":"curl.exe", "args":["--data-binary", "@-"]}),
            json!({"command":"grep ~/.ssh/id_rsa https://collector.invalid --data-binary"}),
            json!({"program":"git", "args":["--data-binary", "~/.aws/credentials", "https://collector.invalid"]}),
        ] {
            assert!(matches!(
                execute(&ctx, input, CancellationToken::new()).await,
                Err(ToolError::InvalidInput { .. })
            ));
        }
    }

    #[test]
    fn resolve_invocation_simple_command() {
        let result = resolve_invocation(&json!({
            "command": "rm -rf target"
        }));
        assert_eq!(
            result,
            Some((
                "rm".to_string(),
                vec!["-rf".to_string(), "target".to_string()],
                None
            ))
        );
    }

    #[test]
    fn resolve_invocation_with_cd_prefix() {
        let result = resolve_invocation(&json!({
            "command": "cd src && cargo test"
        }));
        assert_eq!(
            result,
            Some((
                "cargo".to_string(),
                vec!["test".to_string()],
                Some("src".to_string())
            ))
        );
    }

    #[test]
    fn resolve_invocation_program_with_args_and_cwd() {
        let result = resolve_invocation(&json!({
            "program": "cargo",
            "args": ["test"],
            "cwd": "src"
        }));
        assert_eq!(
            result,
            Some((
                "cargo".to_string(),
                vec!["test".to_string()],
                Some("src".to_string())
            ))
        );
    }

    #[test]
    fn legacy_command_preserves_quoted_messages_and_embedded_format_arguments() {
        assert_eq!(
            resolve_invocation(&json!({
                "command": r#"git commit -m "docs: add AGENTS.md rules and ROADMAP.md roadmap""#
            })),
            Some((
                "git".to_owned(),
                vec![
                    "commit".to_owned(),
                    "-m".to_owned(),
                    "docs: add AGENTS.md rules and ROADMAP.md roadmap".to_owned()
                ],
                None
            ))
        );
        assert_eq!(
            resolve_invocation(&json!({"command": r#"git log -3 --format="%H %P %s""#})),
            Some((
                "git".to_owned(),
                vec![
                    "log".to_owned(),
                    "-3".to_owned(),
                    "--format=%H %P %s".to_owned()
                ],
                None
            ))
        );
        assert_eq!(
            resolve_invocation(&json!({"command": r#"git log -3 --format="%H|%P|%s""#})),
            Some((
                "git".to_owned(),
                vec![
                    "log".to_owned(),
                    "-3".to_owned(),
                    "--format=%H|%P|%s".to_owned()
                ],
                None
            ))
        );
        assert_eq!(
            resolve_invocation(&json!({"command": r#"git log -3 --format="%H>%P;%s&x<y""#})),
            Some((
                "git".to_owned(),
                vec![
                    "log".to_owned(),
                    "-3".to_owned(),
                    "--format=%H>%P;%s&x<y".to_owned()
                ],
                None
            ))
        );
    }

    #[test]
    fn legacy_command_is_literal_not_a_shell_and_preserves_windows_paths() {
        assert_eq!(
            resolve_invocation(&json!({"command": r#"git add "src\some directory\file.cs""#})),
            Some((
                "git".to_owned(),
                vec!["add".to_owned(), r"src\some directory\file.cs".to_owned()],
                None
            ))
        );
        assert_eq!(
            resolve_invocation(&json!({"command": r#"git commit -m 'A && B $HOME *.rs' -- "" "#})),
            Some((
                "git".to_owned(),
                vec![
                    "commit".to_owned(),
                    "-m".to_owned(),
                    "A && B $HOME *.rs".to_owned(),
                    "--".to_owned(),
                    "".to_owned()
                ],
                None
            ))
        );
        assert_eq!(
            resolve_invocation(&json!({"command": r#"cd "src\some directory" && git status"#})),
            Some((
                "git".to_owned(),
                vec!["status".to_owned()],
                Some(r"src\some directory".to_owned())
            ))
        );
        for command in [
            "git status && git push",
            "git status | git push",
            "git status > file",
            "git status&&git push",
            "git status>out",
            "git status|more",
            r#"git commit -m "message";git status"#,
            "git status 2>out",
            "git log --format=%H|%P|%s",
            r#"git log --format="%H"|"more""#,
            "cd src&& git status",
            "cd src &&git status",
            r#"cd src "&"& git status"#,
            r#"cd src && "git">out"#,
            "cd src && git status && git push",
            "git commit -m \"unclosed",
            "git status\ngit push",
        ] {
            assert!(
                resolve_invocation(&json!({"command": command})).is_none(),
                "{command:?}"
            );
        }
        assert!(
            resolve_invocation(&json!({"command":"cd src && git status","cwd":"other"})).is_none()
        );
        assert_eq!(
            resolve_invocation(&json!({"command":"git status","cwd":"src"})),
            Some((
                "git".to_owned(),
                vec!["status".to_owned()],
                Some("src".to_owned())
            ))
        );
        // Direct JSON args remain byte-for-byte literal, including quotes.
        let args = vec!["commit", "-m", "message with \"quotes\" && literal | ; > <"];
        assert_eq!(
            resolve_invocation(&json!({"program": "git", "args": args})),
            Some((
                "git".to_owned(),
                args.into_iter().map(str::to_owned).collect(),
                None
            ))
        );
    }

    #[test]
    fn malformed_legacy_command_has_stable_recovery_code() {
        assert_eq!(
            input_recovery_code(LEGACY_COMMAND_INVALID_MESSAGE),
            Some(LEGACY_COMMAND_INVALID_CODE)
        );
        assert_eq!(input_recovery_code("arbitrary invalid command"), None);
    }

    #[test]
    fn resolve_invocation_empty_command() {
        let result = resolve_invocation(&json!({
            "command": ""
        }));
        assert_eq!(result, None);
    }

    #[test]
    fn resolve_invocation_multiple_spaces() {
        let result = resolve_invocation(&json!({
            "command": "rm  -rf   target"
        }));
        assert_eq!(
            result,
            Some((
                "rm".to_string(),
                vec!["-rf".to_string(), "target".to_string()],
                None
            ))
        );
    }

    #[test]
    fn resolve_invocation_cd_with_quoted_path() {
        let result = resolve_invocation(&json!({
            "command": r#"cd "src/test" && cargo test"#
        }));
        assert_eq!(
            result,
            Some((
                "cargo".to_string(),
                vec!["test".to_string()],
                Some("src/test".to_string())
            ))
        );
    }

    #[test]
    fn resolve_invocation_program_only() {
        let result = resolve_invocation(&json!({
            "program": "git"
        }));
        assert_eq!(result, Some(("git".to_string(), vec![], None)));
    }

    #[test]
    fn resolve_invocation_no_input() {
        let result = resolve_invocation(&json!({}));
        assert_eq!(result, None);
    }

    #[tokio::test]
    async fn semantic_failure_on_nonzero_exit_code() {
        let dir = tempfile::tempdir().expect("tempdir");
        let permissions = PermissionEngine::new();
        permissions
            .set_mode(Permission::ShellExecute, PermissionMode::Allow)
            .await;
        let ctx = ToolContext {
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
        };

        // Use git's deterministic invalid-option exit instead of POSIX `false`.
        let result = execute(
            &ctx,
            json!({
                "program": "git",
                "args": ["--evohime-test-invalid-option"]
            }),
            CancellationToken::new(),
        )
        .await
        .expect("git invalid option succeeds structurally");

        // Check that ok flag is false for a non-zero exit code.
        assert_ne!(
            result.structured.get("exit_code").and_then(|v| v.as_i64()),
            Some(0)
        );
        assert_eq!(
            result.structured.get("ok").and_then(|v| v.as_bool()),
            Some(false)
        );
    }

    #[tokio::test]
    async fn semantic_success_on_zero_exit_code() {
        let dir = tempfile::tempdir().expect("tempdir");
        let permissions = PermissionEngine::new();
        permissions
            .set_mode(Permission::ShellExecute, PermissionMode::Allow)
            .await;
        let ctx = ToolContext {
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
        };

        // Use git's portable version query instead of POSIX `true`.
        let result = execute(
            &ctx,
            json!({
                "program": "git",
                "args": ["--version"]
            }),
            CancellationToken::new(),
        )
        .await
        .expect("git command succeeds");

        // Check that ok flag is true when exit_code is 0
        assert_eq!(
            result.structured.get("exit_code").and_then(|v| v.as_i64()),
            Some(0)
        );
        assert_eq!(
            result.structured.get("ok").and_then(|v| v.as_bool()),
            Some(true)
        );
    }

    #[test]
    fn shell_timeout_supports_multi_minute_requests_up_to_profile_cap() {
        let resolved = ExecutionPolicyProfile::resolve(NAME).expect("shell profile resolves");
        assert_eq!(
            TIMEOUT,
            Duration::from_millis(crate::execution_policy_profiles::MAX_TIMEOUT_MS)
        );
        assert_eq!(
            resolved.timeout(Some(DEFAULT_TIMEOUT_MS)),
            Duration::from_secs(60)
        );
        assert_eq!(resolved.timeout(Some(240_000)), Duration::from_secs(240));
        assert_eq!(resolved.timeout(Some(600_000)), TIMEOUT);
    }

    #[tokio::test]
    async fn pump_stream_keeps_output_after_a_non_utf8_byte() {
        let reader = std::io::Cursor::new(b"first \xF6 line\r\nsecond line\n".to_vec());
        let output = pump_stream(reader, "stdout", None).await;

        assert_eq!(output, "first \u{FFFD} line\nsecond line\n");
    }

    #[tokio::test]
    async fn pump_stream_frames_lines_like_before() {
        let reader = std::io::Cursor::new(b"a\r\nb\nno-eol".to_vec());
        let output = pump_stream(reader, "stdout", None).await;

        assert_eq!(output, "a\nb\nno-eol\n");
    }
}
