//! Bounded Windows UI Automation observations. No input is dispatched here.

use crate::window_target::WindowTarget;
use evohime_service_contract::ServiceContractError;
use serde_json::Value;

#[cfg(not(windows))]
pub(crate) fn observe(_target: &WindowTarget) -> Result<Value, ServiceContractError> {
    Err(ServiceContractError::unavailable(
        "UI Automation requires Windows",
    ))
}

#[cfg(windows)]
pub(crate) use platform::observe;

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::windows_observation::revalidate_target;
    use serde_json::json;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation8, IUIAutomation2, IUIAutomationElement, IUIAutomationTreeWalker,
    };

    const MAX_NODES: usize = 96;
    const MAX_DEPTH: usize = 10;
    const MAX_LABEL: usize = 160;
    const TRANSACTION_TIMEOUT_MS: u32 = 500;
    const OBSERVATION_BUDGET: Duration = Duration::from_secs(3);

    struct ComApartment;

    impl ComApartment {
        fn enter() -> Result<Self, ServiceContractError> {
            // SAFETY: this synchronous call owns its COM initialization.
            // A successful S_FALSE also requires the matching CoUninitialize.
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
                .ok()
                .map_err(|_| ServiceContractError::unavailable("UI Automation COM unavailable"))?;
            Ok(Self)
        }
    }

    impl Drop for ComApartment {
        fn drop(&mut self) {
            // SAFETY: only constructed after successful initialization, on
            // this same thread; all interface objects are dropped first.
            unsafe { CoUninitialize() };
        }
    }

    struct Snapshot {
        nodes: Vec<Value>,
        visited: usize,
        truncated: bool,
        skipped: usize,
        deadline: Instant,
        pid: i32,
    }

    impl Snapshot {
        fn exhausted(&self) -> bool {
            self.visited >= MAX_NODES || Instant::now() >= self.deadline
        }

        fn visit(
            &mut self,
            walker: &IUIAutomationTreeWalker,
            element: &IUIAutomationElement,
            parent: Option<usize>,
            depth: usize,
        ) {
            if self.exhausted() {
                self.truncated = true;
                return;
            }
            self.visited += 1;
            // Do not traverse into another process or a password control.
            // Unknown password status is handled as sensitive, not as false.
            let pid = unsafe { element.CurrentProcessId() };
            let password = unsafe { element.CurrentIsPassword() };
            if pid.ok() != Some(self.pid) || !matches!(password, Ok(flag) if !flag.as_bool()) {
                self.skipped += 1;
                return;
            }
            let control_type = unsafe { element.CurrentControlType() }.ok().map(|kind| kind.0);
            // Edit, Document and unknown controls may expose user content.
            let name = if control_type.is_some_and(|kind| !matches!(kind, 50004 | 50030)) {
                unsafe { element.CurrentName() }
                    .ok()
                    .map(|name| name.to_string().chars().take(MAX_LABEL).collect::<String>())
            } else {
                None
            };
            let enabled = unsafe { element.CurrentIsEnabled() }.ok().map(|flag| flag.as_bool());
            let bounds = unsafe { element.CurrentBoundingRectangle() }.ok().map(|rect| {
                json!({
                    "left": rect.left, "top": rect.top,
                    "right": rect.right, "bottom": rect.bottom
                })
            });
            let id = self.nodes.len();
            self.nodes.push(json!({
                "index": id, "parent": parent, "depth": depth,
                "control_type": control_type, "name": name, "enabled": enabled,
                "physical_screen_bounds": bounds
            }));
            if depth >= MAX_DEPTH || self.exhausted() {
                self.truncated = true;
                return;
            }
            // UIA wrappers return an error for a missing next element as well
            // as some provider failures. This is a sample, never a proof of
            // completeness or a source of actionable element references.
            let mut next = unsafe { walker.GetFirstChildElement(element) }.ok();
            while let Some(child) = next {
                if self.exhausted() {
                    self.truncated = true;
                    break;
                }
                self.visit(walker, &child, Some(id), depth + 1);
                if self.exhausted() {
                    self.truncated = true;
                    break;
                }
                next = unsafe { walker.GetNextSiblingElement(&child) }.ok();
            }
        }
    }

    pub(crate) fn observe(target: &WindowTarget) -> Result<Value, ServiceContractError> {
        revalidate_target(target)?;
        let pid = i32::try_from(target.pid)
            .map_err(|_| ServiceContractError::invalid_input("UI Automation process id invalid"))?;
        let _apartment = ComApartment::enter()?;
        // SAFETY: COM is initialized on the current thread. The UIA client
        // is in-process; provider RPCs are subject to configured timeouts.
        let automation: windows::core::Result<IUIAutomation2> =
            unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) };
        let automation = automation
            .map_err(|_| ServiceContractError::unavailable("UI Automation client unavailable"))?;
        unsafe { automation.SetConnectionTimeout(TRANSACTION_TIMEOUT_MS) }
            .map_err(|_| ServiceContractError::unavailable("UIA connection timeout setup failed"))?;
        unsafe { automation.SetTransactionTimeout(TRANSACTION_TIMEOUT_MS) }
            .map_err(|_| ServiceContractError::unavailable("UIA transaction timeout setup failed"))?;
        unsafe { automation.SetAutoSetFocus(false) }
            .map_err(|_| ServiceContractError::unavailable("UIA focus setup failed"))?;
        let hwnd = HWND(target.handle() as *mut std::ffi::c_void);
        let root = unsafe { automation.ElementFromHandle(hwnd) }
            .map_err(|_| ServiceContractError::unavailable("UI Automation root unavailable"))?;
        if unsafe { root.CurrentProcessId() }.ok() != Some(pid)
            || unsafe { root.CurrentNativeWindowHandle() }.ok() != Some(hwnd)
        {
            return Err(ServiceContractError::invalid_input(
                "UI Automation target changed",
            ));
        }
        let walker = unsafe { automation.ControlViewWalker() }
            .map_err(|_| ServiceContractError::unavailable("UI Automation walker unavailable"))?;
        let mut snapshot = Snapshot {
            nodes: Vec::new(),
            visited: 0,
            truncated: false,
            skipped: 0,
            deadline: Instant::now() + OBSERVATION_BUDGET,
            pid,
        };
        snapshot.visit(&walker, &root, None, 0);
        revalidate_target(target)?;
        let current = unsafe { automation.ElementFromHandle(hwnd) }
            .map_err(|_| ServiceContractError::unavailable("UI Automation root unavailable"))?;
        if !matches!(
            unsafe { automation.CompareElements(&root, &current) },
            Ok(equal) if equal.as_bool()
        ) || snapshot.nodes.is_empty()
        {
            return Err(ServiceContractError::unavailable(
                "UI Automation observation unavailable or stale",
            ));
        }
        Ok(json!({
            "status": "bounded_sample",
            "window": target,
            "nodes": snapshot.nodes,
            "truncated": snapshot.truncated,
            "skipped": snapshot.skipped,
            "action_authority": false,
            "complete_tree": false,
            "sensitive": true,
            "persistence": "ephemeral_only"
        }))
    }
}

#[cfg(test)]
mod tests {
    use crate::ComputerUseService;
    use evohime_service_contract::{ServiceErrorCode, ServiceHandler};
    use serde_json::json;

    #[test]
    fn malformed_target_fails_before_uia_access() {
        let error = ComputerUseService::new()
            .invoke("computer_use.observe_window", json!({"hwnd": "0"}), None)
            .expect_err("missing identity");
        assert_eq!(error.code, ServiceErrorCode::InvalidInput);
    }

    #[cfg(not(windows))]
    #[test]
    fn no_fake_uia_tree_on_unsupported_platform() {
        let error = ComputerUseService::new()
            .invoke(
                "computer_use.observe_window",
                json!({
                    "hwnd": "a1", "pid": 42, "thread_id": 8,
                    "process_start_filetime": "123456",
                    "bounds": {"left": 0, "top": 0, "right": 100, "bottom": 80},
                    "dpi": 96
                }),
                None,
            )
            .expect_err("native observation unsupported");
        assert_eq!(error.code, ServiceErrorCode::Unavailable);
    }
}
