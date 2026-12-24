//! Bounded Windows UI Automation observations and signed background toggles.

use crate::toggle_contract::ToggleRequest;
use crate::window_target::WindowTarget;
use evohime_service_contract::ServiceContractError;
use serde_json::Value;

#[cfg(not(windows))]
pub(crate) fn observe(
    _target: &WindowTarget,
    _session: Option<&str>,
) -> Result<Value, ServiceContractError> {
    Err(ServiceContractError::unavailable(
        "UI Automation requires Windows",
    ))
}

#[cfg(not(windows))]
pub(crate) fn execute_toggle(
    _request: &ToggleRequest,
    _session: &str,
) -> Result<Value, ServiceContractError> {
    Err(ServiceContractError::unavailable(
        "UI Automation requires Windows",
    ))
}

#[cfg(any(windows, test))]
const MAX_LABEL: usize = 160;

#[cfg(any(windows, test))]
#[derive(Debug, PartialEq, Eq)]
struct ToggleIdentity {
    kind: i32,
    label: String,
    bounds: (i32, i32, i32, i32),
}

#[cfg(any(windows, test))]
impl ToggleIdentity {
    fn new(kind: i32, label: &str, bounds: (i32, i32, i32, i32)) -> Option<Self> {
        let (left, top, right, bottom) = bounds;
        if !matches!(kind, 50000 | 50002)
            || label.trim().is_empty()
            || label.chars().count() > MAX_LABEL
            || left >= right
            || top >= bottom
        {
            return None;
        }
        Some(Self {
            kind,
            label: label.to_owned(),
            bounds,
        })
    }
}

#[cfg(windows)]
pub(crate) use platform::{execute_toggle, observe, read_focused_document, read_focused_save_edit};

#[cfg(windows)]
mod platform {
    use super::*;
    use crate::windows_observation::revalidate_target;
    use serde_json::json;
    use std::cell::RefCell;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Variant::{VariantClear, VARIANT, VT_BOOL};
    use windows::Win32::UI::Accessibility::{
        CUIAutomation8, IUIAutomation2, IUIAutomationElement, IUIAutomationTextPattern,
        IUIAutomationTogglePattern, IUIAutomationTreeWalker, IUIAutomationValuePattern,
        UIA_IsReadOnlyAttributeId, UIA_TextPatternId, UIA_TogglePatternId, UIA_ValuePatternId,
    };
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow};

    const MAX_NODES: usize = 96;
    const MAX_DEPTH: usize = 10;
    const TRANSACTION_TIMEOUT_MS: u32 = 500;
    const OBSERVATION_BUDGET: Duration = Duration::from_secs(3);
    const ACTION_TTL: Duration = Duration::from_secs(30);

    // Extract only an explicit boolean. UIA's mixed/not-supported sentinels
    // are not evidence of writability; release every returned VARIANT.
    fn readonly_attribute(mut value: VARIANT) -> Option<bool> {
        let result = unsafe {
            let inner = &*value.Anonymous.Anonymous;
            if inner.vt == VT_BOOL {
                match inner.Anonymous.boolVal.0 {
                    0 => Some(false),
                    -1 => Some(true),
                    _ => None,
                }
            } else {
                None
            }
        };
        let _ = unsafe { VariantClear(&mut value) };
        result
    }

    fn text_input_metadata(element: &IUIAutomationElement, deadline: Instant) -> Value {
        let remaining = || Instant::now() < deadline;
        let focusable = remaining()
            .then(|| unsafe { element.CurrentIsKeyboardFocusable() }.ok())
            .flatten()
            .map(|flag| flag.as_bool());
        let focused = remaining()
            .then(|| unsafe { element.CurrentHasKeyboardFocus() }.ok())
            .flatten()
            .map(|flag| flag.as_bool());
        let offscreen = remaining()
            .then(|| unsafe { element.CurrentIsOffscreen() }.ok())
            .flatten()
            .map(|flag| flag.as_bool());
        let mut value_read_only = None;
        let mut text_read_only = None;
        let mut text_read_only_ambiguous = false;
        if focusable == Some(true) && offscreen == Some(false) && remaining() {
            let value = unsafe {
                element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            }
            .ok();
            value_read_only = value
                .filter(|_| remaining())
                .and_then(|pattern| unsafe { pattern.CurrentIsReadOnly() }.ok())
                .map(|flag| flag.as_bool());
            let text = remaining()
                .then(|| {
                    unsafe {
                        element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                    }
                    .ok()
                })
                .flatten();
            let read_only_attribute = text
                .filter(|_| remaining())
                .and_then(|pattern| unsafe { pattern.DocumentRange() }.ok())
                .filter(|_| remaining())
                .and_then(|range| {
                    unsafe { range.GetAttributeValue(UIA_IsReadOnlyAttributeId) }.ok()
                });
            if let Some(attribute) = read_only_attribute {
                text_read_only = readonly_attribute(attribute);
                text_read_only_ambiguous = text_read_only.is_none();
            }
        }
        json!({"keyboard_focusable": focusable, "focused": focused, "offscreen": offscreen,
            "value_read_only": value_read_only, "text_read_only": text_read_only,
            "text_read_only_ambiguous": text_read_only_ambiguous})
    }

    // Read only the explicitly selected, foreground, writable Document or Save dialog Edit. This
    // stays in the service process: callers receive a match boolean, never text.
    // UIA failures or an ambiguous focus are not evidence of an empty document.
    pub(crate) fn read_focused_document(
        target: &WindowTarget,
    ) -> Result<String, ServiceContractError> {
        read_focused_text(target, 50030)
    }

    pub(crate) fn read_focused_save_edit(
        target: &WindowTarget,
    ) -> Result<String, ServiceContractError> {
        read_focused_text(target, 50004)
    }

    fn read_focused_text(target: &WindowTarget, kind: i32) -> Result<String, ServiceContractError> {
        let unavailable =
            || ServiceContractError::unavailable("desktop_document_readback_unavailable");
        revalidate_target(target)?;
        if unsafe { GetForegroundWindow() } as usize != target.handle() {
            return Err(unavailable());
        }
        let pid = i32::try_from(target.pid).map_err(|_| unavailable())?;
        let _apartment = ComApartment::enter()?;
        let automation: IUIAutomation2 =
            unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }
                .map_err(|_| unavailable())?;
        unsafe { automation.SetConnectionTimeout(TRANSACTION_TIMEOUT_MS) }
            .map_err(|_| unavailable())?;
        unsafe { automation.SetTransactionTimeout(TRANSACTION_TIMEOUT_MS) }
            .map_err(|_| unavailable())?;
        unsafe { automation.SetAutoSetFocus(false) }.map_err(|_| unavailable())?;
        let hwnd = HWND(target.handle() as *mut std::ffi::c_void);
        let root = unsafe { automation.ElementFromHandle(hwnd) }.map_err(|_| unavailable())?;
        if unsafe { root.CurrentProcessId() }.ok() != Some(pid)
            || unsafe { root.CurrentNativeWindowHandle() }.ok() != Some(hwnd)
        {
            return Err(unavailable());
        }
        let editor = unsafe { automation.GetFocusedElement() }.map_err(|_| unavailable())?;
        if unsafe { editor.CurrentProcessId() }.ok() != Some(pid)
            || unsafe { editor.CurrentControlType() }
                .ok()
                .map(|value| value.0)
                != Some(kind)
            || !matches!(unsafe { editor.CurrentIsPassword() }, Ok(flag) if !flag.as_bool())
            || !matches!(unsafe { editor.CurrentIsEnabled() }, Ok(flag) if flag.as_bool())
        {
            return Err(unavailable());
        }
        let rect = unsafe { editor.CurrentBoundingRectangle() }.map_err(|_| unavailable())?;
        if rect.left >= rect.right || rect.top >= rect.bottom {
            return Err(unavailable());
        }
        let deadline = Instant::now() + OBSERVATION_BUDGET;
        let metadata = text_input_metadata(&editor, deadline);
        if metadata["focused"] != true
            || metadata["keyboard_focusable"] != true
            || metadata["offscreen"] != false
            || metadata["value_read_only"] == true
            || metadata["text_read_only"] == true
            || metadata["text_read_only_ambiguous"] == true
            || (metadata["value_read_only"] != false && metadata["text_read_only"] != false)
        {
            return Err(unavailable());
        }
        let walker = unsafe { automation.ControlViewWalker() }.map_err(|_| unavailable())?;
        let mut current = editor.clone();
        let mut inside = false;
        for _ in 0..=MAX_DEPTH {
            if Instant::now() >= deadline
                || unsafe { current.CurrentProcessId() }.ok() != Some(pid)
                || !matches!(unsafe { current.CurrentIsPassword() }, Ok(flag) if !flag.as_bool())
            {
                return Err(unavailable());
            }
            if same_element(&automation, &root, &current) {
                inside = true;
                break;
            }
            current = unsafe { walker.GetParentElement(&current) }.map_err(|_| unavailable())?;
        }
        if !inside {
            return Err(unavailable());
        }
        let text = if kind == 50030 {
            let pattern = unsafe {
                editor.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            }
            .map_err(|_| unavailable())?;
            let range = unsafe { pattern.DocumentRange() }.map_err(|_| unavailable())?;
            // 256 Unicode scalars plus a possible paragraph delimiter.
            unsafe { range.GetText(520) }
                .map_err(|_| unavailable())?
                .to_string()
        } else {
            // Only a focused, non-password Edit of the exact selected Save
            // dialog is used; compare internally, never return the value.
            let pattern = unsafe {
                editor.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            }
            .map_err(|_| unavailable())?;
            unsafe { pattern.CurrentValue() }
                .map_err(|_| unavailable())?
                .to_string()
        };
        revalidate_target(target)?;
        let after = unsafe { automation.GetFocusedElement() }.map_err(|_| unavailable())?;
        let current_root =
            unsafe { automation.ElementFromHandle(hwnd) }.map_err(|_| unavailable())?;
        if Instant::now() >= deadline
            || unsafe { GetForegroundWindow() } as usize != target.handle()
            || !same_element(&automation, &editor, &after)
            || !same_element(&automation, &root, &current_root)
        {
            return Err(unavailable());
        }
        Ok(text)
    }

    // COM references are apartment-affine; stdio requests run serially.
    thread_local! {
        static LIVE: RefCell<Option<LiveObservation>> = const { RefCell::new(None) };
    }

    struct LiveToggle {
        index: usize,
        element: IUIAutomationElement,
        before: bool,
        identity: ToggleIdentity,
    }

    impl LiveToggle {
        fn matches_identity(&self) -> bool {
            let element = &self.element;
            let Ok(kind) = (unsafe { element.CurrentControlType() }) else {
                return false;
            };
            let Ok(rect) = (unsafe { element.CurrentBoundingRectangle() }) else {
                return false;
            };
            let bounds = (rect.left, rect.top, rect.right, rect.bottom);
            let Ok(name) = (unsafe { element.CurrentName() }) else {
                return false;
            };
            let current = ToggleIdentity::new(kind.0, &name.to_string(), bounds);
            current.as_ref() == Some(&self.identity)
        }
    }

    struct LiveObservation {
        token: String,
        session: String,
        deadline: Instant,
        target: WindowTarget,
        toggles: Vec<LiveToggle>,
        root: IUIAutomationElement,
        automation: IUIAutomation2,
        // Drop the COM interfaces before releasing the apartment.
        _apartment: ComApartment,
    }

    fn eligible_toggle(
        element: &IUIAutomationElement,
        pid: i32,
    ) -> Option<IUIAutomationTogglePattern> {
        if unsafe { element.CurrentProcessId() }.ok() != Some(pid)
            || !matches!(unsafe { element.CurrentIsPassword() }, Ok(flag) if !flag.as_bool())
            || !matches!(unsafe { element.CurrentIsEnabled() }, Ok(flag) if flag.as_bool())
            || !matches!(unsafe { element.CurrentIsOffscreen() }, Ok(flag) if !flag.as_bool())
        {
            return None;
        }
        let kind = unsafe { element.CurrentControlType() }.ok()?.0;
        if !matches!(kind, 50000 | 50002) {
            return None;
        }
        unsafe { element.GetCurrentPatternAs(UIA_TogglePatternId) }.ok()
    }

    fn toggle_state(pattern: &IUIAutomationTogglePattern) -> Option<bool> {
        match unsafe { pattern.CurrentToggleState() }.ok()?.0 {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    fn stale() -> ServiceContractError {
        ServiceContractError::invalid_input("stale or ineligible UI Automation action")
    }

    fn same_element(
        automation: &IUIAutomation2,
        left: &IUIAutomationElement,
        right: &IUIAutomationElement,
    ) -> bool {
        matches!(
            unsafe { automation.CompareElements(left, right) },
            Ok(equal) if equal.as_bool()
        )
    }

    fn same_root(live: &LiveObservation) -> bool {
        if revalidate_target(&live.target).is_err() {
            return false;
        }
        let hwnd = HWND(live.target.handle() as *mut std::ffi::c_void);
        let Ok(current) = (unsafe { live.automation.ElementFromHandle(hwnd) }) else {
            return false;
        };
        same_element(&live.automation, &live.root, &current)
    }

    fn inside_root(live: &LiveObservation, element: &IUIAutomationElement) -> bool {
        let Ok(walker) = (unsafe { live.automation.ControlViewWalker() }) else {
            return false;
        };
        let Ok(pid) = i32::try_from(live.target.pid) else {
            return false;
        };
        let mut current = element.clone();
        for _ in 0..=MAX_DEPTH {
            if unsafe { current.CurrentProcessId() }.ok() != Some(pid)
                || !matches!(unsafe { current.CurrentIsPassword() }, Ok(flag) if !flag.as_bool())
            {
                return false;
            }
            if same_element(&live.automation, &live.root, &current) {
                return true;
            }
            let Ok(parent) = (unsafe { walker.GetParentElement(&current) }) else {
                return false;
            };
            current = parent;
        }
        false
    }

    struct FocusState {
        foreground: usize,
        cursor: (i32, i32),
        element: IUIAutomationElement,
    }

    fn focus_state(automation: &IUIAutomation2) -> Option<FocusState> {
        let foreground = unsafe { GetForegroundWindow() };
        let mut cursor = POINT::default();
        if foreground.is_null() || unsafe { GetCursorPos(&mut cursor) } == 0 {
            return None;
        }
        Some(FocusState {
            foreground: foreground as usize,
            cursor: (cursor.x, cursor.y),
            element: unsafe { automation.GetFocusedElement() }.ok()?,
        })
    }

    fn focus_unchanged(automation: &IUIAutomation2, before: &FocusState) -> bool {
        let Some(after) = focus_state(automation) else {
            return false;
        };
        before.foreground == after.foreground
            && before.cursor == after.cursor
            && same_element(automation, &before.element, &after.element)
    }

    fn outcome(status: &str, observed: Option<bool>) -> Value {
        json!({
            "status": status,
            "confirmed": status == "confirmed",
            "observed_state": observed,
            "retry_allowed": false,
            "delivery_mode": "background_uia"
        })
    }

    pub(crate) fn execute_toggle(
        request: &ToggleRequest,
        session: &str,
    ) -> Result<Value, ServiceContractError> {
        let live = LIVE.with(|slot| {
            crate::toggle_contract::take_matching(&mut slot.borrow_mut(), |entry| {
                entry.token == request.observation && entry.session == session
            })
        });
        let live = live.ok_or_else(stale)?;
        // Consume before any native operation, including refusals.
        if Instant::now() >= live.deadline || !same_root(&live) {
            return Err(stale());
        }
        let entry = live
            .toggles
            .iter()
            .find(|entry| entry.index == request.node && entry.before == request.before)
            .ok_or_else(stale)?;
        let pid = i32::try_from(live.target.pid).map_err(|_| stale())?;
        if !inside_root(&live, &entry.element) {
            return Err(stale());
        }
        let pattern = eligible_toggle(&entry.element, pid).ok_or_else(stale)?;
        let before_focus = focus_state(&live.automation).ok_or_else(stale)?;
        if !entry.matches_identity()
            || toggle_state(&pattern) != Some(request.before)
            || !inside_root(&live, &entry.element)
            || !same_root(&live)
            || !focus_unchanged(&live.automation, &before_focus)
            || Instant::now() >= live.deadline
        {
            return Err(stale());
        }

        let _indicator = crate::control_indicator::ControlIndicator::begin(
            live.target.handle() as windows_sys::Win32::Foundation::HWND
        )?;
        // Reconfirm the one-use observation after the visible warning.
        if Instant::now() >= live.deadline
            || !entry.matches_identity()
            || toggle_state(&pattern) != Some(request.before)
            || !inside_root(&live, &entry.element)
            || !same_root(&live)
            || !focus_unchanged(&live.automation, &before_focus)
        {
            return Err(stale());
        }

        // Exactly one native call. No global input or automatic retry.
        if unsafe { pattern.Toggle() }.is_err() {
            return Ok(outcome("unknown_outcome", None));
        }
        if !same_root(&live) || !inside_root(&live, &entry.element) {
            return Ok(outcome("unknown_outcome", None));
        }
        if !focus_unchanged(&live.automation, &before_focus) {
            return Ok(outcome("unknown_outcome", None));
        }
        let observed = eligible_toggle(&entry.element, pid)
            .as_ref()
            .and_then(toggle_state);
        // Provider calls during readback can change the target or focus.
        // Never confirm an effect on an element that has since left the window.
        if !entry.matches_identity()
            || !inside_root(&live, &entry.element)
            || !same_root(&live)
            || !focus_unchanged(&live.automation, &before_focus)
        {
            return Ok(outcome("unknown_outcome", None));
        }
        let status = crate::toggle_contract::verification_status(request, observed);
        Ok(outcome(status, observed))
    }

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
        toggles: Vec<LiveToggle>,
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
            let control_type = unsafe { element.CurrentControlType() }
                .ok()
                .map(|kind| kind.0);
            // Edit, Document and unknown controls may expose user content.
            let name = if control_type.is_some_and(|kind| !matches!(kind, 50004 | 50030)) {
                unsafe { element.CurrentName() }
                    .ok()
                    .map(|name| name.to_string())
                    .map(|text| text.chars().take(MAX_LABEL + 1).collect::<String>())
            } else {
                None
            };
            let enabled = unsafe { element.CurrentIsEnabled() }
                .ok()
                .map(|flag| flag.as_bool());
            let rect = unsafe { element.CurrentBoundingRectangle() }.ok();
            let bounds = rect.as_ref().map(|rect| {
                json!({
                    "left": rect.left, "top": rect.top,
                    "right": rect.right, "bottom": rect.bottom
                })
            });
            let text_input = if matches!(control_type, Some(50004 | 50030))
                && enabled == Some(true)
                && rect
                    .as_ref()
                    .is_some_and(|r| r.left < r.right && r.top < r.bottom)
            {
                text_input_metadata(element, self.deadline)
            } else {
                Value::Null
            };
            let id = self.nodes.len();
            // Derive authority from the exact sample, never from a second capture.
            let state = rect.and_then(|rect| {
                let area = (rect.left, rect.top, rect.right, rect.bottom);
                let label = name.as_deref()?;
                let identity = ToggleIdentity::new(control_type?, label, area)?;
                let before = toggle_state(&eligible_toggle(element, self.pid)?)?;
                self.toggles.push(LiveToggle {
                    index: id,
                    element: element.clone(),
                    before,
                    identity,
                });
                Some(before)
            });
            let name = name.map(|text| text.chars().take(MAX_LABEL).collect::<String>());
            self.nodes.push(json!({
                "index": id, "parent": parent, "depth": depth,
                "control_type": control_type, "name": name, "enabled": enabled,
                "physical_screen_bounds": bounds, "toggle_state": state, "text_input": text_input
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

    pub(crate) fn observe(
        target: &WindowTarget,
        session: Option<&str>,
    ) -> Result<Value, ServiceContractError> {
        LIVE.with(|slot| {
            let _ = slot.borrow_mut().take();
        });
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
        unsafe { automation.SetConnectionTimeout(TRANSACTION_TIMEOUT_MS) }.map_err(|_| {
            ServiceContractError::unavailable("UIA connection timeout setup failed")
        })?;
        unsafe { automation.SetTransactionTimeout(TRANSACTION_TIMEOUT_MS) }.map_err(|_| {
            ServiceContractError::unavailable("UIA transaction timeout setup failed")
        })?;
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
            toggles: Vec::new(),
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
        let token = if let Some(session) = session {
            if snapshot.toggles.is_empty() {
                None
            } else {
                let token = evohime_service_contract::generate_handshake_nonce()?;
                drop(current);
                drop(walker);
                let live = LiveObservation {
                    token: token.clone(),
                    session: session.to_owned(),
                    deadline: Instant::now() + ACTION_TTL,
                    target: target.clone(),
                    toggles: snapshot.toggles,
                    root,
                    automation,
                    _apartment,
                };
                LIVE.with(|slot| {
                    *slot.borrow_mut() = Some(live);
                });
                Some(token)
            }
        } else {
            None
        };
        Ok(json!({
            "status": "bounded_sample",
            "window": target,
            "nodes": snapshot.nodes,
            "observation": token,
            "action_ttl_ms": if token.is_some() { 30_000 } else { 0 },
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
    fn recycled_toggle_requires_a_fresh_sample() {
        let area = (-50, 0, -10, 20);
        let sample = super::ToggleIdentity::new(50002, "A", area);
        assert!(sample.is_some());
        assert_ne!(sample, super::ToggleIdentity::new(50002, "B", area));
        assert_ne!(sample, super::ToggleIdentity::new(50000, "A", area));
        let moved = (-49, 0, -9, 20);
        assert_ne!(sample, super::ToggleIdentity::new(50002, "A", moved));
        assert!(super::ToggleIdentity::new(50002, " ", area).is_none());
        assert!(super::ToggleIdentity::new(50002, "A", (1, 0, 1, 2)).is_none());
        let long = "X".repeat(161);
        assert!(super::ToggleIdentity::new(50002, &long, area).is_none());
    }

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
