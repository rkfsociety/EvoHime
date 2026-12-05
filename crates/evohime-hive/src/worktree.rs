//! Automatic Git worktree isolation for Hive tasks.
//!
//! Ordinary chats and the Hive can target the same repository at the same time.
//! To prevent concurrent edits and Git index lock contention, each Hive task
//! runs in its own detached worktree under the selected project's ignored
//! `.evohime/worktrees/hive/` directory whenever the target directory is a Git
//! repository with an existing `HEAD` commit.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use evohime_hive_contract::{HiveJournalProvider, HiveWorktreeLeaseRequest};
use tokio::{io::AsyncWriteExt, process::Command};

/// Active detached worktree allocated for a single Hive task.
#[derive(Debug, Clone)]
pub struct HiveWorktreeLease {
    /// Base Git repository root directory.
    pub base_root: PathBuf,
    /// Isolated detached worktree root directory.
    pub worktree_root: PathBuf,
    /// Stable identifier of the worktree lease.
    pub worktree_id: String,
    /// Commit from which this detached worktree was created.
    pub base_commit: String,
}

fn worktree_branch_name(worktree_id: &str) -> String {
    format!("hive/{worktree_id}")
}

/// Outcome of finalizing an isolated Hive task worktree after execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeIntegrationOutcome {
    /// Task is still running in a detached workflow; worktree kept intact.
    SkippedActive,
    /// Worktree had uncommitted changes and was preserved.
    PreservedDirty,
    /// Worktree had local commits that could not be integrated automatically.
    PreservedCommitted,
    /// Worktree had no new commits and was removed cleanly.
    RemovedClean,
    /// Worktree commits were integrated into the base branch and the worktree was removed.
    Integrated,
}

fn sanitize_worktree_id(task_id: &str) -> String {
    let suffix: String = task_id
        .bytes()
        .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        .take(48)
        .map(char::from)
        .collect();
    if suffix.is_empty() {
        format!("hive-{}", uuid::Uuid::new_v4())
    } else {
        format!("hive-{suffix}")
    }
}

fn workspace_scope_id(base_root: &Path) -> String {
    let canonical = base_root
        .canonicalize()
        .unwrap_or_else(|_| base_root.to_path_buf());
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in canonical.to_string_lossy().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn project_hive_worktree_base_dir(base_root: &Path) -> PathBuf {
    base_root.join(".evohime").join("worktrees").join("hive")
}

fn legacy_hive_worktree_base_dir(base_root: &Path) -> PathBuf {
    let data_dir = std::env::var_os("EVOHIME_DATA_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .filter(|value| !value.is_empty())
                .map(|value| PathBuf::from(value).join("EvoHime"))
        })
        .unwrap_or_else(|| std::env::temp_dir().join("EvoHime"));
    data_dir
        .join("hive-worktrees")
        .join(workspace_scope_id(base_root))
}

fn hive_worktree_base_dirs(base_root: &Path, override_dir: Option<&Path>) -> Vec<PathBuf> {
    if let Some(path) = override_dir {
        return vec![path.to_path_buf()];
    }
    let mut paths = vec![
        project_hive_worktree_base_dir(base_root),
        legacy_hive_worktree_base_dir(base_root),
    ];
    paths.dedup();
    paths
}

async fn ensure_project_worktree_excluded(base_root: &Path) -> bool {
    const IGNORE_RULE: &str = "/.evohime/worktrees/hive/";

    let Some(output) = run_git(base_root, &["rev-parse", "--git-path", "info/exclude"]).await
    else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let exclude_path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    if exclude_path.as_os_str().is_empty() {
        return false;
    }
    let exclude_path = if exclude_path.is_absolute() {
        exclude_path
    } else {
        base_root.join(exclude_path)
    };
    let contents = match tokio::fs::read_to_string(&exclude_path).await {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return false,
    };
    if contents.lines().any(|line| line.trim() == IGNORE_RULE) {
        return true;
    }

    let Ok(mut exclude) = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&exclude_path)
        .await
    else {
        return false;
    };
    if !contents.is_empty() && !contents.ends_with('\n') && exclude.write_all(b"\n").await.is_err()
    {
        return false;
    }
    exclude
        .write_all(format!("{IGNORE_RULE}\n").as_bytes())
        .await
        .is_ok()
}

async fn ensure_project_worktree_parent(
    base_root: &Path,
    parent: &Path,
    worktree_root: &Path,
) -> bool {
    let Ok(canonical_base) = tokio::fs::canonicalize(base_root).await else {
        return false;
    };
    let mut nearest_existing = parent;
    while !nearest_existing.exists() {
        let Some(ancestor) = nearest_existing.parent() else {
            return false;
        };
        nearest_existing = ancestor;
    }
    let Ok(canonical_existing) = tokio::fs::canonicalize(nearest_existing).await else {
        return false;
    };
    if !canonical_existing.starts_with(&canonical_base)
        || tokio::fs::create_dir_all(parent).await.is_err()
    {
        return false;
    }
    let Ok(canonical_parent) = tokio::fs::canonicalize(parent).await else {
        return false;
    };
    if !canonical_parent.starts_with(&canonical_base) {
        return false;
    }
    if !worktree_root.exists() {
        return true;
    }
    match tokio::fs::canonicalize(worktree_root).await {
        Ok(canonical_worktree) => {
            canonical_worktree != canonical_parent
                && canonical_worktree.starts_with(canonical_parent)
        }
        Err(_) => false,
    }
}

async fn run_git(root: &Path, args: &[&str]) -> Option<std::process::Output> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    tokio::time::timeout(std::time::Duration::from_secs(60), command.output())
        .await
        .ok()?
        .ok()
}

/// Prepares a repository before Hive starts work in an isolated task worktree.
///
/// Clean checkouts that are strictly behind their configured upstream are
/// fast-forwarded. Dirty working trees, local unpushed commits (`ahead > 0`),
/// diverged histories, missing upstreams, or offline remotes are logged and
/// allowed to proceed from local `HEAD` so autonomous work is not blocked.
/// Only missing `HEAD` or an in-progress merge/rebase/cherry-pick in the base
/// checkout fails closed. Non-Git directories return `Ok(false)`.
pub async fn synchronize_checkout(root: &Path) -> Result<bool, String> {
    let Some(repository) = run_git(root, &["rev-parse", "--is-inside-work-tree"]).await else {
        return Ok(false);
    };
    if !repository.status.success() {
        return Ok(false);
    }
    let Some(head) = run_git(root, &["rev-parse", "--verify", "HEAD"]).await else {
        return Err("не удалось определить HEAD Git checkout".into());
    };
    if !head.status.success() {
        return Err("Git checkout ещё не содержит начального коммита".into());
    }

    for marker in ["MERGE_HEAD", "REBASE_HEAD", "CHERRY_PICK_HEAD"] {
        if run_git(root, &["rev-parse", "--verify", marker])
            .await
            .is_some_and(|output| output.status.success())
        {
            return Err("в Git checkout выполняется незавершённая операция с историей".into());
        }
    }

    let status = run_git(root, &["status", "--porcelain=v1", "--untracked-files=all"])
        .await
        .ok_or_else(|| "не удалось проверить состояние Git checkout".to_owned())?;
    if !status.status.success() {
        return Err("не удалось проверить состояние Git checkout".to_owned());
    }
    if !String::from_utf8_lossy(&status.stdout).trim().is_empty() {
        tracing::info!(
            root = %root.display(),
            "base Git checkout has uncommitted changes; skipping fast-forward and isolating Hive task in worktree"
        );
        return Ok(true);
    }

    let Some(upstream) = run_git(
        root,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
    )
    .await
    else {
        return Ok(true);
    };
    if !upstream.status.success() {
        tracing::info!(
            root = %root.display(),
            "Git checkout has no upstream tracking branch; proceeding from local HEAD"
        );
        return Ok(true);
    }
    let upstream = String::from_utf8_lossy(&upstream.stdout).trim().to_owned();
    let Some((remote, _branch)) = upstream.split_once('/') else {
        return Ok(true);
    };
    if remote.is_empty() {
        return Ok(true);
    }

    let Some(fetch) = run_git(root, &["fetch", "--no-tags", remote]).await else {
        tracing::warn!(
            root = %root.display(),
            remote = %remote,
            "failed to contact Git remote; proceeding from local HEAD"
        );
        return Ok(true);
    };
    if !fetch.status.success() {
        let detail = String::from_utf8_lossy(&fetch.stderr).trim().to_owned();
        tracing::warn!(
            root = %root.display(),
            remote = %remote,
            detail = %detail,
            "git fetch failed; proceeding from local HEAD"
        );
        return Ok(true);
    }

    let Some(counts) = run_git(
        root,
        &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"],
    )
    .await
    else {
        return Ok(true);
    };
    if !counts.status.success() {
        return Ok(true);
    }
    let counts = String::from_utf8_lossy(&counts.stdout);
    let mut values = counts.split_whitespace();
    let Some(ahead) = values.next().and_then(|value| value.parse::<u64>().ok()) else {
        return Ok(true);
    };
    let Some(behind) = values.next().and_then(|value| value.parse::<u64>().ok()) else {
        return Ok(true);
    };
    if ahead > 0 {
        tracing::info!(
            root = %root.display(),
            ahead,
            behind,
            "Git checkout is ahead of upstream; proceeding from local HEAD"
        );
        return Ok(true);
    }
    if behind > 0 {
        match run_git(root, &["merge", "--ff-only", "@{upstream}"]).await {
            Some(merge) if merge.status.success() => {}
            Some(merge) => {
                let detail = String::from_utf8_lossy(&merge.stderr).trim().to_owned();
                tracing::warn!(
                    root = %root.display(),
                    detail = %detail,
                    "fast-forward merge failed; proceeding from local HEAD"
                );
            }
            None => {
                tracing::warn!(
                    root = %root.display(),
                    "fast-forward merge timed out; proceeding from local HEAD"
                );
            }
        }
    }
    Ok(true)
}

/// Ensures an isolated detached worktree exists for a Hive task when
/// `base_root` is a Git repository with a valid `HEAD`.
///
/// Returns `None` when `base_root` is not a Git repository (for example, in
/// plain directory tests) or when worktree creation fails, allowing the caller
/// to fall back cleanly without breaking non-Git workspaces.
pub async fn prepare_for_task(
    journal: Option<&dyn HiveJournalProvider>,
    task_id: &str,
    base_root: &Path,
) -> Option<HiveWorktreeLease> {
    prepare_for_task_in(journal, task_id, base_root, None).await
}

async fn prepare_for_task_in(
    journal: Option<&dyn HiveJournalProvider>,
    task_id: &str,
    base_root: &Path,
    worktree_base_dir: Option<&Path>,
) -> Option<HiveWorktreeLease> {
    let head_output = run_git(base_root, &["rev-parse", "--verify", "HEAD"]).await?;
    if !head_output.status.success() {
        return None;
    }
    let base_commit = String::from_utf8_lossy(&head_output.stdout)
        .trim()
        .to_owned();
    if base_commit.is_empty() {
        return None;
    }

    let worktree_id = sanitize_worktree_id(task_id);
    let branch_name = worktree_branch_name(&worktree_id);
    let worktree_parent = worktree_base_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| project_hive_worktree_base_dir(base_root));
    let worktree_root = worktree_parent.join(&worktree_id);

    if worktree_base_dir.is_none() {
        let safe_path = ensure_project_worktree_excluded(base_root).await
            && ensure_project_worktree_parent(base_root, &worktree_parent, &worktree_root).await;
        if !safe_path {
            tracing::warn!(
                task_id = %task_id,
                worktree_parent = %worktree_parent.display(),
                "project worktree directory is unavailable or escapes the project; using the base workspace"
            );
            return None;
        }
    }

    if !worktree_root.exists() {
        if worktree_base_dir.is_some() && tokio::fs::create_dir_all(&worktree_parent).await.is_err()
        {
            return None;
        }
        let worktree_str = worktree_root.to_string_lossy().into_owned();
        let add_output = run_git(
            base_root,
            &[
                "worktree",
                "add",
                "-B",
                &branch_name,
                &worktree_str,
                &base_commit,
            ],
        )
        .await?;
        if !add_output.status.success() {
            tracing::warn!(
                task_id = %task_id,
                stderr = %String::from_utf8_lossy(&add_output.stderr).trim(),
                "failed to create isolated hive worktree; falling back to base workspace"
            );
            return None;
        }
    }

    if let Some(journal) = journal {
        journal
            .register_worktree_lease(HiveWorktreeLeaseRequest {
                worktree_id: worktree_id.clone(),
                task_id: task_id.to_owned(),
                base_root: base_root.to_string_lossy().into_owned(),
                branch: branch_name,
                root_ref: worktree_root.to_string_lossy().into_owned(),
                base_commit: base_commit.clone(),
            })
            .await;
    }

    Some(HiveWorktreeLease {
        base_root: base_root.to_path_buf(),
        worktree_root,
        worktree_id,
        base_commit,
    })
}

async fn remove_worktree_and_branch(
    base_root: &Path,
    worktree_root: &Path,
    branch_name: Option<&str>,
    force: bool,
) -> bool {
    let worktree_str = worktree_root.to_string_lossy().into_owned();
    let args: &[&str] = if force {
        &["worktree", "remove", "--force", &worktree_str]
    } else {
        &["worktree", "remove", &worktree_str]
    };
    let Some(remove_output) = run_git(base_root, args).await else {
        return false;
    };
    if !remove_output.status.success() {
        return false;
    }
    if let Some(branch) = branch_name.filter(|name| name.starts_with("hive/")) {
        let _ = run_git(base_root, &["branch", "-D", branch]).await;
    }
    true
}

async fn try_integrate_commits_into_base(
    base_root: &Path,
    base_commit: &str,
    wt_head: &str,
) -> bool {
    let Some(branch_out) = run_git(base_root, &["symbolic-ref", "--short", "HEAD"]).await else {
        return false;
    };
    if !branch_out.status.success()
        || String::from_utf8_lossy(&branch_out.stdout)
            .trim()
            .is_empty()
    {
        return false;
    }

    let Some(base_status) = run_git(base_root, &["status", "--porcelain"]).await else {
        return false;
    };
    if !base_status.status.success()
        || !String::from_utf8_lossy(&base_status.stdout)
            .trim()
            .is_empty()
    {
        return false;
    }

    for git_ref in ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REBASE_HEAD"] {
        if run_git(base_root, &["rev-parse", "-q", "--verify", git_ref])
            .await
            .is_some_and(|out| out.status.success())
        {
            return false;
        }
    }

    let Some(base_head_out) = run_git(base_root, &["rev-parse", "HEAD"]).await else {
        return false;
    };
    if !base_head_out.status.success() {
        return false;
    }
    let base_head = String::from_utf8_lossy(&base_head_out.stdout)
        .trim()
        .to_owned();

    if base_head == base_commit {
        let Some(merge_out) = run_git(base_root, &["merge", "--ff-only", wt_head]).await else {
            return false;
        };
        return merge_out.status.success();
    }

    let range = format!("{base_commit}..{wt_head}");
    let Some(cp_out) = run_git(base_root, &["cherry-pick", &range]).await else {
        let _ = run_git(base_root, &["cherry-pick", "--abort"]).await;
        return false;
    };
    if !cp_out.status.success() {
        let _ = run_git(base_root, &["cherry-pick", "--abort"]).await;
        return false;
    }
    true
}

/// Finalizes a Hive task worktree after execution: removes clean worktrees with
/// no new commits, and when `allow_integrate` is enabled, fast-forwards or
/// cherry-picks clean worktree commits back into the base branch before removal.
pub async fn integrate_and_cleanup(
    journal: Option<&dyn HiveJournalProvider>,
    lease: &HiveWorktreeLease,
    task_id: &str,
    allow_integrate: bool,
) -> WorktreeIntegrationOutcome {
    if !lease.worktree_root.exists() {
        return WorktreeIntegrationOutcome::RemovedClean;
    }
    if let Some(journal) = journal {
        if journal.has_active_workflow_run(task_id).await {
            return WorktreeIntegrationOutcome::SkippedActive;
        }
    }
    let Some(status_output) = run_git(&lease.worktree_root, &["status", "--porcelain"]).await
    else {
        return WorktreeIntegrationOutcome::PreservedDirty;
    };
    if !status_output.status.success()
        || !String::from_utf8_lossy(&status_output.stdout)
            .trim()
            .is_empty()
    {
        return WorktreeIntegrationOutcome::PreservedDirty;
    }

    let Some(head_output) = run_git(&lease.worktree_root, &["rev-parse", "HEAD"]).await else {
        return WorktreeIntegrationOutcome::PreservedCommitted;
    };
    if !head_output.status.success() {
        return WorktreeIntegrationOutcome::PreservedCommitted;
    }
    let wt_head = String::from_utf8_lossy(&head_output.stdout)
        .trim()
        .to_owned();
    let branch_name = worktree_branch_name(&lease.worktree_id);

    if wt_head == lease.base_commit {
        if remove_worktree_and_branch(
            &lease.base_root,
            &lease.worktree_root,
            Some(&branch_name),
            false,
        )
        .await
        {
            if let Some(journal) = journal {
                journal
                    .mark_worktree_cleanup_pending(&lease.worktree_id)
                    .await;
            }
        }
        return WorktreeIntegrationOutcome::RemovedClean;
    }

    if !allow_integrate {
        return WorktreeIntegrationOutcome::PreservedCommitted;
    }

    if !try_integrate_commits_into_base(&lease.base_root, &lease.base_commit, &wt_head).await {
        tracing::warn!(
            task_id = %task_id,
            worktree_id = %lease.worktree_id,
            "could not integrate Hive worktree commits into base checkout; preserving worktree"
        );
        return WorktreeIntegrationOutcome::PreservedCommitted;
    }

    if remove_worktree_and_branch(
        &lease.base_root,
        &lease.worktree_root,
        Some(&branch_name),
        false,
    )
    .await
    {
        if let Some(journal) = journal {
            journal
                .mark_worktree_cleanup_pending(&lease.worktree_id)
                .await;
        }
    }
    tracing::info!(
        task_id = %task_id,
        worktree_id = %lease.worktree_id,
        "integrated Hive worktree commits into base checkout and cleaned up worktree"
    );
    WorktreeIntegrationOutcome::Integrated
}

/// Removes a Hive task worktree after execution if and only if its working tree
/// is completely clean. Dirty worktrees are preserved so unintegrated work is
/// never lost.
///
/// A detached workflow started by this task may still run inside the worktree
/// after the agent has answered. Removing the directory then would break the
/// child agents' reads, so cleanup waits until every workflow run owned by the
/// task reaches a terminal state.
pub async fn cleanup_if_clean(
    journal: Option<&dyn HiveJournalProvider>,
    lease: &HiveWorktreeLease,
    task_id: &str,
) {
    let _ = integrate_and_cleanup(journal, lease, task_id, false).await;
}

/// Collects a bounded summary of uncommitted changes in `base_root` and
/// preserved Hive task worktrees with unintegrated edits or commits.
///
/// Used to give the next proactive Hive cycle visibility into interrupted work
/// after a restart or update without blocking startup.
pub async fn collect_unfinished_work_summary(
    base_root: &Path,
    exclude_task_id: Option<&str>,
) -> Option<String> {
    collect_unfinished_work_summary_in(base_root, exclude_task_id, None).await
}

async fn collect_unfinished_work_summary_in(
    base_root: &Path,
    exclude_task_id: Option<&str>,
    worktree_base_dir: Option<&Path>,
) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();

    if let Some(base_status) = run_git(base_root, &["status", "--porcelain=v1"]).await {
        if base_status.status.success() {
            let text = String::from_utf8_lossy(&base_status.stdout);
            let lines: Vec<&str> = text
                .lines()
                .map(str::trim_end)
                .filter(|line| !line.is_empty())
                .take(15)
                .collect();
            if !lines.is_empty() {
                sections.push(format!(
                    "- Незакоммиченные изменения в основном репозитории (`{}` — не затирай их, работай в своём worktree):\n  {}",
                    base_root.display(),
                    lines.join("\n  ")
                ));
            }
        }
    }

    let mut worktree_notes: Vec<String> = Vec::new();
    for worktree_parent in hive_worktree_base_dirs(base_root, worktree_base_dir) {
        if !worktree_parent.is_dir() {
            continue;
        }
        let exclude_id = exclude_task_id.map(sanitize_worktree_id);
        let base_head = run_git(base_root, &["rev-parse", "--verify", "HEAD"])
            .await
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
            .filter(|head| !head.is_empty());

        let mut candidates: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
        if let Ok(mut entries) = tokio::fs::read_dir(&worktree_parent).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !name.starts_with("hive-") {
                    continue;
                }
                if exclude_id.as_deref() == Some(name) {
                    continue;
                }
                let modified = entry
                    .metadata()
                    .await
                    .and_then(|meta| meta.modified())
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                candidates.push((modified, path));
            }
        }
        candidates.sort_by_key(|a| std::cmp::Reverse(a.0));

        for (_, worktree_root) in candidates {
            if worktree_notes.len() >= 5 {
                break;
            }
            let mut dirty_lines: Vec<String> = Vec::new();
            if let Some(status) = run_git(&worktree_root, &["status", "--porcelain=v1"]).await {
                if status.status.success() {
                    dirty_lines = String::from_utf8_lossy(&status.stdout)
                        .lines()
                        .map(str::trim_end)
                        .filter(|line| !line.is_empty())
                        .take(12)
                        .map(str::to_owned)
                        .collect();
                }
            }
            let mut commit_lines: Vec<String> = Vec::new();
            if let Some(ref base_commit) = base_head {
                let range = format!("{base_commit}..HEAD");
                if let Some(log) =
                    run_git(&worktree_root, &["log", "--oneline", "-n", "5", &range]).await
                {
                    if log.status.success() {
                        commit_lines = String::from_utf8_lossy(&log.stdout)
                            .lines()
                            .map(str::trim)
                            .filter(|line| !line.is_empty())
                            .map(str::to_owned)
                            .collect();
                    }
                }
            }
            if dirty_lines.is_empty() && commit_lines.is_empty() {
                continue;
            }
            let mut note = format!("- Worktree `{}`:", worktree_root.display());
            if !commit_lines.is_empty() {
                note.push_str("\n  Коммиты не в main:\n    ");
                note.push_str(&commit_lines.join("\n    "));
            }
            if !dirty_lines.is_empty() {
                note.push_str("\n  Незакоммиченные файлы:\n    ");
                note.push_str(&dirty_lines.join("\n    "));
            }
            worktree_notes.push(note);
        }
    }

    if !worktree_notes.is_empty() {
        sections.push(format!(
            "Сохранившиеся worktree с незавершённой работой от прошлых запусков:\n{}",
            worktree_notes.join("\n")
        ));
    }

    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

/// Removes clean, un-branched Hive worktrees whose commits are already part of
/// `base_root`'s `HEAD`, while preserving dirty worktrees and worktrees with
/// unmerged local commits.
pub async fn prune_clean_worktrees_on_startup(base_root: &Path) -> usize {
    prune_clean_worktrees_on_startup_in(base_root, None).await
}

async fn prune_clean_worktrees_on_startup_in(
    base_root: &Path,
    worktree_base_dir: Option<&Path>,
) -> usize {
    let base_head = run_git(base_root, &["rev-parse", "--verify", "HEAD"])
        .await
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|head| !head.is_empty());

    let mut pruned = 0usize;
    for worktree_parent in hive_worktree_base_dirs(base_root, worktree_base_dir) {
        let Ok(mut entries) = tokio::fs::read_dir(&worktree_parent).await else {
            continue;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.starts_with("hive-") {
                continue;
            }
            let Some(status) = run_git(&path, &["status", "--porcelain=v1"]).await else {
                continue;
            };
            if !status.status.success()
                || !String::from_utf8_lossy(&status.stdout).trim().is_empty()
            {
                continue;
            }

            if let Some(ref base_commit) = base_head {
                let Some(wt_head_out) = run_git(&path, &["rev-parse", "--verify", "HEAD"]).await
                else {
                    continue;
                };
                if !wt_head_out.status.success() {
                    continue;
                }
                let wt_head = String::from_utf8_lossy(&wt_head_out.stdout)
                    .trim()
                    .to_owned();
                if wt_head != *base_commit {
                    let Some(ancestor) = run_git(
                        base_root,
                        &["merge-base", "--is-ancestor", &wt_head, base_commit],
                    )
                    .await
                    else {
                        continue;
                    };
                    if !ancestor.status.success() {
                        continue;
                    }
                }
            }

            let branch_name = worktree_branch_name(name);
            if remove_worktree_and_branch(base_root, &path, Some(&branch_name), true).await {
                pruned += 1;
            }
        }
    }

    if pruned > 0 {
        let _ = run_git(base_root, &["worktree", "prune"]).await;
    }
    pruned
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(root: &Path, args: &[&str]) -> std::process::Output {
        std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .expect("git command")
    }

    fn configured_repository(root: &Path, remote: &Path) {
        for args in [
            vec!["init", "-b", "main"],
            vec!["config", "user.email", "test@example.com"],
            vec!["config", "user.name", "Test"],
        ] {
            assert!(git(root, &args).status.success());
        }
        std::fs::write(root.join("README.md"), "initial\n").expect("write initial file");
        assert!(git(root, &["add", "README.md"]).status.success());
        assert!(git(root, &["commit", "-m", "initial"]).status.success());
        assert!(git(
            root,
            &["remote", "add", "origin", &remote.to_string_lossy(),]
        )
        .status
        .success());
        assert!(git(root, &["push", "-u", "origin", "main"])
            .status
            .success());
    }

    #[test]
    fn sanitize_worktree_id_strips_unsafe_characters() {
        assert_eq!(
            sanitize_worktree_id("hive-123/abc:xyz"),
            "hive-hive-123abcxyz"
        );
        assert!(sanitize_worktree_id("///").starts_with("hive-"));
    }

    #[tokio::test]
    async fn synchronize_checkout_accepts_fully_synced_repository() {
        let remote = tempfile::tempdir().expect("create bare remote");
        let repo = tempfile::tempdir().expect("create repository");
        assert!(std::process::Command::new("git")
            .args([
                "init",
                "--bare",
                remote.path().to_str().expect("remote path")
            ])
            .status()
            .expect("git init bare")
            .success());
        configured_repository(repo.path(), remote.path());

        assert!(synchronize_checkout(repo.path())
            .await
            .expect("synchronize"));
    }

    #[tokio::test]
    async fn synchronize_checkout_fast_forwards_to_new_upstream_commit() {
        let remote = tempfile::tempdir().expect("create bare remote");
        let repo = tempfile::tempdir().expect("create repository");
        let update = tempfile::tempdir().expect("create remote update checkout");
        assert!(std::process::Command::new("git")
            .args([
                "init",
                "--bare",
                remote.path().to_str().expect("remote path")
            ])
            .status()
            .expect("git init bare")
            .success());
        configured_repository(repo.path(), remote.path());
        assert!(std::process::Command::new("git")
            .args([
                "--git-dir",
                remote.path().to_str().expect("remote path"),
                "symbolic-ref",
                "HEAD",
                "refs/heads/main"
            ])
            .status()
            .expect("set bare remote head")
            .success());

        assert!(std::process::Command::new("git")
            .args([
                "clone",
                remote.path().to_str().expect("remote path"),
                update.path().to_str().expect("update path")
            ])
            .output()
            .expect("clone remote")
            .status
            .success());
        assert!(
            git(update.path(), &["config", "user.email", "test@example.com"])
                .status
                .success()
        );
        assert!(git(update.path(), &["config", "user.name", "Test User"])
            .status
            .success());
        std::fs::write(update.path().join("README.md"), "upstream update\n")
            .expect("write upstream update");
        assert!(git(update.path(), &["commit", "-am", "upstream update"])
            .status
            .success());
        assert!(git(update.path(), &["push", "origin", "main"])
            .status
            .success());

        assert!(synchronize_checkout(repo.path())
            .await
            .expect("synchronize"));
        assert_eq!(
            String::from_utf8_lossy(&git(repo.path(), &["log", "-1", "--format=%s"]).stdout).trim(),
            "upstream update"
        );
    }

    #[tokio::test]
    async fn synchronize_checkout_allows_dirty_repository_without_modifying_worktree() {
        let remote = tempfile::tempdir().expect("create bare remote");
        let repo = tempfile::tempdir().expect("create repository");
        assert!(std::process::Command::new("git")
            .args([
                "init",
                "--bare",
                remote.path().to_str().expect("remote path")
            ])
            .status()
            .expect("git init bare")
            .success());
        configured_repository(repo.path(), remote.path());
        std::fs::write(repo.path().join("README.md"), "uncommitted\n").expect("dirty repository");

        assert!(synchronize_checkout(repo.path())
            .await
            .expect("dirty checkout should not block hive"));
        assert_eq!(
            std::fs::read_to_string(repo.path().join("README.md")).expect("read README"),
            "uncommitted\n"
        );
    }

    #[tokio::test]
    async fn synchronize_checkout_allows_ahead_repository() {
        let remote = tempfile::tempdir().expect("create bare remote");
        let repo = tempfile::tempdir().expect("create repository");
        assert!(std::process::Command::new("git")
            .args([
                "init",
                "--bare",
                remote.path().to_str().expect("remote path")
            ])
            .status()
            .expect("git init bare")
            .success());
        configured_repository(repo.path(), remote.path());
        std::fs::write(repo.path().join("README.md"), "local commit\n").expect("write change");
        assert!(git(repo.path(), &["commit", "-am", "local unpushed"])
            .status
            .success());

        assert!(synchronize_checkout(repo.path())
            .await
            .expect("ahead checkout should not block hive"));
    }

    #[tokio::test]
    async fn collect_unfinished_work_summary_reports_dirty_repo_and_pending_worktree() {
        let repo = tempfile::tempdir().expect("create repo tempdir");
        let service_dir = tempfile::tempdir().expect("create service tempdir");
        assert!(git(repo.path(), &["init", "-q"]).status.success());
        assert!(
            git(repo.path(), &["config", "user.email", "test@example.com"])
                .status
                .success()
        );
        assert!(git(repo.path(), &["config", "user.name", "Test User"])
            .status
            .success());
        std::fs::write(repo.path().join("README.md"), "# init\n").expect("write readme");
        assert!(git(repo.path(), &["add", "README.md"]).status.success());
        assert!(git(repo.path(), &["commit", "-qm", "initial"])
            .status
            .success());

        let lease = prepare_for_task_in(
            None,
            "eva-pulse-prev",
            repo.path(),
            Some(service_dir.path()),
        )
        .await
        .expect("worktree lease");
        std::fs::write(lease.worktree_root.join("README.md"), "# wip\n").expect("write wip");
        std::fs::write(repo.path().join("notes.txt"), "local draft\n").expect("write base dirty");

        let summary = collect_unfinished_work_summary_in(
            repo.path(),
            Some("eva-pulse-current"),
            Some(service_dir.path()),
        )
        .await
        .expect("summary should be present");
        assert!(summary.contains("notes.txt"));
        assert!(summary.contains("eva-pulse-prev"));
        assert!(summary.contains("README.md"));
    }

    #[tokio::test]
    async fn prune_clean_worktrees_on_startup_removes_clean_and_preserves_dirty_or_committed() {
        let repo = tempfile::tempdir().expect("create repo tempdir");
        let service_dir = tempfile::tempdir().expect("create service tempdir");
        assert!(git(repo.path(), &["init", "-q"]).status.success());
        assert!(
            git(repo.path(), &["config", "user.email", "test@example.com"])
                .status
                .success()
        );
        assert!(git(repo.path(), &["config", "user.name", "Test User"])
            .status
            .success());
        std::fs::write(repo.path().join("README.md"), "# init\n").expect("write readme");
        assert!(git(repo.path(), &["add", "README.md"]).status.success());
        assert!(git(repo.path(), &["commit", "-qm", "initial"])
            .status
            .success());

        let clean_lease = prepare_for_task_in(
            None,
            "eva-pulse-clean",
            repo.path(),
            Some(service_dir.path()),
        )
        .await
        .expect("clean lease");
        let dirty_lease = prepare_for_task_in(
            None,
            "eva-pulse-dirty",
            repo.path(),
            Some(service_dir.path()),
        )
        .await
        .expect("dirty lease");
        std::fs::write(dirty_lease.worktree_root.join("README.md"), "# dirty\n")
            .expect("write dirty");

        let committed_lease = prepare_for_task_in(
            None,
            "eva-pulse-committed",
            repo.path(),
            Some(service_dir.path()),
        )
        .await
        .expect("committed lease");
        std::fs::write(
            committed_lease.worktree_root.join("README.md"),
            "# committed\n",
        )
        .expect("write committed");
        assert!(
            git(&committed_lease.worktree_root, &["commit", "-am", "local"])
                .status
                .success()
        );

        let pruned =
            prune_clean_worktrees_on_startup_in(repo.path(), Some(service_dir.path())).await;
        assert_eq!(pruned, 1);
        assert!(!clean_lease.worktree_root.exists());
        assert!(dirty_lease.worktree_root.exists());
        assert!(committed_lease.worktree_root.exists());
    }

    #[tokio::test]
    async fn prepare_for_task_places_worktree_inside_project_and_cleans_up() {
        let repo = tempfile::tempdir().expect("create repo tempdir");

        let init = std::process::Command::new("git")
            .args(["init"])
            .current_dir(repo.path())
            .output()
            .expect("git init");
        assert!(init.status.success());

        let email = std::process::Command::new("git")
            .args(["config", "user.email", "test@example.com"])
            .current_dir(repo.path())
            .output()
            .expect("git config email");
        assert!(email.status.success());

        let name = std::process::Command::new("git")
            .args(["config", "user.name", "Test User"])
            .current_dir(repo.path())
            .output()
            .expect("git config name");
        assert!(name.status.success());

        std::fs::write(repo.path().join("README.md"), "# test\n").expect("write readme");
        let add = std::process::Command::new("git")
            .args(["add", "README.md"])
            .current_dir(repo.path())
            .output()
            .expect("git add");
        assert!(add.status.success());

        let commit = std::process::Command::new("git")
            .args(["commit", "-m", "init"])
            .current_dir(repo.path())
            .output()
            .expect("git commit");
        assert!(commit.status.success());

        let lease = prepare_for_task(None, "eva-pulse-test-1", repo.path())
            .await
            .expect("worktree lease should be created");

        assert!(lease
            .worktree_root
            .starts_with(repo.path().join(".evohime/worktrees/hive")));
        assert!(lease.worktree_root.join("README.md").is_file());
        assert!(git(repo.path(), &["status", "--porcelain"])
            .stdout
            .is_empty());

        cleanup_if_clean(None, &lease, "eva-pulse-test-1").await;
        assert!(!lease.worktree_root.exists());
    }

    #[tokio::test]
    async fn cleanup_preserves_a_clean_worktree_that_has_a_new_commit() {
        let repo = tempfile::tempdir().expect("create repo tempdir");
        let service_dir = tempfile::tempdir().expect("create service tempdir");
        assert!(git(repo.path(), &["init", "-q"]).status.success());
        assert!(
            git(repo.path(), &["config", "user.email", "test@example.com"])
                .status
                .success()
        );
        assert!(git(repo.path(), &["config", "user.name", "Test User"])
            .status
            .success());
        std::fs::write(repo.path().join("README.md"), "# test\n").expect("write readme");
        assert!(git(repo.path(), &["add", "README.md"]).status.success());
        assert!(git(repo.path(), &["commit", "-qm", "initial"])
            .status
            .success());

        let lease = prepare_for_task_in(
            None,
            "eva-preserve-commit",
            repo.path(),
            Some(service_dir.path()),
        )
        .await
        .expect("worktree lease should be created");
        std::fs::write(lease.worktree_root.join("README.md"), "# committed work\n")
            .expect("write committed work");
        assert!(git(&lease.worktree_root, &["add", "README.md"])
            .status
            .success());
        assert!(git(&lease.worktree_root, &["commit", "-qm", "task result"])
            .status
            .success());

        cleanup_if_clean(None, &lease, "eva-preserve-commit").await;

        assert!(lease.worktree_root.exists());
        assert_eq!(
            String::from_utf8_lossy(
                &git(&lease.worktree_root, &["log", "-1", "--format=%s"]).stdout
            )
            .trim(),
            "task result"
        );
    }

    #[tokio::test]
    async fn integrate_and_cleanup_fast_forwards_clean_base_and_removes_worktree() {
        let repo = tempfile::tempdir().expect("create repo tempdir");
        let service_dir = tempfile::tempdir().expect("create service tempdir");
        assert!(git(repo.path(), &["init", "-q"]).status.success());
        assert!(
            git(repo.path(), &["config", "user.email", "test@example.com"])
                .status
                .success()
        );
        assert!(git(repo.path(), &["config", "user.name", "Test User"])
            .status
            .success());
        std::fs::write(repo.path().join("README.md"), "# test\n").expect("write readme");
        assert!(git(repo.path(), &["add", "README.md"]).status.success());
        assert!(git(repo.path(), &["commit", "-qm", "initial"])
            .status
            .success());

        let lease = prepare_for_task_in(
            None,
            "eva-integrate-ff",
            repo.path(),
            Some(service_dir.path()),
        )
        .await
        .expect("worktree lease should be created");

        let branch = String::from_utf8_lossy(
            &git(&lease.worktree_root, &["rev-parse", "--abbrev-ref", "HEAD"]).stdout,
        )
        .trim()
        .to_owned();
        assert_eq!(branch, "hive/hive-eva-integrate-ff");

        std::fs::write(lease.worktree_root.join("README.md"), "# updated by hive\n")
            .expect("write update");
        assert!(git(&lease.worktree_root, &["add", "README.md"])
            .status
            .success());
        assert!(git(
            &lease.worktree_root,
            &["commit", "-qm", "hive: update readme"]
        )
        .status
        .success());

        let outcome = integrate_and_cleanup(None, &lease, "eva-integrate-ff", true).await;
        assert_eq!(outcome, WorktreeIntegrationOutcome::Integrated);
        assert!(!lease.worktree_root.exists());
        assert_eq!(
            std::fs::read_to_string(repo.path().join("README.md"))
                .expect("read base readme")
                .replace("\r\n", "\n"),
            "# updated by hive\n"
        );
        assert_eq!(
            String::from_utf8_lossy(&git(repo.path(), &["log", "-1", "--format=%s"]).stdout).trim(),
            "hive: update readme"
        );
    }

    #[tokio::test]
    async fn integrate_and_cleanup_cherry_picks_when_base_moved_forward() {
        let repo = tempfile::tempdir().expect("create repo tempdir");
        let service_dir = tempfile::tempdir().expect("create service tempdir");
        assert!(git(repo.path(), &["init", "-q"]).status.success());
        assert!(
            git(repo.path(), &["config", "user.email", "test@example.com"])
                .status
                .success()
        );
        assert!(git(repo.path(), &["config", "user.name", "Test User"])
            .status
            .success());
        std::fs::write(repo.path().join("README.md"), "# test\n").expect("write readme");
        assert!(git(repo.path(), &["add", "README.md"]).status.success());
        assert!(git(repo.path(), &["commit", "-qm", "initial"])
            .status
            .success());

        let lease = prepare_for_task_in(
            None,
            "eva-integrate-cp",
            repo.path(),
            Some(service_dir.path()),
        )
        .await
        .expect("worktree lease should be created");

        std::fs::write(repo.path().join("OTHER.md"), "base change\n").expect("write base");
        assert!(git(repo.path(), &["add", "OTHER.md"]).status.success());
        assert!(git(repo.path(), &["commit", "-qm", "base: other change"])
            .status
            .success());

        std::fs::write(lease.worktree_root.join("HIVE.md"), "hive change\n").expect("write hive");
        assert!(git(&lease.worktree_root, &["add", "HIVE.md"])
            .status
            .success());
        assert!(
            git(&lease.worktree_root, &["commit", "-qm", "hive: add file"])
                .status
                .success()
        );

        let outcome = integrate_and_cleanup(None, &lease, "eva-integrate-cp", true).await;
        assert_eq!(outcome, WorktreeIntegrationOutcome::Integrated);
        assert!(!lease.worktree_root.exists());
        assert!(repo.path().join("OTHER.md").is_file());
        assert!(repo.path().join("HIVE.md").is_file());
    }

    #[tokio::test]
    async fn integrate_and_cleanup_preserves_worktree_when_base_is_dirty() {
        let repo = tempfile::tempdir().expect("create repo tempdir");
        let service_dir = tempfile::tempdir().expect("create service tempdir");
        assert!(git(repo.path(), &["init", "-q"]).status.success());
        assert!(
            git(repo.path(), &["config", "user.email", "test@example.com"])
                .status
                .success()
        );
        assert!(git(repo.path(), &["config", "user.name", "Test User"])
            .status
            .success());
        std::fs::write(repo.path().join("README.md"), "# test\n").expect("write readme");
        assert!(git(repo.path(), &["add", "README.md"]).status.success());
        assert!(git(repo.path(), &["commit", "-qm", "initial"])
            .status
            .success());

        let lease = prepare_for_task_in(
            None,
            "eva-integrate-dirty-base",
            repo.path(),
            Some(service_dir.path()),
        )
        .await
        .expect("worktree lease should be created");

        std::fs::write(lease.worktree_root.join("HIVE.md"), "hive change\n").expect("write hive");
        assert!(git(&lease.worktree_root, &["add", "HIVE.md"])
            .status
            .success());
        assert!(
            git(&lease.worktree_root, &["commit", "-qm", "hive: add file"])
                .status
                .success()
        );

        std::fs::write(repo.path().join("README.md"), "# user draft\n").expect("dirty base");

        let outcome = integrate_and_cleanup(None, &lease, "eva-integrate-dirty-base", true).await;
        assert_eq!(outcome, WorktreeIntegrationOutcome::PreservedCommitted);
        assert!(lease.worktree_root.exists());
        assert!(!repo.path().join("HIVE.md").exists());
    }
}
