//! Automatic Git worktree isolation for Hive tasks.
//!
//! Ordinary chats and the Hive can target the same repository at the same time.
//! To prevent concurrent edits and Git index lock contention, each Hive task
//! can use a named task worktree under the selected project's ignored
//! `.evohime/worktrees/hive/` directory. The explicit policy preflight below
//! is a foundation for a future shared owner; it does not migrate legacy mode.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use evohime_hive_contract::{HiveJournalProvider, HiveWorktreeLeaseRequest};
use tokio::{io::AsyncWriteExt, process::Command};

/// Active named task worktree allocated for a single Hive task.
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

/// Bounded, explicit policy for a future shared workspace dispatch owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspacePolicy {
    /// Existing main checkout only; no branch/worktree creation or switching.
    PrimaryMain,
    /// Explicit opt-in to the existing isolated worktree mode.
    IsolatedWorktree,
    /// No authoritative supported isolation policy was observed.
    Unknown,
}

/// Evaluates only the supported root-policy directives and known explicit
/// denials. This is not a general natural-language instruction interpreter.
/// Unrecognized, absent, unreadable or oversized instructions never grant
/// new isolation authority. Legacy runtime mode migration must be explicit.
pub fn assess_root_workspace_policy(text: Option<&str>) -> WorkspacePolicy {
    let Some(text) = text.filter(|text| text.len() <= 64 * 1024) else {
        return WorkspacePolicy::Unknown;
    };
    let normalized = text.to_lowercase().replace('`', "");
    let prohibitions = [
        "не создавай новые ветки",
        "не создавай ветки",
        "не используй отдельные worktree",
        "не используй worktree",
        "работай только в существующей ветке main",
        "do not create new branches",
        "do not create branches",
        "do not use separate worktrees",
        "do not use worktrees",
        "never create branches",
        "never use worktrees",
        "work only in the existing main branch",
        "work only on main",
    ];
    if prohibitions
        .iter()
        .any(|phrase| normalized.contains(phrase))
        || text
            .lines()
            .any(|line| line.trim() == "<!-- evohime-hive: workspace=primary-main -->")
    {
        return WorkspacePolicy::PrimaryMain;
    }
    let directives: Vec<_> = text
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("<!-- evohime-hive: workspace="))
        .collect();
    if directives.as_slice() == ["<!-- evohime-hive: workspace=isolated-worktree -->"] {
        WorkspacePolicy::IsolatedWorktree
    } else {
        WorkspacePolicy::Unknown
    }
}

/// A read-only authorization preflight for new Git workspace preparation.
/// This result grants no tool permission and performs no filesystem operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspacePolicyDecision {
    /// Explicit read-only grant on the existing main branch.
    PrimaryReadOnly,
    /// Explicit isolation policy and an existing editing/commit grant.
    Isolated,
    /// Primary mutation must wait for a Core-wide canonical workspace owner.
    ExclusivePrimaryOwnerRequired,
    /// Current branch is not confirmed as the permitted main branch.
    MainRequired,
    /// Missing/unknown/contradictory isolation policy; no new authority.
    PolicyUnavailable,
    /// Existing project permissions do not authorize the selected mode.
    GrantRequired,
}

/// Pure policy preflight for the eventual canonical workspace owner. It does
/// not activate a new mode in legacy projects, select a root, synchronize Git,
/// or create a lease. An isolated result still needs exact committed policy,
/// canonical path, live grant and actual lease checks at the effect boundary.
pub fn preflight_git_workspace_policy(
    policy: WorkspacePolicy,
    permissions: evohime_hive_contract::settings::HiveProjectPermissions,
    current_main: bool,
) -> WorkspacePolicyDecision {
    if !permissions.read {
        return WorkspacePolicyDecision::GrantRequired;
    }
    match policy {
        WorkspacePolicy::Unknown => WorkspacePolicyDecision::PolicyUnavailable,
        WorkspacePolicy::IsolatedWorktree if permissions.edit && permissions.commit => {
            WorkspacePolicyDecision::Isolated
        }
        WorkspacePolicy::IsolatedWorktree => WorkspacePolicyDecision::GrantRequired,
        WorkspacePolicy::PrimaryMain if !current_main => WorkspacePolicyDecision::MainRequired,
        WorkspacePolicy::PrimaryMain
            if permissions.edit
                || permissions.commit
                || permissions.push
                || permissions.run_commands
                || permissions.allow_self_tools =>
        {
            WorkspacePolicyDecision::ExclusivePrimaryOwnerRequired
        }
        WorkspacePolicy::PrimaryMain => WorkspacePolicyDecision::PrimaryReadOnly,
    }
}

/// Recognizes only stable preflight errors carried by the Hive contract.
/// Do not surface arbitrary Git stderr (it may contain credentialed URLs).
pub(crate) fn sync_failure_reason(error: &str) -> Option<&'static str> {
    let code = error
        .strip_prefix("hive dependency unavailable: ")
        .unwrap_or(error);
    match code {
        "hive_git_sync_state_unknown" => Some("hive_git_sync_state_unknown"),
        "hive_git_sync_head_unavailable" => Some("hive_git_sync_head_unavailable"),
        "hive_git_sync_operation_in_progress" => Some("hive_git_sync_operation_in_progress"),
        "hive_git_sync_upstream_unavailable" => Some("hive_git_sync_upstream_unavailable"),
        "hive_git_sync_fetch_failed" => Some("hive_git_sync_fetch_failed"),
        "hive_git_sync_upstream_changed" => Some("hive_git_sync_upstream_changed"),
        "hive_git_sync_checkout_changed" => Some("hive_git_sync_checkout_changed"),
        "hive_git_sync_relation_unknown" => Some("hive_git_sync_relation_unknown"),
        "hive_git_sync_diverged" => Some("hive_git_sync_diverged"),
        "hive_git_sync_dirty_behind" => Some("hive_git_sync_dirty_behind"),
        "hive_git_sync_fast_forward_failed" => Some("hive_git_sync_fast_forward_failed"),
        _ => None,
    }
}

/// Stable isolation failures, distinct from provider limits and Git sync.
pub(crate) fn isolation_failure_reason(error: &str) -> Option<&'static str> {
    let code = error
        .strip_prefix("hive dependency unavailable: ")
        .unwrap_or(error);
    match code {
        "hive_worktree_isolation_unavailable" => Some("hive_worktree_isolation_unavailable"),
        "hive_worktree_existing_lease_requires_reconciliation" => {
            Some("hive_worktree_existing_lease_requires_reconciliation")
        }
        "hive_worktree_metadata_unavailable" => Some("hive_worktree_metadata_unavailable"),
        "hive_worktree_ref_probe_unavailable" => Some("hive_worktree_ref_probe_unavailable"),
        "hive_worktree_head_unavailable" => Some("hive_worktree_head_unavailable"),
        "hive_worktree_head_changed" => Some("hive_worktree_head_changed"),
        "hive_worktree_exclude_unavailable" => Some("hive_worktree_exclude_unavailable"),
        "hive_worktree_parent_unavailable" => Some("hive_worktree_parent_unavailable"),
        "hive_worktree_add_unavailable" => Some("hive_worktree_add_unavailable"),
        "hive_worktree_add_failed" => Some("hive_worktree_add_failed"),
        "hive_worktree_disk_space_exhausted" => Some("hive_worktree_disk_space_exhausted"),
        _ => None,
    }
}

// Git add failure is not proof of disk exhaustion. Recognize only the
// standard operating-system error suffix on an actual Git error line.
fn worktree_add_failure_reason(stderr: &[u8]) -> &'static str {
    let stderr = String::from_utf8_lossy(stderr);
    if stderr.lines().any(|line| {
        let line = line.trim();
        // Restrict to Git's filesystem-operation diagnostics. An unrelated
        // invalid ref/path merely ending with the same words is not evidence.
        [
            "error: unable to write file ",
            "error: unable to create file ",
            "fatal: cannot create directory ",
            "fatal: cannot create directory at ",
            "fatal: unable to create file ",
            "fatal: unable to write file ",
        ]
        .iter()
        .any(|prefix| line.starts_with(*prefix))
            && (line.ends_with(": No space left on device")
                || line.ends_with(": There is not enough space on the disk.")
                || line.ends_with(": Not enough space on the disk."))
    }) {
        "hive_worktree_disk_space_exhausted"
    } else {
        "hive_worktree_add_failed"
    }
}

/// Prepares a repository before Hive starts work in an isolated task worktree.
///
/// Only a verified tracked branch permits online autonomous work. A strictly
/// behind checkout is fast-forwarded to the freshly fetched commit if tracked
/// files are clean and untracked/ignored paths are provably disjoint from the
/// incoming changes. Dirty same/ahead-only checkouts and genuinely local-only
/// repositories retain their committed HEAD; uncommitted content never enters
/// the isolated task. Divergence, unknown upstream, and any unproved overlap or
/// tracked edits block dispatch rather than selecting a stale base. No reset,
/// stash, clean, or push.
pub async fn synchronize_checkout(root: &Path) -> Result<bool, String> {
    synchronized_base_commit(root)
        .await
        .map(|base| base.is_some())
}

// Git's NUL-delimited paths are not shell words or display strings. Only
// conservatively comparable portable paths are eligible for a dirty fast-forward.
fn portable_git_path(raw: &[u8]) -> Option<String> {
    let path = std::str::from_utf8(raw).ok()?.trim_end_matches('/');
    if path.is_empty()
        || !path.is_ascii()
        || path.bytes().any(|byte| {
            byte.is_ascii_control()
                || matches!(
                    byte,
                    b'\\' | b':' | b'~' | b'<' | b'>' | b'"' | b'|' | b'?' | b'*'
                )
        })
        || path
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | "..") || part.ends_with(['.', ' ']))
    {
        return None;
    }
    Some(path.to_ascii_lowercase())
}

fn nul_git_paths(bytes: &[u8]) -> Option<impl Iterator<Item = &[u8]>> {
    if bytes.len() > 2 * 1024 * 1024
        || (!bytes.is_empty() && (!bytes.ends_with(&[0]) || bytes[0] == 0))
        || bytes.windows(2).any(|pair| pair == [0, 0])
    {
        return None;
    }
    let entries = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    if entries.split(|byte| *byte == 0).count() > 8192 {
        return None;
    }
    Some(
        entries
            .split(|byte| *byte == 0)
            .filter(|entry| !entry.is_empty()),
    )
}

fn preserved_paths(status: &[u8]) -> Option<std::collections::BTreeSet<String>> {
    let mut paths = std::collections::BTreeSet::new();
    for entry in nul_git_paths(status)? {
        let path = entry
            .strip_prefix(b"?? ")
            .or_else(|| entry.strip_prefix(b"!! "))?;
        if !paths.insert(portable_git_path(path)?) {
            // Ambiguity (including aliases differing only by ASCII case).
            return None;
        }
    }
    Some(paths)
}

fn incoming_paths_disjoint(
    preserved: &std::collections::BTreeSet<String>,
    incoming: &[u8],
) -> bool {
    let Some(entries) = nul_git_paths(incoming) else {
        return false;
    };
    for entry in entries {
        let Some(path) = portable_git_path(entry) else {
            return false;
        };
        if preserved.contains(&path)
            || path
                .match_indices('/')
                .any(|(i, _)| preserved.contains(&path[..i]))
        {
            return false;
        }
        let prefix = format!("{path}/");
        if preserved
            .range(prefix.clone()..)
            .next()
            .is_some_and(|candidate| candidate.starts_with(prefix.as_str()))
        {
            return false;
        }
    }
    true
}

fn index_entries_are_visible(bytes: &[u8]) -> bool {
    if bytes.len() > 16 * 1024 * 1024 || (!bytes.is_empty() && !bytes.ends_with(&[0])) {
        return false;
    }
    bytes
        .strip_suffix(&[0])
        .unwrap_or(bytes)
        .split(|byte| *byte == 0)
        .all(|entry| bytes.is_empty() || (entry.starts_with(b"H ") && entry.len() > 2))
}

async fn fast_forward_status(root: &Path) -> Result<Vec<u8>, String> {
    // Assume-unchanged and skip-worktree can hide tracked edits from status.
    // Refuse ambiguous/sparse index state rather than treating it as clean.
    let index = run_git(root, &["ls-files", "-v", "-z"])
        .await
        .filter(|output| output.status.success())
        .ok_or_else(|| "hive_git_sync_state_unknown".to_owned())?;
    if !index_entries_are_visible(&index.stdout) {
        return Err("hive_git_sync_dirty_behind".into());
    }
    run_git(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignored=matching",
            "--ignore-submodules=none",
        ],
    )
    .await
    .filter(|output| output.status.success())
    .map(|output| output.stdout)
    .ok_or_else(|| "hive_git_sync_state_unknown".to_owned())
}

async fn synchronized_base_commit(root: &Path) -> Result<Option<String>, String> {
    async fn git_text(root: &Path, args: &[&str], reason: &str) -> Result<String, String> {
        let output = run_git(root, args)
            .await
            .filter(|output| output.status.success())
            .ok_or_else(|| reason.to_owned())?;
        String::from_utf8(output.stdout)
            .map(|value| value.trim().to_owned())
            .map_err(|_| reason.to_owned())
    }

    let repository = run_git(root, &["rev-parse", "--is-inside-work-tree"])
        .await
        .ok_or_else(|| "hive_git_sync_state_unknown".to_owned())?;
    if !repository.status.success() {
        return Ok(None);
    }
    if String::from_utf8_lossy(&repository.stdout).trim() != "true" {
        return Ok(None);
    }
    let head = git_text(
        root,
        &["rev-parse", "--verify", "HEAD^{commit}"],
        "hive_git_sync_head_unavailable",
    )
    .await?;

    for marker in [
        "MERGE_HEAD",
        "REBASE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
    ] {
        let output = run_git(root, &["rev-parse", "--verify", "--quiet", marker])
            .await
            .ok_or_else(|| "hive_git_sync_state_unknown".to_owned())?;
        if output.status.success() {
            return Err("hive_git_sync_operation_in_progress".into());
        }
        if output.status.code() != Some(1) {
            return Err("hive_git_sync_state_unknown".into());
        }
    }

    let status = git_text(
        root,
        &["status", "--porcelain=v1", "--untracked-files=all"],
        "hive_git_sync_state_unknown",
    )
    .await?;
    if !status.is_empty() {
        tracing::warn!(
            root = %root.display(),
            "Dirty base Git checkout: Hive isolated work sees committed HEAD only, not uncommitted changes"
        );
    }

    let remotes = git_text(root, &["remote"], "hive_git_sync_state_unknown").await?;
    let branch_output = run_git(root, &["symbolic-ref", "--quiet", "--short", "HEAD"])
        .await
        .ok_or_else(|| "hive_git_sync_state_unknown".to_owned())?;
    if !branch_output.status.success() {
        if branch_output.status.code() == Some(1) && remotes.is_empty() {
            return Ok(Some(head)); // detached local-only commit, no remote claim
        }
        return Err("hive_git_sync_upstream_unavailable".into());
    }
    let branch = String::from_utf8_lossy(&branch_output.stdout)
        .trim()
        .to_owned();
    if branch.is_empty() {
        return Err("hive_git_sync_state_unknown".into());
    }
    let remote_key = format!("branch.{branch}.remote");
    let merge_key = format!("branch.{branch}.merge");
    let remote_output = run_git(root, &["config", "--get-all", &remote_key])
        .await
        .ok_or_else(|| "hive_git_sync_state_unknown".to_owned())?;
    let merge_output = run_git(root, &["config", "--get-all", &merge_key])
        .await
        .ok_or_else(|| "hive_git_sync_state_unknown".to_owned())?;
    if remote_output.status.code() == Some(1)
        && merge_output.status.code() == Some(1)
        && remotes.is_empty()
    {
        return Ok(Some(head)); // genuinely local-only; no upstream or remote configured
    }
    if !remote_output.status.success() || !merge_output.status.success() {
        return Err("hive_git_sync_upstream_unavailable".into());
    }
    let remote = String::from_utf8_lossy(&remote_output.stdout)
        .trim()
        .to_owned();
    let merge_ref = String::from_utf8_lossy(&merge_output.stdout)
        .trim()
        .to_owned();
    if remote.is_empty()
        || remote.lines().count() != 1
        || merge_ref.lines().count() != 1
        || !merge_ref.starts_with("refs/heads/")
        || !run_git(root, &["check-ref-format", &merge_ref])
            .await
            .is_some_and(|output| output.status.success())
    {
        return Err("hive_git_sync_upstream_unavailable".into());
    }

    let upstream = if remote == "." {
        // Git supports a tracking branch in the same repository without a
        // network remote. Resolve that local upstream directly.
        git_text(
            root,
            &["rev-parse", "--verify", "@{upstream}^{commit}"],
            "hive_git_sync_upstream_unavailable",
        )
        .await?
    } else {
        if !remotes.lines().any(|name| name == remote) {
            return Err("hive_git_sync_upstream_unavailable".into());
        }
        // Fetch the exact source ref, not a generic remote fetch which may
        // succeed while leaving a deleted/missing tracking branch stale.
        if !run_git(
            root,
            &[
                "fetch",
                "--no-tags",
                "--no-recurse-submodules",
                "--",
                &remote,
                &merge_ref,
            ],
        )
        .await
        .is_some_and(|output| output.status.success())
        {
            tracing::warn!(root = %root.display(), "Git upstream fetch failed; blocking Hive dispatch");
            return Err("hive_git_sync_fetch_failed".into());
        }
        let fetched = git_text(
            root,
            &["rev-parse", "--verify", "FETCH_HEAD^{commit}"],
            "hive_git_sync_upstream_unavailable",
        )
        .await?;
        let tracking = git_text(
            root,
            &["rev-parse", "--verify", "@{upstream}^{commit}"],
            "hive_git_sync_upstream_unavailable",
        )
        .await?;
        if fetched != tracking {
            return Err("hive_git_sync_upstream_changed".into());
        }
        fetched
    };

    let current_head = git_text(
        root,
        &["rev-parse", "--verify", "HEAD^{commit}"],
        "hive_git_sync_head_unavailable",
    )
    .await?;
    let current_branch = git_text(
        root,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        "hive_git_sync_upstream_changed",
    )
    .await?;
    if current_head != head || current_branch != branch {
        return Err("hive_git_sync_checkout_changed".into());
    }
    let range = format!("{head}...{upstream}");
    let counts = git_text(
        root,
        &["rev-list", "--left-right", "--count", &range],
        "hive_git_sync_relation_unknown",
    )
    .await?;
    let mut values = counts.split_whitespace();
    let ahead = values
        .next()
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| "hive_git_sync_relation_unknown".to_owned())?;
    let behind = values
        .next()
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| "hive_git_sync_relation_unknown".to_owned())?;
    if values.next().is_some() {
        return Err("hive_git_sync_relation_unknown".into());
    }
    if ahead > 0 && behind > 0 {
        return Err("hive_git_sync_diverged".into());
    }
    if behind == 0 {
        if ahead > 0 {
            tracing::info!(root = %root.display(), ahead, "Git checkout is ahead of verified upstream; retaining local commits");
        }
        return Ok(Some(head));
    }

    let status = fast_forward_status(root).await?;
    let preserved =
        preserved_paths(&status).ok_or_else(|| "hive_git_sync_dirty_behind".to_owned())?;
    if !preserved.is_empty() {
        let incoming = run_git(
            root,
            &[
                "diff",
                "--name-only",
                "--no-renames",
                "-z",
                &head,
                &upstream,
                "--",
            ],
        )
        .await
        .filter(|output| output.status.success())
        .ok_or_else(|| "hive_git_sync_state_unknown".to_owned())?;
        if !incoming_paths_disjoint(&preserved, &incoming.stdout) {
            return Err("hive_git_sync_dirty_behind".into());
        }
    }
    if git_text(
        root,
        &["rev-parse", "--verify", "HEAD^{commit}"],
        "hive_git_sync_head_unavailable",
    )
    .await?
        != head
        || git_text(
            root,
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            "hive_git_sync_checkout_changed",
        )
        .await?
            != branch
    {
        return Err("hive_git_sync_checkout_changed".into());
    }
    if fast_forward_status(root).await? != status {
        return Err("hive_git_sync_checkout_changed".into());
    }
    // Merge only the exact verified object, not a moving ref. Git must also
    // refuse overwriting ignored files, even if they appeared after the probe.
    // Never repair or overwrite on failure.
    if !run_git(
        root,
        &["merge", "--ff-only", "--no-overwrite-ignore", &upstream],
    )
    .await
    .is_some_and(|output| output.status.success())
    {
        return Err("hive_git_sync_fast_forward_failed".into());
    }
    let after = git_text(
        root,
        &["rev-parse", "--verify", "HEAD^{commit}"],
        "hive_git_sync_head_unavailable",
    )
    .await?;
    let after_branch = git_text(
        root,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        "hive_git_sync_checkout_changed",
    )
    .await?;
    if after != upstream
        || after_branch != branch
        || preserved_paths(&fast_forward_status(root).await?).as_ref() != Some(&preserved)
    {
        return Err("hive_git_sync_checkout_changed".into());
    }
    Ok(Some(after))
}

/// Creates an isolated named worktree for a Hive task when
/// `base_root` is a Git repository with a valid `HEAD`.
///
/// Returns a typed error when Git or worktree creation fails. A selected Git
/// isolation route must refuse the task rather than fall back to base.
/// Existing ambiguous lease identities are preserved for reconciliation.
pub async fn prepare_for_task(
    journal: Option<&dyn HiveJournalProvider>,
    task_id: &str,
    base_root: &Path,
) -> Result<HiveWorktreeLease, String> {
    prepare_for_task_with_basis(journal, task_id, base_root, true).await
}

/// Isolate a read-only task at the current committed local HEAD without fetching,
/// fast-forwarding or changing the owner's primary working tree.
pub async fn prepare_for_read_only_task(
    journal: Option<&dyn HiveJournalProvider>,
    task_id: &str,
    base_root: &Path,
) -> Result<HiveWorktreeLease, String> {
    prepare_for_task_with_basis(journal, task_id, base_root, false).await
}

async fn prepare_for_task_with_basis(
    journal: Option<&dyn HiveJournalProvider>,
    task_id: &str,
    base_root: &Path,
    synchronize: bool,
) -> Result<HiveWorktreeLease, String> {
    // Refuse ambiguous old lease identities before even synchronizing the
    // checkout. Never reset a branch or discard recoverable draft files.
    let worktree_id = sanitize_worktree_id(task_id);
    let worktree_root = project_hive_worktree_base_dir(base_root).join(&worktree_id);
    match tokio::fs::symlink_metadata(&worktree_root).await {
        Ok(_) => return Err("hive_worktree_existing_lease_requires_reconciliation".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err("hive_worktree_metadata_unavailable".into()),
    }
    let reference = format!("refs/heads/{}", worktree_branch_name(&worktree_id));
    let branch = run_git(base_root, &["show-ref", "--verify", "--quiet", &reference])
        .await
        .ok_or_else(|| "hive_worktree_ref_probe_unavailable".to_owned())?;
    if branch.status.success() {
        return Err("hive_worktree_existing_lease_requires_reconciliation".into());
    }
    if branch.status.code() != Some(1) {
        return Err("hive_worktree_ref_probe_unavailable".into());
    }
    let base_commit = if synchronize {
        synchronized_base_commit(base_root)
            .await?
            .ok_or_else(|| "hive_worktree_head_unavailable".to_owned())?
    } else {
        let output = run_git(base_root, &["rev-parse", "--verify", "HEAD^{commit}"])
            .await
            .filter(|output| output.status.success())
            .ok_or_else(|| "hive_worktree_head_unavailable".to_owned())?;
        let commit = String::from_utf8(output.stdout)
            .map_err(|_| "hive_worktree_head_unavailable".to_owned())?;
        let commit = commit.trim();
        if commit.is_empty() {
            return Err("hive_worktree_head_unavailable".into());
        }
        commit.to_owned()
    };
    // A competing creation is refused by create-only -b. The verified SHA
    // remains pinned even if another local process changes a moving ref.
    prepare_for_task_in_at(journal, task_id, base_root, None, Some(&base_commit)).await
}

#[cfg(test)]
async fn prepare_for_task_in(
    journal: Option<&dyn HiveJournalProvider>,
    task_id: &str,
    base_root: &Path,
    worktree_base_dir: Option<&Path>,
) -> Option<HiveWorktreeLease> {
    prepare_for_task_in_at(journal, task_id, base_root, worktree_base_dir, None)
        .await
        .ok()
}

async fn prepare_for_task_in_at(
    journal: Option<&dyn HiveJournalProvider>,
    task_id: &str,
    base_root: &Path,
    worktree_base_dir: Option<&Path>,
    expected_commit: Option<&str>,
) -> Result<HiveWorktreeLease, String> {
    let head_output = run_git(base_root, &["rev-parse", "--verify", "HEAD"])
        .await
        .ok_or_else(|| "hive_worktree_head_unavailable".to_owned())?;
    if !head_output.status.success() {
        return Err("hive_worktree_head_unavailable".into());
    }
    let base_commit = String::from_utf8_lossy(&head_output.stdout)
        .trim()
        .to_owned();
    if base_commit.is_empty() {
        return Err("hive_worktree_head_unavailable".into());
    }
    if expected_commit.is_some_and(|expected| expected != base_commit.as_str()) {
        return Err("hive_worktree_head_changed".into());
    }

    let worktree_id = sanitize_worktree_id(task_id);
    let branch_name = worktree_branch_name(&worktree_id);
    let worktree_parent = worktree_base_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| project_hive_worktree_base_dir(base_root));
    let worktree_root = worktree_parent.join(&worktree_id);

    if worktree_base_dir.is_none() {
        if !ensure_project_worktree_excluded(base_root).await {
            return Err("hive_worktree_exclude_unavailable".into());
        }
        if !ensure_project_worktree_parent(base_root, &worktree_parent, &worktree_root).await {
            return Err("hive_worktree_parent_unavailable".into());
        }
    }

    if worktree_root.exists() {
        // A retry must reconcile its prior lease rather than reset or reuse
        // a possibly dirty/unrelated directory under the same sanitized ID.
        return Err("hive_worktree_existing_lease_requires_reconciliation".into());
    }
    if worktree_base_dir.is_some() && tokio::fs::create_dir_all(&worktree_parent).await.is_err() {
        return Err("hive_worktree_parent_unavailable".into());
    }
    let worktree_str = worktree_root.to_string_lossy().into_owned();
    let add_output = run_git(
        base_root,
        &[
            "worktree",
            "add",
            "-b",
            &branch_name,
            &worktree_str,
            &base_commit,
        ],
    )
    .await
    .ok_or_else(|| "hive_worktree_add_unavailable".to_owned())?;
    if !add_output.status.success() {
        let reason = worktree_add_failure_reason(&add_output.stderr);
        tracing::warn!(task_id = %task_id, reason, "failed to create isolated hive worktree");
        return Err(reason.into());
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

    Ok(HiveWorktreeLease {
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
            vec!["config", "core.autocrlf", "false"],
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
    fn sync_reason_is_specific_and_not_arbitrary_git_output() {
        assert_eq!(
            sync_failure_reason("hive dependency unavailable: hive_git_sync_fetch_failed"),
            Some("hive_git_sync_fetch_failed")
        );
        assert_eq!(
            sync_failure_reason("git stderr: hive_git_sync_fetch_failed"),
            None
        );
    }

    #[test]
    fn worktree_isolation_reason_is_specific_and_disk_requires_actual_error() {
        assert_eq!(
            isolation_failure_reason(
                "hive dependency unavailable: hive_worktree_parent_unavailable"
            ),
            Some("hive_worktree_parent_unavailable")
        );
        assert_eq!(isolation_failure_reason("hive_git_sync_fetch_failed"), None);
        assert_eq!(
            isolation_failure_reason("stderr: hive_worktree_disk_space_exhausted"),
            None
        );
        assert_eq!(
            worktree_add_failure_reason(
                b"error: unable to write file README.md: No space left on device\n"
            ),
            "hive_worktree_disk_space_exhausted"
        );
        assert_eq!(
            worktree_add_failure_reason(
                b"fatal: cannot create directory fixture: There is not enough space on the disk.\n"
            ),
            "hive_worktree_disk_space_exhausted"
        );
        for stderr in [
            b"fatal: invalid reference".as_slice(),
            b"fatal: invalid reference: No space left on device".as_slice(),
            b"error: bad revision: There is not enough space on the disk.".as_slice(),
            b"path called No space left on device".as_slice(),
            b"error: unrelated path: No space left on device was the file name".as_slice(),
            b"".as_slice(),
        ] {
            assert_eq!(
                worktree_add_failure_reason(stderr),
                "hive_worktree_add_failed"
            );
        }
    }

    #[test]
    fn sanitize_worktree_id_strips_unsafe_characters() {
        assert_eq!(
            sanitize_worktree_id("hive-123/abc:xyz"),
            "hive-hive-123abcxyz"
        );
        assert!(sanitize_worktree_id("///").starts_with("hive-"));
    }

    #[test]
    fn supported_workspace_policy_refuses_branch_and_worktree_denials() {
        let marker = "<!-- evohime-hive: workspace=isolated-worktree -->";
        for rule in [
            "Работай только в существующей ветке `main`: не создавай новые ветки и не используй отдельные worktree.",
            "Do not create new branches.",
            "Do not use separate worktrees.",
        ] {
            assert_eq!(assess_root_workspace_policy(Some(rule)), WorkspacePolicy::PrimaryMain);
            assert_eq!(
                assess_root_workspace_policy(Some(&format!("{marker}\n{rule}"))),
                WorkspacePolicy::PrimaryMain
            );
        }
        assert_eq!(
            assess_root_workspace_policy(Some(marker)),
            WorkspacePolicy::IsolatedWorktree
        );
        assert_eq!(assess_root_workspace_policy(None), WorkspacePolicy::Unknown);
        assert_eq!(
            assess_root_workspace_policy(Some("Follow project conventions.")),
            WorkspacePolicy::Unknown
        );
        assert_eq!(
            assess_root_workspace_policy(Some(&"x".repeat(65_537))),
            WorkspacePolicy::Unknown
        );
        assert_eq!(
            assess_root_workspace_policy(Some(&format!(
                "{marker}\n<!-- evohime-hive: workspace=unknown -->"
            ))),
            WorkspacePolicy::Unknown
        );
    }

    #[test]
    fn workspace_preflight_keeps_grants_and_primary_owner_boundary() {
        use evohime_hive_contract::settings::HiveProjectPermissions;
        let read = HiveProjectPermissions::default();
        let write = HiveProjectPermissions {
            edit: true,
            commit: true,
            ..read
        };
        assert_eq!(
            preflight_git_workspace_policy(WorkspacePolicy::PrimaryMain, read, true),
            WorkspacePolicyDecision::PrimaryReadOnly
        );
        assert_eq!(
            preflight_git_workspace_policy(WorkspacePolicy::PrimaryMain, write, true),
            WorkspacePolicyDecision::ExclusivePrimaryOwnerRequired
        );
        assert_eq!(
            preflight_git_workspace_policy(WorkspacePolicy::PrimaryMain, read, false),
            WorkspacePolicyDecision::MainRequired
        );
        assert_eq!(
            preflight_git_workspace_policy(WorkspacePolicy::Unknown, write, true),
            WorkspacePolicyDecision::PolicyUnavailable
        );
        assert_eq!(
            preflight_git_workspace_policy(WorkspacePolicy::IsolatedWorktree, read, true),
            WorkspacePolicyDecision::GrantRequired
        );
        assert_eq!(
            preflight_git_workspace_policy(WorkspacePolicy::IsolatedWorktree, write, true),
            WorkspacePolicyDecision::Isolated
        );
        assert_eq!(
            preflight_git_workspace_policy(
                WorkspacePolicy::IsolatedWorktree,
                HiveProjectPermissions {
                    read: false,
                    ..write
                },
                true
            ),
            WorkspacePolicyDecision::GrantRequired
        );
    }

    #[tokio::test]
    async fn existing_branch_or_worktree_identity_is_preserved_and_refused() {
        let remote = tempfile::tempdir().expect("bare remote");
        let repo = tempfile::tempdir().expect("repository");
        assert!(git(remote.path(), &["init", "--bare"]).status.success());
        configured_repository(repo.path(), remote.path());

        let task = "collision";
        let branch = worktree_branch_name(&sanitize_worktree_id(task));
        assert!(git(repo.path(), &["branch", &branch]).status.success());
        let before = git(repo.path(), &["rev-parse", &branch]).stdout;
        let refused = prepare_for_task(None, task, repo.path()).await;
        assert_eq!(
            refused.unwrap_err(),
            "hive_worktree_existing_lease_requires_reconciliation"
        );
        assert_eq!(git(repo.path(), &["rev-parse", &branch]).stdout, before);
        let current_branch = git(repo.path(), &["symbolic-ref", "--short", "HEAD"]);
        assert!(current_branch.status.success());
        assert_eq!(
            String::from_utf8_lossy(&current_branch.stdout).trim(),
            "main"
        );

        let task = "directory-collision";
        let root = project_hive_worktree_base_dir(repo.path()).join(sanitize_worktree_id(task));
        std::fs::create_dir_all(&root).expect("existing draft directory");
        std::fs::write(root.join("draft.txt"), "preserve").expect("draft");
        let refused = prepare_for_task(None, task, repo.path()).await;
        assert_eq!(
            refused.unwrap_err(),
            "hive_worktree_existing_lease_requires_reconciliation"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("draft.txt")).unwrap(),
            "preserve"
        );
    }

    #[tokio::test]
    async fn failed_git_isolation_returns_error_not_primary_workspace() {
        let remote = tempfile::tempdir().expect("bare remote");
        let repo = tempfile::tempdir().expect("repository");
        assert!(git(remote.path(), &["init", "--bare"]).status.success());
        configured_repository(repo.path(), remote.path());
        std::fs::write(repo.path().join(".evohime"), "not a directory").expect("blocked root");
        let before = git(repo.path(), &["rev-parse", "HEAD"]).stdout;
        let result = prepare_for_task(None, "blocked", repo.path()).await;
        assert!(matches!(
            result.unwrap_err().as_str(),
            "hive_worktree_metadata_unavailable" | "hive_worktree_parent_unavailable"
        ));
        assert_eq!(git(repo.path(), &["rev-parse", "HEAD"]).stdout, before);
        assert_eq!(
            std::fs::read_to_string(repo.path().join(".evohime")).unwrap(),
            "not a directory"
        );
    }

    #[tokio::test]
    async fn read_only_worktree_preserves_dirty_base_and_history_marker() {
        let remote = tempfile::tempdir().expect("bare remote");
        let repo = tempfile::tempdir().expect("repository");
        assert!(git(remote.path(), &["init", "--bare"]).status.success());
        configured_repository(repo.path(), remote.path());
        let head = git(repo.path(), &["rev-parse", "HEAD"]).stdout;
        assert!(git(repo.path(), &["update-ref", "REBASE_HEAD", "HEAD"])
            .status
            .success());
        std::fs::write(repo.path().join("README.md"), "owner draft\n").expect("dirty base");
        let missing_remote = repo.path().join("missing-remote");
        assert!(git(
            repo.path(),
            &[
                "remote",
                "set-url",
                "origin",
                &missing_remote.to_string_lossy()
            ]
        )
        .status
        .success());

        assert_eq!(
            prepare_for_task(None, "write-blocked", repo.path())
                .await
                .unwrap_err(),
            "hive_git_sync_operation_in_progress"
        );
        let lease = prepare_for_read_only_task(None, "read-only-survey", repo.path())
            .await
            .expect("read-only committed snapshot");
        assert_eq!(lease.base_commit, String::from_utf8_lossy(&head).trim());
        assert_eq!(
            std::fs::read_to_string(lease.worktree_root.join("README.md")).unwrap(),
            "initial\n"
        );
        cleanup_if_clean(None, &lease, "read-only-survey").await;
        assert!(!lease.worktree_root.exists());
        assert_eq!(git(repo.path(), &["rev-parse", "HEAD"]).stdout, head);
        assert_eq!(git(repo.path(), &["rev-parse", "REBASE_HEAD"]).stdout, head);
        assert_eq!(
            std::fs::read_to_string(repo.path().join("README.md")).unwrap(),
            "owner draft\n"
        );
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

    fn advance_test_remote(remote: &Path) {
        advance_test_remote_with_file(remote, "README.md");
    }

    fn advance_test_remote_with_file(remote: &Path, path: &str) {
        let update = tempfile::tempdir().expect("update checkout");
        assert!(git(
            update.path(),
            &["clone", "--branch", "main", &remote.to_string_lossy(), ".",],
        )
        .status
        .success());
        assert!(
            git(update.path(), &["config", "user.email", "test@example.com"])
                .status
                .success()
        );
        assert!(git(update.path(), &["config", "user.name", "Test"])
            .status
            .success());
        let destination = update.path().join(path);
        std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
        std::fs::write(destination, "new upstream\n").unwrap();
        assert!(git(update.path(), &["add", "--", path]).status.success());
        assert!(git(update.path(), &["commit", "-m", "new upstream"])
            .status
            .success());
        assert!(git(update.path(), &["push", "origin", "main"])
            .status
            .success());
    }

    #[tokio::test]
    async fn synchronize_checkout_blocks_dirty_behind_without_losing_user_files() {
        let remote = tempfile::tempdir().expect("bare remote");
        let repo = tempfile::tempdir().expect("repository");
        assert!(git(remote.path(), &["init", "--bare"]).status.success());
        configured_repository(repo.path(), remote.path());
        advance_test_remote(remote.path());
        let before = git(repo.path(), &["rev-parse", "HEAD"]).stdout;
        std::fs::write(repo.path().join("README.md"), "preserve draft").unwrap();

        assert_eq!(
            prepare_for_task(None, "dirty-behind", repo.path())
                .await
                .unwrap_err(),
            "hive_git_sync_dirty_behind"
        );
        assert_eq!(git(repo.path(), &["rev-parse", "HEAD"]).stdout, before);
        assert_eq!(
            std::fs::read_to_string(repo.path().join("README.md")).unwrap(),
            "preserve draft"
        );
        assert!(!repo.path().join(".evohime/worktrees/hive").exists());
    }

    #[tokio::test]
    async fn next_hive_cycle_fast_forwards_with_disjoint_untracked_publish_files() {
        let remote = tempfile::tempdir().expect("bare remote");
        let repo = tempfile::tempdir().expect("repository");
        assert!(git(remote.path(), &["init", "--bare"]).status.success());
        configured_repository(repo.path(), remote.path());
        advance_test_remote(remote.path());
        std::fs::create_dir(repo.path().join("publish")).unwrap();
        let draft = repo.path().join("publish/artifact.bin");
        std::fs::write(&draft, b"user artifact\0bytes").unwrap();

        let lease = prepare_for_task(None, "published-next-cycle", repo.path())
            .await
            .expect("disjoint untracked artifact must not block new Hive task");
        let upstream = git(repo.path(), &["rev-parse", "origin/main"]).stdout;
        assert_eq!(git(repo.path(), &["rev-parse", "HEAD"]).stdout, upstream);
        assert_eq!(String::from_utf8_lossy(&upstream).trim(), lease.base_commit);
        assert_eq!(std::fs::read(&draft).unwrap(), b"user artifact\0bytes");
        assert!(!lease.worktree_root.join("publish/artifact.bin").exists());
    }

    #[tokio::test]
    async fn fast_forward_blocks_untracked_and_ignored_collisions() {
        for ignored in [false, true] {
            let remote = tempfile::tempdir().expect("bare remote");
            let repo = tempfile::tempdir().expect("repository");
            assert!(git(remote.path(), &["init", "--bare"]).status.success());
            configured_repository(repo.path(), remote.path());
            if ignored {
                let info = repo.path().join(".git/info/exclude");
                std::fs::write(info, "publish/\n").unwrap();
            }
            std::fs::create_dir(repo.path().join("publish")).unwrap();
            let draft = repo.path().join("publish/artifact.bin");
            std::fs::write(&draft, b"preserve").unwrap();
            advance_test_remote_with_file(remote.path(), "publish/artifact.bin");
            let before = git(repo.path(), &["rev-parse", "HEAD"]).stdout;
            assert_eq!(
                prepare_for_task(None, "collision", repo.path())
                    .await
                    .unwrap_err(),
                "hive_git_sync_dirty_behind"
            );
            assert_eq!(git(repo.path(), &["rev-parse", "HEAD"]).stdout, before);
            assert_eq!(std::fs::read(&draft).unwrap(), b"preserve");
            assert!(!repo.path().join(".evohime/worktrees/hive").exists());
        }
    }

    #[test]
    fn fast_forward_path_proof_is_nul_case_and_prefix_aware() {
        let preserved = preserved_paths(b"?? Publish/file.bin\0!! cache/\0").unwrap();
        assert!(incoming_paths_disjoint(
            &preserved,
            b"src/main.rs\0publish/other.bin\0"
        ));
        for incoming in [
            b"publish/FILE.BIN\0".as_slice(),
            b"publish\0".as_slice(),
            b"cache/other\0".as_slice(),
            b"cache\0".as_slice(),
            b"other\0\0".as_slice(),
            b"../other\0".as_slice(),
            b"other".as_slice(),
        ] {
            assert!(!incoming_paths_disjoint(&preserved, incoming));
        }
        assert!(preserved_paths(b" M tracked.txt\0").is_none());
        assert!(preserved_paths(b"?? draft\0?? DRAFT\0").is_none());
        assert!(preserved_paths(b"?? draft").is_none());
        assert!(index_entries_are_visible(b"H tracked.txt\0"));
        assert!(!index_entries_are_visible(b"h tracked.txt\0"));
        assert!(!index_entries_are_visible(b"S tracked.txt\0"));
    }

    #[tokio::test]
    async fn synchronize_checkout_blocks_divergence_without_resetting_local_commit() {
        let remote = tempfile::tempdir().expect("bare remote");
        let repo = tempfile::tempdir().expect("repository");
        assert!(git(remote.path(), &["init", "--bare"]).status.success());
        configured_repository(repo.path(), remote.path());
        advance_test_remote(remote.path());
        std::fs::write(repo.path().join("README.md"), "local commit\n").unwrap();
        assert!(git(repo.path(), &["commit", "-am", "local commit"])
            .status
            .success());
        let before = git(repo.path(), &["rev-parse", "HEAD"]).stdout;

        assert_eq!(
            synchronize_checkout(repo.path()).await.unwrap_err(),
            "hive_git_sync_diverged"
        );
        assert_eq!(git(repo.path(), &["rev-parse", "HEAD"]).stdout, before);
    }

    #[tokio::test]
    async fn synchronize_checkout_refuses_missing_remote_or_deleted_tracked_ref() {
        let remote = tempfile::tempdir().expect("bare remote");
        let repo = tempfile::tempdir().expect("repository");
        assert!(git(remote.path(), &["init", "--bare"]).status.success());
        configured_repository(repo.path(), remote.path());
        let before = git(repo.path(), &["rev-parse", "HEAD"]).stdout;
        let old_tracking = git(repo.path(), &["rev-parse", "origin/main"]).stdout;
        assert!(git(remote.path(), &["update-ref", "-d", "refs/heads/main"])
            .status
            .success());

        assert_eq!(
            synchronize_checkout(repo.path()).await.unwrap_err(),
            "hive_git_sync_fetch_failed"
        );
        assert_eq!(
            git(repo.path(), &["rev-parse", "origin/main"]).stdout,
            old_tracking
        );
        let missing = remote.path().join("missing");
        assert!(git(
            repo.path(),
            &["remote", "set-url", "origin", &missing.to_string_lossy()],
        )
        .status
        .success());
        assert_eq!(
            synchronize_checkout(repo.path()).await.unwrap_err(),
            "hive_git_sync_fetch_failed"
        );
        assert_eq!(git(repo.path(), &["rev-parse", "HEAD"]).stdout, before);
    }

    #[tokio::test]
    async fn synchronize_checkout_uses_configured_remote_name_and_ref() {
        let remote = tempfile::tempdir().expect("bare remote");
        let repo = tempfile::tempdir().expect("repository");
        assert!(git(remote.path(), &["init", "--bare"]).status.success());
        configured_repository(repo.path(), remote.path());
        assert!(
            git(repo.path(), &["remote", "rename", "origin", "company/team"])
                .status
                .success()
        );
        advance_test_remote(remote.path());
        assert!(synchronize_checkout(repo.path()).await.unwrap());
        assert_eq!(
            git(repo.path(), &["rev-parse", "HEAD"]).stdout,
            git(
                repo.path(),
                &["rev-parse", "refs/remotes/company/team/main"]
            )
            .stdout
        );
    }

    #[tokio::test]
    async fn verified_base_is_not_replaced_by_a_moved_local_head() {
        let remote = tempfile::tempdir().expect("bare remote");
        let repo = tempfile::tempdir().expect("repository");
        assert!(git(remote.path(), &["init", "--bare"]).status.success());
        configured_repository(repo.path(), remote.path());
        let verified = synchronized_base_commit(repo.path())
            .await
            .unwrap()
            .unwrap();
        std::fs::write(repo.path().join("README.md"), "new local commit\n").unwrap();
        assert!(git(repo.path(), &["commit", "-am", "local commit"])
            .status
            .success());

        assert!(
            prepare_for_task_in_at(None, "changed", repo.path(), None, Some(&verified))
                .await
                .is_err()
        );
        assert!(!repo.path().join(".evohime/worktrees/hive").exists());
    }

    #[tokio::test]
    async fn synchronize_checkout_distinguishes_local_only_missing_upstream_and_local_tracking() {
        let remote = tempfile::tempdir().expect("bare remote");
        let repo = tempfile::tempdir().expect("repository");
        assert!(git(remote.path(), &["init", "--bare"]).status.success());
        configured_repository(repo.path(), remote.path());
        assert!(git(repo.path(), &["branch", "--unset-upstream"])
            .status
            .success());
        assert_eq!(
            synchronize_checkout(repo.path()).await.unwrap_err(),
            "hive_git_sync_upstream_unavailable"
        );
        assert!(git(repo.path(), &["remote", "remove", "origin"])
            .status
            .success());
        assert!(synchronize_checkout(repo.path()).await.unwrap());
        assert!(git(repo.path(), &["branch", "local-target"])
            .status
            .success());
        assert!(
            git(repo.path(), &["branch", "--set-upstream-to=local-target"])
                .status
                .success()
        );
        assert!(synchronize_checkout(repo.path()).await.unwrap());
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
