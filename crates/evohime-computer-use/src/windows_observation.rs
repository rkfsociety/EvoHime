//! Bounded, read-only observations from the Windows service process.
//! Coordinates are in the service thread's Win32 DPI context, not click authority.

use evohime_service_contract::ServiceContractError;
use serde_json::Value;

pub(crate) fn validate_empty_request(payload: &Value) -> Result<(), ServiceContractError> {
    if payload.as_object().is_some_and(serde_json::Map::is_empty) {
        Ok(())
    } else {
        Err(ServiceContractError::invalid_input(
            "observation expects an empty object",
        ))
    }
}

#[cfg(not(windows))]
pub(crate) fn screen_info() -> Result<Value, ServiceContractError> {
    Err(ServiceContractError::unavailable(
        "native display observation requires Windows",
    ))
}

#[cfg(not(windows))]
pub(crate) fn window_candidates() -> Result<Value, ServiceContractError> {
    Err(ServiceContractError::unavailable(
        "native window observation requires Windows",
    ))
}

#[cfg(windows)]
pub(crate) use platform::{revalidate_target, screen_info, window_candidates};

#[cfg(windows)]
mod platform {
    use super::*;
    use serde_json::json;
    use std::{mem::size_of, ptr};
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HWND, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    };

    const MAX_MONITORS: usize = 32;
    const MAX_WINDOWS: usize = 128;

    #[derive(Default)]
    struct Observations {
        items: Vec<Value>,
        truncated: bool,
        skipped: u32,
    }

    fn rect(value: &RECT) -> Value {
        json!({
            "left": value.left,
            "top": value.top,
            "right": value.right,
            "bottom": value.bottom
        })
    }

    fn valid_rect(value: &RECT) -> bool {
        value.left < value.right && value.top < value.bottom
    }

    unsafe extern "system" fn monitor_callback(
        monitor: HMONITOR,
        _dc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> i32 {
        // SAFETY: EnumDisplayMonitors invokes this synchronously with a pointer
        // to the live Observations owned by screen_info.
        let output = unsafe { &mut *(data as *mut Observations) };
        if output.items.len() >= MAX_MONITORS {
            output.truncated = true;
            return 0;
        }
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: monitor is supplied by the enumerator, and info is writable.
        if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 || !valid_rect(&info.rcMonitor) {
            output.skipped = output.skipped.saturating_add(1);
            return 1;
        }
        output.items.push(json!({
            "bounds": rect(&info.rcMonitor),
            "work_area": rect(&info.rcWork),
            "primary": info.dwFlags & 1 != 0
        }));
        1
    }

    pub(crate) fn screen_info() -> Result<Value, ServiceContractError> {
        let mut output = Observations::default();
        // SAFETY: the callback borrows output only for the synchronous call.
        let ok = unsafe {
            EnumDisplayMonitors(
                ptr::null_mut(),
                ptr::null(),
                Some(monitor_callback),
                (&mut output as *mut Observations) as LPARAM,
            )
        };
        if (ok == 0 && !output.truncated) || output.items.is_empty() {
            return Err(ServiceContractError::unavailable(
                "no display geometry available in the service desktop",
            ));
        }
        Ok(json!({
            "displays": output.items,
            "truncated": output.truncated,
            "skipped": output.skipped,
            "coordinate_space": "win32_thread_dpi_context",
            "action_authority": false
        }))
    }

    fn process_start(pid: u32) -> Option<u64> {
        // SAFETY: request only limited query rights; close the handle on all
        // paths after a successful open.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let mut created = FILETIME::default();
        let mut exited = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let ok =
            unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) };
        unsafe { CloseHandle(handle) };
        if ok == 0 {
            return None;
        }
        let value = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
        (value != 0).then_some(value)
    }

    fn candidate(hwnd: HWND) -> Option<Value> {
        let mut pid = 0;
        let thread_id = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if thread_id == 0 || pid == 0 {
            return None;
        }
        let started = process_start(pid)?;
        let mut bounds = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut bounds) } == 0 || !valid_rect(&bounds) {
            return None;
        }
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi == 0 {
            return None;
        }
        let mut caption = [0u16; 256];
        let length = unsafe { GetWindowTextW(hwnd, caption.as_mut_ptr(), caption.len() as i32) };
        let title = String::from_utf16_lossy(&caption[..(length.max(0) as usize).min(255)]);
        let mut current_pid = 0;
        if unsafe { GetWindowThreadProcessId(hwnd, &mut current_pid) } != thread_id
            || current_pid != pid
            || process_start(current_pid) != Some(started)
        {
            return None;
        }
        // HWND reuse inside the same process is still possible. Never treat
        // these candidates as fresh observations or one-use action tokens.
        Some(json!({
            "hwnd": format!("{:x}", hwnd as usize),
            "pid": pid,
            "thread_id": thread_id,
            "process_start_filetime": started.to_string(),
            "bounds": rect(&bounds),
            "dpi": dpi,
            "title": title
        }))
    }

    pub(crate) fn revalidate_target(
        target: &crate::window_target::WindowTarget,
    ) -> Result<(), ServiceContractError> {
        let hwnd = target.handle() as HWND;
        // Candidates are only valid while the original window remains visible.
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return Err(ServiceContractError::unavailable(
                "selected window unavailable",
            ));
        }
        let current = candidate(hwnd)
            .ok_or_else(|| ServiceContractError::unavailable("selected window unavailable"))?;
        if !target.matches_candidate(&current) {
            return Err(ServiceContractError::invalid_input(
                "selected window changed; enumerate again",
            ));
        }
        Ok(())
    }

    unsafe extern "system" fn window_callback(hwnd: HWND, data: LPARAM) -> i32 {
        // SAFETY: EnumWindows runs synchronously with our live accumulator.
        let output = unsafe { &mut *(data as *mut Observations) };
        if unsafe { IsWindowVisible(hwnd) } == 0 {
            return 1;
        }
        if output.items.len() >= MAX_WINDOWS {
            output.truncated = true;
            return 0;
        }
        match candidate(hwnd) {
            Some(item) => output.items.push(item),
            None => output.skipped = output.skipped.saturating_add(1),
        }
        1
    }

    pub(crate) fn window_candidates() -> Result<Value, ServiceContractError> {
        let mut output = Observations::default();
        // SAFETY: the callback borrows output only for the synchronous call.
        let ok = unsafe {
            EnumWindows(
                Some(window_callback),
                (&mut output as *mut Observations) as LPARAM,
            )
        };
        if ok == 0 && !output.truncated {
            return Err(ServiceContractError::unavailable(
                "window enumeration unavailable in the service desktop",
            ));
        }
        Ok(json!({
            "windows": output.items,
            "truncated": output.truncated,
            "skipped": output.skipped,
            "coordinate_space": "win32_thread_dpi_context",
            "status": "candidates_only",
            "action_authority": false
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn observation_request_is_strictly_read_only() {
        assert!(validate_empty_request(&json!({})).is_ok());
        for payload in [json!(null), json!([]), json!({"target": "other"}), json!(1)] {
            assert!(validate_empty_request(&payload).is_err());
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn unsupported_platform_does_not_return_fake_observations() {
        assert!(screen_info().is_err());
        assert!(window_candidates().is_err());
    }
}
