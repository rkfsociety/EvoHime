//! Inventory and durable admission of ordinary owner-authorized project chats.
//! A native registry record alone never authorizes dispatch: the authenticated
//! installed Shell must reserve the exact chat under current project membership.

use super::{
    active_scope, authorize_ordinary_task_grant, load_active_connection, valid_goal,
    valid_proposal_id, IpcBridge,
};
use evohime_local_storage::{domains::audit, LocalDatabase};
use evohime_service_contract::remote_conversation_channels::ChannelConnection;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};

const MAX_PROJECTS: usize = 64;

// This is an observation of the exact configured default compatible with the
// existing signed-followup pin, not a catalog of all models or a seed-task
// admission capability. Keep opaque generation identifiers independent of
// the configured name, credential, account and endpoint.
struct RouteObservation<T> {
    gateway: std::sync::Weak<T>,
    identity: String,
    handle: uuid::Uuid,
    revision: uuid::Uuid,
}

fn observed_generation<T>(
    slot: &mut Option<RouteObservation<T>>,
    gateway: &std::sync::Arc<T>,
    identity: &str,
) -> (String, String) {
    if let Some(entry) = slot.as_ref().filter(|entry| {
        entry.identity == identity
            && entry
                .gateway
                .upgrade()
                .is_some_and(|previous| std::sync::Arc::ptr_eq(&previous, gateway))
    }) {
        return (entry.handle.to_string(), entry.revision.to_string());
    }
    let handle = uuid::Uuid::new_v4();
    let revision = uuid::Uuid::new_v4();
    *slot = Some(RouteObservation {
        gateway: std::sync::Arc::downgrade(gateway),
        identity: identity.to_owned(),
        handle,
        revision,
    });
    (handle.to_string(), revision.to_string())
}

fn unavailable_route_catalog() -> Value {
    json!({
        "scope": "configured_followup_compatible_default_only",
        "selection_available": false,
        "state": "unavailable",
        "truncated": false,
        "routes": []
    })
}

/// The caller must first verify the signed active ordinary-task grant. This
/// only reports the exact default already recognized by the existing guarded
/// followup route contract; no probe, model call, or arbitrary route scan.
pub(super) fn ordinary_route_catalog_snapshot(bridge: &IpcBridge) -> Value {
    use evohime_model_gateway::ModelGateway;
    use std::sync::{Mutex, OnceLock};
    static GENERATION: OnceLock<Mutex<Option<RouteObservation<ModelGateway>>>> = OnceLock::new();
    let Ok(mut slot) = GENERATION.get_or_init(|| Mutex::new(None)).lock() else {
        return unavailable_route_catalog();
    };
    let Ok((gateway, _, model, identity)) = bridge.configured_signed_followup_gateway() else {
        *slot = None;
        return unavailable_route_catalog();
    };
    // Until a trusted generic model catalog is wired to admission, never copy
    // arbitrary configuration text into this external diagnostic.
    if model != "qwen/qwen4-35b" {
        *slot = None;
        return unavailable_route_catalog();
    }
    let (route_id, revision) = observed_generation(&mut slot, &gateway, &identity);
    json!({
        "scope": "configured_followup_compatible_default_only",
        "selection_available": false,
        "state": "configured",
        "truncated": false,
        "routes": [{
            "route_id": route_id,
            "revision": revision,
            "provider": "openai_compatible",
            "profile_id": "rout",
            "model": "qwen/qwen4-35b",
            "availability": "configured",
            "reasoning_effort_configurable": false
        }]
    })
}

// The only public ordinary-task contract today. This is a fixed ceiling, not
// a user-selectable global preference. Future variable settings must be
// included in the signed intent, persisted and rechecked at dispatch.
pub(super) fn effective_task_settings() -> Value {
    json!({
        "permission_mode": "read_only",
        "isolation_mode": "shared_workspace",
        "provider_selection": "core_default",
        "model_selection": "core_default",
        "reasoning_selection": "core_default"
    })
}

fn shell_project_id(value: &str) -> bool {
    value.strip_prefix("shell-project-").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    })
}

/// The backend supplies an authenticated recheck of the exact full-grant revision.
/// Returns only Core native registration metadata, never a path or a live chat
/// list. Missing/moved directories are excluded; forgotten Shell projects may
/// still have a durable Core record, so this projection is not an admission gate.
pub(super) async fn project_inventory<F>(
    bridge: &IpcBridge,
    authorize: F,
) -> Result<Value, &'static str>
where
    F: Fn(&Connection) -> Result<(), &'static str>,
{
    let database = bridge.journal.database().lock().await;
    authorize(database.connection())?;
    let mut statement = database
        .connection()
        .prepare("SELECT id FROM projects WHERE id LIKE 'shell-project-%' ORDER BY id LIMIT 65")
        .map_err(|_| "storage_failed")?;
    let mut ids = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|_| "storage_failed")?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "storage_failed")?;
    let truncated = ids.len() > MAX_PROJECTS;
    ids.truncate(MAX_PROJECTS);
    let mut projects = Vec::new();
    for id in ids {
        if !shell_project_id(&id) {
            continue;
        }
        let Some(project) = database.get_project(&id).map_err(|_| "storage_failed")? else {
            continue;
        };
        let Ok(identity) = crate::typed_agent_handoff_contract::resolve_project_identity(&project)
        else {
            continue;
        };
        let label: String = identity
            .project_title
            .chars()
            .filter(|ch| !ch.is_control())
            .take(80)
            .collect();
        projects.push(json!({"project_id":identity.project_id,"label":label,"identity_digest":identity.identity_digest}));
    }
    Ok(json!({"schema_version":1,"projects":projects,"truncated":truncated}))
}

const REQUEST_TTL_MS: i64 = 90_000;
const LEASE_TTL_MS: i64 = 15_000;
const MAX_REQUESTS: u32 = 4096;
const MAX_PER_CONNECTION: u32 = 128;

fn now() -> i64 {
    crate::task_memory::now_millis() as i64
}

#[derive(Debug)]
struct Request {
    connection: String,
    operation: String,
    revision: u64,
    project: String,
    identity_digest: String,
    project_version: i64,
    goal_digest: String,
    goal: String,
    chat: String,
    task: String,
    message: String,
    state: String,
    error: Option<String>,
    expires: i64,
    lease: Option<String>,
    session: Option<String>,
    lease_expires: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Acknowledge {
    operation_id: String,
    project_id: String,
    identity_digest: String,
    goal_digest: String,
    lease: String,
    outcome: String,
}

fn schema(db: &Connection) -> Result<(), &'static str> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS local_assistant_chat_requests (
            connection_id TEXT NOT NULL, operation_id TEXT NOT NULL,
            grant_revision INTEGER NOT NULL, project_id TEXT NOT NULL,
            identity_digest TEXT NOT NULL, project_version INTEGER NOT NULL,
            goal_digest TEXT NOT NULL, goal TEXT NOT NULL,
            chat_id TEXT NOT NULL UNIQUE, task_id TEXT NOT NULL UNIQUE,
            message_id TEXT NOT NULL UNIQUE,
            state TEXT NOT NULL CHECK(state IN ('pending','leased','dispatch_unknown','admitted','rejected','expired')),
            error_code TEXT, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL,
            lease TEXT, owner_session TEXT, lease_expires INTEGER,
            PRIMARY KEY(connection_id,operation_id)
        )",
    ).map_err(|_| "storage_failed")
}

fn load(
    db: &Connection,
    connection: &str,
    operation: &str,
) -> Result<Option<Request>, &'static str> {
    db.query_row(
        "SELECT connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,goal_digest,goal,
                chat_id,task_id,message_id,state,error_code,expires_at,lease,owner_session,lease_expires
         FROM local_assistant_chat_requests WHERE connection_id=?1 AND operation_id=?2",
        params![connection,operation],
        |r| Ok(Request {
            connection:r.get(0)?, operation:r.get(1)?, revision:r.get(2)?, project:r.get(3)?,
            identity_digest:r.get(4)?, project_version:r.get(5)?, goal_digest:r.get(6)?, goal:r.get(7)?,
            chat:r.get(8)?, task:r.get(9)?, message:r.get(10)?, state:r.get(11)?, error:r.get(12)?,
            expires:r.get(13)?, lease:r.get(14)?, session:r.get(15)?, lease_expires:r.get(16)?,
        }),
    ).optional().map_err(|_| "storage_failed")
}

fn expire(db: &Connection, current: i64) -> Result<(), &'static str> {
    // A disconnected or expired owner lease is never reissued. A fresh request
    // needs a new signed operation id; the old receipt remains a tombstone.
    db.execute("UPDATE local_assistant_chat_requests SET state='expired',
        error_code='owner_shell_unavailable',goal='',lease=NULL,owner_session=NULL
        WHERE state IN ('pending','leased') AND (expires_at<=?1 OR (state='leased' AND lease_expires<=?1))", [current])
        .map_err(|_| "storage_failed")?;
    Ok(())
}

fn project(
    db: &LocalDatabase,
    id: &str,
) -> Result<crate::typed_agent_handoff_contract::ProjectHandoffIdentity, &'static str> {
    if !shell_project_id(id) {
        return Err("project_not_available");
    }
    let record = db
        .get_project(id)
        .map_err(|_| "storage_failed")?
        .ok_or("project_not_available")?;
    crate::typed_agent_handoff_contract::resolve_project_identity(&record)
        .map_err(|_| "project_not_available")
}

fn same_project(db: &LocalDatabase, request: &Request) -> bool {
    project(db, &request.project).is_ok_and(|value| {
        value.project_version == request.project_version
            && value.identity_digest == request.identity_digest
    })
}

fn same_grant(db: &Connection, request: &Request, current: i64) -> bool {
    load_active_connection(db, &request.connection, current).is_ok_and(|grant| {
        grant.revision == request.revision
            && active_scope(&grant, current).is_ok_and(|scope| {
                scope.scope_kind.has_all_projects() && scope.allow_ordinary_tasks
            })
    })
}

fn view(db: &Connection, request: &Request) -> Result<Value, &'static str> {
    let state = match request.state.as_str() {
        "leased" => "pending",
        value => value,
    };
    let mut result = json!({"schema_version":1,"project_id":request.project,"operation_id":request.operation,"state":state,"effective_settings":effective_task_settings()});
    if let Some(error) = &request.error {
        result["error_code"] = json!(error);
    }
    if state == "admitted" || state == "dispatch_unknown" {
        result["task_id"] = json!(request.task);
        result["chat_id"] = json!(request.chat);
    }
    if state == "admitted" {
        let row: Option<(String, Vec<u8>)> = db
            .query_row(
                "SELECT kind,renderer_payload FROM conversation_log_events
             WHERE conversation_id=?1 AND task_id=?2
             AND kind IN ('task_started','task_completed','task_failed','task_stopped')
             ORDER BY sequence DESC LIMIT 1",
                params![request.chat, request.task],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| "storage_failed")?;
        let execution = match row.as_ref().map(|(kind, _)| kind.as_str()) {
            Some("task_started") => "started",
            Some("task_failed") => "failed",
            Some("task_stopped") => "stopped",
            Some("task_completed") => {
                let payload = row
                    .as_ref()
                    .and_then(|(_, bytes)| serde_json::from_slice::<Value>(bytes).ok());
                match payload
                    .as_ref()
                    .and_then(|value| value.get("terminal_status"))
                {
                    // CoreEvent::TaskCompleted with None serializes an explicit
                    // null for normal completion. Missing/malformed status is
                    // not equivalent to that authoritative terminal receipt.
                    Some(Value::Null) => "completed",
                    Some(Value::String(status)) => match status.as_str() {
                        "success" => "completed",
                        crate::core_protocol::TASK_TERMINAL_PARTIAL => "partial",
                        crate::core_protocol::TASK_TERMINAL_WAITING_FOR_CI => "waiting_for_ci",
                        crate::core_protocol::TASK_TERMINAL_BUDGET_EXHAUSTED => "budget_exhausted",
                        _ => "unknown",
                    },
                    _ => "unknown",
                }
            }
            _ => "queued",
        };
        result["execution_state"] = json!(execution);
    }
    Ok(result)
}

/// Signed submit only records a short-lived pending intent; it cannot start a task.
pub(super) async fn submit(
    bridge: &IpcBridge,
    grant: &ChannelConnection,
    project_id: &str,
    operation: &str,
    goal: &str,
) -> Result<Value, &'static str> {
    if !valid_proposal_id(operation) || !valid_goal(goal) {
        return Err("invalid_request");
    }
    let db = bridge.journal.database().lock().await;
    authorize_ordinary_task_grant(db.connection(), grant)?;
    schema(db.connection())?;
    let current = now();
    expire(db.connection(), current)?;
    let identity = project(&db, project_id)?;
    let digest = crate::sha256_hex(goal.as_bytes());
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    if let Some(previous) = load(&tx, &grant.connection_id, operation)? {
        if previous.revision != grant.revision
            || previous.project != project_id
            || previous.identity_digest != identity.identity_digest
            || previous.goal_digest != digest
        {
            return Err("operation_conflict");
        }
        let result = view(&tx, &previous)?;
        tx.commit().map_err(|_| "storage_failed")?;
        return Ok(result);
    }
    let (all, own, pending):(u32,u32,u32)=tx.query_row(
        "SELECT COUNT(*),COUNT(CASE WHEN connection_id=?1 THEN 1 END),
         COUNT(CASE WHEN connection_id=?1 AND state IN ('pending','leased','dispatch_unknown') THEN 1 END)
         FROM local_assistant_chat_requests", [&grant.connection_id], |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))
    ).map_err(|_|"storage_failed")?;
    if all >= MAX_REQUESTS || own >= MAX_PER_CONNECTION {
        return Err("task_receipt_limit");
    }
    if pending > 0 {
        return Err("task_request_pending");
    }
    let id = uuid::Uuid::new_v4().to_string();
    let chat = format!("local-assistant-chat-{id}");
    let task = format!("local-assistant-task-{id}");
    let message = format!("local-assistant-message-{id}");
    tx.execute("INSERT INTO local_assistant_chat_requests
        (connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,goal_digest,goal,
        chat_id,task_id,message_id,state,created_at,expires_at)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'pending',?12,?13)",
        params![grant.connection_id,operation,grant.revision,project_id,identity.identity_digest,identity.project_version,
        digest,goal,chat,task,message,current,current.saturating_add(REQUEST_TTL_MS)]
    ).map_err(|_|"storage_failed")?;
    let result = view(
        &tx,
        &load(&tx, &grant.connection_id, operation)?.ok_or("storage_failed")?,
    )?;
    tx.commit().map_err(|_| "storage_failed")?;
    Ok(result)
}

/// Read-only exact receipt; no prompt, workspace path or conversation text.
pub(super) async fn status(
    bridge: &IpcBridge,
    grant: &ChannelConnection,
    project_id: &str,
    operation: &str,
) -> Result<Value, &'static str> {
    if !valid_proposal_id(operation) || !shell_project_id(project_id) {
        return Err("invalid_request");
    }
    let db = bridge.journal.database().lock().await;
    authorize_ordinary_task_grant(db.connection(), grant)?;
    schema(db.connection())?;
    expire(db.connection(), now())?;
    let request = load(db.connection(), &grant.connection_id, operation)?
        .ok_or("task_request_not_available")?;
    if request.revision != grant.revision || request.project != project_id {
        return Err("task_request_not_available");
    }
    view(db.connection(), &request)
}

/// Lease one pending request to the exact authenticated owner socket. The
/// message and identifiers travel only to that owner main process.
pub(super) async fn owner_request(
    bridge: &IpcBridge,
    session: &str,
) -> Result<Value, &'static str> {
    if session.is_empty() {
        return Err("permission_denied");
    }
    let db = bridge.journal.database().lock().await;
    schema(db.connection())?;
    let current = now();
    expire(db.connection(), current)?;
    let row: Option<(String, String)> = db
        .connection()
        .query_row(
            "SELECT connection_id,operation_id FROM local_assistant_chat_requests
        WHERE state='pending' ORDER BY created_at,operation_id LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| "storage_failed")?;
    let Some((connection, operation)) = row else {
        return Ok(json!({"schema_version":1,"request":null}));
    };
    let request = load(db.connection(), &connection, &operation)?.ok_or("storage_failed")?;
    if !same_grant(db.connection(), &request, current) || !same_project(&db, &request) {
        db.connection().execute("UPDATE local_assistant_chat_requests SET state='rejected',error_code='project_or_grant_changed',goal=''
          WHERE connection_id=?1 AND operation_id=?2 AND state='pending'",params![connection,operation]).map_err(|_|"storage_failed")?;
        return Ok(json!({"schema_version":1,"request":null}));
    }
    let lease = uuid::Uuid::new_v4().to_string();
    let deadline = request.expires.min(current.saturating_add(LEASE_TTL_MS));
    if db.connection().execute("UPDATE local_assistant_chat_requests SET state='leased',lease=?3,owner_session=?4,lease_expires=?5
         WHERE connection_id=?1 AND operation_id=?2 AND state='pending'", params![connection,operation,lease,session,deadline]).map_err(|_|"storage_failed")? != 1 {
        return Err("task_request_conflict");
    }
    Ok(json!({"schema_version":1,"request":{
        "connection_id":connection,"operation_id":operation,"grant_revision":request.revision,
        "project_id":request.project,"identity_digest":request.identity_digest,"project_version":request.project_version,
        "goal":request.goal,"goal_digest":request.goal_digest,
        "chat_id":request.chat,"task_id":request.task,"client_message_id":request.message,
        "lease":lease,"lease_expires_at_ms":deadline
    }}))
}

/// Acknowledgement is only accepted from the exact attested owner socket during
/// its lease. The Shell holds the membership and chat reservation locks until
/// this admission commits or the lease expires.
pub(super) async fn owner_ack(
    bridge: &IpcBridge,
    session: &str,
    connection: &str,
    revision: u64,
    input: Acknowledge,
) -> Result<Value, &'static str> {
    if session.is_empty()
        || !valid_proposal_id(&input.operation_id)
        || !valid_proposal_id(&input.lease)
        || !matches!(
            input.outcome.as_str(),
            "reserved" | "project_not_available" | "chat_capacity" | "reservation_failed"
        )
    {
        return Err("invalid_request");
    }
    let db = bridge.journal.database().lock().await;
    schema(db.connection())?;
    let current = now();
    expire(db.connection(), current)?;
    let request = load(db.connection(), connection, &input.operation_id)?
        .ok_or("task_request_not_available")?;
    if request.revision != revision
        || request.project != input.project_id
        || request.identity_digest != input.identity_digest
        || request.goal_digest != input.goal_digest
        || request.state != "leased"
        || request.lease.as_deref() != Some(input.lease.as_str())
        || request.session.as_deref() != Some(session)
        || request.lease_expires.is_none_or(|value| value <= current)
    {
        return Err("reservation_stale");
    }
    let failure = if !same_grant(db.connection(), &request, current) || !same_project(&db, &request)
    {
        Some("project_or_grant_changed")
    } else if input.outcome != "reserved" {
        Some(input.outcome.as_str())
    } else if bridge.coordinator.is_none() {
        Some("task_runtime_unavailable")
    } else {
        None
    };
    if let Some(error) = failure {
        db.connection()
            .execute(
                "UPDATE local_assistant_chat_requests SET state='rejected',error_code=?3,goal=''
           WHERE connection_id=?1 AND operation_id=?2 AND state='leased'",
                params![connection, input.operation_id, error],
            )
            .map_err(|_| "storage_failed")?;
        return view(
            db.connection(),
            &load(db.connection(), connection, &input.operation_id)?.ok_or("storage_failed")?,
        );
    }
    let coordinator = bridge
        .coordinator
        .as_ref()
        .ok_or("task_runtime_unavailable")?;
    let record = db
        .get_project(&request.project)
        .map_err(|_| "storage_failed")?
        .ok_or("project_not_available")?;
    // Use the original registered workspace string, identical to the Shell's
    // path namespace; canonical identity is separately verified above.
    let workspace_id = crate::task_memory::project_scope_id(&record.workspace_path);
    let draft = crate::conversation_event_log::user_message_draft(&request.goal)
        .map_err(|_| "invalid_request")?;
    if crate::sha256_hex(request.goal.as_bytes()) != request.goal_digest {
        return Err("storage_failed");
    }
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    // The local filesystem lookup may have taken time. Recheck the grant and
    // lease at the actual transaction boundary, not just on receipt.
    let admission_time = now();
    if request
        .lease_expires
        .is_none_or(|value| value <= admission_time)
        || !same_grant(&tx, &request, admission_time)
    {
        return Err("reservation_stale");
    }
    let accepted = audit::accept_message_in_transaction(
        &tx,
        audit::AcceptMessageInput {
            conversation_id: &request.chat,
            workspace_id: &workspace_id,
            task_id: &request.task,
            client_message_id: &request.message,
            authoritative_payload: &draft.authoritative_payload,
            renderer_payload: &draft.renderer_payload,
            content_hash: &request.goal_digest,
            timestamp_ms: current,
        },
    )
    .map_err(|_| "conversation_accept_failed")?;
    if accepted.deduplicated
        || accepted.task_id != request.task
        || !audit::claim_message_dispatch(&tx, &request.chat, &request.message)
            .map_err(|_| "conversation_accept_failed")?
    {
        return Err("conversation_accept_failed");
    }
    let event = crate::conversation_event_log::renderer_event(&accepted.event)
        .map_err(|_| "storage_failed")?;
    let payload = serde_json::to_vec(&event).map_err(|_| "storage_failed")?;
    let sequence = LocalDatabase::append_event_in_transaction(
        &tx,
        &request.task,
        "conversation.event",
        &payload,
    )
    .map_err(|_| "storage_failed")?;
    // Commit a non-retriable fence before dispatch. A process failure in the
    // following window is honestly unknown, not another task attempt.
    if tx.execute("UPDATE local_assistant_chat_requests SET state='dispatch_unknown',goal='',lease=NULL,owner_session=NULL
        WHERE connection_id=?1 AND operation_id=?2 AND state='leased'",params![connection,input.operation_id]).map_err(|_|"storage_failed")?!=1 {
        return Err("reservation_stale");
    }
    tx.commit().map_err(|_| "storage_failed")?;
    // Still holding the grant database lock, perform a bounded nonwaiting
    // enqueue so revocation cannot slip between grant recheck and dispatch.
    // The coordinator cannot block us waiting for the journal lock.
    let still_authorized = same_project(&db, &request)
        && same_grant(db.connection(), &request, now())
        && request
            .lease_expires
            .is_some_and(|deadline| deadline > now());
    let dispatched = still_authorized
        && coordinator
            .try_dispatch(crate::CoreCommand::StartTask {
                task_id: request.task.clone(),
                prompt: request.goal,
                workspace_root: Some(std::path::PathBuf::from(&record.workspace_path)),
                hive_project_root: None,
                hive_project_id: None,
                preferred_route_hint: Some("cloud".into()),
                conversation: Some(crate::ConversationTaskContext {
                    conversation_id: request.chat.clone(),
                    before_sequence: accepted.event.sequence,
                }),
                goal_id: None,
                session_binding: Some(crate::SessionBinding {
                    permission_mode: Some(evohime_permissions::PermissionMode::Deny),
                    ..Default::default()
                }),
            })
            .is_ok();
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    audit::finish_message_dispatch(&tx, &request.chat, &request.message, dispatched)
        .map_err(|_| "storage_failed")?;
    tx.execute(
        "UPDATE local_assistant_chat_requests SET state=?3,error_code=?4
        WHERE connection_id=?1 AND operation_id=?2 AND state='dispatch_unknown'",
        params![
            connection,
            input.operation_id,
            if dispatched { "admitted" } else { "rejected" },
            if dispatched {
                None
            } else if still_authorized {
                Some("task_queue_unavailable")
            } else {
                Some("project_or_grant_changed")
            }
        ],
    )
    .map_err(|_| "storage_failed")?;
    tx.commit().map_err(|_| "storage_failed")?;
    coordinator.notify_journalled(sequence.max(0) as u64);
    view(
        db.connection(),
        &load(db.connection(), connection, &input.operation_id)?.ok_or("storage_failed")?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_generation_is_opaque_and_rotates_on_gateway_or_identity_change() {
        let first = std::sync::Arc::new(());
        let next = std::sync::Arc::new(());
        let mut slot = None;
        let old = observed_generation(&mut slot, &first, "private-config-name");
        assert_eq!(
            old,
            observed_generation(&mut slot, &first, "private-config-name")
        );
        let changed = observed_generation(&mut slot, &first, "changed-private-config");
        assert_ne!(old, changed);
        let replaced = observed_generation(&mut slot, &next, "changed-private-config");
        assert_ne!(changed, replaced);
        assert!(super::valid_proposal_id(&replaced.0));
        assert!(super::valid_proposal_id(&replaced.1));
        assert_ne!(replaced.0, replaced.1);
        assert!(!format!("{replaced:?}").contains("private"));
        let unavailable = unavailable_route_catalog();
        assert_eq!(unavailable["selection_available"], false);
        assert_eq!(unavailable["routes"], json!([]));
    }

    #[test]
    fn only_native_shell_registration_ids_are_eligible() {
        assert!(!shell_project_id("project-name"));
        assert!(!shell_project_id("shell-project-../../repo"));
        assert!(shell_project_id(&format!(
            "shell-project-{}",
            "a".repeat(64)
        )));
        assert!(!shell_project_id(&format!(
            "shell-project-{}",
            "A".repeat(64)
        )));
    }

    #[test]
    fn expired_owner_lease_is_non_retriable_and_clears_prompt() {
        let db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        db.execute("INSERT INTO local_assistant_chat_requests
            (connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,goal_digest,goal,
            chat_id,task_id,message_id,state,created_at,expires_at,lease,owner_session,lease_expires)
            VALUES('c','o',1,'p','i',1,'digest','private goal','chat','task','message','leased',1,100,'lease','session',10)",[]).unwrap();
        expire(&db, 10).unwrap();
        let receipt = load(&db, "c", "o").unwrap().unwrap();
        assert_eq!(receipt.state, "expired");
        assert!(receipt.goal.is_empty());
        assert!(receipt.lease.is_none());
        assert!(receipt.session.is_none());
        let value = view(&db, &receipt).unwrap();
        assert_eq!(value["error_code"], "owner_shell_unavailable");
        assert!(value.get("task_id").is_none());
        assert_eq!(value["effective_settings"], effective_task_settings());
    }

    #[test]
    fn admitted_execution_state_uses_exact_durable_terminal_projection() {
        let db = Connection::open_in_memory().unwrap();
        schema(&db).unwrap();
        db.execute_batch(
            "CREATE TABLE conversation_log_events (
                conversation_id TEXT NOT NULL, task_id TEXT NOT NULL,
                sequence INTEGER NOT NULL, kind TEXT NOT NULL, renderer_payload BLOB NOT NULL
            );
            INSERT INTO local_assistant_chat_requests
                (connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,goal_digest,goal,
                chat_id,task_id,message_id,state,created_at,expires_at)
                VALUES('connection','operation',1,'project','identity',1,'digest','',
                'chat','task','message','admitted',1,100)",
        )
        .unwrap();
        let request = load(&db, "connection", "operation").unwrap().unwrap();
        let insert = |chat: &str, task: &str, sequence: i64, kind: &str, payload: &[u8]| {
            db.execute(
                "INSERT INTO conversation_log_events VALUES(?1,?2,?3,?4,?5)",
                params![chat, task, sequence, kind, payload],
            )
            .unwrap();
        };
        let state = || view(&db, &request).unwrap()["execution_state"].clone();
        assert_eq!(state(), "queued");
        insert("chat", "task", 1, "task_started", b"{}");
        let projected = crate::conversation_event_log::project_core_event(
            "task.completed",
            &serde_json::to_vec(&crate::CoreEvent::TaskCompleted {
                task_id: "task".into(),
                final_message: "private answer".into(),
                terminal_status: None,
            })
            .unwrap(),
        )
        .unwrap();
        let terminal = projected
            .iter()
            .find(|event| event.kind == "task_completed")
            .unwrap();
        let terminal_payload: Value = serde_json::from_slice(&terminal.renderer_payload).unwrap();
        assert_eq!(terminal_payload.get("terminal_status"), Some(&Value::Null));
        insert(
            "other-chat",
            "task",
            100,
            &terminal.kind,
            &terminal.renderer_payload,
        );
        insert(
            "chat",
            "other-task",
            101,
            &terminal.kind,
            &terminal.renderer_payload,
        );
        assert_eq!(state(), "started");
        insert(
            "chat",
            "task",
            2,
            &terminal.kind,
            &terminal.renderer_payload,
        );
        assert_eq!(state(), "completed");
        assert!(!view(&db, &request)
            .unwrap()
            .to_string()
            .contains("private answer"));

        for (index, (payload, expected)) in [
            (json!({}), "unknown"),
            (json!({"terminal_status":false}), "unknown"),
            (json!({"terminal_status":"unrecognized"}), "unknown"),
            (json!({"terminal_status":"partial"}), "partial"),
            (
                json!({"terminal_status":"waiting_for_ci"}),
                "waiting_for_ci",
            ),
            (
                json!({"terminal_status":"budget_exhausted"}),
                "budget_exhausted",
            ),
            (json!({"terminal_status":"success"}), "completed"),
        ]
        .into_iter()
        .enumerate()
        {
            insert(
                "chat",
                "task",
                index as i64 + 3,
                "task_completed",
                &serde_json::to_vec(&payload).unwrap(),
            );
            assert_eq!(state(), expected);
        }
        insert("chat", "task", 20, "task_completed", b"not-json");
        assert_eq!(state(), "unknown");
        insert("chat", "task", 21, "task_failed", b"{}");
        assert_eq!(state(), "failed");
        insert("chat", "task", 22, "task_stopped", b"{}");
        assert_eq!(state(), "stopped");
    }

    #[tokio::test]
    async fn inventory_rechecks_authorization_and_excludes_stale_or_generic_records() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("good");
        let stale = dir.path().join("stale");
        let generic = dir.path().join("generic");
        for path in [&good, &stale, &generic] {
            std::fs::create_dir(path).unwrap();
        }
        let journal = crate::EventJournal::open(dir.path().join("events.db")).unwrap();
        let good_path = good.to_str().unwrap();
        let stale_path = stale.to_str().unwrap();
        let good_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(good_path)
        );
        let stale_id = format!(
            "shell-project-{}",
            crate::task_memory::project_scope_id(stale_path)
        );
        {
            let database = journal.database().lock().await;
            for (id, path, title) in [
                (&good_id, good_path, "Available"),
                (&stale_id, stale_path, "Missing"),
            ] {
                let request =
                    serde_json::from_value(json!({"title":title,"workspace_path":path})).unwrap();
                crate::typed_agent_handoff_contract::register_shell_project(
                    &database, id, 0, request,
                )
                .unwrap();
            }
            database
                .create_project("generic-id", "Not native", generic.to_str().unwrap(), None)
                .unwrap();
        }
        std::fs::remove_dir(&stale).unwrap();
        let bridge = IpcBridge::new(journal);
        assert_eq!(
            project_inventory(&bridge, |_| Err("permission_denied")).await,
            Err("permission_denied")
        );
        let result = project_inventory(&bridge, |_| Ok(())).await.unwrap();
        let projects = result["projects"].as_array().unwrap();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0]["project_id"].as_str(), Some(good_id.as_str()));
        assert_eq!(projects[0]["label"], "Available");
        assert_eq!(projects[0]["identity_digest"].as_str().unwrap().len(), 64);
        assert!(!result.to_string().contains(good_path));
        assert!(!result.to_string().contains(stale_path));
        assert!(!result.to_string().contains("generic-id"));
    }
}
