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
        metadata.file_attributes() & 0x400 != 0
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

/// Native Shell folder selection. This payload intentionally has no grant or
/// root-kind fields: Core constructs the read-only reference authorization.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectFolderConfig {
    pub name: String,
    pub primary_path: String,
    pub references: Vec<ProjectReferenceFolder>,
    pub expected_hash: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectReferenceFolder {
    pub root_id: String,
    pub path: String,
}

fn path_identity(path: &str) -> String {
    #[cfg(windows)]
    {
        let path = path.replace('/', "\\");
        // Node's native realpath returns DOS/UNC paths, Rust canonicalize
        // normally includes the extended-length prefix. No suffix matching.
        let path = if let Some(unc) = path.strip_prefix("\\\\?\\UNC\\") {
            format!("\\\\{unc}")
        } else {
            path.strip_prefix("\\\\?\\").unwrap_or(&path).to_owned()
        };
        path.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    path.to_owned()
}

/// Creates or advances only a user-configured project set. Existing primary
/// identity cannot be changed and a stale definition cannot grant new access.
pub fn configure_project_set(
    id: &str,
    expected_version: u64,
    request: ProjectFolderConfig,
    current: Option<&WorkspaceSet>,
    now: i64,
) -> Result<WorkspaceSet, WorkspaceSetError> {
    if !id.starts_with("project-")
        || !valid_identifier(id)
        || request.references.len() >= MAX_ROOTS
        || !valid_name(&request.name)
        || !valid_path(&request.primary_path)
    {
        return Err(WorkspaceSetError::InvalidIdentifier);
    }
    let primary = Path::new(&request.primary_path)
        .canonicalize()
        .map_err(|_| WorkspaceSetError::MissingRoot)?;
    let primary_text = primary.to_str().ok_or(WorkspaceSetError::InvalidRootPath)?;
    if path_identity(primary_text) != path_identity(&request.primary_path) {
        return Err(WorkspaceSetError::InvalidRootPath);
    }
    let (version, created) = match current {
        None if expected_version == 0 && request.expected_hash.is_none() => (1, now),
        Some(old)
            if old.id == id
                && old.version == expected_version
                && request.expected_hash.as_deref() == Some(old.content_hash.as_str())
                && content_hash(old)? == old.content_hash
                && old.default_root_id.as_deref() == Some("primary")
                && old.roots.iter().any(|root| {
                    root.enabled
                        && root.root_id == "primary"
                        && root.kind == RootKind::PlainFolder
                        && root.canonical_path == primary_text
                }) =>
        {
            (
                old.version
                    .checked_add(1)
                    .ok_or(WorkspaceSetError::StaleBinding)?,
                old.created_at_ms,
            )
        }
        _ => return Err(WorkspaceSetError::StaleBinding),
    };
    let grant = vec![RootGrant {
        capability: "read".into(),
        mode: GrantMode::ReadOnly,
    }];
    let mut roots = vec![WorkspaceRootBinding {
        root_id: "primary".into(),
        alias: "primary".into(),
        canonical_path: primary_text.to_owned(),
        kind: RootKind::PlainFolder,
        vcs: None,
        grants: grant.clone(),
        execution_policy_ref: None,
        sensitivity_policy_ref: None,
        enabled: true,
    }];
    for (index, reference) in request.references.into_iter().enumerate() {
        if !reference.root_id.starts_with("ref-")
            || !valid_identifier(&reference.root_id)
            || !valid_path(&reference.path)
        {
            return Err(WorkspaceSetError::InvalidIdentifier);
        }
        let canonical = Path::new(&reference.path)
            .canonicalize()
            .map_err(|_| WorkspaceSetError::MissingRoot)?;
        let canonical_text = canonical
            .to_str()
            .ok_or(WorkspaceSetError::InvalidRootPath)?;
        if path_identity(canonical_text) != path_identity(&reference.path) {
            return Err(WorkspaceSetError::InvalidRootPath);
        }
        let basename = canonical
            .file_name()
            .and_then(|part| part.to_str())
            .unwrap_or("reference");
        let alias_base: String = basename
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
            .take(50)
            .collect();
        roots.push(WorkspaceRootBinding {
            root_id: reference.root_id,
            alias: format!("reference-{}-{}", index + 1, alias_base),
            canonical_path: canonical_text.to_owned(),
            kind: RootKind::ReadOnlyReferenceRoot,
            vcs: None,
            grants: grant.clone(),
            execution_policy_ref: None,
            sensitivity_policy_ref: None,
            enabled: true,
        });
    }
    canonicalize_and_hash(
        WorkspaceSet {
            schema_version: SCHEMA_VERSION,
            id: id.into(),
            version,
            name: request.name,
            roots,
            default_root_id: Some("primary".into()),
            shared_instruction_policy: None,
            created_at_ms: created,
            updated_at_ms: now,
            content_hash: String::new(),
        },
        &default_policy(),
    )
}

/// Selection supplied by the authenticated owner at task start, not by a
/// model tool call. All fields are version-fenced before any reference read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskWorkspaceSelection {
    pub set_id: String,
    pub version: u64,
    pub content_hash: String,
    pub reference_root_ids: Vec<String>,
}

/// Runtime-owned identity. The caller must construct this only from the actual
/// accepted task/conversation and workspace, never from tool arguments.
pub struct TrustedChatTask<'a> {
    pub task_id: &'a str,
    pub conversation_id: &'a str,
    pub workspace_root: &'a Path,
}

/// Immutable task-start receipt; persisted in the existing run-binding table.
/// The constructor is intentionally separate from model-facing read input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedChatWorkspace {
    schema_version: u32,
    task_id: String,
    conversation_id: String,
    selection: TaskWorkspaceSelection,
    primary_root_id: String,
    primary_path_hash: String,
}

impl PinnedChatWorkspace {
    /// Set identifier from the trusted owner selection.
    pub fn set_id(&self) -> &str {
        &self.selection.set_id
    }

    /// The only root identifiers the current reference reader may accept.
    pub fn reference_root_ids(&self) -> &[String] {
        &self.selection.reference_root_ids
    }

    /// Validates that the actual task and current set still match this receipt.
    pub fn validate(
        &self,
        set: &WorkspaceSet,
        task: &TrustedChatTask<'_>,
    ) -> Result<(), WorkspaceSetError> {
        let current = pin_chat_workspace(set, self.selection.clone(), task)?;
        if &current != self {
            return Err(WorkspaceSetError::StaleBinding);
        }
        Ok(())
    }
}

fn validated_primary<'a>(
    set: &'a WorkspaceSet,
    selection: &TaskWorkspaceSelection,
    task: &TrustedChatTask<'_>,
) -> Result<&'a WorkspaceRootBinding, WorkspaceSetError> {
    validate_workspace_set(set, &default_policy())?;
    if task.task_id.is_empty()
        || task.conversation_id.is_empty()
        || task.task_id.len() > MAX_ID_BYTES
        || task.conversation_id.len() > MAX_ID_BYTES
        || selection.set_id != set.id
        || selection.version != set.version
        || selection.content_hash != set.content_hash
        || content_hash(set)? != set.content_hash
    {
        return Err(WorkspaceSetError::StaleBinding);
    }
    let primary_id = set
        .default_root_id
        .as_deref()
        .ok_or(WorkspaceSetError::UnknownDefaultRoot)?;
    let primary = set
        .roots
        .iter()
        .find(|root| root.enabled && root.root_id == primary_id)
        .ok_or(WorkspaceSetError::UnknownDefaultRoot)?;
    let actual = task
        .workspace_root
        .canonicalize()
        .map_err(|_| WorkspaceSetError::MissingRoot)?;
    if primary.kind == RootKind::ReadOnlyReferenceRoot
        || actual != Path::new(&primary.canonical_path)
    {
        return Err(WorkspaceSetError::StaleBinding);
    }
    if selection.reference_root_ids.is_empty() || selection.reference_root_ids.len() > MAX_ROOTS {
        return Err(WorkspaceSetError::ReadNotGranted);
    }
    let mut ids = BTreeSet::new();
    for id in &selection.reference_root_ids {
        if id == primary_id || !ids.insert(id) {
            return Err(WorkspaceSetError::ReadNotGranted);
        }
        let root = set
            .roots
            .iter()
            .find(|root| root.enabled && root.root_id == *id)
            .ok_or(WorkspaceSetError::ReadNotGranted)?;
        if root.kind != RootKind::ReadOnlyReferenceRoot || !has_read_grant(root) {
            return Err(WorkspaceSetError::ReadNotGranted);
        }
    }
    Ok(primary)
}

/// Produces a trusted chat receipt only after validating the exact current set,
/// explicit reference grants and the task's actual primary working directory.
pub fn pin_chat_workspace(
    set: &WorkspaceSet,
    selection: TaskWorkspaceSelection,
    task: &TrustedChatTask<'_>,
) -> Result<PinnedChatWorkspace, WorkspaceSetError> {
    let primary = validated_primary(set, &selection, task)?;
    Ok(PinnedChatWorkspace {
        schema_version: SCHEMA_VERSION,
        task_id: task.task_id.to_owned(),
        conversation_id: task.conversation_id.to_owned(),
        selection,
        primary_root_id: primary.root_id.clone(),
        primary_path_hash: hex::encode(Sha256::digest(primary.canonical_path.as_bytes())),
    })
}

/// Model-facing input has only a root identifier and workspace-relative path;
/// it cannot choose the task, chat, set, permission mode or revision.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceReadInput {
    pub root_id: String,
    pub logical_path: String,
}

impl ReferenceReadInput {
    /// Rejects absolute, traversal, device-stream and ambiguous path syntax
    /// before even the permission preflight touches a filesystem path.
    pub fn validate_path(&self) -> Result<(), WorkspaceSetError> {
        if !valid_identifier(&self.root_id)
            || self.logical_path.is_empty()
            || self.logical_path.len() > MAX_PATH_HINT_BYTES
            || self.logical_path.contains(['\0', ':'])
            || self
                .logical_path
                .split(['/', '\\'])
                .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err(WorkspaceSetError::InvalidResourceRef);
        }
        Ok(())
    }
}

/// Root-qualified evidence; intentionally not a primary-workspace file_ref.
/// Never insert its content/hash into primary file mutation or read caches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReferenceRead {
    pub resource: WorkspaceResourceRef,
    pub set_version: u64,
    pub set_hash: String,
    pub content: String,
}

/// Read a bounded UTF-8 file from one explicit secondary read-only root.
/// Revalidates the trusted receipt against the current set on every call.
/// Open directory ancestors and the file using the same guarded path mechanism
/// as workspace search; no shell, write or automatic instruction discovery.
pub fn read_chat_reference(
    set: &WorkspaceSet,
    pinned: &PinnedChatWorkspace,
    task: &TrustedChatTask<'_>,
    request: &ReferenceReadInput,
) -> Result<ReferenceRead, WorkspaceSetError> {
    pinned.validate(set, task)?;
    if !pinned
        .selection
        .reference_root_ids
        .contains(&request.root_id)
    {
        return Err(WorkspaceSetError::StaleBinding);
    }
    request.validate_path()?;
    let root = set
        .roots
        .iter()
        .find(|root| root.root_id == request.root_id)
        .ok_or(WorkspaceSetError::ReadNotGranted)?;
    let base = Path::new(&root.canonical_path);
    let sandbox = WorkspaceSandbox::new(base).map_err(|_| WorkspaceSetError::ResourcePathEscape)?;
    if sandbox.root() != base {
        return Err(WorkspaceSetError::ResourcePathEscape);
    }
    let mut expected = base.to_path_buf();
    let mut guards = vec![guarded_file(base, base, true)?];
    let components: Vec<_> = request.logical_path.split(['/', '\\']).collect();
    if components.len() > 64 {
        return Err(WorkspaceSetError::InvalidResourceRef);
    }
    for (index, component) in components.iter().enumerate() {
        let parent = guards.last().ok_or(WorkspaceSetError::ResourcePathEscape)?;
        if opened_path(parent).as_deref() != Some(expected.as_path()) {
            return Err(WorkspaceSetError::ResourcePathEscape);
        }
        let candidate = directory_scan_path(parent, &expected).join(component);
        expected.push(component);
        let is_directory = index + 1 < components.len();
        if expected.canonicalize().ok().as_deref() != Some(expected.as_path()) {
            return Err(WorkspaceSetError::ResourcePathEscape);
        }
        guards.push(guarded_file(&candidate, &expected, is_directory)?);
    }
    let file = guards.last().ok_or(WorkspaceSetError::ResourcePathEscape)?;
    let mut bytes = Vec::new();
    file.take(64 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| WorkspaceSetError::ResourcePathEscape)?;
    if bytes.len() > 64 * 1024 {
        return Err(WorkspaceSetError::SearchBudget);
    }
    if opened_path(file).as_deref() != Some(expected.as_path()) {
        return Err(WorkspaceSetError::ResourcePathEscape);
    }
    let hash = hex::encode(Sha256::digest(&bytes));
    let content = String::from_utf8(bytes).map_err(|_| WorkspaceSetError::InvalidResourceRef)?;
    Ok(ReferenceRead {
        resource: WorkspaceResourceRef {
            workspace_set_id: set.id.clone(),
            root_id: root.root_id.clone(),
            logical_path: request.logical_path.replace('\\', "/"),
            revision: root.vcs.as_ref().map_or(0, |vcs| vcs.working_tree_revision),
            content_hash: Some(hash),
        },
        set_version: set.version,
        set_hash: set.content_hash.clone(),
        content,
    })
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
    fn trusted_chat_reference_is_root_qualified_and_revocation_fenced() {
        let main = tempdir().unwrap();
        let other = tempdir().unwrap();
        fs::write(main.path().join("notes.txt"), "primary").unwrap();
        fs::create_dir(other.path().join("docs")).unwrap();
        fs::write(other.path().join("docs/notes.txt"), "reference").unwrap();
        fs::write(other.path().join("large.txt"), vec![b'x'; 64 * 1024 + 1]).unwrap();
        let mut set = fixture(main.path());
        let mut reference = fixture(other.path()).roots.remove(0);
        reference.root_id = "secondary".into();
        reference.alias = "docs".into();
        reference.kind = RootKind::ReadOnlyReferenceRoot;
        set.roots.push(reference);
        let mut set = canonicalize_and_hash(set, &default_policy()).unwrap();
        let selection = TaskWorkspaceSelection {
            set_id: set.id.clone(),
            version: set.version,
            content_hash: set.content_hash.clone(),
            reference_root_ids: vec!["secondary".into()],
        };
        let task = TrustedChatTask {
            task_id: "task-1",
            conversation_id: "chat-1",
            workspace_root: main.path(),
        };
        let pinned = pin_chat_workspace(&set, selection.clone(), &task).unwrap();
        let mut request = ReferenceReadInput {
            root_id: "secondary".into(),
            logical_path: "docs/notes.txt".into(),
        };
        let read = read_chat_reference(&set, &pinned, &task, &request).unwrap();
        assert_eq!(read.content, "reference");
        assert_eq!(read.resource.root_id, "secondary");
        assert_eq!(
            read.resource.content_hash,
            Some(hex::encode(Sha256::digest(b"reference")))
        );
        let other_chat = TrustedChatTask {
            conversation_id: "chat-2",
            ..task
        };
        assert_eq!(
            read_chat_reference(&set, &pinned, &other_chat, &request),
            Err(WorkspaceSetError::StaleBinding)
        );
        let wrong_primary = TrustedChatTask {
            workspace_root: other.path(),
            ..task
        };
        assert_eq!(
            pin_chat_workspace(&set, selection, &wrong_primary),
            Err(WorkspaceSetError::StaleBinding)
        );
        request.root_id = "root-1".into();
        assert!(read_chat_reference(&set, &pinned, &task, &request).is_err());
        request.root_id = "secondary".into();
        request.logical_path = "../notes.txt".into();
        assert_eq!(
            read_chat_reference(&set, &pinned, &task, &request),
            Err(WorkspaceSetError::InvalidResourceRef)
        );
        request.logical_path = "large.txt".into();
        assert_eq!(
            read_chat_reference(&set, &pinned, &task, &request),
            Err(WorkspaceSetError::SearchBudget)
        );
        request.logical_path = "docs/notes.txt".into();
        set.version += 1;
        set.roots[1].grants.clear();
        set.content_hash = content_hash(&set).unwrap();
        assert_eq!(
            read_chat_reference(&set, &pinned, &task, &request),
            Err(WorkspaceSetError::StaleBinding)
        );
        assert!(
            serde_json::from_value::<ReferenceReadInput>(serde_json::json!({
                "root_id":"secondary","logical_path":"docs/notes.txt","task_id":"other"
            }))
            .is_err()
        );
    }

    #[test]
    fn project_configuration_creates_only_read_grants_and_cas_revokes_roots() {
        let first = tempdir().unwrap();
        let other = tempdir().unwrap();
        let primary = first
            .path()
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let reference = other
            .path()
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let request = ProjectFolderConfig {
            name: "Project".into(),
            primary_path: primary.clone(),
            expected_hash: None,
            references: vec![ProjectReferenceFolder {
                root_id: "ref-data".into(),
                path: reference.clone(),
            }],
        };
        let set = configure_project_set("project-test", 0, request.clone(), None, 1).unwrap();
        assert_eq!(set.version, 1);
        assert!(set.roots.iter().all(|root| root.grants
            == vec![RootGrant {
                capability: "read".into(),
                mode: GrantMode::ReadOnly
            }]));
        assert_eq!(set.roots[1].kind, RootKind::ReadOnlyReferenceRoot);
        let mut update = request;
        update.expected_hash = Some(set.content_hash.clone());
        update.references.clear();
        assert_eq!(
            configure_project_set("project-test", 0, update.clone(), Some(&set), 2),
            Err(WorkspaceSetError::StaleBinding)
        );
        let next = configure_project_set("project-test", 1, update.clone(), Some(&set), 2).unwrap();
        assert_eq!(next.version, 2);
        assert_eq!(next.roots.len(), 1);
        update.primary_path = reference;
        assert_eq!(
            configure_project_set("project-test", 1, update, Some(&set), 2),
            Err(WorkspaceSetError::StaleBinding)
        );
        assert!(serde_json::from_value::<ProjectFolderConfig>(serde_json::json!({
            "name":"project", "primary_path":primary, "references":[{"root_id":"ref-data","path":"C:/bad","grants":[]}]
        })).is_err());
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
