//! Private Windows process owner for the separate Antigravity ACP transport.
//!
//! This module never chooses an authority or project. The caller must pass a
//! Core-validated, one-use launch permit bound to the exact ACP request. A
//! native full-authority receipt means the real logged-in OS user's authority;
//! a Job Object is process ownership, not a sandbox. No environment is inherited.
//!
//! The owner starts the exact installed executable suspended, puts it in a
//! private non-breakaway Job Object, verifies the exact primary process is a
//! member, and only then resumes it. It exposes bounded async stdin/stdout/
//! stderr operations. Drop synchronously aborts the owned process tree and
//! waits for both primary-process exit and zero Job Object descendants. Failure
//! to confirm quiescence fences later launches in this Core process.

use super::native_admission::CoreVerifiedNativeLaunchPermit;
use super::{Failure, OwnedProcessTree, TurnIntent, ACP_ARGS};
use sha2::Digest;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::{timeout, Instant};
use windows_sys::Win32::Foundation::{
    DuplicateHandle, GetLastError, SetHandleInformation, DUPLICATE_SAME_ACCESS, ERROR_BROKEN_PIPE,
    ERROR_INSUFFICIENT_BUFFER, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_READ_ATTRIBUTES, FILE_SHARE_READ, OPEN_EXISTING,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
};
use windows_sys::Win32::System::Pipes::{CreatePipe, PeekNamedPipe};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess, GetExitCodeProcess,
    InitializeProcThreadAttributeList, ResumeThread, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

const MAX_STDIN_BYTES: usize = 4 * 1024 * 1024;
const MAX_STDIN_WRITE: usize = 16 * 1024;
const MAX_STDOUT_BYTES: usize = super::MAX_WIRE_BYTES;
const MAX_STDERR_BYTES: usize = super::MAX_STDERR;
const MAX_OUTPUT_READ: usize = 4096;
const MAX_ARG_BYTES: usize = 4096;
const MAX_JOB_PROCESSES: u32 = 32;
const MAX_PATH_CHARS: usize = 2048;
const IO_TIMEOUT: Duration = Duration::from_secs(30);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(3);
const POLL_DELAY: Duration = Duration::from_millis(20);
const FILE_SHARE_READ_ONLY: u32 = FILE_SHARE_READ;

static CLEANUP_FENCED: AtomicBool = AtomicBool::new(false);
static ACTIVE_TREE: AtomicBool = AtomicBool::new(false);

/// Stable Windows file identity rechecked while holding a read-sharing guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NativeFileIdentity {
    volume_serial: u32,
    file_index: u64,
}

/// A canonical registered project identity supplied by the Core backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RegisteredNativeProject {
    canonical_cwd: PathBuf,
    project_id: String,
    project_version: u64,
    identity_digest: String,
    directory_identity: NativeFileIdentity,
}

/// An exact executable identity admitted by the Core backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TrustedNativeExecutable {
    canonical_path: PathBuf,
    sha256: String,
    file_identity: NativeFileIdentity,
}

/// Errors contain no process output or secret-bearing diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NativeOwnerError {
    InvalidPermit,
    InvalidExecutable,
    ProjectChanged,
    ProcessUnavailable,
    IoUnavailable,
    OutputLimit,
    InputLimit,
    Timeout,
    CleanupUnconfirmed,
    CleanupFenced,
}

/// Internal owner operation result shared with its private parent boundary.
pub(super) type Result<T> = std::result::Result<T, NativeOwnerError>;

/// A bounded asynchronous read result; `None` means pipe EOF was observed.
pub(super) type BoundedOutput = Option<Vec<u8>>;

/// Core-owned process plus exclusive stdio and Job Object ownership.
///
/// Dropping this value aborts the private job synchronously and confirms that
/// the primary process exited and the Job Object has no active descendants.
struct OwnedNativeProcess {
    process: OwnedHandle,
    job: OwnedHandle,
    stdout: Mutex<PipeReader>,
    stderr: Mutex<PipeReader>,
    stdin: Mutex<Option<OwnedHandle>>,
    stdin_total: AtomicUsize,
    quiescent: AtomicBool,
    assigned: bool,
    _thread: OwnedHandle,
    _executable_guard: std::fs::File,
    _cwd_guard: OwnedHandle,
    _ancestor_guards: Vec<OwnedHandle>,
    _neutral_temp: NeutralTemp,
    _consent_receipt_id: String,
    _native_scope_digest: String,
    _request_digest: String,
    generation: String,
    launch_cancelled: Arc<AtomicBool>,
    launch_deadline: std::time::Instant,
    _active_tree: ActiveTree,
}

struct PipeReader {
    file: std::fs::File,
    total: usize,
    eof: bool,
}

struct InFlightAbort<'a> {
    owner: &'a OwnedNativeProcess,
    completed: bool,
}

impl Drop for InFlightAbort<'_> {
    fn drop(&mut self) {
        if !self.completed {
            // Cancellation may detach a blocking native pipe worker: fence.
            CLEANUP_FENCED.store(true, Ordering::Release);
            self.owner.abort_and_confirm_sync();
        }
    }
}

struct NeutralTemp(PathBuf);

impl NeutralTemp {
    fn create() -> Result<Self> {
        let local = checked_environment_path("LOCALAPPDATA")?;
        let parent = local.join("Temp");
        if !plain_directory(&parent) {
            return Err(NativeOwnerError::InvalidPermit);
        }
        let path = parent.join(format!("eva-agy-acp-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).map_err(|_| NativeOwnerError::IoUnavailable)?;
        Ok(Self(path))
    }
}

impl NativeFileIdentity {
    /// Create a typed identity only inside the Core verified backend.
    pub(super) fn from_verified_core_snapshot(volume_serial: u32, file_index: u64) -> Result<Self> {
        if file_index == 0 {
            return Err(NativeOwnerError::InvalidPermit);
        }
        Ok(Self {
            volume_serial,
            file_index,
        })
    }
}

impl RegisteredNativeProject {
    /// Bind the Core's exact registered-project snapshot into the owner API.
    pub(super) fn from_verified_core_snapshot(
        canonical_cwd: PathBuf,
        project_id: String,
        project_version: u64,
        identity_digest: String,
        directory_identity: NativeFileIdentity,
    ) -> Result<Self> {
        let value = Self {
            canonical_cwd,
            project_id,
            project_version,
            identity_digest,
            directory_identity,
        };
        validate_registered_project(&value)?;
        Ok(value)
    }
}

impl TrustedNativeExecutable {
    /// Bind the exact executable evidence rechecked by the private Core gate.
    pub(super) fn from_verified_core_snapshot(
        canonical_path: PathBuf,
        sha256: String,
        file_identity: NativeFileIdentity,
    ) -> Result<Self> {
        let value = Self {
            canonical_path,
            sha256,
            file_identity,
        };
        validate_trusted_executable(&value)?;
        Ok(value)
    }
}

impl Drop for NeutralTemp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.0);
    }
}

fn validate_native_consent(receipt: &str, scope: &str) -> Result<()> {
    if uuid::Uuid::parse_str(receipt)
        .is_ok_and(|id| id.get_version_num() == 4 && id.to_string() == receipt)
        && valid_digest(scope)
    {
        Ok(())
    } else {
        Err(NativeOwnerError::InvalidPermit)
    }
}
fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_:.".contains(&byte))
}

fn validate_digest(value: &str) -> Result<()> {
    if valid_digest(value) {
        Ok(())
    } else {
        Err(NativeOwnerError::InvalidPermit)
    }
}

fn validate_trusted_executable(executable: &TrustedNativeExecutable) -> Result<()> {
    validate_digest(&executable.sha256)?;
    if !local_drive_path(&executable.canonical_path)
        || executable.canonical_path.file_name() != Some(OsStr::new("agy.exe"))
        || executable.file_identity.file_index == 0
    {
        return Err(NativeOwnerError::InvalidExecutable);
    }
    Ok(())
}

fn validate_registered_project(project: &RegisteredNativeProject) -> Result<()> {
    if !local_drive_path(&project.canonical_cwd)
        || !valid_identifier(&project.project_id)
        || project.project_version == 0
        || !valid_digest(&project.identity_digest)
        || project.directory_identity.file_index == 0
    {
        return Err(NativeOwnerError::InvalidPermit);
    }
    Ok(())
}

fn validate_argv(argv: &[&str]) -> Result<()> {
    if argv == ACP_ARGS {
        Ok(())
    } else {
        Err(NativeOwnerError::InvalidPermit)
    }
}
fn local_drive_path(path: &Path) -> bool {
    path.is_absolute()
        && matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        )
        && path.to_str().is_some_and(|text| {
            text.len() <= MAX_PATH_CHARS
                && !text.contains(';')
                && !text.contains('"')
                && !text.chars().any(char::is_control)
        })
}

fn plain_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| {
        metadata.is_dir() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    })
}

fn plain_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| {
        metadata.is_file() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    })
}

fn file_identity(handle: HANDLE) -> Result<NativeFileIdentity> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: handle is live and points to a file/directory opened by this owner.
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
        return Err(NativeOwnerError::IoUnavailable);
    }
    Ok(NativeFileIdentity {
        volume_serial: info.dwVolumeSerialNumber,
        file_index: ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
    })
}

fn recheck_executable(trusted: &TrustedNativeExecutable) -> Result<std::fs::File> {
    let local = checked_environment_path("LOCALAPPDATA")?;
    let package = local.join("agy");
    let bin = package.join("bin");
    let installed = bin.join("agy.exe");
    if !plain_directory(&package) || !plain_directory(&bin) || !plain_file(&installed) {
        return Err(NativeOwnerError::InvalidExecutable);
    }
    let exact =
        std::fs::canonicalize(&installed).map_err(|_| NativeOwnerError::InvalidExecutable)?;
    if exact != trusted.canonical_path || !plain_file(&trusted.canonical_path) {
        return Err(NativeOwnerError::InvalidExecutable);
    }
    let canonical = std::fs::canonicalize(&trusted.canonical_path)
        .map_err(|_| NativeOwnerError::InvalidExecutable)?;
    if canonical != trusted.canonical_path || !plain_file(&canonical) {
        return Err(NativeOwnerError::InvalidExecutable);
    }
    let guard = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ_ONLY)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&canonical)
        .map_err(|_| NativeOwnerError::InvalidExecutable)?;
    let observed = file_identity(guard.as_raw_handle())?;
    if !handle_kind(guard.as_raw_handle(), false)? || observed != trusted.file_identity {
        return Err(NativeOwnerError::InvalidExecutable);
    }
    let digest = hash_file_bounded(&guard)?;
    if digest != trusted.sha256 {
        return Err(NativeOwnerError::InvalidExecutable);
    }
    Ok(guard)
}

fn handle_kind(handle: HANDLE, directory: bool) -> Result<bool> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: exact live owned handle and initialized output.
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
        return Err(NativeOwnerError::IoUnavailable);
    }
    Ok(info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0
        && (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) == directory)
}
// Pin canonical ancestor names against reparse/rename at launch; not isolation.
fn pin_ancestors(path: &Path) -> Result<Vec<OwnedHandle>> {
    let mut guards = Vec::new();
    let mut ancestor = path.parent();
    while let Some(dir) = ancestor {
        if dir.parent().is_none() {
            break;
        }
        if guards.len() >= 64 || !local_drive_path(dir) || !plain_directory(dir) {
            return Err(NativeOwnerError::InvalidPermit);
        }
        let wide = wide_null(dir.as_os_str())?;
        // SAFETY: canonical directory; deny write/delete sharing and reparse traversal.
        let guard = own_handle(unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ,
                ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                ptr::null_mut(),
            )
        })?;
        if !handle_kind(guard.as_raw_handle(), true)? {
            return Err(NativeOwnerError::InvalidPermit);
        }
        guards.push(guard);
        ancestor = dir.parent();
    }
    Ok(guards)
}
fn recheck_registered_cwd(project: &RegisteredNativeProject) -> Result<OwnedHandle> {
    if !plain_directory(&project.canonical_cwd) {
        return Err(NativeOwnerError::ProjectChanged);
    }
    let canonical = std::fs::canonicalize(&project.canonical_cwd)
        .map_err(|_| NativeOwnerError::ProjectChanged)?;
    if canonical != project.canonical_cwd || !plain_directory(&canonical) {
        return Err(NativeOwnerError::ProjectChanged);
    }
    let wide = wide_null(canonical.as_os_str())?;
    // SAFETY: exact canonical path; share-read-only pins this directory name
    // against replacement/rename while the child is alive.
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            ptr::null_mut(),
        )
    };
    let guard = own_handle(raw)?;
    if !handle_kind(guard.as_raw_handle(), true)?
        || file_identity(guard.as_raw_handle())? != project.directory_identity
    {
        return Err(NativeOwnerError::ProjectChanged);
    }
    Ok(guard)
}

fn hash_file_bounded(file: &std::fs::File) -> Result<String> {
    const MAX_EXECUTABLE_BYTES: usize = 512 * 1024 * 1024;
    let mut reader = file
        .try_clone()
        .map_err(|_| NativeOwnerError::IoUnavailable)?;
    let length = reader
        .metadata()
        .map_err(|_| NativeOwnerError::IoUnavailable)?
        .len();
    if length == 0 || length > MAX_EXECUTABLE_BYTES as u64 {
        return Err(NativeOwnerError::InvalidExecutable);
    }
    let mut hasher = sha2::Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut read_total = 0usize;
    loop {
        let read = reader
            .read(&mut buffer)
            .map_err(|_| NativeOwnerError::IoUnavailable)?;
        if read == 0 {
            break;
        }
        read_total = read_total
            .checked_add(read)
            .ok_or(NativeOwnerError::InvalidExecutable)?;
        if read_total > MAX_EXECUTABLE_BYTES {
            return Err(NativeOwnerError::InvalidExecutable);
        }
        sha2::Digest::update(&mut hasher, &buffer[..read]);
    }
    if read_total as u64 != length {
        return Err(NativeOwnerError::InvalidExecutable);
    }
    let hash = sha2::Digest::finalize(hasher);
    Ok(hash.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn checked_environment_path(name: &str) -> Result<PathBuf> {
    let path = PathBuf::from(std::env::var_os(name).ok_or(NativeOwnerError::InvalidPermit)?);
    if !local_drive_path(&path) || !plain_directory(&path) {
        return Err(NativeOwnerError::InvalidPermit);
    }
    Ok(path)
}

fn process_environment(bin: &Path, temp: &Path) -> Result<Vec<(String, OsString)>> {
    let root = checked_environment_path("SystemRoot")?;
    let profile = checked_environment_path("USERPROFILE")?;
    let local = checked_environment_path("LOCALAPPDATA")?;
    let roaming = checked_environment_path("APPDATA")?;
    let path = std::env::join_paths([root.join("System32"), root.clone(), bin.to_path_buf()])
        .map_err(|_| NativeOwnerError::InvalidPermit)?;
    // No parent env is inherited. The installed CLI gets only OS/profile paths
    // it needs for its own installed authorization and private scratch paths.
    Ok(vec![
        ("APPDATA".to_owned(), roaming.into_os_string()),
        ("LOCALAPPDATA".to_owned(), local.into_os_string()),
        ("PATH".to_owned(), path),
        ("SystemRoot".to_owned(), root.clone().into_os_string()),
        ("TEMP".to_owned(), temp.as_os_str().to_owned()),
        ("TMP".to_owned(), temp.as_os_str().to_owned()),
        ("USERPROFILE".to_owned(), profile.into_os_string()),
        ("WINDIR".to_owned(), root.into_os_string()),
    ])
}

fn environment_block(entries: &[(String, OsString)]) -> Result<Vec<u16>> {
    let mut entries = entries.to_vec();
    entries.sort_by(|left, right| {
        left.0
            .to_ascii_uppercase()
            .cmp(&right.0.to_ascii_uppercase())
    });
    let mut block = Vec::new();
    for (name, value) in entries {
        if name.is_empty()
            || name.contains('=')
            || name.chars().any(char::is_control)
            || value.to_string_lossy().chars().any(|ch| ch == '\0')
        {
            return Err(NativeOwnerError::InvalidPermit);
        }
        block.extend(OsStr::new(&format!("{name}=")).encode_wide());
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

fn wide_null(value: &OsStr) -> Result<Vec<u16>> {
    let mut wide: Vec<u16> = value.encode_wide().collect();
    if wide.is_empty() || wide.contains(&0) {
        return Err(NativeOwnerError::InvalidPermit);
    }
    wide.push(0);
    Ok(wide)
}

fn quote_arg(value: &OsStr) -> Result<Vec<u16>> {
    let text = value.to_str().ok_or(NativeOwnerError::InvalidPermit)?;
    if text.contains('\0') || text.chars().any(char::is_control) {
        return Err(NativeOwnerError::InvalidPermit);
    }
    let mut output = String::from("\"");
    let mut slashes = 0usize;
    for ch in text.chars() {
        if ch == '\\' {
            slashes += 1;
        } else if ch == '"' {
            output.push_str(&"\\".repeat(slashes * 2 + 1));
            output.push('"');
            slashes = 0;
        } else {
            output.push_str(&"\\".repeat(slashes));
            output.push(ch);
            slashes = 0;
        }
    }
    output.push_str(&"\\".repeat(slashes * 2));
    output.push('"');
    Ok(output.encode_utf16().collect())
}

fn command_line(executable: &Path, argv: &[&str]) -> Result<Vec<u16>> {
    validate_argv(argv)?;
    let mut command = quote_arg(executable.as_os_str())?;
    for arg in argv {
        command.push(' ' as u16);
        command.extend(quote_arg(OsStr::new(arg))?);
        if command.len() > MAX_ARG_BYTES {
            return Err(NativeOwnerError::InvalidPermit);
        }
    }
    command.push(0);
    Ok(command)
}

fn own_handle(raw: HANDLE) -> Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(NativeOwnerError::ProcessUnavailable);
    }
    // SAFETY: caller supplies a freshly returned owned handle, never borrowed.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn mark_inheritable(handle: &OwnedHandle) -> Result<()> {
    // SAFETY: live and exclusively owned handle.
    if unsafe {
        SetHandleInformation(
            handle.as_raw_handle(),
            HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
        )
    } == 0
    {
        return Err(NativeOwnerError::ProcessUnavailable);
    }
    Ok(())
}

fn pipe() -> Result<(std::fs::File, OwnedHandle)> {
    let mut reader = ptr::null_mut();
    let mut writer = ptr::null_mut();
    // SAFETY: exact valid output pointers. Only the child-facing end is marked
    // inheritable later and is passed in the PROC_THREAD_ATTRIBUTE_HANDLE_LIST.
    if unsafe { CreatePipe(&mut reader, &mut writer, ptr::null(), 0) } == 0 {
        return Err(NativeOwnerError::ProcessUnavailable);
    }
    let reader = own_handle(reader);
    let writer = own_handle(writer);
    let (reader, writer) = (reader?, writer?);
    mark_inheritable(&writer)?;
    Ok((std::fs::File::from(reader), writer))
}

fn stdin_pipe() -> Result<(OwnedHandle, OwnedHandle)> {
    let mut child_read = ptr::null_mut();
    let mut parent_write = ptr::null_mut();
    // SAFETY: exact valid output pointers, default non-inheritable security.
    if unsafe { CreatePipe(&mut child_read, &mut parent_write, ptr::null(), 0) } == 0 {
        return Err(NativeOwnerError::ProcessUnavailable);
    }
    let child_read = own_handle(child_read);
    let parent_write = own_handle(parent_write);
    let (child_read, parent_write) = (child_read?, parent_write?);
    mark_inheritable(&child_read)?;
    Ok((child_read, parent_write))
}

struct HandleAttributes {
    storage: Vec<usize>,
    handles: Box<[HANDLE; 3]>,
}

impl HandleAttributes {
    fn new(handles: [HANDLE; 3]) -> Result<Self> {
        let mut bytes = 0usize;
        // SAFETY: documented sizing call with null list and valid size output.
        let initialized =
            unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut bytes) };
        // SAFETY: GetLastError is read immediately on the same thread.
        if initialized != 0
            || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER
            || bytes == 0
            || bytes > 64 * 1024
        {
            return Err(NativeOwnerError::ProcessUnavailable);
        }
        let words = bytes.div_ceil(size_of::<usize>());
        let mut storage = vec![0usize; words];
        // SAFETY: aligned sized storage lives through CreateProcessW.
        if unsafe {
            InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), 1, 0, &mut bytes)
        } == 0
        {
            return Err(NativeOwnerError::ProcessUnavailable);
        }
        let mut value = Self {
            storage,
            handles: Box::new(handles),
        };
        let values = value.handles.as_mut_ptr().cast();
        // SAFETY: exact three-handle array and initialized list remain live.
        if unsafe {
            UpdateProcThreadAttribute(
                value.storage.as_mut_ptr().cast(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                values,
                size_of::<[HANDLE; 3]>(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(NativeOwnerError::ProcessUnavailable);
        }
        Ok(value)
    }

    fn as_mut_ptr(&mut self) -> *mut std::ffi::c_void {
        self.storage.as_mut_ptr().cast()
    }
}

impl Drop for HandleAttributes {
    fn drop(&mut self) {
        // SAFETY: storage was initialized successfully for every constructed value.
        unsafe { DeleteProcThreadAttributeList(self.as_mut_ptr()) };
    }
}

struct ActiveTree;
impl ActiveTree {
    fn acquire() -> Result<Self> {
        if CLEANUP_FENCED.load(Ordering::Acquire)
            || ACTIVE_TREE
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return Err(NativeOwnerError::CleanupFenced);
        }
        let owner = Self;
        if CLEANUP_FENCED.load(Ordering::Acquire) {
            return Err(NativeOwnerError::CleanupFenced);
        }
        Ok(owner)
    }
}
impl Drop for ActiveTree {
    fn drop(&mut self) {
        ACTIVE_TREE.store(false, Ordering::Release);
    }
}

impl OwnedNativeProcess {
    fn launch(
        permit: CoreVerifiedNativeLaunchPermit,
        launch_cancelled: Arc<AtomicBool>,
    ) -> Result<Self> {
        if CLEANUP_FENCED.load(Ordering::Acquire) {
            return Err(NativeOwnerError::CleanupFenced);
        }
        let permit = permit.into_fields();
        let active_tree = ActiveTree::acquire()?;
        if launch_cancelled.load(Ordering::Acquire)
            || std::time::Instant::now() >= permit.launch_deadline
        {
            return Err(NativeOwnerError::InvalidPermit);
        }
        let executable = TrustedNativeExecutable::from_verified_core_snapshot(
            permit.executable_path,
            permit.executable_sha256,
            NativeFileIdentity::from_verified_core_snapshot(
                permit.executable_volume_serial,
                permit.executable_file_index,
            )?,
        )?;
        let project = RegisteredNativeProject::from_verified_core_snapshot(
            permit.canonical_cwd,
            permit.project_id,
            permit.project_version,
            permit.identity_digest,
            NativeFileIdentity::from_verified_core_snapshot(
                permit.cwd_volume_serial,
                permit.cwd_file_index,
            )?,
        )?;
        validate_native_consent(&permit.consent_receipt_id, &permit.native_scope_digest)?;
        validate_digest(&permit.request_digest)?;
        validate_trusted_executable(&executable)?;
        validate_registered_project(&project)?;
        let mut ancestor_guards = pin_ancestors(&executable.canonical_path)?;
        ancestor_guards.extend(pin_ancestors(&project.canonical_cwd)?);
        let executable_guard = recheck_executable(&executable)?;
        let cwd_guard = recheck_registered_cwd(&project)?;
        let neutral_temp = NeutralTemp::create()?;
        let env = process_environment(
            executable
                .canonical_path
                .parent()
                .ok_or(NativeOwnerError::InvalidExecutable)?,
            &neutral_temp.0,
        )?;
        let mut env_block = environment_block(&env)?;
        let application = wide_null(executable.canonical_path.as_os_str())?;
        let cwd = wide_null(project.canonical_cwd.as_os_str())?;
        let mut command = command_line(&executable.canonical_path, ACP_ARGS)?;
        let (stdout, stdout_writer) = pipe()?;
        let (stderr, stderr_writer) = pipe()?;
        let (stdin_reader, stdin_writer) = stdin_pipe()?;
        let handles = [
            stdin_reader.as_raw_handle(),
            stdout_writer.as_raw_handle(),
            stderr_writer.as_raw_handle(),
        ];
        let mut attributes = HandleAttributes::new(handles)?;
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = handles[0];
        startup.StartupInfo.hStdOutput = handles[1];
        startup.StartupInfo.hStdError = handles[2];
        startup.lpAttributeList = attributes.as_mut_ptr().cast();
        // SAFETY: private unnamed Job Object with no breakaway flags.
        let job = own_handle(unsafe { CreateJobObjectW(ptr::null(), ptr::null()) })?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = private_job_limit_flags();
        limits.BasicLimitInformation.ActiveProcessLimit = MAX_JOB_PROCESSES;
        // SAFETY: live owned Job Object and initialized exact structure.
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&mut limits as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } == 0
        {
            return Err(NativeOwnerError::ProcessUnavailable);
        }
        let mut process = PROCESS_INFORMATION::default();
        if launch_cancelled.load(Ordering::Acquire)
            || std::time::Instant::now() >= permit.launch_deadline
        {
            return Err(NativeOwnerError::InvalidPermit);
        }
        // SAFETY: all buffers are writable/NUL-terminated UTF-16, only the
        // three stdio handles are allowlisted, and application is exact agy.exe.
        let created = unsafe {
            CreateProcessW(
                application.as_ptr(),
                command.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                1,
                CREATE_SUSPENDED
                    | CREATE_NEW_PROCESS_GROUP
                    | CREATE_NO_WINDOW
                    | CREATE_UNICODE_ENVIRONMENT
                    | EXTENDED_STARTUPINFO_PRESENT,
                env_block.as_mut_ptr().cast(),
                cwd.as_ptr(),
                &startup.StartupInfo,
                &mut process,
            )
        };
        drop(attributes);
        drop(stdin_reader);
        drop(stdout_writer);
        drop(stderr_writer);
        if created == 0 {
            return Err(NativeOwnerError::ProcessUnavailable);
        }
        let process_handle = match own_handle(process.hProcess) {
            Ok(handle) => handle,
            Err(_) => {
                CLEANUP_FENCED.store(true, Ordering::Release);
                drop(own_handle(process.hThread));
                return Err(NativeOwnerError::CleanupUnconfirmed);
            }
        };
        let thread = match own_handle(process.hThread) {
            Ok(handle) => handle,
            Err(_) => {
                // SAFETY: exact suspended primary process from CreateProcessW.
                let _ = unsafe { TerminateProcess(process_handle.as_raw_handle(), 1) };
                let _ = unsafe {
                    WaitForSingleObject(
                        process_handle.as_raw_handle(),
                        CLEANUP_TIMEOUT.as_millis() as u32,
                    )
                };
                CLEANUP_FENCED.store(true, Ordering::Release);
                return Err(NativeOwnerError::CleanupUnconfirmed);
            }
        };
        let mut owned = Self::from_suspended(
            process_handle,
            thread,
            job,
            stdout,
            stderr,
            stdin_writer,
            executable_guard,
            cwd_guard,
            ancestor_guards,
            neutral_temp,
            permit.consent_receipt_id,
            permit.native_scope_digest,
            permit.request_digest,
            launch_cancelled,
            permit.launch_deadline,
            active_tree,
        );
        if let Err(error) = owned.admit_suspended() {
            // Do not let Drop silently downgrade an uncertain process cleanup
            // to an ordinary pre-dispatch failure. The durable owner gate must
            // remain held on unknown termination even if no prompt was sent.
            owned.abort_and_confirm_sync();
            if !owned.quiescent.load(Ordering::Acquire) || CLEANUP_FENCED.load(Ordering::Acquire) {
                return Err(NativeOwnerError::CleanupUnconfirmed);
            }
            return Err(error);
        }
        Ok(owned)
    }

    fn from_suspended(
        process: OwnedHandle,
        thread: OwnedHandle,
        job: OwnedHandle,
        stdout: std::fs::File,
        stderr: std::fs::File,
        stdin: OwnedHandle,
        executable_guard: std::fs::File,
        cwd_guard: OwnedHandle,
        ancestor_guards: Vec<OwnedHandle>,
        neutral_temp: NeutralTemp,
        consent_receipt_id: String,
        native_scope_digest: String,
        request_digest: String,
        launch_cancelled: Arc<AtomicBool>,
        launch_deadline: std::time::Instant,
        active_tree: ActiveTree,
    ) -> Self {
        Self {
            process,
            job,
            stdout: Mutex::new(PipeReader {
                file: stdout,
                total: 0,
                eof: false,
            }),
            stderr: Mutex::new(PipeReader {
                file: stderr,
                total: 0,
                eof: false,
            }),
            stdin: Mutex::new(Some(stdin)),
            stdin_total: AtomicUsize::new(0),
            quiescent: AtomicBool::new(false),
            assigned: false,
            _thread: thread,
            _executable_guard: executable_guard,
            _cwd_guard: cwd_guard,
            _ancestor_guards: ancestor_guards,
            _neutral_temp: neutral_temp,
            _consent_receipt_id: consent_receipt_id,
            _native_scope_digest: native_scope_digest,
            _request_digest: request_digest,
            generation: uuid::Uuid::new_v4().to_string(),
            launch_cancelled,
            launch_deadline,
            _active_tree: active_tree,
        }
    }

    fn admit_suspended(&mut self) -> Result<()> {
        admit_before_resume(self)
    }

    fn assign_to_private_job(&mut self) -> Result<()> {
        // SAFETY: exact private job and suspended process handles.
        if unsafe {
            AssignProcessToJobObject(self.job.as_raw_handle(), self.process.as_raw_handle())
        } == 0
        {
            return Err(NativeOwnerError::ProcessUnavailable);
        }
        self.assigned = true;
        Ok(())
    }

    fn verify_private_job_membership(&mut self) -> Result<()> {
        let mut in_job = 0;
        // SAFETY: both owned handles are live and exact.
        if unsafe {
            IsProcessInJob(
                self.process.as_raw_handle(),
                self.job.as_raw_handle(),
                &mut in_job,
            )
        } == 0
            || in_job == 0
            || self.active_count()? != 1
        {
            return Err(NativeOwnerError::ProcessUnavailable);
        }
        if !self.private_job_has_required_limits()? {
            return Err(NativeOwnerError::ProcessUnavailable);
        }
        Ok(())
    }

    fn private_job_has_required_limits(&self) -> Result<bool> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // SAFETY: initialized output structure and exact owned job.
        if unsafe {
            QueryInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&mut limits as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(NativeOwnerError::ProcessUnavailable);
        }
        Ok(
            valid_non_breakaway_job_flags(limits.BasicLimitInformation.LimitFlags)
                && limits.BasicLimitInformation.ActiveProcessLimit == MAX_JOB_PROCESSES,
        )
    }

    fn resume_primary_thread(&mut self) -> Result<()> {
        if CLEANUP_FENCED.load(Ordering::Acquire)
            || self.launch_cancelled.load(Ordering::Acquire)
            || std::time::Instant::now() >= self.launch_deadline
        {
            return Err(NativeOwnerError::InvalidPermit);
        }
        // SAFETY: exact primary thread returned by CreateProcessW, still suspended.
        if unsafe { ResumeThread(self._thread.as_raw_handle()) } != 1 {
            return Err(NativeOwnerError::ProcessUnavailable);
        }
        Ok(())
    }

    /// Write one bounded stdin chunk asynchronously; a blocked write is fenced
    /// by timeout, own-job abort, and confirmed descendant quiescence.
    pub(super) async fn write_stdin(&self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if bytes.len() > MAX_STDIN_WRITE || self.quiescent.load(Ordering::Acquire) {
            return Err(NativeOwnerError::InputLimit);
        }
        let stdin = timeout(IO_TIMEOUT, self.stdin.lock())
            .await
            .map_err(|_| NativeOwnerError::Timeout)?;
        let handle = stdin.as_ref().ok_or(NativeOwnerError::IoUnavailable)?;
        self.stdin_total
            .try_update(Ordering::AcqRel, Ordering::Acquire, |total| {
                total
                    .checked_add(bytes.len())
                    .filter(|next| *next <= MAX_STDIN_BYTES)
            })
            .map_err(|_| NativeOwnerError::InputLimit)?;
        let duplicate = duplicate_handle(handle.as_raw_handle())?;
        let payload = bytes.to_vec();
        let mut abort_on_cancel = InFlightAbort {
            owner: self,
            completed: false,
        };
        let mut writer = tokio::task::spawn_blocking(move || {
            let mut file = std::fs::File::from(duplicate);
            file.write_all(&payload)
                .map_err(|_| NativeOwnerError::IoUnavailable)
        });
        match timeout(IO_TIMEOUT, &mut writer).await {
            Ok(Ok(Ok(()))) => {
                abort_on_cancel.completed = true;
                Ok(())
            }
            Ok(Ok(Err(error))) => {
                abort_on_cancel.owner.abort_and_confirm_sync();
                abort_on_cancel.completed = true;
                Err(error)
            }
            Ok(Err(_)) => {
                abort_on_cancel.owner.abort_and_confirm_sync();
                CLEANUP_FENCED.store(true, Ordering::Release);
                abort_on_cancel.completed = true;
                Err(NativeOwnerError::CleanupUnconfirmed)
            }
            Err(_) => {
                abort_on_cancel.owner.abort_and_confirm_sync();
                let joined = timeout(CLEANUP_TIMEOUT, writer).await;
                match joined {
                    Ok(Ok(_)) if self.quiescent.load(Ordering::Acquire) => {
                        abort_on_cancel.completed = true;
                        Err(NativeOwnerError::Timeout)
                    }
                    _ => {
                        CLEANUP_FENCED.store(true, Ordering::Release);
                        abort_on_cancel.completed = true;
                        Err(NativeOwnerError::CleanupUnconfirmed)
                    }
                }
            }
        }
    }

    /// Close child stdin so the ACP server observes input EOF.
    async fn close_stdin(&self) -> Result<()> {
        timeout(IO_TIMEOUT, self.stdin.lock())
            .await
            .map_err(|_| NativeOwnerError::Timeout)?
            .take();
        Ok(())
    }

    // Synchronous Win32 anonymous-pipe peek/read can block. Run the entire
    // bounded poll off the async executor, and join or fence native workers.
    async fn read_stream(
        &self,
        stream: &Mutex<PipeReader>,
        wait: Duration,
        limit: usize,
    ) -> Result<BoundedOutput> {
        let delay = wait.min(IO_TIMEOUT);
        let mut stream = timeout(IO_TIMEOUT, stream.lock())
            .await
            .map_err(|_| NativeOwnerError::Timeout)?;
        if stream.eof {
            return Ok(None);
        }
        let duplicate = duplicate_handle(stream.file.as_raw_handle())?;
        let total = stream.total;
        let deadline = std::time::Instant::now() + delay;
        let mut guard = InFlightAbort {
            owner: self,
            completed: false,
        };
        let mut worker = tokio::task::spawn_blocking(move || {
            bounded_pipe_poll(std::fs::File::from(duplicate), total, limit, deadline)
        });
        let result = match timeout(delay + Duration::from_millis(250), &mut worker).await {
            Ok(Ok(value)) => {
                guard.completed = true;
                value
            }
            Ok(Err(_)) => {
                self.abort_and_confirm_sync();
                CLEANUP_FENCED.store(true, Ordering::Release);
                guard.completed = true;
                return Err(NativeOwnerError::CleanupUnconfirmed);
            }
            Err(_) => {
                self.abort_and_confirm_sync();
                let joined = timeout(CLEANUP_TIMEOUT, worker).await;
                guard.completed = true;
                if !matches!(joined, Ok(Ok(_))) || !self.quiescent.load(Ordering::Acquire) {
                    CLEANUP_FENCED.store(true, Ordering::Release);
                    return Err(NativeOwnerError::CleanupUnconfirmed);
                }
                return Err(NativeOwnerError::IoUnavailable);
            }
        };
        match result {
            Ok(PipePoll::Idle) => Err(NativeOwnerError::Timeout),
            Ok(PipePoll::Eof) => {
                stream.eof = true;
                Ok(None)
            }
            Ok(PipePoll::Bytes(bytes)) => {
                stream.total += bytes.len();
                Ok(Some(bytes))
            }
            Err(error) => {
                self.abort_and_confirm_sync();
                Err(error)
            }
        }
    }

    async fn read_stdout(&self, wait: Duration) -> Result<BoundedOutput> {
        self.read_stream(&self.stdout, wait, MAX_STDOUT_BYTES).await
    }
    async fn read_stderr(&self, wait: Duration) -> Result<BoundedOutput> {
        self.read_stream(&self.stderr, wait, MAX_STDERR_BYTES).await
    }

    fn exit_code(&self) -> Result<Option<u32>> {
        // SAFETY: exact process handle returned by our CreateProcessW call.
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut code = 0u32;
                // SAFETY: signaled process and valid output pointer.
                if unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } == 0 {
                    return Err(NativeOwnerError::ProcessUnavailable);
                }
                Ok(Some(code))
            }
            _ => Err(NativeOwnerError::ProcessUnavailable),
        }
    }

    fn active_count(&self) -> Result<u32> {
        let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: initialized output and exact owned private job handle.
        if unsafe {
            QueryInformationJobObject(
                self.job.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&mut accounting as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(NativeOwnerError::CleanupUnconfirmed);
        }
        Ok(accounting.ActiveProcesses)
    }

    fn kill_suspended(&self) {
        // SAFETY: exact child process handle; never acts on a caller-supplied PID.
        let _ = unsafe { TerminateProcess(self.process.as_raw_handle(), 1) };
    }

    fn abort_and_confirm_sync(&self) {
        if self.assigned {
            // SAFETY: private Job Object created for this one ACP process tree.
            let _ = unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
        } else {
            self.kill_suspended();
        }
        if self.confirm_quiescence_sync() {
            self.quiescent.store(true, Ordering::Release);
        } else {
            CLEANUP_FENCED.store(true, Ordering::Release);
        }
    }

    fn confirm_quiescence_sync(&self) -> bool {
        let deadline = std::time::Instant::now() + CLEANUP_TIMEOUT;
        loop {
            let exited = matches!(self.exit_code(), Ok(Some(_)));
            let empty = matches!(self.active_count(), Ok(0));
            if exited && empty {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(POLL_DELAY);
        }
    }
}

trait SuspendedAdmission {
    fn assign(&mut self) -> Result<()>;
    fn verify_membership(&mut self) -> Result<()>;
    fn resume(&mut self) -> Result<()>;
}

fn admit_before_resume(owner: &mut impl SuspendedAdmission) -> Result<()> {
    owner.assign()?;
    owner.verify_membership()?;
    owner.resume()
}

impl SuspendedAdmission for OwnedNativeProcess {
    fn assign(&mut self) -> Result<()> {
        self.assign_to_private_job()
    }

    fn verify_membership(&mut self) -> Result<()> {
        self.verify_private_job_membership()
    }

    fn resume(&mut self) -> Result<()> {
        self.resume_primary_thread()
    }
}

fn private_job_limit_flags() -> u32 {
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
}

fn valid_non_breakaway_job_flags(flags: u32) -> bool {
    flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE != 0
        && flags & JOB_OBJECT_LIMIT_ACTIVE_PROCESS != 0
        && flags & JOB_OBJECT_LIMIT_BREAKAWAY_OK == 0
        && flags & JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK == 0
}

impl Drop for OwnedNativeProcess {
    fn drop(&mut self) {
        if !self.quiescent.load(Ordering::Acquire) {
            self.abort_and_confirm_sync();
        }
    }
}

fn duplicate_handle(handle: HANDLE) -> Result<OwnedHandle> {
    let mut duplicate = ptr::null_mut();
    // SAFETY: duplicate the live owned handle into this process, non-inheritable.
    if unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            handle,
            GetCurrentProcess(),
            &mut duplicate,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    } == 0
    {
        return Err(NativeOwnerError::IoUnavailable);
    }
    own_handle(duplicate)
}

fn peek_available(stream: &impl AsRawHandle) -> Result<Option<usize>> {
    let mut available = 0u32;
    // SAFETY: exact owned pipe read handle; only available-byte count is read.
    if unsafe {
        PeekNamedPipe(
            stream.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            &mut available,
            ptr::null_mut(),
        )
    } == 0
    {
        // SAFETY: GetLastError follows the failed pipe call immediately.
        return if unsafe { GetLastError() } == ERROR_BROKEN_PIPE {
            Ok(None)
        } else {
            Err(NativeOwnerError::IoUnavailable)
        };
    }
    Ok(Some(available as usize))
}

enum PipePoll {
    Idle,
    Eof,
    Bytes(Vec<u8>),
}
fn bounded_pipe_poll(
    mut file: std::fs::File,
    total: usize,
    limit: usize,
    deadline: std::time::Instant,
) -> Result<PipePoll> {
    loop {
        match peek_available(&file)? {
            None => return Ok(PipePoll::Eof),
            Some(0) if std::time::Instant::now() >= deadline => return Ok(PipePoll::Idle),
            Some(0) => std::thread::sleep(POLL_DELAY),
            Some(available) => {
                let count = bounded_read_len(available, total, limit)?;
                let mut bytes = vec![0u8; count];
                let read = file
                    .read(&mut bytes)
                    .map_err(|_| NativeOwnerError::IoUnavailable)?;
                if read == 0 {
                    return Ok(PipePoll::Eof);
                }
                bytes.truncate(read);
                return Ok(PipePoll::Bytes(bytes));
            }
        }
    }
}
fn bounded_read_len(available: usize, total: usize, limit: usize) -> Result<usize> {
    if available == 0 || total >= limit {
        return Err(NativeOwnerError::OutputLimit);
    }
    let count = available.min(MAX_OUTPUT_READ).min(limit - total);
    if count == 0 {
        return Err(NativeOwnerError::OutputLimit);
    }
    Ok(count)
}

// Concrete bounded async pipe adapter; ownership stays private to this
// exact native ordinary-chat tree. No independently contained launch here.
const BRIDGE_BUFFER: usize = 64 * 1024;
const PIPE_POLL: Duration = Duration::from_secs(1);
fn failure(error: NativeOwnerError) -> Failure {
    match error {
        NativeOwnerError::InvalidPermit
        | NativeOwnerError::InvalidExecutable
        | NativeOwnerError::ProjectChanged => Failure::AuthorityUnavailable,
        NativeOwnerError::OutputLimit | NativeOwnerError::InputLimit => Failure::Limit,
        NativeOwnerError::Timeout => Failure::Timeout,
        NativeOwnerError::CleanupFenced | NativeOwnerError::CleanupUnconfirmed => {
            Failure::CleanupUnconfirmed
        }
        NativeOwnerError::ProcessUnavailable | NativeOwnerError::IoUnavailable => {
            Failure::Transport
        }
    }
}
struct LaunchCancellation {
    cancelled: Arc<AtomicBool>,
    completed: bool,
}
impl Drop for LaunchCancellation {
    fn drop(&mut self) {
        if !self.completed {
            self.cancelled.store(true, Ordering::Release);
            CLEANUP_FENCED.store(true, Ordering::Release);
        }
    }
}
pub(super) struct NativeJobTree {
    process: Arc<OwnedNativeProcess>,
    pumps: Vec<JoinHandle<Result<()>>>,
    stdio_taken: bool,
    cleanup_confirmed: bool,
}
impl NativeJobTree {
    pub(super) async fn launch(
        permit: CoreVerifiedNativeLaunchPermit,
        intent: &TurnIntent,
        args: &[&str],
    ) -> super::Result<Self> {
        if !permit.matches_intent(intent) || validate_argv(args).is_err() {
            return Err(Failure::AuthorityUnavailable);
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut guard = LaunchCancellation {
            cancelled: cancelled.clone(),
            completed: false,
        };
        let worker =
            tokio::task::spawn_blocking(move || OwnedNativeProcess::launch(permit, cancelled));
        let result = match worker.await {
            Ok(result) => result.map_err(failure),
            Err(_) => {
                CLEANUP_FENCED.store(true, Ordering::Release);
                Err(Failure::CleanupUnconfirmed)
            }
        };
        guard.completed = true;
        result.map(|process| Self {
            process: Arc::new(process),
            pumps: Vec::new(),
            stdio_taken: false,
            cleanup_confirmed: false,
        })
    }
}
async fn pump_output(
    process: Arc<OwnedNativeProcess>,
    mut target: DuplexStream,
    diagnostic: bool,
) -> Result<()> {
    loop {
        let read = if diagnostic {
            process.read_stderr(PIPE_POLL).await
        } else {
            process.read_stdout(PIPE_POLL).await
        };
        match read {
            Ok(None) => {
                target
                    .shutdown()
                    .await
                    .map_err(|_| NativeOwnerError::IoUnavailable)?;
                return Ok(());
            }
            Ok(Some(mut bytes)) => {
                let sent = target.write_all(&bytes).await;
                bytes.fill(0);
                sent.map_err(|_| NativeOwnerError::IoUnavailable)?
            }
            Err(NativeOwnerError::Timeout) => continue,
            Err(error) => return Err(error),
        }
    }
}
async fn pump_input(process: Arc<OwnedNativeProcess>, mut source: DuplexStream) -> Result<()> {
    let mut buffer = vec![0u8; MAX_STDIN_WRITE];
    loop {
        let count = source
            .read(&mut buffer)
            .await
            .map_err(|_| NativeOwnerError::IoUnavailable)?;
        if count == 0 {
            return process.close_stdin().await;
        }
        let result = process.write_stdin(&buffer[..count]).await;
        buffer.fill(0);
        result?;
    }
}
impl OwnedProcessTree for NativeJobTree {
    type Output = DuplexStream;
    type Input = DuplexStream;
    type Diagnostic = DuplexStream;
    fn generation(&self) -> &str {
        &self.process.generation
    }
    fn take_stdio(&mut self) -> super::Result<(Self::Output, Self::Input, Self::Diagnostic)> {
        if self.stdio_taken {
            return Err(Failure::Transport);
        }
        self.stdio_taken = true;
        let (output, out_pump) = tokio::io::duplex(BRIDGE_BUFFER);
        let (input, in_pump) = tokio::io::duplex(BRIDGE_BUFFER);
        let (diagnostic, diag_pump) = tokio::io::duplex(BRIDGE_BUFFER);
        self.pumps.push(tokio::spawn(pump_output(
            self.process.clone(),
            out_pump,
            false,
        )));
        self.pumps
            .push(tokio::spawn(pump_input(self.process.clone(), in_pump)));
        self.pumps.push(tokio::spawn(pump_output(
            self.process.clone(),
            diag_pump,
            true,
        )));
        Ok((output, input, diagnostic))
    }
    fn abort_tree_now(&mut self) {
        self.process.abort_and_confirm_sync();
    }
    async fn confirm_tree_quiescence(&mut self) -> super::Result<()> {
        // Keep JoinHandles in self across await, including cancellation.
        let mut pumps_ok = true;
        while let Some(pump) = self.pumps.last_mut() {
            if !matches!(pump.await, Ok(Ok(()))) {
                pumps_ok = false;
            }
            self.pumps.pop();
        }
        if CLEANUP_FENCED.load(Ordering::Acquire)
            || !self.process.quiescent.load(Ordering::Acquire)
            || !matches!(self.process.exit_code(), Ok(Some(_)))
            || !matches!(self.process.active_count(), Ok(0))
            || !pumps_ok
        {
            CLEANUP_FENCED.store(true, Ordering::Release);
            return Err(Failure::CleanupUnconfirmed);
        }
        self.cleanup_confirmed = true;
        Ok(())
    }
}
impl Drop for NativeJobTree {
    fn drop(&mut self) {
        if !self.cleanup_confirmed {
            CLEANUP_FENCED.store(true, Ordering::Release);
            for pump in &self.pumps {
                pump.abort();
            }
            self.process.abort_and_confirm_sync();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_native_consent_and_args() {
        assert!(
            validate_native_consent("550e8400-e29b-41d4-a716-446655440000", &"a".repeat(64))
                .is_ok()
        );
        assert!(validate_native_consent("receipt", "scope").is_err());
        assert!(validate_argv(ACP_ARGS).is_ok());
        assert!(validate_argv(&["acp", "--model", "m"]).is_err());
        assert!(validate_argv(&[]).is_err());
    }
    #[test]
    fn environment_is_sorted_and_does_not_inherit_extra_keys() {
        let entries = vec![
            ("USERPROFILE".to_owned(), OsString::from(r"C:\Users\Test")),
            (
                "APPDATA".to_owned(),
                OsString::from(r"C:\Users\Test\AppData\Roaming"),
            ),
        ];
        let block = environment_block(&entries).unwrap();
        let text = String::from_utf16(&block).unwrap();
        assert!(text.starts_with("APPDATA="));
        assert!(text.contains("USERPROFILE="));
        assert!(!text.contains("OPENAI_API_KEY"));
    }

    #[test]
    fn output_drain_is_never_larger_than_observed_or_remaining_budget() {
        assert_eq!(
            bounded_read_len(0, 0, MAX_STDOUT_BYTES),
            Err(NativeOwnerError::OutputLimit)
        );
        assert_eq!(bounded_read_len(12, 0, MAX_STDOUT_BYTES), Ok(12));
        assert_eq!(
            bounded_read_len(20_000, 0, MAX_STDOUT_BYTES),
            Ok(MAX_OUTPUT_READ)
        );
        assert_eq!(
            bounded_read_len(4, MAX_STDERR_BYTES, MAX_STDERR_BYTES),
            Err(NativeOwnerError::OutputLimit)
        );
    }

    #[test]
    fn primary_thread_resumes_only_after_private_job_assignment_and_verification() {
        #[derive(Default)]
        struct Fake {
            steps: Vec<&'static str>,
            fail: Option<&'static str>,
        }
        impl SuspendedAdmission for Fake {
            fn assign(&mut self) -> Result<()> {
                self.steps.push("assign");
                if self.fail == Some("assign") {
                    Err(NativeOwnerError::ProcessUnavailable)
                } else {
                    Ok(())
                }
            }
            fn verify_membership(&mut self) -> Result<()> {
                self.steps.push("verify");
                if self.fail == Some("verify") {
                    Err(NativeOwnerError::ProcessUnavailable)
                } else {
                    Ok(())
                }
            }
            fn resume(&mut self) -> Result<()> {
                self.steps.push("resume");
                Ok(())
            }
        }
        let mut allowed = Fake::default();
        assert!(admit_before_resume(&mut allowed).is_ok());
        assert_eq!(allowed.steps, vec!["assign", "verify", "resume"]);
        let mut unassigned = Fake {
            fail: Some("assign"),
            ..Default::default()
        };
        assert!(admit_before_resume(&mut unassigned).is_err());
        assert_eq!(unassigned.steps, vec!["assign"]);
        let mut unverified = Fake {
            fail: Some("verify"),
            ..Default::default()
        };
        assert!(admit_before_resume(&mut unverified).is_err());
        assert_eq!(unverified.steps, vec!["assign", "verify"]);
    }

    #[test]
    fn job_flags_kill_on_close_and_never_allow_breakaway() {
        let flags = private_job_limit_flags();
        assert!(valid_non_breakaway_job_flags(flags));
        assert!(!valid_non_breakaway_job_flags(
            flags | JOB_OBJECT_LIMIT_BREAKAWAY_OK
        ));
        assert!(!valid_non_breakaway_job_flags(
            flags | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK
        ));
    }

    #[test]
    fn untrusted_or_network_paths_are_rejected() {
        assert!(local_drive_path(Path::new(r"C:\Projects\Exact")));
        assert!(!local_drive_path(Path::new(r"\\server\share")));
        assert!(!local_drive_path(Path::new("relative")));
        assert!(!local_drive_path(Path::new("C:\\bad;injected")));
    }
}
