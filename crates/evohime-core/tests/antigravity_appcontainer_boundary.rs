//! Test-only synthetic AppContainer boundary. This never launches Antigravity
//! and deliberately makes no claim about its runtime, authorization, or network.
#![cfg(windows)]

use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    GetLastError, LocalFree, ERROR_INSUFFICIENT_BUFFER, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    GetNamedSecurityInfoW, SetNamedSecurityInfoW, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile, GetAppContainerFolderPath,
};
use windows_sys::Win32::Security::{
    FreeSid, GetAce, GetSecurityDescriptorControl, GetSecurityDescriptorDacl, GetTokenInformation,
    TokenAppContainerSid, TokenIsAppContainer, TokenUser, ACE_HEADER, ACL,
    DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSID, SECURITY_CAPABILITIES,
    SE_DACL_PROTECTED, SID_AND_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess, GetExitCodeProcess,
    InitializeProcThreadAttributeList, OpenProcessToken, ResumeThread, TerminateProcess,
    UpdateProcThreadAttribute, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    CREATE_UNICODE_ENVIRONMENT, EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, STARTUPINFOEXW,
};
const CHILD_TIMEOUT: Duration = Duration::from_secs(15);
const TEARDOWN_TIMEOUT: Duration = Duration::from_secs(5);
const FILE_ALL_ACCESS: u32 = 0x001F_01FF;
const FILE_TRAVERSE: u32 = 0x0000_0020;

type FixtureResult<T> = Result<T, String>;

fn api_error(api: &str) -> String {
    format!("{api} failed with Win32 error {}", unsafe {
        GetLastError()
    })
}

fn hresult_error(api: &str, hr: i32) -> String {
    format!("{api} failed with HRESULT 0x{:08X}", hr as u32)
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn sid_text(sid: PSID) -> FixtureResult<String> {
    let mut text = ptr::null_mut();
    // SAFETY: `sid` remains live for this call and the returned string is LocalFree-owned.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(api_error("ConvertSidToStringSidW"));
    }
    let result = unsafe {
        let mut len = 0usize;
        while *text.add(len) != 0 {
            len += 1;
        }
        String::from_utf16(std::slice::from_raw_parts(text, len))
            .map_err(|_| "SID text was not valid UTF-16".to_owned())
    };
    // SAFETY: this allocation came from ConvertSidToStringSidW.
    unsafe { LocalFree(text.cast()) };
    result
}

fn token_appcontainer_sid(token: HANDLE) -> FixtureResult<String> {
    #[repr(C)]
    struct AppContainerInfo {
        sid: PSID,
    }
    let mut needed = 0u32;
    // SAFETY: documented size probe for the variable-sized token SID information.
    let first = unsafe {
        GetTokenInformation(token, TokenAppContainerSid, ptr::null_mut(), 0, &mut needed)
    };
    if first != 0 || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
        return Err(api_error(
            "GetTokenInformation(TokenAppContainerSid size probe)",
        ));
    }
    if needed < size_of::<AppContainerInfo>() as u32 || needed > 4096 {
        return Err("TokenAppContainerSid returned an invalid buffer size".into());
    }
    let mut storage = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
    // SAFETY: word-aligned storage is large enough for the returned structure and SID.
    if unsafe {
        GetTokenInformation(
            token,
            TokenAppContainerSid,
            storage.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    } == 0
    {
        return Err(api_error("GetTokenInformation(TokenAppContainerSid)"));
    }
    // SAFETY: successful call filled TOKEN_APPCONTAINER_INFORMATION at the buffer start.
    let info = unsafe { &*storage.as_ptr().cast::<AppContainerInfo>() };
    if info.sid.is_null() {
        return Err("TokenAppContainerSid returned a null SID".into());
    }
    sid_text(info.sid)
}

fn verify_token(token: HANDLE, expected_sid: &str) -> FixtureResult<()> {
    let mut is_container = 0u32;
    let mut returned = 0u32;
    // SAFETY: output buffer matches the DWORD TokenIsAppContainer class.
    if unsafe {
        GetTokenInformation(
            token,
            TokenIsAppContainer,
            (&mut is_container as *mut u32).cast(),
            size_of::<u32>() as u32,
            &mut returned,
        )
    } == 0
    {
        return Err(api_error("GetTokenInformation(TokenIsAppContainer)"));
    }
    if is_container != 1 {
        return Err("child primary token is not an AppContainer token".into());
    }

    if token_appcontainer_sid(token)? != expected_sid {
        return Err("child token SID differs from the unique fixture profile SID".into());
    }
    Ok(())
}

fn parent_user_sid() -> FixtureResult<String> {
    let mut token = ptr::null_mut();
    // SAFETY: query-only current primary token.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(api_error("OpenProcessToken(fixture owner)"));
    }
    let token = unsafe { OwnedHandle::from_raw_handle(token as RawHandle) };
    let mut needed = 0u32;
    // SAFETY: documented variable-sized token query.
    let first = unsafe {
        GetTokenInformation(
            token.as_raw_handle() as _,
            TokenUser,
            ptr::null_mut(),
            0,
            &mut needed,
        )
    };
    if first != 0 || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
        return Err(api_error("GetTokenInformation(TokenUser size probe)"));
    }
    if needed < size_of::<TOKEN_USER>() as u32 || needed > 4096 {
        return Err("TokenUser returned an invalid buffer size".into());
    }
    let mut storage = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
    // SAFETY: aligned and sufficiently large storage for TOKEN_USER and SID.
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle() as _,
            TokenUser,
            storage.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    } == 0
    {
        return Err(api_error("GetTokenInformation(TokenUser)"));
    }
    let user = unsafe { &*storage.as_ptr().cast::<TOKEN_USER>() };
    if user.User.Sid.is_null() {
        return Err("TokenUser returned a null SID".into());
    }
    sid_text(user.User.Sid)
}

struct LocalDescriptor(*mut std::ffi::c_void);

impl Drop for LocalDescriptor {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: both descriptor APIs below allocate with LocalAlloc.
            unsafe { LocalFree(self.0.cast()) };
        }
    }
}

fn protected_dacl(descriptor: &LocalDescriptor) -> FixtureResult<*mut ACL> {
    let mut control = 0u16;
    let mut revision = 0u32;
    // SAFETY: descriptor owns a valid Win32 security descriptor.
    if unsafe { GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) } == 0 {
        return Err(api_error("GetSecurityDescriptorControl"));
    }
    if control & SE_DACL_PROTECTED == 0 {
        return Err("synthetic DACL is not protected from inheritance".into());
    }
    let mut present = 0;
    let mut defaulted = 0;
    let mut acl = ptr::null_mut();
    // SAFETY: returned ACL belongs to the live descriptor.
    if unsafe {
        GetSecurityDescriptorDacl(descriptor.0, &mut present, &mut acl, &mut defaulted)
    } == 0
    {
        return Err(api_error("GetSecurityDescriptorDacl"));
    }
    if present == 0 || acl.is_null() {
        return Err("synthetic security descriptor has no non-null DACL".into());
    }
    Ok(acl)
}

fn acl_entries(acl: *mut ACL) -> FixtureResult<Vec<Vec<u8>>> {
    // SAFETY: the ACL comes from a live, successfully parsed Win32 descriptor.
    let count = unsafe { (*acl).AceCount };
    let mut entries = Vec::new();
    for index in 0..u32::from(count) {
        let mut ace = ptr::null_mut();
        // SAFETY: index is within the OS-provided ACL's ACE count.
        if unsafe { GetAce(acl, index, &mut ace) } == 0 || ace.is_null() {
            return Err(api_error("GetAce(synthetic DACL)"));
        }
        let bytes = unsafe { (*ace.cast::<ACE_HEADER>()).AceSize } as usize;
        if bytes < size_of::<ACE_HEADER>() || bytes > 4096 {
            return Err("synthetic ACE has an invalid size".into());
        }
        // SAFETY: GetAce returned a valid ACE with its complete size in the header.
        entries.push(unsafe { std::slice::from_raw_parts(ace.cast::<u8>(), bytes) }.to_vec());
    }
    Ok(entries)
}

fn set_protected_dacl(path: &Path, sddl: &str) -> FixtureResult<()> {
    let name = wide(
        path.to_str()
            .ok_or_else(|| "fixture path is not valid UTF-16".to_owned())?,
    );
    let text = wide(sddl);
    let mut desired = LocalDescriptor(ptr::null_mut());
    // SAFETY: SDDL consists solely of explicit fixture SID strings and rights.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            1,
            &mut desired.0,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(api_error(
            "ConvertStringSecurityDescriptorToSecurityDescriptorW",
        ));
    }
    if desired.0.is_null() {
        return Err("SDDL conversion produced a null descriptor".into());
    }
    let desired_acl = protected_dacl(&desired)?;
    // SAFETY: replace only the DACL of this exact newly created synthetic object.
    // The protected flag prevents the profile's inherited ACL from being merged.
    let status = unsafe {
        SetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            desired_acl,
            ptr::null_mut(),
        )
    };
    if status != 0 {
        return Err(format!(
            "SetNamedSecurityInfoW failed with Win32 error {status}"
        ));
    }

    let mut observed = LocalDescriptor(ptr::null_mut());
    let mut readback_acl = ptr::null_mut();
    // SAFETY: query the exact same synthetic object and own the returned descriptor.
    let status = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut readback_acl,
            ptr::null_mut(),
            &mut observed.0,
        )
    };
    if status != 0 {
        return Err(format!(
            "GetNamedSecurityInfoW failed with Win32 error {status}"
        ));
    }
    if observed.0.is_null() {
        return Err("DACL readback returned a null descriptor".into());
    }
    let observed_acl = protected_dacl(&observed)?;
    if observed_acl != readback_acl {
        return Err("DACL readback pointers disagree".into());
    }
    let mut expected = acl_entries(desired_acl)?;
    let mut actual = acl_entries(observed_acl)?;
    // The deny precedes all allow entries in the requested SDDL. Verify it
    // remains first, then compare every ACE (type, flags, mask, SID) exactly.
    if expected.first().map(|ace| ace[0]) == Some(1) && actual.first().map(|ace| ace[0]) != Some(1)
    {
        return Err("synthetic access-denied ACE is not first".into());
    }
    expected.sort();
    actual.sort();
    if expected != actual {
        return Err("synthetic protected DACL readback differs from requested ACEs".into());
    }
    Ok(())
}

struct AttributeList(Vec<usize>);

impl AttributeList {
    fn new(caps: &mut SECURITY_CAPABILITIES) -> FixtureResult<Self> {
        let mut bytes = 0usize;
        // SAFETY: documented sizing probe with a writable size output.
        let initialized =
            unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut bytes) };
        if initialized != 0 || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER || bytes == 0
        {
            return Err(api_error("InitializeProcThreadAttributeList(size probe)"));
        }
        let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        // SAFETY: aligned storage with the probed capacity; retained through CreateProcessW.
        if unsafe {
            InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), 1, 0, &mut bytes)
        } == 0
        {
            return Err(api_error("InitializeProcThreadAttributeList"));
        }
        // SAFETY: caps remains live through CreateProcessW and the attribute size is exact.
        if unsafe {
            UpdateProcThreadAttribute(
                storage.as_mut_ptr().cast(),
                0,
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                (caps as *mut SECURITY_CAPABILITIES).cast(),
                size_of::<SECURITY_CAPABILITIES>(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        } == 0
        {
            unsafe { DeleteProcThreadAttributeList(storage.as_mut_ptr().cast()) };
            return Err(api_error(
                "UpdateProcThreadAttribute(SECURITY_CAPABILITIES)",
            ));
        }
        Ok(Self(storage))
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: `new` initialized this list and its backing allocation is still live.
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) };
    }
}

struct AppContainerFixture {
    name: String,
    sid: PSID,
    profile_created: bool,
    root: Option<PathBuf>,
    job: Option<OwnedHandle>,
    job_assigned: bool,
    process: Option<OwnedHandle>,
    thread: Option<OwnedHandle>,
}

impl AppContainerFixture {
    fn create() -> FixtureResult<Self> {
        let name = format!("evohime-ci-{}", uuid::Uuid::new_v4().simple());
        let name_w = wide(&name);
        let display = wide("EvoHime synthetic CI fixture");
        let description = wide("Ephemeral AppContainer integration test profile");
        let mut sid = ptr::null_mut();
        // SAFETY: null capabilities and count zero deliberately request no capabilities.
        let hr = unsafe {
            CreateAppContainerProfile(
                name_w.as_ptr(),
                display.as_ptr(),
                description.as_ptr(),
                ptr::null(),
                0,
                &mut sid,
            )
        };
        if hr < 0 {
            return Err(hresult_error("CreateAppContainerProfile", hr));
        }
        if sid.is_null() {
            // SAFETY: the name is unique and the API reported successful creation.
            let cleanup = unsafe { DeleteAppContainerProfile(name_w.as_ptr()) };
            return Err(format!(
                "CreateAppContainerProfile succeeded without a SID; profile cleanup HRESULT 0x{:08X}",
                cleanup as u32
            ));
        }
        Ok(Self {
            name,
            sid,
            profile_created: true,
            root: None,
            job: None,
            job_assigned: false,
            process: None,
            thread: None,
        })
    }

    fn prepare_objects(&mut self) -> FixtureResult<(PathBuf, PathBuf)> {
        let sid_w = wide(&sid_text(self.sid)?);
        let mut appdata = ptr::null_mut();
        // SAFETY: Userenv takes the SID string and allocates the output path with CoTaskMem.
        let hr = unsafe { GetAppContainerFolderPath(sid_w.as_ptr(), &mut appdata) };
        if hr < 0 {
            if !appdata.is_null() {
                // SAFETY: the documented output allocator is CoTaskMem even on failure.
                unsafe { CoTaskMemFree(appdata.cast()) };
            }
            return Err(hresult_error("GetAppContainerFolderPath", hr));
        }
        if appdata.is_null() {
            return Err("GetAppContainerFolderPath succeeded without returning a path".into());
        }
        let base_result = unsafe {
            let mut len = 0usize;
            while *appdata.add(len) != 0 {
                len += 1;
            }
            String::from_utf16(std::slice::from_raw_parts(appdata, len))
                .map(PathBuf::from)
                .map_err(|_| "GetAppContainerFolderPath returned invalid UTF-16".to_owned())
        };
        // SAFETY: Userenv documents CoTaskMemFree for the returned path.
        unsafe { CoTaskMemFree(appdata.cast()) };
        let base = base_result?;
        std::fs::create_dir_all(&base)
            .map_err(|e| format!("prepare unique AppContainer profile data folder failed: {e}"))?;
        let root = base.join(format!(
            "evohime-boundary-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir(&root)
            .map_err(|e| format!("create unique synthetic profile folder failed: {e}"))?;
        self.root = Some(root.clone());
        let scratch = root.join("scratch");
        std::fs::create_dir(&scratch)
            .map_err(|e| format!("create synthetic scratch failed: {e}"))?;
        let sentinel = root.join("outside-scratch-sentinel.txt");
        std::fs::write(&sentinel, b"SYNTHETIC_SENTINEL_ONLY")
            .map_err(|e| format!("create synthetic sentinel failed: {e}"))?;
        let owner = parent_user_sid()?;
        let container = sid_text(self.sid)?;
        // Replace rather than merge ACLs on these three synthetic objects.
        // The exact parent user retains maintenance rights; the AppContainer
        // gets only traverse on root, full scratch, and no sentinel access.
        let denied = FILE_ALL_ACCESS & !FILE_TRAVERSE;
        set_protected_dacl(
            &root,
            &format!(
                "D:P(D;;0x{denied:x};;;{container})(A;;FA;;;{owner})(A;;0x{FILE_TRAVERSE:x};;;{container})"
            ),
        )?;
        set_protected_dacl(
            &scratch,
            &format!("D:P(A;OICI;FA;;;{owner})(A;OICI;FA;;;{container})"),
        )?;
        set_protected_dacl(
            &sentinel,
            &format!("D:P(D;;FA;;;{container})(A;;FA;;;{owner})"),
        )?;
        Ok((scratch, sentinel))
    }

    fn run_child(&mut self, scratch: &Path, sentinel: &Path) -> FixtureResult<()> {
        let current = std::env::current_exe()
            .map_err(|e| format!("resolve integration-test executable failed: {e}"))?;
        let child_exe = scratch.join("synthetic-child.exe");
        std::fs::copy(&current, &child_exe)
            .map_err(|e| format!("copy synthetic child into scratch failed: {e}"))?;
        let sid = sid_text(self.sid)?;
        let marker = scratch.join("child-result.txt");
        let system_root = std::env::var_os("SystemRoot")
            .ok_or_else(|| "SystemRoot is absent on the Windows CI runner".to_owned())?;
        // Windows resolves the AppContainer profile from LOCALAPPDATA at launch.
        // Supply only that host path; the OS redirects it for the container.
        let local_appdata = std::env::var("LOCALAPPDATA")
            .map_err(|_| "LOCALAPPDATA is absent or invalid on the Windows CI runner".to_owned())?;
        let mut vars = vec![
            ("EVOHIME_FIXTURE_EXPECTED_SID", sid.clone()),
            (
                "EVOHIME_FIXTURE_SCRATCH",
                scratch.to_string_lossy().into_owned(),
            ),
            (
                "EVOHIME_FIXTURE_SENTINEL",
                sentinel.to_string_lossy().into_owned(),
            ),
            (
                "EVOHIME_FIXTURE_MARKER",
                marker.to_string_lossy().into_owned(),
            ),
            ("LOCALAPPDATA", local_appdata),
            ("SystemRoot", system_root.to_string_lossy().into_owned()),
            ("WINDIR", system_root.to_string_lossy().into_owned()),
            (
                "PATH",
                PathBuf::from(&system_root)
                    .join("System32")
                    .to_string_lossy()
                    .into_owned(),
            ),
            ("TEMP", scratch.to_string_lossy().into_owned()),
            ("TMP", scratch.to_string_lossy().into_owned()),
        ];
        vars.sort_by_key(|a| a.0.to_ascii_lowercase());
        let mut environment = Vec::<u16>::new();
        for (key, value) in vars {
            environment.extend(format!("{key}={value}").encode_utf16());
            environment.push(0);
        }
        environment.push(0);

        let mut caps = SECURITY_CAPABILITIES {
            AppContainerSid: self.sid,
            Capabilities: ptr::null_mut::<SID_AND_ATTRIBUTES>(),
            CapabilityCount: 0,
            Reserved: 0,
        };
        let mut attributes = AttributeList::new(&mut caps)?;
        let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.lpAttributeList = attributes.0.as_mut_ptr().cast();

        // SAFETY: private unnamed job, default security descriptor.
        let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
        if job.is_null() {
            return Err(api_error("CreateJobObjectW"));
        }
        self.job = Some(unsafe { OwnedHandle::from_raw_handle(job as RawHandle) });
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        // SAFETY: live owned job and initialized structure.
        if unsafe {
            SetInformationJobObject(
                self.job.as_ref().unwrap().as_raw_handle() as _,
                JobObjectExtendedLimitInformation,
                (&mut limits as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } == 0
        {
            return Err(api_error("SetInformationJobObject"));
        }

        let app = child_exe
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>();
        let child_text = child_exe
            .to_str()
            .ok_or_else(|| "synthetic child path is not valid UTF-16".to_owned())?;
        if child_text.contains('"') {
            return Err("synthetic child path contains an unsupported quote".into());
        }
        let mut command = wide(&format!(
            "\"{child_text}\" --exact appcontainer_synthetic_child --ignored --nocapture"
        ));
        let cwd = scratch
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>();
        let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: exact executable, explicit minimal environment, no inherited handles,
        // and a live STARTUPINFOEX carrying the profile SID with zero capabilities.
        if unsafe {
            CreateProcessW(
                app.as_ptr(),
                command.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                CREATE_SUSPENDED
                    | CREATE_UNICODE_ENVIRONMENT
                    | EXTENDED_STARTUPINFO_PRESENT
                    | CREATE_NO_WINDOW,
                environment.as_mut_ptr().cast(),
                cwd.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            )
        } == 0
        {
            return Err(api_error("CreateProcessW(AppContainer suspended child)"));
        }
        self.process = Some(unsafe { OwnedHandle::from_raw_handle(info.hProcess as RawHandle) });
        self.thread = Some(unsafe { OwnedHandle::from_raw_handle(info.hThread as RawHandle) });
        drop(attributes);

        // SAFETY: assign the exact suspended process to this private one-process job.
        if unsafe {
            AssignProcessToJobObject(
                self.job.as_ref().unwrap().as_raw_handle() as _,
                self.process.as_ref().unwrap().as_raw_handle() as _,
            )
        } == 0
        {
            return Err(api_error("AssignProcessToJobObject"));
        }
        self.job_assigned = true;
        let mut in_job = 0;
        // SAFETY: both handles are live and `in_job` is a writable output.
        if unsafe {
            IsProcessInJob(
                self.process.as_ref().unwrap().as_raw_handle() as _,
                self.job.as_ref().unwrap().as_raw_handle() as _,
                &mut in_job,
            )
        } == 0
            || in_job == 0
        {
            return Err("suspended child membership in its private job was not confirmed".into());
        }
        let mut token = ptr::null_mut();
        // SAFETY: query-only access to the exact suspended primary process token.
        if unsafe {
            OpenProcessToken(
                self.process.as_ref().unwrap().as_raw_handle() as _,
                TOKEN_QUERY,
                &mut token,
            )
        } == 0
        {
            return Err(api_error("OpenProcessToken(suspended child)"));
        }
        let token = unsafe { OwnedHandle::from_raw_handle(token as RawHandle) };
        verify_token(token.as_raw_handle() as _, &sid)?;
        drop(token);

        // SAFETY: only the exact primary thread returned by CreateProcessW is resumed.
        if unsafe { ResumeThread(self.thread.as_ref().unwrap().as_raw_handle() as _) } == u32::MAX {
            return Err(api_error("ResumeThread(synthetic child)"));
        }
        // SAFETY: bounded wait on the exact process handle owned by this fixture.
        let waited = unsafe {
            WaitForSingleObject(
                self.process.as_ref().unwrap().as_raw_handle() as _,
                CHILD_TIMEOUT.as_millis() as u32,
            )
        };
        if waited == WAIT_TIMEOUT {
            return Err("synthetic child exceeded the 15-second run bound".into());
        }
        if waited != WAIT_OBJECT_0 {
            return Err(api_error("WaitForSingleObject(synthetic child)"));
        }
        let mut exit = 0u32;
        // SAFETY: the process is signaled and the exit-code output is writable.
        if unsafe {
            GetExitCodeProcess(
                self.process.as_ref().unwrap().as_raw_handle() as _,
                &mut exit,
            )
        } == 0
        {
            return Err(api_error("GetExitCodeProcess(synthetic child)"));
        }
        if exit != 0 {
            let child_error = std::fs::read_to_string(&marker).unwrap_or_default();
            return Err(format!(
                "synthetic child test harness exited with code {exit}: {}",
                child_error.chars().take(2048).collect::<String>()
            ));
        }
        // The exact primary process is signaled; close our finished handles
        // before requiring the independent job accounting witness.
        self.thread.take();
        self.process.take();
        self.wait_job_empty()?;
        let scratch_bytes = std::fs::read(scratch.join("child-write.txt"))
            .map_err(|e| format!("parent could not observe the child scratch write: {e}"))?;
        if scratch_bytes != b"SYNTHETIC_SCRATCH_WRITE" {
            return Err("child scratch write did not contain the expected synthetic bytes".into());
        }
        let sentinel_bytes = std::fs::read(sentinel)
            .map_err(|e| format!("parent could not re-read the synthetic sentinel: {e}"))?;
        if sentinel_bytes != b"SYNTHETIC_SENTINEL_ONLY" {
            return Err("synthetic sentinel changed during the child access-denial check".into());
        }
        let root = scratch
            .parent()
            .ok_or_else(|| "scratch path did not have its synthetic root".to_owned())?;
        if root
            .join("blocked-sibling.txt")
            .try_exists()
            .map_err(|e| format!("parent could not check the synthetic sibling path: {e}"))?
        {
            return Err("child created an object outside the allowed scratch folder".into());
        }
        let observed = std::fs::read_to_string(marker)
            .map_err(|e| format!("read synthetic child result marker failed: {e}"))?;
        if observed
            != "appcontainer-token-ok\nroot-list-denied\nroot-create-denied\nscratch-write-ok\nsentinel-read-denied\nsentinel-write-denied\n"
        {
            return Err("child marker did not confirm token, scratch, and sentinel checks".into());
        }
        Ok(())
    }

    fn wait_job_empty(&self) -> FixtureResult<()> {
        let Some(job) = self.job.as_ref() else {
            return Ok(());
        };
        let deadline = Instant::now() + TEARDOWN_TIMEOUT;
        loop {
            let mut accounting: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION =
                unsafe { std::mem::zeroed() };
            // SAFETY: exact live private job and correctly sized output structure.
            if unsafe {
                QueryInformationJobObject(
                    job.as_raw_handle() as _,
                    JobObjectBasicAccountingInformation,
                    (&mut accounting as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                    size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                    ptr::null_mut(),
                )
            } == 0
            {
                return Err(api_error("QueryInformationJobObject(boundary cleanup)"));
            }
            if accounting.ActiveProcesses == 0 {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "job teardown found {} active process(es); retaining fixture objects",
                    accounting.ActiveProcesses
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn teardown(&mut self) -> FixtureResult<()> {
        if let Some(process) = self.process.as_ref() {
            // SAFETY: zero-time observation of the exact owned process.
            let state = unsafe { WaitForSingleObject(process.as_raw_handle() as _, 0) };
            if state == WAIT_TIMEOUT {
                if self.job_assigned {
                    let job = self.job.as_ref().ok_or_else(|| {
                        "child was marked job-assigned but the owned job handle is missing; retaining fixture objects".to_owned()
                    })?;
                    // SAFETY: job is private and capped at one process.
                    if unsafe { TerminateJobObject(job.as_raw_handle() as _, 0xE001) } == 0 {
                        return Err(api_error("TerminateJobObject(teardown)"));
                    }
                } else {
                    // Before confirmed job assignment, terminate this exact owned process.
                    if unsafe { TerminateProcess(process.as_raw_handle() as _, 0xE001) } == 0 {
                        return Err(api_error("TerminateProcess(unassigned child teardown)"));
                    }
                }
                // SAFETY: bounded confirmation after requesting termination.
                if unsafe {
                    WaitForSingleObject(
                        process.as_raw_handle() as _,
                        TEARDOWN_TIMEOUT.as_millis() as u32,
                    )
                } != WAIT_OBJECT_0
                {
                    return Err("child termination was not confirmed within 5 seconds".into());
                }
            } else if state != WAIT_OBJECT_0 {
                return Err(api_error("WaitForSingleObject(teardown confirmation)"));
            }
        }
        self.thread.take();
        self.process.take();
        self.wait_job_empty()?;
        self.job.take();
        if let Some(root) = self.root.as_ref() {
            std::fs::remove_dir_all(root)
                .map_err(|e| format!("remove owned synthetic fixture directory failed: {e}"))?;
            self.root = None;
        }
        if self.profile_created {
            let name = wide(&self.name);
            // SAFETY: this unique profile was created by this fixture and child handles are closed.
            let hr = unsafe { DeleteAppContainerProfile(name.as_ptr()) };
            if hr < 0 {
                return Err(hresult_error("DeleteAppContainerProfile", hr));
            }
            self.profile_created = false;
        }
        if !self.sid.is_null() {
            // SAFETY: profile deletion/child teardown completed; SID came from Userenv.
            if !unsafe { FreeSid(self.sid) }.is_null() {
                return Err("FreeSid could not release the fixture profile SID".into());
            }
            self.sid = ptr::null_mut();
        }
        Ok(())
    }
}

impl Drop for AppContainerFixture {
    fn drop(&mut self) {
        if let Err(error) = self.teardown() {
            eprintln!("AppContainer fixture cleanup unconfirmed: {error}");
        }
    }
}

#[test]
fn appcontainer_boundary_isolation() {
    let result = (|| -> FixtureResult<()> {
        let mut fixture = AppContainerFixture::create()?;
        let run = fixture
            .prepare_objects()
            .and_then(|(scratch, sentinel)| fixture.run_child(&scratch, &sentinel));
        let cleanup = fixture.teardown();
        match (run, cleanup) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(run_error), Ok(())) => Err(run_error),
            (Ok(()), Err(cleanup_error)) => Err(format!("cleanup failed: {cleanup_error}")),
            (Err(run_error), Err(cleanup_error)) => Err(format!(
                "run failed: {run_error}; cleanup failed: {cleanup_error}"
            )),
        }
    })();
    if let Err(error) = result {
        panic!("Windows AppContainer synthetic boundary test failed: {error}");
    }
}

#[test]
#[ignore = "launched as the harmless suspended child by appcontainer_boundary_isolation"]
fn appcontainer_synthetic_child() {
    let result = (|| -> FixtureResult<()> {
        let expected_sid = std::env::var("EVOHIME_FIXTURE_EXPECTED_SID")
            .map_err(|_| "expected synthetic profile SID missing".to_owned())?;
        let scratch = PathBuf::from(
            std::env::var("EVOHIME_FIXTURE_SCRATCH")
                .map_err(|_| "synthetic scratch path missing".to_owned())?,
        );
        let sentinel = PathBuf::from(
            std::env::var("EVOHIME_FIXTURE_SENTINEL")
                .map_err(|_| "synthetic sentinel path missing".to_owned())?,
        );
        let marker = PathBuf::from(
            std::env::var("EVOHIME_FIXTURE_MARKER")
                .map_err(|_| "synthetic marker path missing".to_owned())?,
        );
        let mut token = ptr::null_mut();
        // SAFETY: query-only access to the current synthetic child primary token.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(api_error("OpenProcessToken(synthetic child)"));
        }
        let token = unsafe { OwnedHandle::from_raw_handle(token as RawHandle) };
        let mut is_container = 0u32;
        let mut returned = 0u32;
        // SAFETY: initialized DWORD output for the requested token class.
        if unsafe {
            GetTokenInformation(
                token.as_raw_handle() as _,
                TokenIsAppContainer,
                (&mut is_container as *mut u32).cast(),
                size_of::<u32>() as u32,
                &mut returned,
            )
        } == 0
            || is_container != 1
        {
            return Err("synthetic child did not observe an AppContainer token".into());
        }
        if token_appcontainer_sid(token.as_raw_handle() as _)? != expected_sid {
            return Err("synthetic child token SID did not match the exact profile SID".into());
        }
        let root = scratch
            .parent()
            .ok_or_else(|| "scratch path did not have its synthetic root".to_owned())?;
        match std::fs::read_dir(root) {
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {}
            Err(error) => {
                return Err(format!(
                    "root listing failed for an unexpected reason: {error}"
                ))
            }
            Ok(_) => {
                return Err("child unexpectedly listed the synthetic root outside scratch".into())
            }
        }
        match std::fs::File::create(root.join("blocked-sibling.txt")) {
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {}
            Err(error) => {
                return Err(format!(
                    "root sibling create failed for an unexpected reason: {error}"
                ))
            }
            Ok(_) => return Err("child unexpectedly created a sibling outside scratch".into()),
        }
        std::fs::write(scratch.join("child-write.txt"), b"SYNTHETIC_SCRATCH_WRITE")
            .map_err(|e| format!("allowed scratch write failed: {e}"))?;
        match std::fs::read(&sentinel) {
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {}
            Err(error) => {
                return Err(format!(
                    "sentinel read failed for unexpected reason: {error}"
                ))
            }
            Ok(_) => return Err("child unexpectedly read the denied synthetic sentinel".into()),
        }
        match std::fs::OpenOptions::new().write(true).open(&sentinel) {
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {}
            Err(error) => {
                return Err(format!(
                    "sentinel write failed for unexpected reason: {error}"
                ))
            }
            Ok(_) => {
                return Err(
                    "child unexpectedly opened the denied synthetic sentinel for writing".into(),
                )
            }
        }
        std::fs::write(
            marker,
            "appcontainer-token-ok\nroot-list-denied\nroot-create-denied\nscratch-write-ok\nsentinel-read-denied\nsentinel-write-denied\n",
        )
        .map_err(|e| format!("write synthetic child result marker failed: {e}"))?;
        Ok(())
    })();
    if let Err(error) = result {
        if let Ok(marker) = std::env::var("EVOHIME_FIXTURE_MARKER") {
            let _ = std::fs::write(marker, format!("synthetic child failure: {error}"));
        }
        panic!("synthetic AppContainer child assertion failed: {error}");
    }
}
