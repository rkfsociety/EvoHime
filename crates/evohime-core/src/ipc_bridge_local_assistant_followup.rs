//! Signed same-chat continuation; no new chat, no authority or default changes.
use super::{authorize_ordinary_task_grant, valid_goal, valid_proposal_id, IpcBridge};
use crate::{local_assistant_followup as provenance, ordinary_chat_turn_queue as queue};
use evohime_service_contract::remote_conversation_channels::ChannelConnection;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};

// Preserve these exact gateway/config error tags only. Never return provider messages.
fn safe_followup_route_error(
    error: evohime_model_gateway::providers::ProviderError,
) -> &'static str {
    match error {
        evohime_model_gateway::providers::ProviderError::Config(code) => match code.as_str() {
            "verified_free_refresh_not_authorized" => "verified_free_refresh_not_authorized",
            "verified_free_catalog_refresh_unverified" => {
                "verified_free_catalog_refresh_unverified"
            }
            "verified_free_task_authority_stale" => "verified_free_task_authority_stale",
            "verified_free_route_pin_rejected" => "verified_free_route_pin_rejected",
            _ => "verified_free_route_unavailable",
        },
        _ => "verified_free_route_unavailable",
    }
}

fn receipt(
    db: &Connection,
    grant: &ChannelConnection,
    project: &str,
    chat: &str,
    operation: &str,
    expected_model: Option<&str>,
) -> Result<Value, &'static str> {
    let (version,task,model,state,stored_chat,stored_project,origin):(u64,String,String,String,String,String,String)=db.query_row("SELECT f.grant_revision,f.task_id,f.model,q.state,f.chat_id,f.project_id,f.origin_task_id FROM local_assistant_followup_requests f JOIN ordinary_chat_turn_queue q ON q.task_id=f.task_id WHERE f.connection_id=?1 AND f.operation_id=?2",params![grant.connection_id,operation],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).optional().map_err(|_|"storage_failed")?.ok_or("task_request_not_available")?;
    let selected = crate::local_assistant_selected_seed::matches_chat(&origin, chat);
    let legacy = provenance::chat_seed(chat)
        .is_some_and(|seed| origin == format!("local-assistant-task-{seed}"))
        && model == "qwen/qwen4-35b";
    if (!selected && !legacy)
        || version != grant.revision
        || stored_chat != chat
        || stored_project != project
        || selected != expected_model.is_some()
        || expected_model.is_some_and(|expected| expected != model)
    {
        return Err("task_request_not_available");
    }
    let state = match state.as_str() {
        "dispatched" | "settled" => "admitted",
        "claimed" => "dispatch_unknown",
        "queued" => "queued",
        "leased" => "leased",
        "paused" => "paused",
        "dispatch_unknown" => "dispatch_unknown",
        "rejected" => "rejected",
        _ => return Err("storage_failed"),
    };
    let mut result = json!({"schema_version":1,"project_id":project,"chat_id":chat,"operation_id":operation,"state":state,"effective_settings":{"permission_mode":"read_only","isolation_mode":"shared_workspace","provider":"openai_compatible","profile_id":"rout","model":model,"reasoning_selection":"core_default","route_policy":"verified_free_only"}});
    if state == "paused" {
        let payload:Option<Vec<u8>>=db.query_row("SELECT renderer_payload FROM conversation_log_events WHERE conversation_id=?1 AND task_id=?2 AND kind='task_queue_paused' ORDER BY sequence DESC LIMIT 1",params![chat,task],|r|r.get(0)).optional().map_err(|_|"storage_failed")?;
        if let Some(code) = payload
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|v| {
                v.get("reason_code")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .filter(|code| {
                matches!(
                    code.as_str(),
                    "verified_free_route_unavailable"
                        | "followup_authority_changed"
                        | "queue_dispatch_unavailable"
                        | "core_restarted"
                        | "owner_policy_changed"
                        | "owner_lease_expired"
                        | "project_changed"
                )
            })
        {
            result["error_code"] = json!(code);
        }
    }
    if matches!(state, "admitted" | "dispatch_unknown") {
        result["task_id"] = json!(task);
    }
    if state == "admitted" {
        let event:Option<(String,Vec<u8>)>=db.query_row("SELECT kind,renderer_payload FROM conversation_log_events WHERE conversation_id=?1 AND task_id=?2 AND kind IN ('task_started','task_completed','task_failed','task_stopped') ORDER BY sequence DESC LIMIT 1",params![chat,task],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(|_|"storage_failed")?;
        let execution = match event {
            Some((kind, _)) if kind == "task_started" => "started",
            Some((kind, _)) if kind == "task_failed" => "failed",
            Some((kind, _)) if kind == "task_stopped" => "stopped",
            Some((kind, bytes)) if kind == "task_completed" => {
                match serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .and_then(|v| v.get("terminal_status").cloned())
                {
                    Some(Value::Null) => "completed",
                    Some(Value::String(s)) => match s.as_str() {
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

pub(super) async fn status(
    bridge: &IpcBridge,
    grant: &ChannelConnection,
    project: &str,
    chat: &str,
    operation: &str,
    expected_model: Option<&str>,
) -> Result<Value, &'static str> {
    if provenance::chat_seed(chat).is_none()
        || !valid_proposal_id(operation)
        || expected_model
            .is_some_and(|model| !crate::local_assistant_selected_seed::valid_selected_model(model))
    {
        return Err("invalid_request");
    }
    let db = bridge.journal.database().lock().await;
    authorize_ordinary_task_grant(db.connection(), grant)?;
    provenance::schema(db.connection()).map_err(|_| "storage_failed")?;
    queue::schema(db.connection()).map_err(|_| "storage_failed")?;
    receipt(
        db.connection(),
        grant,
        project,
        chat,
        operation,
        expected_model,
    )
}

pub(super) async fn submit(
    bridge: &IpcBridge,
    grant: &ChannelConnection,
    project: &str,
    chat: &str,
    operation: &str,
    goal: &str,
    expected_model: Option<&str>,
) -> Result<Value, &'static str> {
    let seed = provenance::chat_seed(chat).ok_or("invalid_request")?;
    if !valid_proposal_id(operation)
        || !valid_goal(goal)
        || expected_model
            .is_some_and(|model| !crate::local_assistant_selected_seed::valid_selected_model(model))
    {
        return Err("invalid_request");
    }
    let goal_digest = crate::sha256_hex(goal.as_bytes());
    // Gate access before any provider metadata refresh or other network action.
    let mut resume_turn = None;
    let (identity, workspace, existing) = {
        let db = bridge.journal.database().lock().await;
        authorize_ordinary_task_grant(db.connection(), grant)?;
        provenance::schema(db.connection()).map_err(|_| "storage_failed")?;
        queue::schema(db.connection()).map_err(|_| "storage_failed")?;
        if !crate::ipc_bridge::ipc_bridge_ambient_workflow::local_assistant_project_admitted(
            db.connection(),
            project,
        )? {
            return Err("project_not_available");
        }
        let record = db
            .get_project(project)
            .map_err(|_| "storage_failed")?
            .ok_or("project_not_available")?;
        let identity = crate::typed_agent_handoff_contract::resolve_project_identity(&record)
            .map_err(|_| "project_not_available")?;
        let mut authority = provenance::Authority {
            connection_id: grant.connection_id.clone(),
            operation_id: operation.into(),
            grant_revision: grant.revision,
            origin_task_id: if expected_model.is_some() {
                format!("local-assistant-task-selected-{seed}")
            } else {
                format!("local-assistant-task-{seed}")
            },
            route: String::new(),
            model: String::new(),
            route_identity: String::new(),
        };
        let old:Option<(u64,String,String,String)>=db.connection().query_row("SELECT grant_revision,project_id,chat_id,goal_digest FROM local_assistant_followup_requests WHERE connection_id=?1 AND operation_id=?2",params![grant.connection_id,operation],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional().map_err(|_|"storage_failed")?;
        if let Some((revision, old_project, old_chat, old_digest)) = old {
            if revision != grant.revision
                || old_project != project
                || old_chat != chat
                || old_digest != goal_digest
            {
                return Err("operation_conflict");
            }
            let previous_receipt = receipt(
                db.connection(),
                grant,
                project,
                chat,
                operation,
                expected_model,
            )?;
            // Exact fresh signed replay may explicitly rearm a paused,
            // unclaimed intent. Never replay a leased/claimed/unknown turn.
            let row:Option<Vec<u8>>=db.connection().query_row("SELECT q.intent_json FROM local_assistant_followup_requests f JOIN ordinary_chat_turn_queue q ON q.task_id=f.task_id WHERE f.connection_id=?1 AND f.operation_id=?2 AND q.state='paused'",params![grant.connection_id,operation],|r|r.get(0)).optional().map_err(|_|"storage_failed")?;
            if let Some(bytes) = row {
                resume_turn = Some(
                    serde_json::from_slice::<queue::Turn>(&bytes).map_err(|_| "storage_failed")?,
                );
            } else {
                return Ok(previous_receipt);
            }
        }
        if let Some(model) = expected_model {
            let pin = provenance::selected_origin_pin(
                db.connection(),
                &authority,
                chat,
                project,
                &identity.identity_digest,
                identity.project_version,
                &crate::task_memory::project_scope_id(&record.workspace_path),
            )
            .ok_or("followup_authority_changed")?;
            if pin.settings.model != model {
                return Err("followup_authority_changed");
            }
            authority.route = pin.route;
            authority.model = pin.settings.model;
            authority.route_identity = pin.route_identity;
        }
        if !provenance::lineage(
            db.connection(),
            &authority,
            chat,
            project,
            &identity.identity_digest,
            identity.project_version,
            &crate::task_memory::project_scope_id(&record.workspace_path),
        ) {
            return Err("followup_authority_changed");
        }
        (identity, record.workspace_path, authority)
    };
    if (expected_model.is_some() && !provenance::selected_owner_ready(&bridge.core_instance_id))
        || (expected_model.is_none() && !provenance::owner_ready())
    {
        return Err("owner_worker_unavailable");
    }
    if let Some(turn) = resume_turn {
        return resume(bridge, grant, project, chat, operation, turn, &goal_digest).await;
    }
    let (gateway, route, model, route_identity) = if expected_model.is_some() {
        bridge.configured_followup_authority_gateway(&existing)?
    } else {
        bridge.configured_signed_followup_gateway()?
    };
    let authority = provenance::Authority {
        route,
        model,
        route_identity,
        ..existing
    };
    let guard = bridge.signed_followup_liveness(
        &authority,
        chat,
        provenance::LivenessProject {
            project_id: project,
            identity_digest: &identity.identity_digest,
            project_version: identity.project_version,
            workspace_path: &workspace,
        },
        gateway.clone(),
    )?;
    // Bounded metadata-only refresh under exact current owner/project/route gate.
    gateway
        .refresh_verified_free_route_with_guard(&authority.route, &authority.model, guard.clone())
        .await
        .map_err(safe_followup_route_error)?;
    gateway
        .restricted_verified_free_route_with_guard(
            &authority.route,
            &authority.model,
            guard.clone(),
        )
        .map_err(safe_followup_route_error)?;
    let id = uuid::Uuid::new_v4().to_string();
    let task = format!("local-assistant-task-followup-{seed}-{id}");
    let message = provenance::message_for(&task).ok_or("invalid_request")?;
    let turn = queue::Turn {
        conversation_id: chat.into(),
        task_id: task.clone(),
        client_message_id: message.clone(),
        prompt: goal.into(),
        workspace_path: workspace.clone(),
        canonical_workspace: identity.canonical_workspace,
        project_id: project.into(),
        project_version: identity.project_version,
        identity_digest: identity.identity_digest,
        authority_context: queue::AuthorityContext::RegisteredProject,
        preferred_route_hint: Some("cloud".into()),
        goal_id: None,
        session_binding: Some(crate::SessionBinding {
            provider: Some("openai_compatible".into()),
            profile_id: Some("rout".into()),
            model: Some(authority.model.clone()),
            permission_mode: Some(evohime_permissions::PermissionMode::Deny),
            ..Default::default()
        }),
        workspace_selection_version: None,
        signed_authority: Some(authority.clone()),
    };
    let coordinator = bridge
        .coordinator
        .as_ref()
        .ok_or("task_runtime_unavailable")?;
    let db = bridge.journal.database().lock().await;
    authorize_ordinary_task_grant(db.connection(), grant)?;
    if !crate::ipc_bridge::ipc_bridge_ambient_workflow::local_assistant_project_admitted(
        db.connection(),
        project,
    )? {
        return Err("project_not_available");
    }
    let current = db
        .get_project(project)
        .map_err(|_| "storage_failed")?
        .ok_or("project_not_available")?;
    let now = crate::typed_agent_handoff_contract::resolve_project_identity(&current)
        .map_err(|_| "project_not_available")?;
    if now.identity_digest != turn.identity_digest
        || now.project_version != turn.project_version
        || current.workspace_path != workspace
        || now.canonical_workspace != turn.canonical_workspace
    {
        return Err("project_not_available");
    }
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    let old:Option<(u64,String,String,String)>=tx.query_row("SELECT grant_revision,project_id,chat_id,goal_digest FROM local_assistant_followup_requests WHERE connection_id=?1 AND operation_id=?2",params![grant.connection_id,operation],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional().map_err(|_|"storage_failed")?;
    if let Some((revision, old_project, old_chat, old_digest)) = old {
        if revision != grant.revision
            || old_project != project
            || old_chat != chat
            || old_digest != goal_digest
        {
            return Err("operation_conflict");
        }
        return receipt(&tx, grant, project, chat, operation, expected_model);
    }
    let (all,own):(u32,u32)=tx.query_row("SELECT COUNT(*),COUNT(CASE WHEN connection_id=?1 THEN 1 END) FROM local_assistant_followup_requests",[&grant.connection_id],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|_|"storage_failed")?;
    if all >= 4096 || own >= 128 {
        return Err("task_receipt_limit");
    }
    if !provenance::lineage(
        &tx,
        &authority,
        chat,
        project,
        &turn.identity_digest,
        turn.project_version,
        &crate::task_memory::project_scope_id(&workspace),
    ) {
        return Err("followup_authority_changed");
    }
    tx.execute("INSERT INTO local_assistant_followup_requests(connection_id,operation_id,grant_revision,project_id,identity_digest,project_version,origin_task_id,chat_id,task_id,message_id,goal_digest,route,model,route_identity) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",params![grant.connection_id,operation,grant.revision,project,turn.identity_digest,turn.project_version,authority.origin_task_id,chat,task,message,goal_digest,authority.route,authority.model,authority.route_identity]).map_err(|_|"storage_failed")?;
    // Registration and FIFO row are one transaction. No generic chat append.
    let admission = queue::enqueue_in_transaction(&tx, &turn, queue::generation())?;
    if !provenance::bind_gateway(&task, gateway, guard) {
        return Err("task_queue_unavailable");
    }
    if !bridge.signed_followup_gateway_current(&turn) {
        provenance::forget_gateway(&task);
        return Err("verified_free_route_unavailable");
    }
    let result = receipt(&tx, grant, project, chat, operation, expected_model);
    if result.is_err() {
        provenance::forget_gateway(&task);
        return result;
    }
    if tx.commit().is_err() {
        provenance::forget_gateway(&task);
        return Err("storage_failed");
    }
    if let Some(sequence) = admission.sequence {
        coordinator.notify_journalled(sequence)
    }
    result
}

async fn resume(
    bridge: &IpcBridge,
    grant: &ChannelConnection,
    project: &str,
    chat: &str,
    operation: &str,
    turn: queue::Turn,
    goal_digest: &str,
) -> Result<Value, &'static str> {
    let a = turn
        .signed_authority
        .as_ref()
        .ok_or("followup_authority_changed")?;
    if a.connection_id != grant.connection_id
        || a.grant_revision != grant.revision
        || a.operation_id != operation
        || turn.project_id != project
        || turn.conversation_id != chat
        || crate::sha256_hex(turn.prompt.as_bytes()) != goal_digest
    {
        return Err("operation_conflict");
    }
    let expected_model =
        crate::local_assistant_selected_seed::matches_chat(&a.origin_task_id, chat)
            .then_some(a.model.as_str());
    let (gateway, route, model, identity) = bridge.configured_followup_authority_gateway(a)?;
    if route != a.route || model != a.model || identity != a.route_identity {
        return Err("verified_free_route_unavailable");
    }
    let guard = bridge.signed_followup_liveness(
        a,
        chat,
        provenance::LivenessProject {
            project_id: project,
            identity_digest: &turn.identity_digest,
            project_version: turn.project_version,
            workspace_path: &turn.workspace_path,
        },
        gateway.clone(),
    )?;
    gateway
        .refresh_verified_free_route_with_guard(&route, &model, guard.clone())
        .await
        .map_err(safe_followup_route_error)?;
    gateway
        .restricted_verified_free_route_with_guard(&route, &model, guard.clone())
        .map_err(safe_followup_route_error)?;
    let coordinator = bridge
        .coordinator
        .as_ref()
        .ok_or("task_runtime_unavailable")?;
    let db = bridge.journal.database().lock().await;
    authorize_ordinary_task_grant(db.connection(), grant)?;
    if !crate::ipc_bridge::ipc_bridge_ambient_workflow::local_assistant_project_admitted(
        db.connection(),
        project,
    )? {
        return Err("project_not_available");
    }
    let record = db
        .get_project(project)
        .map_err(|_| "storage_failed")?
        .ok_or("project_not_available")?;
    let current = crate::typed_agent_handoff_contract::resolve_project_identity(&record)
        .map_err(|_| "project_not_available")?;
    if record.workspace_path != turn.workspace_path
        || current.canonical_workspace != turn.canonical_workspace
        || current.project_version != turn.project_version
        || current.identity_digest != turn.identity_digest
    {
        return Err("project_not_available");
    }
    let tx = Transaction::new_unchecked(db.connection(), TransactionBehavior::Immediate)
        .map_err(|_| "storage_failed")?;
    let state: Option<String> = tx
        .query_row(
            "SELECT state FROM ordinary_chat_turn_queue WHERE task_id=?1",
            [&turn.task_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| "storage_failed")?;
    if state.as_deref() != Some("paused") {
        return receipt(&tx, grant, project, chat, operation, expected_model);
    }
    if !provenance::row_matches(&tx, a, &turn)
        || !provenance::lineage(
            &tx,
            a,
            chat,
            project,
            &turn.identity_digest,
            turn.project_version,
            &crate::task_memory::project_scope_id(&turn.workspace_path),
        )
    {
        return Err("followup_authority_changed");
    }
    // Same exact process gateway or a newly attested identical route after
    // restart. A changed live gateway generation is not silently rebound.
    if !provenance::ensure_gateway(&turn.task_id, gateway, guard) {
        return Err("verified_free_route_unavailable");
    }
    if !bridge.signed_followup_gateway_current(&turn) {
        return Err("verified_free_route_unavailable");
    }
    let result = queue::enqueue_in_transaction(&tx, &turn, queue::generation())?;
    let output = receipt(&tx, grant, project, chat, operation, expected_model)?;
    tx.commit().map_err(|_| "storage_failed")?;
    if let Some(sequence) = result.sequence {
        coordinator.notify_journalled(sequence)
    }
    Ok(output)
}

#[cfg(test)]
mod route_error_tests {
    use super::*;
    use evohime_model_gateway::providers::ProviderError;
    #[test]
    fn exact_route_diagnostic_does_not_expose_provider_payload() {
        assert_eq!(
            safe_followup_route_error(ProviderError::Config(
                "verified_free_refresh_not_authorized".into()
            )),
            "verified_free_refresh_not_authorized"
        );
        assert_eq!(
            safe_followup_route_error(ProviderError::Config(
                "verified_free_catalog_refresh_unverified".into()
            )),
            "verified_free_catalog_refresh_unverified"
        );
        assert_eq!(
            safe_followup_route_error(ProviderError::Config(
                "verified_free_task_authority_stale".into()
            )),
            "verified_free_task_authority_stale"
        );
        assert_eq!(
            safe_followup_route_error(ProviderError::Config(
                "verified_free_route_pin_rejected".into()
            )),
            "verified_free_route_pin_rejected"
        );
        assert_eq!(
            safe_followup_route_error(ProviderError::Config("private diagnostic".into())),
            "verified_free_route_unavailable"
        );
    }
}
