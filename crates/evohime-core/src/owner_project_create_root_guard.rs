//! Native guard for explicit, owner-authorized project-root registration.
//!
//! Directory metadata only: no files are read, created, or modified. The
//! caller must check direct-child scope before opening a requested child and
//! retain both root and child guards until its database effect is committed.

const DENIED: &str = "owner_path_unavailable";

fn valid_segment(segment: &str) -> bool {
    if segment.is_empty()
        || segment.starts_with('.')
        || segment.ends_with(['.', ' '])
        || segment.contains('~')
        || segment
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, ':' | '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return false;
    }

    // Win32 also recognizes device names followed by an extension and
    // superscript 1, 2 and 3. Reject their aliases before opening any handle.
    let stem = segment
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "COM¹"
            | "COM²"
            | "COM³"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
            | "LPT¹"
            | "LPT²"
            | "LPT³"
    )
}

fn normalized_path(path: &str) -> Option<String> {
    if path.len() > 1024 {
        return None;
    }
    let mut path = path.replace('/', "\\");
    let bytes = path.as_bytes();
    if bytes.len() <= 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || bytes[2] != b'\\'
        || !path[3..].split('\\').all(valid_segment)
    {
        return None;
    }
    // Only the drive designator is case-insensitive. NTFS directories may
    // have case-sensitive lookup enabled; every remaining component is exact.
    path[..1].make_ascii_uppercase();
    Some(path)
}

/// Lexical only; never probes disk. Drive roots themselves are not valid
/// approved roots. Native availability is decided by GuardedPath::open.
pub(super) fn valid_root_path(path: &str) -> bool {
    normalized_path(path).is_some()
}

/// Exactly one ordinary existing child is eligible for native validation.
/// Lexical matching never follows links or resolves traversal/aliases.
pub(super) fn direct_child(root: &str, path: &str) -> bool {
    let (Some(root), Some(path)) = (normalized_path(root), normalized_path(path)) else {
        return false;
    };
    path.rsplit_once('\\')
        .is_some_and(|(parent, _)| parent == root)
}

pub(super) struct GuardedPath {
    canonical_path: String,
    directory_identity: String,
    #[cfg(windows)]
    pinned: Vec<native::PinnedDirectory>,
}

impl GuardedPath {
    pub(super) fn open(path: &str) -> Result<Self, &'static str> {
        #[cfg(windows)]
        {
            native::open(path)
        }
        #[cfg(not(windows))]
        {
            let _ = path;
            Err(DENIED)
        }
    }

    pub(super) fn canonical_path(&self) -> &str {
        &self.canonical_path
    }

    pub(super) fn directory_identity(&self) -> &str {
        &self.directory_identity
    }

    /// Prove the child was opened through this exact live root, not just
    /// through a path with a similar spelling. Compare every shared pinned
    /// prefix, including the child's immediate parent's native identity.
    pub(super) fn verify_immediate_child(&self, child: &GuardedPath) -> Result<(), &'static str> {
        if !direct_child(&self.canonical_path, &child.canonical_path) {
            return Err(DENIED);
        }
        #[cfg(windows)]
        {
            native::verify_pair(&self.pinned, &child.pinned)
        }
        #[cfg(not(windows))]
        {
            Err(DENIED)
        }
    }

    /// Check both the live pinned handles and the same names under those
    /// pins. Failure is closed; this does not assert permanence after drop.
    pub(super) fn verification(&self) -> Result<(), &'static str> {
        #[cfg(windows)]
        {
            native::verify(&self.pinned)
        }
        #[cfg(not(windows))]
        {
            Err(DENIED)
        }
    }
}

#[cfg(windows)]
mod native {
    use super::{normalized_path, GuardedPath, DENIED};
    use std::{
        fs::{File, OpenOptions},
        mem::MaybeUninit,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows_sys::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            GetDriveTypeW, GetFileInformationByHandle, GetFileType, GetFinalPathNameByHandleW,
            GetVolumeInformationByHandleW, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_SHARE_READ,
        },
    };

    #[derive(Clone, Copy, Eq, PartialEq)]
    struct Identity {
        volume: u32,
        high: u32,
        low: u32,
        creation_high: u32,
        creation_low: u32,
    }

    impl Identity {
        fn render(self) -> String {
            // Same format as hive_project_specialists::native_directory_identity.
            format!(
                "windows:{}:{}:{}:{}:{}",
                self.volume, self.high, self.low, self.creation_high, self.creation_low
            )
        }
    }

    pub(super) struct PinnedDirectory {
        file: File,
        canonical: String,
        identity: Identity,
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn identity(file: &File) -> Result<Identity, &'static str> {
        let handle = file.as_raw_handle() as HANDLE;
        let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
        // SAFETY: File owns the live handle and info is writable.
        if unsafe { GetFileType(handle) } != 1
            || unsafe { GetFileInformationByHandle(handle, info.as_mut_ptr()) } == 0
        {
            return Err(DENIED);
        }
        // SAFETY: the successful call initialized the output.
        let info = unsafe { info.assume_init() };
        if info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
            || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || info.dwVolumeSerialNumber == 0
            || (info.nFileIndexHigh == 0 && info.nFileIndexLow == 0)
        {
            return Err(DENIED);
        }
        Ok(Identity {
            volume: info.dwVolumeSerialNumber,
            high: info.nFileIndexHigh,
            low: info.nFileIndexLow,
            creation_high: info.ftCreationTime.dwHighDateTime,
            creation_low: info.ftCreationTime.dwLowDateTime,
        })
    }

    fn canonical_name(file: &File) -> Result<String, &'static str> {
        let mut buffer = vec![0u16; 32768];
        // SAFETY: buffers remain valid for the duration of the call; File owns
        // the handle. Flag 0 requests the normalized DOS path.
        let count = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle() as HANDLE,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                0,
            )
        } as usize;
        if count == 0 || count >= buffer.len() {
            return Err(DENIED);
        }
        let rendered = String::from_utf16(&buffer[..count]).map_err(|_| DENIED)?;
        let mut path = rendered
            .strip_prefix(r"\\?\")
            .filter(|path| {
                let b = path.as_bytes();
                b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
            })
            .map(str::to_owned)
            .ok_or(DENIED)?;
        path[..1].make_ascii_uppercase();
        Ok(path)
    }

    fn ntfs(file: &File) -> bool {
        let mut name = [0u16; 16];
        // SAFETY: File owns the handle, name is writable, other outputs are
        // optional. Restrict to a filesystem with the expected identity rules.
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

    fn open_directory(path: &str) -> Result<PinnedDirectory, &'static str> {
        let file = OpenOptions::new()
            .read(true)
            // Exclude write and DELETE sharing. All prefixes remain held
            // until the external caller finishes the short metadata effect.
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|_| DENIED)?;
        let identity = identity(&file)?;
        let canonical = canonical_name(&file)?;
        if canonical != path {
            return Err(DENIED);
        }
        Ok(PinnedDirectory {
            file,
            canonical,
            identity,
        })
    }

    pub(super) fn open(path: &str) -> Result<GuardedPath, &'static str> {
        let path = normalized_path(path).ok_or(DENIED)?;
        let mut prefix = path[..3].to_owned();
        // SAFETY: the NUL-terminated drive root is valid for this call.
        // DRIVE_FIXED = 3. UNC, mapped network drives, devices and removable
        // volumes are not supported by this initial narrow owner authority.
        if unsafe { GetDriveTypeW(wide(&prefix).as_ptr()) } != 3 {
            return Err(DENIED);
        }
        let drive = open_directory(&prefix)?;
        if !ntfs(&drive.file) {
            return Err(DENIED);
        }
        let volume = drive.identity.volume;
        let mut pinned = vec![drive];
        for part in path[3..].split('\\') {
            if !prefix.ends_with('\\') {
                prefix.push('\\');
            }
            prefix.push_str(part);
            // Each already-open ancestor is pinned before the next component
            // is opened. Inspect every component without following reparse.
            let directory = open_directory(&prefix)?;
            if directory.identity.volume != volume {
                return Err(DENIED);
            }
            pinned.push(directory);
        }
        let last = pinned.last().ok_or(DENIED)?;
        // The authorized directory itself must have the complete native
        // identity used by the durable project receipt. The volume-root
        // ancestor may lack a creation timestamp but stays pinned by handle.
        if last.identity.creation_high == 0 && last.identity.creation_low == 0 {
            return Err(DENIED);
        }
        let guard = GuardedPath {
            canonical_path: last.canonical.clone(),
            directory_identity: last.identity.render(),
            pinned,
        };
        guard.verification()?;
        Ok(guard)
    }

    pub(super) fn verify_pair(
        parent: &[PinnedDirectory],
        child: &[PinnedDirectory],
    ) -> Result<(), &'static str> {
        if parent.is_empty()
            || child.len() != parent.len() + 1
            || parent.iter().zip(child).any(|(left, right)| {
                left.identity != right.identity || left.canonical != right.canonical
            })
        {
            return Err(DENIED);
        }
        verify(parent)?;
        verify(child)
    }

    pub(super) fn verify(pinned: &[PinnedDirectory]) -> Result<(), &'static str> {
        if pinned.is_empty() {
            return Err(DENIED);
        }
        for directory in pinned {
            if identity(&directory.file)? != directory.identity
                || canonical_name(&directory.file)? != directory.canonical
            {
                return Err(DENIED);
            }
            // Verify the name still resolves to the same native directory
            // while every ancestor pin remains alive. The new handle is
            // read-only and shares only reads, like the existing pin.
            let reopened = open_directory(&directory.canonical)?;
            if reopened.identity != directory.identity || reopened.canonical != directory.canonical
            {
                return Err(DENIED);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexical_scope_only_accepts_existing_child_intents_for_native_validation() {
        let root = r"C:\projects";
        assert!(valid_root_path(root));
        assert!(direct_child(root, r"C:\projects\EvoHime"));
        assert!(direct_child(root, "c:/projects/EvoHime"));
        // Case-sensitive NTFS directories can coexist under one parent.
        // Never allow a differently cased root component by lexical match.
        assert!(!direct_child(root, r"C:\Projects\EvoHime"));
        assert!(!direct_child(r"C:\Projects", r"C:\projects\EvoHime"));
        assert!(!direct_child(
            r"C:\projects\Group",
            r"C:\projects\group\evo"
        ));
        for path in [
            r"C:\",
            r"C:\projects",
            r"C:\projects-neighbor\EvoHime",
            r"C:\projects\EvoHime\subdirectory",
            r"C:\projects\..\outside",
            r"C:\projects\.\child",
            r"C:\projects\\child",
            r"C:\projects\child\",
            r"C:\projects\CHILDX~1",
            r"C:\projects\child.",
            r"C:\projects\child ",
            r"C:\projects\child:stream",
            r"C:\projects\.git",
            r"C:\projects\.ssh",
            r"C:\projects\CON.txt",
            r"C:\projects\LPT¹",
            r"\\server\share\child",
            r"\\?\C:\projects\child",
            r"\\.\C:\projects\child",
            r"C:projects\child",
            r"relative\child",
        ] {
            assert!(!direct_child(root, path), "{path}");
        }
        for path in [
            r"C:\",
            r"C:\projects\..\other",
            r"C:\projects\\other",
            r"C:\projects\NUL.txt",
            r"C:\projects\COM²",
            r"C:\projects\SHORT~1",
            r"\\server\share",
        ] {
            assert!(!valid_root_path(path), "{path}");
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn unavailable_platform_cannot_issue_native_authority() {
        assert!(GuardedPath::open(r"C:\projects").is_err());
    }

    #[cfg(windows)]
    fn fixture() -> (tempfile::TempDir, String) {
        let folder = tempfile::Builder::new()
            .prefix("project-create-guard-")
            .tempdir()
            .unwrap();
        let canonical = folder.path().canonicalize().unwrap();
        let ordinary = canonical
            .to_str()
            .unwrap()
            .strip_prefix(r"\\?\")
            .unwrap()
            .to_owned();
        assert!(valid_root_path(&ordinary));
        (folder, ordinary)
    }

    #[cfg(windows)]
    #[test]
    fn native_guard_matches_existing_identity_and_pins_directory() {
        let (_folder, root) = fixture();
        let child = format!("{root}\\child");
        std::fs::create_dir(&child).unwrap();
        let root_guard = GuardedPath::open(&root).unwrap();
        let child_guard = GuardedPath::open(&child).unwrap();
        assert!(direct_child(
            root_guard.canonical_path(),
            child_guard.canonical_path()
        ));
        root_guard.verify_immediate_child(&child_guard).unwrap();
        assert!(root_guard.verify_immediate_child(&root_guard).is_err());
        assert!(child_guard.verify_immediate_child(&root_guard).is_err());
        assert_eq!(
            child_guard.directory_identity(),
            crate::hive_project_specialists::native_directory_identity(std::path::Path::new(
                &child,
            ))
            .unwrap()
        );
        assert!(std::fs::rename(&child, format!("{root}\\renamed")).is_err());
        root_guard.verification().unwrap();
        child_guard.verification().unwrap();
        drop(child_guard);
        drop(root_guard);
        std::fs::rename(&child, format!("{root}\\renamed")).unwrap();
        std::fs::create_dir(&child).unwrap();
        let replacement = GuardedPath::open(&child).unwrap();
        let original = GuardedPath::open(&format!("{root}\\renamed")).unwrap();
        assert_ne!(
            replacement.directory_identity(),
            original.directory_identity()
        );
    }

    #[cfg(windows)]
    #[test]
    fn native_guard_rejects_reparse_in_target_and_ancestor() {
        let (_folder, root) = fixture();
        let target = format!("{root}\\target");
        let target_child = format!("{target}\\child");
        let link = format!("{root}\\link");
        std::fs::create_dir_all(&target_child).unwrap();
        std::os::windows::fs::symlink_dir(&target, &link).unwrap();
        assert!(GuardedPath::open(&link).is_err());
        assert!(GuardedPath::open(&format!("{link}\\child")).is_err());
        std::fs::remove_dir(&link).unwrap();
    }
}
