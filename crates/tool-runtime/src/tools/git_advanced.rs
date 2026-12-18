use crate::tools::git::run_bounded_git;
use crate::{ToolContext, ToolError, ToolResult};
use evohime_permissions::Permission;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::process::Command;

// ============================================================================
// branch: List, create, switch, or delete branches
// ============================================================================

/// Stable registry identifier for listing branches.
pub const BRANCH_LIST_NAME: &str = "git_branch_list";
/// User-facing description of branch listing.
pub const BRANCH_LIST_DESCRIPTION: &str = "List local and remote git branches";
/// Permission required to list branches.
pub const BRANCH_LIST_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a branch listing.
pub const BRANCH_LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// Stable registry identifier for creating a branch.
pub const BRANCH_CREATE_NAME: &str = "git_branch_create";
/// User-facing description of branch creation.
pub const BRANCH_CREATE_DESCRIPTION: &str = "Create a git branch, optionally from a base reference";
/// Permission required to create a branch.
pub const BRANCH_CREATE_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for creating a branch.
pub const BRANCH_CREATE_TIMEOUT: Duration = Duration::from_secs(10);

/// Stable registry identifier for switching branches.
pub const BRANCH_SWITCH_NAME: &str = "git_branch_switch";
/// User-facing description of branch switching.
pub const BRANCH_SWITCH_DESCRIPTION: &str = "Switch to an existing git branch";
/// Permission required to switch branches.
pub const BRANCH_SWITCH_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for switching branches.
pub const BRANCH_SWITCH_TIMEOUT: Duration = Duration::from_secs(10);

/// Stable registry identifier for deleting a branch.
pub const BRANCH_DELETE_NAME: &str = "git_branch_delete";
/// User-facing description of branch deletion.
pub const BRANCH_DELETE_DESCRIPTION: &str = "Delete a local git branch";
/// Permission required to delete a branch.
pub const BRANCH_DELETE_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for deleting a branch.
pub const BRANCH_DELETE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BranchListInput {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BranchCreateInput {
    name: String,
    #[serde(default)]
    from: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BranchNameInput {
    name: String,
}

/// Lists local and remote branches.
pub async fn branch_list(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let _: BranchListInput = parse_git_input(BRANCH_LIST_NAME, input)?;
    let mut command = Command::new("git");
    command
        .arg("branch")
        .arg("-a")
        .arg("--format=%(refname:short) %(objectname:short)");
    let stdout = run_git_output(ctx, command, BRANCH_LIST_NAME).await?;
    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "branches": stdout.lines().collect::<Vec<_>>()
        }),
    })
}

/// Creates a local branch from the current `HEAD` or an explicit base.
pub async fn branch_create(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: BranchCreateInput = parse_git_input(BRANCH_CREATE_NAME, input)?;
    let mut command = Command::new("git");
    command.arg("branch").arg(&opts.name);
    if let Some(from) = &opts.from {
        command.arg(from);
    }
    run_git_output(ctx, command, BRANCH_CREATE_NAME).await?;
    Ok(ToolResult {
        output: format!("Branch '{}' created", opts.name),
        structured: json!({"branch": opts.name}),
    })
}

/// Switches the working tree to an existing branch.
pub async fn branch_switch(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: BranchNameInput = parse_git_input(BRANCH_SWITCH_NAME, input)?;
    let mut command = Command::new("git");
    command.arg("switch").arg(&opts.name);
    run_git_output(ctx, command, BRANCH_SWITCH_NAME).await?;
    Ok(ToolResult {
        output: format!("Switched to branch '{}'", opts.name),
        structured: json!({"branch": opts.name}),
    })
}

/// Deletes a local branch.
pub async fn branch_delete(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: BranchNameInput = parse_git_input(BRANCH_DELETE_NAME, input)?;
    let mut command = Command::new("git");
    command.args(["branch", "-d"]).arg(&opts.name);
    run_git_output(ctx, command, BRANCH_DELETE_NAME).await?;
    Ok(ToolResult {
        output: format!("Branch '{}' deleted", opts.name),
        structured: json!({"branch": opts.name}),
    })
}

// ============================================================================
// merge: Merge branches
// ============================================================================

/// Stable registry identifier for branch merges.
pub const MERGE_NAME: &str = "git_merge";
/// User-facing description of the merge operation.
pub const MERGE_DESCRIPTION: &str = "Merge a branch into the current branch";
/// Permission required to merge repository branches.
pub const MERGE_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a branch merge.
pub const MERGE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Deserialize)]
struct MergeInput {
    branch: String,
    #[serde(default)]
    strategy: Option<String>, // "recursive" | "resolve" | "ours" | "theirs"
    #[serde(default)]
    no_ff: bool,
}

async fn require_clean_git_worktree(ctx: &ToolContext) -> Result<(), ToolError> {
    let mut command = Command::new("git");
    command
        .current_dir(&ctx.workspace_root)
        .args(["status", "--porcelain"]);
    let output = run_bounded_git(&mut command)
        .await
        .map_err(|error| ToolError::Execution(format!("git status failed: {error}")))?;
    if !output.status.success() || !output.stdout.is_empty() {
        return Err(ToolError::Execution(
            "Git integration requires a clean working tree".into(),
        ));
    }
    Ok(())
}

/// Merges the requested branch into the current branch.
pub async fn merge(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: MergeInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: MERGE_NAME.to_string(),
        message: e.to_string(),
    })?;

    if opts.branch.is_empty() || opts.branch.starts_with('-') {
        return Err(ToolError::InvalidInput {
            tool: MERGE_NAME.to_owned(),
            message: "merge requires a branch or revision, not an option".into(),
        });
    }
    require_clean_git_worktree(ctx).await?;

    let mut cmd = Command::new("git");
    cmd.args(["merge", "--no-edit"]);

    if opts.no_ff {
        cmd.arg("--no-ff");
    }

    if let Some(strategy) = &opts.strategy {
        cmd.arg("-s").arg(strategy);
    }

    cmd.arg(&opts.branch);

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_git(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("git merge failed: {e}")))?;

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ToolError::Execution(format!(
            "git merge failed: {}\n{}",
            stderr, stdout
        )));
    }

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "merge",
            "branch": opts.branch,
            "success": true
        }),
    })
}

// ============================================================================
// reset: Reset commits
// ============================================================================

/// Stable registry identifier for resetting repository state.
pub const RESET_NAME: &str = "git_reset";
/// User-facing description of the reset operation.
pub const RESET_DESCRIPTION: &str = "Reset HEAD to a previous commit (soft/mixed/hard)";
/// Permission required to reset repository state.
pub const RESET_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a repository reset.
pub const RESET_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Deserialize)]
struct ResetInput {
    commit: String,
    #[serde(default = "default_mode")]
    mode: String, // "soft" | "mixed" | "hard"
}

fn default_mode() -> String {
    "mixed".to_string()
}

/// Moves `HEAD` to the selected reference using the requested reset mode.
/// A hard reset discards uncommitted changes and requires explicit authorization.
pub async fn reset(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: ResetInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: RESET_NAME.to_string(),
        message: e.to_string(),
    })?;

    if !matches!(opts.mode.as_str(), "soft" | "mixed" | "hard") {
        return Err(ToolError::InvalidInput {
            tool: RESET_NAME.to_string(),
            message: format!("invalid mode '{}', expected: soft|mixed|hard", opts.mode),
        });
    }

    let mut command = Command::new("git");
    command
        .arg("reset")
        .arg(format!("--{}", opts.mode))
        .arg(&opts.commit)
        .current_dir(&ctx.workspace_root);
    let output = run_bounded_git(&mut command)
        .await
        .map_err(|e| ToolError::Execution(format!("git reset failed: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ToolError::Execution(format!(
            "git reset failed: {}",
            stderr
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "reset",
            "commit": opts.commit,
            "mode": opts.mode
        }),
    })
}

// ============================================================================
// revert: Create a new commit that undoes changes
// ============================================================================

/// Stable registry identifier for reverting a commit.
pub const REVERT_NAME: &str = "git_revert";
/// User-facing description of the revert operation.
pub const REVERT_DESCRIPTION: &str =
    "Create a new commit that undoes changes from a previous commit";
/// Permission required to create a revert commit.
pub const REVERT_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a revert operation.
pub const REVERT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Deserialize)]
struct RevertInput {
    commit: String,
    #[serde(default)]
    message: Option<String>,
}

/// Creates a new commit that reverses the selected commit's changes.
pub async fn revert(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: RevertInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: REVERT_NAME.to_string(),
        message: e.to_string(),
    })?;

    let mut cmd = Command::new("git");
    cmd.arg("revert").arg("--no-edit").arg(&opts.commit);

    if let Some(msg) = opts.message {
        cmd.arg("-m").arg(msg);
    }

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_git(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("git revert failed: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ToolError::Execution(format!(
            "git revert failed: {}",
            stderr
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "revert",
            "commit": opts.commit
        }),
    })
}

// ============================================================================
// cherry-pick: Apply a commit from another branch
// ============================================================================

/// Stable registry identifier for applying another commit.
pub const CHERRY_PICK_NAME: &str = "git_cherry_pick";
/// User-facing description of the cherry-pick operation.
pub const CHERRY_PICK_DESCRIPTION: &str = "Apply a commit from another branch";
/// Permission required to apply a commit to the current branch.
pub const CHERRY_PICK_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a cherry-pick operation.
pub const CHERRY_PICK_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Deserialize)]
struct CherryPickInput {
    commit: String,
}

/// Applies the selected commit to the current branch.
pub async fn cherry_pick(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: CherryPickInput =
        serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
            tool: CHERRY_PICK_NAME.to_string(),
            message: e.to_string(),
        })?;

    if opts.commit.is_empty() || opts.commit.starts_with('-') {
        return Err(ToolError::InvalidInput {
            tool: CHERRY_PICK_NAME.to_owned(),
            message: "cherry-pick requires a revision, not an option".into(),
        });
    }
    require_clean_git_worktree(ctx).await?;

    let mut command = Command::new("git");
    command
        .arg("cherry-pick")
        .arg(&opts.commit)
        .current_dir(&ctx.workspace_root);
    let output = run_bounded_git(&mut command)
        .await
        .map_err(|e| ToolError::Execution(format!("git cherry-pick failed: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ToolError::Execution(format!(
            "git cherry-pick failed: {}",
            stderr
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "cherry_pick",
            "commit": opts.commit
        }),
    })
}

// ============================================================================
// rebase: Rebase current branch onto another
// ============================================================================

/// Stable registry identifier for rebasing the current branch.
pub const REBASE_NAME: &str = "git_rebase";
/// User-facing description of the rebase operation.
pub const REBASE_DESCRIPTION: &str = "Rebase current branch onto another branch";
/// Permission required to rewrite local branch history.
pub const REBASE_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for a rebase operation.
pub const REBASE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Deserialize)]
struct RebaseInput {
    onto: String,
    #[serde(default)]
    interactive: bool,
}

/// Rebases the current branch onto the requested base reference.
pub async fn rebase(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: RebaseInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: REBASE_NAME.to_string(),
        message: e.to_string(),
    })?;

    let mut cmd = Command::new("git");
    cmd.arg("rebase");

    if opts.interactive {
        cmd.arg("-i");
    }

    cmd.arg(&opts.onto);

    cmd.current_dir(&ctx.workspace_root);
    let output = run_bounded_git(&mut cmd)
        .await
        .map_err(|e| ToolError::Execution(format!("git rebase failed: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ToolError::Execution(format!(
            "git rebase failed: {}",
            stderr
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "rebase",
            "onto": opts.onto,
            "interactive": opts.interactive
        }),
    })
}

// ============================================================================
// tag: List, create, or delete tags
// ============================================================================

/// Stable registry identifier for listing tags.
pub const TAG_LIST_NAME: &str = "git_tag_list";
/// User-facing description of tag listing.
pub const TAG_LIST_DESCRIPTION: &str = "List repository tags";
/// Permission required to list tags.
pub const TAG_LIST_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a tag listing.
pub const TAG_LIST_TIMEOUT: Duration = Duration::from_secs(15);

/// Stable registry identifier for creating a tag.
pub const TAG_CREATE_NAME: &str = "git_tag_create";
/// User-facing description of tag creation.
pub const TAG_CREATE_DESCRIPTION: &str = "Create a lightweight or annotated git tag";
/// Permission required to create a tag.
pub const TAG_CREATE_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for creating a tag.
pub const TAG_CREATE_TIMEOUT: Duration = Duration::from_secs(15);

/// Stable registry identifier for deleting a tag.
pub const TAG_DELETE_NAME: &str = "git_tag_delete";
/// User-facing description of tag deletion.
pub const TAG_DELETE_DESCRIPTION: &str = "Delete a local git tag";
/// Permission required to delete a tag.
pub const TAG_DELETE_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for deleting a tag.
pub const TAG_DELETE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TagListInput {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TagCreateInput {
    name: String,
    #[serde(default)]
    commit: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

/// Lists local repository tags.
pub async fn tag_list(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let _: TagListInput = parse_git_input(TAG_LIST_NAME, input)?;
    let mut command = Command::new("git");
    command.args(["tag", "--list"]);
    let stdout = run_git_output(ctx, command, TAG_LIST_NAME).await?;
    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "tags": stdout.lines().collect::<Vec<_>>()
        }),
    })
}

/// Creates a lightweight or annotated local tag.
pub async fn tag_create(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: TagCreateInput = parse_git_input(TAG_CREATE_NAME, input)?;
    let mut command = Command::new("git");
    command.arg("tag");
    if let Some(message) = &opts.message {
        command.args(["-a", &opts.name, "-m", message]);
    } else {
        command.arg(&opts.name);
    }
    if let Some(commit) = &opts.commit {
        command.arg(commit);
    }
    run_git_output(ctx, command, TAG_CREATE_NAME).await?;
    Ok(ToolResult {
        output: format!("Tag '{}' created", opts.name),
        structured: json!({"tag": opts.name}),
    })
}

/// Deletes a local tag.
pub async fn tag_delete(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: TagNameInput = parse_git_input(TAG_DELETE_NAME, input)?;
    let mut command = Command::new("git");
    command.args(["tag", "-d"]).arg(&opts.name);
    let stdout = run_git_output(ctx, command, TAG_DELETE_NAME).await?;
    Ok(ToolResult {
        output: stdout,
        structured: json!({"tag": opts.name}),
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TagNameInput {
    name: String,
}

// ============================================================================
// stash: List, save, restore, or drop stashes
// ============================================================================

/// Stable registry identifier for listing stashes.
pub const STASH_LIST_NAME: &str = "git_stash_list";
/// User-facing description of stash listing.
pub const STASH_LIST_DESCRIPTION: &str = "List repository stashes";
/// Permission required to list stashes.
pub const STASH_LIST_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a stash listing.
pub const STASH_LIST_TIMEOUT: Duration = Duration::from_secs(20);

/// Stable registry identifier for saving a stash.
pub const STASH_PUSH_NAME: &str = "git_stash_push";
/// User-facing description of saving a stash.
pub const STASH_PUSH_DESCRIPTION: &str = "Save working tree changes to a new stash";
/// Permission required to save a stash.
pub const STASH_PUSH_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for saving a stash.
pub const STASH_PUSH_TIMEOUT: Duration = Duration::from_secs(20);

/// Stable registry identifier for applying and removing a stash.
pub const STASH_POP_NAME: &str = "git_stash_pop";
/// User-facing description of applying and removing a stash.
pub const STASH_POP_DESCRIPTION: &str = "Apply a stash and remove it from the stash list";
/// Permission required to pop a stash.
pub const STASH_POP_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for popping a stash.
pub const STASH_POP_TIMEOUT: Duration = Duration::from_secs(20);

/// Stable registry identifier for applying a stash without removing it.
pub const STASH_APPLY_NAME: &str = "git_stash_apply";
/// User-facing description of applying a stash.
pub const STASH_APPLY_DESCRIPTION: &str = "Apply a stash, keeping it in the stash list";
/// Permission required to apply a stash.
pub const STASH_APPLY_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for applying a stash.
pub const STASH_APPLY_TIMEOUT: Duration = Duration::from_secs(20);

/// Stable registry identifier for dropping a stash.
pub const STASH_DROP_NAME: &str = "git_stash_drop";
/// User-facing description of dropping a stash.
pub const STASH_DROP_DESCRIPTION: &str = "Drop a stash without applying it";
/// Permission required to drop a stash.
pub const STASH_DROP_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for dropping a stash.
pub const STASH_DROP_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StashListInput {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StashPushInput {
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    include_untracked: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StashIndexInput {
    #[serde(default)]
    index: Option<String>,
}

/// Lists repository stashes.
pub async fn stash_list(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let _: StashListInput = parse_git_input(STASH_LIST_NAME, input)?;
    let mut command = Command::new("git");
    command.args(["stash", "list"]);
    let stdout = run_git_output(ctx, command, STASH_LIST_NAME).await?;
    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "stashes": stdout.lines().collect::<Vec<_>>()
        }),
    })
}

/// Saves current working tree changes to a new stash.
pub async fn stash_push(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: StashPushInput = parse_git_input(STASH_PUSH_NAME, input)?;
    let mut command = Command::new("git");
    command.args(["stash", "push"]);
    if opts.include_untracked {
        command.arg("--include-untracked");
    }
    if let Some(message) = &opts.message {
        command.args(["-m", message]);
    }
    let stdout = run_git_output(ctx, command, STASH_PUSH_NAME).await?;
    Ok(ToolResult {
        output: stdout,
        structured: json!({"include_untracked": opts.include_untracked}),
    })
}

/// Applies a stash and removes it from the stash list.
pub async fn stash_pop(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    stash_index_action(ctx, input, STASH_POP_NAME, "pop").await
}

/// Applies a stash while keeping it in the stash list.
pub async fn stash_apply(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    stash_index_action(ctx, input, STASH_APPLY_NAME, "apply").await
}

/// Drops a stash without applying it.
pub async fn stash_drop(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    stash_index_action(ctx, input, STASH_DROP_NAME, "drop").await
}

async fn stash_index_action(
    ctx: &ToolContext,
    input: Value,
    tool: &str,
    action: &str,
) -> Result<ToolResult, ToolError> {
    let opts: StashIndexInput = parse_git_input(tool, input)?;
    let mut command = Command::new("git");
    command.args(["stash", action]);
    if let Some(index) = &opts.index {
        command.arg(index);
    }
    let stdout = run_git_output(ctx, command, tool).await?;
    Ok(ToolResult {
        output: stdout,
        structured: json!({"index": opts.index}),
    })
}

// ============================================================================
// remote: List, add, or remove remotes
// ============================================================================

/// Stable registry identifier for listing remotes.
pub const REMOTE_LIST_NAME: &str = "git_remote_list";
/// User-facing description of remote listing.
pub const REMOTE_LIST_DESCRIPTION: &str = "List configured git remotes and their URLs";
/// Permission required to list remotes.
pub const REMOTE_LIST_PERMISSIONS: &[Permission] = &[Permission::GitRead];
/// Maximum runtime for a remote listing.
pub const REMOTE_LIST_TIMEOUT: Duration = Duration::from_secs(15);

/// Stable registry identifier for adding a remote.
pub const REMOTE_ADD_NAME: &str = "git_remote_add";
/// User-facing description of adding a remote.
pub const REMOTE_ADD_DESCRIPTION: &str = "Add a named git remote with its URL";
/// Permission required to add a remote.
pub const REMOTE_ADD_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for adding a remote.
pub const REMOTE_ADD_TIMEOUT: Duration = Duration::from_secs(15);

/// Stable registry identifier for removing a remote.
pub const REMOTE_REMOVE_NAME: &str = "git_remote_remove";
/// User-facing description of removing a remote.
pub const REMOTE_REMOVE_DESCRIPTION: &str = "Remove a configured git remote";
/// Permission required to remove a remote.
pub const REMOTE_REMOVE_PERMISSIONS: &[Permission] = &[Permission::GitWrite];
/// Maximum runtime for removing a remote.
pub const REMOTE_REMOVE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteListInput {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteAddInput {
    name: String,
    url: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoteNameInput {
    name: String,
}

/// Lists configured remotes with their fetch and push URLs.
pub async fn remote_list(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let _: RemoteListInput = parse_git_input(REMOTE_LIST_NAME, input)?;
    let mut command = Command::new("git");
    command.args(["remote", "-v"]);
    let stdout = run_git_output(ctx, command, REMOTE_LIST_NAME).await?;
    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "remotes": stdout.lines().collect::<Vec<_>>()
        }),
    })
}

/// Adds a named remote.
pub async fn remote_add(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: RemoteAddInput = parse_git_input(REMOTE_ADD_NAME, input)?;
    let mut command = Command::new("git");
    command
        .args(["remote", "add"])
        .arg(&opts.name)
        .arg(&opts.url);
    let stdout = run_git_output(ctx, command, REMOTE_ADD_NAME).await?;
    Ok(ToolResult {
        output: stdout,
        structured: json!({"remote": opts.name, "url": opts.url}),
    })
}

/// Removes a configured remote.
pub async fn remote_remove(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: RemoteNameInput = parse_git_input(REMOTE_REMOVE_NAME, input)?;
    let mut command = Command::new("git");
    command.args(["remote", "remove"]).arg(&opts.name);
    let stdout = run_git_output(ctx, command, REMOTE_REMOVE_NAME).await?;
    Ok(ToolResult {
        output: stdout,
        structured: json!({"remote": opts.name}),
    })
}

fn parse_git_input<T>(tool: &str, input: Value) -> Result<T, ToolError>
where
    T: for<'de> Deserialize<'de>,
{
    serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
        tool: tool.to_string(),
        message: error.to_string(),
    })
}

async fn run_git_output(
    ctx: &ToolContext,
    mut command: Command,
    tool: &str,
) -> Result<String, ToolError> {
    command.current_dir(&ctx.workspace_root);
    let output = run_bounded_git(&mut command)
        .await
        .map_err(|e| ToolError::Execution(format!("{tool} failed: {e}")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if !output.status.success() {
        return Err(ToolError::Execution(format!(
            "{tool} failed: {stderr}{stdout}"
        )));
    }
    Ok(stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs as std_fs;
    use tempfile::tempdir;
    use uuid::Uuid;

    #[tokio::test]
    async fn branch_list_works() {
        let dir = tempdir().expect("tempdir");
        Command::new("git")
            .arg("init")
            .current_dir(&dir)
            .output()
            .await
            .expect("git init");
        std_fs::write(dir.path().join("seed.txt"), "seed").expect("seed");
        Command::new("git")
            .args(["add", "seed.txt"])
            .current_dir(&dir)
            .output()
            .await
            .expect("git add");
        Command::new("git")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-m",
                "seed",
            ])
            .current_dir(&dir)
            .output()
            .await
            .expect("git commit");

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

        let result = branch_list(&ctx, json!({})).await.expect("branch list");

        assert!(result.output.contains("main") || result.output.contains("master"));
    }
}
