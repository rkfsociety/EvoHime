//! Strict, read-only window selection contract. A candidate is not an action token.

use evohime_service_contract::ServiceContractError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Bounds {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WindowTarget {
    hwnd: String,
    pub(crate) pid: u32,
    thread_id: u32,
    process_start_filetime: String,
    bounds: Bounds,
    dpi: u32,
    // Window captions are untrusted, mutable display metadata, not identity.
    #[serde(default, skip_serializing)]
    title: Option<String>,
}

impl WindowTarget {
    pub(crate) fn parse(payload: Value) -> Result<Self, ServiceContractError> {
        let target: Self = serde_json::from_value(payload)
            .map_err(|_| ServiceContractError::invalid_input("invalid window candidate"))?;
        let hwnd = usize::from_str_radix(&target.hwnd, 16).ok();
        let start = target.process_start_filetime.parse::<u64>().ok();
        if hwnd.filter(|value| *value != 0).is_none()
            || start.filter(|value| *value != 0).is_none()
            || target.pid == 0
            || target.thread_id == 0
            || target.dpi == 0
            || target.hwnd.len() > 16
            || target.process_start_filetime.len() > 20
            || target.bounds.left >= target.bounds.right
            || target.bounds.top >= target.bounds.bottom
            || target
                .title
                .as_ref()
                .is_some_and(|title| title.len() > 1024)
        {
            return Err(ServiceContractError::invalid_input(
                "invalid window candidate",
            ));
        }
        Ok(target)
    }

    #[cfg(windows)]
    pub(crate) fn handle(&self) -> usize {
        // parse has already validated this as a nonzero native pointer width.
        usize::from_str_radix(&self.hwnd, 16).unwrap_or_default()
    }

    #[cfg(any(windows, test))]
    pub(crate) fn matches_candidate(&self, current: &Value) -> bool {
        let Ok(current) = Self::parse(current.clone()) else {
            return false;
        };
        self.hwnd == current.hwnd
            && self.pid == current.pid
            && self.thread_id == current.thread_id
            && self.process_start_filetime == current.process_start_filetime
            && self.bounds == current.bounds
            && self.dpi == current.dpi
    }
}

pub(crate) fn observation_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["hwnd", "pid", "thread_id", "process_start_filetime", "bounds", "dpi"],
        "properties": {
            "hwnd": {"type": "string", "maxLength": 16},
            "pid": {"type": "integer", "minimum": 1},
            "thread_id": {"type": "integer", "minimum": 1},
            "process_start_filetime": {"type": "string", "maxLength": 20},
            "bounds": {
                "type": "object",
                "additionalProperties": false,
                "required": ["left", "top", "right", "bottom"],
                "properties": {
                    "left": {"type": "integer"}, "top": {"type": "integer"},
                    "right": {"type": "integer"}, "bottom": {"type": "integer"}
                }
            },
            "dpi": {"type": "integer", "minimum": 1},
            "title": {"type": "string", "maxLength": 255}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate() -> Value {
        json!({
            "hwnd": "a1", "pid": 42, "thread_id": 8, "process_start_filetime": "123456",
            "bounds": {"left": -10, "top": 0, "right": 100, "bottom": 80},
            "dpi": 144, "title": "test window"
        })
    }

    #[test]
    fn selection_is_strict_and_rejects_stale_geometry_identity_or_extra_actions() {
        let original = candidate();
        let target = WindowTarget::parse(original.clone()).expect("valid candidate");
        assert!(target.matches_candidate(&original));
        for (field, changed) in [
            ("pid", json!(43)),
            ("thread_id", json!(9)),
            ("process_start_filetime", json!("123457")),
            ("hwnd", json!("a2")),
            ("dpi", json!(96)),
            (
                "bounds",
                json!({"left": 0, "top": 0, "right": 100, "bottom": 80}),
            ),
        ] {
            let mut stale = original.clone();
            stale[field] = changed;
            assert!(!target.matches_candidate(&stale), "{field}");
        }
        let mut bad = original;
        bad["click"] = json!(true);
        assert!(WindowTarget::parse(bad).is_err());
    }

    #[test]
    fn mutable_title_does_not_authorize_or_invalidate_identity() {
        let mut current = candidate();
        let target = WindowTarget::parse(current.clone()).expect("valid candidate");
        current["title"] = json!("changed");
        assert!(target.matches_candidate(&current));
        let serialized = serde_json::to_value(target).expect("serializable");
        assert!(serialized["title"].is_null());
    }
}
