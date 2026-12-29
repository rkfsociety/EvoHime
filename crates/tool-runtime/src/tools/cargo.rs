use crate::{ToolContext, ToolError, ToolResult};
use evohime_permissions::Permission;
use serde::Deserialize;
use serde_json::{json, Value};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

const MAX_CARGO_OUTPUT_BYTES: usize = 1024 * 1024;

// ============================================================================
// cargo_build: Build Rust project
// ============================================================================

/// Registry identifier for the Cargo build action.
pub const BUILD_NAME: &str = "cargo_build";
/// Human-readable description shown for the Cargo build action.
pub const BUILD_DESCRIPTION: &str =
    "Build Rust project (cargo build). Use instead of bash with 'cargo build'.";
/// Permission required before invoking Cargo build.
pub const BUILD_PERMISSIONS: &[Permission] = &[Permission::ShellExecute];
/// Maximum time allowed for a Cargo build invocation.
pub const BUILD_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Deserialize)]
struct BuildInput {
    #[serde(default)]
    release: bool,
    #[serde(default)]
    package: Option<String>,
    #[serde(default)]
    features: Option<String>,
}

/// Runs `cargo build` in the task workspace with optional release, package, and feature flags.
///
/// Returns bounded stdout on success and a [`ToolError::Execution`] containing bounded stderr
/// when Cargo exits unsuccessfully.
pub async fn build(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: BuildInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: BUILD_NAME.to_string(),
        message: e.to_string(),
    })?;

    let mut cmd = Command::new("cargo");
    cmd.arg("build");

    if opts.release {
        cmd.arg("--release");
    }

    if let Some(pkg) = opts.package {
        cmd.arg("-p").arg(pkg);
    }

    if let Some(features) = opts.features {
        cmd.arg("--features").arg(features);
    }

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_command(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("cargo build failed: {e}")))?;

    let stdout = bounded_text(&output.stdout);
    let stderr = bounded_text(&output.stderr);

    if !output.status.success() {
        return Err(ToolError::Execution(format!(
            "cargo build failed:\n{}",
            stderr
        )));
    }

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "build",
            "release": opts.release,
            "success": true
        }),
    })
}

// ============================================================================
// cargo_test: Run tests
// ============================================================================

/// Registry identifier for the Cargo test action.
pub const TEST_NAME: &str = "cargo_test";
/// Human-readable description shown for the Cargo test action.
pub const TEST_DESCRIPTION: &str =
    "Run Rust tests (cargo test). Use instead of bash with 'cargo test'.";
/// Permission required before invoking Cargo test.
pub const TEST_PERMISSIONS: &[Permission] = &[Permission::ShellExecute];
/// Maximum time allowed for a Cargo test invocation.
pub const TEST_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Deserialize)]
struct TestInput {
    #[serde(default)]
    test_name: Option<String>,
    #[serde(default)]
    package: Option<String>,
    #[serde(default)]
    lib: bool,
    #[serde(default)]
    doc: bool,
}

/// Runs `cargo test` in the task workspace with optional package, target, doc, and test filters.
///
/// A non-zero Cargo exit status is represented in the returned result's `success` field and
/// captured output rather than as a tool execution error.
pub async fn test(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: TestInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: TEST_NAME.to_string(),
        message: e.to_string(),
    })?;

    let mut cmd = Command::new("cargo");
    cmd.arg("test");

    if let Some(pkg) = opts.package {
        cmd.arg("-p").arg(pkg);
    }

    if opts.lib {
        cmd.arg("--lib");
    }

    if opts.doc {
        cmd.arg("--doc");
    }

    if let Some(test) = opts.test_name {
        cmd.arg(test);
    }

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_command(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("cargo test failed: {e}")))?;

    let stdout = bounded_text(&output.stdout);
    let stderr = bounded_text(&output.stderr);

    let success = output.status.success();

    Ok(ToolResult {
        output: if success {
            stdout.clone()
        } else {
            stderr.clone()
        },
        structured: json!({
            "action": "test",
            "success": success,
            "stdout": stdout,
            "stderr": stderr
        }),
    })
}

// ============================================================================
// cargo_fmt: Format code
// ============================================================================

/// Registry identifier for the Cargo formatting action.
pub const FMT_NAME: &str = "cargo_fmt";
/// Human-readable description shown for the Cargo formatting action.
pub const FMT_DESCRIPTION: &str =
    "Check Rust workspace formatting (cargo fmt --all -- --check, no build/tests) by default. Set check=false only to explicitly format the entire workspace with write permission. Use instead of bash.";
/// Permission required because formatting may write workspace files.
pub const FMT_PERMISSIONS: &[Permission] = &[Permission::FilesystemWrite];
/// Maximum time allowed for a formatting invocation.
pub const FMT_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Deserialize)]
struct FmtInput {
    #[serde(default = "default_fmt_check")]
    check: bool,
}

fn default_fmt_check() -> bool {
    true
}

fn fmt_args(check: bool) -> &'static [&'static str] {
    if check {
        &["fmt", "--all", "--", "--check"]
    } else {
        &["fmt", "--all"]
    }
}

/// Runs `cargo fmt` in the task workspace, optionally checking without modifying files.
///
/// In check mode, formatting differences are returned as [`ToolError::Execution`].
pub async fn fmt(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: FmtInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: FMT_NAME.to_string(),
        message: e.to_string(),
    })?;

    let mut cmd = Command::new("cargo");
    cmd.args(fmt_args(opts.check));
    // Formatting must not implicitly install a missing rustup toolchain.
    cmd.env("RUSTUP_AUTO_INSTALL", "0");

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_command(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("cargo fmt failed: {e}")))?;

    fmt_result(
        opts.check,
        output.status.success(),
        &bounded_text(&output.stdout),
        &bounded_text(&output.stderr),
    )
}

fn fmt_result(
    check: bool,
    success: bool,
    stdout: &str,
    stderr: &str,
) -> Result<ToolResult, ToolError> {
    if !success {
        // Rustfmt reports formatting diffs on stdout and missing toolchain or
        // parse errors on stderr. A nonzero mutation exit is also a failure.
        return Err(ToolError::Execution(format!(
            "Rust formatting failed or rustfmt is unavailable (no build/tests).\n{stdout}\n{stderr}"
        )));
    }

    Ok(ToolResult {
        output: if check {
            "Code is properly formatted".to_string()
        } else {
            "Code formatted".to_string()
        },
        structured: json!({
            "action": "fmt",
            "check": check,
            "success": true,
            "exit_code": 0
        }),
    })
}

// ============================================================================
// cargo_clippy: Linting
// ============================================================================

/// Registry identifier for the Clippy action.
pub const CLIPPY_NAME: &str = "cargo_clippy";
/// Human-readable description shown for the Clippy action.
pub const CLIPPY_DESCRIPTION: &str =
    "Run Rust linter (cargo clippy). Use instead of bash with 'cargo clippy'.";
/// Permission required before invoking Clippy.
pub const CLIPPY_PERMISSIONS: &[Permission] = &[Permission::ShellExecute];
/// Maximum time allowed for a Clippy invocation.
pub const CLIPPY_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Deserialize)]
struct ClippyInput {
    #[serde(default)]
    package: Option<String>,
    #[serde(default)]
    all_targets: bool,
}

/// Runs Clippy in the task workspace and treats lint failures as tool execution errors.
pub async fn clippy(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: ClippyInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: CLIPPY_NAME.to_string(),
        message: e.to_string(),
    })?;

    let mut cmd = Command::new("cargo");
    cmd.arg("clippy");

    if let Some(pkg) = opts.package {
        cmd.arg("-p").arg(pkg);
    }

    if opts.all_targets {
        cmd.arg("--all-targets");
    }

    cmd.arg("--");
    cmd.arg("-D").arg("warnings");

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_command(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("cargo clippy failed: {e}")))?;

    let stdout = bounded_text(&output.stdout);
    let stderr = bounded_text(&output.stderr);

    if !output.status.success() {
        return Err(ToolError::Execution(format!(
            "clippy linting found issues:\n{}",
            stderr
        )));
    }

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "clippy",
            "success": true
        }),
    })
}

// ============================================================================
// cargo_check: Type-check without building
// ============================================================================

/// Registry identifier for the Cargo check action.
pub const CHECK_NAME: &str = "cargo_check";
/// Human-readable description shown for the Cargo check action.
pub const CHECK_DESCRIPTION: &str =
    "Type-check Rust code without building (cargo check). Use instead of bash with 'cargo check'.";
/// Permission required before invoking Cargo check.
pub const CHECK_PERMISSIONS: &[Permission] = &[Permission::ShellExecute];
/// Maximum time allowed for a Cargo check invocation.
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Deserialize)]
struct CheckInput {
    #[serde(default)]
    package: Option<String>,
}

/// Runs `cargo check` in the task workspace, optionally limited to one package.
///
/// Returns bounded compiler output on success and a tool execution error on a non-zero exit.
pub async fn check(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: CheckInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: CHECK_NAME.to_string(),
        message: e.to_string(),
    })?;

    let mut cmd = Command::new("cargo");
    cmd.arg("check");

    if let Some(pkg) = opts.package {
        cmd.arg("-p").arg(pkg);
    }

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_command(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("cargo check failed: {e}")))?;

    let stdout = bounded_text(&output.stdout);
    let stderr = bounded_text(&output.stderr);

    if !output.status.success() {
        return Err(ToolError::Execution(format!(
            "cargo check failed:\n{}",
            stderr
        )));
    }

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "check",
            "success": true
        }),
    })
}

struct BoundedCommandOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

async fn run_bounded_command(command: &mut Command) -> std::io::Result<BoundedCommandOutput> {
    command
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let _process_guard =
        crate::execution_policy_profiles::ProcessGuard::attach_process_tree(&mut child)?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("cargo stdout unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("cargo stderr unavailable"))?;
    let mut stdout_reader = tokio::io::BufReader::new(stdout);
    let mut stderr_reader = tokio::io::BufReader::new(stderr);
    let stdout = read_bounded(&mut stdout_reader);
    let stderr = read_bounded(&mut stderr_reader);
    let status = child.wait();
    let (stdout, stderr, status) = tokio::join!(stdout, stderr, status);
    Ok(BoundedCommandOutput {
        status: status?,
        stdout: stdout?,
        stderr: stderr?,
    })
}

async fn read_bounded<R: tokio::io::AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::with_capacity(MAX_CARGO_OUTPUT_BYTES.min(16 * 1024));
    let mut chunk = [0_u8; 16 * 1024];
    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        if output.len() <= MAX_CARGO_OUTPUT_BYTES {
            output.extend_from_slice(&chunk[..read.min(MAX_CARGO_OUTPUT_BYTES + 1 - output.len())]);
        }
    }
    Ok(output)
}

fn bounded_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_CARGO_OUTPUT_BYTES)]).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn rustfmt_defaults_to_ci_check_and_never_reports_failed_format_as_success() {
        let options: FmtInput = serde_json::from_value(json!({})).unwrap();
        assert!(options.check);
        assert_eq!(fmt_args(options.check), &["fmt", "--all", "--", "--check"]);
        let explicit: FmtInput = serde_json::from_value(json!({"check":false})).unwrap();
        assert!(!explicit.check);
        assert_eq!(fmt_args(explicit.check), &["fmt", "--all"]);
        for check in [true, false] {
            let error = fmt_result(check, false, "format diff", "missing rustfmt").unwrap_err();
            let message = error.to_string();
            assert!(message.contains("format diff"));
            assert!(message.contains("missing rustfmt"));
        }
        let result = fmt_result(true, true, "", "").unwrap();
        assert_eq!(result.structured["success"], true);
        assert_eq!(result.structured["exit_code"], 0);
    }

    #[tokio::test]
    async fn cargo_check_rejects_invalid_input_and_reports_manifest_failure() {
        let dir = tempfile::tempdir().expect("isolated cargo fixture");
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

        let error = check(&ctx, json!({"package": 123})).await.unwrap_err();
        assert!(matches!(
            error,
            ToolError::InvalidInput { tool, .. } if tool == CHECK_NAME
        ));

        // This fixture fails during manifest parsing, before dependency
        // resolution or compilation. Never run cargo check against the
        // repository that is currently executing the test suite.
        std::fs::write(dir.path().join("Cargo.toml"), "[package\n").unwrap();
        let error = check(&ctx, json!({})).await.unwrap_err();
        assert!(matches!(&error, ToolError::Execution(_)));
        let message = error.to_string();
        assert!(message.contains("cargo check failed:\n"), "{message}");
        assert!(message.contains("Cargo.toml"), "{message}");
    }

    #[tokio::test]
    async fn cargo_reader_keeps_output_bounded() {
        let (mut writer, mut reader) = tokio::io::duplex(64);
        let payload = vec![b'x'; MAX_CARGO_OUTPUT_BYTES + 1_024];
        let writer_task = tokio::spawn(async move {
            tokio::io::AsyncWriteExt::write_all(&mut writer, &payload)
                .await
                .unwrap();
            tokio::io::AsyncWriteExt::shutdown(&mut writer)
                .await
                .unwrap();
        });
        let output = read_bounded(&mut reader).await.unwrap();
        writer_task.await.unwrap();
        assert_eq!(output.len(), MAX_CARGO_OUTPUT_BYTES + 1);
        assert_eq!(bounded_text(&output).len(), MAX_CARGO_OUTPUT_BYTES);
    }

    #[tokio::test]
    async fn cargo_bounded_command_timeout_kills_child() {
        crate::tools::assert_timeout_terminates_child(|mut cmd| async move {
            run_bounded_command(&mut cmd).await
        })
        .await;
    }
}
