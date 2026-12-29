//! Internal, Windows-only admission primitive for a future pinned update.
//!
//! This is not an update authorization or a complete system-wide gate. There
//! are deliberately no production callers yet: every effect-producing entry
//! point must acquire an execution permit before pinned apply is exposed.

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    mem::MaybeUninit,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};

use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, FILE_SHARE_WRITE,
};

use crate::windows_security::{
    current_user_sid, file_dacl_sddl, harden_directory_owner_only, harden_file_owner_only,
    normalize_dacl_sddl, PipeSecurity,
};

const DIRECTORY: &str = "update-admission-v1";
const FILENAME: &str = "state.lock";
const OPEN: &[u8] = b"EVOHIME_UPDATE_ADMISSION_V1\nopen\n";
const RESERVED_PREFIX: &[u8] = b"EVOHIME_UPDATE_ADMISSION_V1\nreserved\n";
const MAX_RECORD: usize = 256;

/// A refusal never confers authority; callers must defer on any error.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AdmissionError {
    /// Unknown, missing, malformed or unsafe local state.
    #[error("update admission state is unavailable")]
    Unavailable,
    /// Another execution or exclusive reservation currently owns the lock.
    #[error("update admission lock is unavailable")]
    LockUnavailable,
    /// A durable reservation remains even when no process holds the lock.
    #[error("update admission is reserved")]
    Reserved,
    /// The proposed operation identity is not in canonical form.
    #[error("update reservation identity is invalid")]
    InvalidBinding,
}

/// Exact operation, plan and generation. No paths, commands or credentials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReservationBinding {
    operation_id: String,
    plan_id: String,
    generation: String,
}

impl ReservationBinding {
    /// Accepts only canonical lowercase UUIDv4 identifiers and a SHA-256 ID.
    pub fn new(
        operation_id: &str,
        plan_id: &str,
        generation: &str,
    ) -> Result<Self, AdmissionError> {
        if !uuid_v4(operation_id)
            || !uuid_v4(generation)
            || operation_id == generation
            || plan_id.len() != 64
            || !plan_id.bytes().all(lower_hex)
        {
            return Err(AdmissionError::InvalidBinding);
        }
        Ok(Self {
            operation_id: operation_id.to_owned(),
            plan_id: plan_id.to_owned(),
            generation: generation.to_owned(),
        })
    }

    fn record(&self) -> Vec<u8> {
        let mut record = RESERVED_PREFIX.to_vec();
        record.extend_from_slice(
            format!(
                "{}\n{}\n{}\n",
                self.operation_id, self.plan_id, self.generation
            )
            .as_bytes(),
        );
        record
    }
}

fn lower_hex(byte: u8) -> bool {
    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
}

fn uuid_v4(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes[14] == b'4'
        && matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                lower_hex(*byte)
            }
        })
}

/// A gate for one trusted local installation's canonical data directory.
///
/// The caller MUST establish that the data root is the actual installation's
/// owner-controlled root, not an externally supplied or alternate path.
/// Initialization is separate from open: missing state is never recreated
/// automatically after initialization. This primitive does not authenticate
/// an owner grant or implement a post-restart recovery protocol.
pub struct AdmissionGate {
    root: PathBuf,
}

/// A shared OS lock. Move this into queued work and retain it until every
/// effect/child belonging to the admission has actually completed.
#[must_use = "retain throughout the accepted effect and all its children"]
pub struct ExecutionPermit {
    _handles: LockedHandles,
}

/// Exclusive pre-handoff reservation. Dropping this value leaves the durable
/// record closed, not open. There is intentionally no native apply handoff,
/// takeover, TTL expiry or recovery method in this prerequisite.
#[must_use = "dropping a reservation leaves admission durably closed"]
pub struct PreHandoffReservation {
    handles: LockedHandles,
    binding: ReservationBinding,
}

struct LockedHandles {
    file: File,
    // Both open handles deny delete sharing for their lifetime.
    _directory: File,
}

impl AdmissionGate {
    /// Provisions a fresh, dedicated directory under a trusted data root.
    ///
    /// Call ONLY once, before enabling any participating effect admission.
    /// A pre-existing path (including incomplete provisioning) fails closed.
    pub fn initialize(data_root: &Path) -> Result<Self, AdmissionError> {
        let root = trusted_root(data_root)?;
        let directory = root.join(DIRECTORY);
        // No create_dir_all and no repair/reuse of existing state.
        create_directory_exclusive(&directory)?;
        harden_directory_owner_only(&directory).map_err(|_| AdmissionError::Unavailable)?;
        let gate = Self { root };
        let _dir = gate.open_directory()?;
        let path = directory.join(FILENAME);
        let mut file = file_options()
            .create_new(true)
            .open(&path)
            .map_err(|_| AdmissionError::Unavailable)?;
        harden_file_owner_only(&path).map_err(|_| AdmissionError::Unavailable)?;
        verify_file(&file, &path)?;
        file.try_lock()
            .map_err(|_| AdmissionError::LockUnavailable)?;
        write_record(&mut file, OPEN)?;
        Ok(gate)
    }

    /// Opens an existing gate without creating, resetting or repairing it.
    pub fn open(data_root: &Path) -> Result<Self, AdmissionError> {
        let gate = Self {
            root: trusted_root(data_root)?,
        };
        // Validate that the protected objects exist, but read state only
        // after acquiring the appropriate OS lock on a subsequent operation.
        let _handles = gate.open_handles()?;
        Ok(gate)
    }

    /// Obtains a shared execution permit before accepting an effect.
    pub fn try_admit(&self) -> Result<ExecutionPermit, AdmissionError> {
        let mut handles = self.open_handles()?;
        handles
            .file
            .try_lock_shared()
            .map_err(|_| AdmissionError::LockUnavailable)?;
        require_open(&mut handles.file)?;
        Ok(ExecutionPermit { _handles: handles })
    }

    /// Obtains an exclusive pre-handoff reservation only if no permit exists.
    ///
    /// The durable record is written and verified before the caller obtains
    /// the reservation. An unacknowledged, interrupted or dropped reservation
    /// cannot authorize work or an automatic retry.
    pub fn try_reserve(
        &self,
        binding: ReservationBinding,
    ) -> Result<PreHandoffReservation, AdmissionError> {
        let mut handles = self.open_handles()?;
        handles
            .file
            .try_lock()
            .map_err(|_| AdmissionError::LockUnavailable)?;
        require_open(&mut handles.file)?;
        write_record(&mut handles.file, &binding.record())?;
        Ok(PreHandoffReservation { handles, binding })
    }

    fn open_directory(&self) -> Result<File, AdmissionError> {
        let path = self.root.join(DIRECTORY);
        let directory = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&path)
            .map_err(|_| AdmissionError::Unavailable)?;
        let metadata = directory
            .metadata()
            .map_err(|_| AdmissionError::Unavailable)?;
        if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(AdmissionError::Unavailable);
        }
        verify_acl(&path, true)?;
        Ok(directory)
    }

    fn open_handles(&self) -> Result<LockedHandles, AdmissionError> {
        let directory = self.open_directory()?;
        let path = self.root.join(DIRECTORY).join(FILENAME);
        let file = file_options()
            .open(&path)
            .map_err(|_| AdmissionError::Unavailable)?;
        verify_file(&file, &path)?;
        Ok(LockedHandles {
            file,
            _directory: directory,
        })
    }
}

impl PreHandoffReservation {
    /// Aborts before any native handoff, consuming the matching live guard.
    ///
    /// This method is not suitable once a native process may have accepted the
    /// operation. That later protocol requires distinct types and a durable
    /// verified receipt; no such transition is available here.
    pub fn abort(mut self) -> Result<(), AdmissionError> {
        if read_record(&mut self.handles.file)? != self.binding.record() {
            return Err(AdmissionError::Unavailable);
        }
        write_record(&mut self.handles.file, OPEN)
    }
}

fn trusted_root(root: &Path) -> Result<PathBuf, AdmissionError> {
    if !root.is_absolute() {
        return Err(AdmissionError::Unavailable);
    }
    let metadata = fs::symlink_metadata(root).map_err(|_| AdmissionError::Unavailable)?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(AdmissionError::Unavailable);
    }
    fs::canonicalize(root).map_err(|_| AdmissionError::Unavailable)
}

fn create_directory_exclusive(path: &Path) -> Result<(), AdmissionError> {
    let sid = current_user_sid().map_err(|_| AdmissionError::Unavailable)?;
    let mut security = PipeSecurity::owner_only(&sid).map_err(|_| AdmissionError::Unavailable)?;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: Both UTF-16 path and security descriptor remain live for the
    // synchronous call. Unlike ordinary create_or_open, already-exists fails.
    if unsafe { CreateDirectoryW(wide.as_ptr(), security.as_raw().cast()) } == 0 {
        return Err(AdmissionError::Unavailable);
    }
    Ok(())
}

fn file_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    options
}

fn verify_acl(path: &Path, directory: bool) -> Result<(), AdmissionError> {
    let sid = current_user_sid().map_err(|_| AdmissionError::Unavailable)?;
    let expected = if directory {
        format!("D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)")
    } else {
        format!("D:P(A;;FA;;;{sid})(A;;FA;;;SY)")
    };
    let expected = normalize_dacl_sddl(&expected).map_err(|_| AdmissionError::Unavailable)?;
    let actual = file_dacl_sddl(path).map_err(|_| AdmissionError::Unavailable)?;
    if actual != expected {
        // Windows may mark a protected inheritable directory DACL as
        // auto-inherited after applying it. Permit only that exact control
        // flag variation; ACEs, access masks and inheritance stay identical.
        let alternate = if directory {
            normalize_dacl_sddl(&format!("D:PAI(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)"))
                .map_err(|_| AdmissionError::Unavailable)?
        } else {
            expected
        };
        if actual != alternate {
            return Err(AdmissionError::Unavailable);
        }
    }
    Ok(())
}

fn verify_file(file: &File, path: &Path) -> Result<(), AdmissionError> {
    let metadata = file.metadata().map_err(|_| AdmissionError::Unavailable)?;
    if !metadata.is_file()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || metadata.len() > MAX_RECORD as u64
    {
        return Err(AdmissionError::Unavailable);
    }
    let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // SAFETY: File owns the live handle and info points to writable storage.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, info.as_mut_ptr()) } == 0 {
        return Err(AdmissionError::Unavailable);
    }
    // SAFETY: Successful Win32 call initialized the structure.
    if unsafe { info.assume_init() }.nNumberOfLinks != 1 {
        return Err(AdmissionError::Unavailable);
    }
    verify_acl(path, false)
}

fn read_record(file: &mut File) -> Result<Vec<u8>, AdmissionError> {
    file.seek(SeekFrom::Start(0))
        .map_err(|_| AdmissionError::Unavailable)?;
    let mut bytes = Vec::new();
    file.take((MAX_RECORD + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| AdmissionError::Unavailable)?;
    if bytes.len() > MAX_RECORD {
        return Err(AdmissionError::Unavailable);
    }
    Ok(bytes)
}

fn require_open(file: &mut File) -> Result<(), AdmissionError> {
    let bytes = read_record(file)?;
    if bytes == OPEN {
        Ok(())
    } else if is_exact_reservation(&bytes) {
        Err(AdmissionError::Reserved)
    } else {
        Err(AdmissionError::Unavailable)
    }
}

fn is_exact_reservation(bytes: &[u8]) -> bool {
    let Some(tail) = bytes.strip_prefix(RESERVED_PREFIX) else {
        return false;
    };
    let Ok(tail) = std::str::from_utf8(tail) else {
        return false;
    };
    let mut fields = tail.split_terminator('\n');
    let (Some(operation), Some(plan), Some(generation), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return false;
    };
    ReservationBinding::new(operation, plan, generation)
        .is_ok_and(|binding| binding.record() == bytes)
}

fn write_record(file: &mut File, bytes: &[u8]) -> Result<(), AdmissionError> {
    file.seek(SeekFrom::Start(0))
        .map_err(|_| AdmissionError::Unavailable)?;
    file.write_all(bytes)
        .map_err(|_| AdmissionError::Unavailable)?;
    file.set_len(bytes.len() as u64)
        .map_err(|_| AdmissionError::Unavailable)?;
    file.sync_all().map_err(|_| AdmissionError::Unavailable)?;
    if read_record(file)? != bytes {
        return Err(AdmissionError::Unavailable);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn binding() -> ReservationBinding {
        ReservationBinding::new(
            "00000000-0000-4000-8000-000000000001",
            &"ab".repeat(32),
            "00000000-0000-4000-8000-000000000002",
        )
        .expect("canonical binding")
    }

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let mut random = [0_u8; 16];
            getrandom::fill(&mut random).expect("fixture randomness");
            let path = std::env::temp_dir().join(format!(
                "evohime-admission-{}-{:032x}",
                std::process::id(),
                u128::from_le_bytes(random)
            ));
            fs::create_dir(&path).expect("fixture directory");
            harden_directory_owner_only(&path).expect("fixture ACL");
            Self(path)
        }

        fn record_path(&self) -> PathBuf {
            self.0.join(DIRECTORY).join(FILENAME)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn pre_handoff_reservation_excludes_existing_and_new_admissions() {
        let fixture = Fixture::new();
        let first = AdmissionGate::initialize(&fixture.0).expect("initialize");
        let second = AdmissionGate::open(&fixture.0).expect("reopen");
        let permit_a = first.try_admit().expect("first shared");
        let permit_b = second.try_admit().expect("second shared");
        assert!(matches!(
            first.try_reserve(binding()),
            Err(AdmissionError::LockUnavailable)
        ));
        drop(permit_a);
        assert!(first.try_reserve(binding()).is_err());
        drop(permit_b);
        let reservation = first.try_reserve(binding()).expect("exclusive");
        assert!(second.try_admit().is_err());
        assert!(second.try_reserve(binding()).is_err());
        reservation.abort().expect("abort before handoff");
        assert!(second.try_admit().is_ok());
    }

    #[test]
    fn interrupted_reservation_never_reopens_or_reuses_generation() {
        let fixture = Fixture::new();
        let gate = AdmissionGate::initialize(&fixture.0).expect("initialize");
        let reservation = gate.try_reserve(binding()).expect("exclusive");
        drop(reservation);
        drop(gate);
        let fresh = AdmissionGate::open(&fixture.0).expect("reopen");
        assert!(matches!(fresh.try_admit(), Err(AdmissionError::Reserved)));
        assert!(matches!(
            fresh.try_reserve(binding()),
            Err(AdmissionError::Reserved)
        ));
        assert_eq!(fs::read(fixture.record_path()).unwrap(), binding().record());
        assert!(AdmissionGate::initialize(&fixture.0).is_err());
    }

    #[test]
    fn missing_corrupt_and_hard_linked_records_fail_closed() {
        let fixture = Fixture::new();
        assert!(AdmissionGate::open(&fixture.0).is_err());
        let gate = AdmissionGate::initialize(&fixture.0).expect("initialize");
        assert!(AdmissionGate::initialize(&fixture.0).is_err());
        fs::write(fixture.record_path(), b"broken").expect("corrupt test record");
        assert!(matches!(gate.try_admit(), Err(AdmissionError::Unavailable)));
        assert!(gate.try_reserve(binding()).is_err());
        fs::write(fixture.record_path(), RESERVED_PREFIX).expect("truncated reservation");
        assert!(matches!(gate.try_admit(), Err(AdmissionError::Unavailable)));
        fs::write(fixture.record_path(), OPEN).expect("valid test record");
        let alias = fixture.0.join("alias");
        fs::hard_link(fixture.record_path(), &alias).expect("hard link");
        assert!(gate.try_admit().is_err());
        fs::remove_file(alias).expect("remove alias");
        fs::remove_file(fixture.record_path()).expect("missing record");
        assert!(gate.try_admit().is_err());
        assert!(AdmissionGate::open(&fixture.0).is_err());
        assert!(AdmissionGate::initialize(&fixture.0).is_err());
        assert!(!fixture.record_path().exists());
    }

    #[test]
    fn rejects_noncanonical_binding() {
        assert!(ReservationBinding::new(
            "00000000-0000-4000-8000-000000000001",
            &"AB".repeat(32),
            "00000000-0000-4000-8000-000000000002",
        )
        .is_err());
        assert!(ReservationBinding::new(
            "00000000-0000-4000-8000-000000000001",
            &"ab".repeat(32),
            "00000000-0000-4000-8000-000000000001",
        )
        .is_err());
        assert!(ReservationBinding::new(
            "00000000-0000-1000-8000-000000000001",
            &"ab".repeat(32),
            "00000000-0000-4000-8000-000000000002",
        )
        .is_err());
    }

    const CHILD_ROOT: &str = "EVOHIME_ADMISSION_TEST_CHILD_ROOT";
    const CHILD_ACTION: &str = "EVOHIME_ADMISSION_TEST_CHILD_ACTION";

    // A real independent test process must use the same OS fence as the
    // parent. No shell, external command input or installed executable.
    #[test]
    fn cross_process_worker() {
        let Some(root) = std::env::var_os(CHILD_ROOT) else {
            return;
        };
        let gate = AdmissionGate::open(Path::new(&root)).expect("child gate");
        match std::env::var(CHILD_ACTION).as_deref() {
            Ok("reserve-denied") => assert!(matches!(
                gate.try_reserve(binding()),
                Err(AdmissionError::LockUnavailable)
            )),
            Ok("admit-denied") => assert!(gate.try_admit().is_err()),
            Ok("reserve-abort") => gate
                .try_reserve(binding())
                .expect("child reservation")
                .abort()
                .expect("child abort"),
            Ok("reserve-drop") => {
                let reservation = gate.try_reserve(binding()).expect("child reservation");
                drop(reservation);
            }
            _ => panic!("unexpected fixture action"),
        }
    }

    fn child(fixture: &Fixture, action: &str) {
        let output = Command::new(std::env::current_exe().expect("test executable"))
            .args(["--exact", "update_admission::tests::cross_process_worker"])
            .env(CHILD_ROOT, &fixture.0)
            .env(CHILD_ACTION, action)
            .output()
            .expect("run actual independent test process");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn actual_cross_process_admission_and_reservation_fence() {
        let fixture = Fixture::new();
        let gate = AdmissionGate::initialize(&fixture.0).expect("initialize");
        let permit = gate.try_admit().expect("parent shared");
        child(&fixture, "reserve-denied");
        drop(permit);
        let reservation = gate.try_reserve(binding()).expect("parent exclusive");
        child(&fixture, "admit-denied");
        reservation.abort().expect("abort");
        child(&fixture, "reserve-abort");
        assert!(gate.try_admit().is_ok());
        child(&fixture, "reserve-drop");
        assert!(matches!(gate.try_admit(), Err(AdmissionError::Reserved)));
    }
}
