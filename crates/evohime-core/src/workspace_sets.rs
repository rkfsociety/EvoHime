//! Core-owned multi-root workspace set contract.
//!
//! A set is a collection of independently authorized roots.  This module only
//! validates and canonicalizes the logical contract; runtime effects belong to
//! later workspace-set stages.

use evohime_tool_runtime::WorkspaceSandbox;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, Instant};
use std::{fs, path::PathBuf};

pub const SCHEMA_VERSION: u32 = 1;
pub const MAX_ROOTS: usize = 8;
pub const MAX_ID_BYTES: usize = 128;
pub const MAX_PATH_HINT_BYTES: usize = 260;
pub const MAX_DEFINITION_BYTES: usize = 64 * 1024;
pub const MAX_BINDING_SNAPSHOT_BYTES: usize = 256 * 1024;
pub const MAX_GRANTS_PER_ROOT: usize = 32;
pub const MAX_SEARCH_MATCHES_PER_ROOT: usize = 1024;
pub const MAX_EVIDENCE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RootKind {
    GitRepository,
    OtherVcsRepository,
    PlainFolder,
    GeneratedOutputRoot,
    ReadOnlyReferenceRoot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantMode {
    NotGranted,
    ReadOnly,
    ReadWrite,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootGrant {
    pub capability: String,
    pub mode: GrantMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootVcsState {
    pub repository_id: String,
    pub head_commit: String,
    pub branch: Option<String>,
    pub dirty_state_hash: Option<String>,
    pub working_tree_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceRootBinding {
    pub root_id: String,
    pub alias: String,
    pub canonical_path: String,
    pub kind: RootKind,
    pub vcs: Option<RootVcsState>,
    pub grants: Vec<RootGrant>,
    pub execution_policy_ref: Option<String>,
    pub sensitivity_policy_ref: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSet {
    pub schema_version: u32,
    pub id: String,
    pub version: u64,
    pub name: String,
    pub roots: Vec<WorkspaceRootBinding>,
    pub default_root_id: Option<String>,
    pub shared_instruction_policy: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub content_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSetsPolicy {
    pub schema_version: u32,
    pub max_roots: usize,
    pub max_grants_per_root: usize,
    pub max_definition_bytes: usize,
    pub max_binding_snapshot_bytes: usize,
    pub max_search_matches_per_root: usize,
    pub max_evidence_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceResourceRef {
    pub workspace_set_id: String,
    pub root_id: String,
    pub logical_path: String,
    pub revision: u64,
    pub content_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchScope {
    pub root_ids: Vec<String>,
    pub query: String,
    pub path_patterns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchMatch {
    pub resource: WorkspaceResourceRef,
    pub match_kind: String,
}

pub fn default_policy() -> WorkspaceSetsPolicy {
    WorkspaceSetsPolicy {
        schema_version: SCHEMA_VERSION,
        max_roots: MAX_ROOTS,
        max_grants_per_root: MAX_GRANTS_PER_ROOT,
        max_definition_bytes: MAX_DEFINITION_BYTES,
        max_binding_snapshot_bytes: MAX_BINDING_SNAPSHOT_BYTES,
        max_search_matches_per_root: MAX_SEARCH_MATCHES_PER_ROOT,
        max_evidence_bytes: MAX_EVIDENCE_BYTES,
    }
}

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum WorkspaceSetError {
    #[error("unsupported workspace set schema version {0}")]
    UnsupportedVersion(u32),
    #[error("workspace set id or alias is invalid")]
    InvalidIdentifier,
    #[error("workspace set has too many roots")]
    RootLimit,
    #[error("workspace root aliases or ids are not unique")]
    DuplicateRootIdentity,
    #[error("workspace root path is not canonical and absolute")]
    InvalidRootPath,
    #[error("workspace roots overlap or resolve to the same directory")]
    OverlappingRoots,
    #[error("workspace root is not granted read access")]
    ReadNotGranted,
    #[error("workspace set binding is invalid or stale")]
    StaleBinding,
    #[error("workspace root path does not exist")]
    MissingRoot,
    #[error("workspace root grants exceed the limit")]
    GrantLimit,
    #[error("workspace set default root is unknown")]
    UnknownDefaultRoot,
    #[error("workspace set contains authority-bearing imported metadata")]
    AuthorityMetadata,
    #[error("workspace set exceeds its serialized bound")]
    DefinitionTooLarge,
    #[error("workspace set policy exceeds a supported bound")]
    InvalidPolicy,
    #[error("workspace set serialization failed")]
    Serialization,
    #[error("workspace resource reference is invalid")]
    InvalidResourceRef,
    #[error("workspace resource is outside its selected root")]
    ResourcePathEscape,
    #[error("workspace search query or scope is invalid")]
    InvalidSearch,
    #[error("workspace search exceeded its bounded scan budget")]
    SearchBudget,
}

fn valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_ID_BYTES
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn valid_name(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_ID_BYTES && !value.contains('\0')
}

fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH_HINT_BYTES
        && !path.contains('\0')
        && Path::new(path).is_absolute()
}

fn normalize_search_path(value: &str) -> String {
    value.replace('\\', "/").to_ascii_lowercase()
}

fn path_matches_normalized(pattern: &str, path: &str) -> bool {
    if pattern == "**" || pattern == "*" {
        return true;
    }
    let mut cursor = 0usize;
    for piece in pattern.split('*').filter(|piece| !piece.is_empty()) {
        let Some(index) = path[cursor..].find(piece) else {
            return false;
        };
        cursor += index + piece.len();
    }
    true
}

pub fn validate_policy(policy: &WorkspaceSetsPolicy) -> Result<(), WorkspaceSetError> {
    if policy.schema_version != SCHEMA_VERSION
        || policy.max_roots == 0
        || policy.max_roots > MAX_ROOTS
        || policy.max_grants_per_root == 0
        || policy.max_grants_per_root > MAX_GRANTS_PER_ROOT
        || policy.max_definition_bytes == 0
        || policy.max_definition_bytes > MAX_DEFINITION_BYTES
        || policy.max_binding_snapshot_bytes == 0
        || policy.max_binding_snapshot_bytes > MAX_BINDING_SNAPSHOT_BYTES
        || policy.max_search_matches_per_root == 0
        || policy.max_search_matches_per_root > MAX_SEARCH_MATCHES_PER_ROOT
        || policy.max_evidence_bytes == 0
        || policy.max_evidence_bytes > MAX_EVIDENCE_BYTES
    {
        return Err(WorkspaceSetError::InvalidPolicy);
    }
    Ok(())
}

pub fn validate_workspace_set(
    set: &WorkspaceSet,
    policy: &WorkspaceSetsPolicy,
) -> Result<(), WorkspaceSetError> {
    validate_policy(policy)?;
    if set.schema_version != SCHEMA_VERSION {
        return Err(WorkspaceSetError::UnsupportedVersion(set.schema_version));
    }
    if !valid_identifier(&set.id) || !valid_name(&set.name) || set.roots.is_empty() {
        return Err(WorkspaceSetError::InvalidIdentifier);
    }
    if set.roots.len() > policy.max_roots {
        return Err(WorkspaceSetError::RootLimit);
    }
    let mut ids = BTreeSet::new();
    let mut aliases = BTreeSet::new();
    for root in &set.roots {
        if !valid_identifier(&root.root_id)
            || !valid_identifier(&root.alias)
            || !ids.insert(&root.root_id)
            || !aliases.insert(&root.alias)
        {
            return Err(WorkspaceSetError::DuplicateRootIdentity);
        }
        if !valid_path(&root.canonical_path) {
            return Err(WorkspaceSetError::InvalidRootPath);
        }
        if !Path::new(&root.canonical_path).is_dir() {
            return Err(WorkspaceSetError::MissingRoot);
        }
        if root.grants.len() > policy.max_grants_per_root
            || root
                .grants
                .iter()
                .any(|grant| !valid_identifier(&grant.capability))
        {
            return Err(WorkspaceSetError::GrantLimit);
        }
        if matches!(root.kind, RootKind::ReadOnlyReferenceRoot)
            && root
                .grants
                .iter()
                .any(|grant| grant.mode == GrantMode::ReadWrite)
        {
            return Err(WorkspaceSetError::AuthorityMetadata);
        }
    }
    if let Some(default_root_id) = &set.default_root_id {
        if !ids.contains(default_root_id) {
            return Err(WorkspaceSetError::UnknownDefaultRoot);
        }
    }
    // Each root remains an independent authorization boundary.
    let mut canonical_roots = Vec::<PathBuf>::new();
    for root in &set.roots {
        let path = Path::new(&root.canonical_path)
            .canonicalize()
            .map_err(|_| WorkspaceSetError::MissingRoot)?;
        if canonical_roots
            .iter()
            .any(|other| other.starts_with(&path) || path.starts_with(other))
        {
            return Err(WorkspaceSetError::OverlappingRoots);
        }
        canonical_roots.push(path);
    }
    let bytes = serde_json::to_vec(set).map_err(|_| WorkspaceSetError::Serialization)?;
    if bytes.len() > policy.max_definition_bytes {
        return Err(WorkspaceSetError::DefinitionTooLarge);
    }
    Ok(())
}

pub fn content_hash(set: &WorkspaceSet) -> Result<String, WorkspaceSetError> {
    let mut copy = set.clone();
    copy.content_hash.clear();
    let bytes = serde_json::to_vec(&copy).map_err(|_| WorkspaceSetError::Serialization)?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

pub fn canonicalize_and_hash(
    mut set: WorkspaceSet,
    policy: &WorkspaceSetsPolicy,
) -> Result<WorkspaceSet, WorkspaceSetError> {
    for root in &mut set.roots {
        let canonical = Path::new(&root.canonical_path)
            .canonicalize()
            .map_err(|_| WorkspaceSetError::MissingRoot)?;
        root.canonical_path = canonical.to_string_lossy().to_string();
    }
    validate_workspace_set(&set, policy)?;
    set.content_hash = content_hash(&set)?;
    Ok(set)
}

pub fn validate_resource_ref(
    set: &WorkspaceSet,
    resource: &WorkspaceResourceRef,
) -> Result<PathBuf, WorkspaceSetError> {
    if resource.workspace_set_id != set.id
        || !valid_identifier(&resource.root_id)
        || resource.logical_path.is_empty()
        || resource.logical_path.len() > MAX_PATH_HINT_BYTES
        || resource.logical_path.contains(['\0', ':'])
        || resource.logical_path.starts_with(['/', '\\'])
        || Path::new(&resource.logical_path).is_absolute()
        || resource
            .logical_path
            .split(['/', '\\'])
            .any(|part| part == "..")
    {
        return Err(WorkspaceSetError::InvalidResourceRef);
    }
    let root = set
        .roots
        .iter()
        .find(|root| root.root_id == resource.root_id && root.enabled)
        .ok_or(WorkspaceSetError::InvalidResourceRef)?;
    if !has_read_grant(root) {
        return Err(WorkspaceSetError::ReadNotGranted);
    }
    let candidate = Path::new(&root.canonical_path).join(&resource.logical_path);
    let canonical = candidate
        .canonicalize()
        .map_err(|_| WorkspaceSetError::ResourcePathEscape)?;
    let canonical_root = Path::new(&root.canonical_path)
        .canonicalize()
        .map_err(|_| WorkspaceSetError::MissingRoot)?;
    if canonical_root != Path::new(&root.canonical_path) || !canonical.starts_with(&canonical_root)
    {
        return Err(WorkspaceSetError::ResourcePathEscape);
    }
    Ok(canonical)
}

fn has_read_grant(root: &WorkspaceRootBinding) -> bool {
    let mut read = root
        .grants
        .iter()
        .filter(|grant| grant.capability == "read");
    read.next()
        .is_some_and(|grant| matches!(grant.mode, GrantMode::ReadOnly | GrantMode::ReadWrite))
        && read.next().is_none()
}

/// A task-qualified search request. The caller must supply its actual task id;
/// this type must never be populated from model-supplied task identifiers.
#[derive(Debug, Deserialize)]
pub struct BoundSearchScope {
    pub task_id: String,
    pub scope: SearchScope,
}

#[derive(Debug, Deserialize)]
struct RunBindingSnapshot {
    schema_version: u32,
    task_id: String,
    set_id: String,
    set_version: u64,
    set_hash: String,
    roots: Vec<PinnedRoot>,
    pinned: bool,
}

#[derive(Debug, Deserialize)]
struct PinnedRoot {
    root_id: String,
    canonical_path: String,
    grants: Vec<RootGrant>,
    kind: RootKind,
}

/// Resolves explicitly selected reference roots against both the pinned run and
/// current set. Edits or revocations invalidate the old snapshot, and an empty
/// root list cannot broaden a search to all roots.
pub fn resolve_bound_reference_scope(
    set: &WorkspaceSet,
    binding_json: &[u8],
    request: &BoundSearchScope,
) -> Result<SearchScope, WorkspaceSetError> {
    validate_workspace_set(set, &default_policy())?;
    let snapshot: RunBindingSnapshot =
        serde_json::from_slice(binding_json).map_err(|_| WorkspaceSetError::StaleBinding)?;
    if snapshot.schema_version != SCHEMA_VERSION
        || !snapshot.pinned
        || snapshot.task_id != request.task_id
        || snapshot.set_id != set.id
        || snapshot.set_version != set.version
        || snapshot.set_hash != set.content_hash
        || content_hash(set)? != set.content_hash
    {
        return Err(WorkspaceSetError::StaleBinding);
    }
    if request.scope.root_ids.is_empty() || request.scope.root_ids.len() > MAX_ROOTS {
        return Err(WorkspaceSetError::ReadNotGranted);
    }
    for id in &request.scope.root_ids {
        let root = set
            .roots
            .iter()
            .find(|root| root.enabled && root.root_id == *id)
            .ok_or(WorkspaceSetError::ReadNotGranted)?;
        let pinned = snapshot
            .roots
            .iter()
            .find(|root| root.root_id == *id)
            .ok_or(WorkspaceSetError::ReadNotGranted)?;
        if root.kind != RootKind::ReadOnlyReferenceRoot
            || !has_read_grant(root)
            || pinned.kind != root.kind
            || pinned.canonical_path != root.canonical_path
            || pinned.grants != root.grants
        {
            return Err(WorkspaceSetError::ReadNotGranted);
        }
    }
    Ok(request.scope.clone())
}

fn is_reparse(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Includes junctions and other reparse points, not only symlinks.
        return metadata.file_attributes() & 0x400 != 0;
    }
    #[cfg(not(windows))]
    false
}

#[cfg(windows)]
fn open_guarded(path: &Path) -> std::io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    // Open reparse points themselves, and do not share delete/rename while
    // the handle is held. Backup semantics permits directory handles too.
    fs::OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2)
        .custom_flags(0x0200_0000 | 0x0020_0000)
        .open(path)
}

#[cfg(target_os = "linux")]
fn open_guarded(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    // O_NONBLOCK prevents a swapped FIFO from stalling a scan.
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(0x800)
        .open(path)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn open_guarded(_path: &Path) -> std::io::Result<fs::File> {
    // The safe final-handle path check is not implemented on this platform.
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "workspace search handle validation unsupported",
    ))
}

#[cfg(windows)]
fn opened_path(file: &fs::File) -> Option<PathBuf> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
    let mut buffer = vec![0u16; 32768];
    // SAFETY: File owns the live handle and buffer is writable for its length.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle() as _,
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            0,
        )
    } as usize;
    if len == 0 || len >= buffer.len() {
        return None;
    }
    Some(PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len])))
}

#[cfg(target_os = "linux")]
fn opened_path(file: &fs::File) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    fs::canonicalize(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn opened_path(_file: &fs::File) -> Option<PathBuf> {
    None
}

#[cfg(windows)]
fn single_link(file: &fs::File) -> bool {
    use std::{mem::MaybeUninit, os::windows::io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // SAFETY: File owns the live handle and info points to writable storage.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, info.as_mut_ptr()) } == 0 {
        return false;
    }
    // SAFETY: The successful API call initialized the structure.
    let info = unsafe { info.assume_init() };
    info.nNumberOfLinks == 1
}

#[cfg(unix)]
fn single_link(file: &fs::File) -> bool {
    use std::os::unix::fs::MetadataExt;
    file.metadata().is_ok_and(|metadata| metadata.nlink() == 1)
}

#[cfg(not(any(windows, unix)))]
fn single_link(_file: &fs::File) -> bool {
    false
}

fn guarded_file(
    path: &Path,
    expected: &Path,
    directory: bool,
) -> Result<fs::File, WorkspaceSetError> {
    let before = fs::symlink_metadata(path).map_err(|_| WorkspaceSetError::ResourcePathEscape)?;
    if is_reparse(&before) || (directory && !before.is_dir()) || (!directory && !before.is_file()) {
        return Err(WorkspaceSetError::ResourcePathEscape);
    }
    let file = open_guarded(path).map_err(|_| WorkspaceSetError::ResourcePathEscape)?;
    let opened = file
        .metadata()
        .map_err(|_| WorkspaceSetError::ResourcePathEscape)?;
    if is_reparse(&opened)
        || (directory && !opened.is_dir())
        || (!directory && !opened.is_file())
        || (!directory && !single_link(&file))
        || opened_path(&file).as_deref() != Some(expected)
    {
        return Err(WorkspaceSetError::ResourcePathEscape);
    }
    Ok(file)
}

#[cfg(target_os = "linux")]
fn directory_scan_path(file: &fs::File, _expected: &Path) -> PathBuf {
    use std::os::fd::AsRawFd;
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

#[cfg(not(target_os = "linux"))]
fn directory_scan_path(_file: &fs::File, expected: &Path) -> PathBuf {
    expected.to_path_buf()
}

pub fn search(
    set: &WorkspaceSet,
    scope: &SearchScope,
    policy: &WorkspaceSetsPolicy,
) -> Result<Vec<SearchMatch>, WorkspaceSetError> {
    validate_workspace_set(set, policy)?;
    if scope.root_ids.iter().any(|id| {
        !set.roots
            .iter()
            .any(|root| root.enabled && root.root_id == *id && has_read_grant(root))
    }) {
        return Err(WorkspaceSetError::ReadNotGranted);
    }
    if scope.query.is_empty()
        || scope.query.len() > MAX_ID_BYTES
        || scope.root_ids.len() > policy.max_roots
        || scope.path_patterns.len() > 32
        || scope
            .path_patterns
            .iter()
            .any(|pattern| pattern.len() > MAX_PATH_HINT_BYTES)
    {
        return Err(WorkspaceSetError::InvalidSearch);
    }
    let normalized_query = scope.query.to_ascii_lowercase();
    let normalized_patterns: Vec<String> = scope
        .path_patterns
        .iter()
        .map(|pattern| normalize_search_path(pattern))
        .collect();
    let roots: Vec<_> = if scope.root_ids.is_empty() {
        set.roots.iter().filter(|root| root.enabled).collect()
    } else {
        set.roots
            .iter()
            .filter(|root| root.enabled && scope.root_ids.iter().any(|id| id == &root.root_id))
            .collect()
    };
    let mut matches = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut visited = 0usize;
    let mut bytes_read = 0usize;
    const MAX_VISITED: usize = 10_000;
    const MAX_CONTENT_BYTES: usize = 8 * 1024 * 1024;
    for root in roots {
        if !has_read_grant(root) {
            continue;
        }
        let base = Path::new(&root.canonical_path);
        let sandbox =
            WorkspaceSandbox::new(base).map_err(|_| WorkspaceSetError::ResourcePathEscape)?;
        if sandbox.root() != base {
            return Err(WorkspaceSetError::ResourcePathEscape);
        }
        let root_guard = guarded_file(base, base, true)?;
        // Keep parents alive during each child scan to prevent Windows
        // directory rename/reparse substitution and use /proc/fd on Linux.
        let mut pending = vec![(
            base.to_path_buf(),
            root_guard,
            Vec::<std::sync::Arc<fs::File>>::new(),
        )];
        let mut root_count = 0usize;
        while let Some((path, guard, mut parents)) = pending.pop() {
            if Instant::now() >= deadline {
                return Err(WorkspaceSetError::SearchBudget);
            }
            if opened_path(&guard).as_deref() != Some(path.as_path()) {
                return Err(WorkspaceSetError::ResourcePathEscape);
            }
            let scan_path = directory_scan_path(&guard, &path);
            parents.push(std::sync::Arc::new(guard));
            for entry in
                fs::read_dir(&scan_path).map_err(|_| WorkspaceSetError::ResourcePathEscape)?
            {
                visited += 1;
                if visited > MAX_VISITED || Instant::now() >= deadline {
                    return Err(WorkspaceSetError::SearchBudget);
                }
                let entry = entry.map_err(|_| WorkspaceSetError::ResourcePathEscape)?;
                let candidate = entry.path();
                let expected = path.join(entry.file_name());
                let metadata = fs::symlink_metadata(&candidate)
                    .map_err(|_| WorkspaceSetError::ResourcePathEscape)?;
                if is_reparse(&metadata) {
                    continue;
                }
                let Some(logical) = expected
                    .strip_prefix(sandbox.root())
                    .ok()
                    .and_then(Path::to_str)
                else {
                    continue;
                };
                let logical = logical.replace('\\', "/");
                if logical.len() > MAX_PATH_HINT_BYTES || logical.contains(':') {
                    continue;
                }
                if expected.canonicalize().ok().as_deref() != Some(expected.as_path()) {
                    continue;
                }
                if metadata.is_dir() {
                    let child = guarded_file(&candidate, &expected, true)?;
                    // Bound open handles and tree depth, separately from
                    // the total number of visited entries.
                    if pending.len() >= 128 || parents.len() >= 64 {
                        return Err(WorkspaceSetError::SearchBudget);
                    }
                    pending.push((expected, child, parents.clone()));
                    continue;
                }
                if !metadata.is_file() {
                    continue;
                }
                let file = guarded_file(&candidate, &expected, false)?;
                let normalized_logical = normalize_search_path(&logical);
                if !normalized_patterns.is_empty()
                    && !normalized_patterns
                        .iter()
                        .any(|pattern| path_matches_normalized(pattern, &normalized_logical))
                {
                    continue;
                }
                let name_match = normalized_logical.contains(&normalized_query);
                let content_hash = if !name_match && metadata.len() <= 64 * 1024 {
                    let remaining = MAX_CONTENT_BYTES.saturating_sub(bytes_read);
                    if remaining < 64 * 1024 + 1 {
                        return Err(WorkspaceSetError::SearchBudget);
                    }
                    let mut bytes = Vec::new();
                    (&file)
                        .take(64 * 1024 + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|_| WorkspaceSetError::ResourcePathEscape)?;
                    if opened_path(&file).as_deref() != Some(expected.as_path()) {
                        return Err(WorkspaceSetError::ResourcePathEscape);
                    }
                    bytes_read += bytes.len();
                    if bytes.len() <= 64 * 1024
                        && std::str::from_utf8(&bytes).is_ok_and(|text| text.contains(&scope.query))
                    {
                        Some(hex::encode(Sha256::digest(&bytes)))
                    } else {
                        None
                    }
                } else {
                    None
                };
                if name_match || content_hash.is_some() {
                    if Instant::now() >= deadline
                        || opened_path(&file).as_deref() != Some(expected.as_path())
                    {
                        return Err(WorkspaceSetError::ResourcePathEscape);
                    }
                    root_count += 1;
                    if root_count > policy.max_search_matches_per_root
                        || matches.len() >= policy.max_search_matches_per_root * policy.max_roots
                    {
                        return Err(WorkspaceSetError::RootLimit);
                    }
                    matches.push(SearchMatch {
                        resource: WorkspaceResourceRef {
                            workspace_set_id: set.id.clone(),
                            root_id: root.root_id.clone(),
                            logical_path: logical,
                            revision: root.vcs.as_ref().map_or(0, |v| v.working_tree_revision),
                            content_hash,
                        },
                        match_kind: if name_match {
                            "path".into()
                        } else {
                            "content".into()
                        },
                    });
                }
            }
        }
    }
    if serde_json::to_vec(&matches)
        .map_err(|_| WorkspaceSetError::Serialization)?
        .len()
        > policy.max_evidence_bytes
    {
        return Err(WorkspaceSetError::SearchBudget);
    }
    Ok(matches)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn fixture(path: &Path) -> WorkspaceSet {
        WorkspaceSet {
            schema_version: SCHEMA_VERSION,
            id: "set-1".into(),
            version: 1,
            name: "multi-root".into(),
            roots: vec![WorkspaceRootBinding {
                root_id: "root-1".into(),
                alias: "frontend".into(),
                canonical_path: path.to_string_lossy().into_owned(),
                kind: RootKind::PlainFolder,
                vcs: None,
                grants: vec![RootGrant {
                    capability: "read".into(),
                    mode: GrantMode::ReadOnly,
                }],
                execution_policy_ref: None,
                sensitivity_policy_ref: None,
                enabled: true,
            }],
            default_root_id: Some("root-1".into()),
            shared_instruction_policy: None,
            created_at_ms: 1,
            updated_at_ms: 1,
            content_hash: String::new(),
        }
    }

    #[test]
    fn canonicalizes_and_hashes_unique_roots() {
        let directory = tempdir().unwrap();
        let set = canonicalize_and_hash(fixture(directory.path()), &default_policy()).unwrap();
        assert!(!set.content_hash.is_empty());
        assert!(validate_workspace_set(&set, &default_policy()).is_ok());
    }

    #[test]
    fn duplicate_alias_and_reference_root_write_are_rejected() {
        let directory = tempdir().unwrap();
        let mut set = fixture(directory.path());
        set.roots.push(WorkspaceRootBinding {
            root_id: "root-2".into(),
            alias: "frontend".into(),
            kind: RootKind::ReadOnlyReferenceRoot,
            grants: vec![RootGrant {
                capability: "write".into(),
                mode: GrantMode::ReadWrite,
            }],
            ..set.roots[0].clone()
        });
        assert_eq!(
            validate_workspace_set(&set, &default_policy()),
            Err(WorkspaceSetError::DuplicateRootIdentity)
        );
        set.roots[1].alias = "reference".into();
        assert_eq!(
            validate_workspace_set(&set, &default_policy()),
            Err(WorkspaceSetError::AuthorityMetadata)
        );
    }

    #[test]
    fn separate_roots_require_exact_read_grants_and_produce_distinct_refs() {
        let first = tempdir().unwrap();
        let second = tempdir().unwrap();
        fs::write(first.path().join("needle.txt"), "first").unwrap();
        fs::write(second.path().join("needle.txt"), "second").unwrap();
        let mut set = fixture(first.path());
        let mut reference = fixture(second.path()).roots.remove(0);
        reference.root_id = "root-2".into();
        reference.alias = "reference".into();
        reference.kind = RootKind::ReadOnlyReferenceRoot;
        set.roots.push(reference);
        let mut set = canonicalize_and_hash(set, &default_policy()).unwrap();
        let mut scope = SearchScope {
            root_ids: vec!["root-1".into(), "root-2".into()],
            query: "needle".into(),
            path_patterns: vec![],
        };
        let matches = search(&set, &scope, &default_policy()).unwrap();
        assert_eq!(matches.len(), 2);
        assert_ne!(matches[0].resource.root_id, matches[1].resource.root_id);
        assert_ne!(
            validate_resource_ref(&set, &matches[0].resource).unwrap(),
            validate_resource_ref(&set, &matches[1].resource).unwrap()
        );
        set.roots[1].grants[0].capability = "write".into();
        assert_eq!(
            search(&set, &scope, &default_policy()),
            Err(WorkspaceSetError::ReadNotGranted)
        );
        scope.root_ids.clear();
        assert_eq!(search(&set, &scope, &default_policy()).unwrap().len(), 1);
        scope.root_ids.push("unknown".into());
        assert_eq!(
            search(&set, &scope, &default_policy()),
            Err(WorkspaceSetError::ReadNotGranted)
        );
    }

    #[test]
    fn bound_reference_search_denies_stale_wrong_task_or_unpinned_roots() {
        let directory = tempdir().unwrap();
        fs::write(directory.path().join("notes.txt"), "needle").unwrap();
        let mut set = fixture(directory.path());
        set.roots[0].kind = RootKind::ReadOnlyReferenceRoot;
        let mut set = canonicalize_and_hash(set, &default_policy()).unwrap();
        let binding = serde_json::to_vec(&serde_json::json!({
            "schema_version": SCHEMA_VERSION, "task_id": "task-1",
            "set_id": set.id, "set_version": set.version, "set_hash": set.content_hash,
            "roots": set.roots, "pinned": true
        }))
        .unwrap();
        let mut request = BoundSearchScope {
            task_id: "task-1".into(),
            scope: SearchScope {
                root_ids: vec!["root-1".into()],
                query: "needle".into(),
                path_patterns: vec![],
            },
        };
        let scope = resolve_bound_reference_scope(&set, &binding, &request).unwrap();
        let matches = search(&set, &scope, &default_policy()).unwrap();
        assert_eq!(matches.len(), 1);
        assert!(matches[0].resource.content_hash.is_some());
        request.task_id = "other-task".into();
        assert_eq!(
            resolve_bound_reference_scope(&set, &binding, &request),
            Err(WorkspaceSetError::StaleBinding)
        );
        request.task_id = "task-1".into();
        request.scope.root_ids = vec![];
        assert_eq!(
            resolve_bound_reference_scope(&set, &binding, &request),
            Err(WorkspaceSetError::ReadNotGranted)
        );
        request.scope.root_ids = vec!["root-1".into()];
        set.version += 1;
        set.roots[0].grants.clear();
        set.content_hash = content_hash(&set).unwrap();
        assert_eq!(
            resolve_bound_reference_scope(&set, &binding, &request),
            Err(WorkspaceSetError::StaleBinding)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn search_never_follows_a_symlink_to_another_root() {
        let first = tempdir().unwrap();
        let outside = tempdir().unwrap();
        fs::write(outside.path().join("needle.txt"), "outside").unwrap();
        std::os::unix::fs::symlink(outside.path(), first.path().join("link")).unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("needle.txt"),
            first.path().join("needle.txt"),
        )
        .unwrap();
        let set = canonicalize_and_hash(fixture(first.path()), &default_policy()).unwrap();
        let result = search(
            &set,
            &SearchScope {
                root_ids: vec!["root-1".into()],
                query: "needle".into(),
                path_patterns: vec![],
            },
            &default_policy(),
        )
        .unwrap();
        assert!(result.is_empty());
        fs::hard_link(
            outside.path().join("needle.txt"),
            first.path().join("hardlink.txt"),
        )
        .unwrap();
        assert_eq!(
            search(
                &set,
                &SearchScope {
                    root_ids: vec!["root-1".into()],
                    query: "needle".into(),
                    path_patterns: vec![],
                },
                &default_policy()
            ),
            Err(WorkspaceSetError::ResourcePathEscape)
        );
    }

    #[test]
    fn rejects_nested_and_duplicate_root_directories() {
        let first = tempdir().unwrap();
        fs::create_dir(first.path().join("nested")).unwrap();
        let mut set = fixture(first.path());
        let mut reference = fixture(&first.path().join("nested")).roots.remove(0);
        reference.root_id = "root-2".into();
        reference.alias = "reference".into();
        set.roots.push(reference);
        assert_eq!(
            canonicalize_and_hash(set.clone(), &default_policy()),
            Err(WorkspaceSetError::OverlappingRoots)
        );
        set.roots[1].canonical_path = set.roots[0].canonical_path.clone();
        assert_eq!(
            canonicalize_and_hash(set, &default_policy()),
            Err(WorkspaceSetError::OverlappingRoots)
        );
    }

    #[test]
    fn search_returns_root_qualified_refs_and_rejects_parent_escape() {
        let directory = tempdir().unwrap();
        std::fs::write(directory.path().join("needle.txt"), "needle").unwrap();
        let set = canonicalize_and_hash(fixture(directory.path()), &default_policy()).unwrap();
        let matches = search(
            &set,
            &SearchScope {
                root_ids: vec!["root-1".into()],
                query: "needle".into(),
                path_patterns: vec![],
            },
            &default_policy(),
        )
        .unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].resource.logical_path, "needle.txt");
        assert!(validate_resource_ref(
            &set,
            &WorkspaceResourceRef {
                workspace_set_id: set.id.clone(),
                root_id: "root-1".into(),
                logical_path: "../needle.txt".into(),
                revision: 0,
                content_hash: None
            }
        )
        .is_err());
    }
}
