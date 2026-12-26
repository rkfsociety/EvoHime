//! Optional isolated Git worktree sandbox for parallel chat sessions.
//!
//! When a chat task requests `IsolationMode::IsolatedWorktree`, Core allocates
//! a detached `git worktree` in a service directory outside the source tree,
//! records it in `EventJournal` with `idempotency_key = "chat_session:<task_id>"`,
//! and provides summary/apply/discard + crash recovery without silently
//! falling back to `shared_workspace` or losing uncommitted edits.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;

use crate::EventJournal;

const IDEMPOTENCY_PREFIX: &str = "chat_session:";

/// Active detached worktree allocated for a single chat task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChatWorktreeLease {
    pub(crate) base_root: PathBuf,
    pub(crate) worktree_root: PathBuf,
    /// Exact selected subdirectory inside the isolated checkout (or its root).
    pub(crate) execution_root: PathBuf,
    pub(crate) worktree_id: String,
    pub(crate) task_id: String,
    pub(crate) base_commit: String,
}

/// Summary of uncommitted changes observed inside a chat worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChatWorktreeSummary {
    pub(crate) worktree_id: String,
    pub(crate) task_id: String,
    pub(crate) worktree_root: PathBuf,
    pub(crate) changed_files: Vec<String>,
    pub(crate) diff_stat: String,
}

fn chat_worktree_id(task_id: &str) -> String {
    // Full identity, not a sanitized/truncated user-supplied path. Distinct
    // case and punctuation also remain distinct on Windows filesystems.
    format!("chat-{}", crate::sha256_hex(task_id.as_bytes()))
}

pub(crate) fn chat_worktree_claim_key(task_id: &str) -> String {
    format!("{IDEMPOTENCY_PREFIX}{task_id}")
}

pub(crate) fn reconciliation_error() -> String {
    "isolated_worktree_reconciliation_required: предыдущая рабочая копия или её создание требуют сверки; черновик сохранён, повтор автоматически не запускается".into()
}

async fn exact_git_path(root: &Path, args: &[&str]) -> Result<PathBuf, String> {
    let output = run_git(root, args).await.map_err(unavailable_error)?;
    if !output.status.success() {
        return Err(unavailable_error("Git workspace identity unavailable"));
    }
    let path = std::str::from_utf8(&output.stdout)
        .map_err(unavailable_error)?
        .trim_end_matches(['\r', '\n']);
    if path.is_empty() {
        return Err(unavailable_error("Git workspace identity is empty"));
    }
    tokio::fs::canonicalize(path)
        .await
        .map_err(unavailable_error)
}

async fn verify_git_root(root: &Path) -> Result<PathBuf, String> {
    let canonical = tokio::fs::canonicalize(root)
        .await
        .map_err(unavailable_error)?;
    if exact_git_path(root, &["rev-parse", "--show-toplevel"]).await? != canonical {
        return Err(unavailable_error(
            "workspace is not the Git repository root",
        ));
    }
    Ok(canonical)
}

// A user may legitimately select a tracked subdirectory of a repository.
// Resolve its physical identity and retain its exact repository-relative scope.
async fn selected_git_scope(selected: &Path) -> Result<(PathBuf, PathBuf), String> {
    let identity = tokio::fs::canonicalize(selected)
        .await
        .map_err(unavailable_error)?;
    let repo = exact_git_path(selected, &["rev-parse", "--show-toplevel"]).await?;
    let relative = identity
        .strip_prefix(&repo)
        .map_err(|_| unavailable_error("selected workspace is outside its Git root"))?
        .to_path_buf();
    if !identity.is_dir() {
        return Err(unavailable_error("selected workspace is not a directory"));
    }
    Ok((repo, relative))
}

fn git_treeish(commit: &str, relative: &Path) -> Result<String, String> {
    if relative.as_os_str().is_empty() {
        return Ok(commit.to_owned());
    }
    let parts = relative
        .components()
        .map(|component| match component {
            std::path::Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| unavailable_error("selected subdirectory has no safe Git path"))?;
    Ok(format!("{commit}:{}", parts.join("/")))
}

async fn verify_tracked_scope_at_head(
    root: &Path,
    relative: &Path,
    commit: &str,
) -> Result<(), String> {
    if relative.as_os_str().is_empty() {
        return Ok(());
    }
    let object = git_treeish(commit, relative)?;
    let output = run_git(root, &["cat-file", "-t", &object])
        .await
        .map_err(unavailable_error)?;
    if !output.status.success()
        || std::str::from_utf8(&output.stdout).map(str::trim).ok() != Some("tree")
    {
        return Err(unavailable_error(
            "selected subdirectory does not exist in the pinned Git commit",
        ));
    }
    Ok(())
}

fn ancestor_guidance_error() -> String {
    "isolated_worktree_unavailable: правила родительской папки не входят в выбранный scope; выбери согласованный режим в корне проекта, чтобы не обходить инструкции".into()
}

async fn tracked_tree_names(
    root: &Path,
    commit: &str,
    relative: &Path,
) -> Result<Vec<String>, String> {
    let treeish = git_treeish(commit, relative)?;
    let output = run_git(
        root,
        &["ls-tree", "-z", "--name-only", "--full-tree", &treeish],
    )
    .await
    .map_err(|_| ancestor_guidance_error())?;
    if !output.status.success() || output.stdout.len() > 256 * 1024 {
        return Err(ancestor_guidance_error());
    }
    let text = std::str::from_utf8(&output.stdout).map_err(|_| ancestor_guidance_error())?;
    Ok(text
        .split('\0')
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect())
}

// Core's current instruction stack reads the selected root and descendants,
// not its ancestors. Until ancestor guidance is separately pinned/transported,
// reject a subdirectory whose applicable instructions would otherwise vanish.
async fn verify_no_unrepresented_ancestor_guidance(
    root: &Path,
    repo: &Path,
    relative: &Path,
    commit: &str,
) -> Result<(), String> {
    if relative.as_os_str().is_empty() {
        return Ok(());
    }
    if relative.components().count() > 64 {
        return Err(ancestor_guidance_error());
    }
    for ancestor in relative.ancestors().skip(1) {
        let directory = repo.join(ancestor);
        for rule in [
            directory.join("AGENTS.md"),
            directory.join(".evohime").join("rules"),
        ] {
            match tokio::fs::symlink_metadata(rule).await {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(ancestor_guidance_error()),
            }
        }
        let names = tracked_tree_names(root, commit, ancestor).await?;
        if names
            .iter()
            .any(|name| name.eq_ignore_ascii_case("AGENTS.md"))
        {
            return Err(ancestor_guidance_error());
        }
        if let Some(directory) = names
            .iter()
            .find(|name| name.eq_ignore_ascii_case(".evohime"))
        {
            let rule_names = tracked_tree_names(root, commit, &ancestor.join(directory)).await?;
            if rule_names
                .iter()
                .any(|name| name.eq_ignore_ascii_case("rules"))
            {
                return Err(ancestor_guidance_error());
            }
        }
    }
    Ok(())
}

async fn git_common_dir(root: &Path) -> Result<PathBuf, String> {
    exact_git_path(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await
}

async fn current_git_head(root: &Path) -> Result<String, String> {
    let output = run_git(root, &["rev-parse", "--verify", "HEAD"])
        .await
        .map_err(unavailable_error)?;
    let commit = std::str::from_utf8(&output.stdout)
        .map_err(unavailable_error)?
        .trim();
    if !output.status.success()
        || !matches!(commit.len(), 40 | 64)
        || !commit.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(unavailable_error("Git HEAD is not a verified commit"));
    }
    Ok(commit.to_owned())
}

// Verify the actual checkout identity, not merely the existence of a directory.
async fn verify_detached_draft(lease: &ChatWorktreeLease) -> Result<(), String> {
    let (_, relative_scope) = selected_git_scope(&lease.base_root).await?;
    let metadata = tokio::fs::symlink_metadata(&lease.worktree_root)
        .await
        .map_err(unavailable_error)?;
    let parent = lease
        .worktree_root
        .parent()
        .ok_or_else(reconciliation_error)?;
    let name = lease
        .worktree_root
        .file_name()
        .ok_or_else(reconciliation_error)?;
    let expected = tokio::fs::canonicalize(parent)
        .await
        .map_err(unavailable_error)?
        .join(name);
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || verify_git_root(&lease.worktree_root).await? != expected
        || lease.execution_root != lease.worktree_root.join(&relative_scope)
        || tokio::fs::canonicalize(&lease.execution_root)
            .await
            .map_err(unavailable_error)?
            != expected.join(&relative_scope)
        || !lease.execution_root.is_dir()
    {
        return Err(reconciliation_error());
    }
    if git_common_dir(&lease.base_root).await? != git_common_dir(&lease.worktree_root).await?
        || current_git_head(&lease.worktree_root).await? != lease.base_commit
    {
        return Err(reconciliation_error());
    }
    let symbolic = run_git(&lease.worktree_root, &["symbolic-ref", "-q", "HEAD"])
        .await
        .map_err(unavailable_error)?;
    if symbolic.status.code() != Some(1) {
        return Err(reconciliation_error());
    }
    Ok(())
}

// The separate registered workflow feature stores only this bounded relative
// root format. Never adopt an absolute, traversal or symlink-escaped root.
pub(crate) async fn validate_registered_worktree_root(
    base_root: &Path,
    binding: &evohime_local_storage::domains::workflow::TaskWorktreeRecord,
) -> Result<PathBuf, String> {
    let relative = Path::new(&binding.root_ref);
    // The existing tool accepts nested IDs; retain their normal relative
    // spelling, while rejecting aliases, traversal and absolute destinations.
    let safe_id = !binding.worktree_id.is_empty()
        && binding.worktree_id.len() <= 128
        && !binding.worktree_id.starts_with('-')
        && binding.worktree_id.split('/').all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        });
    if binding.idempotency_key.starts_with(IDEMPOTENCY_PREFIX)
        || binding.state != "ready"
        || !safe_id
        || binding.root_ref != format!(".evohime/worktrees/{}", binding.worktree_id)
        || !relative
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
    {
        return Err(reconciliation_error());
    }
    let canonical_base = verify_git_root(base_root).await?;
    let candidate = base_root.join(relative);
    let canonical_candidate = verify_git_root(&candidate).await?;
    if canonical_candidate == canonical_base
        || canonical_candidate != canonical_base.join(relative)
        || git_common_dir(base_root).await? != git_common_dir(&candidate).await?
        || current_git_head(&candidate).await? != binding.base_commit
    {
        return Err(reconciliation_error());
    }
    Ok(candidate)
}

// The daemon uses a named branch in a distinct project-local service
// directory. Do not feed this absolute receipt into the ordinary registered
// workflow validator (and never accept it from an ordinary StartTask).
pub(crate) fn hive_daemon_worktree_key(task_id: &str) -> String {
    format!("hive-worktree:{task_id}")
}

fn hive_daemon_lease_error() -> String {
    "hive_worktree_lease_reconciliation_required".to_owned()
}

fn expected_hive_daemon_worktree_id(task_id: &str) -> Option<String> {
    // Match the daemon's existing sanitize_worktree_id for a real task.
    // Empty/sanitized-away identities are not an admissible durable receipt.
    let suffix: String = task_id
        .bytes()
        .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        .take(48)
        .map(char::from)
        .collect();
    (!suffix.is_empty()).then(|| format!("hive-{suffix}"))
}

async fn validate_hive_daemon_base(
    registered_root: &Path,
    submitted_project_root: &Path,
) -> Result<PathBuf, String> {
    if !registered_root.is_absolute() || !submitted_project_root.is_absolute() {
        return Err(hive_daemon_lease_error());
    }
    let canonical = tokio::fs::canonicalize(registered_root)
        .await
        .map_err(|_| hive_daemon_lease_error())?;
    if !canonical.is_dir()
        || tokio::fs::canonicalize(submitted_project_root)
            .await
            .map_err(|_| hive_daemon_lease_error())?
            != canonical
    {
        return Err(hive_daemon_lease_error());
    }
    Ok(canonical)
}

/// Verify the daemon's exact durable lease and live named checkout. All
/// callers must already have established trusted Hive-owned dispatch.
pub(crate) async fn validate_hive_daemon_worktree_root(
    registered_root: &Path,
    submitted_project_root: &Path,
    submitted_workspace: &Path,
    task_id: &str,
    binding: &evohime_local_storage::domains::workflow::TaskWorktreeRecord,
) -> Result<PathBuf, String> {
    let expected_id =
        expected_hive_daemon_worktree_id(task_id).ok_or_else(hive_daemon_lease_error)?;
    let expected_branch = format!("hive/{expected_id}");
    let expected_root = registered_root
        .join(".evohime")
        .join("worktrees")
        .join("hive")
        .join(&expected_id);
    let receipt_root = Path::new(&binding.root_ref);
    if binding.task_id != task_id
        || binding.idempotency_key != hive_daemon_worktree_key(task_id)
        || binding.state != "ready"
        || binding.version != 1
        || binding.worktree_id != expected_id
        || binding.branch != expected_branch
        || binding.repository_scope != crate::task_memory::workspace_scope_id(registered_root)
        || !receipt_root.is_absolute()
        || receipt_root != expected_root
        || submitted_workspace != expected_root
        || [receipt_root, submitted_project_root, registered_root]
            .iter()
            .any(|path| {
                path.components()
                    .any(|component| matches!(component, std::path::Component::ParentDir))
            })
    {
        return Err(hive_daemon_lease_error());
    }
    let canonical_base = validate_hive_daemon_base(registered_root, submitted_project_root).await?;
    if verify_git_root(registered_root)
        .await
        .map_err(|_| hive_daemon_lease_error())?
        != canonical_base
    {
        return Err(hive_daemon_lease_error());
    }
    let expected_canonical = canonical_base
        .join(".evohime")
        .join("worktrees")
        .join("hive")
        .join(&expected_id);
    let metadata = tokio::fs::symlink_metadata(receipt_root)
        .await
        .map_err(|_| hive_daemon_lease_error())?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || verify_git_root(receipt_root)
            .await
            .map_err(|_| hive_daemon_lease_error())?
            != expected_canonical
        || git_common_dir(registered_root)
            .await
            .map_err(|_| hive_daemon_lease_error())?
            != git_common_dir(receipt_root)
                .await
                .map_err(|_| hive_daemon_lease_error())?
        || current_git_head(registered_root)
            .await
            .map_err(|_| hive_daemon_lease_error())?
            != binding.base_commit
        || current_git_head(receipt_root)
            .await
            .map_err(|_| hive_daemon_lease_error())?
            != binding.base_commit
    {
        return Err(hive_daemon_lease_error());
    }
    let branch = run_git(receipt_root, &["symbolic-ref", "HEAD"])
        .await
        .map_err(|_| hive_daemon_lease_error())?;
    let expected_ref = format!("refs/heads/{expected_branch}");
    if !branch.status.success()
        || std::str::from_utf8(&branch.stdout).ok().map(str::trim) != Some(expected_ref.as_str())
    {
        return Err(hive_daemon_lease_error());
    }
    Ok(expected_root)
}

/// The daemon may legitimately dispatch a registered non-Git directory
/// without a worktree. A missing Git receipt must never become shared mode.
pub(crate) async fn validate_hive_daemon_plain_root(
    registered_root: &Path,
    submitted_project_root: &Path,
    submitted_workspace: &Path,
) -> Result<(), String> {
    let canonical = validate_hive_daemon_base(registered_root, submitted_project_root).await?;
    if submitted_workspace != registered_root || submitted_workspace != submitted_project_root {
        return Err(hive_daemon_lease_error());
    }
    for ancestor in canonical.ancestors() {
        match tokio::fs::symlink_metadata(ancestor.join(".git")).await {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(hive_daemon_lease_error()),
        }
    }
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&canonical)
        .args(["rev-parse", "--show-toplevel"])
        .env("LC_ALL", "C")
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = tokio::time::timeout(std::time::Duration::from_secs(10), command.output())
        .await
        .map_err(|_| hive_daemon_lease_error())?
        .map_err(|_| hive_daemon_lease_error())?;
    if output.status.code() != Some(128)
        || !String::from_utf8_lossy(&output.stderr).contains("not a git repository")
    {
        return Err(hive_daemon_lease_error());
    }
    Ok(())
}

// Resolve the closest existing parent before creating service directories.
// This rejects an isolation destination inside the primary checkout without
// first creating even an empty directory there.
async fn prospective_service_identity(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err(unavailable_error(
            "worktree service directory must be absolute and normalized",
        ));
    }
    let mut existing = path;
    loop {
        match tokio::fs::symlink_metadata(existing).await {
            Ok(_) => {
                let identity = tokio::fs::canonicalize(existing)
                    .await
                    .map_err(unavailable_error)?;
                if !identity.is_dir() {
                    return Err(unavailable_error(
                        "worktree service parent is not a directory",
                    ));
                }
                let pending = path.strip_prefix(existing).map_err(unavailable_error)?;
                return Ok(identity.join(pending));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                existing = existing
                    .parent()
                    .ok_or_else(|| unavailable_error("worktree service parent unavailable"))?;
            }
            Err(error) => return Err(unavailable_error(error)),
        }
    }
}

fn default_chat_worktree_base_dir(base_root: &Path) -> PathBuf {
    let data_dir = std::env::var_os("EVOHIME_DATA_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("EvoHime"));
    data_dir
        .join("chat-worktrees")
        .join(crate::task_memory::workspace_scope_id(base_root))
}

async fn run_git(root: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|error| error.to_string())
}

fn unavailable_error(reason: impl std::fmt::Display) -> String {
    format!("isolated_worktree_unavailable: {reason}; switch to shared_workspace")
}

/// Allocates a detached `git worktree` for a chat task outside `base_root`.
///
/// Fails with a typed `isolated_worktree_unavailable` error when `base_root` is
/// not a Git repository with a valid `HEAD` or when `git worktree add` fails.
pub(crate) async fn prepare_for_chat_task(
    journal: Option<&EventJournal>,
    task_id: &str,
    base_root: &Path,
    worktree_base_dir: Option<&Path>,
) -> Result<ChatWorktreeLease, String> {
    let (base_identity, relative_scope) = selected_git_scope(base_root).await?;
    let base_commit = current_git_head(base_root).await?;
    verify_tracked_scope_at_head(base_root, &relative_scope, &base_commit).await?;
    verify_no_unrepresented_ancestor_guidance(
        base_root,
        &base_identity,
        &relative_scope,
        &base_commit,
    )
    .await?;
    let journal =
        journal.ok_or_else(|| unavailable_error("durable worktree registry unavailable"))?;
    {
        let database = journal.database().lock().await;
        if evohime_local_storage::domains::workflow::get_worktree_by_idempotency_key(
            database.connection(),
            &chat_worktree_claim_key(task_id),
        )
        .map_err(unavailable_error)?
        .is_some()
        {
            return Err(reconciliation_error());
        }
    }
    let worktree_id = chat_worktree_id(task_id);
    let service_parent = worktree_base_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| default_chat_worktree_base_dir(base_root));
    let service_identity = prospective_service_identity(&service_parent).await?;
    if service_identity
        .join(&worktree_id)
        .starts_with(&base_identity)
    {
        return Err(unavailable_error(
            "chat worktree must be outside the base checkout",
        ));
    }
    tokio::fs::create_dir_all(&service_parent)
        .await
        .map_err(unavailable_error)?;
    if tokio::fs::canonicalize(&service_parent)
        .await
        .map_err(unavailable_error)?
        != service_identity
    {
        return Err(reconciliation_error());
    }
    let worktree_root = service_parent.join(&worktree_id);
    let execution_root = worktree_root.join(&relative_scope);
    let lease = ChatWorktreeLease {
        base_root: base_root.to_path_buf(),
        worktree_root,
        execution_root,
        worktree_id,
        task_id: task_id.to_owned(),
        base_commit,
    };
    // Persist the claim *before* creating the checkout. The unique task
    // idempotency key also fences legacy differently named receipts.
    {
        let database = journal.database().lock().await;
        let record = evohime_local_storage::domains::workflow::TaskWorktreeRecord {
            worktree_id: lease.worktree_id.clone(),
            task_id: lease.task_id.clone(),
            repository_scope: crate::task_memory::workspace_scope_id(base_root),
            branch: "detached".into(),
            root_ref: lease.worktree_root.to_string_lossy().into_owned(),
            base_commit: lease.base_commit.clone(),
            state: "planned".into(),
            version: 1,
            idempotency_key: chat_worktree_claim_key(task_id),
            updated_at_ms: crate::task_memory::now_millis() as i64,
        };
        if !evohime_local_storage::domains::workflow::create(database.connection(), &record)
            .map_err(unavailable_error)?
        {
            return Err(reconciliation_error());
        }
    }

    let prepared = async {
        // Atomic directory creation refuses any existing entry, including
        // dangling symlinks. Git may only populate this newly reserved dir.
        tokio::fs::create_dir(&lease.worktree_root)
            .await
            .map_err(|_| reconciliation_error())?;
        let worktree_str = lease.worktree_root.to_string_lossy().into_owned();
        let add_output = run_git(
            base_root,
            &[
                "worktree",
                "add",
                "--detach",
                &worktree_str,
                &lease.base_commit,
            ],
        )
        .await
        .map_err(unavailable_error)?;
        if !add_output.status.success() {
            return Err(reconciliation_error());
        }
        if tokio::fs::canonicalize(&lease.worktree_root)
            .await
            .map_err(unavailable_error)?
            != service_identity.join(&lease.worktree_id)
        {
            return Err(reconciliation_error());
        }
        verify_detached_draft(&lease).await?;
        verify_no_unrepresented_ancestor_guidance(
            base_root,
            &base_identity,
            &relative_scope,
            &lease.base_commit,
        )
        .await?;
        let database = journal.database().lock().await;
        let transitioned = evohime_local_storage::domains::workflow::transition(
            database.connection(),
            &lease.worktree_id,
            1,
            "ready",
            crate::task_memory::now_millis() as i64,
        )
        .map_err(unavailable_error)?;
        if !transitioned {
            return Err(reconciliation_error());
        }
        Ok(())
    }
    .await;
    if prepared.is_err() {
        // No deletion or retry after unknown effects. Even a failed status
        // update leaves the durable planned claim as a replay fence.
        let database = journal.database().lock().await;
        let _ = evohime_local_storage::domains::workflow::transition(
            database.connection(),
            &lease.worktree_id,
            1,
            "reconciliation_required",
            crate::task_memory::now_millis() as i64,
        );
        return Err(reconciliation_error());
    }
    Ok(lease)
}

async fn collect_worktree_summary(
    worktree_root: &Path,
    worktree_id: &str,
    task_id: &str,
) -> Result<Option<ChatWorktreeSummary>, String> {
    if !worktree_root.exists() {
        return Ok(None);
    }
    let status_output = run_git(worktree_root, &["status", "--porcelain"]).await?;
    if !status_output.status.success() {
        return Err(String::from_utf8_lossy(&status_output.stderr)
            .trim()
            .to_owned());
    }
    let status_text = String::from_utf8_lossy(&status_output.stdout);
    let changed_files: Vec<String> = status_text
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim_end();
            if trimmed.len() <= 3 {
                None
            } else {
                Some(trimmed[3..].trim().to_owned())
            }
        })
        .collect();
    if changed_files.is_empty() {
        return Ok(None);
    }
    let diff_stat = match run_git(worktree_root, &["diff", "--stat", "HEAD"]).await {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        }
        _ => String::new(),
    };
    Ok(Some(ChatWorktreeSummary {
        worktree_id: worktree_id.to_owned(),
        task_id: task_id.to_owned(),
        worktree_root: worktree_root.to_path_buf(),
        changed_files,
        diff_stat,
    }))
}

async fn remove_chat_worktree(
    base_root: &Path,
    worktree_root: &Path,
    force: bool,
) -> Result<(), String> {
    if worktree_root.exists() {
        let worktree_str = worktree_root.to_string_lossy().into_owned();
        let mut args = vec!["worktree", "remove"];
        if force {
            args.push("--force");
        }
        args.push(&worktree_str);
        let remove_output = run_git(base_root, &args).await?;
        if !remove_output.status.success() {
            return Err(String::from_utf8_lossy(&remove_output.stderr)
                .trim()
                .to_owned());
        }
    }
    // An exact removal is sufficient. A repository-wide prune can erase
    // Git metadata belonging to another unresolved draft.
    Ok(())
}

async fn transition_worktree_state(
    journal: Option<&EventJournal>,
    worktree_id: &str,
    next_state: &str,
) {
    let Some(journal) = journal else {
        return;
    };
    let database = journal.database().lock().await;
    if let Ok(Some(current)) =
        evohime_local_storage::domains::workflow::get(database.connection(), worktree_id)
    {
        let _ = evohime_local_storage::domains::workflow::transition(
            database.connection(),
            worktree_id,
            current.version,
            next_state,
            crate::task_memory::now_millis() as i64,
        );
    }
}

/// Finalizes a chat worktree after task completion: cleans up clean worktrees
/// immediately and preserves dirty worktrees for explicit user apply/discard.
pub(crate) async fn finalize_chat_worktree(
    journal: Option<&EventJournal>,
    lease: &ChatWorktreeLease,
) -> Result<Option<ChatWorktreeSummary>, String> {
    // A detached commit is a draft too, even if Git status is clean. An
    // unknown/changed checkout must not be pruned as an empty worktree.
    if verify_detached_draft(lease).await.is_err() {
        transition_worktree_state(journal, &lease.worktree_id, "reconciliation_required").await;
        return Err(reconciliation_error());
    }
    if let Some(summary) =
        collect_worktree_summary(&lease.worktree_root, &lease.worktree_id, &lease.task_id).await?
    {
        return Ok(Some(summary));
    }
    remove_chat_worktree(&lease.base_root, &lease.worktree_root, false).await?;
    transition_worktree_state(journal, &lease.worktree_id, "cleaned").await;
    Ok(None)
}

/// Applies tracked and untracked changes from the chat worktree into `base_root`,
/// then removes the worktree and marks its record as `applied`.
pub(crate) async fn apply_chat_worktree(
    journal: Option<&EventJournal>,
    lease: &ChatWorktreeLease,
) -> Result<(), String> {
    // The existing full-tree apply has no scoped transactional importer.
    // Do not silently integrate outside the selected subdirectory.
    if lease.execution_root != lease.worktree_root {
        return Err("isolated_worktree_scoped_integration_required: нужен проверенный импорт изменений выбранной папки; черновик сохранён".into());
    }
    let diff_output = run_git(&lease.worktree_root, &["diff", "--binary", "HEAD"]).await?;
    if !diff_output.status.success() {
        return Err(String::from_utf8_lossy(&diff_output.stderr)
            .trim()
            .to_owned());
    }
    if !diff_output.stdout.is_empty() {
        let mut child = Command::new("git")
            .arg("-C")
            .arg(&lease.base_root)
            .args(["apply", "--binary", "--whitespace=nowarn", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| error.to_string())?;
        if let Some(mut stdin) = child.stdin.take() {
            use tokio::io::AsyncWriteExt;
            stdin
                .write_all(&diff_output.stdout)
                .await
                .map_err(|error| error.to_string())?;
        }
        let apply_output = child
            .wait_with_output()
            .await
            .map_err(|error| error.to_string())?;
        if !apply_output.status.success() {
            return Err(String::from_utf8_lossy(&apply_output.stderr)
                .trim()
                .to_owned());
        }
    }

    let untracked_output = run_git(
        &lease.worktree_root,
        &["ls-files", "--others", "--exclude-standard"],
    )
    .await?;
    if untracked_output.status.success() {
        let text = String::from_utf8_lossy(&untracked_output.stdout);
        for rel in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
            let rel_path = Path::new(rel);
            if rel_path.is_absolute()
                || rel_path
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                continue;
            }
            let src = lease.worktree_root.join(rel_path);
            let dst = lease.base_root.join(rel_path);
            if let Some(parent) = dst.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|error| error.to_string())?;
            }
            tokio::fs::copy(&src, &dst)
                .await
                .map_err(|error| error.to_string())?;
        }
    }

    remove_chat_worktree(&lease.base_root, &lease.worktree_root, true).await?;
    transition_worktree_state(journal, &lease.worktree_id, "applied").await;
    Ok(())
}

/// Discards uncommitted changes in the chat worktree and removes it.
pub(crate) async fn discard_chat_worktree(
    journal: Option<&EventJournal>,
    lease: &ChatWorktreeLease,
) -> Result<(), String> {
    remove_chat_worktree(&lease.base_root, &lease.worktree_root, true).await?;
    transition_worktree_state(journal, &lease.worktree_id, "discarded").await;
    Ok(())
}

/// Inspects persisted `chat_session:` worktree records after restart/recovery:
/// cleans only verified clean worktrees and preserves dirty or unknown effects.
pub(crate) async fn recover_orphaned_chat_worktrees(
    journal: &EventJournal,
    active_task_ids: &HashSet<String>,
    base_root_hint: Option<&Path>,
) -> Vec<ChatWorktreeSummary> {
    let records = {
        let database = journal.database().lock().await;
        evohime_local_storage::domains::workflow::list_active_by_idempotency_prefix(
            database.connection(),
            IDEMPOTENCY_PREFIX,
        )
        .unwrap_or_default()
    };
    let mut pending = Vec::new();
    for record in records {
        if active_task_ids.contains(&record.task_id) {
            continue;
        }
        let worktree_root = PathBuf::from(&record.root_ref);
        // Planned/unknown effects are not proven safe by the presence or
        // absence of a directory; never inspect, adopt, prune or mark clean.
        if matches!(record.state.as_str(), "planned" | "reconciliation_required") {
            if record.state == "planned" {
                transition_worktree_state(
                    Some(journal),
                    &record.worktree_id,
                    "reconciliation_required",
                )
                .await;
            }
            continue;
        }
        let Some(base_root) = base_root_hint
            .filter(|root| crate::task_memory::workspace_scope_id(root) == record.repository_scope)
        else {
            // No verified repository binding available for automatic cleanup.
            transition_worktree_state(
                Some(journal),
                &record.worktree_id,
                "reconciliation_required",
            )
            .await;
            continue;
        };
        let relative_scope = match selected_git_scope(base_root).await {
            Ok((_, relative)) => relative,
            Err(_) => {
                transition_worktree_state(
                    Some(journal),
                    &record.worktree_id,
                    "reconciliation_required",
                )
                .await;
                continue;
            }
        };
        let lease = ChatWorktreeLease {
            base_root: base_root.to_path_buf(),
            worktree_root: worktree_root.clone(),
            execution_root: worktree_root.join(relative_scope),
            worktree_id: record.worktree_id.clone(),
            task_id: record.task_id.clone(),
            base_commit: record.base_commit.clone(),
        };
        if !worktree_root.is_absolute() || verify_detached_draft(&lease).await.is_err() {
            transition_worktree_state(
                Some(journal),
                &record.worktree_id,
                "reconciliation_required",
            )
            .await;
            continue;
        }
        match collect_worktree_summary(&worktree_root, &record.worktree_id, &record.task_id).await {
            Ok(Some(summary)) => {
                if record.state != "recovery_pending" {
                    transition_worktree_state(
                        Some(journal),
                        &record.worktree_id,
                        "recovery_pending",
                    )
                    .await;
                }
                pending.push(summary);
            }
            Ok(None) => {
                let next_state = if remove_chat_worktree(base_root, &worktree_root, false)
                    .await
                    .is_ok()
                {
                    "cleaned"
                } else {
                    "reconciliation_required"
                };
                transition_worktree_state(Some(journal), &record.worktree_id, next_state).await;
            }
            Err(_) => {
                if record.state != "recovery_pending" {
                    transition_worktree_state(
                        Some(journal),
                        &record.worktree_id,
                        "recovery_pending",
                    )
                    .await;
                }
            }
        }
    }
    pending
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn init_git_repo(dir: &Path) {
        std::fs::create_dir_all(dir).expect("create repo dir");
        for args in [
            vec!["init"],
            vec!["config", "user.email", "test@example.com"],
            vec!["config", "user.name", "Test User"],
            vec!["config", "core.autocrlf", "false"],
        ] {
            let out = run_git(dir, &args).await.expect("git init");
            assert!(out.status.success(), "{args:?}");
        }
        std::fs::write(dir.join("shared.txt"), "initial\n").expect("write initial");
        for args in [vec!["add", "shared.txt"], vec!["commit", "-m", "initial"]] {
            let out = run_git(dir, &args).await.expect("git commit");
            assert!(out.status.success(), "{args:?}");
        }
    }

    #[tokio::test]
    async fn parallel_chat_worktrees_isolate_edits_and_apply_cleanly() {
        let root = std::env::temp_dir().join(format!("evohime-chat-wt-{}", uuid::Uuid::new_v4()));
        let repo = root.join("repo");
        let service_dir = root.join("service-worktrees");
        let journal = EventJournal::open(root.join("journal.db")).expect("journal opens");
        init_git_repo(&repo).await;

        let lease_a = prepare_for_chat_task(Some(&journal), "task-a", &repo, Some(&service_dir))
            .await
            .expect("lease A");
        let lease_b = prepare_for_chat_task(Some(&journal), "task-b", &repo, Some(&service_dir))
            .await
            .expect("lease B");

        assert!(lease_a.worktree_root.starts_with(&service_dir));
        assert!(!lease_a.worktree_root.starts_with(&repo));
        assert_ne!(lease_a.worktree_root, lease_b.worktree_root);

        std::fs::write(lease_a.worktree_root.join("shared.txt"), "from chat A\n").expect("edit A");
        std::fs::write(lease_a.worktree_root.join("added_a.txt"), "new file A\n").expect("add A");
        std::fs::write(lease_b.worktree_root.join("shared.txt"), "from chat B\n").expect("edit B");

        // Base working tree stays untouched while both parallel worktrees have edits.
        assert_eq!(
            std::fs::read_to_string(repo.join("shared.txt")).expect("read base"),
            "initial\n"
        );

        let summary_a = finalize_chat_worktree(Some(&journal), &lease_a)
            .await
            .expect("finalize A")
            .expect("dirty summary A");
        assert!(summary_a.changed_files.iter().any(|p| p == "shared.txt"));
        assert!(summary_a.changed_files.iter().any(|p| p == "added_a.txt"));

        apply_chat_worktree(Some(&journal), &lease_a)
            .await
            .expect("apply A");
        assert_eq!(
            std::fs::read_to_string(repo.join("shared.txt")).expect("read applied"),
            "from chat A\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("added_a.txt")).expect("read added"),
            "new file A\n"
        );
        assert!(!lease_a.worktree_root.exists());

        discard_chat_worktree(Some(&journal), &lease_b)
            .await
            .expect("discard B");
        assert!(!lease_b.worktree_root.exists());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn chat_worktree_ids_keep_the_full_case_sensitive_task_identity() {
        for (left, right) in [
            ("ab", "a:b"),
            ("Task", "task"),
            ("任务", "任务二"),
            (
                "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx-a",
                "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx-b",
            ),
        ] {
            assert_ne!(chat_worktree_id(left), chat_worktree_id(right));
        }
        let id = chat_worktree_id("task:α");
        assert_eq!(id.len(), 69);
        assert!(id.starts_with("chat-"));
        assert_eq!(id, chat_worktree_id("task:α"));
    }

    #[tokio::test]
    async fn preexisting_path_is_not_adopted_and_unknown_claim_is_durable() {
        let root = std::env::temp_dir().join(format!(
            "evohime-chat-wt-collision-{}",
            uuid::Uuid::new_v4()
        ));
        let repo = root.join("repo");
        let service = root.join("worktrees");
        let journal = EventJournal::open(root.join("journal.db")).expect("journal");
        init_git_repo(&repo).await;
        let existing = service.join(chat_worktree_id("collision"));
        std::fs::create_dir_all(&existing).expect("existing path");
        std::fs::write(existing.join("owner.txt"), "preserve this").expect("existing contents");

        let error = prepare_for_chat_task(Some(&journal), "collision", &repo, Some(&service))
            .await
            .expect_err("cannot adopt arbitrary directory");
        assert!(error.contains("isolated_worktree_reconciliation_required"));
        assert_eq!(
            std::fs::read_to_string(existing.join("owner.txt")).unwrap(),
            "preserve this"
        );
        {
            let database = journal.database().lock().await;
            let claim = evohime_local_storage::domains::workflow::get_worktree_by_idempotency_key(
                database.connection(),
                &chat_worktree_claim_key("collision"),
            )
            .unwrap()
            .unwrap();
            assert_eq!(claim.state, "reconciliation_required");
        }
        let pending = recover_orphaned_chat_worktrees(&journal, &HashSet::new(), Some(&repo)).await;
        assert!(pending.is_empty());
        assert!(existing.join("owner.txt").is_file());
        assert!(
            prepare_for_chat_task(Some(&journal), "collision", &repo, Some(&service))
                .await
                .is_err()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn service_path_failure_does_not_create_git_checkout_or_fake_ready_receipt() {
        let root =
            std::env::temp_dir().join(format!("evohime-chat-wt-service-{}", uuid::Uuid::new_v4()));
        let repo = root.join("repo");
        let journal = EventJournal::open(root.join("journal.db")).expect("journal");
        init_git_repo(&repo).await;
        let inside = repo.join("forbidden-service");
        assert!(
            prepare_for_chat_task(Some(&journal), "inside", &repo, Some(&inside))
                .await
                .is_err()
        );
        assert!(!inside.exists());
        let file = root.join("not-a-directory");
        std::fs::write(&file, "preserve").unwrap();
        assert!(
            prepare_for_chat_task(Some(&journal), "file-parent", &repo, Some(&file))
                .await
                .is_err()
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "preserve");
        let database = journal.database().lock().await;
        for task in ["inside", "file-parent"] {
            assert!(
                evohime_local_storage::domains::workflow::get_worktree_by_idempotency_key(
                    database.connection(),
                    &chat_worktree_claim_key(task)
                )
                .unwrap()
                .is_none()
            );
        }
        drop(database);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn unfinished_planned_receipt_remains_reconciliation_fence_after_recovery() {
        let root =
            std::env::temp_dir().join(format!("evohime-chat-wt-planned-{}", uuid::Uuid::new_v4()));
        let repo = root.join("repo");
        let service = root.join("worktrees");
        let journal = EventJournal::open(root.join("journal.db")).expect("journal");
        init_git_repo(&repo).await;
        let task = "planned-task";
        let record = evohime_local_storage::domains::workflow::TaskWorktreeRecord {
            // Legacy naming is intentionally different: the durable task
            // key still blocks a new checkout under the hashed name.
            worktree_id: "chat-legacy".into(),
            task_id: task.into(),
            repository_scope: crate::task_memory::workspace_scope_id(&repo),
            branch: "detached".into(),
            root_ref: service.join("chat-legacy").to_string_lossy().into_owned(),
            base_commit: current_git_head(&repo).await.unwrap(),
            state: "planned".into(),
            version: 1,
            idempotency_key: chat_worktree_claim_key(task),
            updated_at_ms: 0,
        };
        {
            let database = journal.database().lock().await;
            assert!(evohime_local_storage::domains::workflow::create(
                database.connection(),
                &record
            )
            .unwrap());
        }
        assert!(
            recover_orphaned_chat_worktrees(&journal, &HashSet::new(), Some(&repo))
                .await
                .is_empty()
        );
        assert!(
            prepare_for_chat_task(Some(&journal), task, &repo, Some(&service))
                .await
                .is_err()
        );
        assert!(!service.join(chat_worktree_id(task)).exists());
        let database = journal.database().lock().await;
        let claim = evohime_local_storage::domains::workflow::get_worktree_by_idempotency_key(
            database.connection(),
            &chat_worktree_claim_key(task),
        )
        .unwrap()
        .unwrap();
        assert_eq!(claim.state, "reconciliation_required");
        drop(database);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn duplicate_task_receipt_preserves_valid_dirty_draft_without_reopening() {
        let root =
            std::env::temp_dir().join(format!("evohime-chat-wt-replay-{}", uuid::Uuid::new_v4()));
        let repo = root.join("repo");
        let service = root.join("worktrees");
        let journal = EventJournal::open(root.join("journal.db")).expect("journal");
        init_git_repo(&repo).await;
        let lease = prepare_for_chat_task(Some(&journal), "same-task", &repo, Some(&service))
            .await
            .unwrap();
        std::fs::write(lease.worktree_root.join("shared.txt"), "previous draft").unwrap();
        assert!(
            prepare_for_chat_task(Some(&journal), "same-task", &repo, Some(&service))
                .await
                .is_err()
        );
        let pending = recover_orphaned_chat_worktrees(&journal, &HashSet::new(), Some(&repo)).await;
        assert_eq!(pending.len(), 1);
        assert_eq!(
            std::fs::read_to_string(lease.worktree_root.join("shared.txt")).unwrap(),
            "previous draft"
        );
        assert!(
            prepare_for_chat_task(Some(&journal), "same-task", &repo, Some(&service))
                .await
                .is_err()
        );
        // A new task in the same project still has a distinct durable receipt.
        let another =
            prepare_for_chat_task(Some(&journal), "same-chat-new-task", &repo, Some(&service))
                .await
                .unwrap();
        assert_ne!(lease.worktree_root, another.worktree_root);
        discard_chat_worktree(Some(&journal), &lease).await.unwrap();
        discard_chat_worktree(Some(&journal), &another)
            .await
            .unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn selected_tracked_subdirectory_keeps_exact_execution_scope() {
        let root =
            std::env::temp_dir().join(format!("evohime-chat-wt-subdir-{}", uuid::Uuid::new_v4()));
        let repo = root.join("repo");
        let service = root.join("worktrees");
        let journal = EventJournal::open(root.join("journal.db")).expect("journal");
        init_git_repo(&repo).await;
        let selected = repo.join("nested").join("scope");
        std::fs::create_dir_all(&selected).unwrap();
        std::fs::write(selected.join("task.txt"), "base\n").unwrap();
        for args in [
            vec!["add", "nested/scope/task.txt"],
            vec!["commit", "-m", "nested scope"],
        ] {
            assert!(run_git(&repo, &args).await.unwrap().status.success());
        }
        let lease = prepare_for_chat_task(Some(&journal), "nested-task", &selected, Some(&service))
            .await
            .unwrap();
        assert_eq!(
            lease.execution_root,
            lease.worktree_root.join("nested").join("scope")
        );
        assert_ne!(lease.execution_root, lease.worktree_root);
        std::fs::write(lease.execution_root.join("task.txt"), "draft\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(selected.join("task.txt")).unwrap(),
            "base\n"
        );
        assert!(finalize_chat_worktree(Some(&journal), &lease)
            .await
            .unwrap()
            .is_some());
        // The existing full-tree apply cannot be used to circumvent scope.
        assert!(apply_chat_worktree(Some(&journal), &lease).await.is_err());
        assert_eq!(
            std::fs::read_to_string(selected.join("task.txt")).unwrap(),
            "base\n"
        );
        assert!(lease.execution_root.is_dir());
        discard_chat_worktree(Some(&journal), &lease).await.unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn untracked_selected_subdirectory_is_rejected_before_claim() {
        let root = std::env::temp_dir().join(format!(
            "evohime-chat-wt-untracked-scope-{}",
            uuid::Uuid::new_v4()
        ));
        let repo = root.join("repo");
        let service = root.join("worktrees");
        let journal = EventJournal::open(root.join("journal.db")).expect("journal");
        init_git_repo(&repo).await;
        let selected = repo.join("untracked");
        std::fs::create_dir_all(&selected).unwrap();
        std::fs::write(selected.join("private.txt"), "preserve").unwrap();
        let error =
            prepare_for_chat_task(Some(&journal), "untracked-scope", &selected, Some(&service))
                .await
                .expect_err("not in HEAD");
        assert!(error.contains("isolated_worktree_unavailable"));
        assert!(!service.exists());
        assert_eq!(
            std::fs::read_to_string(selected.join("private.txt")).unwrap(),
            "preserve"
        );
        let database = journal.database().lock().await;
        assert!(
            evohime_local_storage::domains::workflow::get_worktree_by_idempotency_key(
                database.connection(),
                &chat_worktree_claim_key("untracked-scope")
            )
            .unwrap()
            .is_none()
        );
        drop(database);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn subdirectory_does_not_skip_ancestor_guidance_even_when_deleted_locally() {
        let root = std::env::temp_dir().join(format!(
            "evohime-chat-wt-parent-rules-{}",
            uuid::Uuid::new_v4()
        ));
        let repo = root.join("repo");
        let service = root.join("worktrees");
        let journal = EventJournal::open(root.join("journal.db")).expect("journal");
        init_git_repo(&repo).await;
        let selected = repo.join("nested");
        std::fs::create_dir_all(&selected).unwrap();
        std::fs::write(selected.join("task.txt"), "base\n").unwrap();
        std::fs::write(
            repo.join("AGENTS.md"),
            "Parent instructions must not be skipped.",
        )
        .unwrap();
        for args in [
            vec!["add", "nested/task.txt", "AGENTS.md"],
            vec!["commit", "-m", "root rules"],
        ] {
            assert!(run_git(&repo, &args).await.unwrap().status.success());
        }
        // Dirty deletion does not remove the instructions from the pinned HEAD.
        std::fs::remove_file(repo.join("AGENTS.md")).unwrap();
        let error =
            prepare_for_chat_task(Some(&journal), "ancestor-rules", &selected, Some(&service))
                .await
                .expect_err("cannot skip ancestor rules");
        assert!(error.contains("isolated_worktree_unavailable"));
        assert!(!service.exists());
        let database = journal.database().lock().await;
        assert!(
            evohime_local_storage::domains::workflow::get_worktree_by_idempotency_key(
                database.connection(),
                &chat_worktree_claim_key("ancestor-rules")
            )
            .unwrap()
            .is_none()
        );
        drop(database);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn clean_detached_commit_is_preserved_instead_of_pruned() {
        let root =
            std::env::temp_dir().join(format!("evohime-chat-wt-commit-{}", uuid::Uuid::new_v4()));
        let repo = root.join("repo");
        let service = root.join("worktrees");
        let journal = EventJournal::open(root.join("journal.db")).expect("journal");
        init_git_repo(&repo).await;
        let lease = prepare_for_chat_task(Some(&journal), "committed", &repo, Some(&service))
            .await
            .unwrap();
        std::fs::write(lease.worktree_root.join("shared.txt"), "committed draft\n").unwrap();
        for args in [vec!["add", "shared.txt"], vec!["commit", "-m", "draft"]] {
            assert!(run_git(&lease.worktree_root, &args)
                .await
                .unwrap()
                .status
                .success());
        }
        assert!(finalize_chat_worktree(Some(&journal), &lease)
            .await
            .is_err());
        assert!(lease.worktree_root.is_dir());
        let pending = recover_orphaned_chat_worktrees(&journal, &HashSet::new(), Some(&repo)).await;
        assert!(pending.is_empty());
        assert!(lease.worktree_root.is_dir());
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn registered_worktree_path_is_bounded_and_matches_git_identity() {
        let root =
            std::env::temp_dir().join(format!("evohime-registered-wt-{}", uuid::Uuid::new_v4()));
        let repo = root.join("repo");
        init_git_repo(&repo).await;
        let commit = current_git_head(&repo).await.unwrap();
        let relative = ".evohime/worktrees/team/registered";
        let target = repo.join(relative);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        assert!(run_git(
            &repo,
            &[
                "worktree",
                "add",
                "--detach",
                &target.to_string_lossy(),
                &commit
            ]
        )
        .await
        .unwrap()
        .status
        .success());
        let mut record = evohime_local_storage::domains::workflow::TaskWorktreeRecord {
            worktree_id: "team/registered".into(),
            task_id: "task".into(),
            repository_scope: "project".into(),
            branch: "detached".into(),
            root_ref: relative.into(),
            base_commit: commit,
            state: "ready".into(),
            version: 1,
            idempotency_key: "registered-task".into(),
            updated_at_ms: 0,
        };
        assert_eq!(
            validate_registered_worktree_root(&repo, &record)
                .await
                .unwrap(),
            target
        );
        for invalid in [
            target.to_string_lossy().into_owned(),
            "../outside".into(),
            ".evohime/worktrees/other".into(),
        ] {
            record.root_ref = invalid;
            assert!(validate_registered_worktree_root(&repo, &record)
                .await
                .is_err());
        }
        for invalid in [
            "team//registered",
            "team/../registered",
            "/team/registered",
            "team/./registered",
            "team\\registered",
        ] {
            record.worktree_id = invalid.into();
            record.root_ref = format!(".evohime/worktrees/{invalid}");
            assert!(validate_registered_worktree_root(&repo, &record)
                .await
                .is_err());
        }
        record.worktree_id = "team/registered".into();
        record.root_ref = relative.into();
        let base_commit = record.base_commit.clone();
        record.base_commit = "HEAD".into();
        assert!(validate_registered_worktree_root(&repo, &record)
            .await
            .is_err());
        record.base_commit = base_commit;
        std::fs::write(target.join("shared.txt"), "new detached commit\n").unwrap();
        for args in [vec!["add", "shared.txt"], vec!["commit", "-m", "draft"]] {
            assert!(run_git(&target, &args).await.unwrap().status.success());
        }
        assert!(validate_registered_worktree_root(&repo, &record)
            .await
            .is_err());
        assert_eq!(
            std::fs::read_to_string(target.join("shared.txt")).unwrap(),
            "new detached commit\n"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn non_git_workspace_returns_isolated_worktree_unavailable() {
        let root = std::env::temp_dir().join(format!("evohime-nongit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("create dir");
        let err = prepare_for_chat_task(None, "task-nongit", &root, None)
            .await
            .expect_err("non-git fails");
        assert!(err.contains("isolated_worktree_unavailable"), "{err}");
        assert!(err.contains("shared_workspace"), "{err}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn recover_orphaned_chat_worktrees_preserves_dirty_and_cleans_clean() {
        let root =
            std::env::temp_dir().join(format!("evohime-chat-wt-rec-{}", uuid::Uuid::new_v4()));
        let repo = root.join("repo");
        let service_dir = root.join("service-worktrees");
        let journal = EventJournal::open(root.join("journal.db")).expect("journal opens");
        init_git_repo(&repo).await;

        let clean_lease =
            prepare_for_chat_task(Some(&journal), "task-clean", &repo, Some(&service_dir))
                .await
                .expect("clean lease");
        let dirty_lease =
            prepare_for_chat_task(Some(&journal), "task-dirty", &repo, Some(&service_dir))
                .await
                .expect("dirty lease");
        std::fs::write(dirty_lease.worktree_root.join("shared.txt"), "unsaved\n")
            .expect("dirty edit");

        let pending = recover_orphaned_chat_worktrees(&journal, &HashSet::new(), Some(&repo)).await;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].task_id, "task-dirty");
        assert!(!clean_lease.worktree_root.exists());
        assert!(dirty_lease.worktree_root.exists());

        discard_chat_worktree(Some(&journal), &dirty_lease)
            .await
            .expect("cleanup dirty");
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn daemon_named_lease_requires_exact_registered_receipt_and_checkout() {
        use evohime_local_storage::domains::workflow as registry;
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        let other_repo = temp.path().join("other");
        init_git_repo(&repo).await;
        init_git_repo(&other_repo).await;
        let task = "eva-pulse-12345678-1234-1234-1234-1234567890ab";
        let id = expected_hive_daemon_worktree_id(task).unwrap();
        let branch = format!("hive/{id}");
        let workspace = repo
            .join(".evohime")
            .join("worktrees")
            .join("hive")
            .join(&id);
        std::fs::create_dir_all(workspace.parent().unwrap()).unwrap();
        let head = current_git_head(&repo).await.unwrap();
        assert!(run_git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                &branch,
                workspace.to_str().unwrap(),
                &head
            ]
        )
        .await
        .unwrap()
        .status
        .success());
        let record = registry::TaskWorktreeRecord {
            worktree_id: id,
            task_id: task.to_owned(),
            repository_scope: crate::task_memory::workspace_scope_id(&repo),
            branch,
            root_ref: workspace.to_string_lossy().into_owned(),
            base_commit: head,
            state: "ready".into(),
            version: 1,
            idempotency_key: hive_daemon_worktree_key(task),
            updated_at_ms: 1,
        };
        let journal = EventJournal::open(temp.path().join("journal.db")).unwrap();
        let stored = {
            let database = journal.database().lock().await;
            assert!(registry::create(database.connection(), &record).unwrap());
            registry::get_worktree_by_idempotency_key(
                database.connection(),
                &hive_daemon_worktree_key(task),
            )
            .unwrap()
            .unwrap()
        };
        assert_eq!(
            validate_hive_daemon_worktree_root(&repo, &repo, &workspace, task, &stored)
                .await
                .unwrap(),
            workspace
        );
        // A daemon receipt remains invalid on the ordinary workflow route.
        assert!(validate_registered_worktree_root(&repo, &stored)
            .await
            .is_err());
        assert!(
            validate_hive_daemon_worktree_root(&repo, &other_repo, &workspace, task, &stored)
                .await
                .is_err()
        );
        assert!(validate_hive_daemon_worktree_root(
            &other_repo,
            &other_repo,
            &workspace,
            task,
            &stored
        )
        .await
        .is_err());
        assert!(
            validate_hive_daemon_worktree_root(&repo, &repo, &repo, task, &stored)
                .await
                .is_err()
        );
        assert!(validate_hive_daemon_worktree_root(
            &repo,
            &repo,
            &workspace,
            "eva-pulse-other",
            &stored
        )
        .await
        .is_err());
        for invalid in [
            registry::TaskWorktreeRecord {
                root_ref: format!(".evohime/worktrees/{}", stored.worktree_id),
                ..stored.clone()
            },
            registry::TaskWorktreeRecord {
                worktree_id: "hive-other".into(),
                ..stored.clone()
            },
            registry::TaskWorktreeRecord {
                repository_scope: "wrong-scope".into(),
                ..stored.clone()
            },
            registry::TaskWorktreeRecord {
                idempotency_key: "generic-worktree".into(),
                ..stored.clone()
            },
            registry::TaskWorktreeRecord {
                branch: "hive/other".into(),
                ..stored.clone()
            },
            registry::TaskWorktreeRecord {
                state: "cleanup_pending".into(),
                version: 2,
                ..stored.clone()
            },
            registry::TaskWorktreeRecord {
                base_commit: "0".repeat(40),
                ..stored.clone()
            },
        ] {
            assert!(
                validate_hive_daemon_worktree_root(&repo, &repo, &workspace, task, &invalid)
                    .await
                    .is_err()
            );
        }
        // A physically moved HEAD cannot be adopted even with the original
        // exact receipt. The validator does not reset or discard the draft.
        assert!(
            run_git(&workspace, &["commit", "--allow-empty", "-m", "moved head"])
                .await
                .unwrap()
                .status
                .success()
        );
        assert!(
            validate_hive_daemon_worktree_root(&repo, &repo, &workspace, task, &stored)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn daemon_without_receipt_only_retains_exact_plain_directory_mode() {
        let temp = tempfile::tempdir().unwrap();
        let plain = temp.path().join("plain");
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(&plain).unwrap();
        init_git_repo(&repo).await;
        assert!(validate_hive_daemon_plain_root(&plain, &plain, &plain)
            .await
            .is_ok());
        assert!(validate_hive_daemon_plain_root(&repo, &repo, &repo)
            .await
            .is_err());
        assert!(validate_hive_daemon_plain_root(&plain, &plain, &repo)
            .await
            .is_err());
        assert!(validate_hive_daemon_plain_root(&plain, &repo, &plain)
            .await
            .is_err());
    }
}
