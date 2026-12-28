//! Narrow signed local-assistant schedule inventory and non-destructive lifecycle.
//!
//! The caller authenticates the connection and verifies the selected registered
//! project while retaining the settings and database guards. No raw commands,
//! presets, prompt bodies, or provider credentials leave this boundary.

use evohime_local_storage::automation_store as schedules;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;

const MAX_ROWS: u32 = 128;
const MAX_CONNECTION_RECEIPTS: u32 = 128;
const MAX_RECEIPTS: u32 = 4096;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetScheduleEnabled {
    schedule_id: String,
    expected_revision: String,
    enabled: bool,
}

fn bounded_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.'))
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn canonical(path: &str) -> Result<PathBuf, &'static str> {
    let path = std::fs::canonicalize(path).map_err(|_| "project_not_available")?;
    if !path.is_dir() {
        return Err("project_not_available");
    }
    Ok(path)
}

fn project_path(
    workspace: &str,
    project_id: &str,
    binding_digest: &str,
) -> Result<PathBuf, &'static str> {
    let path = canonical(workspace)?;
    let as_str = path.to_str().ok_or("project_not_available")?;
    let actual =
        crate::sha256_hex(format!("local-assistant-project-v1\0{project_id}\0{as_str}").as_bytes());
    if !digest(binding_digest) || actual != binding_digest {
        return Err("project_scope_changed");
    }
    Ok(path)
}

fn scope_matches(
    record: &schedules::AutomationScheduleRecord,
    workspace: &str,
    path: &std::path::Path,
) -> bool {
    // Match the exact owner key used by the desktop ScheduledPanel, and also
    // verify its persisted execution workspace against the selected project.
    // Unknown, user-global and old ambiguous records fail closed.
    record.owner_scope == workspace
        && !record.workspace_path.is_empty()
        && canonical(&record.workspace_path).is_ok_and(|value| value == path)
}

fn schedule_view(
    db: &Connection,
    record: &schedules::AutomationScheduleRecord,
) -> Result<Value, &'static str> {
    let metadata: (i64, Option<String>, Option<String>, Option<String>) = db
        .query_row(
            "SELECT updated_at_ms, background_spec_json, background_missed_fire_policy, background_overlap_policy FROM automation_schedules WHERE schedule_id=?1",
            [&record.schedule_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(|_| "storage_failed")?;
    // Opaque state token includes the entire schedule, recurrence and cursor
    // with mutation timestamp; raw recurrence/preset content remains local.
    let bytes = serde_json::to_vec(&(record, &metadata)).map_err(|_| "storage_failed")?;
    let token = crate::sha256_hex(&bytes);
    Ok(json!({
        "schedule_id": record.schedule_id,
        "definition_id": record.definition_id,
        "definition_revision": record.revision,
        "expected_revision": token,
        "enabled": record.enabled,
        "kind": if metadata.1.is_some() { "background" } else { "daily" },
        "hour": record.hour,
        "minute": record.minute,
        "timezone_minutes": record.timezone_minutes,
        "last_slot_present": record.last_slot.is_some(),
    }))
}

/// Lists a bounded, exact project-owner schedule and recent run inventory.
pub(super) fn list_project_schedules(
    db: &Connection,
    workspace: &str,
    project_id: &str,
    binding_digest: &str,
) -> Result<Value, &'static str> {
    let path = project_path(workspace, project_id, binding_digest)?;
    let records =
        schedules::list_schedules(db, workspace, MAX_ROWS + 1).map_err(|_| "storage_failed")?;
    let truncated = records.len() > MAX_ROWS as usize;
    let mut result = Vec::new();
    let mut scope_filtered = false;
    for record in records.iter().take(MAX_ROWS as usize) {
        if !scope_matches(record, workspace, &path)
            || !bounded_id(&record.schedule_id)
            || !bounded_id(&record.definition_id)
        {
            scope_filtered = true;
            continue;
        }
        result.push(schedule_view(db, record)?);
    }
    let runs =
        schedules::list_runs(db, workspace, "", MAX_ROWS + 1).map_err(|_| "storage_failed")?;
    let runs_truncated = runs.len() > MAX_ROWS as usize;
    // Do not show run metadata for an unbound definition or different
    // revision. Only fixed identifiers and scheduler-owned state are exposed.
    let mut run_result = Vec::new();
    for run in runs.iter().take(MAX_ROWS as usize) {
        if !bounded_id(&run.run_id)
            || !bounded_id(&run.definition_id)
            || !result.iter().any(|schedule| {
                schedule["definition_id"].as_str() == Some(run.definition_id.as_str())
                    && schedule["definition_revision"].as_u64() == Some(run.revision)
            })
        {
            continue;
        }
        let state = match run.state.as_str() {
            "admitted" | "queued" | "running" | "waiting_approval" | "paused" | "completed"
            | "success" | "succeeded" | "failed" | "cancelled" | "stopped" | "retry_wait"
            | "dead_letter" | "scheduled" | "waiting" | "blocked" => run.state.as_str(),
            _ => "unknown",
        };
        run_result.push(json!({
            "run_id": run.run_id,
            "definition_id": run.definition_id,
            "definition_revision": run.revision,
            "generation": run.generation,
            "state": state,
        }));
    }
    Ok(json!({
        "schedules": result,
        "runs": run_result,
        "truncated": truncated,
        "runs_truncated": runs_truncated,
        "scope_filtered": scope_filtered,
    }))
}

/// Pauses or resumes only future firings of a bound existing schedule.
/// The change and its replay receipt commit together. Already admitted or
/// running tasks keep their independent lifecycle and are not cancelled.
#[allow(clippy::too_many_arguments)]
pub(super) fn set_project_schedule_enabled(
    db: &Connection,
    workspace: &str,
    project_id: &str,
    body_json: &str,
    connection_id: &str,
    fingerprint: &str,
    binding_digest: &str,
    action_id: &str,
    now: i64,
) -> Result<Value, &'static str> {
    if body_json.len() > 1024
        || !bounded_id(connection_id)
        || !bounded_id(action_id)
        || !digest(fingerprint)
    {
        return Err("invalid_schedule_request");
    }
    let request: SetScheduleEnabled =
        serde_json::from_str(body_json).map_err(|_| "invalid_schedule_request")?;
    if !bounded_id(&request.schedule_id) || !digest(&request.expected_revision) {
        return Err("invalid_schedule_request");
    }
    let path = project_path(workspace, project_id, binding_digest)?;
    let body_sha256 = crate::sha256_hex(body_json.as_bytes());
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    // The existing schema is shared by the authoritative scheduler. The
    // receipt table only records this signed state-setting operation.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS local_assistant_schedule_receipts (
            connection_id TEXT NOT NULL, action_id TEXT NOT NULL,
            fingerprint TEXT NOT NULL, binding_digest TEXT NOT NULL,
            body_sha256 TEXT NOT NULL, response_json TEXT NOT NULL,
            PRIMARY KEY(connection_id, action_id)
        )",
    )
    .map_err(|_| "storage_failed")?;
    let previous: Option<(String, String, String, String)> = tx
        .query_row(
            "SELECT fingerprint,binding_digest,body_sha256,response_json
             FROM local_assistant_schedule_receipts WHERE connection_id=?1 AND action_id=?2",
            params![connection_id, action_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(|_| "storage_failed")?;
    if let Some((old_fingerprint, old_binding, old_body, old_response)) = previous {
        if old_fingerprint != fingerprint
            || old_binding != binding_digest
            || old_body != body_sha256
        {
            return Err("schedule_action_conflict");
        }
        let mut response: Value =
            serde_json::from_str(&old_response).map_err(|_| "storage_failed")?;
        response["replayed"] = json!(true);
        tx.commit().map_err(|_| "storage_failed")?;
        return Ok(response);
    }
    // Never evict receipts and accidentally permit an old signed action again.
    let (global_count, connection_count): (u32, u32) = tx
        .query_row(
            "SELECT COUNT(*),COUNT(CASE WHEN connection_id=?1 THEN 1 END)
         FROM local_assistant_schedule_receipts",
            [connection_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| "storage_failed")?;
    if global_count >= MAX_RECEIPTS || connection_count >= MAX_CONNECTION_RECEIPTS {
        return Err("schedule_receipt_limit");
    }
    let record = schedules::get_schedule(&tx, &request.schedule_id)
        .map_err(|_| "storage_failed")?
        .filter(|record| scope_matches(record, workspace, &path))
        .ok_or("schedule_not_available")?;
    let before = schedule_view(&tx, &record)?;
    if before["expected_revision"].as_str() != Some(request.expected_revision.as_str()) {
        return Err("schedule_revision_conflict");
    }
    let changed = record.enabled != request.enabled;
    if changed {
        let previous_timestamp: i64 = tx
            .query_row(
                "SELECT updated_at_ms FROM automation_schedules WHERE schedule_id=?1",
                [&record.schedule_id],
                |row| row.get(0),
            )
            .map_err(|_| "storage_failed")?;
        let timestamp = now.max(previous_timestamp.saturating_add(1));
        if !schedules::set_schedule_enabled(&tx, &record.schedule_id, request.enabled, timestamp)
            .map_err(|_| "storage_failed")?
        {
            return Err("schedule_not_available");
        }
    }
    let after = schedules::get_schedule(&tx, &record.schedule_id)
        .map_err(|_| "storage_failed")?
        .filter(|record| scope_matches(record, workspace, &path))
        .ok_or("schedule_not_available")?;
    if after.enabled != request.enabled {
        return Err("schedule_state_conflict");
    }
    let response = json!({
        "schedule": schedule_view(&tx, &after)?,
        "changed": changed,
        "replayed": false,
        "affects_future_firings_only": true,
    });
    let encoded = serde_json::to_string(&response).map_err(|_| "storage_failed")?;
    tx.execute(
        "INSERT INTO local_assistant_schedule_receipts
         (connection_id,action_id,fingerprint,binding_digest,body_sha256,response_json)
         VALUES (?1,?2,?3,?4,?5,?6)",
        params![
            connection_id,
            action_id,
            fingerprint,
            binding_digest,
            body_sha256,
            encoded
        ],
    )
    .map_err(|_| "storage_failed")?;
    tx.commit().map_err(|_| "storage_failed")?;
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Connection, String, String) {
        let root = tempfile::tempdir().unwrap();
        let db = Connection::open(root.path().join("schedule-test.sqlite")).unwrap();
        schedules::install_schema(&db).unwrap();
        let workspace = root.path().to_str().unwrap().to_owned();
        let canonical = canonical(&workspace).unwrap();
        let binding = crate::sha256_hex(
            format!(
                "local-assistant-project-v1\0p\0{}",
                canonical.to_str().unwrap()
            )
            .as_bytes(),
        );
        let definition = schedules::AutomationDefinitionRecord {
            definition_id: "definition".into(),
            revision: 1,
            owner_scope: workspace.clone(),
            definition_json: "{}".into(),
            definition_hash: "hidden-definition-hash".into(),
        };
        schedules::insert_definition(&db, &definition, 1).unwrap();
        let schedule = schedules::AutomationScheduleRecord {
            schedule_id: "schedule".into(),
            definition_id: "definition".into(),
            revision: 1,
            owner_scope: workspace.clone(),
            hour: 10,
            minute: 5,
            timezone_minutes: 0,
            missed_grace_ms: 60_000,
            enabled: true,
            last_slot: Some("last-slot".into()),
            preset_id: None,
            preset_revision: None,
            preset_content_hash: Some("hidden-preset-hash".into()),
            workspace_path: workspace.clone(),
        };
        assert!(schedules::upsert_schedule(&db, &schedule, 1).unwrap());
        (root, db, workspace, binding)
    }

    fn body(view: &Value, enabled: bool) -> String {
        json!({
            "schedule_id":"schedule",
            "expected_revision":view["schedules"][0]["expected_revision"],
            "enabled":enabled,
        })
        .to_string()
    }

    #[test]
    fn exact_scope_state_and_durable_replay() {
        let (_root, db, workspace, binding) = setup();
        let fingerprint = "a".repeat(64);
        let inventory = list_project_schedules(&db, &workspace, "p", &binding).unwrap();
        assert_eq!(inventory["schedules"].as_array().unwrap().len(), 1);
        assert!(!inventory.to_string().contains("hidden-preset-hash"));
        assert!(!inventory.to_string().contains("last-slot"));
        assert!(!inventory.to_string().contains(&workspace));
        let pause = body(&inventory, false);
        let first = set_project_schedule_enabled(
            &db,
            &workspace,
            "p",
            &pause,
            "connection",
            &fingerprint,
            &binding,
            "pause",
            2,
        )
        .unwrap();
        assert_eq!(first["changed"], true);
        assert_eq!(first["schedule"]["enabled"], false);
        let current = list_project_schedules(&db, &workspace, "p", &binding).unwrap();
        let resume = body(&current, true);
        assert!(set_project_schedule_enabled(
            &db,
            &workspace,
            "p",
            &resume,
            "connection",
            &fingerprint,
            &binding,
            "resume",
            3,
        )
        .is_ok());
        drop(db);
        let db = Connection::open(_root.path().join("schedule-test.sqlite")).unwrap();
        let replay = set_project_schedule_enabled(
            &db,
            &workspace,
            "p",
            &pause,
            "connection",
            &fingerprint,
            &binding,
            "pause",
            4,
        )
        .unwrap();
        assert_eq!(replay["replayed"], true);
        assert!(
            schedules::get_schedule(&db, "schedule")
                .unwrap()
                .unwrap()
                .enabled
        );
        assert_eq!(
            set_project_schedule_enabled(
                &db,
                &workspace,
                "p",
                &resume,
                "connection",
                &fingerprint,
                &binding,
                "pause",
                5,
            ),
            Err("schedule_action_conflict")
        );
        assert_eq!(
            set_project_schedule_enabled(
                &db,
                &workspace,
                "p",
                &pause,
                "connection",
                &fingerprint,
                &binding,
                "stale",
                5,
            ),
            Err("schedule_revision_conflict")
        );
    }

    #[test]
    fn mismatched_workspace_and_unknown_fields_denied() {
        let (_root, db, workspace, binding) = setup();
        let other = tempfile::tempdir().unwrap();
        let fingerprint = "b".repeat(64);
        let inventory = list_project_schedules(&db, &workspace, "p", &binding).unwrap();
        let pause = body(&inventory, false);
        db.execute(
            "UPDATE automation_schedules SET workspace_path=?1 WHERE schedule_id='schedule'",
            [other.path().to_str().unwrap()],
        )
        .unwrap();
        assert!(
            list_project_schedules(&db, &workspace, "p", &binding).unwrap()["schedules"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            set_project_schedule_enabled(
                &db,
                &workspace,
                "p",
                &pause,
                "connection",
                &fingerprint,
                &binding,
                "pause",
                2,
            ),
            Err("schedule_not_available")
        );
        let malformed = json!({
            "schedule_id":"schedule", "expected_revision":"a".repeat(64), "enabled":false,
            "approve_external":true,
        })
        .to_string();
        assert_eq!(
            set_project_schedule_enabled(
                &db,
                &workspace,
                "p",
                &malformed,
                "connection",
                &fingerprint,
                &binding,
                "bad",
                2,
            ),
            Err("invalid_schedule_request")
        );
        assert!(
            schedules::get_schedule(&db, "schedule")
                .unwrap()
                .unwrap()
                .enabled
        );
    }
}
