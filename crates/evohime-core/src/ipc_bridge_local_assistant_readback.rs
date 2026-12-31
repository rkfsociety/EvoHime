//! Owner-granted, content-free ordinary chat and Goal readback.
//!
//! The typed readback operation is reachable only through an owner-granted,
//! signed CLI request negotiated by the matching Core capability.

use super::{project_binding_digest, valid_project_id, GrantScope};
use evohime_local_storage::LocalDatabase;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

const MAX_CHATS: i64 = 64;
const MAX_GOALS: usize = 32;
const MAX_VISIBLE_GOAL_ITEMS: usize = 6;
const MAX_VISIBLE_GOAL_TEXT_CHARS: usize = 128;

/// Typed readback selector used in the signed CLI/Core operation.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct OrdinaryChatReadbackIntent {
    /// Contract version, currently one.
    pub schema_version: u32,
    /// Selects metadata inventory or one exact chat snapshot.
    pub mode: ReadbackMode,
    /// Exact registered Core project identifier.
    pub project_id: String,
    /// Required only for snapshot mode.
    pub chat_id: Option<String>,
    /// Required only for snapshot mode.
    pub task_id: Option<String>,
}

/// Operation mode for a signed ordinary chat readback.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum ReadbackMode {
    /// List bounded chat identifiers and timestamps.
    Inventory,
    /// Read one exact chat, task state, and its Goals.
    Snapshot,
}

/// Signed envelope payload accepted by Core dispatch.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct SignedOrdinaryChatReadback {
    /// Contract version, currently one.
    pub schema_version: u32,
    /// Operation mode.
    pub mode: ReadbackMode,
    /// Exact registered Core project identifier.
    pub project_id: String,
    /// Exact chat ID for snapshot mode.
    pub chat_id: Option<String>,
    /// Exact task ID for snapshot mode.
    pub task_id: Option<String>,
    /// Ed25519 signature of the challenge bound to this typed intent.
    pub signature: String,
}

impl SignedOrdinaryChatReadback {
    pub(super) fn intent(&self) -> OrdinaryChatReadbackIntent {
        OrdinaryChatReadbackIntent {
            schema_version: self.schema_version,
            mode: self.mode,
            project_id: self.project_id.clone(),
            chat_id: self.chat_id.clone(),
            task_id: self.task_id.clone(),
        }
    }
}

pub(super) fn request_digest(request: &OrdinaryChatReadbackIntent) -> Result<String, &'static str> {
    serde_json::to_string(request)
        .map(|value| crate::sha256_hex(value.as_bytes()))
        .map_err(|_| "invalid_request")
}

/// A Core-observed ordinary chat row. It contains identifiers and timestamps only.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct OrdinaryChatMetadata {
    /// Exact Core conversation identifier.
    pub chat_id: String,
    /// First Core event timestamp.
    pub created_at_ms: i64,
    /// Most recent Core event timestamp.
    pub updated_at_ms: i64,
}

/// Bounded inventory of chats Core has observed in one registered project.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct OrdinaryChatInventory {
    /// Schema version shared by Core, CLI, and the MCP adapter.
    pub schema_version: u32,
    /// Exact registered project selected by the caller.
    pub project_id: String,
    /// Chat metadata without event payloads or message content.
    pub chats: Vec<OrdinaryChatMetadata>,
    /// True when the bounded scan cannot prove that the inventory is complete.
    pub truncated: bool,
}

/// Task state derived only from the latest recognized durable task event.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReadbackTaskState {
    /// The exact task ID has no Core binding to a conversation.
    Unbound,
    /// Core has no recognized state event for this exact task ID.
    Unknown,
    /// A task start event exists without a later terminal event.
    Running,
    /// A completion event exists.
    Completed,
    /// The durable event reports partial completion.
    Partial,
    /// The durable event reports budget exhaustion.
    BudgetExhausted,
    /// A failure event exists.
    Failed,
    /// A stop event exists.
    Stopped,
}

/// Redacted Goal projection for the selected project and chat.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadbackGoal {
    /// Exact Core Goal ID.
    pub goal_id: String,
    /// User objective recorded by the Goal.
    pub objective: String,
    /// Current Goal lifecycle state.
    pub status: String,
    /// Goal success criteria and their current statuses.
    pub criteria: Vec<ReadbackCriterion>,
    /// Core-recorded progress summary.
    pub progress_summary: String,
    /// Criterion IDs Core records as completed.
    pub completed_criteria: Vec<String>,
    /// Criterion IDs Core records as remaining.
    pub remaining_criteria: Vec<String>,
    /// Core-recorded blockers.
    pub blockers: Vec<String>,
    /// Core-recorded next action, if present.
    pub next_action: Option<String>,
    /// Last Goal update timestamp.
    pub updated_at_ms: i64,
    /// True when at least one text field was shortened for the bounded response.
    pub text_truncated: bool,
    /// True when success criteria were shortened.
    pub criteria_truncated: bool,
    /// True when completed criterion IDs were shortened.
    pub completed_criteria_truncated: bool,
    /// True when remaining criterion IDs were shortened.
    pub remaining_criteria_truncated: bool,
    /// True when blockers were shortened.
    pub blockers_truncated: bool,
}

/// Safe criterion projection with no evidence references or verifier internals.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReadbackCriterion {
    /// Stable criterion ID within the Goal.
    pub criterion_id: String,
    /// Human-readable success condition.
    pub statement: String,
    /// Core verification state.
    pub status: String,
}

/// Exact chat snapshot. Missing task evidence is represented as `unknown`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct OrdinaryChatSnapshot {
    /// Schema version shared by Core, CLI, and the MCP adapter.
    pub schema_version: u32,
    /// Exact registered project selected by the caller.
    pub project_id: String,
    /// Exact Core conversation identifier.
    pub chat: OrdinaryChatMetadata,
    /// Exact requested task ID, if supplied.
    pub task_id: Option<String>,
    /// Actual state from recognized events, or unknown if no evidence exists.
    pub task_state: ReadbackTaskState,
    /// Goals belonging to this exact project workspace and chat.
    pub goals: Vec<ReadbackGoal>,
    /// True when more exact chat Goals exist than were returned.
    pub goals_truncated: bool,
}

fn authorize_project(
    database: &LocalDatabase,
    scope: &GrantScope,
    project_id: &str,
) -> Result<String, &'static str> {
    if !scope.allow_ordinary_chat_readback || !valid_shell_project_id(project_id) {
        return Err("permission_denied");
    }
    if (scope.scope_kind.has_project() && scope.project_id != project_id)
        || (!scope.scope_kind.has_project() && !scope.scope_kind.has_all_projects())
    {
        return Err("permission_denied");
    }
    let project = database
        .get_project(project_id)
        .map_err(|_| "storage_failed")?
        .ok_or("project_not_available")?;
    if !super::project_create_control::project_admitted(database.connection(), project_id)? {
        return Err("project_not_available");
    }
    let identity = crate::typed_agent_handoff_contract::resolve_project_identity(&project)
        .map_err(|_| "project_not_available")?;
    if identity.project_id != project_id
        || project_id
            != format!(
                "shell-project-{}",
                crate::task_memory::project_scope_id(&project.workspace_path)
            )
    {
        return Err("project_not_available");
    }
    if scope.scope_kind.has_project() {
        if scope.project_id != project_id
            || project_binding_digest(project_id, &project.workspace_path)? != scope.binding_digest
        {
            return Err("permission_denied");
        }
    }
    Ok(crate::task_memory::project_scope_id(
        &project.workspace_path,
    ))
}

fn valid_shell_project_id(project_id: &str) -> bool {
    project_id
        .strip_prefix("shell-project-")
        .is_some_and(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}

fn metadata_for_chat(
    connection: &Connection,
    workspace_id: &str,
    chat_id: &str,
) -> Result<Option<OrdinaryChatMetadata>, &'static str> {
    if !crate::ordinary_chat_turn_queue::ordinary_chat_id(chat_id) {
        return Err("invalid_request");
    }
    connection
        .query_row(
            "SELECT conversation_id,created_at_ms,updated_at_ms
             FROM conversation_log_metadata
             WHERE conversation_id=?1 AND workspace_id=?2",
            params![chat_id, workspace_id],
            |row| {
                Ok(OrdinaryChatMetadata {
                    chat_id: row.get(0)?,
                    created_at_ms: row.get(1)?,
                    updated_at_ms: row.get(2)?,
                })
            },
        )
        .optional()
        .map_err(|_| "storage_failed")
}

fn task_state(
    connection: &Connection,
    chat_id: &str,
    task_id: &str,
) -> Result<ReadbackTaskState, &'static str> {
    if !crate::ordinary_chat_turn_queue::ordinary_chat_id(task_id) {
        return Err("invalid_request");
    }
    let bound_chat: Option<String> = connection
        .query_row(
            "SELECT conversation_id FROM conversation_log_task_bindings WHERE task_id=?1",
            [task_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| "storage_failed")?;
    let Some(bound_chat) = bound_chat else {
        return Ok(ReadbackTaskState::Unbound);
    };
    if bound_chat != chat_id {
        return Err("task_not_available");
    }
    let event: Option<(String, Vec<u8>)> = connection
        .query_row(
            "SELECT kind,renderer_payload FROM conversation_log_events
             WHERE conversation_id=?1 AND task_id=?2
               AND kind IN ('task_started','task_completed','task_failed','task_stopped')
             ORDER BY sequence DESC LIMIT 1",
            params![chat_id, task_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|_| "storage_failed")?;
    let Some((kind, payload)) = event else {
        return Ok(ReadbackTaskState::Unknown);
    };
    if kind == "task_started" {
        return Ok(ReadbackTaskState::Running);
    }
    if kind == "task_stopped" {
        return Ok(ReadbackTaskState::Stopped);
    }
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&payload) else {
        return Ok(ReadbackTaskState::Unknown);
    };
    Ok(match kind.as_str() {
        "task_completed" => match value.get("terminal_status").and_then(|v| v.as_str()) {
            Some("success") => ReadbackTaskState::Completed,
            Some("partial") => ReadbackTaskState::Partial,
            Some("budget_exhausted") => ReadbackTaskState::BudgetExhausted,
            _ => ReadbackTaskState::Unknown,
        },
        "task_failed"
            if matches!(
                value.get("error_code").and_then(|v| v.as_str()),
                Some(
                    "task_failed"
                        | "agent_runtime_failed"
                        | "permission_denied"
                        | "cancelled"
                        | "tool_iteration_limit"
                        | "tool_repeated_failures"
                        | "sensitive_data_blocked"
                        | "egress_payload_too_large"
                        | "egress_guardrail_unavailable"
                        | "budget_unavailable"
                        | "provider_auth_rejected"
                        | "provider_quota_exhausted"
                        | "provider_model_not_found"
                        | "provider_context_length_exceeded"
                        | "provider_unsupported_parameter"
                        | "provider_rate_limited"
                        | "provider_request_rejected"
                        | "provider_timeout"
                        | "provider_unreachable"
                        | "provider_unavailable"
                        | "provider_configuration"
                        | "provider_stream"
                        | "provider_transport"
                        | "provider_api"
                )
            ) =>
        {
            ReadbackTaskState::Failed
        }
        _ => ReadbackTaskState::Unknown,
    })
}

fn project_chat_inventory(
    connection: &Connection,
    workspace_id: &str,
    project_id: &str,
) -> Result<OrdinaryChatInventory, &'static str> {
    let mut statement = connection
        .prepare(
            "SELECT conversation_id,created_at_ms,updated_at_ms
             FROM conversation_log_metadata WHERE workspace_id=?1
             ORDER BY updated_at_ms DESC,conversation_id LIMIT ?2",
        )
        .map_err(|_| "storage_failed")?;
    let rows = statement
        .query_map(params![workspace_id, MAX_CHATS + 1], |row| {
            Ok(OrdinaryChatMetadata {
                chat_id: row.get(0)?,
                created_at_ms: row.get(1)?,
                updated_at_ms: row.get(2)?,
            })
        })
        .map_err(|_| "storage_failed")?;
    let mut chats = Vec::new();
    let mut scanned = 0;
    for row in rows {
        let chat = row.map_err(|_| "storage_failed")?;
        scanned += 1;
        if crate::ordinary_chat_turn_queue::ordinary_chat_id(&chat.chat_id) {
            chats.push(chat);
        }
    }
    // A non-ordinary row can consume one of the bounded scan slots. Do not
    // claim completeness when later valid chat IDs may lie past the window.
    let truncated = scanned > MAX_CHATS;
    chats.truncate(MAX_CHATS as usize);
    Ok(OrdinaryChatInventory {
        schema_version: 1,
        project_id: project_id.to_owned(),
        chats,
        truncated,
    })
}

fn redact_goal_text(value: &str) -> Result<String, &'static str> {
    crate::redact_boundary_text("local_assistant_readback", value)
        .map_err(|_| "sensitive_data_blocked")
}

fn goal_projection(goal: crate::goal::GoalV1) -> Result<ReadbackGoal, &'static str> {
    let mut text_truncated = false;
    let mut bounded_redacted_text = |value: &str| -> Result<String, &'static str> {
        let redacted = redact_goal_text(value)?;
        let text: String = redacted.chars().take(MAX_VISIBLE_GOAL_TEXT_CHARS).collect();
        text_truncated |= text.chars().count() < redacted.chars().count();
        Ok(text)
    };
    let criteria_truncated = goal.success_criteria.len() > MAX_VISIBLE_GOAL_ITEMS;
    let completed_criteria_truncated = goal.completed_criteria.len() > MAX_VISIBLE_GOAL_ITEMS;
    let remaining_criteria_truncated = goal.remaining_criteria.len() > MAX_VISIBLE_GOAL_ITEMS;
    let blockers_truncated = goal.blockers.len() > MAX_VISIBLE_GOAL_ITEMS;
    let criteria = goal
        .success_criteria
        .into_iter()
        .take(MAX_VISIBLE_GOAL_ITEMS)
        .map(|criterion| {
            Ok(ReadbackCriterion {
                criterion_id: criterion.id,
                statement: bounded_redacted_text(&criterion.statement)?,
                status: criterion.status.as_str().to_owned(),
            })
        })
        .collect::<Result<Vec<_>, &'static str>>()?;
    let objective = bounded_redacted_text(&goal.objective)?;
    let progress_summary = bounded_redacted_text(&goal.progress_summary)?;
    let next_action = goal
        .next_action
        .as_deref()
        .map(|value| bounded_redacted_text(value))
        .transpose()?;
    let blockers = goal
        .blockers
        .iter()
        .take(MAX_VISIBLE_GOAL_ITEMS)
        .map(|value| bounded_redacted_text(value))
        .collect::<Result<Vec<_>, _>>()?;
    let completed_criteria = goal
        .completed_criteria
        .into_iter()
        .take(MAX_VISIBLE_GOAL_ITEMS)
        .collect();
    let remaining_criteria = goal
        .remaining_criteria
        .into_iter()
        .take(MAX_VISIBLE_GOAL_ITEMS)
        .collect();
    drop(bounded_redacted_text);
    Ok(ReadbackGoal {
        goal_id: goal.id,
        objective,
        status: goal.status.as_str().to_owned(),
        criteria,
        progress_summary,
        completed_criteria,
        remaining_criteria,
        blockers,
        next_action,
        updated_at_ms: goal.updated_at_ms,
        text_truncated,
        criteria_truncated,
        completed_criteria_truncated,
        remaining_criteria_truncated,
        blockers_truncated,
    })
}

pub(super) fn validate_intent(intent: &OrdinaryChatReadbackIntent) -> Result<(), &'static str> {
    if intent.schema_version != 1 || !valid_project_id(&intent.project_id) {
        return Err("invalid_request");
    }
    match intent.mode {
        ReadbackMode::Inventory if intent.chat_id.is_none() && intent.task_id.is_none() => Ok(()),
        ReadbackMode::Snapshot
            if intent
                .chat_id
                .as_deref()
                .is_some_and(crate::ordinary_chat_turn_queue::ordinary_chat_id)
                && intent
                    .task_id
                    .as_deref()
                    .is_some_and(crate::ordinary_chat_turn_queue::ordinary_chat_id) =>
        {
            Ok(())
        }
        _ => Err("invalid_request"),
    }
}

/// Reads a validated intent under a caller-verified active owner grant.
/// No conversation payloads or evidence references are projected.
pub(super) fn readback_value(
    database: &LocalDatabase,
    scope: &GrantScope,
    intent: &OrdinaryChatReadbackIntent,
) -> Result<serde_json::Value, &'static str> {
    validate_intent(intent)?;
    let workspace_id = authorize_project(database, scope, &intent.project_id)?;
    match intent.mode {
        ReadbackMode::Inventory => serde_json::to_value(project_chat_inventory(
            database.connection(),
            &workspace_id,
            &intent.project_id,
        )?)
        .map_err(|_| "storage_failed"),
        ReadbackMode::Snapshot => {
            let chat_id = intent.chat_id.as_deref().ok_or("invalid_request")?;
            let task_id = intent.task_id.as_deref().ok_or("invalid_request")?;
            let chat = metadata_for_chat(database.connection(), &workspace_id, chat_id)?
                .ok_or("chat_not_available")?;
            let state = task_state(database.connection(), chat_id, task_id)?;
            let mut goals = crate::goal::GoalStore::new(database.connection())
                .list_for_chat(&workspace_id, chat_id, MAX_GOALS + 1)
                .map_err(|_| "storage_failed")?
                .into_iter()
                .map(goal_projection)
                .collect::<Result<Vec<_>, _>>()?;
            let goals_truncated = goals.len() > MAX_GOALS;
            goals.truncate(MAX_GOALS);
            serde_json::to_value(OrdinaryChatSnapshot {
                schema_version: 1,
                project_id: intent.project_id.clone(),
                chat,
                task_id: Some(task_id.to_owned()),
                task_state: state,
                goals,
                goals_truncated,
            })
            .map_err(|_| "storage_failed")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_state_uses_exact_binding_and_terminal_payload() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE conversation_log_events (
                    conversation_id TEXT, task_id TEXT, kind TEXT, sequence INTEGER, renderer_payload BLOB
                );
                CREATE TABLE conversation_log_task_bindings (
                    task_id TEXT PRIMARY KEY, conversation_id TEXT NOT NULL, client_message_id TEXT
                );",
            )
            .unwrap();
        let chat_id = uuid::Uuid::new_v4().to_string();
        let task_id = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            task_state(&connection, &chat_id, &task_id).unwrap(),
            ReadbackTaskState::Unbound
        );
        connection
            .execute(
                "INSERT INTO conversation_log_task_bindings VALUES(?1,?2,'message')",
                params![task_id, chat_id],
            )
            .unwrap();
        assert_eq!(
            task_state(&connection, &chat_id, &task_id).unwrap(),
            ReadbackTaskState::Unknown
        );
        connection
            .execute(
                "INSERT INTO conversation_log_events VALUES(?1,?2,'task_completed',1,?3)",
                params![chat_id, task_id, br#"{"terminal_status":"partial"}"#],
            )
            .unwrap();
        assert_eq!(
            task_state(&connection, &chat_id, &task_id).unwrap(),
            ReadbackTaskState::Partial
        );
        connection
            .execute(
                "INSERT INTO conversation_log_events VALUES(?1,?2,'task_completed',2,?3)",
                params![chat_id, task_id, b"not-json".as_slice()],
            )
            .unwrap();
        assert_eq!(
            task_state(&connection, &chat_id, &task_id).unwrap(),
            ReadbackTaskState::Unknown
        );
        connection
            .execute(
                "INSERT INTO conversation_log_events VALUES(?1,?2,'task_completed',3,?3)",
                params![chat_id, task_id, br#"{"terminal_status":"success"}"#],
            )
            .unwrap();
        assert_eq!(
            task_state(&connection, &chat_id, &task_id).unwrap(),
            ReadbackTaskState::Completed
        );
        connection
            .execute(
                "INSERT INTO conversation_log_events VALUES(?1,?2,'task_completed',4,?3)",
                params![
                    chat_id,
                    task_id,
                    br#"{"terminal_status":"budget_exhausted"}"#
                ],
            )
            .unwrap();
        assert_eq!(
            task_state(&connection, &chat_id, &task_id).unwrap(),
            ReadbackTaskState::BudgetExhausted
        );
        let foreign_chat = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            task_state(&connection, &foreign_chat, &task_id),
            Err("task_not_available")
        );
    }

    #[test]
    fn shell_project_id_is_the_only_admitted_identity_shape() {
        assert!(valid_shell_project_id(&format!(
            "shell-project-{}",
            "a".repeat(64)
        )));
        assert!(!valid_shell_project_id("shell-project-../../repo"));
        assert!(!valid_shell_project_id("ordinary-project"));
    }

    #[test]
    fn project_readback_requires_current_canonical_shell_registration() {
        let workspace = tempfile::tempdir().unwrap();
        let database = LocalDatabase::open(workspace.path().join("registry.db")).unwrap();
        let project_path = workspace.path().join("registered-project");
        std::fs::create_dir(&project_path).unwrap();
        let canonical = std::fs::canonicalize(&project_path).unwrap();
        let canonical_text = canonical.to_string_lossy().into_owned();
        let project_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(&canonical_text)
        );
        let fingerprint = format!(
            "shell-native-directory:v1:{}",
            crate::sha256_hex(canonical_text.as_bytes())
        );
        database
            .register_shell_project(&project_id, "Readback", &canonical_text, &fingerprint, 0)
            .unwrap();
        let scope: GrantScope = serde_json::from_value(serde_json::json!({
            "scope_kind":"full_control","project_id":"","binding_digest":"",
            "allow_proposals":true,"allow_ordinary_chat_readback":true
        }))
        .unwrap();
        assert_eq!(
            authorize_project(&database, &scope, &project_id).unwrap(),
            crate::task_memory::project_scope_id(&canonical_text)
        );

        super::super::project_create_control::schema(database.connection()).unwrap();
        database.connection().execute("INSERT INTO local_assistant_project_create_operations
            (connection_id,operation_id,grant_revision,grant_expires_at_ms,fingerprint,request_digest,
             project_path_intent,project_name,state,created_at_ms,updated_at_ms,expires_at_ms,project_id)
            VALUES('connection','operation',1,9999999999999,'f','d',?1,'Pending','pending',1,1,2,?2)",
            params![canonical_text,project_id]).unwrap();
        assert_eq!(
            authorize_project(&database, &scope, &project_id),
            Err("project_not_available")
        );
    }

    #[test]
    fn legal_large_goal_is_explicitly_bounded_for_wire_budget() {
        let goal = crate::goal::GoalV1 {
            id: "g".repeat(128),
            version: 1,
            workspace_id: "workspace".into(),
            chat_id: Some(uuid::Uuid::new_v4().to_string()),
            objective: "o".repeat(4096),
            success_criteria: (0..64)
                .map(|index| {
                    evohime_local_storage::goal::GoalCriterionV1::new(
                        format!("{index:0128}"),
                        evohime_local_storage::goal::GoalCriterionKind::Manual,
                        "c".repeat(4096),
                    )
                })
                .collect(),
            status: evohime_local_storage::goal::GoalStatus::Active,
            progress_summary: "p".repeat(4096),
            completed_criteria: (0..128).map(|_| "c".repeat(128)).collect(),
            remaining_criteria: (0..128).map(|_| "r".repeat(128)).collect(),
            blockers: (0..128).map(|_| "b".repeat(4096)).collect(),
            next_action: Some("n".repeat(4096)),
            workflow_run_ids: Vec::new(),
            child_run_ids: Vec::new(),
            checkpoint_id: None,
            token_budget: None,
            cost_budget_micros: None,
            continuation_budget: None,
            created_at_ms: 1,
            updated_at_ms: 2,
            created_by: "test".into(),
            updated_by: "test".into(),
            content_hash: "a".repeat(64),
        };
        let projected = goal_projection(goal).unwrap();
        assert_eq!(projected.criteria.len(), MAX_VISIBLE_GOAL_ITEMS);
        assert_eq!(projected.completed_criteria.len(), MAX_VISIBLE_GOAL_ITEMS);
        assert_eq!(projected.remaining_criteria.len(), MAX_VISIBLE_GOAL_ITEMS);
        assert_eq!(projected.blockers.len(), MAX_VISIBLE_GOAL_ITEMS);
        assert!(
            projected.text_truncated
                && projected.criteria_truncated
                && projected.completed_criteria_truncated
                && projected.remaining_criteria_truncated
                && projected.blockers_truncated
        );
        let one = serde_json::to_vec(&projected).unwrap();
        assert!(one.len() * MAX_GOALS < 1024 * 1024);
    }

    #[test]
    fn legacy_scope_does_not_gain_readback_and_revoked_grant_is_denied() {
        let legacy: GrantScope = serde_json::from_value(serde_json::json!({
            "scope_kind":"project",
            "project_id":"project-a",
            "binding_digest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "allow_proposals":true
        }))
        .unwrap();
        assert!(!legacy.allow_ordinary_chat_readback);
        let temp = tempfile::tempdir().unwrap();
        let database = LocalDatabase::open(temp.path().join("readback.db")).unwrap();
        assert_eq!(
            authorize_project(&database, &legacy, "project-a"),
            Err("permission_denied")
        );

        let revoked = evohime_service_contract::remote_conversation_channels::ChannelConnection {
            schema_version: evohime_service_contract::remote_conversation_channels::SCHEMA_VERSION,
            connection_id: format!(
                "{}{}",
                evohime_service_contract::remote_conversation_channels::LOCAL_ASSISTANT_PREFIX,
                uuid::Uuid::new_v4()
            ),
            owner_scope: serde_json::to_string(&legacy).unwrap(),
            provider: evohime_service_contract::remote_conversation_channels::Provider::Generic,
            external_identity: "ab".repeat(32),
            state: evohime_service_contract::remote_conversation_channels::ConnectionState::Revoked,
            revision: 2,
            queue_limit: 1,
            attachment_limit_bytes: 0,
            expires_at_ms: i64::MAX,
        };
        assert_eq!(
            super::super::active_scope(&revoked, 1),
            Err("grant_not_active")
        );
    }

    #[test]
    fn project_scoped_grant_rejects_another_project_before_lookup() {
        let project_a = format!("shell-project-{}", "a".repeat(64));
        let project_b = format!("shell-project-{}", "b".repeat(64));
        let scope: GrantScope = serde_json::from_value(serde_json::json!({
            "scope_kind":"project",
            "project_id":project_a,
            "binding_digest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "allow_proposals":true,
            "allow_ordinary_chat_readback":true
        }))
        .unwrap();
        let temp = tempfile::tempdir().unwrap();
        let database = LocalDatabase::open(temp.path().join("readback.db")).unwrap();
        assert_eq!(
            authorize_project(&database, &scope, &project_b),
            Err("permission_denied")
        );
    }

    #[test]
    fn inventory_reports_scan_truncation_even_when_nonordinary_rows_hide_valid_chats() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE conversation_log_metadata (
                conversation_id TEXT PRIMARY KEY, workspace_id TEXT,
                created_at_ms INTEGER, updated_at_ms INTEGER
            );",
            )
            .unwrap();
        let hidden = uuid::Uuid::new_v4().to_string();
        let visible = uuid::Uuid::new_v4().to_string();
        let insert = |id: &str, updated: i64| {
            connection
                .execute(
                    "INSERT INTO conversation_log_metadata VALUES (?1,'workspace-a',0,?2)",
                    params![id, updated],
                )
                .unwrap();
        };
        insert(&hidden, 1);
        insert(&visible, 1000);
        insert("not-a-chat", 2);
        let short = project_chat_inventory(&connection, "workspace-a", "project").unwrap();
        assert_eq!(short.chats.len(), 2);
        assert!(!short.truncated);

        for index in 0..MAX_CHATS {
            insert(&format!("legacy-{index}"), 100 + index);
        }
        let bounded = project_chat_inventory(&connection, "workspace-a", "project").unwrap();
        assert_eq!(bounded.chats.len(), 1);
        assert_eq!(bounded.chats[0].chat_id, visible);
        assert!(bounded.truncated);
        assert!(bounded.chats.iter().all(|chat| chat.chat_id != hidden));
    }

    #[test]
    fn exact_chat_lookup_does_not_cross_workspace() {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE conversation_log_metadata (
                    conversation_id TEXT PRIMARY KEY,workspace_id TEXT,
                    created_at_ms INTEGER,updated_at_ms INTEGER
                );",
            )
            .unwrap();
        let chat_id = uuid::Uuid::new_v4().to_string();
        connection
            .execute(
                "INSERT INTO conversation_log_metadata VALUES(?1,'workspace-a',1,2)",
                [&chat_id],
            )
            .unwrap();
        assert!(metadata_for_chat(&connection, "workspace-b", &chat_id)
            .unwrap()
            .is_none());
        assert_eq!(
            metadata_for_chat(&connection, "workspace-a", &chat_id)
                .unwrap()
                .unwrap()
                .updated_at_ms,
            2
        );
        let projection = serde_json::to_value(
            metadata_for_chat(&connection, "workspace-a", &chat_id)
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(projection.as_object().unwrap().len(), 3);
        assert!(projection.get("content").is_none());
        assert!(projection.get("events").is_none());
    }
}
