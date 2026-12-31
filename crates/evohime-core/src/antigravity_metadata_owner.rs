//! Windows-only, one-process owner for bounded read-only CLI metadata commands.
//! A Job Object limits process lifetime, not filesystem/network permissions.
//! Never reuse this owner as a native agent executor.

use super::{
    native_mapping_digest, parse_models, parse_version, supported_native_cli_version,
    AntigravityProbeStatus, Error, NativePreflightEvidence, Result, VERIFIED_BASE_MODEL,
    VERIFIED_THOUGHT,
};
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::time::{sleep, Instant};
use windows_sys::Win32::{
    Foundation::{
        GetLastError, SetHandleInformation, ERROR_BROKEN_PIPE, ERROR_INSUFFICIENT_BUFFER,
        GENERIC_READ, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    Storage::FileSystem::{
        CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    },
    System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
        JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
        QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    },
    System::Pipes::{CreatePipe, PeekNamedPipe},
    System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
        InitializeProcThreadAttributeList, ResumeThread, TerminateProcess,
        UpdateProcThreadAttribute, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED,
        CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION,
        PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    },
};

const MAX_BYTES: usize = 64 * 1024;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(3);
const POLL_DELAY: Duration = Duration::from_millis(25);
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
static PROBE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static CLEANUP_FENCED: AtomicBool = AtomicBool::new(false);

fn local_drive_path(path: &Path) -> bool {
    path.is_absolute()
        && matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        )
        && path.to_str().is_some_and(|text| {
            text.len() <= 2048
                && !text.contains(';')
                && !text.contains('"')
                && !text.chars().any(char::is_control)
        })
}

fn environment_path(name: &str) -> Result<PathBuf> {
    let path = PathBuf::from(std::env::var_os(name).ok_or(Error::WorkspaceUnavailable)?);
    if !local_drive_path(&path) || !path.is_dir() {
        return Err(Error::WorkspaceUnavailable);
    }
    Ok(path)
}

fn plain_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| {
        metadata.is_file() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    })
}

fn plain_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| {
        metadata.is_dir() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    })
}

struct InstalledBinary {
    path: PathBuf,
    _guard: std::fs::File,
    _ancestors: Vec<OwnedHandle>,
}

fn discover() -> Result<InstalledBinary> {
    let local = environment_path("LOCALAPPDATA")?;
    let package = local.join("agy");
    let bin = package.join("bin");
    let executable = bin.join("agy.exe");
    if !executable.exists() {
        return Err(Error::NotInstalled);
    }
    if !plain_dir(&package) || !plain_dir(&bin) || !plain_file(&executable) {
        return Err(Error::InvalidExecutable);
    }
    // Reject reparse points along the original installed name before resolving
    // it and keep the ancestor directories pinned through metadata capture.
    let ancestors = pin_ancestor_names(&executable)?;
    let path = std::fs::canonicalize(&executable).map_err(|_| Error::InvalidExecutable)?;
    if !local_drive_path(&path) || !plain_file(&path) {
        return Err(Error::InvalidExecutable);
    }
    // Keep a read-sharing-only handle to the exact executable through both
    // calls. Deny write/delete opens and reject reparse points.
    let guard = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0x0000_0001) // FILE_SHARE_READ
        .custom_flags(0x0020_0000) // FILE_FLAG_OPEN_REPARSE_POINT
        .open(&path)
        .map_err(|_| Error::InvalidExecutable)?;
    let metadata = guard.metadata().map_err(|_| Error::InvalidExecutable)?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(Error::InvalidExecutable);
    }
    Ok(InstalledBinary {
        path,
        _guard: guard,
        _ancestors: ancestors,
    })
}

// Pin exact canonical local directory names against rename/reparse changes.
fn handle_identity(handle: HANDLE, directory: bool) -> Result<(u32, u64)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: this is an owned live file/directory handle with valid output.
    if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0
        || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != directory
    {
        return Err(Error::InvalidExecutable);
    }
    let identity = (
        info.dwVolumeSerialNumber,
        ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
    );
    if identity.0 == 0 || identity.1 == 0 {
        return Err(Error::InvalidExecutable);
    }
    Ok(identity)
}

fn pin_directory(path: &Path) -> Result<OwnedHandle> {
    if !local_drive_path(path) || !plain_dir(path) {
        return Err(Error::WorkspaceUnavailable);
    }
    let wide = wide_null(path.as_os_str())?;
    // SAFETY: exact directory name; EDIT/DELETE sharing denied while probing.
    let handle = own_handle(unsafe {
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
    handle_identity(handle.as_raw_handle(), true)?;
    Ok(handle)
}

fn pin_ancestor_names(path: &Path) -> Result<Vec<OwnedHandle>> {
    let mut dirs = Vec::new();
    let mut at = path.parent();
    while let Some(dir) = at {
        if dir.parent().is_none() {
            break;
        }
        if dirs.len() >= 64 {
            return Err(Error::WorkspaceUnavailable);
        }
        dirs.push(pin_directory(dir)?);
        at = dir.parent();
    }
    Ok(dirs)
}

fn executable_hash(guard: &std::fs::File) -> Result<String> {
    use sha2::{Digest, Sha256};
    const MAX_BYTES: u64 = 512 * 1024 * 1024;
    let mut reader = guard.try_clone().map_err(|_| Error::InvalidExecutable)?;
    let length = reader
        .metadata()
        .map_err(|_| Error::InvalidExecutable)?
        .len();
    if length == 0 || length > MAX_BYTES {
        return Err(Error::InvalidExecutable);
    }
    let mut total = 0_u64;
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buffer)
            .map_err(|_| Error::InvalidExecutable)?;
        if n == 0 {
            break;
        }
        total = total.checked_add(n as u64).ok_or(Error::OutputLimit)?;
        if total > MAX_BYTES {
            return Err(Error::OutputLimit);
        }
        hash.update(&buffer[..n]);
    }
    if total != length {
        return Err(Error::InvalidExecutable);
    }
    Ok(hex::encode(hash.finalize()))
}

struct PinnedPreflight {
    binary: InstalledBinary,
    executable_hash: String,
    executable_identity: (u32, u64),
    canonical_cwd: PathBuf,
    cwd_identity: (u32, u64),
    _cwd_guard: OwnedHandle,
    _cwd_ancestors: Vec<OwnedHandle>,
}

fn pin_preflight(canonical_cwd: PathBuf) -> Result<PinnedPreflight> {
    if !local_drive_path(&canonical_cwd) {
        return Err(Error::WorkspaceUnavailable);
    }
    let ancestors = pin_ancestor_names(&canonical_cwd)?;
    let cwd_guard = pin_directory(&canonical_cwd)?;
    if std::fs::canonicalize(&canonical_cwd).map_err(|_| Error::WorkspaceUnavailable)?
        != canonical_cwd
    {
        return Err(Error::WorkspaceUnavailable);
    }
    let cwd_identity = handle_identity(cwd_guard.as_raw_handle(), true)?;
    let binary = discover()?;
    let executable_identity = handle_identity(binary._guard.as_raw_handle(), false)?;
    let executable_hash = executable_hash(&binary._guard)?;
    Ok(PinnedPreflight {
        binary,
        executable_hash,
        executable_identity,
        canonical_cwd,
        cwd_identity,
        _cwd_guard: cwd_guard,
        _cwd_ancestors: ancestors,
    })
}

// Same explicit metadata commands as the catalog inspector, with the exact
// pinned exe and cwd identity. Never starts ACP or supplies the project path to
// the executable before a one-use ambient native authority confirmation.
pub(super) async fn native_preflight(
    canonical_cwd: &str,
    flat: &str,
    effort: Option<&str>,
) -> Result<NativePreflightEvidence> {
    let _lock = PROBE_LOCK.try_lock().map_err(|_| Error::Busy)?;
    if CLEANUP_FENCED.load(Ordering::Acquire) {
        return Err(Error::CleanupUnconfirmed);
    }
    let cwd = PathBuf::from(canonical_cwd);
    let pinned = tokio::time::timeout(
        COMMAND_TIMEOUT,
        tokio::task::spawn_blocking(move || pin_preflight(cwd)),
    )
    .await
    .map_err(|_| Error::Timeout)?
    .map_err(|_| Error::ProcessUnavailable)??;
    let neutral = NeutralWorkspace::create()?;
    let version =
        metadata_command(&pinned.binary.path, &neutral.0, MetadataCommand::Version).await?;
    let version = parse_version(&version)?;
    if !supported_native_cli_version(&version) {
        return Err(Error::InvalidVersion);
    }
    let models = metadata_command(&pinned.binary.path, &neutral.0, MetadataCommand::Models).await?;
    let models = parse_models(&models)?;
    if !models.iter().any(|m| m.id == flat) {
        return Err(Error::InvalidCatalog);
    }
    let catalog_bytes =
        serde_json::to_vec(&(&Some(&version), &models)).map_err(|_| Error::InvalidCatalog)?;
    let catalog_digest = crate::sha256_hex(&catalog_bytes);
    let mapping_digest =
        native_mapping_digest(&version, &pinned.executable_hash, &catalog_digest, effort)?;
    let executable_path = pinned
        .binary
        .path
        .to_str()
        .ok_or(Error::InvalidExecutable)?
        .to_owned();
    let canonical_cwd = pinned
        .canonical_cwd
        .to_str()
        .ok_or(Error::WorkspaceUnavailable)?
        .to_owned();
    // Recheck identity with the original live read-sharing guards. Launch
    // separately repeats the hash, fixed install path and handle kind checks.
    if handle_identity(pinned.binary._guard.as_raw_handle(), false)? != pinned.executable_identity
        || handle_identity(pinned._cwd_guard.as_raw_handle(), true)? != pinned.cwd_identity
    {
        return Err(Error::InvalidExecutable);
    }
    Ok(NativePreflightEvidence {
        cli_version: version,
        executable_path,
        executable_sha256: pinned.executable_hash,
        executable_volume: pinned.executable_identity.0,
        executable_index: pinned.executable_identity.1,
        canonical_cwd,
        cwd_volume: pinned.cwd_identity.0,
        cwd_index: pinned.cwd_identity.1,
        flat_model: flat.to_owned(),
        base_model: VERIFIED_BASE_MODEL.to_owned(),
        thought_level: VERIFIED_THOUGHT.to_owned(),
        mapping_digest,
    })
}

struct NeutralWorkspace(PathBuf);

impl NeutralWorkspace {
    fn create() -> Result<Self> {
        let parent = environment_path("LOCALAPPDATA")?.join("Temp");
        if !plain_dir(&parent) {
            return Err(Error::WorkspaceUnavailable);
        }
        let path = parent.join(format!("eva-agy-metadata-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path).map_err(|_| Error::WorkspaceUnavailable)?;
        Ok(Self(path))
    }
}

impl Drop for NeutralWorkspace {
    fn drop(&mut self) {
        // Never recursively delete an external process's output.
        let _ = std::fs::remove_dir(&self.0);
    }
}

#[derive(Clone, Copy)]
enum MetadataCommand {
    Version,
    Models,
    LoginStatus,
}

impl MetadataCommand {
    fn argument(self) -> &'static str {
        match self {
            Self::Version => "--version",
            Self::Models => "models",
            Self::LoginStatus => "login --status",
        }
    }
}

fn metadata_environment(bin: &Path, workspace: &Path) -> Result<Vec<(&'static str, OsString)>> {
    let root = environment_path("SystemRoot")?;
    let profile = environment_path("USERPROFILE")?;
    let local = environment_path("LOCALAPPDATA")?;
    let roaming = environment_path("APPDATA")?;
    let path = std::env::join_paths([root.join("System32"), root.clone(), bin.to_path_buf()])
        .map_err(|_| Error::WorkspaceUnavailable)?;
    // No inherited environment at all. Only explicit OS/profile paths and
    // private scratch temp paths. Never forward provider/bridge credentials.
    Ok(vec![
        ("APPDATA", roaming.into_os_string()),
        ("LOCALAPPDATA", local.into_os_string()),
        ("PATH", path),
        ("SystemRoot", root.clone().into_os_string()),
        ("TEMP", workspace.as_os_str().to_owned()),
        ("TMP", workspace.as_os_str().to_owned()),
        ("USERPROFILE", profile.into_os_string()),
        ("WINDIR", root.into_os_string()),
    ])
}

fn wide_null(value: &OsStr) -> Result<Vec<u16>> {
    let mut wide: Vec<u16> = value.encode_wide().collect();
    if wide.is_empty() || wide.contains(&0) {
        return Err(Error::InvalidExecutable);
    }
    wide.push(0);
    Ok(wide)
}

fn environment_block(entries: &[(&str, OsString)]) -> Result<Vec<u16>> {
    // The supplied allowlist is fixed, sorted case-insensitively as required
    // by CreateProcessW, and contains only validated absolute path values.
    let mut block = Vec::new();
    for (name, value) in entries {
        let item = OsString::from(format!("{name}="));
        block.extend(item.encode_wide());
        block.extend(wide_null(value)?);
    }
    block.push(0);
    Ok(block)
}

fn command_line(binary: &Path, operation: MetadataCommand) -> Result<Vec<u16>> {
    if !local_drive_path(binary) || binary.file_name() != Some(OsStr::new("agy.exe")) {
        return Err(Error::InvalidExecutable);
    }
    let mut command = OsString::from("\"");
    command.push(binary.as_os_str());
    command.push("\" ");
    command.push(operation.argument());
    wide_null(&command)
}

fn own_handle(raw: HANDLE) -> Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(Error::ProcessUnavailable);
    }
    // SAFETY: caller supplies a freshly returned owned handle, never borrowed.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn mark_inheritable(handle: &OwnedHandle) -> Result<()> {
    // SAFETY: handle is live and exclusively owned.
    if unsafe {
        SetHandleInformation(
            handle.as_raw_handle(),
            HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
        )
    } == 0
    {
        return Err(Error::ProcessUnavailable);
    }
    Ok(())
}

fn pipe() -> Result<(std::fs::File, OwnedHandle)> {
    let mut reader = ptr::null_mut();
    let mut writer = ptr::null_mut();
    // SAFETY: valid output pointers. Null security attributes produce
    // non-inheritable handles; only the child write end is later marked.
    if unsafe { CreatePipe(&mut reader, &mut writer, ptr::null(), 0) } == 0 {
        return Err(Error::ProcessUnavailable);
    }
    let reader = own_handle(reader);
    let writer = own_handle(writer);
    let (reader, writer) = (reader?, writer?);
    mark_inheritable(&writer)?;
    Ok((std::fs::File::from(reader), writer))
}

fn null_input() -> Result<OwnedHandle> {
    let name = wide_null(OsStr::new("NUL"))?;
    // SAFETY: NUL is a fixed Windows device name; no caller path, no secret.
    let raw = unsafe {
        CreateFileW(
            name.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            ptr::null_mut(),
        )
    };
    let handle = own_handle(raw)?;
    mark_inheritable(&handle)?;
    Ok(handle)
}

/// The opaque Win32 list is kept in aligned storage until CreateProcessW
/// returns. Only its three stdio handles may be inherited by this child.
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
            return Err(Error::ProcessUnavailable);
        }
        let words = bytes.div_ceil(size_of::<usize>());
        let mut storage = vec![0usize; words];
        // SAFETY: storage is aligned, sized from the API, and remains owned
        // for the entire opaque attribute-list lifetime.
        if unsafe {
            InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), 1, 0, &mut bytes)
        } == 0
        {
            return Err(Error::ProcessUnavailable);
        }
        let mut attributes = Self {
            storage,
            handles: Box::new(handles),
        };
        let values = attributes.handles.as_mut_ptr().cast();
        // SAFETY: the initialized list and exact three-handle array remain
        // live through CreateProcessW and list deletion. No unrelated handle.
        if unsafe {
            UpdateProcThreadAttribute(
                attributes.as_mut_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                values,
                size_of::<[HANDLE; 3]>(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(Error::ProcessUnavailable);
        }
        Ok(attributes)
    }

    fn as_mut_ptr(&mut self) -> *mut std::ffi::c_void {
        self.storage.as_mut_ptr().cast()
    }
}

impl Drop for HandleAttributes {
    fn drop(&mut self) {
        // SAFETY: this wrapper is created only after successful initialization.
        unsafe { DeleteProcThreadAttributeList(self.as_mut_ptr()) };
    }
}

struct OwnedMetadataProcess {
    process: OwnedHandle,
    thread: OwnedHandle,
    stdout: Option<std::fs::File>,
    stderr: Option<std::fs::File>,
    job: OwnedHandle,
    assigned: bool,
    quiescent: bool,
}

impl OwnedMetadataProcess {
    fn new(binary: &Path, workspace: &Path, operation: MetadataCommand) -> Result<Self> {
        // SAFETY: null name/security attributes create our own, non-inheritable
        // unnamed job handle. A null result is never wrapped in OwnedHandle.
        let raw_job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        let job = own_handle(raw_job)?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        // SAFETY: initialized structure and exact owned job handle.
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&mut limits as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } == 0
        {
            return Err(Error::ProcessUnavailable);
        }
        let bin = binary.parent().ok_or(Error::InvalidExecutable)?;
        let application = wide_null(binary.as_os_str())?;
        let mut command = command_line(binary, operation)?;
        let cwd = wide_null(workspace.as_os_str())?;
        let mut environment = environment_block(&metadata_environment(bin, workspace)?)?;
        let (stdout, stdout_writer) = pipe()?;
        let (stderr, stderr_writer) = pipe()?;
        let stdin = null_input()?;
        let child_handles = [
            stdin.as_raw_handle(),
            stdout_writer.as_raw_handle(),
            stderr_writer.as_raw_handle(),
        ];
        let mut attributes = HandleAttributes::new(child_handles)?;
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = child_handles[0];
        startup.StartupInfo.hStdOutput = child_handles[1];
        startup.StartupInfo.hStdError = child_handles[2];
        startup.lpAttributeList = attributes.as_mut_ptr().cast();
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: all buffers are NUL-terminated UTF-16, writable command
        // line and explicit double-NUL environment are live, and exact
        // STARTUPINFOEXW attribute list restricts inheritable handles to three.
        // No shell; lpApplicationName is the verified absolute agy.exe.
        let created = unsafe {
            CreateProcessW(
                application.as_ptr(),
                command.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                1,
                CREATE_SUSPENDED
                    | CREATE_NO_WINDOW
                    | CREATE_UNICODE_ENVIRONMENT
                    | EXTENDED_STARTUPINFO_PRESENT,
                environment.as_mut_ptr().cast(),
                cwd.as_ptr(),
                &startup.StartupInfo,
                &mut process,
            )
        };
        drop(attributes);
        drop(stdin);
        drop(stdout_writer);
        drop(stderr_writer);
        if created == 0 {
            return Err(Error::ProcessUnavailable);
        }
        // A successful CreateProcessW returns both owned handles; defensively
        // fence if the invariant is broken and terminate only our own process.
        let process_handle = match own_handle(process.hProcess) {
            Ok(handle) => handle,
            Err(_) => {
                CLEANUP_FENCED.store(true, Ordering::Release);
                drop(own_handle(process.hThread));
                return Err(Error::CleanupUnconfirmed);
            }
        };
        let thread = match own_handle(process.hThread) {
            Ok(thread) => thread,
            Err(_) => {
                CLEANUP_FENCED.store(true, Ordering::Release);
                // SAFETY: exact process returned by our CreateProcessW call.
                let _ = unsafe { TerminateProcess(process_handle.as_raw_handle(), 1) };
                return Err(Error::CleanupUnconfirmed);
            }
        };
        Ok(Self {
            process: process_handle,
            thread,
            stdout: Some(stdout),
            stderr: Some(stderr),
            job,
            assigned: false,
            quiescent: false,
        })
    }

    fn exit_code(&self) -> Result<Option<u32>> {
        // SAFETY: the handle identifies only our own process, not a PID.
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut code = 0u32;
                // SAFETY: signaled process and valid output pointer.
                if unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } == 0 {
                    return Err(Error::ProcessUnavailable);
                }
                Ok(Some(code))
            }
            _ => Err(Error::ProcessUnavailable),
        }
    }

    fn kill_suspended(&self) {
        // SAFETY: only the process returned by our own creation, never a PID.
        let _ = unsafe { TerminateProcess(self.process.as_raw_handle(), 1) };
    }

    fn active_count(&self) -> Result<u32> {
        let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: initialized output struct and owned job handle.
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
            return Err(Error::CleanupUnconfirmed);
        }
        Ok(accounting.ActiveProcesses)
    }

    async fn confirm_quiescence(&mut self) -> Result<()> {
        let deadline = Instant::now() + CLEANUP_TIMEOUT;
        loop {
            let exited = self
                .exit_code()
                .map_err(|_| Error::CleanupUnconfirmed)?
                .is_some();
            if exited && self.active_count()? == 0 {
                self.quiescent = true;
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(Error::CleanupUnconfirmed);
            }
            sleep(POLL_DELAY).await;
        }
    }

    async fn terminate(&mut self) -> Result<()> {
        if self.assigned {
            // SAFETY: terminate only the privately owned metadata job. The
            // result alone is not proof; confirm child exit and job accounting.
            let _ = unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
        } else {
            // Assignment failed; the process was never resumed.
            self.kill_suspended();
        }
        self.confirm_quiescence().await
    }
}

// Keep the pure admission sequence independently testable without launching
// a native process or granting synthetic execution authority.
trait SuspendedAdmission {
    fn assign(&mut self) -> Result<()>;
    fn verify_membership(&mut self) -> Result<()>;
    fn resume(&mut self) -> Result<()>;
}

fn admit_before_resume(owner: &mut impl SuspendedAdmission, deadline: Instant) -> Result<()> {
    owner.assign()?;
    owner.verify_membership()?;
    if Instant::now() >= deadline {
        return Err(Error::Timeout);
    }
    owner.resume()
}

impl SuspendedAdmission for OwnedMetadataProcess {
    fn assign(&mut self) -> Result<()> {
        // The primary thread was created suspended. No user code has run.
        // SAFETY: these are our two live owned handles, not external PIDs.
        if unsafe {
            AssignProcessToJobObject(self.job.as_raw_handle(), self.process.as_raw_handle())
        } == 0
        {
            return Err(Error::ProcessUnavailable);
        }
        self.assigned = true;
        Ok(())
    }

    fn verify_membership(&mut self) -> Result<()> {
        let mut in_job = 0;
        // SAFETY: owned process and job handles, and valid output BOOL.
        if unsafe {
            IsProcessInJob(
                self.process.as_raw_handle(),
                self.job.as_raw_handle(),
                &mut in_job,
            )
        } == 0
            || in_job == 0
        {
            return Err(Error::ProcessUnavailable);
        }
        Ok(())
    }

    fn resume(&mut self) -> Result<()> {
        // SAFETY: exact primary thread handle from our CreateProcessW call.
        let previous = unsafe { ResumeThread(self.thread.as_raw_handle()) };
        if previous != 1 {
            return Err(Error::ProcessUnavailable);
        }
        Ok(())
    }
}

impl Drop for OwnedMetadataProcess {
    fn drop(&mut self) {
        if !self.quiescent {
            // On cancellation or unconfirmed cleanup, prevent any next launch
            // in this Core process. KILL_ON_JOB_CLOSE remains a final safeguard.
            CLEANUP_FENCED.store(true, Ordering::Release);
            if self.assigned {
                // SAFETY: this is our job only; its OwnedHandle closes next.
                let _ = unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
            } else {
                self.kill_suspended();
            }
        }
    }
}

// The owner is the sole reader of each anonymous pipe. Never issue a read
// while PeekNamedPipe reports zero bytes. This avoids uncancelable Tokio
// blocking-pool reads on Windows. One small read per stream per poll.
fn peek_available(stream: &impl AsRawHandle) -> Result<Option<usize>> {
    let mut available = 0u32;
    // SAFETY: this is our owned child pipe read end; optional data pointers
    // are null because only the available-byte count is requested.
    let ok = unsafe {
        PeekNamedPipe(
            stream.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            &mut available,
            ptr::null_mut(),
        )
    };
    if ok == 0 {
        // SAFETY: LastError is read immediately on the same thread.
        if unsafe { GetLastError() } == ERROR_BROKEN_PIPE {
            return Ok(None);
        }
        return Err(Error::ProcessUnavailable);
    }
    Ok(Some(available as usize))
}

fn bounded_read_len(available: usize, total: usize) -> Result<usize> {
    if total > MAX_BYTES {
        return Err(Error::OutputLimit);
    }
    Ok(available.min(4096).min(MAX_BYTES + 1 - total))
}

fn poll_stream(
    stream: &mut (impl Read + AsRawHandle),
    total: &mut usize,
    mut output: Option<&mut Vec<u8>>,
) -> Result<bool> {
    let Some(available) = peek_available(stream)? else {
        return Ok(true);
    };
    if available == 0 {
        return Ok(false);
    }
    let count = bounded_read_len(available, *total)?;
    let mut bytes = [0u8; 4096];
    // Exactly the observed available byte count (or a smaller fixed cap).
    // No other reader can consume these bytes before this synchronous read.
    let read = stream
        .read(&mut bytes[..count])
        .map_err(|_| Error::ProcessUnavailable)?;
    if read == 0 {
        return Ok(true);
    }
    *total += read;
    if *total > MAX_BYTES {
        return Err(Error::OutputLimit);
    }
    if let Some(output) = output.as_mut() {
        output.extend_from_slice(&bytes[..read]);
    }
    Ok(false)
}

async fn capture(owned: &mut OwnedMetadataProcess, deadline: Instant) -> Result<Vec<u8>> {
    let mut stdout = owned.stdout.take().ok_or(Error::ProcessUnavailable)?;
    let mut stderr = owned.stderr.take().ok_or(Error::ProcessUnavailable)?;
    admit_before_resume(owned, deadline)?;
    let mut output = Vec::new();
    let mut output_total = 0usize;
    let mut stderr_total = 0usize;
    let mut stdout_closed = false;
    let mut stderr_closed = false;
    let mut exit: Option<u32> = None;
    loop {
        if Instant::now() >= deadline {
            return Err(Error::Timeout);
        }
        if !stdout_closed {
            stdout_closed = poll_stream(&mut stdout, &mut output_total, Some(&mut output))?;
        }
        if !stderr_closed {
            stderr_closed = poll_stream(&mut stderr, &mut stderr_total, None)?;
        }
        if exit.is_none() {
            exit = owned.exit_code()?;
        }
        if let Some(code) = exit {
            if code != 0 {
                return Err(Error::ProcessUnavailable);
            }
            if stdout_closed && stderr_closed && owned.active_count()? == 0 {
                owned.quiescent = true;
                return Ok(output);
            }
        }
        sleep(POLL_DELAY).await;
    }
}

/// Drain status output without retaining or decoding it; only the process exit
/// code is evidence for the documented `login --status` enum.
async fn capture_login_status(owned: &mut OwnedMetadataProcess, deadline: Instant) -> Result<u32> {
    let mut stdout = owned.stdout.take().ok_or(Error::ProcessUnavailable)?;
    let mut stderr = owned.stderr.take().ok_or(Error::ProcessUnavailable)?;
    admit_before_resume(owned, deadline)?;
    let mut stdout_total = 0usize;
    let mut stderr_total = 0usize;
    let mut stdout_closed = false;
    let mut stderr_closed = false;
    let mut exit: Option<u32> = None;
    loop {
        if Instant::now() >= deadline {
            return Err(Error::Timeout);
        }
        if !stdout_closed {
            stdout_closed = poll_stream(&mut stdout, &mut stdout_total, None)?;
        }
        if !stderr_closed {
            stderr_closed = poll_stream(&mut stderr, &mut stderr_total, None)?;
        }
        if exit.is_none() {
            exit = owned.exit_code()?;
        }
        if let Some(code) = exit {
            if stdout_closed && stderr_closed && owned.active_count()? == 0 {
                owned.quiescent = true;
                return Ok(code);
            }
        }
        sleep(POLL_DELAY).await;
    }
}

async fn metadata_command(
    binary: &Path,
    workspace: &Path,
    operation: MetadataCommand,
) -> Result<Vec<u8>> {
    if CLEANUP_FENCED.load(Ordering::Acquire) {
        return Err(Error::CleanupUnconfirmed);
    }
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    let mut owned = OwnedMetadataProcess::new(binary, workspace, operation)?;
    match capture(&mut owned, deadline).await {
        Ok(output) => Ok(output),
        Err(error) => {
            if owned.terminate().await.is_err() {
                CLEANUP_FENCED.store(true, Ordering::Release);
                return Err(Error::CleanupUnconfirmed);
            }
            // If cleanup later proved quiescence, do not claim a sticky fence
            // merely because an earlier observation could not prove it.
            Err(if error == Error::CleanupUnconfirmed {
                Error::ProcessUnavailable
            } else {
                error
            })
        }
    }
}

async fn login_status_command(binary: &Path, workspace: &Path) -> Result<u32> {
    if CLEANUP_FENCED.load(Ordering::Acquire) {
        return Err(Error::CleanupUnconfirmed);
    }
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    let mut owned = OwnedMetadataProcess::new(binary, workspace, MetadataCommand::LoginStatus)?;
    match capture_login_status(&mut owned, deadline).await {
        Ok(code) => Ok(code),
        Err(error) => {
            if owned.terminate().await.is_err() {
                CLEANUP_FENCED.store(true, Ordering::Release);
                return Err(Error::CleanupUnconfirmed);
            }
            Err(if error == Error::CleanupUnconfirmed {
                Error::ProcessUnavailable
            } else {
                error
            })
        }
    }
}

pub(super) async fn probe() -> AntigravityProbeStatus {
    let mut status = AntigravityProbeStatus::default();
    let Ok(_guard) = PROBE_LOCK.try_lock() else {
        status.probe_error = Some(Error::Busy);
        return status;
    };
    if CLEANUP_FENCED.load(Ordering::Acquire) {
        status.probe_error = Some(Error::CleanupUnconfirmed);
        return status;
    }
    let outcome = async {
        let binary = discover()?;
        status.installed = true;
        let workspace = NeutralWorkspace::create()?;
        let version =
            metadata_command(&binary.path, &workspace.0, MetadataCommand::Version).await?;
        let version = parse_version(&version)?;
        status.cli_version = Some(version.clone());
        if crate::antigravity_acp_probe::login_status_command_supported(&version) {
            if let Ok(code) = login_status_command(&binary.path, &workspace.0).await {
                status.login_status =
                    crate::antigravity_acp_probe::login_status_from_exit_code(code);
            }
        }
        let models = metadata_command(&binary.path, &workspace.0, MetadataCommand::Models).await?;
        let models = parse_models(&models)?;
        let bytes = serde_json::to_vec(&(&status.cli_version, &models))
            .map_err(|_| Error::InvalidCatalog)?;
        status.catalog_digest = Some(crate::sha256_hex(&bytes));
        status.models = models;
        Ok(())
    }
    .await;
    status.probe_error = outcome.err();
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_admission_never_resumes_before_assignment_and_membership() {
        #[derive(Default)]
        struct Fake {
            steps: Vec<&'static str>,
            fail: Option<&'static str>,
        }
        impl SuspendedAdmission for Fake {
            fn assign(&mut self) -> Result<()> {
                self.steps.push("assign");
                if self.fail == Some("assign") {
                    Err(Error::ProcessUnavailable)
                } else {
                    Ok(())
                }
            }
            fn verify_membership(&mut self) -> Result<()> {
                self.steps.push("verify");
                if self.fail == Some("verify") {
                    Err(Error::ProcessUnavailable)
                } else {
                    Ok(())
                }
            }
            fn resume(&mut self) -> Result<()> {
                self.steps.push("resume");
                if self.fail == Some("resume") {
                    Err(Error::ProcessUnavailable)
                } else {
                    Ok(())
                }
            }
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut good = Fake::default();
        assert_eq!(admit_before_resume(&mut good, deadline), Ok(()));
        assert_eq!(good.steps, vec!["assign", "verify", "resume"]);
        let mut denied = Fake {
            fail: Some("assign"),
            ..Default::default()
        };
        assert_eq!(
            admit_before_resume(&mut denied, deadline),
            Err(Error::ProcessUnavailable)
        );
        assert_eq!(denied.steps, vec!["assign"]);
        let mut denied = Fake {
            fail: Some("verify"),
            ..Default::default()
        };
        assert_eq!(
            admit_before_resume(&mut denied, deadline),
            Err(Error::ProcessUnavailable)
        );
        assert_eq!(denied.steps, vec!["assign", "verify"]);
        let mut expired = Fake::default();
        assert_eq!(
            admit_before_resume(&mut expired, Instant::now()),
            Err(Error::Timeout)
        );
        assert_eq!(expired.steps, vec!["assign", "verify"]);
    }

    #[test]
    fn only_constant_metadata_arguments_exist() {
        assert_eq!(MetadataCommand::Version.argument(), "--version");
        assert_eq!(MetadataCommand::Models.argument(), "models");
        assert_eq!(MetadataCommand::LoginStatus.argument(), "login --status");
    }

    #[test]
    fn local_path_validation_rejects_unc_relative_and_controls() {
        assert!(local_drive_path(Path::new(r"C:\Users\Test")));
        assert!(!local_drive_path(Path::new(r"\\server\share")));
        assert!(!local_drive_path(Path::new("relative")));
        assert!(!local_drive_path(Path::new("C:\\bad;injected")));
    }

    #[test]
    fn bounded_drain_never_requests_more_than_available_or_cap() {
        assert_eq!(bounded_read_len(0, 0), Ok(0));
        assert_eq!(bounded_read_len(12, 0), Ok(12));
        assert_eq!(bounded_read_len(10_000, 0), Ok(4096));
        assert_eq!(bounded_read_len(10_000, MAX_BYTES), Ok(1));
        assert_eq!(bounded_read_len(1, MAX_BYTES + 1), Err(Error::OutputLimit));
    }
}

// Keep the directory and its named ancestors pinned during private context
// creation and identity capture. Reparse points are rejected by both opens.
pub(super) fn pin_private_directory(path: &Path) -> Result<Vec<OwnedHandle>> {
    let mut guards = pin_ancestor_names(path)?;
    guards.push(pin_directory(path)?);
    Ok(guards)
}
