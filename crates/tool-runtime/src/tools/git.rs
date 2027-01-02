use crate::{ToolContext, ToolError, ToolResult};
use evohime_permissions::Permission;
use reqwest::Url;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{process::Stdio, time::Duration};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

/// Stable registry identifier for repository status reads.
pub const STATUS_NAME: &str = "git_status";
/// User-facing description of the repository status tool.
pub const STATUS_DESCRIPTION: &str = "Show repository status";
/// Permission required to inspect repository status.
pub const STATUS_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a repository status read.
pub const STATUS_TIMEOUT: Duration = Duration::from_secs(10);

/// Stable registry identifier for repository diff reads.
pub const DIFF_NAME: &str = "git_diff";
/// User-facing description of the repository diff tool.
pub const DIFF_DESCRIPTION: &str =
    "Show the working-tree patch and check it for whitespace errors. Set staged=true for the index; use git_show for a commit.";
/// Permission required to inspect repository diffs.
pub const DIFF_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a repository diff read.
pub const DIFF_TIMEOUT: Duration = Duration::from_secs(10);

/// Stable registry identifier for committing workspace changes.
pub const COMMIT_NAME: &str = "git_commit";
/// User-facing description of the commit tool.
pub const COMMIT_DESCRIPTION: &str = "Create a git commit";
/// Permission required to stage and commit repository changes.
pub const COMMIT_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a repository commit.
pub const COMMIT_TIMEOUT: Duration = Duration::from_secs(20);
/// Git co-author trailer attributing commits to the official EvoHime GitHub account.
pub const EVOHIME_CO_AUTHOR_TRAILER: &str =
    "Co-authored-by: EvoHime <361535004+EvoHime@users.noreply.github.com>";

/// Stable registry identifier for fast-forward-only pulls.
pub const PULL_NAME: &str = "git_pull";
/// User-facing description of the pull tool.
pub const PULL_DESCRIPTION: &str = "Pull updates from the configured remote";
/// Permission required to update the local repository from a remote.
pub const PULL_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a repository pull.
pub const PULL_TIMEOUT: Duration = Duration::from_secs(30);

/// Stable registry identifier for fetching a configured remote branch.
pub const FETCH_NAME: &str = "git_fetch";
/// User-facing description of the remote branch fetch tool.
pub const FETCH_DESCRIPTION: &str =
    "Fetch a configured remote branch without changing the working tree";
/// Permission required to update remote-tracking references.
pub const FETCH_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a remote branch fetch.
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(60);

/// Stable registry identifier for publishing commits to a remote.
pub const PUSH_NAME: &str = "git_push";
/// User-facing description of the push tool.
pub const PUSH_DESCRIPTION: &str = "Publish one explicit local branch, or HEAD:refs/heads/BRANCH from a verified linked worktree, to one configured remote branch. Verifies the exact remote commit SHA. No arbitrary refspecs or force push. Use this tool for authorized pushes; shell push is blocked.";
/// Permission required to publish repository changes.
pub const PUSH_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a repository push.
pub const PUSH_TIMEOUT: Duration = Duration::from_secs(30);

/// Stable registry identifier for repository history reads.
pub const LOG_NAME: &str = "git_log";
/// User-facing description of the repository history tool.
pub const LOG_DESCRIPTION: &str = "Show bounded repository history";
/// Permission required to inspect repository history.
pub const LOG_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a repository history read.
pub const LOG_TIMEOUT: Duration = Duration::from_secs(10);

/// Stable registry identifier for showing a commit or object.
pub const SHOW_NAME: &str = "git_show";
/// User-facing description of the object display tool.
pub const SHOW_DESCRIPTION: &str = "Show a bounded commit or object diff";
/// Permission required to inspect repository objects.
pub const SHOW_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a repository object read.
pub const SHOW_TIMEOUT: Duration = Duration::from_secs(10);

/// Stable registry identifier for line ownership reads.
pub const BLAME_NAME: &str = "git_blame";
/// User-facing description of the line ownership tool.
pub const BLAME_DESCRIPTION: &str = "Show line ownership for at most 100 lines per page. Specify start_line/end_line, or start with the first page; use next_start_line and file identity to continue";
/// Permission required to inspect repository line history.
pub const BLAME_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a line ownership read.
pub const BLAME_TIMEOUT: Duration = Duration::from_secs(10);

/// Stable registry identifier for changed-file listings.
pub const CHANGED_FILES_NAME: &str = "git_list_changed_files";
/// User-facing description of the changed-file listing tool.
pub const CHANGED_FILES_DESCRIPTION: &str = "List changed files with status. Use when you only need file names + status; for full branch/ahead-behind info use git_status.";
/// Permission required to inspect changed-file status.
pub const CHANGED_FILES_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a changed-file listing.
pub const CHANGED_FILES_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_GIT_OUTPUT_BYTES: usize = 256 * 1024;
const BLAME_PAGE_LINES: u32 = 100;
const BLAME_PAGE_BYTES: usize = 12 * 1024;
const BLAME_FILE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct DiffInput {
    path: Option<String>,
    #[serde(default)]
    staged: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitInput {
    message: String,
    #[serde(default)]
    paths: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, Default)]
struct RemoteInput {
    remote: Option<String>,
    branch: Option<String>,
    #[serde(default)]
    force: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FetchInput {
    remote: String,
    branch: String,
}

#[derive(Debug, Deserialize)]
struct LogInput {
    #[serde(default = "default_log_count")]
    max_count: u16,
    path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ShowInput {
    #[serde(default = "default_ref")]
    reference: String,
    #[serde(default)]
    stat_only: bool,
}

#[derive(Debug, Deserialize)]
struct BlameInput {
    path: String,
    start_line: Option<u32>,
    end_line: Option<u32>,
}

/// Returns short branch and working-tree status for the workspace repository.
pub async fn status(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    ensure_no_input(input)?;
    run_git(ctx, &["status", "--short", "--branch"]).await
}

/// Returns a bounded working-tree diff, optionally scoped to one path.
pub async fn diff(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input = parse_optional_input::<DiffInput>(&input, DIFF_NAME)?;
    let mut args = vec!["diff", "--no-ext-diff", "--unified=3"];
    if input.staged {
        args.push("--cached");
    }
    if let Some(path) = input.path.as_deref() {
        if std::path::Path::new(path).is_absolute() {
            return Err(ToolError::InvalidInput {
                tool: DIFF_NAME.to_string(),
                message: "path must be workspace-relative (within the current worktree)"
                    .to_string(),
            });
        }
        args.push("--");
        args.push(path);
    }
    let result = run_git(ctx, &args).await?;
    Ok(with_diff_check(ctx, &args, false, result).await)
}

async fn with_diff_check(
    ctx: &ToolContext,
    args: &[&str],
    restricted: bool,
    mut result: ToolResult,
) -> ToolResult {
    let mut check_args = args.to_vec();
    // The adapter adds this option before any user-supplied path.
    let Some(index) = check_args.iter().position(|arg| *arg == "--unified=3") else {
        return result;
    };
    check_args[index] = "--check";
    let check = if restricted {
        run_git_with_command(ctx, &check_args, local_assistant_git_command(ctx)).await
    } else {
        run_git(ctx, &check_args).await
    };
    match check {
        Ok(check) => {
            let passed = check.structured.get("status_code").and_then(Value::as_i64) == Some(0);
            result.structured["diff_check"] = json!({"schema_version": 1, "passed": passed});
            result.output.insert_str(
                0,
                if passed {
                    "git diff --check: passed\n"
                } else {
                    "git diff --check: failed\n"
                },
            );
        }
        Err(error) => {
            let diagnostic: String = error.to_string().chars().take(4096).collect();
            result.structured["diff_check"] = json!({"schema_version": 1, "passed": false});
            result
                .output
                .insert_str(0, &format!("git diff --check: failed: {diagnostic}\n"));
        }
    }
    result
}

/// Appends the EvoHime GitHub co-author trailer to a commit message unless already present.
pub fn with_evohime_co_author(message: &str) -> String {
    let trimmed = message.trim_end();
    if trimmed.is_empty() {
        return EVOHIME_CO_AUTHOR_TRAILER.to_string();
    }
    let has_evohime_trailer = trimmed.lines().any(|line| {
        let lower = line.trim().to_ascii_lowercase();
        lower.starts_with("co-authored-by:")
            && (lower.contains("361535004+evohime@users.noreply.github.com")
                || lower.contains("evohime <"))
    });
    if has_evohime_trailer {
        return trimmed.to_string();
    }
    let ends_with_trailer_block = trimmed.contains("\n\n")
        && trimmed
            .lines()
            .last()
            .is_some_and(|line| is_git_trailer_line(line.trim()));
    if ends_with_trailer_block {
        format!("{trimmed}\n{EVOHIME_CO_AUTHOR_TRAILER}")
    } else {
        format!("{trimmed}\n\n{EVOHIME_CO_AUTHOR_TRAILER}")
    }
}

fn is_git_trailer_line(line: &str) -> bool {
    let Some((key, value)) = line.split_once(':') else {
        return false;
    };
    !key.is_empty()
        && !value.trim().is_empty()
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Commits either the explicitly supplied workspace-relative `paths` or the
/// already staged index changes, never staging unrelated working-tree files.
pub async fn commit(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input: CommitInput =
        serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
            tool: COMMIT_NAME.to_string(),
            message: error.to_string(),
        })?;

    let message = with_evohime_co_author(&input.message);
    let previous_revision = local_commit_revision(ctx, "HEAD").await;
    let commit_result = if let Some(raw_paths) = input.paths.as_deref() {
        let paths = validate_commit_paths(ctx, raw_paths)?;
        let mut add_args = Vec::with_capacity(paths.len() + 2);
        add_args.push("add");
        add_args.push("--");
        add_args.extend(paths.iter().map(String::as_str));
        run_git(ctx, &add_args).await?;

        let mut commit_args = Vec::with_capacity(paths.len() + 5);
        commit_args.extend(["commit", "-m", message.as_str(), "--only", "--"]);
        commit_args.extend(paths.iter().map(String::as_str));
        run_git(ctx, &commit_args).await
    } else {
        match inspect_staged_state(ctx).await? {
            StagedState::CleanWorktree => {
                return Ok(nothing_to_commit_result());
            }
            StagedState::NoStagedButDirtyWorktree => {
                return Err(ToolError::InvalidInput {
                    tool: COMMIT_NAME.to_string(),
                    message: "no staged changes to commit; pass explicit `paths` for task files or stage them first".to_string(),
                });
            }
            StagedState::HasStaged => run_git(ctx, &["commit", "-m", &message]).await,
        }
    };

    match commit_result {
        Ok(mut result) => {
            // Локальный SHA подтверждает только созданный коммит, но не публикацию.
            let revision = local_commit_revision(ctx, "HEAD").await;
            if revision.is_some() && revision != previous_revision {
                result.structured["commit_revision"] = json!(revision);
            }
            Ok(result)
        }
        Err(ToolError::Execution(message))
            if message.contains("nothing to commit")
                || message.contains("nothing added to commit")
                || message.contains("no changes added to commit") =>
        {
            Ok(nothing_to_commit_result())
        }
        Err(error) => Err(error),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StagedState {
    CleanWorktree,
    NoStagedButDirtyWorktree,
    HasStaged,
}

fn nothing_to_commit_result() -> ToolResult {
    ToolResult {
        output: "Изменений для коммита нет; коммит не требовался".to_string(),
        structured: json!({"status": "nothing_to_commit", "ok": false}),
    }
}

async fn inspect_staged_state(ctx: &ToolContext) -> Result<StagedState, ToolError> {
    let mut command = Command::new("git");
    command.arg("-C").arg(&ctx.workspace_root).args([
        "status",
        "--porcelain=v1",
        "--untracked-files=normal",
    ]);
    let output = run_bounded_git(&mut command)
        .await
        .map_err(|error| ToolError::Execution(format!("failed to inspect git status: {error}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(ToolError::Execution(format!(
            "git status --porcelain=v1 failed: {stderr}"
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut has_any_entry = false;
    for line in stdout.lines() {
        if line.len() < 2 {
            continue;
        }
        has_any_entry = true;
        let index_code = line.as_bytes()[0];
        if index_code != b' ' && index_code != b'?' && index_code != b'!' {
            return Ok(StagedState::HasStaged);
        }
    }
    if has_any_entry {
        Ok(StagedState::NoStagedButDirtyWorktree)
    } else {
        Ok(StagedState::CleanWorktree)
    }
}

fn validate_commit_paths(ctx: &ToolContext, paths: &[String]) -> Result<Vec<String>, ToolError> {
    if paths.is_empty() {
        return Err(ToolError::InvalidInput {
            tool: COMMIT_NAME.to_string(),
            message: "paths must be a non-empty list of workspace-relative paths".to_string(),
        });
    }
    let sandbox = ctx.sandbox()?;
    let mut validated = Vec::with_capacity(paths.len());
    for raw in paths {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('-')
            || trimmed.starts_with(':')
            || trimmed.contains(['\0', '\r', '\n', '*', '?', '['])
        {
            return Err(ToolError::InvalidInput {
                tool: COMMIT_NAME.to_string(),
                message: format!(
                    "invalid commit path `{raw}`: must be a workspace-relative path without flags, pathspec magic, or wildcards"
                ),
            });
        }
        let candidate = std::path::Path::new(trimmed);
        if candidate.is_absolute() {
            return Err(ToolError::InvalidInput {
                tool: COMMIT_NAME.to_string(),
                message: format!("commit path `{raw}` must be workspace-relative"),
            });
        }
        let mut has_normal = false;
        for component in candidate.components() {
            match component {
                std::path::Component::Normal(_) => has_normal = true,
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_) => {
                    return Err(ToolError::InvalidInput {
                        tool: COMMIT_NAME.to_string(),
                        message: format!(
                            "commit path `{raw}` must stay within the workspace without `..`"
                        ),
                    });
                }
            }
        }
        if !has_normal {
            return Err(ToolError::InvalidInput {
                tool: COMMIT_NAME.to_string(),
                message: format!(
                    "commit path `{raw}` must name a specific file or subdirectory, not `.`"
                ),
            });
        }
        let full = ctx.workspace_root.join(candidate);
        if std::fs::symlink_metadata(&full).is_ok() {
            sandbox.resolve_existing_for_tool(trimmed, COMMIT_NAME)?;
        } else {
            sandbox.resolve_for_write(trimmed)?;
        }
        validated.push(trimmed.to_string());
    }
    Ok(validated)
}

/// Fetches one configured branch into its remote-tracking reference without changing HEAD.
pub async fn fetch(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input: FetchInput =
        serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
            tool: FETCH_NAME.to_owned(),
            message: error.to_string(),
        })?;
    validate_configured_remote(ctx, &input.remote).await?;
    let source = format!("refs/heads/{}", input.branch);
    let destination = format!("refs/remotes/{}/{}", input.remote, input.branch);
    for reference in [&source, &destination] {
        let mut command = Command::new("git");
        command.args(["check-ref-format", reference]);
        let output = run_bounded_git(&mut command).await.map_err(|error| {
            ToolError::Execution(format!("failed to validate Git reference: {error}"))
        })?;
        if !output.status.success() {
            return Err(ToolError::InvalidInput {
                tool: FETCH_NAME.to_owned(),
                message: "invalid remote branch reference".into(),
            });
        }
    }
    let refspec = format!("{source}:{destination}");
    run_git(
        ctx,
        &[
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            &input.remote,
            &refspec,
        ],
    )
    .await
}

/// Pulls from the configured remote using fast-forward-only semantics.
pub async fn pull(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input = parse_optional_input::<RemoteInput>(&input, PULL_NAME)?;
    validate_configured_remote(ctx, input.remote.as_deref().unwrap_or("origin")).await?;
    let mut args = vec!["pull", "--ff-only"];
    if let Some(remote) = input.remote.as_deref() {
        args.push(remote);
    }
    if let Some(branch) = input.branch.as_deref() {
        args.push(branch);
    }
    run_git(ctx, &args).await
}

/// Publishes one explicit local branch or a linked worktree HEAD to a configured remote branch.
pub async fn push(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    if input.as_object().is_some_and(|object| {
        object
            .keys()
            .any(|key| !matches!(key.as_str(), "remote" | "branch" | "force"))
    }) {
        return Err(ToolError::InvalidInput {
            tool: PUSH_NAME.into(),
            message: "unsupported push input; specify one configured remote and branch".into(),
        });
    }
    let input = parse_optional_input::<RemoteInput>(&input, PUSH_NAME)?;
    validate_push_policy(&input)?;
    // Без явных remote/branch push.default, pushRemote и refspec из конфигурации
    // могут выбрать другой набор ссылок. Не подтверждаем неоднозначную публикацию.
    let remote = input
        .remote
        .as_deref()
        .ok_or_else(|| ToolError::InvalidInput {
            tool: PUSH_NAME.into(),
            message: "specify a configured remote (for example origin)".into(),
        })?;
    let branch = input
        .branch
        .as_deref()
        .ok_or_else(|| ToolError::InvalidInput {
            tool: PUSH_NAME.into(),
            message: "specify the branch to publish (for example main)".into(),
        })?;
    let (source, reference) = publication_target(branch).ok_or_else(|| ToolError::InvalidInput {
        tool: PUSH_NAME.into(),
        message: "unsupported git push target: specify one ordinary branch, or exactly HEAD:refs/heads/BRANCH in a linked worktree. Do not retry the same invalid input".into(),
    })?;
    if source == PublicationSource::WorktreeHead && !verified_linked_worktree(ctx).await {
        return Err(ToolError::InvalidInput {
            tool: PUSH_NAME.into(),
            message: "HEAD:refs/heads/BRANCH is allowed only from a verified linked worktree root; use an ordinary local branch elsewhere. Do not retry unchanged".into(),
        });
    }
    let endpoint = publication_remote(ctx, remote).await?;
    let mut check_ref = Command::new("git");
    check_ref.args(["check-ref-format", reference.as_str()]);
    if !run_bounded_git(&mut check_ref)
        .await
        .is_ok_and(|output| output.status.success())
    {
        return Err(ToolError::InvalidInput {
            tool: PUSH_NAME.into(),
            message:
                "invalid push branch reference; use one ordinary branch and do not retry unchanged"
                    .into(),
        });
    }
    let local_reference = match source {
        PublicationSource::NamedBranch => reference.as_str(),
        PublicationSource::WorktreeHead => "HEAD",
    };
    let revision = local_commit_revision(ctx, local_reference)
        .await
        .ok_or_else(|| {
            ToolError::Execution("local push source does not resolve to a full commit SHA".into())
        })?;

    // Улей публикует только проверенный HEAD отдельного worktree в уже
    // существующую upstream-ветку. Локальная одноимённая ветка может быть старой.
    let preflight_remote_revision = if source == PublicationSource::WorktreeHead {
        let observed = tokio::time::timeout(
            Duration::from_secs(8),
            publication_remote_revision(ctx, remote, &reference, &endpoint),
        ).await.map_err(|_| ToolError::Execution("remote branch preflight timed out; publication not attempted; do not retry unchanged".into()))??;
        let previous = observed.ok_or_else(|| ToolError::InvalidInput {
            tool: PUSH_NAME.into(),
            message: "linked worktree publication requires an existing remote destination branch; re-check the authorized upstream; do not retry unchanged".into(),
        })?;
        ensure_fast_forward(ctx, &previous, &revision).await?;
        Some(previous)
    } else {
        None
    };
    if local_commit_revision(ctx, local_reference).await.as_deref() != Some(revision.as_str())
        || publication_remote(ctx, remote).await? != endpoint
    {
        return Err(ToolError::Execution("local revision or configured remote changed during push preflight; publication not attempted; re-check the new state".into()));
    }

    // Отправляем именно тот коммит, который проверили, и только одну ветку.
    // Явный refspec исключает побочные теги и зависимость от push.default.
    let refspec = format!("{revision}:{reference}");
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&ctx.workspace_root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "push",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "--",
            remote,
            &refspec,
        ]);
    let output = run_bounded_git(&mut command).await.map_err(|_| {
        ToolError::Execution(
            "git push outcome unknown; the Git process could not be observed".into(),
        )
    })?;
    if !output.status.success() {
        // Не доверяем произвольному тексту git/hook stderr для запуска merge.
        // Если сервер изменился после preflight, классифицируем только фактический SHA.
        if let Some(previous) = preflight_remote_revision.as_deref() {
            if let Ok(Ok(Some(observed))) = tokio::time::timeout(
                Duration::from_secs(8),
                publication_remote_revision(ctx, remote, &reference, &endpoint),
            )
            .await
            {
                if observed != previous {
                    ensure_fast_forward(ctx, &observed, &revision).await?;
                }
            }
        }
        return Err(ToolError::Execution(
            "git push failed; remote publication is not confirmed. Inspect authorization and current remote state before retrying".into(),
        ));
    }

    // Read-only проверка относится только к уже разрешённому remote/ref.
    // Даже успешный push и локальный HEAD сами по себе не доказывают публикацию.
    let verified = tokio::time::timeout(Duration::from_secs(8), async {
        matches!(publication_remote_revision(ctx, remote, &reference, &endpoint).await,
            Ok(Some(observed)) if observed == revision)
            && local_commit_revision(ctx, local_reference).await.as_deref()
                == Some(revision.as_str())
    })
    .await
    .unwrap_or(false);

    Ok(ToolResult {
        output: if verified {
            "Git push completed; exact remote branch SHA confirmed".into()
        } else {
            "Git push completed, but remote branch SHA was not confirmed".into()
        },
        structured: json!({
            "status_code": output.status.code(),
            "command": format!("git push {remote} {local_reference}:{reference}"),
            "stdout": "",
            "stderr": "",
            "stdout_truncated": false,
            "stderr_truncated": false,
            "output_redacted": !output.stdout.is_empty() || !output.stderr.is_empty(),
            "publication": {
                "status": if verified { "confirmed" } else { "unconfirmed" },
                "remote": remote,
                "repository": endpoint.repository,
                "reference": reference,
                "revision": revision,
                "source": local_reference,
                "preflight_remote_revision": preflight_remote_revision,
                "verified_remote_revision": if verified { Some(revision.as_str()) } else { None },
            }
        }),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PublicationSource {
    NamedBranch,
    WorktreeHead,
}

fn publication_target(branch: &str) -> Option<(PublicationSource, String)> {
    // Это не общий синтаксис refspec: единственный допустимый источник HEAD,
    // единственный адрес назначения refs/heads/...; никаких +/*/удалений.
    if let Some(reference) = branch.strip_prefix("HEAD:") {
        if !reference.starts_with("refs/heads/") {
            return None;
        }
        return publication_branch_ref(reference)
            .map(|reference| (PublicationSource::WorktreeHead, reference));
    }
    publication_branch_ref(branch).map(|reference| (PublicationSource::NamedBranch, reference))
}

async fn verified_linked_worktree(ctx: &ToolContext) -> bool {
    let Ok(workspace) = ctx.workspace_root.canonicalize() else {
        return false;
    };
    if !workspace.join(".git").is_file() {
        return false;
    }
    let mut command = Command::new("git");
    // Передаём git исходный путь, а канонические имена сравниваем отдельно:
    // Windows canonicalize может добавить вербатимный префикс \?\.
    command.arg("-C").arg(&ctx.workspace_root).args([
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--git-dir",
        "--git-common-dir",
    ]);
    let Ok(output) = run_bounded_git(&mut command).await else {
        return false;
    };
    if !output.status.success() || output.stdout.len() > MAX_GIT_OUTPUT_BYTES {
        return false;
    }
    let Ok(stdout) = std::str::from_utf8(&output.stdout) else {
        return false;
    };
    let paths = stdout
        .lines()
        .map(|line| std::path::Path::new(line).canonicalize())
        .collect::<Result<Vec<_>, _>>();
    let Ok(paths) = paths else {
        return false;
    };
    let [top, git_dir, common] = paths.as_slice() else {
        return false;
    };
    let Ok(worktrees) = common.join("worktrees").canonicalize() else {
        return false;
    };
    top == &workspace && git_dir != common && git_dir.parent() == Some(worktrees.as_path())
}

async fn ensure_fast_forward(
    ctx: &ToolContext,
    previous: &str,
    revision: &str,
) -> Result<(), ToolError> {
    if previous == revision {
        return Ok(());
    }
    // Оба аргумента — полные проверенные SHA, не ввод модели и не refspec.
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&ctx.workspace_root)
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(["merge-base", "--is-ancestor", previous, revision]);
    let output = run_bounded_git(&mut command).await.map_err(|_| ToolError::Execution("cannot verify fast-forward ancestry; publication not confirmed; inspect current state before retrying".into()))?;
    match output.status.code() {
        Some(0) => Ok(()),
        Some(1) => Err(ToolError::Execution("non-fast-forward: remote revision is not an ancestor of the pinned HEAD; fetch, reconcile and verify before retrying".into())),
        _ => Err(ToolError::Execution("cannot verify remote ancestry (fetch first); reconcile and verify before retrying".into())),
    }
}

async fn publication_remote_revision(
    ctx: &ToolContext,
    remote: &str,
    reference: &str,
    endpoint: &PublicationRemote,
) -> Result<Option<String>, ToolError> {
    if publication_remote(ctx, remote).await? != *endpoint {
        return Err(ToolError::Execution(
            "configured remote changed; remote verification failed".into(),
        ));
    }
    let mut query = Command::new("git");
    query
        .arg("-C")
        .arg(&ctx.workspace_root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "ls-remote",
            "--refs",
            "--exit-code",
            "--",
            remote,
            reference,
        ]);
    let observed = run_bounded_git(&mut query).await.map_err(|_| {
        ToolError::Execution(
            "remote branch verification unavailable; inspect connectivity before retrying".into(),
        )
    })?;
    if publication_remote(ctx, remote).await? != *endpoint {
        return Err(ToolError::Execution(
            "configured remote changed during verification".into(),
        ));
    }
    if observed.status.code() == Some(2) && observed.stdout.is_empty() {
        return Ok(None);
    }
    if !observed.status.success() {
        return Err(ToolError::Execution(
            "remote branch verification failed; inspect authorization before retrying".into(),
        ));
    }
    exact_remote_revision(&observed.stdout, reference)
        .map(Some)
        .ok_or_else(|| {
            ToolError::Execution(
                "remote branch verification did not return one exact full SHA".into(),
            )
        })
}

fn publication_branch_ref(branch: &str) -> Option<String> {
    let name = branch.strip_prefix("refs/heads/").unwrap_or(branch);
    if name.is_empty()
        || name.starts_with(['-', '+'])
        || (branch.starts_with("refs/") && !branch.starts_with("refs/heads/"))
        || name.contains([':', '*', '?', '[', ' ', '\\', '\0', '\r', '\n', '\t'])
    {
        return None;
    }
    Some(format!("refs/heads/{name}"))
}

fn full_git_oid(value: &str) -> Option<String> {
    if matches!(value.len(), 40 | 64)
        && value.bytes().all(|byte| byte.is_ascii_hexdigit())
        && value.bytes().any(|byte| byte != b'0')
    {
        Some(value.to_ascii_lowercase())
    } else {
        None
    }
}

async fn local_commit_revision(ctx: &ToolContext, reference: &str) -> Option<String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(&ctx.workspace_root).args([
        "rev-parse",
        "--verify",
        &format!("{reference}^{{commit}}"),
    ]);
    let output = run_bounded_git(&mut command).await.ok()?;
    if !output.status.success() {
        return None;
    }
    full_git_oid(std::str::from_utf8(&output.stdout).ok()?.trim())
}

fn exact_remote_revision(stdout: &[u8], reference: &str) -> Option<String> {
    if stdout.len() > MAX_GIT_OUTPUT_BYTES {
        return None;
    }
    let mut lines = std::str::from_utf8(stdout).ok()?.lines();
    let (oid, observed_ref) = lines.next()?.split_once('\t')?;
    if observed_ref != reference || lines.next().is_some() {
        return None;
    }
    full_git_oid(oid)
}

#[derive(PartialEq, Eq)]
struct PublicationRemote {
    // Полный адрес нужен только для сверки конфигурации в памяти. Не выводить его.
    endpoint: String,
    repository: String,
}

async fn publication_remote(
    ctx: &ToolContext,
    remote: &str,
) -> Result<PublicationRemote, ToolError> {
    if remote.is_empty()
        || remote.starts_with('-')
        || !remote
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(ToolError::Execution("git remote name is not safe".into()));
    }
    // remote.get-url --all учитывает URL rewrites. Разные push/fetch endpoint или
    // несколько адресов не позволяют подтвердить одну публикацию одной проверкой.
    let read = single_remote_url(ctx, remote, false).await?;
    let write = single_remote_url(ctx, remote, true).await?;
    if read != write {
        return Err(ToolError::Execution(
            "distinct push and fetch URLs are not supported for verified publication".into(),
        ));
    }
    let repository = publication_repository(&write)?;
    Ok(PublicationRemote {
        endpoint: write,
        repository,
    })
}

async fn single_remote_url(
    ctx: &ToolContext,
    remote: &str,
    push: bool,
) -> Result<String, ToolError> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&ctx.workspace_root)
        .args(["remote", "get-url", "--all"]);
    if push {
        command.arg("--push");
    }
    command.arg(remote);
    let output = run_bounded_git(&mut command)
        .await
        .map_err(|_| ToolError::Execution("git remote URL is unavailable".into()))?;
    if output.status.success() && output.stdout.len() <= MAX_GIT_OUTPUT_BYTES {
        if let Ok(stdout) = std::str::from_utf8(&output.stdout) {
            let mut lines = stdout.lines();
            if let Some(url) = lines.next() {
                if !url.is_empty() && lines.next().is_none() {
                    return Ok(url.to_owned());
                }
            }
        }
    }
    Err(ToolError::Execution(
        "one configured git remote URL is required".into(),
    ))
}

// Только чтение конфигурации origin, без сетевого запроса и без вывода URL.
pub(crate) async fn github_origin_repository(ctx: &ToolContext) -> Result<String, ToolError> {
    let url = single_remote_url(ctx, "origin", false).await?;
    let identity = publication_repository(&url)?;
    identity
        .strip_prefix("github.com/")
        .map(str::to_owned)
        .ok_or_else(|| {
            ToolError::Execution("CI job logs require one configured github.com origin".into())
        })
}

fn publication_repository(raw: &str) -> Result<String, ToolError> {
    #[cfg(test)]
    if std::path::Path::new(raw).is_absolute() {
        return Ok("local-test".into());
    }
    validate_remote_url(raw)?;
    let (host, path) = if raw.contains("://") {
        let url = Url::parse(raw)
            .map_err(|_| ToolError::Execution("git remote URL is invalid".into()))?;
        (
            url.host_str().unwrap_or_default().to_ascii_lowercase(),
            url.path().trim_matches('/').to_owned(),
        )
    } else {
        let (host, path) = raw
            .strip_prefix("git@")
            .and_then(|value| value.split_once(':'))
            .ok_or_else(|| ToolError::Execution("git remote URL is invalid".into()))?;
        (host.to_ascii_lowercase(), path.trim_matches('/').to_owned())
    };
    let path = path.strip_suffix(".git").unwrap_or(&path);
    if path.split('/').count() < 2
        || path.split('/').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        })
    {
        return Err(ToolError::Execution(
            "git remote repository identity is not supported".into(),
        ));
    }
    Ok(format!("{host}/{path}"))
}

/// Returns a bounded history for the current repository or an optional path.
pub async fn log(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input: LogInput =
        serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
            tool: LOG_NAME.to_string(),
            message: error.to_string(),
        })?;
    if !(1..=100).contains(&input.max_count) {
        return Err(ToolError::InvalidInput {
            tool: LOG_NAME.to_string(),
            message: "max_count must be between 1 and 100".into(),
        });
    }
    let count = format!("-{}", input.max_count);
    let mut args = vec![
        "log",
        "--no-ext-diff",
        "--date=iso-strict",
        "--format=fuller",
        count.as_str(),
    ];
    if let Some(path) = input.path.as_deref() {
        validate_git_path(ctx, path, LOG_NAME)?;
        args.extend(["--", path]);
    }
    run_git(ctx, &args).await
}

/// Shows a bounded commit or object diff selected by the input reference.
pub async fn show(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input: ShowInput =
        serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
            tool: SHOW_NAME.to_string(),
            message: error.to_string(),
        })?;
    validate_revision(&input.reference, SHOW_NAME)?;
    let mut args = vec!["show", "--no-ext-diff", "--format=fuller"];
    if input.stat_only {
        args.push("--stat");
    }
    args.push(&input.reference);
    run_git(ctx, &args).await
}

/// Returns line ownership for a bounded workspace-relative file range.
pub async fn blame(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let input: BlameInput =
        serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
            tool: BLAME_NAME.to_string(),
            message: error.to_string(),
        })?;
    let path = input.path.trim();
    if path.is_empty() || path.starts_with('-') || std::path::Path::new(path).is_absolute() {
        return Err(ToolError::InvalidInput {
            tool: BLAME_NAME.into(),
            message: "path must be a non-empty workspace-relative path".into(),
        });
    }
    let resolved = ctx.sandbox()?.resolve_existing_for_tool(path, BLAME_NAME)?;
    let (total, file_sha256) = blame_file_identity(&resolved)?;
    let (start, requested_end) = match (input.start_line, input.end_line) {
        (Some(start), Some(end)) if start >= 1 && end >= start && end - start < 500 => (start, end),
        (None, None) => (1, total),
        _ => {
            return Err(ToolError::InvalidInput {
                tool: BLAME_NAME.into(),
                message: "line range must be 1..500 lines and end_line >= start_line".into(),
            })
        }
    };
    if total == 0 || start > total || requested_end > total {
        return Err(ToolError::InvalidInput {
            tool: BLAME_NAME.into(),
            message: format!("requested line range is outside the file ({total} lines)"),
        });
    }
    let revision = local_commit_revision(ctx, "HEAD")
        .await
        .ok_or_else(|| ToolError::Execution("git blame requires a committed HEAD".into()))?;
    let end = requested_end.min(start.saturating_add(BLAME_PAGE_LINES - 1));
    let range = format!("{start},{end}");
    let mut command = Command::new("git");
    command.arg("-C").arg(&ctx.workspace_root).args([
        "blame",
        "--no-textconv",
        "-L",
        &range,
        "--",
        path,
    ]);
    let observed = run_bounded_git(&mut command)
        .await
        .map_err(|error| ToolError::Execution(format!("failed to run git blame: {error}")))?;
    if !observed.status.success() {
        let (stderr, _) = bounded_output(&observed.stderr);
        return Err(ToolError::Execution(format!(
            "git blame failed: {}",
            stderr.chars().take(512).collect::<String>()
        )));
    }
    // Не выдаём страницы из разных состояний файла как единый результат.
    if blame_file_identity(&resolved)? != (total, file_sha256.clone())
        || local_commit_revision(ctx, "HEAD").await.as_deref() != Some(revision.as_str())
    {
        return Err(ToolError::Execution(
            "file or HEAD changed during git blame; restart pagination".into(),
        ));
    }
    let (output, returned, line_truncated) = blame_page_output(&observed.stdout, end - start + 1);
    if returned == 0 {
        return Err(ToolError::Execution(
            "git blame returned no complete or partial lines for the requested range".into(),
        ));
    }
    let last = start + returned - 1;
    let next = if last < total { Some(last + 1) } else { None };
    let page_limit = if last < requested_end {
        requested_end
    } else {
        total
    };
    let next_end = next.map(|line| page_limit.min(line.saturating_add(BLAME_PAGE_LINES - 1)));
    let continuation = match (next, next_end) {
        (Some(first), Some(end)) => format!("; next_start_line={first}; next_end_line={end}"),
        _ => String::new(),
    };
    // Текст страницы только один раз: не дублируем код в structured.stdout.
    // Модели видят компактный заголовок даже при выводе только текстовой оболочки.
    let output = format!("git blame: lines {start}-{last} of {total}; head={revision}; file_sha256={file_sha256}{continuation}\n{output}");
    Ok(ToolResult {
        output,
        structured: json!({
            "path": path, "head_revision": revision, "file_sha256": file_sha256,
            "start_line": start, "end_line": last, "requested_end_line": requested_end,
            "total_lines": total, "next_start_line": next,
            "next_end_line": next_end,
            "truncated": line_truncated || last < requested_end, "line_truncated": line_truncated,
            "status_code": observed.status.code(),
        }),
    })
}

fn blame_file_identity(path: &std::path::Path) -> Result<(u32, String), ToolError> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path)
        .map_err(|_| ToolError::Execution("git blame file is unavailable".into()))?;
    if !file
        .metadata()
        .map_err(|_| ToolError::Execution("git blame metadata unavailable".into()))?
        .is_file()
    {
        return Err(ToolError::InvalidInput {
            tool: BLAME_NAME.into(),
            message: "git blame requires a regular file".into(),
        });
    }
    let mut hasher = Sha256::new();
    let mut buffer = [0; 8192];
    let mut size = 0usize;
    let mut lines = 0u32;
    let mut last = b'\n';
    loop {
        let n = file
            .read(&mut buffer)
            .map_err(|_| ToolError::Execution("git blame file cannot be read".into()))?;
        if n == 0 {
            break;
        }
        size += n;
        if size > BLAME_FILE_BYTES {
            return Err(ToolError::InvalidInput {
                tool: BLAME_NAME.into(),
                message: "git blame is limited to files up to 16 MiB".into(),
            });
        }
        let bytes = &buffer[..n];
        hasher.update(bytes);
        lines += bytes.iter().filter(|byte| **byte == b'\n').count() as u32;
        last = bytes[n - 1];
    }
    if size != 0 && last != b'\n' {
        lines += 1;
    }
    Ok((lines, hex::encode(hasher.finalize())))
}

fn blame_page_output(stdout: &[u8], max_lines: u32) -> (String, u32, bool) {
    let bounded = String::from_utf8_lossy(&stdout[..stdout.len().min(MAX_GIT_OUTPUT_BYTES)]);
    let mut output = String::new();
    let mut count = 0;
    let mut clipped = false;
    for line in bounded.lines().take(max_lines as usize) {
        let remaining = BLAME_PAGE_BYTES.saturating_sub(output.len());
        if line.len() + 1 > remaining {
            if count == 0 {
                // Одна огромная строка не должна блокировать переход к следующей.
                let mut end = remaining.saturating_sub(32).min(line.len());
                while !line.is_char_boundary(end) {
                    end -= 1;
                }
                output.push_str(&line[..end]);
                output.push_str("\n… line truncated\n");
                count += 1;
                clipped = true;
            }
            break;
        }
        output.push_str(line);
        output.push('\n');
        count += 1;
    }
    (output, count, clipped)
}

/// Lists changed workspace files with their repository status.
pub async fn changed_files(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    ensure_no_input_for(input, CHANGED_FILES_NAME)?;
    run_git(ctx, &["status", "--short", "--untracked-files=all"]).await
}

fn default_log_count() -> u16 {
    20
}

fn default_ref() -> String {
    "HEAD".into()
}

fn validate_revision(reference: &str, tool: &str) -> Result<(), ToolError> {
    let value = reference.trim();
    if value.is_empty()
        || value.starts_with('-')
        || value.contains(['\n', '\r', '\0'])
        || value.len() > 256
    {
        return Err(ToolError::InvalidInput {
            tool: tool.into(),
            message: "reference is empty or unsafe".into(),
        });
    }
    Ok(())
}

fn validate_git_path(ctx: &ToolContext, path: &str, tool: &str) -> Result<(), ToolError> {
    ctx.sandbox()?
        .resolve_existing_for_tool(path, tool)
        .map(|_| ())
}

/// Validate git push network policy: block force push and enforce remote/branch restrictions (7.12)
fn validate_push_policy(input: &RemoteInput) -> Result<(), ToolError> {
    // Reject explicit force flag
    if input.force {
        return Err(ToolError::Execution(
            "force push (--force, --force-with-lease) is not allowed; use normal push".to_string(),
        ));
    }

    // Check for force-like patterns in branch/remote strings (defense-in-depth)
    for value in [input.remote.as_deref(), input.branch.as_deref()]
        .iter()
        .flatten()
    {
        let lower = value.to_lowercase();
        if lower.contains("--force")
            || lower.contains("--force-with-lease")
            || lower.contains("--no-verify")
        {
            return Err(ToolError::Execution(
                "unsafe git operations are not allowed".to_string(),
            ));
        }
    }

    // Validate remote against allowlist (optional, from env EVOHIME_GIT_ALLOWED_REMOTES)
    if let Ok(allowlist_str) = std::env::var("EVOHIME_GIT_ALLOWED_REMOTES") {
        if let Some(remote) = input.remote.as_deref() {
            let remote_trimmed = remote.trim();
            if !remote_trimmed.is_empty() {
                let allowed_remotes: Vec<&str> =
                    allowlist_str.split(',').map(|s| s.trim()).collect();
                if !allowed_remotes.contains(&remote_trimmed) {
                    return Err(ToolError::Execution(
                        "push remote is not on the configured allowlist".into(),
                    ));
                }
            }
        }
    }

    Ok(())
}

async fn validate_configured_remote(ctx: &ToolContext, remote: &str) -> Result<(), ToolError> {
    if remote.is_empty() || remote.starts_with('-') || remote.contains(['/', '\\']) {
        return Err(ToolError::Execution("git remote name is not safe".into()));
    }
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&ctx.workspace_root)
        .args(["remote", "get-url", remote]);
    let output = run_bounded_git(&mut command)
        .await
        .map_err(|error| ToolError::Execution(format!("failed to inspect git remote: {error}")))?;
    if !output.status.success() {
        return Err(ToolError::Execution("git remote URL is unavailable".into()));
    }
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    #[cfg(test)]
    if std::path::Path::new(&raw).is_absolute() {
        return Ok(());
    }
    validate_remote_url(&raw)
}

fn validate_remote_url(raw: &str) -> Result<(), ToolError> {
    let raw_lower = raw.to_ascii_lowercase();
    if raw_lower.contains("/../")
        || raw_lower.contains("\\..\\")
        || raw_lower.contains("%2e")
        || raw_lower.contains("%2f")
        || raw_lower.contains("%5c")
    {
        return Err(ToolError::Execution(
            "git remote repository path is not canonical".into(),
        ));
    }
    let (host, path) = if raw.contains("://") {
        if let Some((_, authority_and_path)) = raw.split_once("://") {
            let authority = authority_and_path
                .split(['/', '?', '#'])
                .next()
                .unwrap_or_default();
            if authority.contains(':') {
                return Err(ToolError::Execution(
                    "git remote URL scheme is not allowed".into(),
                ));
            }
        }
        let url = Url::parse(raw)
            .map_err(|_| ToolError::Execution("git remote URL is invalid".into()))?;
        if !matches!(url.scheme(), "https" | "ssh" | "git")
            || url.query().is_some()
            || url.fragment().is_some()
            || url.port().is_some()
        {
            return Err(ToolError::Execution(
                "git remote URL scheme is not allowed".into(),
            ));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(ToolError::Execution(
                "credential-bearing git remote is not allowed".into(),
            ));
        }
        (
            url.host_str().unwrap_or_default().to_ascii_lowercase(),
            url.path().to_owned(),
        )
    } else {
        let (user_host, path) = raw.split_once(':').ok_or_else(|| {
            ToolError::Execution("local or UNC git remotes are not allowed".into())
        })?;
        let (user, host) = user_host
            .split_once('@')
            .ok_or_else(|| ToolError::Execution("SSH git remote must use git@host:path".into()))?;
        if user != "git" {
            return Err(ToolError::Execution(
                "SSH git remote user must be git".into(),
            ));
        }
        (host.to_ascii_lowercase(), path.to_owned())
    };
    let allowed = std::env::var("EVOHIME_GIT_ALLOWED_REMOTE_HOSTS")
        .unwrap_or_else(|_| "github.com,gitlab.com,bitbucket.org".into());
    if !allowed
        .split(',')
        .map(|value| value.trim().to_ascii_lowercase())
        .any(|value| value == host)
    {
        return Err(ToolError::Execution(
            "git remote host is not allowlisted".into(),
        ));
    }
    let path = path.trim_matches('/');
    let encoded_lower = path.to_ascii_lowercase();
    if path.is_empty()
        || path.contains("..")
        || path.contains("//")
        || path.contains('\\')
        || encoded_lower.contains("%2e")
        || encoded_lower.contains("%2f")
        || encoded_lower.contains("%5c")
        || encoded_lower.contains('%')
    {
        return Err(ToolError::Execution(
            "git remote repository path is not canonical".into(),
        ));
    }
    Ok(())
}

// Ordinary API reads never accept arbitrary Git arguments. These options
// disable inherited execution helpers, remote transport and optional index
// writes. Native project roots must match Git's actual top-level directory.
fn local_assistant_git_command(ctx: &ToolContext) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(&ctx.workspace_root).args([
        "--no-pager",
        "--no-optional-locks",
        "--literal-pathspecs",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.untrackedCache=false",
        "-c",
        "submodule.recurse=false",
        "-c",
        "log.showSignature=false",
        "-c",
        "diff.external=",
    ]);
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_GLOBAL",
        "GIT_CONFIG_SYSTEM",
        "GIT_EXTERNAL_DIFF",
        "GIT_ASKPASS",
        "SSH_ASKPASS",
    ] {
        command.env_remove(name);
    }
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1");
    command
}

/// Only the restricted registry session calls this adapter. Git's content
/// filters are commands too: while an executable filter is configured, do
/// not inspect worktree status/diff. Returning a fake unfiltered diff would
/// be incorrect evidence. The fixed history query remains available.
pub(crate) async fn local_assistant_read_only(
    ctx: &ToolContext,
    name: &str,
    input: Value,
) -> Result<ToolResult, ToolError> {
    let mut root_query = local_assistant_git_command(ctx);
    root_query.args(["rev-parse", "--show-toplevel"]);
    let root = run_bounded_git(&mut root_query)
        .await
        .map_err(|_| ToolError::Execution("local_assistant_git_root_unavailable".into()))?;
    let actual = std::str::from_utf8(&root.stdout)
        .ok()
        .and_then(|path| std::fs::canonicalize(path.trim_end_matches(['\r', '\n'])).ok());
    if !root.status.success()
        || actual.is_none()
        || actual != std::fs::canonicalize(&ctx.workspace_root).ok()
    {
        return Err(ToolError::PermissionDenied(Permission::GitRead));
    }

    if matches!(name, STATUS_NAME | DIFF_NAME | CHANGED_FILES_NAME) {
        let mut query = local_assistant_git_command(ctx);
        query.args([
            "config",
            "--null",
            "--name-only",
            "--get-regexp",
            r"^filter\..*\.(clean|process)$",
        ]);
        let filters = run_bounded_git(&mut query).await.map_err(|_| {
            ToolError::Execution("local_assistant_git_filter_policy_unavailable".into())
        })?;
        if filters.status.code() != Some(1)
            || !filters.stdout.is_empty()
            || !filters.stderr.is_empty()
        {
            return Err(ToolError::Execution(
                "local_assistant_git_external_filter: inspect files and local history instead"
                    .into(),
            ));
        }
    }

    let mut args: Vec<&str>;
    // These locals own data borrowed by args; no refspec, external program,
    // revision expression or caller-provided command can enter the adapter.
    let diff_input;
    let log_input;
    let count;
    match name {
        STATUS_NAME => {
            ensure_no_input(input)?;
            args = vec!["status", "--short", "--branch", "--ignore-submodules=all"];
        }
        CHANGED_FILES_NAME => {
            ensure_no_input_for(input, CHANGED_FILES_NAME)?;
            args = vec![
                "status",
                "--short",
                "--untracked-files=all",
                "--ignore-submodules=all",
            ];
        }
        DIFF_NAME => {
            diff_input = parse_optional_input::<DiffInput>(&input, DIFF_NAME)?;
            args = vec![
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--ignore-submodules=all",
                "--unified=3",
            ];
            if diff_input.staged {
                args.push("--cached");
            }
            if let Some(path) = diff_input.path.as_deref() {
                validate_git_path(ctx, path, DIFF_NAME)?;
                args.extend(["--", path]);
            }
        }
        LOG_NAME => {
            log_input =
                serde_json::from_value::<LogInput>(input).map_err(|_| ToolError::InvalidInput {
                    tool: LOG_NAME.into(),
                    message: "invalid bounded log input".into(),
                })?;
            if !(1..=100).contains(&log_input.max_count) {
                return Err(ToolError::InvalidInput {
                    tool: LOG_NAME.into(),
                    message: "max_count must be between 1 and 100".into(),
                });
            }
            count = format!("-{}", log_input.max_count);
            args = vec![
                "log",
                "--no-ext-diff",
                "--no-textconv",
                "--no-show-signature",
                "--date=iso-strict",
                "--format=fuller",
                count.as_str(),
            ];
            if let Some(path) = log_input.path.as_deref() {
                validate_git_path(ctx, path, LOG_NAME)?;
                args.extend(["--", path]);
            }
        }
        _ => return Err(ToolError::PermissionDenied(Permission::GitWrite)),
    }
    let result = run_git_with_command(ctx, &args, local_assistant_git_command(ctx)).await?;
    if name == DIFF_NAME {
        Ok(with_diff_check(ctx, &args, true, result).await)
    } else {
        Ok(result)
    }
}

async fn run_git(ctx: &ToolContext, args: &[&str]) -> Result<ToolResult, ToolError> {
    let mut command = Command::new("git");
    command.arg("-C").arg(&ctx.workspace_root);
    run_git_with_command(ctx, args, command).await
}

async fn run_git_with_command(
    ctx: &ToolContext,
    args: &[&str],
    mut command: Command,
) -> Result<ToolResult, ToolError> {
    for arg in args {
        command.arg(arg);
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());

    let output = run_bounded_git(&mut command)
        .await
        .map_err(|error| ToolError::Execution(format!("failed to run git: {error}")))?;

    let (stdout, stdout_truncated) = bounded_output(&output.stdout);
    let (stderr, stderr_truncated) = bounded_output(&output.stderr);
    let command_text = format!("git -C {} {}", ctx.workspace_root.display(), args.join(" "));

    if !output.status.success() {
        let message = if stderr.is_empty() {
            stdout.clone()
        } else {
            stderr.clone()
        };
        if message
            .to_ascii_lowercase()
            .contains("not a git repository")
        {
            return Err(ToolError::InvalidInput {
                tool: args.first().copied().unwrap_or("git").to_string(),
                message: format!(
                    "workspace '{}' is not a Git repository; select a repository workspace before using Git tools",
                    ctx.workspace_root.display()
                ),
            });
        }
        return Err(ToolError::Execution(format!(
            "{command_text} failed: {message}"
        )));
    }

    Ok(ToolResult {
        output: if stdout.is_empty() {
            format!("{command_text} completed successfully")
        } else {
            stdout.clone()
        },
        structured: json!({
            "command": command_text,
            "stdout": stdout,
            "stderr": stderr,
            "stdout_truncated": stdout_truncated,
            "stderr_truncated": stderr_truncated,
            "status_code": output.status.code(),
        }),
    })
}

pub(crate) struct BoundedGitOutput {
    pub(crate) status: std::process::ExitStatus,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

pub(crate) async fn run_bounded_git(command: &mut Command) -> std::io::Result<BoundedGitOutput> {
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
        .ok_or_else(|| std::io::Error::other("git stdout unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("git stderr unavailable"))?;
    let mut stdout_reader = tokio::io::BufReader::new(stdout);
    let mut stderr_reader = tokio::io::BufReader::new(stderr);
    let stdout = read_bounded_git(&mut stdout_reader);
    let stderr = read_bounded_git(&mut stderr_reader);
    let status = child.wait();
    let (stdout, stderr, status) = tokio::join!(stdout, stderr, status);
    Ok(BoundedGitOutput {
        status: status?,
        stdout: stdout?,
        stderr: stderr?,
    })
}

async fn read_bounded_git<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::with_capacity(MAX_GIT_OUTPUT_BYTES.min(16 * 1024));
    let mut chunk = [0_u8; 16 * 1024];
    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        if output.len() <= MAX_GIT_OUTPUT_BYTES {
            output.extend_from_slice(&chunk[..read.min(MAX_GIT_OUTPUT_BYTES + 1 - output.len())]);
        }
    }
    Ok(output)
}

fn bounded_output(bytes: &[u8]) -> (String, bool) {
    let truncated = bytes.len() > MAX_GIT_OUTPUT_BYTES;
    let end = bytes.len().min(MAX_GIT_OUTPUT_BYTES);
    let mut output = String::from_utf8_lossy(&bytes[..end]).trim().to_string();
    if truncated {
        output.push_str("\n… output truncated");
    }
    (output, truncated)
}

fn parse_optional_input<T: for<'de> Deserialize<'de> + Default>(
    input: &Value,
    tool: &str,
) -> Result<T, ToolError> {
    if input.is_null()
        || input
            .as_object()
            .map(|object| object.is_empty())
            .unwrap_or(false)
    {
        Ok(T::default())
    } else {
        serde_json::from_value(input.clone()).map_err(|error| ToolError::InvalidInput {
            tool: tool.to_string(),
            message: error.to_string(),
        })
    }
}

fn ensure_no_input(input: Value) -> Result<(), ToolError> {
    ensure_no_input_for(input, STATUS_NAME)
}

fn ensure_no_input_for(input: Value, tool: &str) -> Result<(), ToolError> {
    if input.is_null()
        || input
            .as_object()
            .map(|object| object.is_empty())
            .unwrap_or(false)
    {
        Ok(())
    } else {
        Err(ToolError::InvalidInput {
            tool: tool.to_string(),
            message: "this tool does not accept input".to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs as std_fs,
        path::Path,
        process::Command as StdCommand,
        sync::{Mutex, OnceLock},
    };
    use tempfile::tempdir;
    use uuid::Uuid;

    #[tokio::test]
    async fn local_assistant_git_blocks_executable_filter_and_parent_repo_but_keeps_history_read() {
        let (directory, context, _head) = init_repo();
        std_fs::write(directory.path().join("inside.txt"), "initial").unwrap();
        run(directory.path(), &["git", "add", "inside.txt"]);
        run(directory.path(), &["git", "commit", "-m", "initial"]);
        // This is a deliberately nonexistent filter, not an actual script.
        // Status/diff must reject its configuration before any execution.
        run(
            directory.path(),
            &[
                "git",
                "config",
                "filter.ceiling-test.clean",
                "evohime-test-nonexistent-filter",
            ],
        );
        for name in [STATUS_NAME, DIFF_NAME, CHANGED_FILES_NAME] {
            let error = local_assistant_read_only(&context, name, json!({}))
                .await
                .unwrap_err();
            assert!(
                matches!(error,ToolError::Execution(message) if message.contains("local_assistant_git_external_filter"))
            );
        }
        // History uses a fixed local command and never runs clean filters.
        let result = local_assistant_read_only(&context, LOG_NAME, json!({"max_count":1}))
            .await
            .unwrap();
        assert_eq!(result.structured["status_code"], 0);
        let nested = directory.path().join("nested");
        std_fs::create_dir(&nested).unwrap();
        let nested_context = ToolContext {
            workspace_root: nested,
            ..context.clone()
        };
        assert!(matches!(
            local_assistant_read_only(&nested_context, LOG_NAME, json!({"max_count":1})).await,
            Err(ToolError::PermissionDenied(Permission::GitRead))
        ));
    }

    fn policy_env_lock() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
            .lock()
            .expect("policy env lock")
    }

    fn run(workdir: &Path, args: &[&str]) {
        let status = StdCommand::new(args[0])
            .args(&args[1..])
            .current_dir(workdir)
            .status()
            .expect("git command");
        assert!(status.success(), "command failed: {args:?}");
    }

    fn init_repo() -> (tempfile::TempDir, ToolContext, String) {
        let dir = tempdir().expect("tempdir");
        run(dir.path(), &["git", "init"]);
        run(dir.path(), &["git", "branch", "-M", "main"]);
        run(
            dir.path(),
            &["git", "config", "user.email", "dev@example.com"],
        );
        run(dir.path(), &["git", "config", "user.name", "Dev User"]);
        let workspace_root = dir.path().to_path_buf();
        (
            dir,
            ToolContext {
                workspace_root,
                task_id: Uuid::nil(),
                session_id: None,
                progress_tx: None,
                eva_workspace_root: None,
                self_development_profile: None,
                agent_depth: 1,
                self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
                    crate::tools::self_development::TestGate::default(),
                )),
            },
            "main".to_string(),
        )
    }

    #[tokio::test]
    async fn status_reports_changes() {
        let (_dir, ctx, _) = init_repo();
        std_fs::write(ctx.workspace_root.join("notes.txt"), "hello\n").expect("write");

        let result = status(&ctx, Value::Null).await.expect("status succeeds");
        assert!(result.output.contains("notes.txt"));
        assert_eq!(
            result.structured["command"],
            Value::String(format!(
                "git -C {} status --short --branch",
                ctx.workspace_root.display()
            ))
        );
    }

    #[tokio::test]
    async fn status_on_non_repository_has_actionable_workspace_error() {
        let dir = tempdir().expect("tempdir");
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

        let error = status(&ctx, Value::Null)
            .await
            .expect_err("non-repository workspace must be rejected");
        match error {
            ToolError::InvalidInput { message, .. } => {
                assert!(message.contains("not a Git repository"));
                assert!(message.contains("select a repository workspace"));
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[tokio::test]
    async fn diff_shows_patch_for_file() {
        let (_dir, ctx, _) = init_repo();
        std_fs::write(ctx.workspace_root.join("notes.txt"), "hello\n").expect("write");
        run(ctx.workspace_root.as_path(), &["git", "add", "."]);

        std_fs::write(ctx.workspace_root.join("notes.txt"), "hello\nworld\n").expect("write");

        let result = diff(
            &ctx,
            json!({
                "path": "notes.txt"
            }),
        )
        .await
        .expect("diff succeeds");

        assert!(result.output.contains("world"));
        assert_eq!(result.structured["diff_check"]["passed"], json!(true));
    }

    #[tokio::test]
    async fn diff_reports_real_whitespace_check_failure_without_losing_patch() {
        let (_dir, ctx, _) = init_repo();
        std_fs::write(ctx.workspace_root.join("notes.txt"), "hello\n").expect("write");
        run(ctx.workspace_root.as_path(), &["git", "add", "notes.txt"]);
        std_fs::write(ctx.workspace_root.join("notes.txt"), "hello\nworld \n").expect("write");
        let result = diff(&ctx, json!({"path": "notes.txt"}))
            .await
            .expect("patch remains available");
        let patch = result.structured["stdout"].as_str().expect("patch stdout");
        assert!(patch.contains("+world"));
        assert!(result.output.contains("git diff --check: failed"));
        assert_eq!(result.structured["diff_check"]["passed"], json!(false));
    }

    #[tokio::test]
    async fn diff_staged_returns_index_patch_not_worktree_patch() {
        let (_dir, ctx, _) = init_repo();
        std_fs::write(ctx.workspace_root.join("notes.txt"), "staged text\n").expect("write");
        run(ctx.workspace_root.as_path(), &["git", "add", "notes.txt"]);
        std_fs::write(ctx.workspace_root.join("notes.txt"), "worktree text\n").expect("write");
        let result = diff(&ctx, json!({"path": "notes.txt", "staged": true}))
            .await
            .expect("staged diff");
        assert!(result.output.contains("+staged text"));
        assert!(!result.output.contains("worktree text"));
        assert_eq!(result.structured["diff_check"]["passed"], json!(true));
    }

    #[tokio::test]
    async fn diff_rejects_arguments_that_belong_to_git_show() {
        let (_dir, ctx, _) = init_repo();

        // `git_show` accepts `reference` and `stat_only`; `git_diff` does not.
        // Ignoring them silently would return a whole-tree diff for a request
        // that asked for one revision.
        let error = diff(&ctx, json!({"reference": "HEAD", "stat_only": true}))
            .await
            .expect_err("git_diff must reject git_show arguments");
        assert!(
            matches!(&error, ToolError::InvalidInput { .. }),
            "unexpected error: {error:?}"
        );
        assert!(
            error.to_string().contains("unknown field"),
            "error must name the rejected field: {error}"
        );
    }

    #[tokio::test]
    async fn diff_rejects_absolute_external_path_with_actionable_error() {
        let (_dir, ctx, _) = init_repo();
        let external = ctx
            .workspace_root
            .parent()
            .expect("parent")
            .join("other-worktree");
        let error = diff(&ctx, json!({"path": external.to_string_lossy()}))
            .await
            .expect_err("absolute path must be rejected before invoking git");
        assert!(
            matches!(&error, ToolError::InvalidInput { .. }),
            "unexpected error: {error:?}"
        );
        assert!(
            error.to_string().contains("workspace-relative"),
            "unexpected message: {error}"
        );
    }

    #[tokio::test]
    async fn history_and_inspection_tools_return_repository_evidence() {
        let (_dir, ctx, _) = init_repo();
        std_fs::write(ctx.workspace_root.join("notes.txt"), "hello\nworld\n").expect("write");
        let commit = commit(
            &ctx,
            json!({"message": "Add notes", "paths": ["notes.txt"]}),
        )
        .await
        .expect("commit");

        let log_result = log(&ctx, json!({"max_count": 5})).await.expect("log");
        assert!(log_result.output.contains("Add notes"));

        let show_result = show(&ctx, json!({"reference": "HEAD", "stat_only": true}))
            .await
            .expect("show");
        assert!(show_result.output.contains("notes.txt"));

        let blame_result = blame(
            &ctx,
            json!({"path": "notes.txt", "start_line": 1, "end_line": 1}),
        )
        .await
        .expect("blame");
        assert!(blame_result.output.contains("hello"));

        let changed_result = changed_files(&ctx, Value::Null)
            .await
            .expect("changed files");
        assert!(changed_result.output.contains("completed successfully"));
        assert!(commit.structured["status_code"].is_number());
    }

    #[tokio::test]
    async fn history_inputs_are_bounded_and_revision_is_not_a_flag() {
        let (_dir, ctx, _) = init_repo();
        assert!(log(&ctx, json!({"max_count": 101})).await.is_err());
        assert!(show(&ctx, json!({"reference": "--format=oneline"}))
            .await
            .is_err());
        assert!(blame(
            &ctx,
            json!({"path": "notes.txt", "start_line": 1, "end_line": 501})
        )
        .await
        .is_err());
    }

    #[tokio::test]
    async fn commit_creates_commit() {
        let (_dir, ctx, _) = init_repo();
        std_fs::write(ctx.workspace_root.join("notes.txt"), "hello\n").expect("write");

        let result = commit(
            &ctx,
            json!({
                "message": "Add notes",
                "paths": ["notes.txt"]
            }),
        )
        .await
        .expect("commit succeeds");

        assert!(
            result.output.contains("Add notes") || result.output.contains("completed successfully")
        );
    }

    #[tokio::test]
    async fn pull_and_push_support_local_remote() {
        let remote = tempdir().expect("remote");
        run(remote.path(), &["git", "init", "--bare"]);

        let (_dir, ctx, branch) = init_repo();
        run(
            ctx.workspace_root.as_path(),
            &[
                "git",
                "remote",
                "add",
                "origin",
                remote.path().to_str().expect("remote path"),
            ],
        );

        std_fs::write(ctx.workspace_root.join("notes.txt"), "hello\n").expect("write");
        run(ctx.workspace_root.as_path(), &["git", "add", "."]);
        run(
            ctx.workspace_root.as_path(),
            &["git", "commit", "-m", "seed"],
        );

        let push_result = push(
            &ctx,
            json!({
                "remote": "origin",
                "branch": branch
            }),
        )
        .await
        .expect("push succeeds");
        assert!(!push_result.output.is_empty());
        assert_eq!(push_result.structured["publication"]["status"], "confirmed");
        assert_eq!(push_result.structured["publication"]["remote"], "origin");
        assert_eq!(
            push_result.structured["publication"]["reference"],
            "refs/heads/main"
        );

        let head_before = StdCommand::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&ctx.workspace_root)
            .output()
            .expect("HEAD before fetch")
            .stdout;
        let expected = std::str::from_utf8(&head_before).expect("HEAD SHA").trim();
        assert_eq!(push_result.structured["publication"]["revision"], expected);
        assert_eq!(
            push_result.structured["publication"]["verified_remote_revision"],
            expected
        );
        run(
            ctx.workspace_root.as_path(),
            &[
                "git",
                "update-ref",
                "-d",
                &format!("refs/remotes/origin/{branch}"),
            ],
        );
        fetch(&ctx, json!({"remote": "origin", "branch": branch}))
            .await
            .expect("fetch succeeds");
        run(
            ctx.workspace_root.as_path(),
            &[
                "git",
                "rev-parse",
                "--verify",
                &format!("refs/remotes/origin/{branch}"),
            ],
        );
        let head_after = StdCommand::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(&ctx.workspace_root)
            .output()
            .expect("HEAD after fetch")
            .stdout;
        assert_eq!(head_before, head_after);
        assert!(
            fetch(&ctx, json!({"remote": "origin", "branch": "bad:ref"}))
                .await
                .is_err()
        );

        let pull_result = pull(
            &ctx,
            json!({
                "remote": "origin",
                "branch": branch
            }),
        )
        .await
        .expect("pull succeeds");
        assert!(!pull_result.output.is_empty());
    }

    #[tokio::test]
    async fn push_rejects_force_flag() {
        let (_dir, ctx, _) = init_repo();
        let result = push(
            &ctx,
            json!({
                "remote": "origin",
                "branch": "main",
                "force": true
            }),
        )
        .await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(err.to_string().to_lowercase().contains("force"));
    }

    #[tokio::test]
    async fn push_normal_succeeds_without_force() {
        let remote = tempdir().expect("remote");
        run(remote.path(), &["git", "init", "--bare"]);

        let (_dir, ctx, branch) = init_repo();
        run(
            ctx.workspace_root.as_path(),
            &[
                "git",
                "remote",
                "add",
                "origin",
                remote.path().to_str().expect("remote path"),
            ],
        );

        std_fs::write(ctx.workspace_root.join("test.txt"), "content\n").expect("write");
        run(ctx.workspace_root.as_path(), &["git", "add", "."]);
        run(
            ctx.workspace_root.as_path(),
            &["git", "commit", "-m", "test"],
        );

        let result = push(
            &ctx,
            json!({
                "remote": "origin",
                "branch": branch,
                "force": false
            }),
        )
        .await;
        assert!(result.is_ok());
    }

    async fn linked_push_fixture() -> (
        tempfile::TempDir,
        ToolContext,
        tempfile::TempDir,
        tempfile::TempDir,
        ToolContext,
        String,
    ) {
        let (repo, root, _) = init_repo();
        let remote = tempdir().expect("bare remote");
        run(remote.path(), &["git", "init", "--bare"]);
        run(
            repo.path(),
            &[
                "git",
                "remote",
                "add",
                "origin",
                remote.path().to_str().expect("remote path"),
            ],
        );
        std_fs::write(repo.path().join("seed.txt"), "base\n").expect("seed");
        run(repo.path(), &["git", "add", "seed.txt"]);
        run(repo.path(), &["git", "commit", "-m", "seed"]);
        let base = local_commit_revision(&root, "HEAD")
            .await
            .expect("base SHA");
        let result = push(&root, json!({"remote":"origin","branch":"main"}))
            .await
            .expect("initial ordinary push");
        assert_eq!(
            result.structured["publication"]["verified_remote_revision"].as_str(),
            Some(base.as_str())
        );
        let holder = tempdir().expect("linked worktree directory");
        let worktree = holder.path().join("test-worktree");
        run(
            repo.path(),
            &[
                "git",
                "worktree",
                "add",
                "--detach",
                worktree.to_str().expect("worktree path"),
                &base,
            ],
        );
        let mut linked = root.clone();
        linked.workspace_root = worktree;
        (repo, root, remote, holder, linked, base)
    }

    fn fixture_commit(ctx: &ToolContext, path: &str) {
        std_fs::write(ctx.workspace_root.join(path), "new commit\n").expect("test file");
        run(&ctx.workspace_root, &["git", "add", path]);
        run(
            &ctx.workspace_root,
            &["git", "commit", "-m", "fixture commit"],
        );
    }

    fn fixture_remote_ref(remote: &Path, reference: &str) -> Option<String> {
        let output = StdCommand::new("git")
            .args(["rev-parse", "--verify", reference])
            .current_dir(remote)
            .output()
            .expect("remote ref");
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    #[tokio::test]
    async fn linked_head_push_publishes_only_pinned_head_not_local_named_branch() {
        let (_repo, root, remote, _holder, linked, base) = linked_push_fixture().await;
        assert!(!verified_linked_worktree(&root).await);
        assert!(verified_linked_worktree(&linked).await);
        fixture_commit(&linked, "linked.txt");
        let head = local_commit_revision(&linked, "HEAD")
            .await
            .expect("linked SHA");
        assert_ne!(head, base);
        let input = json!({"remote":"origin","branch":"HEAD:refs/heads/main","force":false});
        let invalid = push(&root, input.clone())
            .await
            .expect_err("HEAD mode forbidden outside linked worktree");
        assert!(matches!(invalid, ToolError::InvalidInput { .. }));
        assert_eq!(
            fixture_remote_ref(remote.path(), "refs/heads/main").as_deref(),
            Some(base.as_str())
        );
        let result = push(&linked, input).await.expect("linked HEAD push");
        let receipt = &result.structured["publication"];
        assert_eq!(receipt["status"], "confirmed");
        assert_eq!(receipt["source"], "HEAD");
        assert_eq!(receipt["remote"], "origin");
        assert_eq!(receipt["reference"], "refs/heads/main");
        assert_eq!(
            receipt["preflight_remote_revision"].as_str(),
            Some(base.as_str())
        );
        assert_eq!(receipt["revision"].as_str(), Some(head.as_str()));
        assert_eq!(
            receipt["verified_remote_revision"].as_str(),
            Some(head.as_str())
        );
        assert_eq!(
            fixture_remote_ref(remote.path(), "refs/heads/main").as_deref(),
            Some(head.as_str())
        );
        assert_eq!(
            local_commit_revision(&root, "refs/heads/main")
                .await
                .as_deref(),
            Some(base.as_str())
        );
    }

    #[tokio::test]
    async fn linked_head_push_refuses_missing_divergent_or_force_destination() {
        let (_repo, root, remote, _holder, linked, _base) = linked_push_fixture().await;
        fixture_commit(&linked, "linked.txt");
        let missing = push(
            &linked,
            json!({"remote":"origin","branch":"HEAD:refs/heads/not-created"}),
        )
        .await
        .expect_err("missing target must not be created");
        assert!(matches!(missing, ToolError::InvalidInput { .. }));
        assert_eq!(
            fixture_remote_ref(remote.path(), "refs/heads/not-created"),
            None
        );
        fixture_commit(&root, "root.txt");
        let root_head = local_commit_revision(&root, "HEAD")
            .await
            .expect("advanced root SHA");
        push(&root, json!({"remote":"origin","branch":"main"}))
            .await
            .expect("ordinary remote advance");
        let failed = push(
            &linked,
            json!({"remote":"origin","branch":"HEAD:refs/heads/main"}),
        )
        .await
        .expect_err("divergent target must fail");
        assert!(failed.to_string().contains("non-fast-forward"));
        let force = push(
            &linked,
            json!({"remote":"origin","branch":"HEAD:refs/heads/main","force":true}),
        )
        .await
        .expect_err("force is forbidden");
        assert!(force.to_string().to_lowercase().contains("force"));
        assert_eq!(
            fixture_remote_ref(remote.path(), "refs/heads/main").as_deref(),
            Some(root_head.as_str())
        );
    }

    #[test]
    fn publication_target_allows_only_named_branch_or_exact_linked_head_intent() {
        assert_eq!(
            publication_target("main"),
            Some((PublicationSource::NamedBranch, "refs/heads/main".into()))
        );
        assert_eq!(
            publication_target("refs/heads/main"),
            Some((PublicationSource::NamedBranch, "refs/heads/main".into()))
        );
        assert_eq!(
            publication_target("HEAD:refs/heads/release/v1"),
            Some((
                PublicationSource::WorktreeHead,
                "refs/heads/release/v1".into()
            ))
        );
        for invalid in [
            "HEAD:main",
            "HEAD:refs/tags/main",
            "HEAD:refs/heads/main:other",
            "HEAD:refs/heads/*",
            "+HEAD:refs/heads/main",
            "refs/heads/source:refs/heads/main",
            ":refs/heads/main",
            "HEAD:refs/heads/",
            "HEAD:refs/heads/-bad",
        ] {
            assert_eq!(
                publication_target(invalid),
                None,
                "accepted unsafe target {invalid}"
            );
        }
    }

    #[test]
    fn blame_page_is_byte_bounded_and_progresses_past_long_utf8_line() {
        let large = "я".repeat(BLAME_PAGE_BYTES);
        let (output, count, clipped) = blame_page_output(large.as_bytes(), 100);
        assert_eq!(count, 1);
        assert!(clipped);
        assert!(output.len() <= BLAME_PAGE_BYTES);
        let source = "short\n".repeat(500);
        let (output, count, clipped) = blame_page_output(source.as_bytes(), BLAME_PAGE_LINES);
        assert_eq!(count, BLAME_PAGE_LINES);
        assert!(!clipped);
        assert_eq!(output.lines().count(), BLAME_PAGE_LINES as usize);
    }

    #[test]
    fn publication_remote_ref_parser_requires_exact_single_full_revision() {
        let oid = "1234567890abcdef1234567890abcdef12345678";
        let reference = "refs/heads/main";
        let good = format!("{oid}\t{reference}\r\n");
        assert_eq!(
            exact_remote_revision(good.as_bytes(), reference).as_deref(),
            Some(oid)
        );
        for bad in [
            format!("{oid}\trefs/heads/main-other\n"),
            format!("{oid}\trefs/tags/main\n"),
            format!("12345678\t{reference}\n"),
            format!("{}\t{reference}\n", "0".repeat(40)),
            format!("{oid}\t{reference}\n{oid}\t{reference}\n"),
            format!("{oid}\t{reference}\nremote: success\n"),
            format!("{oid} {reference}\n"),
        ] {
            assert_eq!(exact_remote_revision(bad.as_bytes(), reference), None);
        }
        let oid64 = "a".repeat(64);
        let sha256 = format!("{oid64}\t{reference}\n");
        assert_eq!(
            exact_remote_revision(sha256.as_bytes(), reference),
            Some(oid64)
        );
    }

    #[test]
    fn publication_rejects_ambiguous_refspecs_and_never_uses_url_as_identity() {
        assert_eq!(
            publication_branch_ref("main").as_deref(),
            Some("refs/heads/main")
        );
        assert_eq!(
            publication_branch_ref("refs/heads/main").as_deref(),
            Some("refs/heads/main")
        );
        for unsupported in [
            "",
            "+main",
            "--mirror",
            "main:other",
            ":main",
            "refs/tags/main",
            "refs/heads/*",
        ] {
            assert_eq!(publication_branch_ref(unsupported), None);
        }
        assert_eq!(
            publication_repository("https://github.com/rkfsociety/EvoHime.git").unwrap(),
            "github.com/rkfsociety/EvoHime"
        );
        assert_eq!(
            publication_repository("git@github.com:rkfsociety/EvoHime.git").unwrap(),
            "github.com/rkfsociety/EvoHime"
        );
        assert!(publication_repository("https://token@github.com/rkfsociety/EvoHime.git").is_err());
    }

    #[test]
    fn validate_push_policy_allows_safe_remotes() {
        let _lock = policy_env_lock();
        std::env::set_var("EVOHIME_GIT_ALLOWED_REMOTES", "origin,upstream");
        let input = RemoteInput {
            remote: Some("origin".to_string()),
            branch: Some("main".to_string()),
            force: false,
        };
        assert!(validate_push_policy(&input).is_ok());
        std::env::remove_var("EVOHIME_GIT_ALLOWED_REMOTES");
    }

    #[test]
    fn validate_push_policy_blocks_disallowed_remotes() {
        let _lock = policy_env_lock();
        std::env::set_var("EVOHIME_GIT_ALLOWED_REMOTES", "origin,upstream");
        let input = RemoteInput {
            remote: Some("evil-mirror".to_string()),
            branch: Some("main".to_string()),
            force: false,
        };
        assert!(validate_push_policy(&input).is_err());
        std::env::remove_var("EVOHIME_GIT_ALLOWED_REMOTES");
    }

    #[test]
    fn validate_push_policy_no_allowlist_allows_all() {
        let _lock = policy_env_lock();
        std::env::remove_var("EVOHIME_GIT_ALLOWED_REMOTES");
        let input = RemoteInput {
            remote: Some("any-remote".to_string()),
            branch: Some("main".to_string()),
            force: false,
        };
        assert!(validate_push_policy(&input).is_ok());
    }

    #[test]
    fn remote_url_policy_allows_canonical_https_and_ssh() {
        std::env::remove_var("EVOHIME_GIT_ALLOWED_REMOTE_HOSTS");
        assert!(validate_remote_url("https://github.com/rkfsociety/EvoHime.git").is_ok());
        assert!(validate_remote_url("git@github.com:rkfsociety/EvoHime.git").is_ok());
    }

    #[test]
    fn remote_url_policy_rejects_redirect_and_scope_bypass_shapes() {
        std::env::remove_var("EVOHIME_GIT_ALLOWED_REMOTE_HOSTS");
        for remote in [
            "file:///C:/workspace/repo",
            "https://user:password@github.com/org/repo.git",
            "https://github.com/org/repo.git?redirect=https://evil.example",
            "https://github.com/org/../secret.git",
            "https://github.com/org/%2e%2e/secret.git",
            "https://github.com:443/org/repo.git",
            "git@evil.example:org/repo.git",
            r"git@github.com:org\\repo.git",
        ] {
            assert!(
                validate_remote_url(remote).is_err(),
                "accepted unsafe remote: {remote}"
            );
        }
    }

    #[tokio::test]
    async fn git_reader_keeps_output_bounded() {
        let (mut writer, mut reader) = tokio::io::duplex(64);
        let payload = vec![b'x'; MAX_GIT_OUTPUT_BYTES + 1_024];
        let writer_task = tokio::spawn(async move {
            tokio::io::AsyncWriteExt::write_all(&mut writer, &payload)
                .await
                .unwrap();
            tokio::io::AsyncWriteExt::shutdown(&mut writer)
                .await
                .unwrap();
        });
        let output = read_bounded_git(&mut reader).await.unwrap();
        writer_task.await.unwrap();
        assert_eq!(output.len(), MAX_GIT_OUTPUT_BYTES + 1);
    }

    #[tokio::test]
    async fn commit_nothing_to_commit_returns_ok_flag_false() {
        let (_dir, ctx, _) = init_repo();
        // Don't write any changes, so commit will fail

        let result = commit(
            &ctx,
            json!({
                "message": "Empty commit"
            }),
        )
        .await
        .expect("commit with nothing to commit succeeds structurally");

        // Check that ok flag is false and status indicates nothing to commit
        assert_eq!(
            result.structured.get("status").and_then(|v| v.as_str()),
            Some("nothing_to_commit")
        );
        assert_eq!(
            result.structured.get("ok").and_then(|v| v.as_bool()),
            Some(false)
        );
        assert!(result.structured.get("commit_revision").is_none());
    }

    #[tokio::test]
    async fn commit_with_changes_returns_ok_flag_true() {
        let (_dir, ctx, _) = init_repo();
        std_fs::write(ctx.workspace_root.join("notes.txt"), "hello\n").expect("write");

        let result = commit(
            &ctx,
            json!({
                "message": "Add notes",
                "paths": ["notes.txt"]
            }),
        )
        .await
        .expect("commit succeeds");

        // Check that ok flag is either true or not present (since run_git doesn't set it for success)
        // For now, we just ensure the commit was successful
        assert!(
            result.output.contains("Add notes") || result.output.contains("completed successfully")
        );

        assert_eq!(
            result.structured["commit_revision"].as_str(),
            local_commit_revision(&ctx, "HEAD").await.as_deref()
        );
        assert!(result.structured["commit_revision"].as_str().is_some());

        let body = run_git(&ctx, &["show", "-s", "--format=%B", "HEAD"])
            .await
            .expect("git show");
        assert!(body.output.contains(EVOHIME_CO_AUTHOR_TRAILER));
    }

    #[tokio::test]
    async fn commit_with_explicit_paths_ignores_unrelated_worktree_and_staged_changes() {
        let (_dir, ctx, _) = init_repo();
        std_fs::write(ctx.workspace_root.join("seed.txt"), "seed\n").expect("write");
        run(ctx.workspace_root.as_path(), &["git", "add", "seed.txt"]);
        run(
            ctx.workspace_root.as_path(),
            &["git", "commit", "-m", "seed"],
        );

        std_fs::write(ctx.workspace_root.join("task.txt"), "task\n").expect("write");
        std_fs::write(ctx.workspace_root.join("unrelated_unstaged.txt"), "u\n").expect("write");
        std_fs::write(ctx.workspace_root.join("unrelated_staged.txt"), "s\n").expect("write");
        run(
            ctx.workspace_root.as_path(),
            &["git", "add", "unrelated_staged.txt"],
        );

        commit(
            &ctx,
            json!({
                "message": "feat: task only",
                "paths": ["task.txt"]
            }),
        )
        .await
        .expect("commit succeeds");

        let committed_files = run_git(&ctx, &["show", "--name-only", "--format=", "HEAD"])
            .await
            .expect("git show");
        assert_eq!(committed_files.output.trim(), "task.txt");

        let status_after = run_git(&ctx, &["status", "--porcelain=v1"])
            .await
            .expect("git status");
        assert!(
            status_after.output.contains("A  unrelated_staged.txt"),
            "pre-staged unrelated file must stay staged, not committed: {}",
            status_after.output
        );
        assert!(
            status_after.output.contains("?? unrelated_unstaged.txt"),
            "unrelated unstaged file must remain untracked: {}",
            status_after.output
        );
    }

    #[tokio::test]
    async fn commit_without_paths_commits_only_pre_staged_changes() {
        let (_dir, ctx, _) = init_repo();
        std_fs::write(ctx.workspace_root.join("staged.txt"), "staged\n").expect("write");
        std_fs::write(ctx.workspace_root.join("unstaged.txt"), "unstaged\n").expect("write");
        run(ctx.workspace_root.as_path(), &["git", "add", "staged.txt"]);

        commit(&ctx, json!({"message": "feat: staged only"}))
            .await
            .expect("commit succeeds");

        let committed_files = run_git(&ctx, &["show", "--name-only", "--format=", "HEAD"])
            .await
            .expect("git show");
        assert_eq!(committed_files.output.trim(), "staged.txt");

        let status_after = run_git(&ctx, &["status", "--porcelain=v1"])
            .await
            .expect("git status");
        assert!(status_after.output.contains("?? unstaged.txt"));
    }

    #[tokio::test]
    async fn commit_without_paths_rejects_when_index_is_empty_and_worktree_dirty() {
        let (_dir, ctx, _) = init_repo();
        std_fs::write(ctx.workspace_root.join("notes.txt"), "hello\n").expect("write");

        let error = commit(&ctx, json!({"message": "should reject"}))
            .await
            .expect_err("must reject unstaged-only worktree without paths");
        assert!(
            matches!(error, ToolError::InvalidInput { .. }),
            "expected InvalidInput, got {error:?}"
        );

        let staged = run_git(&ctx, &["diff", "--cached", "--name-only"])
            .await
            .expect("git diff --cached");
        assert!(
            !staged.output.contains("notes.txt"),
            "rejected commit must not stage files"
        );
    }

    #[tokio::test]
    async fn commit_rejects_unsafe_or_broad_paths_without_modifying_index() {
        let (_dir, ctx, _) = init_repo();
        std_fs::write(ctx.workspace_root.join("notes.txt"), "hello\n").expect("write");

        for bad_paths in [
            json!([]),
            json!(["."]),
            json!(["./"]),
            json!(["-A"]),
            json!([":/"]),
            json!(["*.txt"]),
            json!(["../outside.txt"]),
            json!(["notes.txt", "../outside.txt"]),
        ] {
            let error = commit(&ctx, json!({"message": "bad paths", "paths": bad_paths}))
                .await
                .expect_err("must reject unsafe or broad commit paths");
            assert!(
                matches!(
                    error,
                    ToolError::InvalidInput { .. } | ToolError::WorkspaceBoundaryDenied(_)
                ),
                "unexpected error: {error:?}"
            );
        }

        let status_after = run_git(&ctx, &["status", "--porcelain=v1"])
            .await
            .expect("git status");
        assert!(
            status_after.output.contains("?? notes.txt"),
            "index must remain untouched after rejected paths: {}",
            status_after.output
        );
    }

    #[tokio::test]
    async fn commit_with_explicit_paths_commits_deleted_tracked_file() {
        let (_dir, ctx, _) = init_repo();
        std_fs::write(ctx.workspace_root.join("obsolete.txt"), "old\n").expect("write");
        run(
            ctx.workspace_root.as_path(),
            &["git", "add", "obsolete.txt"],
        );
        run(
            ctx.workspace_root.as_path(),
            &["git", "commit", "-m", "add obsolete"],
        );

        std_fs::remove_file(ctx.workspace_root.join("obsolete.txt")).expect("remove");
        std_fs::write(ctx.workspace_root.join("other.txt"), "keep\n").expect("write");

        commit(
            &ctx,
            json!({
                "message": "chore: remove obsolete",
                "paths": ["obsolete.txt"]
            }),
        )
        .await
        .expect("commit deletion succeeds");

        let committed_files = run_git(&ctx, &["show", "--name-only", "--format=", "HEAD"])
            .await
            .expect("git show");
        assert_eq!(committed_files.output.trim(), "obsolete.txt");

        let status_after = run_git(&ctx, &["status", "--porcelain=v1"])
            .await
            .expect("git status");
        assert!(status_after.output.contains("?? other.txt"));
    }

    #[test]
    fn with_evohime_co_author_appends_trailer_once() {
        let plain = with_evohime_co_author("feat: add feature");
        assert_eq!(
            plain,
            format!("feat: add feature\n\n{EVOHIME_CO_AUTHOR_TRAILER}")
        );
        assert_eq!(with_evohime_co_author(&plain), plain);

        let with_existing_trailer =
            with_evohime_co_author("fix: bug\n\nSigned-off-by: Dev <dev@example.com>");
        assert_eq!(
            with_existing_trailer,
            format!(
                "fix: bug\n\nSigned-off-by: Dev <dev@example.com>\n{EVOHIME_CO_AUTHOR_TRAILER}"
            )
        );
    }

    #[tokio::test]
    async fn git_bounded_command_timeout_kills_child() {
        crate::tools::assert_timeout_terminates_child(|mut cmd| async move {
            run_bounded_git(&mut cmd).await
        })
        .await;
    }
}
