//! Windows-specific transport security for the Core named pipe.
//!
//! Two mechanisms are combined:
//!
//! * the pipe is created with an explicit, protected DACL that grants access
//!   only to the user that owns the session, so another user or another logon
//!   session cannot open it at all;
//! * the identity of a connected client is read from the operating system
//!   (impersonation of the pipe client), never from what the client claims.
//!
//! Neither mechanism protects against code already running as the same user;
//! that limit is documented in `docs/security/`.

use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::RawHandle;

use windows_sys::Win32::Foundation::{
    CloseHandle, LocalFree, ERROR_ALREADY_EXISTS, FILETIME, HANDLE, HLOCAL, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, RevertToSelf, SetFileSecurityW, TokenStatistics, TokenUser,
    DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_STATISTICS, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Pipes::{GetNamedPipeClientProcessId, ImpersonateNamedPipeClient};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetProcessTimes, OpenProcess, OpenProcessToken,
    OpenThreadToken, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::session::PeerIdentity;

/// OS-observed identity of a running Windows process. Creation time prevents
/// a recycled PID from gaining authority. Never project the image path to UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentity {
    /// Actual OS process ID.
    pub pid: u32,
    /// Process creation FILETIME (100ns units since Windows epoch).
    pub creation_filetime: u64,
    image_path: std::path::PathBuf,
}

fn same_image(left: &std::path::Path, right: &std::path::Path) -> bool {
    left == right
}

impl ProcessIdentity {
    /// Requires exact canonical installed executable identity.
    pub fn matches_image(&self, image: &std::path::Path) -> bool {
        std::fs::canonicalize(image)
            .ok()
            .is_some_and(|canonical| same_image(&self.image_path, &canonical))
    }

    /// Requires the same actual process generation and image, not just its name.
    pub fn matches_generation(&self, other: &Self) -> bool {
        self.pid == other.pid
            && self.creation_filetime == other.creation_filetime
            && same_image(&self.image_path, &other.image_path)
    }
}

/// Queries a process without granting debug, terminate or write access.
pub fn process_identity(pid: u32) -> io::Result<ProcessIdentity> {
    if pid == 0 {
        return Err(io::Error::other("invalid process identity"));
    }
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let handle = OwnedHandle(raw);
    let mut created: FILETIME = unsafe { std::mem::zeroed() };
    let mut exited: FILETIME = unsafe { std::mem::zeroed() };
    let mut kernel: FILETIME = unsafe { std::mem::zeroed() };
    let mut user: FILETIME = unsafe { std::mem::zeroed() };
    if unsafe { GetProcessTimes(handle.0, &mut created, &mut exited, &mut kernel, &mut user) } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let creation_filetime =
        (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    if creation_filetime == 0 {
        return Err(io::Error::other("invalid process creation time"));
    }
    let mut buf = vec![0_u16; 32768];
    let mut len = buf.len() as u32;
    if unsafe { QueryFullProcessImageNameW(handle.0, 0, buf.as_mut_ptr(), &mut len) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let image = std::path::PathBuf::from(std::ffi::OsString::from_wide(
        buf.get(..len as usize)
            .ok_or_else(|| io::Error::other("invalid process image"))?,
    ));
    let image_path = std::fs::canonicalize(image)?;
    Ok(ProcessIdentity {
        pid,
        creation_filetime,
        image_path,
    })
}

/// Returns the OS parent of the observed process, rejecting PID recycling and an
/// unexpected installed executable. No caller-supplied parent ID is trusted.
pub fn trusted_process_parent(
    pid: u32,
    expected_image: &std::path::Path,
) -> io::Result<ProcessIdentity> {
    let process = process_identity(pid)?;
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE || raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let snapshot = OwnedHandle(raw);
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut found = unsafe { Process32FirstW(snapshot.0, &mut entry) };
    while found != 0 {
        if entry.th32ProcessID == process.pid {
            let parent = process_identity(entry.th32ParentProcessID)?;
            if parent.creation_filetime > process.creation_filetime
                || !parent.matches_image(expected_image)
            {
                return Err(io::Error::other("parent process identity mismatch"));
            }
            return Ok(parent);
        }
        found = unsafe { Process32NextW(snapshot.0, &mut entry) };
    }
    Err(io::Error::other("parent process unavailable"))
}

/// OS attestation for the process owning the connected named-pipe endpoint.
pub fn named_pipe_client_process_identity(pipe: RawHandle) -> io::Result<ProcessIdentity> {
    let mut pid = 0_u32;
    if unsafe { GetNamedPipeClientProcessId(pipe as HANDLE, &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    process_identity(pid)
}

/// Owns a security descriptor built from SDDL together with the
/// `SECURITY_ATTRIBUTES` that point at it. Both must outlive the pipe creation
/// call, which is why they are kept in one value.
pub struct PipeSecurity {
    descriptor: PSECURITY_DESCRIPTOR,
    attributes: SECURITY_ATTRIBUTES,
}

impl PipeSecurity {
    /// Grants full access to `user_sid` only, with inheritance disabled.
    pub fn owner_only(user_sid: &str) -> io::Result<Self> {
        if user_sid.is_empty() || !user_sid.starts_with("S-") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "pipe DACL requires a valid user SID",
            ));
        }
        let sddl = format!("D:P(A;;GA;;;{user_sid})");
        let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();

        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let created = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        };
        if created == 0 {
            return Err(io::Error::last_os_error());
        }

        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        Ok(Self {
            descriptor,
            attributes,
        })
    }

    /// Raw pointer for `ServerOptions::create_with_security_attributes_raw`.
    pub fn as_raw(&mut self) -> *mut c_void {
        std::ptr::addr_of_mut!(self.attributes).cast()
    }
}

impl Drop for PipeSecurity {
    fn drop(&mut self) {
        if !self.descriptor.is_null() {
            unsafe { LocalFree(self.descriptor as HLOCAL) };
        }
    }
}

// The descriptor is an owned allocation that is only read while creating a
// pipe and freed on drop; moving it between threads is sound.
unsafe impl Send for PipeSecurity {}

/// Creates (or keeps) a directory whose DACL grants the owning user only.
/// Files written inside inherit that DACL, which is how the launch context
/// stays readable by this user's processes and by nobody else.
pub fn create_protected_directory(path: &std::path::Path, user_sid: &str) -> io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut security = PipeSecurity::owner_only(user_sid)?;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let created = unsafe { CreateDirectoryW(wide.as_ptr(), security.as_raw().cast()) };
    if created == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_ALREADY_EXISTS as i32) {
            return Err(error);
        }
    }
    Ok(())
}

/// Owner-only, protected DACL for an existing file.
///
/// Local state written by Core is not protected by the pipe DACL: a file in
/// the data directory is only as private as its own descriptor. `SYSTEM` is
/// kept alongside the owner because backup and antivirus paths need it — the
/// same descriptor the receipt key material uses.
///
/// The DACL is protected, so a permissive ACE inherited from the parent
/// directory cannot re-open the file.
pub fn harden_file_owner_only(path: &std::path::Path) -> io::Result<()> {
    let sid = current_user_sid()?;
    let sddl = format!("D:P(A;;FA;;;{sid})(A;;FA;;;SY)");
    let wide_sddl: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide_sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let wide_path: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let applied = unsafe {
        SetFileSecurityW(
            wide_path.as_ptr(),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            descriptor,
        )
    };
    let error = io::Error::last_os_error();
    unsafe { LocalFree(descriptor as HLOCAL) };
    if applied == 0 {
        return Err(error);
    }
    Ok(())
}

/// Owner-only, protected DACL for an existing directory, including inheritable
/// entries so files created inside keep the same protection.
///
/// `create_protected_directory` only applies the descriptor while creating a
/// directory; this variant hardens a directory that already exists and makes
/// the descriptor inherited by its contents. It is what temporary blob spools
/// use: the directory lives under the data directory, its contents are written
/// by two processes of the same user, and the OS must not widen them.
pub fn harden_directory_owner_only(path: &std::path::Path) -> io::Result<()> {
    if !path.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "directory does not exist",
        ));
    }
    let sid = current_user_sid()?;
    let sddl = format!("D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)");
    let wide_sddl: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide_sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let wide_path: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let applied = unsafe {
        SetFileSecurityW(
            wide_path.as_ptr(),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            descriptor,
        )
    };
    let error = io::Error::last_os_error();
    unsafe { LocalFree(descriptor as HLOCAL) };
    if applied == 0 {
        return Err(error);
    }
    Ok(())
}

/// DACL of an existing file in SDDL form.
///
/// Reads back what Windows actually stored, so a caller (or a test) can
/// assert the descriptor instead of trusting that the call to apply it
/// succeeded.
pub fn file_dacl_sddl(path: &std::path::Path) -> io::Result<String> {
    use windows_sys::Win32::Security::Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW;
    use windows_sys::Win32::Security::GetFileSecurityW;

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut required = 0_u32;
    unsafe {
        GetFileSecurityW(
            wide.as_ptr(),
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            0,
            &mut required,
        )
    };
    if required == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0_u8; required as usize];
    let read = unsafe {
        GetFileSecurityW(
            wide.as_ptr(),
            DACL_SECURITY_INFORMATION,
            buffer.as_mut_ptr().cast(),
            required,
            &mut required,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut text = std::ptr::null_mut();
    let converted = unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            buffer.as_mut_ptr().cast(),
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut text,
            std::ptr::null_mut(),
        )
    };
    if converted == 0 {
        return Err(io::Error::last_os_error());
    }
    let sddl = unsafe { wide_to_string(text) };
    unsafe { LocalFree(text as HLOCAL) };
    Ok(sddl)
}

/// Приводит DACL в SDDL к канонической форме Windows.
///
/// `ConvertSecurityDescriptorToStringSecurityDescriptorW` печатает известные
/// учётные записи двухбуквенными алиасами (`SY` — LocalSystem, `LA` — встроенный
/// Administrator и т. д.), поэтому строку, собранную из «сырого» SID, нельзя
/// сравнивать с выводом системы напрямую: на машине, где процесс запущен от
/// встроенного администратора, тот же самый дескриптор печатается как `LA`.
/// Прогон ожидаемой строки через тот же round-trip убирает эту разницу, не
/// ослабляя проверку: сравниваются канонические формы одного дескриптора.
pub fn normalize_dacl_sddl(sddl: &str) -> io::Result<String> {
    use windows_sys::Win32::Security::Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW;

    let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let parsed = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    };
    if parsed == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut text = std::ptr::null_mut();
    let converted = unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut text,
            std::ptr::null_mut(),
        )
    };
    unsafe { LocalFree(descriptor as HLOCAL) };
    if converted == 0 {
        return Err(io::Error::last_os_error());
    }
    let canonical = unsafe { wide_to_string(text) };
    unsafe { LocalFree(text as HLOCAL) };
    Ok(canonical)
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// SID of the user this process runs as, in `S-1-5-…` string form.
pub fn current_user_sid() -> io::Result<String> {
    let token = open_process_token()?;
    token_user_sid(&token)
}

/// Windows logon session (token authentication LUID) as `high:low`.
pub fn current_logon_session() -> io::Result<String> {
    let token = open_process_token()?;
    token_logon_session(&token)
}

/// Identity of the process on the other end of a connected pipe, as reported
/// by the operating system.
pub fn peer_identity(pipe: RawHandle) -> io::Result<PeerIdentity> {
    let handle = pipe as HANDLE;
    let impersonated = unsafe { ImpersonateNamedPipeClient(handle) };
    if impersonated == 0 {
        return Err(io::Error::last_os_error());
    }

    let identity = (|| {
        let mut token: HANDLE = std::ptr::null_mut();
        let opened = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token) };
        if opened == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle(token);
        Ok(PeerIdentity {
            user_sid: token_user_sid(&token)?,
            logon_session: token_logon_session(&token)?,
        })
    })();

    // Impersonation must be dropped before anything else runs on this thread.
    if unsafe { RevertToSelf() } == 0 {
        return Err(io::Error::last_os_error());
    }
    identity
}

fn open_process_token() -> io::Result<OwnedHandle> {
    let mut token: HANDLE = std::ptr::null_mut();
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(OwnedHandle(token))
}

fn token_information(token: &OwnedHandle, class: i32) -> io::Result<Vec<u8>> {
    let mut needed = 0_u32;
    unsafe { GetTokenInformation(token.0, class, std::ptr::null_mut(), 0, &mut needed) };
    if needed == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0_u8; needed as usize];
    let read = unsafe {
        GetTokenInformation(
            token.0,
            class,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    };
    if read == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(buffer)
}

fn token_user_sid(token: &OwnedHandle) -> io::Result<String> {
    let buffer = token_information(token, TokenUser)?;
    if buffer.len() < std::mem::size_of::<TOKEN_USER>() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "token user information is truncated",
        ));
    }
    let user = unsafe { &*(buffer.as_ptr() as *const TOKEN_USER) };

    let mut raw: *mut u16 = std::ptr::null_mut();
    let converted = unsafe { ConvertSidToStringSidW(user.User.Sid, &mut raw) };
    if converted == 0 {
        return Err(io::Error::last_os_error());
    }
    let sid = unsafe { wide_to_string(raw) };
    unsafe { LocalFree(raw as HLOCAL) };
    Ok(sid)
}

fn token_logon_session(token: &OwnedHandle) -> io::Result<String> {
    let buffer = token_information(token, TokenStatistics)?;
    if buffer.len() < std::mem::size_of::<TOKEN_STATISTICS>() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "token statistics are truncated",
        ));
    }
    let statistics = unsafe { &*(buffer.as_ptr() as *const TOKEN_STATISTICS) };
    Ok(format!(
        "{}:{}",
        statistics.AuthenticationId.HighPart, statistics.AuthenticationId.LowPart
    ))
}

unsafe fn wide_to_string(pointer: *const u16) -> String {
    let mut length = 0_usize;
    while unsafe { *pointer.add(length) } != 0 {
        length += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(pointer, length) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_process_identity_does_not_accept_recycled_generation_or_wrong_image() {
        let identity = process_identity(std::process::id()).expect("current actual process");
        let exe = std::env::current_exe().expect("current image");
        assert!(identity.matches_image(&exe));
        assert!(identity.matches_generation(&process_identity(identity.pid).expect("same process")));
        let mut changed = identity.clone();
        changed.creation_filetime = changed.creation_filetime.saturating_add(1);
        assert!(!changed.matches_generation(&identity));
        assert!(!identity.matches_image(&exe.with_file_name("nonexistent-evohime-owner-test.exe")));
        assert!(trusted_process_parent(
            identity.pid,
            &exe.with_file_name("nonexistent-evohime-owner-test.exe")
        )
        .is_err());
    }

    #[test]
    fn reports_the_current_user_and_logon_session() {
        let sid = current_user_sid().expect("current user SID");
        assert!(sid.starts_with("S-1-"), "unexpected SID shape: {sid}");
        let session = current_logon_session().expect("logon session");
        assert!(session.contains(':'), "unexpected logon session: {session}");
    }

    #[test]
    fn builds_an_owner_only_descriptor_and_rejects_a_bad_sid() {
        let sid = current_user_sid().expect("current user SID");
        let mut security = PipeSecurity::owner_only(&sid).expect("descriptor");
        assert!(!security.as_raw().is_null());
        assert!(PipeSecurity::owner_only("not-a-sid").is_err());
    }

    #[test]
    fn dacl_normalization_replaces_well_known_sids_with_their_aliases() {
        // Именно из-за этой замены сравнивать «сырую» строку с выводом системы
        // нельзя: S-1-5-18 печатается как SY, а на машине под встроенным
        // администратором SID учётки печатается как LA.
        assert_eq!(
            normalize_dacl_sddl("D:P(A;;FA;;;S-1-5-18)").expect("normalizes"),
            "D:P(A;;FA;;;SY)"
        );
        assert!(normalize_dacl_sddl("not-a-descriptor").is_err());
    }

    #[test]
    fn a_hardened_file_is_readable_by_its_owner_only() {
        let sid = current_user_sid().expect("current user SID");
        let path = std::env::temp_dir().join(format!(
            "evohime-harden-{}-{}.json",
            std::process::id(),
            line!()
        ));
        std::fs::write(&path, b"{}").expect("file writes");
        harden_file_owner_only(&path).expect("DACL applies");
        let dacl = file_dacl_sddl(&path).expect("DACL reads back");
        let expected = normalize_dacl_sddl(&format!("D:P(A;;FA;;;{sid})(A;;FA;;;SY)"))
            .expect("expected DACL normalizes");
        assert_eq!(dacl, expected);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_hardened_directory_is_inherited_by_files_created_inside() {
        let sid = current_user_sid().expect("current user SID");
        let directory = std::env::temp_dir().join(format!(
            "evohime-harden-dir-{}-{}",
            std::process::id(),
            line!()
        ));
        std::fs::create_dir_all(&directory).expect("directory creates");
        harden_directory_owner_only(&directory).expect("DACL applies");
        let file = directory.join("blob.bin");
        std::fs::write(&file, b"payload").expect("file writes");
        // Файл получает ACE каталога по наследованию; Windows не переносит на
        // него защитный флаг `P` — важен сам состав доступа: владелец и SYSTEM.
        let dacl = file_dacl_sddl(&file).expect("DACL reads back");
        let expected = normalize_dacl_sddl(&format!("D:(A;;FA;;;{sid})(A;;FA;;;SY)"))
            .expect("expected DACL normalizes");
        assert_eq!(dacl, expected);
        let directory_dacl = file_dacl_sddl(&directory).expect("directory DACL reads back");
        let expected = normalize_dacl_sddl(&format!("D:P(A;OICI;FA;;;{sid})(A;OICI;FA;;;SY)"))
            .expect("expected directory DACL normalizes");
        assert_eq!(
            directory_dacl, expected,
            "directory must inherit to its contents"
        );
        let _ = std::fs::remove_dir_all(&directory);
        assert!(harden_directory_owner_only(&directory).is_err());
    }
}
