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
    fn changed() -> Error {
        Error::unavailable(
            "desktop target or focus changed; inspect again before any further action",
        )
    }
    fn unknown() -> Error {
        Error::unavailable("desktop_unknown_effect_do_not_retry")
    }
    fn guard(hwnd: HWND) -> Result<(), Error> {
        // SAFETY: these queries take a current window handle or a virtual key, no borrowed pointers.
        unsafe {
            if GetForegroundWindow() != hwnd
                || IsWindowVisible(hwnd) == 0
                || IsIconic(hwnd) != 0
                || [VK_ESCAPE, VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
                    .iter()
                    .any(|k| GetAsyncKeyState(i32::from(*k)) < 0)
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
        let offset = |name: &str| {
            input[name]
                .as_u64()
                .and_then(|n| i32::try_from(n).ok())
                .ok_or_else(invalid)
        };
        let x = area.left.checked_add(offset(x)?).ok_or_else(invalid)?;
        let y = area.top.checked_add(offset(y)?).ok_or_else(invalid)?;
        if x >= area.right || y >= area.bottom {
            return Err(invalid());
        }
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

    pub(super) fn run(target: &WindowTarget, input: &Value) -> Result<Value, Error> {
        crate::windows_observation::revalidate_target(target)?;
        let hwnd = target.handle() as HWND;
        let op = input["operation"].as_str().ok_or_else(invalid)?;
        if op == "activate" {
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
                    for ch in text.chars() {
                        guard(hwnd).map_err(|_| unknown())?;
                        if focus(hwnd).map_err(|_| unknown())? != initial {
                            return Err(unknown());
                        }
                        let mut units = [0u16; 2];
                        let events = ch
                            .encode_utf16(&mut units)
                            .iter()
                            .flat_map(|u| [key(*u, 0), key(*u, KEYEVENTF_KEYUP)])
                            .collect::<Vec<_>>();
                        send(&events)?;
                    }
                }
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
