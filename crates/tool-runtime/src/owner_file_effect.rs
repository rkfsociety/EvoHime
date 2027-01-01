//! Closed, existing-file effect worker for owner-authorized ordinary chats.
//! No registry route installs this worker. Core must supply a one-shot permit
//! holding its effect gate and durably finish the exact operation before
//! releasing the gate. This module never grants a permission.

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const MAX_BYTES: usize = 1024 * 1024;

/// Immutable receipt material. Core additionally binds its project, grant,
/// owner generation, task, approval and operation identifiers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnerFileEffectBinding {
    /// Canonical native project root validated during preparation.
    pub root: PathBuf,
    /// Validated relative path within the project root.
    pub path: String,
    /// Exact supported operation name: write or edit.
    pub tool: String,
    /// SHA-256 digest binding the operation and its exact semantic input.
    pub input_digest: String,
    /// SHA-256 digest binding the root, path and native file identities.
    pub target_digest: String,
    /// Required SHA-256 hash of the existing file bytes.
    pub expected_hash: String,
    /// Expected SHA-256 hash of the prepared replacement bytes.
    pub result_hash: String,
}

/// A capability issued only by the trusted Core authorization path.
/// Implementations own the actual effect gate, not a boolean authorization.
pub trait OwnerFileEffectPermit: Send + 'static {
    /// Return the immutable effect binding authorized by this permit.
    fn binding(&self) -> &OwnerFileEffectBinding;
    /// Last non-async deadline/cancellation check immediately before mutation.
    /// Must not drop the effect gate or admit a competing policy change.
    fn may_start(&self) -> bool;
    /// Persist the exact terminal state (or quarantine an unknown outcome)
    /// before releasing the owned gate. Must not panic or repeat the effect.
    fn finish(self: Box<Self>, terminal: &OwnerFileEffectTerminal);
}

#[derive(Clone, Debug, Eq, PartialEq)]
/// Terminal native worker outcome used for durable Core reconciliation.
pub enum OwnerFileEffectTerminal {
    /// Effect refused before attempting a native write.
    Rejected {
        /// Machine-readable refusal reason.
        code: &'static str,
    },
    /// Replacement flushed and verified by reading the same file handle.
    Committed {
        /// Verified SHA-256 hash of the replacement bytes.
        new_hash: String,
        /// Number of verified replacement bytes.
        bytes: usize,
    },
    /// Mutation may have occurred; Core must reconcile rather than retry.
    Unknown {
        /// Machine-readable uncertainty reason.
        code: &'static str,
    },
}

#[derive(Debug, thiserror::Error)]
/// Read-only preparation or input-validation failure.
pub enum OwnerFileEffectError {
    /// Owner-file effects are unavailable on the current platform.
    #[error("owner_file_effect_unavailable")]
    Unavailable,
    /// Input, target, or existing revision was refused with a fixed reason code.
    #[error("owner file effect refused: {0}")]
    Rejected(&'static str),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteInput {
    path: String,
    content: String,
    expected_hash: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditInput {
    path: String,
    expected_hash: String,
    patch: Option<String>,
    old_text: Option<String>,
    new_text: Option<String>,
}

enum Input {
    Write(WriteInput),
    Edit(EditInput),
}

#[cfg(windows)]
fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn digest_fields(fields: &[&str]) -> String {
    let mut digest = Sha256::new();
    for field in fields {
        digest.update((field.len() as u64).to_be_bytes());
        digest.update(field.as_bytes());
    }
    hex::encode(digest.finalize())
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// Narrow pilot: ASCII ordinary paths only. No namespaces, streams, DOS
/// devices, short-name aliases, hidden/secret/configuration boundaries.
fn checked_relative(value: &str) -> Result<String, OwnerFileEffectError> {
    let denied = OwnerFileEffectError::Rejected("invalid_or_protected_path");
    if value.is_empty() || value.len() > 1024 || value.contains('\\') {
        return Err(denied);
    }
    let parts: Vec<_> = value.split('/').collect();
    if parts.len() > 32 {
        return Err(denied);
    }
    for part in &parts {
        let lower = part.to_ascii_lowercase();
        let stem = lower.split('.').next().unwrap_or("");
        if part.is_empty()
            || part.starts_with('.')
            || part.ends_with('.')
            || part.ends_with(' ')
            || part.len() > 128
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b' '))
            || matches!(stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
            || (stem.len() == 4
                && (stem.starts_with("com") || stem.starts_with("lpt"))
                && stem.as_bytes()[3].is_ascii_digit())
            || matches!(
                lower.as_str(),
                "agents.md"
                    | "claude.md"
                    | "gemini.md"
                    | "node_modules"
                    | "target"
                    | "credentials"
                    | "secrets"
                    | "keys"
                    | "runtime"
                    | "appdata"
            )
            || lower.contains("secret")
            || lower.contains("credential")
            || lower.contains("password")
            || lower.ends_with(".pem")
            || lower.ends_with(".key")
            || lower.ends_with(".pfx")
            || lower.ends_with(".p12")
            || lower.ends_with(".jks")
            || lower.ends_with(".keystore")
            || lower.ends_with(".sqlite")
            || lower.ends_with(".db")
        {
            return Err(denied);
        }
    }
    Ok(parts.join("/"))
}

impl Input {
    fn parse(tool: &str, value: Value) -> Result<Self, OwnerFileEffectError> {
        let invalid = |_| OwnerFileEffectError::Rejected("invalid_input");
        match tool {
            "write" => {
                let input: WriteInput = serde_json::from_value(value).map_err(invalid)?;
                if input.content.len() > MAX_BYTES || !valid_hash(&input.expected_hash) {
                    return Err(OwnerFileEffectError::Rejected("invalid_input"));
                }
                checked_relative(&input.path)?;
                Ok(Self::Write(input))
            }
            "edit" => {
                let input: EditInput = serde_json::from_value(value).map_err(invalid)?;
                let valid = match (&input.patch, &input.old_text, &input.new_text) {
                    (Some(patch), None, None) => {
                        !patch.is_empty() && patch.len() <= crate::tools::patch::MAX_PATCH_BYTES
                    }
                    (None, Some(old), Some(new)) => {
                        !old.is_empty()
                            && old.len() <= crate::tools::patch::MAX_PATCH_BYTES
                            && new.len() <= crate::tools::patch::MAX_PATCH_BYTES
                    }
                    _ => false,
                };
                if !valid || !valid_hash(&input.expected_hash) {
                    return Err(OwnerFileEffectError::Rejected("invalid_input"));
                }
                checked_relative(&input.path)?;
                Ok(Self::Edit(input))
            }
            _ => Err(OwnerFileEffectError::Rejected("tool_not_allowed")),
        }
    }

    fn path(&self) -> &str {
        match self {
            Self::Write(v) => &v.path,
            Self::Edit(v) => &v.path,
        }
    }

    fn expected(&self) -> &str {
        match self {
            Self::Write(v) => &v.expected_hash,
            Self::Edit(v) => &v.expected_hash,
        }
    }

    fn digest(&self) -> String {
        match self {
            Self::Write(v) => digest_fields(&[
                "owner-file-effect-input-v1",
                "write",
                &v.path,
                &v.expected_hash,
                &v.content,
            ]),
            Self::Edit(v) => match (&v.patch, &v.old_text, &v.new_text) {
                (Some(patch), None, None) => digest_fields(&[
                    "owner-file-effect-input-v1",
                    "edit",
                    &v.path,
                    &v.expected_hash,
                    "patch",
                    patch,
                ]),
                (None, Some(old), Some(new)) => digest_fields(&[
                    "owner-file-effect-input-v1",
                    "edit",
                    &v.path,
                    &v.expected_hash,
                    "replace",
                    old,
                    new,
                ]),
                _ => String::new(),
            },
        }
    }

    #[cfg(windows)]
    fn replacement(&self, original: &str) -> Result<Vec<u8>, OwnerFileEffectError> {
        let result = match self {
            Self::Write(v) => v.content.clone(),
            Self::Edit(v) => crate::tools::patch::render_owner_edit(
                original,
                serde_json::json!({
                    "path": v.path, "expected_hash": v.expected_hash,
                    "patch": v.patch, "old_text": v.old_text, "new_text": v.new_text,
                }),
            )
            .map_err(|_| OwnerFileEffectError::Rejected("edit_conflict"))?,
        };
        if result.len() > MAX_BYTES {
            return Err(OwnerFileEffectError::Rejected("result_too_large"));
        }
        Ok(result.into_bytes())
    }
}

/// Prepared data is private and cannot be changed after owner authorization.
/// Preparing reads an existing regular file only and does not mutate it.
/// Invoke prepare on a bounded Core blocking worker, outside database locks.
pub struct OwnerFileEffect {
    binding: OwnerFileEffectBinding,
    #[cfg(windows)]
    replacement: Vec<u8>,
}

impl OwnerFileEffect {
    /// Prepare a bounded replacement for an existing UTF-8 file without mutation.
    /// Call from a bounded blocking worker outside database locks.
    pub fn prepare(root: &Path, tool: &str, input: Value) -> Result<Self, OwnerFileEffectError> {
        let input = Input::parse(tool, input)?;
        #[cfg(not(windows))]
        {
            let _ = (root, tool, input.path(), input.expected(), input.digest());
            Err(OwnerFileEffectError::Unavailable)
        }
        #[cfg(windows)]
        {
            let root = native::root_path(root)?;
            let path = checked_relative(input.path())?;
            let mut opened = native::open(&root, &path, false)?;
            let original = opened.read()?;
            if hash(&original) != input.expected() {
                return Err(OwnerFileEffectError::Rejected("stale_revision"));
            }
            let original = std::str::from_utf8(&original)
                .map_err(|_| OwnerFileEffectError::Rejected("not_utf8"))?;
            let replacement = input.replacement(original)?;
            let binding = OwnerFileEffectBinding {
                target_digest: opened.digest(&root, &path)?,
                root,
                path,
                tool: tool.to_owned(),
                input_digest: input.digest(),
                expected_hash: input.expected().to_owned(),
                result_hash: hash(&replacement),
            };
            Ok(Self {
                binding,
                replacement,
            })
        }
    }

    /// Return the exact immutable binding the Core permit must match.
    pub fn binding(&self) -> &OwnerFileEffectBinding {
        &self.binding
    }

    /// The owned gate lives inside the blocking closure. Dropping or timing
    /// out the caller's JoinHandle cannot detach the native I/O from
    /// its permit. Never abort a queued blocking job: Core must reconcile any
    /// unstarted/aborted job as unknown. Callers must never retry from a timeout; reconcile durable
    /// state instead. Core must persist intent before calling spawn.
    pub fn spawn(
        self,
        permit: Box<dyn OwnerFileEffectPermit>,
    ) -> tokio::task::JoinHandle<OwnerFileEffectTerminal> {
        tokio::task::spawn_blocking(move || {
            let terminal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if permit.binding() != self.binding() {
                    return OwnerFileEffectTerminal::Rejected {
                        code: "permit_binding_mismatch",
                    };
                }
                self.execute(permit.as_ref())
            }))
            .unwrap_or(OwnerFileEffectTerminal::Unknown {
                code: "worker_panicked",
            });
            permit.finish(&terminal);
            terminal
        })
    }

    #[cfg(not(windows))]
    fn execute(self, _permit: &dyn OwnerFileEffectPermit) -> OwnerFileEffectTerminal {
        OwnerFileEffectTerminal::Rejected {
            code: "platform_unavailable",
        }
    }

    #[cfg(windows)]
    fn execute(self, permit: &dyn OwnerFileEffectPermit) -> OwnerFileEffectTerminal {
        use std::io::{Seek, SeekFrom, Write};
        let rejected = |code| OwnerFileEffectTerminal::Rejected { code };
        let unknown = || OwnerFileEffectTerminal::Unknown {
            code: "write_outcome_unknown",
        };
        let Ok(mut opened) = native::open(&self.binding.root, &self.binding.path, true) else {
            return rejected("target_not_available");
        };
        if opened
            .digest(&self.binding.root, &self.binding.path)
            .ok()
            .as_deref()
            != Some(self.binding.target_digest.as_str())
        {
            return rejected("target_identity_changed");
        }
        let Ok(original) = opened.read() else {
            return rejected("target_not_readable");
        };
        if hash(&original) != self.binding.expected_hash
            || hash(&self.replacement) != self.binding.result_hash
        {
            return rejected("stale_revision");
        }
        if opened.file.seek(SeekFrom::Start(0)).is_err()
            || !opened.identity_unchanged()
            || !permit.may_start()
        {
            return rejected("effect_not_startable");
        }
        // Once the first native write has been attempted, all errors are
        // unknown rather than safely retryable, including truncation/flush.
        if opened.file.write_all(&self.replacement).is_err()
            || opened.file.set_len(self.replacement.len() as u64).is_err()
            || opened.file.sync_all().is_err()
            || !opened.identity_unchanged()
        {
            return unknown();
        }
        match opened.read() {
            Ok(actual) if hash(&actual) == self.binding.result_hash => {
                OwnerFileEffectTerminal::Committed {
                    new_hash: self.binding.result_hash,
                    bytes: actual.len(),
                }
            }
            _ => unknown(),
        }
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::{
        fs::{File, OpenOptions},
        io::{Read, Seek, SeekFrom},
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
        path::{Component, Prefix},
    };
    use windows_sys::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            GetDriveTypeW, GetFileInformationByHandle, GetFileType, GetFinalPathNameByHandleW,
            GetVolumeInformationByHandleW, BY_HANDLE_FILE_INFORMATION,
        },
    };

    const REPARSE: u32 = 0x400;
    const DIRECTORY: u32 = 0x10;
    const OPEN_REPARSE: u32 = 0x0020_0000;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const SHARE_READ: u32 = 1;

    #[derive(Clone, Copy, Eq, PartialEq)]
    struct Identity {
        volume: u32,
        index: u64,
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn metadata(file: &File, directory: bool) -> Result<Identity, OwnerFileEffectError> {
        let deny = || OwnerFileEffectError::Rejected("unsafe_target");
        // GetFileInformationByHandle writes a fixed repr(C) structure.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        let handle = file.as_raw_handle() as HANDLE;
        if unsafe { GetFileType(handle) } != 1
            || unsafe { GetFileInformationByHandle(handle, &mut info) } == 0
            || info.dwFileAttributes & REPARSE != 0
            || (info.dwFileAttributes & DIRECTORY != 0) != directory
            || (!directory && info.nNumberOfLinks != 1)
        {
            return Err(deny());
        }
        let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        if index == 0 || info.dwVolumeSerialNumber == 0 {
            return Err(deny());
        }
        Ok(Identity {
            volume: info.dwVolumeSerialNumber,
            index,
        })
    }

    fn final_path(file: &File, expected: &Path) -> bool {
        let mut buffer = vec![0u16; 32768];
        let count = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle() as HANDLE,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                0,
            )
        } as usize;
        if count == 0 || count >= buffer.len() {
            return false;
        }
        let Ok(actual) = String::from_utf16(&buffer[..count]) else {
            return false;
        };
        let Some(expected) = expected.to_str() else {
            return false;
        };
        // Input paths cannot contain short-name aliases or alternative
        // namespaces; normalized handle names must match the opened chain.
        actual
            .strip_prefix(r"\\?\")
            .is_some_and(|p| p.eq_ignore_ascii_case(expected))
    }

    fn ntfs(file: &File) -> bool {
        let mut name = [0u16; 16];
        let ok = unsafe {
            GetVolumeInformationByHandleW(
                file.as_raw_handle() as HANDLE,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                name.as_mut_ptr(),
                name.len() as u32,
            )
        } != 0;
        ok && name[..5] == [78, 84, 70, 83, 0]
    }

    pub(super) fn root_path(root: &Path) -> Result<PathBuf, OwnerFileEffectError> {
        let deny = || OwnerFileEffectError::Rejected("unsafe_root");
        let s = root.to_str().ok_or_else(deny)?;
        let s = s.strip_prefix(r"\\?\").unwrap_or(s);
        let path = PathBuf::from(s);
        let mut components = path.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return Err(deny());
        };
        let Prefix::Disk(letter) = prefix.kind() else {
            return Err(deny());
        };
        if components.next() != Some(Component::RootDir) {
            return Err(deny());
        }
        let drive = format!("{}:\\", char::from(letter));
        // No UNC, removable devices, network redirections, or virtual devices.
        if unsafe { GetDriveTypeW(wide(&drive).as_ptr()) } != 3 {
            return Err(deny());
        }
        let mut canonical = PathBuf::from(drive);
        let mut count = 0;
        for component in components {
            let Component::Normal(value) = component else {
                return Err(deny());
            };
            let Some(value) = value.to_str() else {
                return Err(deny());
            };
            if value.starts_with('.')
                || value.ends_with('.')
                || value.ends_with(' ')
                || value.contains(':')
                || value.contains('~')
            {
                return Err(deny());
            }
            canonical.push(value);
            count += 1;
        }
        if count == 0
            || canonical
                .to_str()
                .is_none_or(|v| !v.eq_ignore_ascii_case(s))
        {
            return Err(deny());
        }
        Ok(canonical)
    }

    pub(super) struct Opened {
        // Keep every ancestor pinned against rename/delete until the file
        // effect ends. FILE_SHARE_READ denies conflicting writes and deletes.
        _ancestors: Vec<File>,
        pub(super) file: File,
        root_id: Identity,
        file_id: Identity,
    }

    pub(super) fn open(
        root: &Path,
        relative: &str,
        write: bool,
    ) -> Result<Opened, OwnerFileEffectError> {
        let deny = || OwnerFileEffectError::Rejected("unsafe_target");
        let root = root_path(root)?;
        checked_relative(relative)?;
        let mut ancestors = Vec::new();
        let mut current = PathBuf::new();
        let mut volume = None;
        let mut root_id = None;
        let root_components: Vec<_> = root.components().collect();
        let root_len = root_components.len();
        // Open and pin the volume root, project ancestors, then relative
        // ancestors one at a time without ever following reparse points.
        for (i, component) in root_components.into_iter().enumerate() {
            current.push(component.as_os_str());
            if i == 0 {
                continue;
            }
            let directory = OpenOptions::new()
                .read(true)
                .share_mode(SHARE_READ)
                .custom_flags(OPEN_REPARSE | BACKUP_SEMANTICS)
                .open(&current)
                .map_err(|_| deny())?;
            let id = metadata(&directory, true)?;
            if !final_path(&directory, &current)
                || volume.is_some_and(|v| v != id.volume)
                || (volume.is_none() && !ntfs(&directory))
            {
                return Err(deny());
            }
            volume = Some(id.volume);
            if i + 1 == root_len {
                root_id = Some(id);
            }
            ancestors.push(directory);
        }
        let root_id = root_id.ok_or_else(deny)?;
        let parts: Vec<_> = relative.split('/').collect();
        for part in &parts[..parts.len() - 1] {
            current.push(part);
            let directory = OpenOptions::new()
                .read(true)
                .share_mode(SHARE_READ)
                .custom_flags(OPEN_REPARSE | BACKUP_SEMANTICS)
                .open(&current)
                .map_err(|_| deny())?;
            let id = metadata(&directory, true)?;
            if id.volume != root_id.volume || !final_path(&directory, &current) {
                return Err(deny());
            }
            ancestors.push(directory);
        }
        current.push(parts[parts.len() - 1]);
        // Existing file only; no create, truncate, rename or alternate stream.
        // Exclusive share during mutation prevents concurrent data writers.
        let file = OpenOptions::new()
            .read(true)
            .write(write)
            .share_mode(if write { 0 } else { SHARE_READ })
            .custom_flags(OPEN_REPARSE)
            .open(&current)
            .map_err(|_| deny())?;
        let file_id = metadata(&file, false)?;
        if file_id.volume != root_id.volume || !final_path(&file, &current) {
            return Err(deny());
        }
        Ok(Opened {
            _ancestors: ancestors,
            file,
            root_id,
            file_id,
        })
    }

    impl Opened {
        pub(super) fn digest(
            &self,
            root: &Path,
            path: &str,
        ) -> Result<String, OwnerFileEffectError> {
            let root = root
                .to_str()
                .ok_or(OwnerFileEffectError::Rejected("unsafe_root"))?;
            Ok(digest_fields(&[
                "owner-file-effect-target-v1",
                root,
                path,
                &self.root_id.volume.to_string(),
                &self.root_id.index.to_string(),
                &self.file_id.volume.to_string(),
                &self.file_id.index.to_string(),
            ]))
        }
        pub(super) fn identity_unchanged(&self) -> bool {
            metadata(&self.file, false).is_ok_and(|id| id == self.file_id)
        }
        pub(super) fn read(&mut self) -> Result<Vec<u8>, OwnerFileEffectError> {
            let deny = || OwnerFileEffectError::Rejected("target_not_readable");
            self.file.seek(SeekFrom::Start(0)).map_err(|_| deny())?;
            let mut bytes = Vec::new();
            (&mut self.file)
                .take(MAX_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| deny())?;
            if bytes.len() > MAX_BYTES || !self.identity_unchanged() {
                return Err(deny());
            }
            Ok(bytes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexical_scope_and_tool_scope_fail_closed() {
        for path in [
            "../x.rs",
            "/src/x.rs",
            "C:/x.rs",
            "src\\x.rs",
            "src/x.rs:stream",
            "src//x.rs",
            ".git/config",
            ".project/plan.md",
            "AGENTS.md",
            "src/secret.json",
            "src/CON.txt",
            "src/COM1.rs",
            "src/FOO~1.rs",
            "src/x.rs.",
        ] {
            assert!(checked_relative(path).is_err(), "{path}");
        }
        assert_eq!(checked_relative("src/main.rs").unwrap(), "src/main.rs");
        let input = serde_json::json!({"path":"src/main.rs","content":"new","expected_hash":"a".repeat(64)});
        assert!(Input::parse("shell", input.clone()).is_err());
        assert!(Input::parse("write", input).is_ok());
        assert!(Input::parse(
            "write",
            serde_json::json!({"path":"src/main.rs","content":"new"})
        )
        .is_err());
    }

    #[test]
    fn receipt_digest_binds_exact_input() {
        let one = Input::parse("edit", serde_json::json!({"path":"src/file.rs","expected_hash":"b".repeat(64),"old_text":"old","new_text":"one"})).unwrap();
        let two = Input::parse("edit", serde_json::json!({"path":"src/file.rs","expected_hash":"b".repeat(64),"old_text":"old","new_text":"two"})).unwrap();
        assert_ne!(one.digest(), two.digest());
    }

    /// Real Windows fixtures must satisfy the production root policy. The
    /// tempfile default prefix starts with a dot; runner TEMP may also use
    /// an 8.3 alias. Neither is an acceptable project root spelling.
    #[cfg(windows)]
    fn canonical_owner_effect_fixture() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::Builder::new()
            .prefix("owner-effect-")
            .tempdir()
            .unwrap();
        let root = dir.path().canonicalize().unwrap();
        assert!(
            native::root_path(&root).is_ok(),
            "fixture must be a non-hidden canonical fixed-drive project root"
        );
        (dir, root)
    }

    #[cfg(windows)]
    #[test]
    fn native_root_rejects_protected_and_short_alias_components() {
        let (_fixture, root) = canonical_owner_effect_fixture();
        let hidden = root.join(".git");
        std::fs::create_dir(&hidden).unwrap();
        let hidden = hidden.canonicalize().unwrap();
        assert!(matches!(
            native::root_path(&hidden),
            Err(OwnerFileEffectError::Rejected("unsafe_root"))
        ));
        assert!(matches!(
            native::root_path(&root.join("PROJEC~1")),
            Err(OwnerFileEffectError::Rejected("unsafe_root"))
        ));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn dropped_join_handle_retains_permit_until_terminal() {
        use std::{
            sync::{
                atomic::{AtomicBool, Ordering},
                mpsc, Arc,
            },
            time::Duration,
        };

        struct Permit {
            binding: OwnerFileEffectBinding,
            entered: mpsc::Sender<OwnerFileEffectTerminal>,
            release: mpsc::Receiver<()>,
            dropped: Arc<AtomicBool>,
        }
        impl Drop for Permit {
            fn drop(&mut self) {
                self.dropped.store(true, Ordering::SeqCst);
            }
        }
        impl OwnerFileEffectPermit for Permit {
            fn binding(&self) -> &OwnerFileEffectBinding {
                &self.binding
            }
            fn may_start(&self) -> bool {
                true
            }
            fn finish(self: Box<Self>, terminal: &OwnerFileEffectTerminal) {
                self.entered.send(terminal.clone()).unwrap();
                self.release.recv_timeout(Duration::from_secs(5)).unwrap();
            }
        }
        let (_fixture, root) = canonical_owner_effect_fixture();
        let path = root.join("source.rs");
        std::fs::write(&path, "old").unwrap();
        let prepared = OwnerFileEffect::prepare(
            &root,
            "write",
            serde_json::json!({
                "path": "source.rs", "content": "new", "expected_hash": hash(b"old")
            }),
        )
        .unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let dropped = Arc::new(AtomicBool::new(false));
        let binding = prepared.binding().clone();
        let join = prepared.spawn(Box::new(Permit {
            binding,
            entered: entered_tx,
            release: release_rx,
            dropped: dropped.clone(),
        }));
        drop(join);
        let terminal = entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            terminal,
            OwnerFileEffectTerminal::Committed {
                new_hash: hash(b"new"),
                bytes: 3
            }
        );
        assert!(!dropped.load(Ordering::SeqCst));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "new");
        release_tx.send(()).unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn stale_prepared_write_cannot_overwrite_a_committed_revision() {
        struct Permit {
            binding: OwnerFileEffectBinding,
            finished: tokio::sync::oneshot::Sender<OwnerFileEffectTerminal>,
        }

        impl OwnerFileEffectPermit for Permit {
            fn binding(&self) -> &OwnerFileEffectBinding {
                &self.binding
            }

            fn may_start(&self) -> bool {
                true
            }

            fn finish(self: Box<Self>, terminal: &OwnerFileEffectTerminal) {
                let _ = self.finished.send(terminal.clone());
            }
        }

        let (_fixture, root) = canonical_owner_effect_fixture();
        let path = root.join("source.rs");
        std::fs::write(&path, "original").unwrap();
        let prepare = |content: &str| {
            OwnerFileEffect::prepare(
                &root,
                "write",
                serde_json::json!({
                    "path": "source.rs", "content": content, "expected_hash": hash(b"original")
                }),
            )
            .unwrap()
        };
        let first = prepare("first");
        let stale = prepare("second");
        let committed = OwnerFileEffectTerminal::Committed {
            new_hash: hash(b"first"),
            bytes: 5,
        };
        let rejected = OwnerFileEffectTerminal::Rejected {
            code: "stale_revision",
        };
        for (effect, expected) in [(first, committed), (stale, rejected)] {
            let (finished, observed) = tokio::sync::oneshot::channel();
            let binding = effect.binding().clone();
            let result = effect.spawn(Box::new(Permit { binding, finished })).await;
            assert_eq!(result.unwrap(), expected);
            assert_eq!(observed.await.unwrap(), expected);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        }
    }

    #[cfg(windows)]
    #[test]
    fn existing_file_and_hard_link_proof() {
        let (_fixture, root) = canonical_owner_effect_fixture();
        let path = root.join("source.rs");
        std::fs::write(&path, "old").unwrap();
        let input =
            serde_json::json!({"path":"source.rs","content":"new","expected_hash":hash(b"old")});
        assert!(OwnerFileEffect::prepare(&root, "write", input.clone()).is_ok());
        std::fs::hard_link(&path, root.join("alias.rs")).unwrap();
        assert!(OwnerFileEffect::prepare(&root, "write", input).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "old");
    }
}
