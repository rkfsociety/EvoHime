//! Automatic Git worktree isolation for Hive tasks.
//!
//! Ordinary chats and the Hive can target the same repository at the same time.
//! To prevent concurrent edits and Git index lock contention without polluting
//! the target repository, each Hive task runs in its own detached worktree
//! under the EvoHime service data directory (`hive-worktrees/`) whenever the
//! target directory is a Git repository with an existing `HEAD` commit.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use evohime_hive_contract::{HiveJournalProvider, HiveWorktreeLeaseRequest};
use tokio::process::Command;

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

fn default_hive_worktree_base_dir(base_root: &Path) -> PathBuf {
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

/// Synchronizes a repository with its configured upstream before Hive starts
/// work. Clean checkouts that are behind are fast-forwarded; dirty, ahead,
/// diverged, or unconfigured checkouts fail closed instead of creating a task
/// from a stale or ambiguous revision. Non-Git directories return `Ok(false)`.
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
        return Err(
            "Git checkout содержит незакоммиченные изменения; работа Улья остановлена".into(),
        );
    }

    let upstream = run_git(
        root,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
    )
    .await
    .ok_or_else(|| "не удалось определить upstream Git checkout".to_owned())?;
    if !upstream.status.success() {
        return Err("у Git checkout не настроена отслеживаемая upstream-ветка".into());
    }
    let upstream = String::from_utf8_lossy(&upstream.stdout).trim().to_owned();
    let Some((remote, _branch)) = upstream.split_once('/') else {
        return Err("у Git checkout настроена некорректная upstream-ветка".into());
    };
    if remote.is_empty() {
        return Err("у Git checkout не настроена отслеживаемая upstream-ветка".into());
    }

    let fetch = run_git(root, &["fetch", "--no-tags", remote])
        .await
        .ok_or_else(|| "не удалось связаться с Git remote перед началом работы".to_owned())?;
    if !fetch.status.success() {
        let detail = String::from_utf8_lossy(&fetch.stderr).trim().to_owned();
        return Err(if detail.is_empty() {
            "не удалось обновить данные Git remote; работа Улья остановлена".into()
        } else {
            format!("не удалось обновить данные Git remote: {detail}")
        });
    }

    let counts = run_git(
        root,
        &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"],
    )
    .await
    .ok_or_else(|| "не удалось сравнить checkout с upstream".to_owned())?;
    if !counts.status.success() {
        return Err("не удалось сравнить checkout с upstream".into());
    }
    let counts = String::from_utf8_lossy(&counts.stdout);
    let mut values = counts.split_whitespace();
    let ahead = values
        .next()
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| "Git вернул некорректный результат сравнения с upstream".to_owned())?;
    let behind = values
        .next()
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| "Git вернул некорректный результат сравнения с upstream".to_owned())?;
    if ahead > 0 && behind > 0 {
        return Err(
            "Git checkout разошёлся с upstream; требуется ручное разрешение истории".into(),
        );
    }
    if ahead > 0 {
        return Err(format!(
            "Git checkout опережает upstream на {ahead} коммит(ов); сначала опубликуйте их"
        ));
    }
    if behind > 0 {
        let merge = run_git(root, &["merge", "--ff-only", "@{upstream}"])
            .await
            .ok_or_else(|| "не удалось обновить Git checkout до upstream".to_owned())?;
        if !merge.status.success() {
            let detail = String::from_utf8_lossy(&merge.stderr).trim().to_owned();
            return Err(if detail.is_empty() {
                "не удалось выполнить безопасное fast-forward обновление".into()
            } else {
                format!("не удалось выполнить безопасное fast-forward обновление: {detail}")
            });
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
    let service_parent = worktree_base_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| default_hive_worktree_base_dir(base_root));
    let worktree_root = service_parent.join(&worktree_id);

    if !worktree_root.exists() {
        if let Some(parent) = worktree_root.parent() {
            if tokio::fs::create_dir_all(parent).await.is_err() {
                return None;
            }
        }
        let worktree_str = worktree_root.to_string_lossy().into_owned();
        let add_output = run_git(
            base_root,
            &["worktree", "add", "--detach", &worktree_str, &base_commit],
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
                branch: "detached".into(),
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
    if !lease.worktree_root.exists() {
        return;
    }
    if let Some(journal) = journal {
        if journal.has_active_workflow_run(task_id).await {
            return;
        }
    }
    let Some(status_output) = run_git(&lease.worktree_root, &["status", "--porcelain"]).await
    else {
        return;
    };
    if !status_output.status.success()
        || !String::from_utf8_lossy(&status_output.stdout)
            .trim()
            .is_empty()
    {
        return;
    }

    let Some(head_output) = run_git(&lease.worktree_root, &["rev-parse", "HEAD"]).await else {
        return;
    };
    if !head_output.status.success()
        || String::from_utf8_lossy(&head_output.stdout).trim() != lease.base_commit
    {
        // A clean worktree may still contain a valuable local commit. Preserve
        // it for explicit integration instead of silently deleting its ref.
        return;
    }

    let worktree_str = lease.worktree_root.to_string_lossy().into_owned();
    let Some(remove_output) =
        run_git(&lease.base_root, &["worktree", "remove", &worktree_str]).await
    else {
        return;
    };
    if !remove_output.status.success() {
        return;
    }

    if let Some(journal) = journal {
        journal
            .mark_worktree_cleanup_pending(&lease.worktree_id)
            .await;
    }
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
    async fn synchronize_checkout_rejects_dirty_repository_before_fetching() {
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

        let error = synchronize_checkout(repo.path())
            .await
            .expect_err("dirty checkout must be rejected");
        assert!(error.contains("незакоммиченные изменения"));
    }

    #[tokio::test]
    async fn prepare_for_task_isolates_worktree_outside_repo_and_cleans_up() {
        let repo = tempfile::tempdir().expect("create repo tempdir");
        let service_dir = tempfile::tempdir().expect("create service tempdir");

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

        let lease = prepare_for_task_in(
            None,
            "eva-pulse-test-1",
            repo.path(),
            Some(service_dir.path()),
        )
        .await
        .expect("worktree lease should be created");

        assert!(lease.worktree_root.starts_with(service_dir.path()));
        assert!(!lease.worktree_root.starts_with(repo.path()));
        assert!(!repo.path().join(".evohime").exists());
        assert!(lease.worktree_root.join("README.md").is_file());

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
}
