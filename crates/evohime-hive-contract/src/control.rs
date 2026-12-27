#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

//! Control-plane IPC contract between `evohime-core` / Electron shell and `evohime-hive-daemon`.

use serde::{Deserialize, Serialize};

/// Status snapshot served by the standalone `evohime-hive-daemon` over local IPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiveObservationSnapshot {
    /// Contract version of the status payload.
    pub schema_version: u32,
    /// Stable owner name for consumers that combine multiple runtime states.
    pub owner: String,
    /// `observing`, `waiting_for_limits`, `waiting_for_tasks`, `disabled`, or `sleeping` (`observation_failed`).
    pub status: String,
    /// Stable diagnostic reason, empty when an older daemon did not report it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// Whether the observation cycle is active.
    pub enabled: bool,
    /// Unix milliseconds at which the next observation cycle is expected.
    pub next_wake_at_ms: Option<i64>,
}

/// Default Windows named pipe path used for observation control queries.
pub const DEFAULT_HIVE_OBSERVATION_CONTROL_PIPE: &str = r"\\.\pipe\evohime-hive-observation";

/// Environment variable overriding the Windows named pipe path for observation control.
pub const HIVE_OBSERVATION_CONTROL_PIPE_ENV: &str = "EVOHIME_HIVE_CONTROL_PIPE";

/// Environment variable overriding the Unix socket path for observation control.
pub const HIVE_OBSERVATION_CONTROL_SOCKET_ENV: &str = "EVOHIME_HIVE_CONTROL_SOCKET";

/// Control request sent to the external `evohime-hive-daemon`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum HiveObservationControlRequest {
    /// Requests the current `HiveObservationSnapshot`.
    GetObservationStatus,
    /// Requests the full `HiveStateSnapshot` built by `evohime-hive-daemon`.
    GetHiveStateSnapshot,
    /// Wakes the autonomous observation loop immediately after a settings change.
    NotifySettingsChanged,
    /// Requests the current city-archipelago map.
    GetCityMap,
    /// Requests the current 2D Honeycomb world state (Plan 200).
    GetHoneycombWorld,
    /// Requests incremental Honeycomb mutation events since `from_revision`.
    GetHoneycombDelta {
        /// Last revision already applied by the client.
        from_revision: u64,
    },
    /// Dispatches a vehicle to deliver a delegated task to an agent cell.
    DispatchAgentTask {
        /// Delegated Hive role slug (e.g. `researcher`, `planner`, `implementer`).
        role: String,
        /// Short task topic used to match or spawn the target agent.
        topic: String,
    },
    /// Scoped presentation dispatch. Distinct from legacy so old daemons reject
    /// unknown commands instead of silently routing to their primary project.
    DispatchProjectAgentTask {
        /// Registered project identifier.
        project_id: String,
        /// Actual child execution identity.
        task_id: String,
        /// Delegated role.
        role: String,
        /// Human-readable topic, not an identity key.
        topic: String,
    },
    /// Scoped presentation return for the exact accepted child.
    CompleteProjectAgentTask {
        /// Registered project identifier.
        project_id: String,
        /// Actual child execution identity.
        task_id: String,
        /// Delegated role.
        role: String,
    },
    /// Scoped presentation of an attempted file operation by the exact child.
    ProjectAgentFileAccess {
        /// Registered project identifier.
        project_id: String,
        /// Actual child execution identity.
        task_id: String,
        /// Delegated role.
        role: String,
        /// Workspace-relative file path.
        file_path: String,
        /// Presentation kind of access.
        access_kind: String,
    },
    /// Polls whether a previously dispatched vehicle trip has arrived at its cell.
    PollTripArrival {
        /// Dispatched vehicle trip identifier returned by `DispatchAgentTask`.
        trip_id: String,
    },
    /// Dispatches a return vehicle from the agent cell back to the Queen Citadel
    /// carrying the stage result (`report`, `analysis`, `decision`).
    CompleteAgentTask {
        /// Delegated Hive role slug (e.g. `researcher`, `planner`, `implementer`).
        role: String,
        /// Short task topic used when dispatching the agent.
        topic: String,
    },
    /// Dispatches the agent's personal vehicle from its cell to a project module
    /// building and back. The agent's file tool call stays blocked until the
    /// round-trip arrival, so file contents are only known after the car returns.
    AgentFileAccess {
        /// Delegated Hive role slug matching the agent's sector role.
        role: String,
        /// Short task topic matching the delegated agent.
        topic: String,
        /// Relative path of the accessed file, used to pick the target module.
        file_path: String,
        /// Access kind (`read` or `write`); write trips render with a distinct marker.
        access_kind: String,
    },
}

/// Max UTF-8 bytes accepted for scoped visual task IDs. The active-agent
/// snapshot bounds identity at 128 characters; this conservative byte bound
/// guarantees that the full modern identity survives that projection.
pub const MAX_SCOPED_VISUAL_TASK_ID_BYTES: usize = 128;

/// Only an exact, untruncated task identity may bind a vehicle.
pub fn scoped_visual_task_id_fits_projection(task_id: &str) -> bool {
    !task_id.is_empty()
        && task_id.len() <= MAX_SCOPED_VISUAL_TASK_ID_BYTES
        && !task_id.chars().any(char::is_control)
}

/// Normalize only bounded workspace-relative presentation paths. This does
/// not resolve/read the file or attest tool success. The exact workspace
/// sentinel represents operations without a file target.
pub fn normalized_scoped_visual_file_path(raw: &str, access_kind: &str) -> Option<String> {
    if !matches!(access_kind, "read" | "write" | "exec")
        || raw.is_empty()
        || raw.len() > 1024
        || raw.trim() != raw
        || raw.chars().any(char::is_control)
        || raw.contains(':')
    {
        return None;
    }
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        return None;
    }
    if normalized == "workspace" {
        return Some(normalized);
    }
    let mut parts = Vec::new();
    for component in normalized.split('/') {
        match component {
            "" | "." => continue,
            ".." => return None,
            // Windows can normalize trailing dots/spaces in path components.
            // Suppress ambiguous presentation paths on every platform.
            _ if component.trim() != component || component.ends_with('.') => return None,
            _ => parts.push(component),
        }
    }
    let relative = parts.join("/");
    (!relative.is_empty() && relative != "workspace").then_some(relative)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_visual_identity_never_depends_on_truncated_snapshot_id() {
        assert!(scoped_visual_task_id_fits_projection(&"a".repeat(128)));
        assert!(!scoped_visual_task_id_fits_projection(&"a".repeat(129)));
        assert!(!scoped_visual_task_id_fits_projection(&"я".repeat(65)));
        assert!(!scoped_visual_task_id_fits_projection("task\nname"));
    }

    #[test]
    fn scoped_visual_path_rejects_private_or_unbounded_targets_and_unknown_kind() {
        for kind in ["read", "write", "exec"] {
            assert_eq!(
                normalized_scoped_visual_file_path("workspace", kind).as_deref(),
                Some("workspace")
            );
            assert_eq!(
                normalized_scoped_visual_file_path(r".\src\lib.rs", kind).as_deref(),
                Some("src/lib.rs")
            );
        }
        for path in [
            "/home/private/file",
            r"C:\Users\Private\file",
            r"\\server\share\file",
            "../file",
            "src/../file",
            r"src\..\file",
            "src/file:stream",
            "src/\nfile",
            "src/.. /file",
            "src/..../file",
            " src/file ",
            "",
            ".",
            "////",
            "./workspace",
            "workspace/",
        ] {
            assert!(
                normalized_scoped_visual_file_path(path, "read").is_none(),
                "{path:?}"
            );
        }
        assert!(normalized_scoped_visual_file_path(&"x".repeat(1025), "read").is_none());
        assert!(normalized_scoped_visual_file_path("src/lib.rs", "unknown").is_none());
    }

    #[test]
    fn scoped_visual_commands_cannot_be_mistaken_for_legacy_unscoped_requests() {
        let old =
            serde_json::json!({"command":"dispatch_agent_task","role":"researcher","topic":"Same"});
        assert!(matches!(
            serde_json::from_value::<HiveObservationControlRequest>(old).expect("old"),
            HiveObservationControlRequest::DispatchAgentTask { .. }
        ));
        let scoped = HiveObservationControlRequest::DispatchProjectAgentTask {
            project_id: "p".into(),
            task_id: "task".into(),
            role: "researcher".into(),
            topic: "Same".into(),
        };
        let encoded = serde_json::to_value(&scoped).expect("encode");
        assert_eq!(encoded["command"], "dispatch_project_agent_task");
        assert_eq!(
            serde_json::from_value::<HiveObservationControlRequest>(encoded).expect("decode"),
            scoped
        );
        assert!(
            serde_json::from_value::<HiveObservationControlRequest>(serde_json::json!({
                "command":"dispatch_project_agent_task","role":"researcher","topic":"Same"
            }))
            .is_err()
        );
    }

    #[test]
    fn observation_reason_is_additive_for_older_daemons() {
        let old = serde_json::json!({
            "schema_version": 1,
            "owner": "hive_observation",
            "status": "waiting_for_limits",
            "enabled": true,
            "next_wake_at_ms": 12345,
        });
        let mut status: HiveObservationSnapshot =
            serde_json::from_value(old.clone()).expect("legacy snapshot");
        assert!(status.reason.is_empty());
        assert_eq!(serde_json::to_value(&status).expect("encode"), old);
        status.reason = "configured_rpm_window".into();
        let encoded = serde_json::to_value(&status).expect("encode with reason");
        assert_eq!(encoded["reason"], "configured_rpm_window");
        assert_eq!(
            serde_json::from_value::<HiveObservationSnapshot>(encoded).expect("decode"),
            status
        );
    }
}
