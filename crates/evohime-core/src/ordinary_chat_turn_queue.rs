//! Durable local-owner FIFO for ordinary project conversations. Queue acceptance
//! is intentionally separate from conversation acceptance: the previous
//! assistant answer must be in history before the next user turn is accepted.
use evohime_local_storage::{domains::audit, LocalDatabase};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

const MAX_PENDING_CHAT: i64 = 16;
const MAX_PENDING_TOTAL: i64 = 128;
const MAX_INTENT_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Turn {
    pub conversation_id: String,
    pub task_id: String,
    pub client_message_id: String,
    pub prompt: String,
    pub workspace_path: String,
    pub canonical_workspace: String,
    pub project_id: String,
    pub project_version: i64,
    pub identity_digest: String,
    pub preferred_route_hint: Option<String>,
    pub goal_id: Option<String>,
    pub session_binding: Option<crate::SessionBinding>,
    pub workspace_selection_version: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_authority: Option<crate::local_assistant_followup::Authority>,
}

pub(crate) fn generation() -> &'static str {
    static GENERATION: OnceLock<String> = OnceLock::new();
    GENERATION.get_or_init(|| uuid::Uuid::new_v4().to_string())
}

pub(crate) fn ordinary_chat_id(value: &str) -> bool {
    uuid::Uuid::parse_str(value)
        .is_ok_and(|id| id.get_version_num() == 4 && id.to_string() == value)
}

pub(crate) fn schema(db: &Connection) -> Result<(), rusqlite::Error> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS ordinary_chat_turn_queue (
        ordinal INTEGER PRIMARY KEY AUTOINCREMENT,
        conversation_id TEXT NOT NULL, task_id TEXT NOT NULL UNIQUE,
        client_message_id TEXT NOT NULL, intent_json BLOB NOT NULL,
        intent_digest TEXT NOT NULL, generation TEXT NOT NULL,
        state TEXT NOT NULL CHECK(state IN ('queued','leased','paused','claimed','dispatch_unknown','dispatched','settled','rejected')),
        lease TEXT, owner_session TEXT, lease_expires INTEGER,
        UNIQUE(conversation_id,client_message_id)
    );
    CREATE INDEX IF NOT EXISTS idx_ordinary_chat_queue_head
    ON ordinary_chat_turn_queue(conversation_id,state,ordinal);")
}

/// Legacy direct conversation acceptance must not race an existing durable FIFO.
pub(crate) fn has_unsettled(db: &Connection, conversation_id: &str) -> rusqlite::Result<bool> {
    let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='ordinary_chat_turn_queue')",[],|r|r.get(0))?;
    if !exists {
        return Ok(false);
    }
    db.query_row("SELECT EXISTS(SELECT 1 FROM ordinary_chat_turn_queue WHERE conversation_id=?1 AND state NOT IN ('settled','rejected'))",[conversation_id],|r|r.get(0))
}

fn err<T>(result: Result<T, rusqlite::Error>) -> Result<T, &'static str> {
    result.map_err(|_| "storage_failed")
}
fn current_time() -> i64 {
    crate::task_memory::now_millis() as i64
}

fn event_tx(
    tx: &Transaction<'_>,
    turn: &Turn,
    kind: &str,
    code: &str,
) -> Result<u64, &'static str> {
    let payload =
        serde_json::to_vec(&serde_json::json!({"state":if kind=="task_queue_paused"{"paused"}else{code},"reason_code":if kind=="task_queue_paused"{Some(code)}else{None}})).map_err(|_| "storage_failed")?;
    let workspace_id = crate::task_memory::project_scope_id(&turn.workspace_path);
    // No accepted user message or prompt is exposed at queue admission.
    // The local Shell owns the queued text; the Core acceptance comes later.
    let stored = audit::append_event_in_transaction(
        tx,
        audit::NewConversationEvent {
            conversation_id: &turn.conversation_id,
            workspace_id: &workspace_id,
            kind,
            category: "task",
            authoritative_payload: &payload,
            renderer_payload: &payload,
            correlation_id: Some(&turn.task_id),
            causation_id: None,
            task_id: Some(&turn.task_id),
            run_id: None,
            turn_id: None,
            client_message_id: None,
            persistence_class: "durable",
            sensitivity: "metadata",
            timestamp_ms: current_time(),
        },
    )
    .map_err(|_| "conversation_accept_failed")?;
    let renderer =
        crate::conversation_event_log::renderer_event(&stored).map_err(|_| "storage_failed")?;
    let bytes = serde_json::to_vec(&renderer).map_err(|_| "storage_failed")?;
    let sequence =
        LocalDatabase::append_event_in_transaction(tx, &turn.task_id, "conversation.event", &bytes)
            .map_err(|_| "storage_failed")?;
    Ok(sequence.max(0) as u64)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Admission {
    pub state: String,
    pub sequence: Option<u64>,
}

fn enqueue(
    db: &Connection,
    turn: &Turn,
    owner_generation: &str,
) -> Result<Admission, &'static str> {
    err(schema(db))?;
    let tx = err(Transaction::new_unchecked(
        db,
        TransactionBehavior::Immediate,
    ))?;
    let result = enqueue_in_transaction(&tx, turn, owner_generation)?;
    err(tx.commit())?;
    Ok(result)
}
pub(crate) fn enqueue_in_transaction(
    tx: &Transaction<'_>,
    turn: &Turn,
    owner_generation: &str,
) -> Result<Admission, &'static str> {
    let valid_chat = match &turn.signed_authority {
        None => {
            ordinary_chat_id(&turn.conversation_id)
                && !crate::local_assistant_read_only::is_task(&turn.task_id)
        }
        Some(authority) => {
            crate::local_assistant_followup::matches_chat(&turn.task_id, &turn.conversation_id)
                && crate::local_assistant_followup::message_for(&turn.task_id).as_deref()
                    == Some(&turn.client_message_id)
                && crate::local_assistant_followup::row_matches(tx, authority, turn)
                && followup_lineage_valid(tx, turn)
        }
    };
    if !valid_chat
        || turn.task_id.is_empty()
        || turn.client_message_id.is_empty()
        || turn.workspace_path.is_empty()
        || turn.prompt.trim().is_empty()
        || turn
            .session_binding
            .as_ref()
            .and_then(|b| b.permission_mode)
            .is_none()
    {
        return Err("invalid_request");
    }
    let bytes = serde_json::to_vec(turn).map_err(|_| "invalid_request")?;
    if bytes.len() > MAX_INTENT_BYTES {
        return Err("invalid_request");
    }
    let digest = crate::sha256_hex(&bytes);
    if crate::local_assistant_chat_lifecycle::admission_fenced(
        tx,
        Some(&turn.conversation_id),
        &turn.task_id,
    )
    .map_err(|_| "storage_failed")?
    {
        return Err("chat_lifecycle_fenced");
    }
    let previous:Option<(String,String,String)>=err(tx.query_row(
        "SELECT intent_digest,state,generation FROM ordinary_chat_turn_queue WHERE conversation_id=?1 AND client_message_id=?2",
        params![turn.conversation_id,turn.client_message_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))
    ).optional())?;
    if let Some((old, state, owner)) = previous {
        if old != digest {
            return Err("idempotency_conflict");
        }
        // Only explicit identical submission resumes an unclaimed old generation
        // or a paused (not dispatched) row. Never replay a claimed outcome.
        let resume = (state == "queued" && owner != owner_generation) || state == "paused";
        let sequence = if resume {
            err(tx.execute("UPDATE ordinary_chat_turn_queue SET generation=?3,state='queued',lease=NULL,owner_session=NULL,lease_expires=NULL WHERE conversation_id=?1 AND client_message_id=?2 AND state IN ('queued','paused')",params![turn.conversation_id,turn.client_message_id,owner_generation]))?;
            Some(event_tx(tx, turn, "task_queued", "queued")?)
        } else {
            None
        };
        return Ok(Admission {
            state: if resume || state == "leased" {
                "queued".into()
            } else {
                state
            },
            sequence,
        });
    }
    // A replay of a pre-FIFO accepted turn must not create another queue row.
    let old_audit:Option<(String,String)>=err(tx.query_row(
        "SELECT task_id,content_hash FROM conversation_log_client_messages WHERE conversation_id=?1 AND client_message_id=?2",
        params![turn.conversation_id,turn.client_message_id],|r|Ok((r.get(0)?,r.get(1)?))).optional())?;
    if let Some((task, hash)) = old_audit {
        if task != turn.task_id || hash != crate::sha256_hex(turn.prompt.as_bytes()) {
            return Err("idempotency_conflict");
        }
        return Ok(Admission {
            state: "dispatched".into(),
            sequence: None,
        });
    }
    let (own,all):(i64,i64)=err(tx.query_row(
        "SELECT COUNT(CASE WHEN conversation_id=?1 THEN 1 END),COUNT(*) FROM ordinary_chat_turn_queue
         WHERE state IN ('queued','leased','paused','claimed','dispatch_unknown')",
        [&turn.conversation_id],|r|Ok((r.get(0)?,r.get(1)?))))?;
    if own >= MAX_PENDING_CHAT || all >= MAX_PENDING_TOTAL {
        return Err("task_queue_unavailable");
    }
    err(tx.execute("INSERT INTO ordinary_chat_turn_queue(conversation_id,task_id,client_message_id,intent_json,intent_digest,generation,state)
      VALUES(?1,?2,?3,?4,?5,?6,'queued')",params![turn.conversation_id,turn.task_id,turn.client_message_id,bytes,digest,owner_generation]))?;
    let sequence = event_tx(tx, turn, "task_queued", "queued")?;
    Ok(Admission {
        state: "queued".into(),
        sequence: Some(sequence),
    })
}

fn terminal_safe(db: &Connection, conversation: &str, task: &str) -> Result<bool, &'static str> {
    let row:Option<(String,Vec<u8>)>=err(db.query_row(
        "SELECT kind,renderer_payload FROM conversation_log_events WHERE conversation_id=?1 AND task_id=?2
         AND kind IN ('task_completed','task_failed','task_stopped') ORDER BY sequence DESC LIMIT 1",
        params![conversation,task],|r|Ok((r.get(0)?,r.get(1)?))).optional())?;
    Ok(match row {
        Some((kind, bytes)) if kind == "task_completed" => {
            let value: Option<serde_json::Value> = serde_json::from_slice(&bytes).ok();
            match value.as_ref().and_then(|v| v.get("terminal_status")) {
                Some(serde_json::Value::Null) => true,
                Some(serde_json::Value::String(status)) => {
                    matches!(status.as_str(), "success" | "partial" | "budget_exhausted")
                }
                _ => false,
            }
        }
        Some((kind, bytes)) if kind == "task_failed" => {
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                return Ok(false);
            };
            matches!(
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
            )
        }
        Some((kind, _)) if kind == "task_stopped" => true,
        _ => false,
    })
}

#[derive(Debug)]
enum Step {
    Stop,
    Wait,
    CheckPredecessor(String),
    CheckLegacy(Vec<String>),
}
fn inspect(db: &Connection, turn: &Turn, owner_generation: &str) -> Result<Step, &'static str> {
    let own: Option<(String, String)> = err(db
        .query_row(
            "SELECT state,generation FROM ordinary_chat_turn_queue WHERE task_id=?1",
            [&turn.task_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional())?;
    if own
        .as_ref()
        .is_none_or(|(state, owner)| state != "queued" || owner != owner_generation)
    {
        return Ok(Step::Stop);
    }
    let head: Option<(String, String)> = err(db
        .query_row(
            "SELECT task_id,state FROM ordinary_chat_turn_queue WHERE conversation_id=?1
         AND state NOT IN ('settled','rejected') ORDER BY ordinal LIMIT 1",
            [&turn.conversation_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional())?;
    let Some((task, state)) = head else {
        return Ok(Step::Stop);
    };
    if task != turn.task_id {
        if matches!(state.as_str(), "dispatch_unknown" | "dispatched")
            && terminal_safe(db, &turn.conversation_id, &task)?
        {
            return Ok(Step::CheckPredecessor(task));
        }
        return Ok(Step::Wait);
    }
    Ok(match legacy_ready(db, turn)? {
        Some(ids) => Step::CheckLegacy(ids),
        None => Step::Wait,
    })
}
fn legacy_ready(db: &Connection, turn: &Turn) -> Result<Option<Vec<String>>, &'static str> {
    // Before introduction of the FIFO the conversation may already have an
    // admitted task. The durable predecessor must be terminal, not merely
    // queued by the IPC transport. Check all existing dispatched IDs.
    let mut statement=err(db.prepare("SELECT task_id FROM conversation_log_client_messages
      WHERE conversation_id=?1 AND dispatch_state IN ('accepted','dispatching','dispatched') ORDER BY event_sequence DESC LIMIT 513"))?;
    let ids = err(statement.query_map([&turn.conversation_id], |r| r.get::<_, String>(0)))?;
    let ids = err(ids.collect::<Result<Vec<_>, _>>())?;
    for id in &ids {
        if !terminal_safe(db, &turn.conversation_id, id)? {
            return Ok(None);
        }
    }
    if ids.len() > 512 {
        return Ok(None);
    }
    Ok(Some(ids))
}

fn settle(db: &Connection, conversation: &str, previous: &str) -> Result<(), &'static str> {
    if terminal_safe(db, conversation, previous)? {
        err(db.execute("UPDATE ordinary_chat_turn_queue SET state='settled' WHERE conversation_id=?1 AND task_id=?2 AND state IN ('dispatch_unknown','dispatched')",
          params![conversation,previous]))?;
    }
    Ok(())
}
fn followup_lineage_valid(db: &Connection, turn: &Turn) -> bool {
    turn.signed_authority.as_ref().is_none_or(|authority| {
        crate::local_assistant_followup::lineage(
            db,
            authority,
            &turn.conversation_id,
            &turn.project_id,
            &turn.identity_digest,
            turn.project_version,
            &crate::task_memory::project_scope_id(&turn.workspace_path),
        )
    })
}
fn same_project(db: &LocalDatabase, turn: &Turn) -> bool {
    if !crate::ipc_bridge::ipc_bridge_ambient_workflow::local_assistant_project_admitted(
        db.connection(),
        &turn.project_id,
    )
    .unwrap_or(false)
    {
        return false;
    }
    db.get_project(&turn.project_id)
        .ok()
        .flatten()
        .is_some_and(|record| {
            record.workspace_path == turn.workspace_path
                && crate::typed_agent_handoff_contract::resolve_project_identity(&record).is_ok_and(
                    |identity| {
                        identity.identity_digest == turn.identity_digest
                            && identity.project_version == turn.project_version
                            && identity.canonical_workspace == turn.canonical_workspace
                    },
                )
        })
}
pub(crate) async fn accept(
    journal: &crate::EventJournal,
    coordinator: &crate::TaskCoordinator,
    turn: &Turn,
) -> Result<String, &'static str> {
    let db = journal.database().lock().await;
    if !same_project(&db, turn) {
        return Err("project_not_available");
    }
    let admission = enqueue(db.connection(), turn, generation())?;
    if let Some(sequence) = admission.sequence {
        coordinator.notify_journalled(sequence)
    }
    Ok(admission.state)
}
fn pause(
    db: &Connection,
    coordinator: &crate::TaskCoordinator,
    turn: &Turn,
    reason: &str,
) -> Result<(), &'static str> {
    let tx = err(Transaction::new_unchecked(
        db,
        TransactionBehavior::Immediate,
    ))?;
    if err(tx.execute("UPDATE ordinary_chat_turn_queue SET state='paused',lease=NULL,owner_session=NULL,lease_expires=NULL WHERE task_id=?1 AND state IN ('leased','queued')",[&turn.task_id]))?==1{
        let sequence=event_tx(&tx,turn,"task_queue_paused",reason)?;
        err(tx.commit())?;coordinator.notify_journalled(sequence);
    }
    Ok(())
}
fn pending_turns(
    db: &Connection,
    sql: &str,
    parameters: impl rusqlite::Params,
) -> Result<Vec<Turn>, &'static str> {
    let mut statement = err(db.prepare(sql))?;
    let rows = err(statement.query_map(parameters, |row| row.get::<_, Vec<u8>>(0)))?;
    err(rows.collect::<Result<Vec<_>, _>>())?
        .iter()
        .map(|bytes| serde_json::from_slice(bytes).map_err(|_| "storage_failed"))
        .collect()
}
/// Poll in the authenticated owner Main lane. No task-specific background loop,
/// no automatically resumed older process rows, no model call until owner ack.
pub(crate) async fn owner_poll(
    journal: &crate::EventJournal,
    coordinator: &crate::TaskCoordinator,
    session: &str,
    bridge: &crate::IpcBridge,
    supports_signed: bool,
) -> Result<serde_json::Value, &'static str> {
    if session.is_empty() {
        return Err("permission_denied");
    }
    let (terminal, candidates) = {
        let db = journal.database().lock().await;
        err(schema(db.connection()))?;
        for turn in pending_turns(db.connection(),"SELECT intent_json FROM ordinary_chat_turn_queue WHERE state='queued' AND generation<>?1 ORDER BY ordinal LIMIT 64",[generation()])?{
            pause(db.connection(),coordinator,&turn,"core_restarted")?;
        }
        for turn in pending_turns(db.connection(),"SELECT intent_json FROM ordinary_chat_turn_queue WHERE state='leased' AND (lease_expires<=?1 OR generation<>?2) LIMIT 64",params![current_time(),generation()])?{
            pause(db.connection(),coordinator,&turn,"owner_lease_expired")?;
        }
        let mut statement=err(db.connection().prepare("SELECT conversation_id,task_id FROM ordinary_chat_turn_queue WHERE state IN ('dispatch_unknown','dispatched') AND EXISTS(SELECT 1 FROM conversation_log_events e WHERE e.conversation_id=ordinary_chat_turn_queue.conversation_id AND e.task_id=ordinary_chat_turn_queue.task_id AND kind IN ('task_completed','task_failed','task_stopped')) ORDER BY ordinal LIMIT 128"))?;
        let rows =
            err(statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))))?;
        let terminal = err(rows.collect::<Result<Vec<_>, _>>())?;
        let candidates=pending_turns(db.connection(),"SELECT intent_json FROM ordinary_chat_turn_queue WHERE state='queued' AND generation=?1 AND NOT EXISTS(
            SELECT 1 FROM ordinary_chat_turn_queue earlier WHERE earlier.conversation_id=ordinary_chat_turn_queue.conversation_id AND earlier.ordinal<ordinary_chat_turn_queue.ordinal AND earlier.state NOT IN ('settled','rejected')
            ) ORDER BY ordinal LIMIT 32",[generation()])?;
        (terminal, candidates)
    };
    for (chat, task) in terminal {
        let safe = {
            let db = journal.database().lock().await;
            terminal_safe(db.connection(), &chat, &task)?
        };
        if safe && !coordinator.has_active_task(&task).await {
            let db = journal.database().lock().await;
            settle(db.connection(), &chat, &task)?;
        }
    }
    for turn in candidates {
        if turn.signed_authority.is_some() && !supports_signed {
            continue;
        }
        let ready = {
            let db = journal.database().lock().await;
            inspect(db.connection(), &turn, generation())?
        };
        let ids = match ready {
            Step::CheckLegacy(ids) => ids,
            Step::CheckPredecessor(previous) => {
                if !coordinator.has_active_task(&previous).await {
                    let db = journal.database().lock().await;
                    settle(db.connection(), &turn.conversation_id, &previous)?;
                }
                continue;
            }
            Step::Stop | Step::Wait => continue,
        };
        let mut active = false;
        for id in &ids {
            if coordinator.has_active_task(id).await {
                active = true;
                break;
            }
        }
        if active {
            continue;
        }
        // Perform authenticated metadata-only refresh outside SQLite lock.
        if let Some(authority) = &turn.signed_authority {
            {
                let db = journal.database().lock().await;
                if !same_project(&db, &turn)
                    || !followup_lineage_valid(db.connection(), &turn)
                    || !crate::local_assistant_followup::row_matches(
                        db.connection(),
                        authority,
                        &turn,
                    )
                {
                    pause(
                        db.connection(),
                        coordinator,
                        &turn,
                        "followup_authority_changed",
                    )?;
                    continue;
                }
            }
            if bridge
                .refresh_signed_followup_gateway(&turn.task_id, authority)
                .await
                .is_err()
            {
                let db = journal.database().lock().await;
                pause(
                    db.connection(),
                    coordinator,
                    &turn,
                    "verified_free_route_unavailable",
                )?;
                continue;
            }
        }
        let db = journal.database().lock().await;
        if !matches!(inspect(db.connection(),&turn,generation())?,Step::CheckLegacy(ref current) if current==&ids)
        {
            continue;
        }
        let pause_reason = if !same_project(&db, &turn) {
            Some("project_changed")
        } else if !followup_lineage_valid(db.connection(), &turn) {
            Some("followup_authority_changed")
        } else if !bridge.signed_followup_gateway_current(&turn) {
            Some("verified_free_route_unavailable")
        } else {
            None
        };
        if let Some(reason) = pause_reason {
            pause(db.connection(), coordinator, &turn, reason)?;
            continue;
        }
        let lease = uuid::Uuid::new_v4().to_string();
        let deadline = current_time().saturating_add(15_000);
        if err(db.connection().execute("UPDATE ordinary_chat_turn_queue SET state='leased',lease=?2,owner_session=?3,lease_expires=?4 WHERE task_id=?1 AND state='queued' AND generation=?5",params![turn.task_id,lease,session,deadline,generation()]))?!=1{continue}
        let binding = turn.session_binding.as_ref().ok_or("invalid_request")?;
        let mut result = serde_json::json!({"request": {
            "chat_id":turn.conversation_id,"task_id":turn.task_id,"client_message_id":turn.client_message_id,
            "prompt_digest":crate::sha256_hex(turn.prompt.as_bytes()),
            "project_id":turn.project_id,"project_version":turn.project_version,"identity_digest":turn.identity_digest,
            "provider":binding.provider,"profile_id":binding.profile_id,"model":binding.model,
            "permission_mode":binding.permission_mode,"isolation_mode":binding.isolation_mode,
            "reasoning_effort":binding.reasoning_effort,"route_hint":turn.preferred_route_hint,
            "workspace_selection_version":turn.workspace_selection_version,
            "lease":lease,"lease_expires_at_ms":deadline
        }});
        if let Some(authority) = &turn.signed_authority {
            let request = &mut result["request"];
            request["authority"] = serde_json::json!("signed_followup");
            request["connection_id"] = serde_json::json!(authority.connection_id);
            request["grant_revision"] = serde_json::json!(authority.grant_revision);
            request["origin_task_id"] = serde_json::json!(authority.origin_task_id);
            request["goal"] = serde_json::json!(turn.prompt);
        }
        return Ok(result);
    }
    Ok(serde_json::json!({"request":null}))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Resume {
    pub conversation_id: String,
    pub task_id: String,
}
pub(crate) async fn owner_resume(
    journal: &crate::EventJournal,
    coordinator: &crate::TaskCoordinator,
    input: Resume,
) -> Result<serde_json::Value, &'static str> {
    if !ordinary_chat_id(&input.conversation_id) {
        return Err("invalid_request");
    }
    let db = journal.database().lock().await;
    err(schema(db.connection()))?;
    let row:Option<Vec<u8>>=err(db.connection().query_row("SELECT intent_json FROM ordinary_chat_turn_queue WHERE conversation_id=?1 AND task_id=?2 AND state IN ('queued','paused')",params![input.conversation_id,input.task_id],|r|r.get(0)).optional())?;
    let turn: Turn =
        serde_json::from_slice(&row.ok_or("queue_not_resumable")?).map_err(|_| "storage_failed")?;
    if !same_project(&db, &turn) {
        return Err("project_not_available");
    }
    let admission = enqueue(db.connection(), &turn, generation())?;
    if admission.state != "queued" {
        return Err("queue_not_resumable");
    }
    if let Some(sequence) = admission.sequence {
        coordinator.notify_journalled(sequence)
    }
    Ok(
        serde_json::json!({"state":"queued","task_id":turn.task_id,"conversation_id":turn.conversation_id}),
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OwnerAck {
    pub task_id: String,
    pub lease: String,
    pub outcome: String,
}
fn leased_turn(db: &Connection, session: &str, ack: &OwnerAck) -> Result<Turn, &'static str> {
    let row:Option<Vec<u8>>=err(db.query_row("SELECT intent_json FROM ordinary_chat_turn_queue WHERE task_id=?1 AND state='leased' AND lease=?2 AND owner_session=?3 AND lease_expires>?4 AND generation=?5",params![ack.task_id,ack.lease,session,current_time(),generation()],|r|r.get(0)).optional())?;
    serde_json::from_slice(&row.ok_or("queue_lease_stale")?).map_err(|_| "storage_failed")
}
pub(crate) async fn owner_ack(
    journal: &crate::EventJournal,
    coordinator: &crate::TaskCoordinator,
    session: &str,
    ack: OwnerAck,
    bridge: &crate::IpcBridge,
    supports_signed: bool,
) -> Result<serde_json::Value, &'static str> {
    if !matches!(ack.outcome.as_str(), "reserved" | "policy_changed") {
        return Err("invalid_request");
    }
    let (turn, ids) = {
        let db = journal.database().lock().await;
        let turn = leased_turn(db.connection(), session, &ack)?;
        let ids = legacy_ready(db.connection(), &turn)?;
        (turn, ids)
    };
    let mut active = false;
    if let Some(ids) = ids.as_ref() {
        for id in ids {
            if coordinator.has_active_task(id).await {
                active = true;
                break;
            }
        }
    }
    let db = journal.database().lock().await;
    if leased_turn(db.connection(), session, &ack)? != turn {
        return Err("queue_lease_stale");
    }
    if turn.signed_authority.is_some() && !supports_signed {
        return Err("permission_denied");
    }
    if ack.outcome != "reserved"
        || !same_project(&db, &turn)
        || !followup_lineage_valid(db.connection(), &turn)
        || !bridge.signed_followup_gateway_current(&turn)
        || active
        || ids.is_none()
        || legacy_ready(db.connection(), &turn)? != ids
    {
        pause(db.connection(), coordinator, &turn, "owner_policy_changed")?;
        return Ok(serde_json::json!({"state":"paused","task_id":turn.task_id}));
    }
    match dispatch(db.connection(), coordinator, &turn, &ack.lease, session) {
        Ok(dispatched) => Ok(
            serde_json::json!({"state":if dispatched{"dispatched"}else{"rejected"},"task_id":turn.task_id}),
        ),
        Err(error) => {
            pause(
                db.connection(),
                coordinator,
                &turn,
                "queue_dispatch_unavailable",
            )?;
            Err(error)
        }
    }
}

fn dispatch(
    db: &Connection,
    coordinator: &crate::TaskCoordinator,
    turn: &Turn,
    lease: &str,
    session: &str,
) -> Result<bool, &'static str> {
    let path = std::path::PathBuf::from(&turn.workspace_path);
    let canonical = path.canonicalize().map_err(|_| "workspace_unavailable")?;
    if canonical.to_str() != Some(&turn.canonical_workspace) || !canonical.is_dir() {
        return Err("workspace_unavailable");
    }
    let draft = crate::conversation_event_log::user_message_draft(&turn.prompt)
        .map_err(|_| "invalid_request")?;
    let tx = err(Transaction::new_unchecked(
        db,
        TransactionBehavior::Immediate,
    ))?;
    if crate::local_assistant_chat_lifecycle::admission_fenced(
        &tx,
        Some(&turn.conversation_id),
        &turn.task_id,
    )
    .map_err(|_| "storage_failed")?
    {
        return Err("chat_lifecycle_fenced");
    }
    if !followup_lineage_valid(&tx, turn)
        || turn.signed_authority.as_ref().is_some_and(|authority| {
            !crate::local_assistant_followup::row_matches(&tx, authority, turn)
        })
    {
        return Err("followup_authority_changed");
    }
    // An actual transaction fence: no duplicate or stale head can dispatch.
    if err(tx.execute("UPDATE ordinary_chat_turn_queue SET state='claimed' WHERE task_id=?1 AND state='leased' AND generation=?2 AND lease=?4 AND owner_session=?5 AND lease_expires>?6
        AND NOT EXISTS(SELECT 1 FROM ordinary_chat_turn_queue ahead WHERE ahead.conversation_id=?3 AND ahead.ordinal<
        (SELECT ordinal FROM ordinary_chat_turn_queue WHERE task_id=?1) AND ahead.state NOT IN ('settled','rejected'))",
        params![turn.task_id,generation(),turn.conversation_id,lease,session,current_time()]))?!=1{return Err("queue_conflict")}
    let workspace_id = crate::task_memory::project_scope_id(&turn.workspace_path);
    let digest = crate::sha256_hex(turn.prompt.as_bytes());
    let accepted = audit::accept_message_in_transaction(
        &tx,
        audit::AcceptMessageInput {
            conversation_id: &turn.conversation_id,
            workspace_id: &workspace_id,
            task_id: &turn.task_id,
            client_message_id: &turn.client_message_id,
            authoritative_payload: &draft.authoritative_payload,
            renderer_payload: &draft.renderer_payload,
            content_hash: &digest,
            timestamp_ms: current_time(),
        },
    )
    .map_err(|_| "conversation_accept_failed")?;
    if accepted.deduplicated
        || accepted.task_id != turn.task_id
        || !audit::claim_message_dispatch(&tx, &turn.conversation_id, &turn.client_message_id)
            .map_err(|_| "conversation_accept_failed")?
    {
        return Err("conversation_accept_failed");
    }
    if let Some(receipt) = turn
        .session_binding
        .as_ref()
        .and_then(|b| b.pinned_workspace.as_ref())
    {
        let bytes = serde_json::to_vec(receipt).map_err(|_| "invalid_workspace_binding")?;
        evohime_local_storage::workspace_sets_store::bind_run(
            &tx,
            &turn.task_id,
            receipt.set_id(),
            turn.workspace_selection_version
                .ok_or("invalid_workspace_binding")?,
            &bytes,
            current_time(),
        )
        .map_err(|_| "invalid_workspace_binding")?;
    }
    let event = crate::conversation_event_log::renderer_event(&accepted.event)
        .map_err(|_| "storage_failed")?;
    let payload = serde_json::to_vec(&event).map_err(|_| "storage_failed")?;
    let sequence = LocalDatabase::append_event_in_transaction(
        &tx,
        &turn.task_id,
        "conversation.event",
        &payload,
    )
    .map_err(|_| "storage_failed")?;
    err(tx.execute("UPDATE ordinary_chat_turn_queue SET state='dispatch_unknown',intent_json=X'' WHERE task_id=?1 AND state='claimed'",[&turn.task_id]))?;
    err(tx.commit())?;
    let result = coordinator.try_dispatch(crate::CoreCommand::StartTask {
        task_id: turn.task_id.clone(),
        prompt: turn.prompt.clone(),
        workspace_root: Some(path),
        hive_project_root: None,
        hive_project_id: None,
        preferred_route_hint: turn.preferred_route_hint.clone(),
        conversation: Some(crate::ConversationTaskContext {
            conversation_id: turn.conversation_id.clone(),
            before_sequence: accepted.event.sequence,
        }),
        goal_id: turn.goal_id.clone(),
        session_binding: turn.session_binding.clone(),
    });
    let tx = err(Transaction::new_unchecked(
        db,
        TransactionBehavior::Immediate,
    ))?;
    audit::finish_message_dispatch(
        &tx,
        &turn.conversation_id,
        &turn.client_message_id,
        result.is_ok(),
    )
    .map_err(|_| "storage_failed")?;
    err(tx.execute("UPDATE ordinary_chat_turn_queue SET state=?2 WHERE task_id=?1 AND state='dispatch_unknown'",
        params![turn.task_id,if result.is_ok(){"dispatched"}else{"rejected"}]))?;
    let failure_sequence = if result.is_err() {
        if turn.signed_authority.is_some() {
            crate::local_assistant_followup::forget_gateway(&turn.task_id);
        }
        Some(event_tx(
            &tx,
            turn,
            "task_failed",
            "queue_dispatch_unavailable",
        )?)
    } else {
        None
    };
    err(tx.commit())?;
    coordinator.notify_journalled(sequence.max(0) as u64);
    if let Some(sequence) = failure_sequence {
        coordinator.notify_journalled(sequence)
    }
    Ok(result.is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn turn(n: &str) -> Turn {
        Turn {
            conversation_id: "11111111-1111-4111-8111-111111111111".into(),
            task_id: format!("task-{n}"),
            client_message_id: format!("message-{n}"),
            prompt: format!("prompt-{n}"),
            workspace_path: "workspace".into(),
            canonical_workspace: "workspace".into(),
            project_id: "project".into(),
            project_version: 1,
            identity_digest: "digest".into(),
            preferred_route_hint: Some("cloud".into()),
            goal_id: None,
            session_binding: Some(crate::SessionBinding {
                permission_mode: Some(evohime_permissions::PermissionMode::Deny),
                ..Default::default()
            }),
            workspace_selection_version: None,
            signed_authority: None,
        }
    }
    #[test]
    fn exact_queue_idempotency_fifo_and_restart_explicit_resume() {
        let dir = tempfile::tempdir().unwrap();
        let db = LocalDatabase::open(dir.path().join("journal.db")).unwrap();
        let c = db.connection();
        let first = turn("one");
        let second = turn("two");
        assert_eq!(enqueue(c, &first, "owner-one").unwrap().state, "queued");
        assert!(enqueue(c, &first, "owner-one").unwrap().sequence.is_none());
        let mut conflict = first.clone();
        conflict.prompt = "different".into();
        assert_eq!(
            enqueue(c, &conflict, "owner-one"),
            Err("idempotency_conflict")
        );
        assert_eq!(enqueue(c, &second, "owner-one").unwrap().state, "queued");
        assert!(matches!(
            inspect(c, &first, "owner-one").unwrap(),
            Step::CheckLegacy(_)
        ));
        assert!(matches!(
            inspect(c, &second, "owner-one").unwrap(),
            Step::Wait
        ));
        // No queued user prompt has entered actual model conversation history.
        let count: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM conversation_log_client_messages",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        assert!(matches!(
            inspect(c, &first, "owner-two").unwrap(),
            Step::Stop
        ));
        assert!(enqueue(c, &first, "owner-two").unwrap().sequence.is_some());
        assert!(matches!(
            inspect(c, &second, "owner-two").unwrap(),
            Step::Stop
        ));
        c.execute(
            "UPDATE ordinary_chat_turn_queue SET state='dispatch_unknown' WHERE task_id=?1",
            [&first.task_id],
        )
        .unwrap();
        assert_eq!(
            enqueue(c, &first, "owner-two").unwrap().state,
            "dispatch_unknown"
        );
        assert!(enqueue(c, &second, "owner-two").unwrap().sequence.is_some());
        assert!(matches!(
            inspect(c, &second, "owner-two").unwrap(),
            Step::Wait
        ));
    }
    #[test]
    fn only_exact_terminal_outcome_unblocks_next() {
        let dir = tempfile::tempdir().unwrap();
        let db = LocalDatabase::open(dir.path().join("journal.db")).unwrap();
        let c = db.connection();
        let first = turn("one");
        let second = turn("two");
        enqueue(c, &first, "owner").unwrap();
        enqueue(c, &second, "owner").unwrap();
        c.execute(
            "UPDATE ordinary_chat_turn_queue SET state='dispatched' WHERE task_id=?1",
            [&first.task_id],
        )
        .unwrap();
        let tx = c.unchecked_transaction().unwrap();
        let payload = br#"{"terminal_status":"waiting_for_ci"}"#;
        audit::append_event_in_transaction(
            &tx,
            audit::NewConversationEvent {
                conversation_id: &first.conversation_id,
                workspace_id: &crate::task_memory::project_scope_id(&first.workspace_path),
                kind: "task_completed",
                category: "task",
                authoritative_payload: payload,
                renderer_payload: payload,
                correlation_id: None,
                causation_id: None,
                task_id: Some(&first.task_id),
                run_id: None,
                turn_id: None,
                client_message_id: None,
                persistence_class: "durable",
                sensitivity: "internal",
                timestamp_ms: 1,
            },
        )
        .unwrap();
        tx.commit().unwrap();
        assert!(matches!(inspect(c, &second, "owner").unwrap(), Step::Wait));
        let tx = c.unchecked_transaction().unwrap();
        let payload = br#"{"terminal_status":"partial"}"#;
        audit::append_event_in_transaction(
            &tx,
            audit::NewConversationEvent {
                conversation_id: &first.conversation_id,
                workspace_id: &crate::task_memory::project_scope_id(&first.workspace_path),
                kind: "task_completed",
                category: "task",
                authoritative_payload: payload,
                renderer_payload: payload,
                correlation_id: None,
                causation_id: None,
                task_id: Some(&first.task_id),
                run_id: None,
                turn_id: None,
                client_message_id: None,
                persistence_class: "durable",
                sensitivity: "internal",
                timestamp_ms: 2,
            },
        )
        .unwrap();
        tx.commit().unwrap();
        assert!(matches!(
            inspect(c, &second, "owner").unwrap(),
            Step::CheckPredecessor(_)
        ));
        settle(c, &first.conversation_id, &first.task_id).unwrap();
        assert!(matches!(
            inspect(c, &second, "owner").unwrap(),
            Step::CheckLegacy(_)
        ));
    }
}
