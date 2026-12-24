//! Only the authenticated Core can request a single, short-lived action.
use crate::{toggle_contract, window_target::WindowTarget};
use evohime_service_contract::{compute_service_proof, ServiceContractError as Error};
use serde_json::Value;
use std::sync::{Mutex, OnceLock};

fn denied() -> Error {
    Error::permission_denied("missing, stale or reused desktop approval")
}
fn invalid() -> Error {
    Error::invalid_input("invalid desktop operation")
}

// The same window-relative coordinate contract is used for hover and click.
// Signed negative screen origins are valid; negative offsets, overflow and
// points at or beyond the right/bottom edge are not.
#[cfg(any(windows, test))]
fn bounded_screen_point(
    input: &Value,
    bounds: (i32, i32, i32, i32),
    x: &str,
    y: &str,
) -> Result<(i32, i32), Error> {
    let (left, top, right, bottom) = bounds;
    let offset = |name: &str| {
        input[name]
            .as_u64()
            .and_then(|n| i32::try_from(n).ok())
            .ok_or_else(invalid)
    };
    let x = left.checked_add(offset(x)?).ok_or_else(invalid)?;
    let y = top.checked_add(offset(y)?).ok_or_else(invalid)?;
    if x >= right || y >= bottom {
        return Err(invalid());
    }
    Ok((x, y))
}

// Newlines are permitted only for the separate, scoped Document operation.
// CRLF is normalized; all other control characters, including tabs and a lone
// CR, remain disallowed. The ordinary type operation stays single-line.
#[cfg(any(windows, test))]
fn document_text(input: &Value) -> Result<String, Error> {
    let text = input["text"]
        .as_str()
        .ok_or_else(invalid)?
        .replace("\r\n", "\n");
    if text.is_empty()
        || text.chars().count() > 256
        || text.chars().any(|ch| ch.is_control() && ch != '\n')
    {
        return Err(invalid());
    }
    Ok(text)
}

#[cfg(any(windows, test))]
fn document_filename(input: &Value) -> Result<&str, Error> {
    let name = input["filename"].as_str().ok_or_else(invalid)?;
    let stem = name.strip_suffix(".txt").ok_or_else(invalid)?;
    if stem.is_empty()
        || name.chars().count() > 100
        || !stem
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_'))
        || matches!(
            stem.to_ascii_uppercase().as_str(),
            "CON"
                | "PRN"
                | "AUX"
                | "NUL"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
                | "COM¹"
                | "COM²"
                | "COM³"
                | "LPT¹"
                | "LPT²"
                | "LPT³"
        )
    {
        return Err(invalid());
    }
    Ok(name)
}

// UTF-8, optional UTF-8 BOM, normalized line endings only. Unlike UIA's
// paragraph-delimiter convention, a file with additional text never matches.
#[cfg(any(windows, test))]
fn saved_file_matches(bytes: &[u8], expected: &str) -> bool {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    std::str::from_utf8(bytes).is_ok_and(|text| text.replace("\r\n", "\n") == expected)
}

#[cfg(any(windows, test))]
fn document_matches(observed: &str, expected: &str) -> bool {
    let observed = observed.replace("\r\n", "\n").replace('\r', "\n");
    // Some text providers include the implicit final paragraph delimiter.
    // This verifies the editor only, not the exact bytes of a saved file.
    observed == expected || observed.strip_suffix('\n') == Some(expected)
}

// Keep Unicode scalars intact. Never dispatch another chunk if the exact
// prefix could not be read back. A mismatch or missing observation is not
// permission to retry the already dispatched portion.
#[cfg(any(windows, test))]
fn dispatch_document_chunks<E>(
    text: &str,
    mut dispatch: impl FnMut(&str) -> Result<(), E>,
    mut compare: impl FnMut(&str) -> Result<&'static str, E>,
) -> Result<(&'static str, usize), E> {
    const CHUNK_SCALARS: usize = 16;
    let ends = text
        .char_indices()
        .enumerate()
        .filter_map(|(index, (offset, _))| {
            (index > 0 && index.is_multiple_of(CHUNK_SCALARS)).then_some(offset)
        })
        .chain(std::iter::once(text.len()));
    let mut start = 0;
    for end in ends {
        dispatch(&text[start..end])?;
        let status = compare(&text[..end])?;
        if status != "matched" {
            return Ok((status, text[..end].chars().count()));
        }
        start = end;
    }
    Ok(("matched", text.chars().count()))
}

fn verify(payload: &Value, session: &str, secret: &str, now: u64) -> Result<Value, Error> {
    let body = payload["body"]
        .as_str()
        .filter(|v| v.len() <= 8192)
        .ok_or_else(denied)?;
    let proof = payload["proof"]
        .as_str()
        .filter(|v| v.len() == 64)
        .ok_or_else(denied)?;
    let expected = compute_service_proof(secret, &format!("window-control-v1/{body}"));
    if expected
        .bytes()
        .zip(proof.bytes())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        != 0
    {
        return Err(denied());
    }
    let command: Value = serde_json::from_str(body).map_err(|_| invalid())?;
    let time = command["time"].as_u64().ok_or_else(denied)?;
    if command["id"] != session || time > now || now - time > 3000 {
        return Err(denied());
    }
    Ok(command)
}

pub(crate) fn invoke(payload: Value, session: Option<&str>) -> Result<Value, Error> {
    let session = toggle_contract::valid_session(session).ok_or_else(denied)?;
    let secret = toggle_contract::channel_secret().ok_or_else(denied)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| denied())?
        .as_millis() as u64;
    let command = verify(&payload, session, &secret, now)?;
    let target = WindowTarget::parse(command["target"].clone())?;
    if command["input"]["pid"] != target.pid {
        return Err(denied());
    }
    static USED: OnceLock<Mutex<std::collections::HashMap<String, u64>>> = OnceLock::new();
    let mut used = USED
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| denied())?;
    used.retain(|_, time| now.saturating_sub(*time) <= 3000);
    if used.len() >= 256 || used.insert(session.to_owned(), now).is_some() {
        return Err(denied());
    }
    #[cfg(windows)]
    {
        native::run(&target, &command["input"])
    }
    #[cfg(not(windows))]
    {
        Err(Error::unavailable("requires Windows"))
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::mem::size_of;
    use windows_sys::Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        },
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    };
    // The user's actual Windows Desktop can be redirected. Resolve the known
    // folder, not USERPROFILE/Desktop; accept only a single explicit .txt name.
    fn desktop_path(input: &Value) -> Result<std::path::PathBuf, Error> {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
        use windows_sys::Win32::{
            System::Com::CoTaskMemFree,
            UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath},
        };
        let name = document_filename(input)?;
        let mut raw = std::ptr::null_mut();
        let hr =
            unsafe { SHGetKnownFolderPath(&FOLDERID_Desktop, 0, std::ptr::null_mut(), &mut raw) };
        if hr < 0 || raw.is_null() {
            if !raw.is_null() {
                unsafe { CoTaskMemFree(raw.cast()) };
            }
            return Err(Error::unavailable("desktop_known_folder_unavailable"));
        }
        // SAFETY: successful SHGetKnownFolderPath returns a NUL-terminated
        // COM-allocated UTF-16 string. Copy then release exactly once.
        let mut len = 0usize;
        while len < 32768 && unsafe { *raw.add(len) } != 0 {
            len += 1;
        }
        let root = if len < 32768 {
            Some(PathBuf::from(OsString::from_wide(unsafe {
                std::slice::from_raw_parts(raw, len)
            })))
        } else {
            None
        };
        unsafe { CoTaskMemFree(raw.cast()) };
        let root = root
            .filter(|path| path.is_absolute() && path.is_dir())
            .ok_or_else(|| Error::unavailable("desktop_known_folder_unavailable"))?;
        let canonical = root
            .canonicalize()
            .map_err(|_| Error::unavailable("desktop_known_folder_unavailable"))?
            .join(name);
        if canonical.to_str() != input["approved_destination"].as_str() {
            return Err(denied());
        }
        Ok(root.join(name))
    }

    fn require_absent(path: &std::path::Path) -> Result<(), Error> {
        match std::fs::symlink_metadata(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Ok(_) => Err(Error::invalid_input(
                "desktop_document_destination_exists_do_not_overwrite",
            )),
            Err(_) => Err(Error::unavailable(
                "desktop_document_destination_unavailable",
            )),
        }
    }

    fn verify_saved_file(path: &std::path::Path, expected: &str) -> Result<bool, Error> {
        use std::{
            io::Read,
            os::windows::fs::{MetadataExt, OpenOptionsExt},
        };
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
        };
        // Open the file itself, never follow a child symlink/reparse point.
        // Inspect only the bounded, already-user-named destination.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
            .map_err(|_| Error::unavailable("desktop_document_file_unavailable"))?;
        let meta = file
            .metadata()
            .map_err(|_| Error::unavailable("desktop_document_file_unavailable"))?;
        if !meta.is_file()
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            || meta.len() > 4096
        {
            return Ok(false);
        }
        let mut bytes = Vec::new();
        file.take(4097)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::unavailable("desktop_document_file_unavailable"))?;
        Ok(bytes.len() <= 4096 && saved_file_matches(&bytes, expected))
    }

    fn save_dialog_path(target: &WindowTarget, input: &Value) -> Result<std::path::PathBuf, Error> {
        let hwnd = target.handle() as HWND;
        let mut class = [0u16; 128];
        let count = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
        if count <= 0 || String::from_utf16_lossy(&class[..count as usize]) != "#32770" {
            return Err(Error::invalid_input("desktop_save_dialog_not_confirmed"));
        }
        let path = desktop_path(input)?;
        require_absent(&path)?;
        Ok(path)
    }

    fn changed() -> Error {
        Error::unavailable(
            "desktop target or focus changed; inspect again before any further action",
        )
    }
    fn unknown() -> Error {
        Error::unavailable("desktop_unknown_effect_do_not_retry")
    }
    fn abort_requested() -> bool {
        // SAFETY: these virtual-key queries do not capture global input.
        [VK_ESCAPE, VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
            .iter()
            .any(|k| unsafe { GetAsyncKeyState(i32::from(*k)) < 0 })
    }
    fn guard(hwnd: HWND) -> Result<(), Error> {
        // SAFETY: these queries take a current window handle, no borrowed pointers.
        unsafe {
            if GetForegroundWindow() != hwnd
                || IsWindowVisible(hwnd) == 0
                || IsIconic(hwnd) != 0
                || abort_requested()
            {
                return Err(changed());
            }
        }
        Ok(())
    }
    fn send(events: &[INPUT]) -> Result<(), Error> {
        // SAFETY: the slice stays live for this synchronous call.
        if unsafe {
            SendInput(
                events.len() as u32,
                events.as_ptr(),
                size_of::<INPUT>() as i32,
            )
        } != events.len() as u32
        {
            return Err(unknown());
        }
        Ok(())
    }
    fn button(flags: u32) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        }
    }
    fn key(unit: u16, flags: u32) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE | flags,
                    ..Default::default()
                },
            },
        }
    }
    fn virtual_key(code: u16, flags: u32) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: code,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        }
    }

    fn text_action_deadline() -> std::time::Instant {
        std::time::Instant::now() + std::time::Duration::from_secs(10)
    }

    fn send_checked_text(
        hwnd: HWND,
        initial: HWND,
        text: &str,
        deadline: std::time::Instant,
    ) -> Result<(), Error> {
        for ch in text.chars() {
            if std::time::Instant::now() >= deadline {
                return Err(unknown());
            }
            guard(hwnd).map_err(|_| unknown())?;
            if focus(hwnd).map_err(|_| unknown())? != initial {
                return Err(unknown());
            }
            if ch == '\n' {
                if send(&[
                    virtual_key(VK_RETURN, 0),
                    virtual_key(VK_RETURN, KEYEVENTF_KEYUP),
                ])
                .is_err()
                {
                    let _ = send(&[virtual_key(VK_RETURN, KEYEVENTF_KEYUP)]);
                    return Err(unknown());
                }
            } else {
                let mut units = [0u16; 2];
                let events = ch
                    .encode_utf16(&mut units)
                    .iter()
                    .flat_map(|u| [key(*u, 0), key(*u, KEYEVENTF_KEYUP)])
                    .collect::<Vec<_>>();
                send(&events)?;
            }
            // SendInput success only queues keys. Give the UI message loop
            // time to consume each Unicode packet before queuing the next.
            // Focus/foreground and the Escape/modifier checks still run
            // before every scalar. No clipboard or repeated input.
            std::thread::sleep(std::time::Duration::from_millis(if ch == '\n' {
                60
            } else {
                30
            }));
        }
        Ok(())
    }

    fn settle_readback(
        hwnd: HWND,
        initial: HWND,
        deadline: std::time::Instant,
        mut read: impl FnMut() -> Result<String, Error>,
        matches: impl Fn(&str) -> bool,
    ) -> Result<&'static str, Error> {
        let mut observed = false;
        // A slow application can report its previous value immediately after
        // a queued key. Read only; never retry the input itself.
        for _ in 0..3 {
            if std::time::Instant::now() >= deadline {
                return Ok("deadline");
            }
            std::thread::sleep(std::time::Duration::from_millis(120));
            guard(hwnd).map_err(|_| unknown())?;
            if focus(hwnd).map_err(|_| unknown())? != initial {
                return Err(unknown());
            }
            let value = read();
            guard(hwnd).map_err(|_| unknown())?;
            if focus(hwnd).map_err(|_| unknown())? != initial {
                return Err(unknown());
            }
            if std::time::Instant::now() >= deadline {
                return Ok("deadline");
            }
            if let Ok(value) = value {
                observed = true;
                if matches(&value) {
                    return Ok("matched");
                }
            }
        }
        Ok(if observed { "mismatch" } else { "unavailable" })
    }

    fn focus(hwnd: HWND) -> Result<HWND, Error> {
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: info is initialized with its native size and lives through the query.
        unsafe {
            if GetGUIThreadInfo(0, &mut info) == 0
                || info.hwndFocus.is_null()
                || GetAncestor(info.hwndFocus, GA_ROOT) != hwnd
            {
                return Err(changed());
            }
        }
        let mut class = [0u16; 128];
        // SAFETY: class points to a writable UTF-16 buffer of the stated size.
        let len = unsafe { GetClassNameW(info.hwndFocus, class.as_mut_ptr(), class.len() as i32) };
        if len <= 0 {
            return Err(changed());
        }
        if String::from_utf16_lossy(&class[..len as usize])
            .to_ascii_lowercase()
            .contains("edit")
            && unsafe { GetWindowLongW(info.hwndFocus, GWL_STYLE) } & ES_PASSWORD != 0
        {
            return Err(denied());
        }
        Ok(info.hwndFocus)
    }
    fn point(input: &Value, area: &RECT, x: &str, y: &str) -> Result<POINT, Error> {
        let (x, y) =
            bounded_screen_point(input, (area.left, area.top, area.right, area.bottom), x, y)?;
        Ok(POINT { x, y })
    }
    fn position(hwnd: HWND, p: POINT) -> Result<(), Error> {
        guard(hwnd)?;
        let mut actual = POINT::default();
        // SAFETY: native hit testing and cursor operations use screen coordinates.
        unsafe {
            if GetAncestor(WindowFromPoint(p), GA_ROOT) != hwnd
                || SetCursorPos(p.x, p.y) == 0
                || GetCursorPos(&mut actual) == 0
                || actual.x != p.x
                || actual.y != p.y
                || GetAncestor(WindowFromPoint(actual), GA_ROOT) != hwnd
            {
                return Err(changed());
            }
        }
        guard(hwnd)
    }

    fn pointer_buttons_released() -> bool {
        [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
            .iter()
            .all(|key| unsafe { GetAsyncKeyState(i32::from(*key)) >= 0 })
    }

    /// Move once via standard Windows pointer positioning, with no button event.
    /// After dispatch any loss of certainty must prevent an automatic retry.
    fn hover(target: &WindowTarget, input: &Value, hwnd: HWND) -> Result<Value, Error> {
        crate::windows_observation::revalidate_target(target)?;
        guard(hwnd)?;
        let mut area = RECT::default();
        if !pointer_buttons_released() || unsafe { GetWindowRect(hwnd, &mut area) } == 0 {
            return Err(changed());
        }
        let p = point(input, &area, "x", "y")?;
        if unsafe { GetAncestor(WindowFromPoint(p), GA_ROOT) } != hwnd {
            return Err(changed());
        }
        guard(hwnd)?;
        if !pointer_buttons_released() {
            return Err(changed());
        }
        if unsafe { SetCursorPos(p.x, p.y) } == 0 {
            return Err(unknown());
        }
        // Give an ordinary tooltip a bounded dwell period without taking more
        // input actions. Stop if the user moves the pointer, presses a button
        // or Escape, changes focus, or the target changes.
        for _ in 0..10 {
            let mut actual = POINT::default();
            if !pointer_buttons_released()
                || guard(hwnd).is_err()
                || unsafe { GetCursorPos(&mut actual) } == 0
                || actual.x != p.x
                || actual.y != p.y
            {
                return Err(unknown());
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let mut actual = POINT::default();
        crate::windows_observation::revalidate_target(target).map_err(|_| unknown())?;
        if !pointer_buttons_released()
            || guard(hwnd).is_err()
            || unsafe { GetCursorPos(&mut actual) } == 0
            || actual.x != p.x
            || actual.y != p.y
        {
            return Err(unknown());
        }
        Ok(serde_json::json!({
            "operation":"hover", "status":"dispatched", "verified":false,
            "retry_allowed":false, "cursor_position_matches":true
        }))
    }

    pub(super) fn run(target: &WindowTarget, input: &Value) -> Result<Value, Error> {
        crate::windows_observation::revalidate_target(target)?;
        let hwnd = target.handle() as HWND;
        let op = input["operation"].as_str().ok_or_else(invalid)?;
        if op == "verify_document_file" {
            let text = document_text(input)?;
            let path = desktop_path(input)?;
            let authorized =
                std::path::Path::new(input["approved_destination"].as_str().ok_or_else(denied)?);
            // The canonical destination is bound to the signed request; do
            // not re-follow a redirected Desktop alias when reading bytes.
            let mut matched = verify_saved_file(authorized, &text);
            for _ in 0..3 {
                if matches!(&matched, Ok(true)) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(150));
                matched = verify_saved_file(authorized, &text);
            }
            let matched = matched?;
            return Ok(serde_json::json!({
                "operation":op, "status":if matched {"file_confirmed"} else {"file_mismatch"},
                "verified":matched, "file_text_matches":matched, "path":path
            }));
        }
        if !crate::control_indicator::action_requires_indicator(op) {
            return Err(invalid());
        }
        if op != "activate" {
            guard(hwnd)?;
        }
        let _indicator = crate::control_indicator::ControlIndicator::begin(hwnd)?;
        // The visual warning must not turn a previously valid target into
        // stale authority. Recheck after the indicator is visible.
        crate::windows_observation::revalidate_target(target)?;
        if op == "activate" {
            if abort_requested() {
                return Err(changed());
            }
            if unsafe { SetForegroundWindow(hwnd) } == 0 {
                return Err(changed());
            }
            guard(hwnd)?;
            return Ok(
                serde_json::json!({"status":"foreground_confirmed","verified":true,"operation":op}),
            );
        }
        {
            guard(hwnd)?;
            match op {
                "left" | "right" => {
                    let mut monitor = MONITORINFO {
                        cbSize: size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    // SAFETY: monitor information is written to a sized local structure.
                    unsafe {
                        if GetMonitorInfoW(
                            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                            &mut monitor,
                        ) == 0
                        {
                            return Err(changed());
                        }
                        let r = monitor.rcWork;
                        let mid = r.left + (r.right - r.left) / 2;
                        let (x, width) = if op == "left" {
                            (r.left, mid - r.left)
                        } else {
                            (mid, r.right - mid)
                        };
                        if IsZoomed(hwnd) != 0 {
                            ShowWindowAsync(hwnd, SW_RESTORE);
                            for _ in 0..10 {
                                std::thread::sleep(std::time::Duration::from_millis(20));
                                if IsZoomed(hwnd) == 0 {
                                    break;
                                }
                            }
                            if IsZoomed(hwnd) != 0 {
                                return Err(unknown());
                            }
                            guard(hwnd).map_err(|_| unknown())?;
                        }
                        if SetWindowPos(
                            hwnd,
                            std::ptr::null_mut(),
                            x,
                            r.top,
                            width,
                            r.bottom - r.top,
                            SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                        ) == 0
                        {
                            return Err(unknown());
                        }
                        for _ in 0..12 {
                            let mut actual = RECT::default();
                            if GetWindowRect(hwnd, &mut actual) != 0
                                && actual.left == x
                                && actual.right == x + width
                                && actual.top == r.top
                                && actual.bottom == r.bottom
                            {
                                return Ok(
                                    serde_json::json!({"status":"position_confirmed","verified":true,"operation":op}),
                                );
                            }
                            std::thread::sleep(std::time::Duration::from_millis(20));
                        }
                        return Err(unknown());
                    }
                }
                "enter" => {
                    let initial = focus(hwnd)?;
                    if input["filename"].is_string() {
                        let path = save_dialog_path(target, input)?;
                        let current = crate::windows_uia::read_focused_save_edit(target)?;
                        if path.to_str() != Some(current.as_str()) {
                            return Err(Error::invalid_input("desktop_save_path_not_confirmed"));
                        }
                        // Recheck absence immediately before a single submit.
                        require_absent(&path)?;
                    }
                    guard(hwnd)?;
                    if focus(hwnd)? != initial {
                        return Err(changed());
                    }
                    let press = |flags| INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT {
                                wVk: VK_RETURN,
                                dwFlags: flags,
                                ..Default::default()
                            },
                        },
                    };
                    if send(&[press(0), press(KEYEVENTF_KEYUP)]).is_err() {
                        send(&[press(KEYEVENTF_KEYUP)])?;
                        return Err(unknown());
                    }
                }
                "type" => {
                    let text = input["text"]
                        .as_str()
                        .filter(|s| {
                            !s.is_empty()
                                && s.chars().count() <= 256
                                && !s.chars().any(char::is_control)
                        })
                        .ok_or_else(invalid)?;
                    let initial = focus(hwnd)?;
                    if input["filename"].is_string() {
                        let path = save_dialog_path(target, input)?;
                        if path.to_str() != Some(text) {
                            return Err(invalid());
                        }
                        let _ = crate::windows_uia::read_focused_save_edit(target)?;
                        guard(hwnd)?;
                        if focus(hwnd)? != initial {
                            return Err(changed());
                        }
                        let deadline = text_action_deadline();
                        send_checked_text(hwnd, initial, text, deadline)?;
                        let readback = settle_readback(
                            hwnd,
                            initial,
                            deadline,
                            || crate::windows_uia::read_focused_save_edit(target),
                            |value| Some(value) == path.to_str(),
                        )?;
                        return Ok(serde_json::json!({
                            "operation":op,"status":"dispatched","verified":false,
                            "retry_allowed":false,"save_path_matches":readback == "matched",
                            "save_path_readback_status":readback
                        }));
                    }
                    send_checked_text(hwnd, initial, text, text_action_deadline())?;
                }
                "type_document" => {
                    let text = document_text(input)?;
                    let path = desktop_path(input)?;
                    require_absent(&path)?;
                    let initial = focus(hwnd)?;
                    let before = crate::windows_uia::read_focused_document(target)?;
                    if !document_matches(&before, "") {
                        return Err(Error::invalid_input("desktop_document_not_empty"));
                    }
                    guard(hwnd)?;
                    if focus(hwnd)? != initial {
                        return Err(changed());
                    }
                    // Verify each bounded prefix inside this one signed
                    // operation. A bad prefix stops further typing; neither
                    // the observed text nor its digest leaves the service.
                    let deadline = text_action_deadline();
                    let (readback, dispatched) = dispatch_document_chunks(
                        &text,
                        |chunk| send_checked_text(hwnd, initial, chunk, deadline),
                        |prefix| {
                            settle_readback(
                                hwnd,
                                initial,
                                deadline,
                                || crate::windows_uia::read_focused_document(target),
                                |observed| document_matches(observed, prefix),
                            )
                        },
                    )?;
                    return Ok(serde_json::json!({
                        "operation":op,"status":"dispatched","verified":false,
                        "retry_allowed":false,"document_text_matches":readback == "matched",
                        "document_readback_status":readback,
                        "input_scalars_dispatched":dispatched,
                        "document_input_complete":dispatched == text.chars().count(),
                        "destination":path
                    }));
                }
                "save_as_document" => {
                    let text = document_text(input)?;
                    let path = desktop_path(input)?;
                    require_absent(&path)?;
                    let initial = focus(hwnd)?;
                    let observed = crate::windows_uia::read_focused_document(target)?;
                    if !document_matches(&observed, &text) {
                        return Err(Error::invalid_input("desktop_document_text_not_confirmed"));
                    }
                    guard(hwnd)?;
                    if focus(hwnd)? != initial {
                        return Err(changed());
                    }
                    // Only the fixed Save As chord, never arbitrary hotkeys or
                    // Ctrl+S (which could silently overwrite an existing file).
                    let release = [
                        virtual_key(0x53, KEYEVENTF_KEYUP),
                        virtual_key(VK_SHIFT, KEYEVENTF_KEYUP),
                        virtual_key(VK_CONTROL, KEYEVENTF_KEYUP),
                    ];
                    if send(&[
                        virtual_key(VK_CONTROL, 0),
                        virtual_key(VK_SHIFT, 0),
                        virtual_key(0x53, 0),
                        release[0],
                        release[1],
                        release[2],
                    ])
                    .is_err()
                    {
                        let _ = send(&release);
                        return Err(unknown());
                    }
                }
                "hover" => return hover(target, input, hwnd),
                "click" | "drag" => {
                    let mut area = RECT::default();
                    if unsafe { GetWindowRect(hwnd, &mut area) } == 0
                        || unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON)) } < 0
                    {
                        return Err(changed());
                    }
                    let start = point(input, &area, "x", "y")?;
                    let end = if op == "drag" {
                        Some(point(input, &area, "end_x", "end_y")?)
                    } else {
                        None
                    };
                    position(hwnd, start)?;
                    if let Some(end) = end {
                        send(&[button(MOUSEEVENTF_LEFTDOWN)])?;
                        let moved = (1..=32).try_for_each(|i| {
                            std::thread::sleep(std::time::Duration::from_millis(5));
                            position(
                                hwnd,
                                POINT {
                                    x: start.x + (end.x - start.x) * i / 32,
                                    y: start.y + (end.y - start.y) * i / 32,
                                },
                            )
                        });
                        send(&[button(MOUSEEVENTF_LEFTUP)])?;
                        moved.map_err(|_| unknown())?;
                    } else if send(&[button(MOUSEEVENTF_LEFTDOWN), button(MOUSEEVENTF_LEFTUP)])
                        .is_err()
                    {
                        send(&[button(MOUSEEVENTF_LEFTUP)])?;
                        return Err(unknown());
                    }
                }
                _ => return Err(invalid()),
            }
        }
        Ok(
            serde_json::json!({"status":"dispatched","verified":false,"retry_allowed":false,"operation":op}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn bounded_pointer_offsets_reject_outside_overflow_and_missing_coordinates() {
        let bounds = (-1920, -180, 0, 900);
        assert_eq!(
            bounded_screen_point(&json!({"x":0,"y":0}), bounds, "x", "y").ok(),
            Some((-1920, -180))
        );
        assert_eq!(
            bounded_screen_point(&json!({"x":1919,"y":1079}), bounds, "x", "y").ok(),
            Some((-1, 899))
        );
        for data in [
            json!({"x":1920,"y":0}),
            json!({"x":0,"y":1080}),
            json!({"x":-1,"y":0}),
            json!({"x":0}),
            json!({"x":0.5,"y":0}),
            json!({"x":2147483648u64,"y":0}),
        ] {
            assert!(bounded_screen_point(&data, bounds, "x", "y").is_err());
        }
        assert!(bounded_screen_point(
            &json!({"x":2,"y":0}),
            (i32::MAX - 1, 0, i32::MAX, 10),
            "x",
            "y"
        )
        .is_err());
    }

    #[test]
    fn bounded_document_text_and_readback_are_not_file_verification() {
        let text = "first\nПривет 👍\nlast";
        assert_eq!(
            document_text(&json!({"text":text.replace('\n',"\r\n")}))
                .ok()
                .as_deref(),
            Some(text)
        );
        for invalid_text in [
            "",
            "tab\tkey",
            "bare\rreturn",
            "esc\u{001b}",
            "nul\0char",
            &"x".repeat(257),
        ] {
            assert!(document_text(&json!({"text":invalid_text})).is_err());
        }
        assert!(document_matches("first\r\nПривет 👍\r\nlast\r\n", text));
        assert!(!document_matches("first\nwrong\nlast", text));
        assert!(!document_matches("old document", ""));
        assert!(!document_matches("first\nlast\n\n", "first\nlast"));
        assert!(saved_file_matches(
            "first\r\nПривет 👍\r\nlast".as_bytes(),
            text
        ));
        assert!(!saved_file_matches(
            "first\nПривет 👍\nlast\n".as_bytes(),
            text
        ));
        assert!(!saved_file_matches(&[0xff, 0xfe, 0x00], text));
        assert!(document_filename(&json!({"filename":"report-1.txt"})).is_ok());
        for name in [
            "../other.txt",
            "a\\b.txt",
            "a.txt:stream",
            "CON.txt",
            "a.exe",
            ".txt",
        ] {
            assert!(document_filename(&json!({"filename":name})).is_err());
        }
    }

    #[test]
    fn document_chunks_stop_at_unconfirmed_prefix_and_preserve_unicode() {
        let text = "123456789012345👍\nПривет 1234567890123456789";
        let sent = std::cell::RefCell::new(String::new());
        let observed = std::cell::Cell::new(0);
        let result = dispatch_document_chunks(
            text,
            |chunk| {
                sent.borrow_mut().push_str(chunk);
                Ok::<_, ()>(())
            },
            |prefix| {
                assert_eq!(&*sent.borrow(), prefix);
                observed.set(observed.get() + 1);
                Ok(if observed.get() == 1 {
                    "mismatch"
                } else {
                    "matched"
                })
            },
        );
        assert_eq!(result, Ok(("mismatch", 16)));
        assert_eq!(sent.into_inner(), "123456789012345👍");
        assert_eq!(observed.get(), 1);

        let sent = std::cell::RefCell::new(String::new());
        let result = dispatch_document_chunks(
            text,
            |chunk| {
                sent.borrow_mut().push_str(chunk);
                Ok::<_, ()>(())
            },
            |prefix| {
                assert_eq!(&*sent.borrow(), prefix);
                Ok("matched")
            },
        );
        assert_eq!(result, Ok(("matched", text.chars().count())));
        assert_eq!(sent.into_inner(), text);
        let sent = std::cell::Cell::new(0usize);
        let result = dispatch_document_chunks(
            text,
            |chunk| {
                sent.set(sent.get() + chunk.chars().count());
                Ok::<_, ()>(())
            },
            |_| Ok("unavailable"),
        );
        assert_eq!(result, Ok(("unavailable", 16)));
        assert_eq!(sent.get(), 16);
    }

    #[test]
    fn binds_approval_to_exact_command_and_short_lifetime() {
        let body = json!({"id":"one","time":100,"input":{"operation":"activate"}}).to_string();
        let secret = "b".repeat(64);
        let mut payload = json!({"body":body,"proof":compute_service_proof(&secret,&format!("window-control-v1/{body}"))});
        assert!(verify(&payload, "one", &secret, 101).is_ok());
        assert!(verify(&payload, "two", &secret, 101).is_err());
        assert!(verify(&payload, "one", &secret, 3101).is_err());
        payload["body"] = json!(body.replace("activate", "click"));
        assert!(verify(&payload, "one", &secret, 101).is_err());
        assert!(invoke(payload, None).is_err());
    }
}
