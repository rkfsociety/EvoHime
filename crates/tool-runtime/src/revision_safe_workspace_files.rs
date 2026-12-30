//! Shared revision-safe file boundary for all mediated filesystem tools.

use crate::{ToolContext, ToolError};
use evohime_permissions::Permission;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::fs;
use tokio::io::AsyncReadExt;

/// Maximum size accepted for full-content mediated file operations in bytes.
pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum size accepted by the line-window reader, which returns only a small preview.
pub const MAX_PREVIEW_FILE_BYTES: usize = 64 * 1024 * 1024;

/// Logical storage namespace for a mediated workspace file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Namespace {
    /// Immutable user-provided files under `.evohime/uploads`.
    Uploads,
    /// Files under the task workspace root.
    Workspace,
    /// Generated files under `.evohime/outputs`.
    Outputs,
    /// Task-scoped temporary files under `.evohime/scratch`.
    Scratch,
}

impl Namespace {
    /// Returns the stable lowercase namespace name used in logical paths.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Uploads => "uploads",
            Self::Workspace => "workspace",
            Self::Outputs => "outputs",
            Self::Scratch => "scratch",
        }
    }
    fn root(self, workspace: &Path, task_id: uuid::Uuid) -> PathBuf {
        match self {
            Self::Workspace => workspace.to_path_buf(),
            Self::Uploads => workspace.join(".evohime").join("uploads"),
            Self::Outputs => workspace.join(".evohime").join("outputs"),
            Self::Scratch => workspace
                .join(".evohime")
                .join("scratch")
                .join(task_id.to_string()),
        }
    }
}

/// Content identity and revision metadata returned by a mediated file operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    /// Namespace that owns this file.
    pub namespace: Namespace,
    /// Namespace-relative path with normalized separators.
    pub path: String,
    /// SHA-256 digest of the file contents.
    pub content_hash: String,
    /// Stable 64-bit prefix derived from the content hash.
    pub revision: u64,
    /// File size in bytes.
    pub bytes: usize,
}

/// Path, revision, size, and I/O errors from mediated file operations.
#[derive(Debug, thiserror::Error)]
pub enum RevisionError {
    /// The logical path is empty, absolute, or otherwise malformed.
    #[error("invalid revision-safe workspace path")]
    InvalidPath,
    /// The path traverses outside its namespace or resolves through a symlink.
    #[error("revision-safe workspace path escapes its namespace")]
    Escape,
    /// The file exceeds the bounded limit for the requested operation.
    #[error("file exceeds the bounded size limit")]
    TooLarge,
    /// The expected and observed content digests differ.
    #[error("stale file revision: expected {expected}, observed {observed}")]
    Stale {
        /// Digest supplied by the caller.
        expected: String,
        /// Digest currently observed on disk.
        observed: String,
    },
    /// An existing file write omitted its expected content digest.
    #[error("file revision precondition is required for an existing file")]
    MissingPrecondition,
    /// Upload namespace files cannot be modified after creation.
    #[error("uploads are immutable")]
    Immutable,
    /// The path names a directory, not a readable text file.
    #[error("path is a directory, not a file; use list_dir for directory contents")]
    NotAFile,
    /// The underlying filesystem operation failed.
    #[error("file operation failed: {0}")]
    Io(#[from] std::io::Error),
}

/// Parses an optional namespace prefix and returns its normalized relative path.
pub fn parse_logical_path(value: &str) -> Result<(Namespace, String), RevisionError> {
    if value.is_empty() || value.contains('\0') || Path::new(value).is_absolute() {
        return Err(RevisionError::InvalidPath);
    }
    let value = value.replace('\\', "/");
    let mut parts = value.splitn(2, '/');
    let first = parts.next().unwrap_or_default();
    let Some(rest) = parts.next() else {
        return Ok((Namespace::Workspace, value));
    };
    let namespace = match first {
        "uploads" => Namespace::Uploads,
        "workspace" => Namespace::Workspace,
        "outputs" => Namespace::Outputs,
        "scratch" => Namespace::Scratch,
        _ => return Ok((Namespace::Workspace, value)),
    };
    if rest.is_empty() {
        return Err(RevisionError::InvalidPath);
    }
    Ok((namespace, rest.to_owned()))
}

fn resolve(
    ctx: &ToolContext,
    logical: &str,
    write: bool,
) -> Result<(Namespace, String, PathBuf), RevisionError> {
    let (namespace, relative) = parse_logical_path(logical)?;
    let relative_path = Path::new(&relative);
    if relative_path.components().any(|c| {
        matches!(
            c,
            std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_)
        )
    }) {
        return Err(RevisionError::Escape);
    }
    let root = namespace.root(&ctx.workspace_root, ctx.task_id);
    if write {
        std::fs::create_dir_all(&root).map_err(RevisionError::Io)?;
    }
    if relative_path
        .components()
        .all(|c| matches!(c, std::path::Component::CurDir))
    {
        if !write {
            reject_symlink(&root)?;
        }
        let canonical_root = root.canonicalize()?;
        return Ok((namespace, ".".to_owned(), canonical_root));
    }
    let candidate = root.join(relative_path);
    let parent = candidate.parent().ok_or(RevisionError::InvalidPath)?;
    let existing_parent = if write {
        let mut current = parent;
        while !current.exists() {
            current = current.parent().ok_or(RevisionError::Escape)?;
        }
        current
    } else {
        parent
    };
    let canonical_parent = existing_parent.canonicalize()?;
    let canonical_root = root.canonicalize().unwrap_or(root.clone());
    if !canonical_parent.starts_with(&canonical_root) {
        return Err(RevisionError::Escape);
    }
    if !write {
        reject_symlink(&candidate)?;
    }
    let resolved = if write {
        let suffix = parent
            .strip_prefix(existing_parent)
            .map_err(|_| RevisionError::Escape)?;
        canonical_parent
            .join(suffix)
            .join(candidate.file_name().ok_or(RevisionError::InvalidPath)?)
    } else {
        candidate.canonicalize()?
    };
    if !resolved.starts_with(&canonical_root) {
        return Err(RevisionError::Escape);
    }
    Ok((namespace, relative.to_owned(), resolved))
}

/// Resolves a logical path and rejects traversal or namespace escapes.
pub fn resolve_logical(
    ctx: &ToolContext,
    logical: &str,
    write: bool,
) -> Result<(Namespace, String, PathBuf), RevisionError> {
    resolve(ctx, logical, write)
}

/// Validates an owner-attested primary-root write/edit target without creating
/// directories or following symbolic links. Owner source-write policy never
/// covers upload/output/scratch namespaces, metadata roots, or the workspace
/// root itself.
pub fn validate_owner_source_write_target(
    ctx: &ToolContext,
    logical: &str,
) -> Result<(Namespace, String, PathBuf), RevisionError> {
    let (namespace, relative) = parse_logical_path(logical)?;
    if namespace != Namespace::Workspace {
        return Err(RevisionError::Escape);
    }
    let relative_path = Path::new(&relative);
    let components = relative_path.components().collect::<Vec<_>>();
    if components.is_empty()
        || components.iter().any(|component| match component {
            std::path::Component::Normal(part) => {
                let name = part.to_string_lossy();
                let normalized = name.trim_end_matches([' ', '.']);
                name.contains(':')
                    || normalized.is_empty()
                    || normalized.eq_ignore_ascii_case(".git")
                    || normalized.eq_ignore_ascii_case(".evohime")
            }
            _ => true,
        })
    {
        return Err(RevisionError::Escape);
    }
    let root = ctx
        .workspace_root
        .canonicalize()
        .map_err(RevisionError::Io)?;
    let mut checked = root.clone();
    let mut missing = false;
    for (index, component) in components.iter().enumerate() {
        let std::path::Component::Normal(part) = component else {
            return Err(RevisionError::Escape);
        };
        checked.push(part);
        if missing {
            continue;
        }
        match std::fs::symlink_metadata(&checked) {
            Ok(metadata) => {
                if is_symlink_or_reparse_point(&metadata) {
                    return Err(RevisionError::Escape);
                }
                let canonical = checked.canonicalize()?;
                if !canonical.starts_with(&root)
                    || canonical.components().any(is_protected_component)
                {
                    return Err(RevisionError::Escape);
                }
                if index + 1 == components.len() && metadata.is_dir() {
                    return Err(RevisionError::Escape);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => missing = true,
            Err(error) => return Err(RevisionError::Io(error)),
        }
    }
    Ok((namespace, relative, checked))
}

fn is_protected_component(component: std::path::Component<'_>) -> bool {
    let std::path::Component::Normal(name) = component else {
        return false;
    };
    let name = name.to_string_lossy();
    let normalized = name.trim_end_matches([' ', '.']);
    normalized.eq_ignore_ascii_case(".git") || normalized.eq_ignore_ascii_case(".evohime")
}

#[cfg(windows)]
fn is_symlink_or_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_symlink_or_reparse_point(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

pub(crate) fn reject_symlink(path: &Path) -> Result<(), RevisionError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(RevisionError::Escape),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(RevisionError::Io(error)),
    }
}

fn make_ref(namespace: Namespace, path: String, bytes: &[u8]) -> FileRef {
    let digest = Sha256::digest(bytes);
    let mut revision_bytes = [0_u8; 8];
    revision_bytes.copy_from_slice(&digest[..8]);
    FileRef {
        namespace,
        path,
        content_hash: hex::encode(digest),
        revision: u64::from_be_bytes(revision_bytes),
        bytes: bytes.len(),
    }
}

/// Reads a bounded UTF-8 file and returns its digest and revision metadata.
pub async fn read(ctx: &ToolContext, logical: &str) -> Result<(FileRef, String), RevisionError> {
    let (namespace, path, resolved) = resolve(ctx, logical, false)?;
    if resolved.is_dir() {
        return Err(RevisionError::NotAFile);
    }
    let bytes = read_bounded(&resolved).await?;
    let file_ref = make_ref(namespace, path, &bytes);
    let text = String::from_utf8(bytes).map_err(|_| RevisionError::InvalidPath)?;
    Ok((file_ref, text))
}

/// Reads a UTF-8 file for a bounded line-window preview.
///
/// This allows the `read` tool to inspect larger generated source files while
/// keeping the amount buffered in memory bounded. Full-content operations
/// continue to use [`read`] and its smaller [`MAX_FILE_BYTES`] limit.
pub async fn read_preview(
    ctx: &ToolContext,
    logical: &str,
) -> Result<(FileRef, String), RevisionError> {
    let (namespace, path, resolved) = resolve(ctx, logical, false)?;
    if resolved.is_dir() {
        return Err(RevisionError::NotAFile);
    }
    let bytes = read_bounded_with_limit(&resolved, MAX_PREVIEW_FILE_BYTES).await?;
    let file_ref = make_ref(namespace, path, &bytes);
    let text = String::from_utf8(bytes).map_err(|_| RevisionError::InvalidPath)?;
    Ok((file_ref, text))
}

/// Writes bounded content; replacing an existing file requires its current digest.
pub async fn write(
    ctx: &ToolContext,
    logical: &str,
    content: &[u8],
    expected_hash: Option<&str>,
) -> Result<FileRef, RevisionError> {
    if content.len() > MAX_FILE_BYTES {
        return Err(RevisionError::TooLarge);
    }
    let (namespace, path, resolved) = resolve(ctx, logical, true)?;
    reject_symlink(&resolved)?;
    if fs::try_exists(&resolved).await? {
        if namespace == Namespace::Uploads {
            return Err(RevisionError::Immutable);
        }
        let current = read_bounded(&resolved).await?;
        let observed = hex::encode(Sha256::digest(&current));
        let expected = expected_hash.ok_or(RevisionError::MissingPrecondition)?;
        if expected != observed {
            return Err(RevisionError::Stale {
                expected: expected.into(),
                observed,
            });
        }
    }
    if let Some(parent) = resolved.parent() {
        fs::create_dir_all(parent).await?;
    }
    fs::write(resolved, content).await?;
    Ok(make_ref(namespace, path, content))
}

/// Confirms that a file still has the digest previously observed by the caller.
pub async fn assert_precondition(
    ctx: &ToolContext,
    logical: &str,
    expected_hash: &str,
) -> Result<(), RevisionError> {
    let (file_ref, _) = read(ctx, logical).await?;
    if file_ref.content_hash != expected_hash {
        return Err(RevisionError::Stale {
            expected: expected_hash.into(),
            observed: file_ref.content_hash,
        });
    }
    Ok(())
}

/// Deletes a file after its digest is checked or a directory when `recursive` is true.
pub async fn delete(
    ctx: &ToolContext,
    logical: &str,
    expected_hash: Option<&str>,
    recursive: bool,
) -> Result<(Namespace, String, bool), RevisionError> {
    let (namespace, path, resolved) = resolve(ctx, logical, false)?;
    let metadata = fs::metadata(&resolved).await?;
    let is_dir = metadata.is_dir();
    if is_dir {
        if !recursive {
            return Err(RevisionError::InvalidPath);
        }
        fs::remove_dir_all(&resolved).await?;
    } else {
        let current = read_bounded(&resolved).await?;
        let observed = hex::encode(Sha256::digest(&current));
        let expected = expected_hash.ok_or(RevisionError::MissingPrecondition)?;
        if expected != observed {
            return Err(RevisionError::Stale {
                expected: expected.into(),
                observed,
            });
        }
        fs::remove_file(&resolved).await?;
    }
    Ok((namespace, path, is_dir))
}

/// Moves a file or directory between logical namespaces after revision checking.
pub async fn move_file(
    ctx: &ToolContext,
    from: &str,
    to: &str,
    expected_hash: Option<&str>,
) -> Result<(Namespace, String, Namespace, String), RevisionError> {
    let (source_namespace, source_path, source) = resolve(ctx, from, false)?;
    let (destination_namespace, destination_path, destination) = resolve(ctx, to, true)?;
    if source.is_file() {
        let current = read_bounded(&source).await?;
        let observed = hex::encode(Sha256::digest(&current));
        let expected = expected_hash.ok_or(RevisionError::MissingPrecondition)?;
        if expected != observed {
            return Err(RevisionError::Stale {
                expected: expected.into(),
                observed,
            });
        }
    }
    if fs::try_exists(&destination).await? {
        return Err(RevisionError::InvalidPath);
    }
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).await?;
    }
    fs::rename(source, destination).await?;
    Ok((
        source_namespace,
        source_path,
        destination_namespace,
        destination_path,
    ))
}

async fn read_bounded(path: &Path) -> Result<Vec<u8>, RevisionError> {
    read_bounded_with_limit(path, MAX_FILE_BYTES).await
}

async fn read_bounded_with_limit(path: &Path, max_bytes: usize) -> Result<Vec<u8>, RevisionError> {
    if fs::metadata(path).await?.len() > max_bytes as u64 {
        return Err(RevisionError::TooLarge);
    }
    let mut file = fs::File::open(path).await?;
    let mut bytes = Vec::with_capacity(max_bytes.min(16 * 1024));
    let mut chunk = [0_u8; 16 * 1024];
    loop {
        let read = file.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        if bytes.len() > max_bytes.saturating_sub(read) {
            return Err(RevisionError::TooLarge);
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
    Ok(bytes)
}

/// Maps a revision-boundary error to the public tool error contract.
pub fn permission(error: RevisionError, tool: &str, permission: Permission) -> ToolError {
    match error {
        RevisionError::Escape => ToolError::WorkspaceBoundaryDenied(permission),
        RevisionError::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            ToolError::InsufficientRights(format!("{tool}: {e}"))
        }
        RevisionError::Io(e) if e.kind() == std::io::ErrorKind::NotFound => ToolError::NotFound {
            tool: tool.into(),
            path: String::new(),
            hint: String::new(),
        },
        other => ToolError::Execution(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn context(root: &Path) -> ToolContext {
        ToolContext {
            workspace_root: root.to_path_buf(),
            task_id: uuid::Uuid::new_v4(),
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

    #[test]
    fn owner_write_target_is_primary_root_only_and_has_no_validation_side_effects() {
        let root = tempdir().expect("workspace root");
        let context = context(root.path());
        let (namespace, relative, target) =
            validate_owner_source_write_target(&context, "src/new.rs").expect("safe target");
        assert_eq!(namespace, Namespace::Workspace);
        assert_eq!(relative, "src/new.rs");
        assert_eq!(
            target,
            root.path().canonicalize().unwrap().join("src/new.rs")
        );
        assert!(!root.path().join("src").exists());
        for path in [
            ".",
            ".git/config",
            ".GIT/config",
            ".git./config",
            ".evohime. /settings.json",
            ".evohime/settings.json",
            "notes.txt:stream",
            "outputs/generated.rs",
            "scratch/temp.rs",
            "uploads/input.txt",
            "../outside.rs",
            "src/../.git/config",
        ] {
            assert!(
                validate_owner_source_write_target(&context, path).is_err(),
                "{path}"
            );
        }
        std::fs::create_dir(root.path().join(".git")).unwrap();
        std::fs::write(root.path().join(".git/config"), "protected").unwrap();
        let link = root.path().join("linked");
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.path().join(".git"), &link).expect("link created");
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(root.path().join(".git"), &link).expect("link created");
        assert!(validate_owner_source_write_target(&context, "linked/outside.rs").is_err());
        let outside_link = root.path().join("outside-link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(std::env::temp_dir(), &outside_link)
            .expect("outside link created");
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(std::env::temp_dir(), &outside_link)
            .expect("outside link created");
        assert!(validate_owner_source_write_target(&context, "outside-link/outside.rs").is_err());
    }

    #[tokio::test]
    async fn namespaces_refs_and_stale_write_are_enforced() {
        let dir = tempdir().unwrap();
        let ctx = context(dir.path());
        let created = write(&ctx, "workspace/a.txt", b"one", None).await.unwrap();
        assert_eq!(created.namespace, Namespace::Workspace);
        assert_eq!(created.bytes, 3);
        let error = write(&ctx, "workspace/a.txt", b"two", Some("wrong"))
            .await
            .unwrap_err();
        assert!(matches!(error, RevisionError::Stale { .. }));
        let updated = write(&ctx, "workspace/a.txt", b"two", Some(&created.content_hash))
            .await
            .unwrap();
        assert_ne!(created.content_hash, updated.content_hash);
    }

    #[tokio::test]
    async fn uploads_are_immutable_and_scratch_is_task_scoped() {
        let dir = tempdir().unwrap();
        let ctx = context(dir.path());
        let first = write(&ctx, "uploads/input.txt", b"input", None)
            .await
            .unwrap();
        assert!(matches!(
            write(
                &ctx,
                "uploads/input.txt",
                b"changed",
                Some(&first.content_hash)
            )
            .await,
            Err(RevisionError::Immutable)
        ));
        let scratch = write(&ctx, "scratch/temp.txt", b"tmp", None).await.unwrap();
        assert_eq!(scratch.namespace, Namespace::Scratch);
        assert!(scratch.path.starts_with("temp.txt"));
        assert!(fs::metadata(dir.path().join(".evohime/scratch")).is_ok());
    }

    #[tokio::test]
    async fn traversal_and_absolute_paths_are_rejected() {
        let dir = tempdir().unwrap();
        let ctx = context(dir.path());
        assert!(matches!(
            read(&ctx, "workspace/../secret.txt").await,
            Err(RevisionError::Escape)
        ));
        assert!(matches!(
            read(&ctx, &dir.path().join("secret.txt").display().to_string()).await,
            Err(RevisionError::InvalidPath)
        ));
    }

    #[tokio::test]
    async fn read_rejects_oversized_file_before_buffering_it() {
        let dir = tempdir().unwrap();
        let ctx = context(dir.path());
        std::fs::write(dir.path().join("large.bin"), vec![b'x'; MAX_FILE_BYTES + 1]).unwrap();

        assert!(matches!(
            read(&ctx, "workspace/large.bin").await,
            Err(RevisionError::TooLarge)
        ));
    }

    #[tokio::test]
    async fn read_preview_accepts_files_above_full_read_limit() {
        let dir = tempdir().unwrap();
        let ctx = context(dir.path());
        let content = format!("{}tail", "x\n".repeat(MAX_FILE_BYTES / 2 + 1));
        std::fs::write(dir.path().join("large.txt"), &content).unwrap();

        let (file_ref, read_content) = read_preview(&ctx, "workspace/large.txt")
            .await
            .expect("line preview reader accepts generated source larger than the full-read bound");

        assert!(file_ref.bytes > MAX_FILE_BYTES);
        assert_eq!(read_content, content);
        assert!(matches!(
            read(&ctx, "workspace/large.txt").await,
            Err(RevisionError::TooLarge)
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn write_rejects_final_symlink_even_when_target_is_outside_workspace() {
        let workspace = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let target = outside.path().join("target.txt");
        std::fs::write(&target, b"original").unwrap();
        std::os::unix::fs::symlink(&target, workspace.path().join("link.txt")).unwrap();
        let ctx = context(workspace.path());

        assert!(matches!(
            write(&ctx, "workspace/link.txt", b"changed", None).await,
            Err(RevisionError::Escape)
        ));
        assert_eq!(std::fs::read(&target).unwrap(), b"original");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn read_rejects_final_symlink_inside_workspace() {
        let workspace = tempdir().unwrap();
        let target = workspace.path().join("target.txt");
        std::fs::write(&target, b"content").unwrap();
        std::os::unix::fs::symlink(&target, workspace.path().join("link.txt")).unwrap();
        let ctx = context(workspace.path());

        assert!(matches!(
            read(&ctx, "workspace/link.txt").await,
            Err(RevisionError::Escape)
        ));
        assert_eq!(std::fs::read(&target).unwrap(), b"content");
    }

    #[test]
    fn resolve_logical_accepts_current_dir_as_namespace_root() {
        let dir = tempdir().unwrap();
        let ctx = context(dir.path());
        let expected_root = dir.path().canonicalize().unwrap();

        for dot in [".", "./", "workspace/."] {
            let (ns, rel, resolved) = resolve_logical(&ctx, dot, false).expect(dot);
            assert_eq!(ns, Namespace::Workspace);
            assert_eq!(rel, ".");
            assert_eq!(resolved, expected_root);
        }
    }
}
