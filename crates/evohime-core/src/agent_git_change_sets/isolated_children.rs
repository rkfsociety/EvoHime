//! Pure preflight for independently prepared Hive child drafts.
//!
//! This is an integration foundation, not a dispatcher, permission grant,
//! worktree creator, patch applier, or publication mechanism. It accepts only
//! receipts constructed by a future trusted Core owner from validated local
//! observations and registered assignments. A model's claims are not receipts.
//! A successful result authorizes no filesystem effect; the integration owner
//! must revalidate the pin, grants, file bytes and ancestry at the write boundary.

use super::{
    baseline_fingerprint, is_sensitive_path, sha256, validate_baseline, validate_commit_id,
    validate_hash, validate_path, validate_reference, MAX_PATHS, MAX_REFERENCE_BYTES,
};
/// Existing Git baseline and attribution types, shared with commit candidates.
pub use super::{GitDirtyBaseline, PathAttribution};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// Immutable identity of a parent draft wave, captured by Core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BasePin {
    /// Registered project identity, never an arbitrary path.
    pub project_id: String,
    /// Parent task identity.
    pub parent_task_id: String,
    /// Canonical workspace binding.
    pub workspace_binding_id: String,
    /// Exact parent Git HEAD.
    pub git_head: String,
    /// Digest of the bounded, immutable source snapshot.
    pub snapshot_sha256: String,
    /// Existing Git dirty-baseline fingerprint (including HEAD).
    pub dirty_fingerprint: String,
    /// Revision of the registered project execution grant.
    pub grant_revision: u64,
}

/// Current project or child grant state, observed by the Core owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantState {
    /// Current, verified editing grant.
    Active,
    /// Operator paused the project.
    Paused,
    /// Grant is no longer valid.
    Revoked,
    /// No authoritative observation is available.
    Unknown,
}

/// Exact granted path kind, established by the trusted Core owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopeKind {
    /// Exactly one regular file or a named new file.
    File,
    /// Descendants of a verified directory, not the directory itself.
    Directory,
}

/// Registered child assignment and its current grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedChild {
    /// Core-created child task identifier.
    pub child_task_id: String,
    /// Explicit logical, repository-relative write scope (file or directory).
    pub scope: String,
    /// Exact authorized path kind.
    pub scope_kind: ScopeKind,
    /// Exact revision of the child grant.
    pub grant_revision: u64,
    /// Current state of that grant.
    pub grant: GrantState,
}

/// Terminal state of a child draft receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftStatus {
    /// Core verified the complete draft and its hashes.
    Ready,
    /// Child was cancelled.
    Cancelled,
    /// Child failed.
    Failed,
    /// Completion or effect is not known after recovery.
    Unknown,
}

/// Bounded file identity; unsupported or unknown states cannot be integrated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileIdentity {
    /// Core confirmed no file exists at this exact path.
    Missing,
    /// Core observed a regular file with this SHA-256.
    Regular(String),
    /// Link, directory, special file or nested repository.
    Unsupported,
    /// No authoritative file observation is available.
    Unknown,
}

/// The per-path ancestor and identity check performed by the future owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ancestry {
    /// Canonical path and ancestors verified inside the authorized root, with
    /// no symlinks, junctions, nested repositories or alias ambiguity.
    Verified,
    /// An unsafe or ambiguous ancestor was found.
    Unsafe,
    /// The ancestor chain has not been verified.
    Unknown,
}

/// Core-observed current file state, not a caller's requested new contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathObservation {
    /// Canonical logical repository-relative path.
    pub path: String,
    /// Current state at the pinned parent root.
    pub identity: FileIdentity,
    /// Verification of path ancestry and alias safety.
    pub ancestry: Ancestry,
}

/// A child's exact proposed file transition. Moves must be represented by
/// separately verified source deletion and destination creation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DraftChange {
    /// Canonical logical repository-relative path.
    pub path: String,
    /// Expected previous identity in the immutable source snapshot.
    pub before: FileIdentity,
    /// Verified proposed identity; bytes are retained separately by Core.
    pub after: FileIdentity,
    /// Existing path attribution contract. Only agent-authored drafts qualify.
    pub attribution: PathAttribution,
}

/// The future Core owner's verified receipt for a completed child draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildDraft {
    /// Registered child task identity.
    pub child_task_id: String,
    /// Revision of the child grant when this draft was prepared.
    pub grant_revision: u64,
    /// Exact immutable parent pin used to prepare the draft.
    pub base: BasePin,
    /// Terminal draft status.
    pub status: DraftStatus,
    /// Complete bounded proposed file transitions.
    pub changes: Vec<DraftChange>,
}

/// Trusted snapshots and receipts for one validation call.
pub struct PreflightInput<'a> {
    /// The parent pin recorded when the wave was planned.
    pub pinned: &'a BasePin,
    /// Freshly observed current parent pin.
    pub current: &'a BasePin,
    /// Current project permission/availability.
    pub project_grant: GrantState,
    /// Current existing dirty state, independent of child changes.
    pub current_dirty: &'a GitDirtyBaseline,
    /// Complete expected child assignment set with current grants.
    pub expected_children: &'a [ExpectedChild],
    /// Verified terminal receipts, one per expected child.
    pub drafts: &'a [ChildDraft],
    /// Fresh canonical observations for exactly the proposed paths.
    pub observations: &'a [PathObservation],
}

/// A single accepted transition with its verified child ownership.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AcceptedChange {
    /// Core-issued child identity.
    pub child_task_id: String,
    /// Exact child grant revision to revalidate before any effect.
    pub child_grant_revision: u64,
    /// Verified file transition, containing hashes only.
    pub change: DraftChange,
}

/// Accepted registered assignment, including children with no file changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AcceptedChild {
    /// Core-created child identity.
    pub child_task_id: String,
    /// Exact child grant revision to revalidate.
    pub grant_revision: u64,
    /// Registered write scope to revalidate.
    pub scope: String,
    /// Exact scope kind to revalidate.
    pub scope_kind: ScopeKind,
}

/// Deterministic all-or-nothing validation result. It does not imply any
/// mutation, successful integration, commit, test run, or permission to push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreflightManifest {
    /// Exact parent pin to revalidate.
    pub base: BasePin,
    /// Canonical sorted complete assignment roster.
    pub children: Vec<AcceptedChild>,
    /// Canonical sorted file transitions.
    pub changes: Vec<AcceptedChange>,
    /// Stable SHA-256 of the pin, all child grant revisions and transitions.
    pub digest: String,
}

/// Typed refusal; the future integration owner must preserve all drafts.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PreflightError {
    /// A required pin, identity or revision is malformed.
    #[error("invalid draft identity")]
    InvalidIdentity,
    /// The bounded input exceeds its maximum.
    #[error("draft preflight limit exceeded")]
    LimitExceeded,
    /// Parent snapshot, Git HEAD, dirty state or project grant revision changed.
    #[error("parent revision changed")]
    StaleBase,
    /// A project or child grant is paused, revoked or unknown.
    #[error("project or child grant unavailable")]
    GrantUnavailable,
    /// A registered child receipt is absent, duplicated or unexpected.
    #[error("child receipt set does not match registered assignments")]
    ChildMismatch,
    /// Child result was cancelled, failed or unknown.
    #[error("child draft not verified ready")]
    ChildNotReady,
    /// Path is outside its grant or not a safe canonical logical path.
    #[error("unsafe draft path")]
    InvalidPath,
    /// Proposed path has unsafe or unknown ancestry or file type.
    #[error("file state or ancestry not verified")]
    UnknownFileState,
    /// Current file observation is absent, duplicated or unexpected.
    #[error("file observation set does not match proposed paths")]
    ObservationMismatch,
    /// Expected and current file identities differ.
    #[error("file revision changed")]
    StaleFile,
    /// Proposed path overlaps an existing user or external dirty path.
    #[error("draft overlaps pre-existing workspace changes: {path}")]
    DirtyConflict {
        /// The proposed logical path.
        path: String,
    },
    /// Same path, ancestor/descendant, or ambiguous Windows path spelling.
    #[error("draft path conflict: {first} / {second}")]
    PathConflict {
        /// One proposed path.
        first: String,
        /// Conflicting proposed path.
        second: String,
    },
    /// Receipt claims an unsupported attribution or unchanged transition.
    #[error("invalid or unowned file transition")]
    InvalidTransition,
    /// Every verified child had an empty draft.
    #[error("no proposed changes")]
    NoChanges,
}

/// Canonical fingerprint using the existing Git candidate baseline contract.
pub fn pin_dirty_baseline(baseline: &GitDirtyBaseline) -> Result<String, PreflightError> {
    validate_baseline(baseline).map_err(|_| PreflightError::InvalidIdentity)?;
    let dirty_paths: BTreeSet<_> = baseline
        .tracked_modified
        .iter()
        .chain(baseline.staged.iter())
        .chain(baseline.untracked.iter())
        .map(String::as_str)
        .collect();
    let mut hashed = BTreeSet::new();
    for entry in &baseline.relevant_hashes {
        let (path, _) = entry
            .rsplit_once('=')
            .ok_or(PreflightError::InvalidIdentity)?;
        if !hashed.insert(path) {
            return Err(PreflightError::InvalidIdentity);
        }
    }
    if dirty_paths != hashed {
        return Err(PreflightError::InvalidIdentity);
    }
    let hash = baseline_fingerprint(baseline);
    validate_hash(&hash).map_err(|_| PreflightError::InvalidIdentity)?;
    Ok(hash)
}

fn validate_pin(pin: &BasePin) -> Result<(), PreflightError> {
    for value in [
        &pin.project_id,
        &pin.parent_task_id,
        &pin.workspace_binding_id,
    ] {
        validate_reference(value, MAX_REFERENCE_BYTES)
            .map_err(|_| PreflightError::InvalidIdentity)?;
    }
    validate_commit_id(&pin.git_head).map_err(|_| PreflightError::InvalidIdentity)?;
    validate_hash(&pin.snapshot_sha256).map_err(|_| PreflightError::InvalidIdentity)?;
    validate_hash(&pin.dirty_fingerprint).map_err(|_| PreflightError::InvalidIdentity)?;
    if pin.grant_revision == 0 {
        return Err(PreflightError::InvalidIdentity);
    }
    Ok(())
}

// The first stage intentionally accepts only unambiguous ASCII logical names.
// Do not guess Windows Unicode normalization, 8.3 aliases, reserved devices,
// or trailing dot/space semantics. Future support requires canonical OS proof.
fn portable_path(path: &str) -> Result<(), PreflightError> {
    validate_path(path).map_err(|_| PreflightError::InvalidPath)?;
    if !path.is_ascii() || is_sensitive_path(path) {
        return Err(PreflightError::InvalidPath);
    }
    for part in path.split('/') {
        let lower = part.to_ascii_lowercase();
        let stem = lower.split('.').next().unwrap_or_default();
        let reserved = matches!(stem, "con" | "prn" | "aux" | "nul" | "clock$")
            || stem
                .strip_prefix("com")
                .is_some_and(|suffix| suffix.len() == 1 && suffix.as_bytes()[0].is_ascii_digit())
            || stem
                .strip_prefix("lpt")
                .is_some_and(|suffix| suffix.len() == 1 && suffix.as_bytes()[0].is_ascii_digit());
        if reserved
            || part.starts_with(' ')
            || part.ends_with(' ')
            || part.ends_with('.')
            || part
                .chars()
                .any(|c| matches!(c, '~' | '<' | '>' | '"' | '|' | '?' | '*'))
            || matches!(lower.as_str(), ".ssh" | "secrets" | ".env")
            || lower.starts_with(".env.")
            || is_sensitive_path(part)
        {
            return Err(PreflightError::InvalidPath);
        }
    }
    Ok(())
}

fn in_scope(path: &str, scope: &str) -> bool {
    path == scope
        || path
            .strip_prefix(scope)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn overlaps(first: &str, second: &str) -> bool {
    let first = first.to_ascii_lowercase();
    let second = second.to_ascii_lowercase();
    in_scope(&first, &second) || in_scope(&second, &first)
}

fn conflicting_spelling(first: &str, second: &str) -> bool {
    // Different spellings of a common ancestor are also ambiguous on Windows.
    for (a, b) in first.split('/').zip(second.split('/')) {
        if a == b {
            continue;
        }
        return a.eq_ignore_ascii_case(b);
    }
    false
}

fn validate_file(identity: &FileIdentity) -> Result<(), PreflightError> {
    match identity {
        FileIdentity::Missing => Ok(()),
        FileIdentity::Regular(hash) => {
            validate_hash(hash).map_err(|_| PreflightError::UnknownFileState)
        }
        FileIdentity::Unsupported | FileIdentity::Unknown => Err(PreflightError::UnknownFileState),
    }
}

/// Validate a complete set of independently prepared drafts against freshly
/// observed, trusted parent state. No filesystem, Git, model, or network
/// operation occurs. Never dispatch or publish solely because this returns Ok.
pub fn preflight(input: PreflightInput<'_>) -> Result<PreflightManifest, PreflightError> {
    validate_pin(input.pinned)?;
    validate_pin(input.current)?;
    if input.project_grant != GrantState::Active {
        return Err(PreflightError::GrantUnavailable);
    }
    if input.pinned != input.current
        || input.current_dirty.head_commit.as_deref() != Some(input.pinned.git_head.as_str())
        || pin_dirty_baseline(input.current_dirty)? != input.pinned.dirty_fingerprint
    {
        return Err(PreflightError::StaleBase);
    }
    if input.expected_children.len() > MAX_PATHS
        || input.drafts.len() > MAX_PATHS
        || input.observations.len() > MAX_PATHS
    {
        return Err(PreflightError::LimitExceeded);
    }
    // An ambiguous dirty-path spelling cannot safely be compared against
    // ASCII drafts. Do not silently hide it behind a case-folded lookup.
    if input
        .current_dirty
        .tracked_modified
        .iter()
        .chain(input.current_dirty.staged.iter())
        .chain(input.current_dirty.untracked.iter())
        .any(|path| {
            !path.is_ascii()
                || path
                    .split('/')
                    .any(|part| part.contains('~') || part.ends_with('.') || part.ends_with(' '))
        })
    {
        return Err(PreflightError::UnknownFileState);
    }
    let mut expected = BTreeMap::new();
    for child in input.expected_children {
        validate_reference(&child.child_task_id, MAX_REFERENCE_BYTES)
            .map_err(|_| PreflightError::InvalidIdentity)?;
        if child.child_task_id == input.pinned.parent_task_id || child.grant_revision == 0 {
            return Err(PreflightError::InvalidIdentity);
        }
        if child.grant != GrantState::Active {
            return Err(PreflightError::GrantUnavailable);
        }
        portable_path(&child.scope)?;
        if expected
            .insert(child.child_task_id.as_str(), child)
            .is_some()
        {
            return Err(PreflightError::ChildMismatch);
        }
    }
    let mut seen = BTreeSet::new();
    let mut changes: BTreeMap<String, AcceptedChange> = BTreeMap::new();
    for draft in input.drafts {
        let child = expected
            .get(draft.child_task_id.as_str())
            .ok_or(PreflightError::ChildMismatch)?;
        if !seen.insert(draft.child_task_id.as_str()) {
            return Err(PreflightError::ChildMismatch);
        }
        if draft.grant_revision != child.grant_revision {
            return Err(PreflightError::GrantUnavailable);
        }
        if &draft.base != input.pinned {
            return Err(PreflightError::StaleBase);
        }
        if draft.status != DraftStatus::Ready {
            return Err(PreflightError::ChildNotReady);
        }
        if changes.len().saturating_add(draft.changes.len()) > MAX_PATHS {
            return Err(PreflightError::LimitExceeded);
        }
        for change in &draft.changes {
            portable_path(&change.path)?;
            let scope_allowed = match child.scope_kind {
                ScopeKind::File => change.path == child.scope,
                ScopeKind::Directory => {
                    change.path != child.scope && in_scope(&change.path, &child.scope)
                }
            };
            if !scope_allowed {
                return Err(PreflightError::InvalidPath);
            }
            validate_file(&change.before)?;
            validate_file(&change.after)?;
            if change.attribution != PathAttribution::AgentAuthored || change.before == change.after
            {
                return Err(PreflightError::InvalidTransition);
            }
            for other in changes.keys() {
                if overlaps(&change.path, other) || conflicting_spelling(&change.path, other) {
                    let mut paths = [change.path.clone(), other.clone()];
                    paths.sort();
                    return Err(PreflightError::PathConflict {
                        first: paths[0].clone(),
                        second: paths[1].clone(),
                    });
                }
            }
            // Existing tracked/staged/untracked user and external paths are
            // never attributed to a child or overwritten by integration.
            if input
                .current_dirty
                .tracked_modified
                .iter()
                .chain(input.current_dirty.staged.iter())
                .chain(input.current_dirty.untracked.iter())
                .any(|path| {
                    overlaps(&change.path, path) || conflicting_spelling(&change.path, path)
                })
            {
                return Err(PreflightError::DirtyConflict {
                    path: change.path.clone(),
                });
            }
            changes.insert(
                change.path.clone(),
                AcceptedChange {
                    child_task_id: child.child_task_id.clone(),
                    child_grant_revision: child.grant_revision,
                    change: change.clone(),
                },
            );
        }
    }
    if seen.len() != expected.len() {
        return Err(PreflightError::ChildMismatch);
    }
    if changes.is_empty() {
        return Err(PreflightError::NoChanges);
    }
    let mut observed = BTreeSet::new();
    for observation in input.observations {
        let change = changes
            .get(&observation.path)
            .ok_or(PreflightError::ObservationMismatch)?;
        if !observed.insert(observation.path.as_str()) {
            return Err(PreflightError::ObservationMismatch);
        }
        if observation.ancestry != Ancestry::Verified {
            return Err(PreflightError::UnknownFileState);
        }
        validate_file(&observation.identity)?;
        if observation.identity != change.change.before {
            return Err(PreflightError::StaleFile);
        }
    }
    if observed.len() != changes.len() {
        return Err(PreflightError::ObservationMismatch);
    }
    let changes: Vec<_> = changes.into_values().collect();
    // Include empty successful child assignments and their grant revisions,
    // not only changed files; an omitted child must change validation.
    let children: Vec<_> = expected
        .into_values()
        .map(|child| AcceptedChild {
            child_task_id: child.child_task_id.clone(),
            grant_revision: child.grant_revision,
            scope: child.scope.clone(),
            scope_kind: child.scope_kind,
        })
        .collect();
    let bytes = serde_json::to_vec(&(input.pinned, &children, &changes))
        .map_err(|_| PreflightError::InvalidIdentity)?;
    Ok(PreflightManifest {
        base: input.pinned.clone(),
        children,
        changes,
        digest: sha256(&bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(hex: char) -> FileIdentity {
        FileIdentity::Regular(hex.to_string().repeat(64))
    }

    struct Fixture {
        pinned: BasePin,
        current: BasePin,
        dirty: GitDirtyBaseline,
        children: Vec<ExpectedChild>,
        drafts: Vec<ChildDraft>,
        observations: Vec<PathObservation>,
        project_grant: GrantState,
    }

    impl Fixture {
        fn new() -> Self {
            let dirty = GitDirtyBaseline {
                head_commit: Some("a".repeat(40)),
                ..Default::default()
            };
            let pinned = BasePin {
                project_id: "project".into(),
                parent_task_id: "queen-task".into(),
                workspace_binding_id: "canonical-workspace".into(),
                git_head: "a".repeat(40),
                snapshot_sha256: "b".repeat(64),
                dirty_fingerprint: pin_dirty_baseline(&dirty).unwrap(),
                grant_revision: 4,
            };
            let children = ["alpha", "beta"]
                .into_iter()
                .map(|id| ExpectedChild {
                    child_task_id: id.into(),
                    scope: "src".into(),
                    scope_kind: ScopeKind::Directory,
                    grant_revision: 2,
                    grant: GrantState::Active,
                })
                .collect::<Vec<_>>();
            let drafts = [("alpha", "src/a.rs"), ("beta", "src/b.rs")]
                .into_iter()
                .map(|(id, path)| ChildDraft {
                    child_task_id: id.into(),
                    grant_revision: 2,
                    base: pinned.clone(),
                    status: DraftStatus::Ready,
                    changes: vec![DraftChange {
                        path: path.into(),
                        before: file('c'),
                        after: file('d'),
                        attribution: PathAttribution::AgentAuthored,
                    }],
                })
                .collect::<Vec<_>>();
            let observations = drafts
                .iter()
                .flat_map(|draft| draft.changes.iter())
                .map(|change| PathObservation {
                    path: change.path.clone(),
                    identity: change.before.clone(),
                    ancestry: Ancestry::Verified,
                })
                .collect();
            Self {
                current: pinned.clone(),
                pinned,
                dirty,
                children,
                drafts,
                observations,
                project_grant: GrantState::Active,
            }
        }

        fn check(&self) -> Result<PreflightManifest, PreflightError> {
            preflight(PreflightInput {
                pinned: &self.pinned,
                current: &self.current,
                project_grant: self.project_grant,
                current_dirty: &self.dirty,
                expected_children: &self.children,
                drafts: &self.drafts,
                observations: &self.observations,
            })
        }

        fn rename_proposal(&mut self, index: usize, path: &str) {
            self.drafts[index].changes[0].path = path.into();
            self.observations[index].path = path.into();
        }

        fn pin_existing_dirty(&mut self, path: &str) {
            self.dirty.tracked_modified.push(path.into());
            self.dirty
                .relevant_hashes
                .push(format!("{path}={}", "e".repeat(64)));
            self.pinned.dirty_fingerprint = pin_dirty_baseline(&self.dirty).unwrap();
            self.current = self.pinned.clone();
            for draft in &mut self.drafts {
                draft.base = self.pinned.clone();
            }
        }
    }

    #[test]
    fn disjoint_drafts_are_deterministic_and_include_the_full_grant_roster() {
        let mut f = Fixture::new();
        let first = f.check().unwrap();
        assert_eq!(first.changes.len(), 2);
        assert_eq!(first.children.len(), 2);
        assert_eq!(first.changes[0].child_task_id, "alpha");
        assert_eq!(first.digest.len(), 64);
        f.children.reverse();
        f.drafts.reverse();
        f.observations.reverse();
        assert_eq!(f.check().unwrap(), first);
        // No-op child still belongs to the exact expected assignment set.
        f.drafts[0].changes.clear();
        f.observations.remove(0);
        let reduced = f.check().unwrap();
        assert_eq!(reduced.changes.len(), 1);
        assert_eq!(reduced.children.len(), 2);
        assert_ne!(reduced.digest, first.digest);
    }

    #[test]
    fn path_collisions_include_ancestry_and_windows_case() {
        for (first, second) in [
            ("src/a.rs", "src/a.rs"),
            ("src/a.rs", "src/A.RS"),
            ("src/dir", "src/dir/a.rs"),
            ("src/Foo/a.rs", "src/foo/b.rs"),
        ] {
            let mut f = Fixture::new();
            f.rename_proposal(0, first);
            f.rename_proposal(1, second);
            assert!(matches!(
                f.check(),
                Err(PreflightError::PathConflict { .. })
            ));
        }
        let mut f = Fixture::new();
        f.rename_proposal(0, "src/alpha");
        f.rename_proposal(1, "src/alphabet/b.rs");
        assert!(f.check().is_ok());
    }

    #[test]
    fn unsafe_and_out_of_scope_paths_fail_before_observation() {
        for path in [
            "../outside",
            "/absolute",
            "C:/file",
            "src/CON.txt",
            "src/NUL",
            "src/name. ",
            "src/alias~1.txt",
            "src/.git/config",
            "src/.env.local",
            "src/secret.key",
            "src/secrets/a",
            "src/документ",
            "docs/file",
            "src/AUX.rs",
            "src/foo:bar",
            "src/a?b",
        ] {
            let mut f = Fixture::new();
            f.rename_proposal(0, path);
            assert_eq!(f.check(), Err(PreflightError::InvalidPath), "{path}");
        }
        let mut f = Fixture::new();
        f.children[0].scope = "src/a".into();
        assert_eq!(f.check(), Err(PreflightError::InvalidPath));
        f.children[0].scope = "src/a.rs".into();
        f.children[0].scope_kind = ScopeKind::File;
        assert!(f.check().is_ok());
        f.rename_proposal(0, "src/a.rs/child");
        assert_eq!(f.check(), Err(PreflightError::InvalidPath));
    }

    #[test]
    fn current_base_and_grant_must_match_exactly() {
        let mut f = Fixture::new();
        f.current.snapshot_sha256 = "f".repeat(64);
        assert_eq!(f.check(), Err(PreflightError::StaleBase));
        f.current = f.pinned.clone();
        f.current.grant_revision += 1;
        assert_eq!(f.check(), Err(PreflightError::StaleBase));
        f.current = f.pinned.clone();
        f.dirty.head_commit = Some("f".repeat(40));
        assert_eq!(f.check(), Err(PreflightError::StaleBase));
        f.dirty.head_commit = Some(f.pinned.git_head.clone());
        f.drafts[0].base.git_head = "f".repeat(40);
        assert_eq!(f.check(), Err(PreflightError::StaleBase));
        f.drafts[0].base = f.pinned.clone();
        for state in [GrantState::Paused, GrantState::Revoked, GrantState::Unknown] {
            f.project_grant = state;
            assert_eq!(f.check(), Err(PreflightError::GrantUnavailable));
        }
        f.project_grant = GrantState::Active;
        f.children[0].grant = GrantState::Revoked;
        assert_eq!(f.check(), Err(PreflightError::GrantUnavailable));
        f.children[0].grant = GrantState::Active;
        f.drafts[0].grant_revision += 1;
        assert_eq!(f.check(), Err(PreflightError::GrantUnavailable));
    }

    #[test]
    fn expected_receipts_are_complete_unique_and_ready() {
        for status in [
            DraftStatus::Cancelled,
            DraftStatus::Failed,
            DraftStatus::Unknown,
        ] {
            let mut f = Fixture::new();
            f.drafts[0].status = status;
            assert_eq!(f.check(), Err(PreflightError::ChildNotReady));
        }
        let mut f = Fixture::new();
        f.drafts.pop();
        assert_eq!(f.check(), Err(PreflightError::ChildMismatch));
        let mut f = Fixture::new();
        f.drafts[1].child_task_id = "alpha".into();
        assert_eq!(f.check(), Err(PreflightError::ChildMismatch));
        let mut f = Fixture::new();
        f.drafts[1].child_task_id = "unknown-child".into();
        assert_eq!(f.check(), Err(PreflightError::ChildMismatch));
        let mut f = Fixture::new();
        f.children[1].child_task_id = "alpha".into();
        assert_eq!(f.check(), Err(PreflightError::ChildMismatch));
    }

    #[test]
    fn current_path_observations_and_hashes_are_exact() {
        let mut f = Fixture::new();
        f.observations.pop();
        assert_eq!(f.check(), Err(PreflightError::ObservationMismatch));
        let mut f = Fixture::new();
        f.observations[0].ancestry = Ancestry::Unknown;
        assert_eq!(f.check(), Err(PreflightError::UnknownFileState));
        f.observations[0].ancestry = Ancestry::Unsafe;
        assert_eq!(f.check(), Err(PreflightError::UnknownFileState));
        f.observations[0].ancestry = Ancestry::Verified;
        f.observations[0].identity = FileIdentity::Unsupported;
        assert_eq!(f.check(), Err(PreflightError::UnknownFileState));
        f.observations[0].identity = file('f');
        assert_eq!(f.check(), Err(PreflightError::StaleFile));
        f.observations[0].identity = file('c');
        f.observations[1].path = "src/a.rs".into();
        assert_eq!(f.check(), Err(PreflightError::ObservationMismatch));
    }

    #[test]
    fn existing_dirty_paths_are_never_integrated_or_attributed_to_children() {
        let mut f = Fixture::new();
        f.pin_existing_dirty("src/A.RS");
        assert!(matches!(
            f.check(),
            Err(PreflightError::DirtyConflict { .. })
        ));
        let mut f = Fixture::new();
        f.pin_existing_dirty("src");
        assert!(matches!(
            f.check(),
            Err(PreflightError::DirtyConflict { .. })
        ));
        let mut f = Fixture::new();
        f.pin_existing_dirty("docs/user.md");
        assert!(f.check().is_ok());
        let mut f = Fixture::new();
        f.pin_existing_dirty("docs/alias~1");
        assert_eq!(f.check(), Err(PreflightError::UnknownFileState));
    }

    #[test]
    fn transitions_require_agent_attribution_and_known_changed_identity() {
        let mut f = Fixture::new();
        f.drafts[0].changes[0].attribution = PathAttribution::ExternalConcurrent;
        assert_eq!(f.check(), Err(PreflightError::InvalidTransition));
        f.drafts[0].changes[0].attribution = PathAttribution::AgentAuthored;
        f.drafts[0].changes[0].after = FileIdentity::Unknown;
        assert_eq!(f.check(), Err(PreflightError::UnknownFileState));
        f.drafts[0].changes[0].after = file('c');
        assert_eq!(f.check(), Err(PreflightError::InvalidTransition));
        f.drafts[0].changes[0].after = FileIdentity::Missing;
        assert!(f.check().is_ok());
        f.drafts[0].changes[0].before = FileIdentity::Missing;
        f.drafts[0].changes[0].after = file('d');
        f.observations[0].identity = FileIdentity::Missing;
        assert!(f.check().is_ok());
    }

    #[test]
    fn empty_and_oversized_waves_do_not_produce_a_manifest() {
        let mut f = Fixture::new();
        f.drafts.iter_mut().for_each(|draft| draft.changes.clear());
        f.observations.clear();
        assert_eq!(f.check(), Err(PreflightError::NoChanges));
        let mut f = Fixture::new();
        let change = f.drafts[0].changes[0].clone();
        f.drafts[0].changes = vec![change; MAX_PATHS + 1];
        assert_eq!(f.check(), Err(PreflightError::LimitExceeded));
    }
}
