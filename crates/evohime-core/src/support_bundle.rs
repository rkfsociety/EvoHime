//! Core-owned, bounded diagnostics snapshot contract.
//!
//! The snapshot is deliberately ephemeral. It contains only typed health
//! results and selected run references; Electron main owns archive assembly.

use serde::Serialize;
use sha2::{Digest, Sha256};

pub const SCHEMA_VERSION: u32 = 2;
pub const MAX_ID_CHARS: usize = 128;
pub const MAX_EVENTS: u32 = 200;
pub const MAX_LOG_BYTES: u32 = 64 * 1024;

#[derive(Debug, Clone, Serialize)]
pub struct SnapshotResult {
    pub schema_version: u32,
    pub scope: &'static str,
    pub conversation_id: String,
    pub run_id: String,
    pub health: Vec<HealthResult>,
    pub selected_run: SelectedRun,
    pub bounds: Bounds,
    pub redaction: RedactionSummary,
    pub issue_draft: String,
    pub snapshot_hash: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HealthResult {
    pub id: String,
    pub status: String,
    pub reason_code: String,
    pub safe_summary: String,
    pub remediation_hint: Option<String>,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SelectedRun {
    pub selected: bool,
    pub conversation_id: String,
    pub run_id: String,
    pub run_status: String,
    pub context_status: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct Bounds {
    pub max_event_count: u32,
    pub max_log_bytes: u32,
    pub events_included: u32,
    pub logs_included: bool,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RedactionSummary {
    pub rules_version: &'static str,
    pub total_matches: u32,
    pub blocked_sections: Vec<&'static str>,
    pub raw_payloads_included: bool,
}

pub fn validate_id(value: &str) -> Result<(), &'static str> {
    if value.chars().count() > MAX_ID_CHARS {
        return Err("id_too_long");
    }
    if value.chars().any(|c| c.is_control()) {
        return Err("id_contains_control");
    }
    Ok(())
}

/// Formats bounded registry identifiers for a support snapshot without paths or tool payloads.
pub(crate) fn tool_availability_details(tools: &crate::doctor::ToolsProbe) -> String {
    fn names(values: &[String]) -> String {
        values
            .iter()
            .filter(|name| {
                !name.is_empty()
                    && name.len() <= 64
                    && !["secret", "token", "password", "bearer", "sk-"]
                        .iter()
                        .any(|marker| name.to_ascii_lowercase().contains(marker))
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
            })
            .take(8)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    }
    let issues = tools
        .manifest_issues
        .iter()
        .filter_map(|issue| {
            let (name, reason) = issue.split_once(": ")?;
            let safe_name = names(&[name.to_owned()]);
            if safe_name.is_empty() {
                return None;
            }
            let code = match reason {
                "read-only effect with write permission" => "permission_effect_mismatch",
                "idempotent retry class on a mutating tool" => "retry_effect_mismatch",
                _ => "invalid_manifest",
            };
            Some(format!("{safe_name}:{code}"))
        })
        .take(8)
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "degraded=[{}]; unavailable=[{}]; missing_programs=[{}]; manifest_issues=[{}]",
        names(&tools.degraded_tool_names),
        names(&tools.unavailable_tools),
        names(&tools.missing_dependencies),
        issues
    )
}

pub fn build_snapshot(
    doctor_json: &[u8],
    conversation_id: String,
    run_id: String,
    run_status: String,
    max_event_count: u32,
    max_log_bytes: u32,
    duration_ms: u64,
) -> Result<Vec<u8>, String> {
    validate_id(&conversation_id).map_err(str::to_owned)?;
    validate_id(&run_id).map_err(str::to_owned)?;
    if max_event_count > MAX_EVENTS || max_log_bytes > MAX_LOG_BYTES {
        return Err("limit_exceeded".into());
    }
    let doctor: serde_json::Value =
        serde_json::from_slice(doctor_json).map_err(|_| "invalid_doctor_report".to_owned())?;
    let health = doctor
        .get("checks")
        .and_then(serde_json::Value::as_array)
        .map(|checks| {
            checks
                .iter()
                .take(16)
                .map(|check| HealthResult {
                    id: check
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                        .to_owned(),
                    status: map_status(
                        check
                            .get("status")
                            .and_then(|v| v.as_str())
                            .unwrap_or("SKIPPED"),
                    ),
                    reason_code: reason_code(check),
                    safe_summary: bounded(
                        check
                            .get("summary")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Проверка недоступна"),
                        256,
                    ),
                    remediation_hint: check
                        .get("action")
                        .and_then(|v| v.as_str())
                        .map(|v| bounded(v, 256)),
                    duration_ms,
                    details: if check.get("id").and_then(serde_json::Value::as_str) == Some("tools")
                    {
                        check
                            .get("details")
                            .and_then(serde_json::Value::as_str)
                            .map(|value| bounded(value, 1024))
                    } else {
                        None
                    },
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let selected = !conversation_id.is_empty() || !run_id.is_empty();
    let selected_run = SelectedRun {
        selected,
        conversation_id: conversation_id.clone(),
        run_id: run_id.clone(),
        run_status,
        context_status: if selected {
            "metadata_only"
        } else {
            "application_only"
        },
    };
    let draft = issue_draft(&health);
    let result = SnapshotResult {
        schema_version: SCHEMA_VERSION,
        scope: if selected {
            "selected_run"
        } else {
            "application"
        },
        conversation_id,
        run_id,
        health,
        selected_run,
        bounds: Bounds {
            max_event_count,
            max_log_bytes,
            events_included: 0,
            logs_included: false,
            truncated: false,
        },
        redaction: RedactionSummary {
            rules_version: "sensitive-data-guardrails-v1",
            total_matches: 0,
            blocked_sections: vec![
                "credentials",
                "raw_prompts",
                "workspace_files",
                "tool_payloads",
            ],
            raw_payloads_included: false,
        },
        issue_draft: draft,
        snapshot_hash: String::new(),
    };
    let mut bytes = serde_json::to_vec(&result).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    hash.update(&bytes);
    let digest = hex::encode(hash.finalize());
    let mut value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    value["snapshot_hash"] = serde_json::Value::String(digest);
    bytes = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
    if bytes.len() > 256 * 1024 {
        return Err("snapshot_too_large".into());
    }
    Ok(bytes)
}

fn map_status(value: &str) -> String {
    match value {
        "OK" => "PASS",
        "BLOCKED" => "FAIL",
        "WARN" => "WARN",
        "FAIL" => "FAIL",
        _ => "SKIPPED",
    }
    .into()
}

fn reason_code(check: &serde_json::Value) -> String {
    check
        .get("id")
        .and_then(|v| v.as_str())
        .map(|id| format!("health.{id}"))
        .unwrap_or_else(|| "health.unknown".into())
}

fn bounded(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

fn issue_draft(health: &[HealthResult]) -> String {
    let failures = health.iter().filter(|item| item.status == "FAIL").count();
    let warnings = health.iter().filter(|item| item.status == "WARN").count();
    format!("### Problem\nEvoHime diagnostics snapshot: {failures} failed health checks, {warnings} warnings.\n\n### Environment\nSee manifest and redacted health section.\n\n### Reproduction context\nOnly bounded metadata references are included.\n\n### Error classes\nTyped health result codes are listed in health.json.\n\n### Diagnostics\nRaw prompts, files, credentials and tool payloads are excluded.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_is_bounded_and_secret_free() {
        let bytes = build_snapshot(
            br#"{"checks":[{"id":"storage","status":"OK","summary":"safe","action":"none"}]}"#,
            "conv-1".into(),
            "run-1".into(),
            "failed".into(),
            20,
            100,
            3,
        )
        .unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("\"schema_version\":2"));
        assert!(text.contains("PASS"));
        assert!(!text.contains("secret"));
        assert!(text.contains("\"raw_payloads_included\":false"));
    }

    #[test]
    fn tool_details_include_only_bounded_registry_identifiers() {
        let tools = crate::doctor::ToolsProbe {
            degraded_tool_names: vec!["shell".into(), "private/path".into()],
            unavailable_tools: vec!["archive_read".into()],
            missing_dependencies: vec!["zip".into()],
            manifest_issues: vec![
                "read: read-only effect with write permission".into(),
                "private/path: secret value".into(),
            ],
            ..Default::default()
        };
        let details = tool_availability_details(&tools);
        assert!(details.contains("degraded=[shell]"));
        assert!(details.contains("unavailable=[archive_read]"));
        assert!(details.contains("missing_programs=[zip]"));
        assert!(details.contains("manifest_issues=[read:permission_effect_mismatch]"));
        assert!(!details.contains("secret"));
        assert!(!details.contains("private"));

        let report = serde_json::json!({"checks": [
            {"id": "tools", "status": "WARN", "details": details},
            {"id": "storage", "status": "OK", "details": "private"}
        ]});
        let bytes = build_snapshot(
            &serde_json::to_vec(&report).unwrap(),
            String::new(),
            String::new(),
            String::new(),
            0,
            0,
            0,
        )
        .unwrap();
        let snapshot: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(snapshot["health"][0]["details"], details);
        assert!(snapshot["health"][1].get("details").is_none());
    }

    #[test]
    fn issue_draft_reports_warnings() {
        let bytes = build_snapshot(
            br#"{"checks":[{"id":"recovery","status":"WARN","summary":"RESUMABLE","action":"check"},{"id":"storage","status":"OK","summary":"safe","action":"none"}]}"#,
            String::new(),
            String::new(),
            String::new(),
            0,
            0,
            0,
        )
        .unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("0 failed health checks, 1 warnings"));
        assert!(text.contains("RESUMABLE"));
    }

    #[test]
    fn blocked_checks_are_failed_not_skipped() {
        let bytes = build_snapshot(
            br#"{"checks":[{"id":"storage","status":"BLOCKED","summary":"unavailable"},{"id":"pipe","status":"SKIPPED","summary":"not checked"}]}"#,
            String::new(),
            String::new(),
            String::new(),
            0,
            0,
            0,
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["health"][0]["status"], "FAIL");
        assert_eq!(value["health"][1]["status"], "SKIPPED");
        assert!(value["issue_draft"]
            .as_str()
            .unwrap()
            .contains("1 failed health checks"));
    }

    #[test]
    fn limits_and_control_ids_fail_closed() {
        assert_eq!(
            build_snapshot(
                br#"{"checks":[]}"#,
                "bad\n".into(),
                String::new(),
                String::new(),
                0,
                0,
                0
            )
            .unwrap_err(),
            "id_contains_control"
        );
        assert_eq!(
            build_snapshot(
                br#"{"checks":[]}"#,
                String::new(),
                String::new(),
                String::new(),
                MAX_EVENTS + 1,
                0,
                0
            )
            .unwrap_err(),
            "limit_exceeded"
        );
    }
}
