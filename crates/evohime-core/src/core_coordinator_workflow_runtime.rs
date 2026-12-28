use super::*;

/// A command response is scoped to the requesting authenticated Shell. The
/// durable journal and shared event stream are not: never broadcast the
/// packet, controller provenance, references, or any task text from get.
fn handoff_event_projection(value: Option<&serde_json::Value>) -> String {
    let mut projection = serde_json::Map::new();
    if let Some(value) = value {
        for key in ["handoff_id", "state", "status"] {
            if let Some(text) = value
                .get(key)
                .and_then(serde_json::Value::as_str)
                .filter(|text| {
                    text.len() <= crate::typed_agent_handoff_contract::MAX_TEXT
                        && !text.chars().any(char::is_control)
                })
            {
                projection.insert(key.into(), serde_json::Value::String(text.to_owned()));
            }
        }
        if let Some(version) = value.get("version").and_then(serde_json::Value::as_u64) {
            projection.insert("version".into(), serde_json::Value::from(version));
        }
        if let Some(idempotent) = value.get("idempotent").and_then(serde_json::Value::as_bool) {
            projection.insert("idempotent".into(), serde_json::Value::Bool(idempotent));
        }
    }
    serde_json::Value::Object(projection).to_string()
}

fn project_launch_response(
    record: &crate::typed_agent_handoff_contract::HandoffRecord,
    status: &str,
    idempotent: bool,
) -> Result<Vec<u8>, String> {
    use crate::typed_agent_handoff_contract::ProjectLaunchState;
    let seed = record
        .project_launch
        .as_ref()
        .filter(|launch| launch.dispatch_state == ProjectLaunchState::Dispatched)
        .map(|launch| &launch.seed);
    serde_json::to_vec(&serde_json::json!({
        "status": status, "handoff_id": record.packet.handoff_id, "state": record.state,
        "version": record.version, "idempotent": idempotent, "chat_seed": seed,
        "dispatch_state": record.project_launch.as_ref().map(|launch| launch.dispatch_state)
    }))
    .map_err(|error| error.to_string())
}

/// Reads only the exact accepted and dispatched initial child task. A later
/// message in the same child chat cannot replace the original task outcome.
fn delegated_execution(
    db: &rusqlite::Connection,
    launch: &crate::typed_agent_handoff_contract::ProjectHandoffLaunch,
) -> Result<serde_json::Value, String> {
    use crate::typed_agent_handoff_contract::ProjectLaunchState;
    use rusqlite::OptionalExtension;
    let seed = &launch.seed;
    let unknown = serde_json::json!({"state":"unknown"});
    if launch.dispatch_state != ProjectLaunchState::Dispatched {
        return Ok(unknown);
    }
    let workspace = crate::task_memory::project_scope_id(&seed.workspace_path);
    if !evohime_local_storage::domains::audit::is_bound_message_dispatched(
        db,
        &seed.task_id,
        &seed.chat_id,
        &seed.client_message_id,
        &workspace,
    )
    .map_err(|error| error.to_string())?
    {
        return Ok(unknown);
    }
    let state: Option<(String, u64, i64, Vec<u8>)> = db
        .query_row(
            "SELECT kind,sequence,timestamp_ms,renderer_payload FROM conversation_log_events
             WHERE conversation_id=?1 AND task_id=?2
             AND kind IN ('task_started','task_completed','task_failed','task_stopped')
             ORDER BY sequence DESC LIMIT 1",
            [&seed.chat_id, &seed.task_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let Some((kind, sequence, timestamp, terminal_payload)) = state else {
        return Ok(unknown);
    };
    let phase = match kind.as_str() {
        "task_started" => "started",
        "task_completed" => {
            // Core also uses task.completed for partial and exhausted runs.
            // The durable typed terminal status, not the event name alone,
            // distinguishes success from a task that could not finish.
            let terminal: serde_json::Value =
                serde_json::from_slice(&terminal_payload).map_err(|error| error.to_string())?;
            if !terminal.is_object() {
                "unknown"
            } else {
                match terminal.get("terminal_status") {
                    None | Some(serde_json::Value::Null) => "completed",
                    Some(value) => match value.as_str() {
                        Some("success") => "completed",
                        Some(crate::core_protocol::TASK_TERMINAL_PARTIAL) => "partial",
                        Some(crate::core_protocol::TASK_TERMINAL_WAITING_FOR_CI) => {
                            "waiting_for_ci"
                        }
                        Some(crate::core_protocol::TASK_TERMINAL_BUDGET_EXHAUSTED) => {
                            "budget_exhausted"
                        }
                        _ => "unknown",
                    },
                }
            }
        }
        "task_failed" => "failed",
        "task_stopped" => "stopped",
        _ => "unknown",
    };
    let mut result = serde_json::json!({"state":phase,"observed_at_ms":timestamp});
    if matches!(
        phase,
        "completed" | "partial" | "budget_exhausted" | "waiting_for_ci"
    ) {
        // Renderer-safe final answer only; never raw tool logs or hidden reasoning.
        let payload: Option<Vec<u8>> = db
            .query_row(
                "SELECT renderer_payload FROM conversation_log_events
                 WHERE conversation_id=?1 AND task_id=?2
                 AND kind='assistant_message_finalized' AND sequence<?3
                 ORDER BY sequence DESC LIMIT 1",
                rusqlite::params![seed.chat_id, seed.task_id, sequence],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        if let Some(payload) = payload {
            let value: serde_json::Value =
                serde_json::from_slice(&payload).map_err(|error| error.to_string())?;
            if let Some(content) = value.get("content").and_then(serde_json::Value::as_str) {
                let text: String = content.chars().take(1000).collect();
                result["excerpt_truncated"] = serde_json::json!(text.len() < content.len());
                result["excerpt"] = serde_json::json!(text);
            }
        }
    }
    Ok(result)
}

/// A bounded, principal-scoped view of the existing durable handoff records.
/// No claim, transition, task creation, or source chat history is performed.
fn personal_source_history(
    db: &rusqlite::Connection,
    task_id: &str,
    principal: &str,
) -> Result<Vec<u8>, String> {
    use crate::typed_agent_handoff_contract as handoff;
    let binding = evohime_local_storage::domains::audit::task_binding(db, task_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "personal_source_task_not_found".to_owned())?;
    let source =
        handoff::verify_personal_source(task_id, binding).map_err(|error| error.to_string())?;
    // CAST handles the existing BLOB JSON storage and CASE skips malformed
    // legacy rows without treating their unverified identity as authoritative.
    let mut statement = db
        .prepare(
            "SELECT handoff_id,packet_json,state_json,version,updated_at_ms
         FROM typed_agent_handoffs
         WHERE CASE WHEN json_valid(CAST(state_json AS TEXT))
           THEN json_extract(CAST(state_json AS TEXT),'$.project_target.source.task_id') END=?1
         AND CASE WHEN json_valid(CAST(state_json AS TEXT))
           THEN json_extract(CAST(state_json AS TEXT),'$.provenance.source_principal') END=?2
         ORDER BY updated_at_ms DESC,handoff_id DESC LIMIT 17",
        )
        .map_err(|error| error.to_string())?;
    let mut rows = statement
        .query(rusqlite::params![task_id, principal])
        .map_err(|error| error.to_string())?;
    let mut history = Vec::new();
    let mut has_more = false;
    while let Some(row) = rows.next().map_err(|error| error.to_string())? {
        if history.len() >= 16 {
            has_more = true;
            break;
        }
        let id: String = row.get(0).map_err(|error| error.to_string())?;
        let packet_bytes: Vec<u8> = row.get(1).map_err(|error| error.to_string())?;
        let bytes: Vec<u8> = row.get(2).map_err(|error| error.to_string())?;
        let version: u64 = row.get(3).map_err(|error| error.to_string())?;
        let updated_at: i64 = row.get(4).map_err(|error| error.to_string())?;
        let packet: handoff::HandoffPacket =
            serde_json::from_slice(&packet_bytes).map_err(|error| error.to_string())?;
        let record: handoff::HandoffRecord =
            serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        handoff::require_principal(&record, principal).map_err(|error| error.to_string())?;
        if record.packet != packet || packet.handoff_id != id || record.version != version {
            return Err("handoff_identity_or_revision_corrupt".to_owned());
        }
        let Some(target) = record.project_target.as_ref() else {
            continue;
        };
        if target.source != source {
            continue;
        }
        let launch = record.project_launch.as_ref();
        let execution = match launch {
            Some(launch) => delegated_execution(db, launch)?,
            None => serde_json::json!({"state":"unknown"}),
        };
        history.push(serde_json::json!({
            "handoff_id":id,"record_state":record.state,"updated_at_ms":updated_at,
            "project_title":target.project.project_title,"objective":target.objective,
            "dispatch_state":launch.map(|value|value.dispatch_state),
            "execution":execution
        }));
    }
    serde_json::to_vec(&serde_json::json!({
        "status":"source_history","handoff_id":task_id,"rows":history,"has_more":has_more
    }))
    .map_err(|error| error.to_string())
}

/// One coordinator-owned dispatch, using the same acceptance and claim as
/// StartTask. A previously durable launch claim is never auto-replayed.
async fn dispatch_claimed_project(
    state: &Arc<Mutex<CoordinatorState>>,
    journal: &EventJournal,
    seed: &crate::typed_agent_handoff_contract::DelegatedProjectChatSeed,
    project: &crate::typed_agent_handoff_contract::ProjectHandoffIdentity,
    source: &crate::typed_agent_handoff_contract::PersonalTaskSource,
) -> Result<bool, String> {
    use crate::typed_agent_handoff_contract as handoff;
    if state.lock().await.executor.is_none() {
        return Ok(false);
    }
    // Re-resolve the exact registered directory and personal task immediately
    // before accepting the independent child. No DB lock crosses routing.
    let still_valid = {
        let database = journal.database().lock().await;
        let registered = database
            .get_project(&project.project_id)
            .map_err(|error| error.to_string())?;
        let binding = evohime_local_storage::domains::audit::task_binding(
            database.connection(),
            &source.task_id,
        )
        .map_err(|error| error.to_string())?;
        registered.is_some_and(|registered| {
            registered.workspace_path == seed.workspace_path
                && handoff::resolve_project_identity(&registered)
                    .is_ok_and(|current| &current == project)
        }) && binding.is_some_and(|binding| {
            handoff::verify_personal_source(&source.task_id, binding)
                .is_ok_and(|current| &current == source)
        })
    };
    if !still_valid {
        return Ok(false);
    }
    let workspace_id = crate::task_memory::project_scope_id(&seed.workspace_path);
    let (acceptance, sequence) = match journal
        .accept_conversation_message(
            &seed.chat_id,
            &workspace_id,
            &seed.task_id,
            &seed.client_message_id,
            &seed.prompt,
        )
        .await
    {
        Ok(value) => value,
        Err(_) => return Ok(false),
    };
    // A collision or earlier accept is not permission to re-dispatch.
    if acceptance.deduplicated || acceptance.task_id != seed.task_id {
        return Err("delegated_dispatch_unknown".to_owned());
    }
    let _ = state
        .lock()
        .await
        .journalled_tx
        .send(sequence.max(0) as u64);
    if !journal
        .claim_conversation_dispatch(&seed.chat_id, &seed.client_message_id)
        .await
        .map_err(|error| error.to_string())?
    {
        return Err("delegated_dispatch_unknown".to_owned());
    }
    // No Hive route, goal, worktree, parent settings, model or permission
    // grants are inherited. Deny enforces the existing read-only tool subset.
    // The coordinator already owns this command, so route directly rather
    // than enqueue another command into its own serial worker.
    super::routing::handle(
        Arc::clone(state),
        CoreCommand::StartTask {
            task_id: seed.task_id.clone(),
            prompt: seed.prompt.clone(),
            workspace_root: Some(std::path::PathBuf::from(&seed.workspace_path)),
            hive_project_root: None,
            hive_project_id: None,
            preferred_route_hint: Some("cloud".into()),
            conversation: Some(crate::ConversationTaskContext {
                conversation_id: seed.chat_id.clone(),
                before_sequence: acceptance.event.sequence,
            }),
            goal_id: None,
            session_binding: Some(crate::SessionBinding {
                permission_mode: Some(evohime_permissions::PermissionMode::Deny),
                ..Default::default()
            }),
        },
        None,
    )
    .await;
    journal
        .finish_conversation_dispatch(&seed.chat_id, &seed.client_message_id, true)
        .await
        .map_err(|error| error.to_string())?;
    Ok(true)
}

pub(super) async fn handle(state: Arc<Mutex<CoordinatorState>>, command: CoreCommand) {
    match command {
        CoreCommand::WorkspaceBootstrapManifest {
            operation,
            project_id,
            workspace_id,
            payload,
            expected_version,
            idempotency_key,
            reply,
        } => {
            let event_operation = operation.clone();
            let event_workspace_id = workspace_id.clone();
            let result = async {
                    if workspace_id.is_empty() || workspace_id.len() > crate::workspace_bootstrap_manifest::MAX_ID {
                        return Err("invalid workspace_id".to_string());
                    }
                    let manifest_payload = if operation == "discover" && payload.is_empty() {
                        let journal = state.lock().await.journal.clone().ok_or_else(|| "storage journal is not configured".to_string())?;
                        let connection = journal.database().lock().await;
                        let project = connection.get_project(&project_id).map_err(|e| e.to_string())?
                            .ok_or_else(|| "project not found".to_string())?;
                        let root = std::path::PathBuf::from(project.workspace_path);
                        if crate::task_memory::workspace_scope_id(&root) != workspace_id {
                            return Err("workspace identity mismatch".to_string());
                        }
                        std::fs::read(root.join(".evohime").join("bootstrap.json")).map_err(|_| "bootstrap manifest not found".to_string())?
                    } else { payload };
                    let manifest: crate::workspace_bootstrap_manifest::WorkspaceBootstrapManifest =
                        serde_json::from_slice(&manifest_payload).map_err(|e| e.to_string())?;
                    if manifest.workspace_id != workspace_id {
                        return Err("workspace scope mismatch".to_string());
                    }
                    crate::workspace_bootstrap_manifest::validate_manifest(&manifest)
                        .map_err(|e| e.to_string())?;
                    match operation.as_str() {
                        "validate" | "discover" | "save" | "approve" | "run" => {
                            if operation == "save" {
                                let journal = state.lock().await.journal.clone().ok_or_else(|| "storage journal is not configured".to_string())?;
                                let connection = journal.database().lock().await;
                                let json = serde_json::to_string(&manifest).map_err(|e| e.to_string())?;
                                let saved = evohime_local_storage::workspace_bootstrap_manifest_store::put_manifest(
                                    connection.connection(),
                                    (&manifest.id, &manifest.workspace_id, manifest.revision, &manifest.content_hash, &json, "policy-v1", crate::task_memory::now_millis() as i64),
                                ).map_err(|e| e.to_string())?;
                                return serde_json::to_vec(&serde_json::json!({
                                    "status": if saved { "saved" } else { "duplicate" },
                                    "manifest_id": manifest.id,
                                    "revision": manifest.revision,
                                    "content_hash": manifest.content_hash,
                                })).map_err(|e| e.to_string());
                            }
                            if operation == "run" {
                                if idempotency_key.is_empty() {
                                    return Err("idempotency key required".to_string());
                                }
                                let journal = state.lock().await.journal.clone().ok_or_else(|| "storage journal is not configured".to_string())?;
                                {
                                    let connection = journal.database().lock().await;
                                    let trust = evohime_local_storage::workspace_bootstrap_manifest_store::manifest_trust(
                                        connection.connection(), &manifest.id, manifest.revision,
                                    ).map_err(|e| e.to_string())?;
                                    if !matches!(trust, Some((status, hash)) if status == "trusted" && hash == manifest.content_hash) {
                                        return Err("trust_required".to_string());
                                    }
                                }
                                let root = {
                                    let connection = journal.database().lock().await;
                                    let project = connection.get_project(&project_id).map_err(|e| e.to_string())?
                                        .ok_or_else(|| "project not found".to_string())?;
                                    let root = std::path::PathBuf::from(project.workspace_path);
                                    if crate::task_memory::workspace_scope_id(&root) != manifest.workspace_id {
                                        return Err("workspace identity mismatch".to_string());
                                    }
                                    root
                                };
                                let now_ms = crate::task_memory::now_millis() as i64;
                                let lease_id = uuid::Uuid::new_v4().to_string();
                                let reserved = {
                                    let connection = journal.database().lock().await;
                                    let _ = evohime_local_storage::workspace_bootstrap_manifest_store::fence_expired_preparations(
                                        connection.connection(), now_ms.saturating_sub(30 * 60 * 1000),
                                    ).map_err(|e| e.to_string())?;
                                    evohime_local_storage::workspace_bootstrap_manifest_store::reserve_preparation(
                                        connection.connection(), &manifest.workspace_id, &manifest.id,
                                        &manifest.content_hash, &manifest.content_hash, &lease_id,
                                        now_ms,
                                    ).map_err(|e| e.to_string())?
                                };
                                if !reserved {
                                    let connection = journal.database().lock().await;
                                    if let Some((_, status, version)) = evohime_local_storage::workspace_bootstrap_manifest_store::get_preparation(
                                        connection.connection(), &manifest.workspace_id, &manifest.id,
                                        &manifest.content_hash, &manifest.content_hash,
                                    ).map_err(|e| e.to_string())? {
                                        if expected_version != 0 && expected_version != version as u64 {
                                            return Err("version_conflict".to_string());
                                        }
                                        if status == "prepared" {
                                            return serde_json::to_vec(&serde_json::json!({"status": status, "manifest_id": manifest.id, "content_hash": manifest.content_hash, "idempotent": true})).map_err(|e| e.to_string());
                                        }
                                    }
                                    return Err("already_running_or_prepared".to_string());
                                }
                                let run = crate::workspace_bootstrap_manifest::run_bounded(&root, &manifest).await;
                                let (status, result_json, error) = match run {
                                    Ok(results) => ("prepared", Some(serde_json::to_string(&results).map_err(|e| e.to_string())?), None),
                                    Err(e) => (if matches!(e, crate::workspace_bootstrap_manifest::BootstrapManifestError::TimedOut) { "unknown_outcome" } else { "failed" }, None, Some(e.to_string())),
                                };
                                let connection = journal.database().lock().await;
                                evohime_local_storage::workspace_bootstrap_manifest_store::complete_preparation(
                                    connection.connection(), &manifest.workspace_id, &manifest.id, &lease_id,
                                    status, result_json.as_deref(), crate::task_memory::now_millis() as i64,
                                ).map_err(|e| e.to_string())?;
                                if let Some(error) = error { return Err(error); }
                                return serde_json::to_vec(&serde_json::json!({"status": status, "manifest_id": manifest.id, "content_hash": manifest.content_hash})).map_err(|e| e.to_string());
                            }
                            if operation == "approve" {
                                let journal = state.lock().await.journal.clone().ok_or_else(|| "storage journal is not configured".to_string())?;
                                let connection = journal.database().lock().await;
                                let approved = evohime_local_storage::workspace_bootstrap_manifest_store::approve_manifest(
                                    connection.connection(), &manifest.id, manifest.revision, &manifest.content_hash, "restricted-process-v1",
                                ).map_err(|e| e.to_string())?;
                                return serde_json::to_vec(&serde_json::json!({"status": if approved { "trusted" } else { "trust_unchanged" }, "manifest_id": manifest.id, "content_hash": manifest.content_hash})).map_err(|e| e.to_string());
                            }
                            serde_json::to_vec(&serde_json::json!({
                            "status": if operation == "discover" { "pending_review" } else { "valid" },
                            "manifest_id": manifest.id,
                            "revision": manifest.revision,
                            "content_hash": manifest.content_hash,
                        })).map_err(|e| e.to_string())
                        }
                        _ => Err("unsupported workspace bootstrap operation".to_string()),
                    }
                }.await;
            let event_payload = result
                .as_ref()
                .ok()
                .and_then(|payload| serde_json::from_slice::<serde_json::Value>(payload).ok());
            let event = CoreEvent::WorkspaceBootstrapManifest {
                workspace_id: event_workspace_id,
                operation: event_operation,
                status: event_payload
                    .as_ref()
                    .and_then(|value| value.get("status"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("failed")
                    .to_owned(),
                manifest_id: event_payload
                    .as_ref()
                    .and_then(|value| value.get("manifest_id"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                revision: event_payload
                    .as_ref()
                    .and_then(|value| value.get("revision"))
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
                content_hash: event_payload
                    .as_ref()
                    .and_then(|value| value.get("content_hash"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                projection_json: event_payload
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "{}".into()),
            };
            let (journal, events) = {
                let guard = state.lock().await;
                (guard.journal.clone(), guard.events.clone())
            };
            if let Some(journal) = journal {
                let _ = journal.record(&event).await;
            }
            let _ = events.send(event).await;
            let _ = reply.send(result);
        }
        CoreCommand::TeamCoordinationPolicies {
            operation,
            team_id,
            payload,
            expected_version,
            idempotency_key,
            reply,
        } => {
            let event_operation = operation.clone();
            let event_team_id = team_id.clone();
            let result = async {
                    if team_id.is_empty() || team_id.len() > crate::team_coordination_policies::MAX_TEXT || idempotency_key.is_empty() {
                        return Err("invalid coordination request".to_string());
                    }
                    let request: TeamCoordinationRequest = serde_json::from_slice(&payload).map_err(|_| "invalid coordination payload".to_string())?;
                    let spec = request.team;
                    if spec.id != team_id { return Err("team identity mismatch".to_string()); }
                    crate::team_coordination_policies::validate_team(&spec).map_err(|e| e.to_string())?;
                    match operation.as_str() {
                        "validate_policy" => serde_json::to_vec(&serde_json::json!({"status":"valid","team_id":team_id,"revision":spec.revision,"content_hash":crate::team_coordination_policies::canonical_hash(&spec).map_err(|e| e.to_string())?})).map_err(|e| e.to_string()),
                        "select" => {
                            let state = request.state.as_ref().ok_or_else(|| "state required".to_string())?;
                            let (next, decision) = crate::team_coordination_policies::select_next(&spec, state, request.handoff_from.as_deref(), request.selector_role.as_deref(), request.event_type.as_deref(), &request.event_ids).map_err(|e| e.to_string())?;
                            serde_json::to_vec(&serde_json::json!({"status":"selected","team_id":team_id,"version":expected_version.saturating_add(1),"state":next,"decision":decision})).map_err(|e| e.to_string())
                        }
                        "save_state" => {
                            let journal = state.lock().await.journal.clone().ok_or_else(|| "storage journal is not configured".to_string())?;
                            let state_value = request.state.ok_or_else(|| "state required".to_string())?;
                            let json = serde_json::to_vec(&state_value).map_err(|e| e.to_string())?;
                            let connection = journal.database().lock().await;
                            let saved = evohime_local_storage::team_coordination_policies_store::save_state(connection.connection(), &team_id, spec.revision, &json, expected_version, &idempotency_key, crate::task_memory::now_millis() as i64).map_err(|e| e.to_string())?;
                            if !saved { return Err("version_conflict_or_duplicate".to_string()); }
                            serde_json::to_vec(&serde_json::json!({"status":"saved","team_id":team_id,"version":expected_version.saturating_add(1)})).map_err(|e| e.to_string())
                        }
                        "save_policy" => {
                            let journal = state.lock().await.journal.clone().ok_or_else(|| "storage journal is not configured".to_string())?;
                            let json = serde_json::to_vec(&spec).map_err(|e| e.to_string())?;
                            let hash = crate::team_coordination_policies::canonical_hash(&spec).map_err(|e| e.to_string())?;
                            let connection = journal.database().lock().await;
                            let saved = evohime_local_storage::team_coordination_policies_store::save_policy(connection.connection(), &team_id, spec.revision, &json, &hash, crate::task_memory::now_millis() as i64).map_err(|e| e.to_string())?;
                            serde_json::to_vec(&serde_json::json!({"status":if saved {"saved"} else {"duplicate"},"team_id":team_id,"revision":spec.revision,"content_hash":hash})).map_err(|e| e.to_string())
                        }
                        "select_strategy" => {
                            let strategy = request.strategy.ok_or_else(|| "strategy required".to_string())?;
                            crate::team_coordination_policies::validate_strategy(&strategy).map_err(|e| e.to_string())?;
                            if strategy.eligible_roles.iter().any(|role| !spec.members.iter().any(|member| member.role == *role)) {
                                return Err("strategy eligible set exceeds team roster".to_string());
                            }
                            let snapshot = request.protocol_snapshot.ok_or_else(|| "protocol snapshot required".to_string())?;
                            if snapshot.protocol_id != strategy.protocol_id || snapshot.content_hash != strategy.protocol_hash {
                                return Err("protocol snapshot mismatch".to_string());
                            }
                            let protocol: crate::team_sop_protocols::TeamProtocol = serde_json::from_slice(&snapshot.protocol_json).map_err(|_| "invalid protocol snapshot".to_string())?;
                            crate::team_sop_protocols::validate_protocol(&protocol).map_err(|e| e.to_string())?;
                            let strategy_state = request.strategy_state.as_ref().ok_or_else(|| "strategy state required".to_string())?;
                            let participant = request.participant.as_ref();
                            let handoff_from = request.handoff_from.as_deref();
                            if matches!(&strategy.kind, crate::team_coordination_policies::TeamCoordinationStrategyKind::HandoffSwarm { .. } | crate::team_coordination_policies::TeamCoordinationStrategyKind::GraphDirected { .. }) {
                                let from = handoff_from.ok_or_else(|| "handoff source required".to_string())?;
                                let to = participant.as_ref().map(|item| item.role.as_str()).ok_or_else(|| "handoff target required".to_string())?;
                                crate::team_coordination_policies::validate_protocol_route(&snapshot, from, to).map_err(|e| e.to_string())?;
                            }
                            let (next, decision) = crate::team_coordination_policies::select_strategy(&strategy, strategy_state, participant, handoff_from, &request.event_ids).map_err(|e| e.to_string())?;
                            let strategy_json = serde_json::to_vec(&strategy).map_err(|e| e.to_string())?;
                            let next_json = serde_json::to_vec(&next).map_err(|e| e.to_string())?;
                            let journal = state.lock().await.journal.clone().ok_or_else(|| "storage journal is not configured".to_string())?;
                            let connection = journal.database().lock().await;
                            let saved = evohime_local_storage::team_coordination_policies_store::save_strategy_state(connection.connection(), evohime_local_storage::team_coordination_policies_store::StrategyStateInput {
                                session_id: &strategy.session_id,
                                strategy_id: &strategy.strategy_id,
                                strategy_revision: strategy.revision,
                                protocol_hash: &strategy.protocol_hash,
                                strategy_json: &strategy_json,
                                state_json: &next_json,
                                expected_version,
                                idempotency_key: &idempotency_key,
                                now_ms: crate::task_memory::now_millis() as i64,
                            }).map_err(|e| e.to_string())?;
                            if !saved { return Err("version_conflict_or_duplicate".to_string()); }
                            serde_json::to_vec(&serde_json::json!({"status":"selected","team_id":team_id,"session_id":strategy.session_id,"strategy_id":strategy.strategy_id,"protocol_hash":strategy.protocol_hash,"version":expected_version.saturating_add(1),"state":next,"decision":decision})).map_err(|e| e.to_string())
                        }
                        _ => Err("unsupported coordination operation".to_string()),
                    }
                }.await;
            let event_value = result
                .as_ref()
                .ok()
                .and_then(|payload| serde_json::from_slice::<serde_json::Value>(payload).ok());
            let event = CoreEvent::TeamCoordinationPolicies {
                team_id: event_team_id,
                operation: event_operation,
                status: event_value
                    .as_ref()
                    .and_then(|value| value.get("status"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("failed")
                    .to_owned(),
                version: event_value
                    .as_ref()
                    .and_then(|value| value.get("version"))
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
                projection_json: event_value
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "{}".into()),
            };
            let (journal, events) = {
                let guard = state.lock().await;
                (guard.journal.clone(), guard.events.clone())
            };
            if let Some(journal) = journal {
                let _ = journal.record(&event).await;
            }
            let _ = events.send(event).await;
            let _ = reply.send(result);
        }
        CoreCommand::TypedAgentHandoffContract {
            operation,
            handoff_id,
            packet_json,
            principal,
            verified_actor,
            source_request_id,
            reason,
            expected_version,
            idempotency_key,
            reply,
        } => {
            use crate::typed_agent_handoff_contract as handoff;
            use evohime_local_storage::typed_agent_handoff_contract_store as store;
            let event_operation = operation.clone();
            let event_handoff_id = handoff_id.clone();
            let mut claimed_launch = None;
            let mut result = async {
                if handoff_id.is_empty() || handoff_id.len() > handoff::MAX_TEXT {
                    return Err("invalid handoff id".to_string());
                }
                let journal = state.lock().await.journal.clone().ok_or_else(|| "storage journal is not configured".to_string())?;
                let connection = journal.database().lock().await;
                let db = connection.connection();
                let now = crate::task_memory::now_millis() as i64;
                let context = handoff::HandoffOperationContext {
                    principal: &principal,
                    verified_actor: &verified_actor,
                    request_id: &source_request_id,
                    expected_version,
                    key: &idempotency_key,
                    now_ms: now,
                };
                if operation == "list_source" {
                    return personal_source_history(db, &handoff_id, &principal);
                }
                let stored = store::load(db, &handoff_id).map_err(|e| e.to_string())?;
                if operation == "propose" && stored.is_none() {
                    let packet: handoff::HandoffPacket = serde_json::from_slice(&packet_json).map_err(|_| "invalid handoff packet".to_string())?;
                    if packet.handoff_id != handoff_id { return Err("handoff identity mismatch".to_string()); }
                    let record = handoff::propose_authenticated(packet, &context).map_err(|e| e.to_string())?;
                    let packet_bytes = serde_json::to_vec(&record.packet).map_err(|e| e.to_string())?;
                    let state_bytes = serde_json::to_vec(&record).map_err(|e| e.to_string())?;
                    if !store::put(db, &handoff_id, &packet_bytes, &state_bytes, "proposed", now).map_err(|e| e.to_string())? {
                        return Err("handoff_insert_conflict".to_string());
                    }
                    return serde_json::to_vec(&serde_json::json!({"status":"proposed","handoff_id":handoff_id,"state":record.state,"version":record.version})).map_err(|e| e.to_string());
                }
                let (packet_bytes, state_bytes, _, stored_version) = stored.ok_or_else(|| "handoff_not_found".to_string())?;
                let mut record: handoff::HandoffRecord = serde_json::from_slice(&state_bytes).map_err(|_| "handoff_state_corrupt".to_string())?;
                let original: handoff::HandoffPacket = serde_json::from_slice(&packet_bytes).map_err(|_| "handoff_packet_corrupt".to_string())?;
                if record.packet != original || record.packet.handoff_id != handoff_id || record.version != stored_version {
                    return Err("handoff_identity_or_revision_corrupt".to_string());
                }
                // Old records had no authenticated owner. An authenticated
                // local Shell can inspect them but may not claim or mutate
                // them through a proposal/transition. Deadline expiry is
                // Core's own housekeeping, not an ownership transfer.
                let legacy_read = operation == "get" && !record.provenance.contains_key("source_principal");
                if !legacy_read {
                    handoff::require_principal(&record, &principal).map_err(|e| e.to_string())?;
                }
                let persist = |record: &handoff::HandoffRecord, previous: u64| -> Result<(), String> {
                    let bytes = serde_json::to_vec(record).map_err(|e| e.to_string())?;
                    if !store::transition(db, &handoff_id, &bytes, &format!("{:?}", record.state).to_lowercase(), previous, now).map_err(|e| e.to_string())? {
                        return Err("stale_handoff".to_string());
                    }
                    Ok(())
                };
                // Materialize the deadline in durable storage before reporting
                // the state. This is safe across process restart and replay.
                if handoff::expire_if_due(&mut record, now) {
                    persist(&record, stored_version)?;
                }
                match operation.as_str() {
                    "propose" => {
                        let packet: handoff::HandoffPacket = serde_json::from_slice(&packet_json).map_err(|_| "invalid handoff packet".to_string())?;
                        handoff::check_proposal_replay(&record, &packet, &context).map_err(|e| e.to_string())?;
                        serde_json::to_vec(&serde_json::json!({"status":"duplicate","handoff_id":handoff_id,"state":record.state,"version":record.version,"idempotent":true})).map_err(|e| e.to_string())
                    }
                    "transition" => {
                        let next: handoff::HandoffState = serde_json::from_slice(&packet_json).map_err(|_| "invalid handoff state".to_string())?;
                        let previous = record.version;
                        let applied = handoff::transition_authenticated(&mut record, next, &reason, &context).map_err(|e| e.to_string())?;
                        if applied { persist(&record, previous)?; }
                        serde_json::to_vec(&serde_json::json!({"status":if applied {"transitioned"} else {"duplicate"},"handoff_id":handoff_id,"state":record.state,"version":record.version,"idempotent":!applied})).map_err(|e| e.to_string())
                    }
                    "prepare_project" => {
                        let request: handoff::PrepareProjectHandoff = serde_json::from_slice(&packet_json).map_err(|_| "invalid project handoff request".to_string())?;
                        let project = connection.get_project(&request.project_id).map_err(|e| e.to_string())?.ok_or_else(|| "registered_project_not_found".to_string())?;
                        let project = handoff::resolve_project_identity(&project).map_err(|e| e.to_string())?;
                        if (project.project_id.starts_with("shell-project-")
                            || request.expected_identity_digest.is_some())
                            && request.expected_identity_digest.as_deref() != Some(project.identity_digest.as_str())
                        {
                            return Err("project_target_changed".to_string());
                        }
                        let binding = evohime_local_storage::domains::audit::task_binding(db, &request.source_task_id).map_err(|e| e.to_string())?.ok_or_else(|| "personal_source_task_not_found".to_string())?;
                        let source = handoff::verify_personal_source(&request.source_task_id, binding).map_err(|e| e.to_string())?;
                        let previous = record.version;
                        let applied = handoff::prepare_project_handoff(&mut record, project, source, &context).map_err(|e| e.to_string())?;
                        if applied { persist(&record, previous)?; }
                        // Exact target is returned only to this authenticated
                        // Shell. The shared event projection omits it.
                        serde_json::to_vec(&serde_json::json!({"status":if applied {"project_prepared"} else {"duplicate"},"handoff_id":handoff_id,"state":record.state,"version":record.version,"idempotent":!applied,"target":record.project_target})).map_err(|e| e.to_string())
                    }
                    "confirm_project" => {
                        let request: handoff::ConfirmProjectHandoff = serde_json::from_slice(&packet_json).map_err(|_| "invalid project consent request".to_string())?;
                        let target = record.project_target.as_ref().ok_or_else(|| "project_not_prepared".to_string())?;
                        let project = connection.get_project(&target.project.project_id).map_err(|e| e.to_string())?.ok_or_else(|| "registered_project_not_found".to_string())?;
                        let project = handoff::resolve_project_identity(&project).map_err(|e| e.to_string())?;
                        let binding = evohime_local_storage::domains::audit::task_binding(db, &target.source.task_id).map_err(|e| e.to_string())?.ok_or_else(|| "personal_source_task_not_found".to_string())?;
                        let source = handoff::verify_personal_source(&target.source.task_id, binding).map_err(|e| e.to_string())?;
                        let previous = record.version;
                        let applied = handoff::confirm_project_handoff(&mut record, &request, &project, &source, &context).map_err(|e| e.to_string())?;
                        if applied { persist(&record, previous)?; }
                        // Acknowledges local metadata consent, never a task
                        // start, approval token, or execution grant.
                        serde_json::to_vec(&serde_json::json!({"status":if applied {"project_consent_recorded"} else {"duplicate"},"handoff_id":handoff_id,"state":record.state,"version":record.version,"idempotent":!applied,"target":record.project_target})).map_err(|e| e.to_string())
                    }
                    "launch_project" => {
                        let request: handoff::LaunchProjectHandoff = serde_json::from_slice(&packet_json).map_err(|_| "invalid project launch request".to_string())?;
                        let target = record.project_target.as_ref().ok_or_else(|| "project_not_prepared".to_string())?;
                        let registered = connection.get_project(&target.project.project_id).map_err(|e| e.to_string())?.ok_or_else(|| "registered_project_not_found".to_string())?;
                        let project = handoff::resolve_project_identity(&registered).map_err(|e| e.to_string())?;
                        let binding = evohime_local_storage::domains::audit::task_binding(db, &target.source.task_id).map_err(|e| e.to_string())?.ok_or_else(|| "personal_source_task_not_found".to_string())?;
                        let source = handoff::verify_personal_source(&target.source.task_id, binding).map_err(|e| e.to_string())?;
                        let previous = record.version;
                        let applied = handoff::claim_project_launch(&mut record, &request, &project, &source, &registered.workspace_path, &context).map_err(|e| e.to_string())?;
                        if applied {
                            persist(&record, previous)?;
                            let launch = record.project_launch.as_ref().ok_or_else(|| "project_launch_missing".to_string())?;
                            claimed_launch = Some((launch.seed.clone(), project, source, record.version));
                        }
                        project_launch_response(&record, if applied {"project_launch_claimed"} else {"duplicate"}, !applied)
                    }
                    "get" => {
                        let mut response = serde_json::json!({"status":record.state,"handoff_id":handoff_id,"version":record.version,"record":&record});
                        if let Some(launch) = record.project_launch.as_ref() {
                            response["dispatch_state"] = serde_json::json!(launch.dispatch_state);
                            if launch.dispatch_state == handoff::ProjectLaunchState::Dispatched {
                                response["chat_seed"] = serde_json::json!(&launch.seed);
                            }
                        }
                        serde_json::to_vec(&response).map_err(|e| e.to_string())
                    },
                    _ => Err("unsupported handoff operation".to_string()),
                }
            }.await;
            if let Some((seed, project, source, claimed_version)) = claimed_launch {
                // A failure after the durable claim cannot be retried
                // automatically, because the task may already have started.
                result = async {
                    let journal = state
                        .lock()
                        .await
                        .journal
                        .clone()
                        .ok_or_else(|| "storage journal is not configured".to_string())?;
                    let dispatched =
                        dispatch_claimed_project(&state, &journal, &seed, &project, &source)
                            .await?;
                    let database = journal.database().lock().await;
                    let db = database.connection();
                    let (_, bytes, _, version) = store::load(db, &handoff_id)
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| "handoff_not_found".to_string())?;
                    let mut record: handoff::HandoffRecord = serde_json::from_slice(&bytes)
                        .map_err(|_| "handoff_state_corrupt".to_string())?;
                    if version != claimed_version || record.version != version {
                        return Err("delegated_dispatch_unknown".to_owned());
                    }
                    let now = crate::task_memory::now_millis() as i64;
                    handoff::finish_project_launch(&mut record, &seed, dispatched, now)
                        .map_err(|e| e.to_string())?;
                    let bytes = serde_json::to_vec(&record).map_err(|e| e.to_string())?;
                    if !store::transition(
                        db,
                        &handoff_id,
                        &bytes,
                        &format!("{:?}", record.state).to_lowercase(),
                        version,
                        now,
                    )
                    .map_err(|e| e.to_string())?
                    {
                        return Err("delegated_dispatch_unknown".to_owned());
                    }
                    project_launch_response(
                        &record,
                        if dispatched {
                            "project_chat_dispatched"
                        } else {
                            "project_chat_dispatch_failed"
                        },
                        false,
                    )
                }
                .await;
            }
            // History is a direct authenticated read, not a lifecycle event.
            if event_operation == "list_source" {
                let _ = reply.send(result);
                return;
            }
            let event_value = result
                .as_ref()
                .ok()
                .and_then(|payload| serde_json::from_slice::<serde_json::Value>(payload).ok());
            let event = CoreEvent::TypedAgentHandoffContract {
                handoff_id: event_handoff_id,
                operation: event_operation,
                state: event_value
                    .as_ref()
                    .and_then(|value| value.get("state"))
                    .or_else(|| event_value.as_ref().and_then(|value| value.get("status")))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("failed")
                    .to_owned(),
                version: event_value
                    .as_ref()
                    .and_then(|value| value.get("version"))
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
                projection_json: handoff_event_projection(event_value.as_ref()),
            };
            let (journal, events) = {
                let guard = state.lock().await;
                (guard.journal.clone(), guard.events.clone())
            };
            if let Some(journal) = journal {
                let _ = journal.record(&event).await;
            }
            let _ = events.send(event).await;
            let _ = reply.send(result);
        }
        CoreCommand::SchemaDrivenAgentConfiguration {
            operation,
            scope,
            payload,
            expected_revision,
            idempotency_key: _,
            reply,
        } => {
            let event_operation = operation.clone();
            let event_scope = scope.clone();
            let result = async {
                    let journal = state.lock().await.journal.clone().ok_or_else(|| "storage journal is not configured".to_string())?;
                    let scope_kind = match scope.as_str() { "application" => crate::schema_driven_agent_configuration::ConfigurationScope::ApplicationDefaults, "workspace" => crate::schema_driven_agent_configuration::ConfigurationScope::WorkspaceDefaults, "agent" => crate::schema_driven_agent_configuration::ConfigurationScope::AgentProfile, "conversation" => crate::schema_driven_agent_configuration::ConfigurationScope::ConversationDefaults, "run" => crate::schema_driven_agent_configuration::ConfigurationScope::RunOverride, _ => return Err("invalid_configuration_scope".into()) };
                    let schema = crate::schema_driven_agent_configuration::builtin_schema(scope_kind)
                        .map_err(|error| error.to_string())?;
                    match operation.as_str() {
                        "get_schema" => serde_json::to_vec(&schema).map_err(|e| e.to_string()),
                        "get_snapshot" => {
                            let Some((_, snapshot, _)) = journal.schema_configuration(&scope).await? else { return serde_json::to_vec(&serde_json::json!({"status":"not_configured","scope":scope,"schema":schema})).map_err(|e| e.to_string()); };
                            Ok(snapshot)
                        }
                        "apply" => {
                            let input: serde_json::Value = serde_json::from_slice(&payload).map_err(|_| "invalid_configuration_payload".to_string())?;
                            let mut values = input.get("values").and_then(serde_json::Value::as_object).cloned().unwrap_or_default();
                            let patches = if let Some(raw) = input.get("patches").and_then(serde_json::Value::as_array) {
                                let mut parsed = Vec::with_capacity(raw.len());
                                for item in raw { let object = item.as_object().ok_or_else(|| "invalid_configuration_patch".to_string())?; let kind = match object.get("kind").and_then(serde_json::Value::as_str).unwrap_or("") { "SetField" => crate::schema_driven_agent_configuration::PatchKind::SetField, "ClearOverride" => crate::schema_driven_agent_configuration::PatchKind::ClearOverride, "ResetSection" => crate::schema_driven_agent_configuration::PatchKind::ResetSection, "BindReference" => crate::schema_driven_agent_configuration::PatchKind::BindReference, _ => return Err("invalid_configuration_patch_kind".into()) }; let field = object.get("field").and_then(serde_json::Value::as_str).ok_or_else(|| "patch_field_required".to_string())?.to_owned(); let value = object.get("value").cloned(); if matches!(kind, crate::schema_driven_agent_configuration::PatchKind::SetField | crate::schema_driven_agent_configuration::PatchKind::BindReference) { if let Some(value) = &value { values.insert(field.clone(), value.clone()); } } else if matches!(kind, crate::schema_driven_agent_configuration::PatchKind::ClearOverride) { values.remove(&field); } else { values.clear(); } parsed.push(crate::schema_driven_agent_configuration::ConfigurationPatch { kind, field, value_json: value }); }
                                parsed
                            } else { values.iter().map(|(field, value)| crate::schema_driven_agent_configuration::ConfigurationPatch { kind: crate::schema_driven_agent_configuration::PatchKind::SetField, field: field.clone(), value_json: Some(value.clone()) }).collect::<Vec<_>>() };
                            crate::schema_driven_agent_configuration::validate_patches(&schema, &patches).map_err(|e| e.to_string())?;
                            let layers = [("requested", &values)];
                            let current = journal.schema_configuration(&scope).await?;
                            let revision = current.as_ref().map(|(_, _, revision)| *revision).unwrap_or(0);
                            if current.is_some() && revision != expected_revision { return Err("configuration_revision_conflict".into()); }
                            let snapshot = crate::schema_driven_agent_configuration::effective_snapshot(scope_kind, &schema, revision + 1, &layers).map_err(|e| e.to_string())?;
                            let schema_json = serde_json::to_vec(&schema).map_err(|e| e.to_string())?; let snapshot_json = serde_json::to_vec(&snapshot).map_err(|e| e.to_string())?;
                            if !journal.save_schema_configuration(&scope, &schema_json, &snapshot_json, revision + 1, crate::task_memory::now_millis() as i64, expected_revision).await? { return Err("configuration_revision_conflict".into()); }
                            Ok(snapshot_json)
                        }
                        _ => Err("unsupported_configuration_operation".into()),
                    }
                }.await;
            let revision = result
                .as_ref()
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(bytes).ok())
                .and_then(|v| v.get("revision").and_then(serde_json::Value::as_u64))
                .unwrap_or(0);
            let projection_json = result
                .as_ref()
                .ok()
                .and_then(|bytes| String::from_utf8(bytes.clone()).ok())
                .unwrap_or_else(|| "{}".into());
            let event = CoreEvent::SchemaDrivenAgentConfiguration {
                scope: event_scope,
                operation: event_operation,
                revision,
                projection_json,
            };
            let journal = state.lock().await.journal.clone();
            if let Some(journal) = journal {
                let _ = journal.record(&event).await;
            }
            TaskCoordinator::emit_state_event(&state, event).await;
            let _ = reply.send(result);
        }
        CoreCommand::ExperienceReplayLibrary {
            operation,
            scope,
            scope_id,
            payload,
            expected_revision,
            idempotency_key: _,
            reply,
        } => {
            let event_scope = scope.clone();
            let event_operation = operation.clone();
            let result = async {
                let journal = state
                    .lock()
                    .await
                    .journal
                    .clone()
                    .ok_or_else(|| "storage journal is not configured".to_string())?;
                let database = journal.database().lock().await;
                if !matches!(
                    scope.as_str(),
                    "Session" | "Project" | "User" | "RoleProfile" | "WorkflowProfile"
                ) {
                    return Err("invalid_experience_scope".into());
                }
                match operation.as_str() {
                    "write" => {
                        let record: serde_json::Value = serde_json::from_slice(&payload)
                            .map_err(|_| "invalid_experience_record".to_string())?;
                        let id = record
                            .get("id")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| "invalid_experience_record".to_string())?;
                        let hash = record
                            .get("content_hash")
                            .and_then(|v| v.as_str())
                            .ok_or_else(|| "invalid_experience_record".to_string())?;
                        let json = serde_json::to_vec(&record).map_err(|e| e.to_string())?;
                        let saved = evohime_local_storage::experience_replay_library_store::put(
                            database.connection(),
                            id,
                            &scope,
                            &scope_id,
                            &json,
                            hash,
                            crate::task_memory::now_millis() as i64,
                        )
                        .map_err(|e| e.to_string())?;
                        serde_json::to_vec(&serde_json::json!({
                            "status": if saved { "stored" } else { "duplicate" },
                            "id": id,
                            "revision": 1,
                            "idempotent": !saved
                        }))
                        .map_err(|e| e.to_string())
                    }
                    "list" | "context" => {
                        let records = evohime_local_storage::experience_replay_library_store::list(
                            database.connection(),
                            &scope,
                            &scope_id,
                            64,
                        )
                        .map_err(|e| e.to_string())?;
                        let records: Vec<serde_json::Value> = records
                            .into_iter()
                            .filter_map(|b| serde_json::from_slice(&b).ok())
                            .collect();
                        serde_json::to_vec(&serde_json::json!({
                            "status": "ok",
                            "scope": scope,
                            "records": records
                        }))
                        .map_err(|e| e.to_string())
                    }
                    _ => Err("unsupported_experience_operation".into()),
                }
            }
            .await;
            let revision = result
                .as_ref()
                .ok()
                .and_then(|b| serde_json::from_slice::<serde_json::Value>(b).ok())
                .and_then(|v| v.get("revision").and_then(serde_json::Value::as_u64))
                .unwrap_or(expected_revision);
            let projection_json = result
                .as_ref()
                .ok()
                .and_then(|b| String::from_utf8(b.clone()).ok())
                .unwrap_or_else(|| "{}".into());
            let event = CoreEvent::ExperienceReplayLibrary {
                scope: event_scope,
                operation: event_operation,
                revision,
                projection_json,
            };
            let journal = state.lock().await.journal.clone();
            if let Some(journal) = journal {
                let _ = journal.record(&event).await;
            }
            TaskCoordinator::emit_state_event(&state, event).await;
            let _ = reply.send(result);
        }
        _ => unreachable!("command routed to the wrong coordinator domain"),
    }
}

#[cfg(test)]
mod handoff_projection_tests {
    use super::*;

    type DelegationObservation = (
        String,
        String,
        std::path::PathBuf,
        crate::ConversationExecutionContext,
    );
    struct DelegationExecutor(tokio::sync::mpsc::UnboundedSender<DelegationObservation>);
    impl crate::TaskExecutor for DelegationExecutor {
        fn execute(
            &self,
            _: String,
            _: String,
            _: tokio_util::sync::CancellationToken,
            _: crate::EventSink,
        ) -> futures_util::future::BoxFuture<'static, Result<String, crate::AgentRunError>>
        {
            Box::pin(async { Ok("unexpected default path".into()) })
        }
        fn execute_in_conversation(
            &self,
            task_id: String,
            prompt: String,
            root: std::path::PathBuf,
            context: crate::ConversationExecutionContext,
            _: tokio_util::sync::CancellationToken,
            _: crate::EventSink,
        ) -> futures_util::future::BoxFuture<'static, Result<String, crate::AgentRunError>>
        {
            let _ = self.0.send((task_id, prompt, root, context));
            Box::pin(async { Ok("review done".into()) })
        }
    }

    async fn call(
        coordinator: &TaskCoordinator,
        operation: &str,
        packet: serde_json::Value,
        version: u64,
        key: &str,
    ) -> serde_json::Value {
        call_result(coordinator, operation, packet, version, key)
            .await
            .unwrap()
    }

    async fn call_result(
        coordinator: &TaskCoordinator,
        operation: &str,
        packet: serde_json::Value,
        version: u64,
        key: &str,
    ) -> Result<serde_json::Value, String> {
        let (reply, result) = tokio::sync::oneshot::channel();
        coordinator
            .dispatch(CoreCommand::TypedAgentHandoffContract {
                operation: operation.into(),
                handoff_id: "local-project-review".into(),
                packet_json: serde_json::to_vec(&packet).unwrap(),
                principal: "local-shell-controller".into(),
                verified_actor: "ipc-shell:test".into(),
                source_request_id: format!("request-{key}"),
                reason: "test".into(),
                expected_version: version,
                idempotency_key: key.into(),
                reply,
            })
            .await
            .unwrap();
        serde_json::from_slice(&result.await.unwrap()?).map_err(|error| error.to_string())
    }

    #[tokio::test]
    async fn explicit_project_launch_dispatches_exactly_one_independent_read_only_chat() {
        let directory = tempfile::tempdir().unwrap();
        let workspace = directory.path().join("workspace");
        std::fs::create_dir(&workspace).unwrap();
        let path = workspace.to_str().unwrap();
        let journal = EventJournal::open(directory.path().join("handoff.db")).unwrap();
        let registered = {
            let database = journal.database().lock().await;
            let project_id = format!(
                "shell-project-{}",
                crate::task_memory::project_scope_id(path)
            );
            let registration =
                serde_json::from_value(serde_json::json!({"title":"Review","workspace_path":path}))
                    .unwrap();
            crate::typed_agent_handoff_contract::register_shell_project(
                &database,
                &project_id,
                0,
                registration,
            )
            .unwrap()
        };
        journal
            .accept_conversation_message(
                crate::typed_agent_handoff_contract::PERSONAL_CONVERSATION_ID,
                &crate::task_memory::project_scope_id(""),
                "personal-source",
                "source-message",
                "private context",
            )
            .await
            .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (coordinator, _notifications) = TaskCoordinator::new_with_journal(
            64,
            Some(Arc::new(DelegationExecutor(tx))),
            journal.clone(),
        );
        let now = crate::task_memory::now_millis() as i64;
        let packet = serde_json::json!({
            "version":1,"handoff_id":"local-project-review","from":"personal","target":"project",
            "objective":"Review src structure","reason_code":"review","summary":"do not transfer",
            "checkpoint_ref":null,"artifact_refs":[],"evidence_refs":[],"open_questions":[],"blockers":[],
            "goal_id":null,"workflow_run_id":"review","parent_run_id":null,
            "requested_context":{"max_bytes":1024,"include_checkpoint":false,"include_artifacts":false,"include_evidence":false,"include_messages":false},
            "created_at_ms":now,"expires_at_ms":now+60_000
        });
        let proposed = call(&coordinator, "propose", packet, 0, "propose").await;
        assert_eq!(proposed["version"], 1);
        assert!(call_result(&coordinator,"prepare_project",serde_json::json!({"project_id":registered.project_id,"source_task_id":"missing-source","expected_identity_digest":registered.identity_digest}),1,"missing-source").await.is_err());
        assert!(call_result(&coordinator,"prepare_project",serde_json::json!({"project_id":registered.project_id,"source_task_id":"personal-source","expected_identity_digest":"changed"}),1,"changed-target").await.is_err());
        assert!(call_result(&coordinator,"prepare_project",serde_json::json!({"project_id":registered.project_id,"source_task_id":"personal-source"}),1,"missing-binding").await.is_err());
        assert!(rx.try_recv().is_err());
        let prepared = call(&coordinator,"prepare_project",serde_json::json!({"project_id":registered.project_id,"source_task_id":"personal-source","expected_identity_digest":registered.identity_digest}),1,"prepare").await;
        let digest = prepared["target"]["proposal_digest"]
            .as_str()
            .unwrap()
            .to_owned();
        let consent = call(
            &coordinator,
            "confirm_project",
            serde_json::json!({"proposal_digest":digest}),
            2,
            "confirm",
        )
        .await;
        assert_eq!(consent["state"], "accepted");
        assert!(rx.try_recv().is_err());
        let launch =
            serde_json::json!({"proposal_digest":digest,"confirm_read_only_execution":true});
        let dispatched = call(&coordinator, "launch_project", launch.clone(), 3, "launch").await;
        assert_eq!(dispatched["status"], "project_chat_dispatched");
        let seed: crate::typed_agent_handoff_contract::DelegatedProjectChatSeed =
            serde_json::from_value(dispatched["chat_seed"].clone()).unwrap();
        let (task_id, prompt, root, context) =
            tokio::time::timeout(std::time::Duration::from_secs(3), rx.recv())
                .await
                .unwrap()
                .unwrap();
        assert_eq!(task_id, seed.task_id);
        assert_eq!(prompt, "Review src structure");
        assert_eq!(root, workspace);
        assert_eq!(
            context.conversation_id.as_deref(),
            Some(seed.chat_id.as_str())
        );
        assert!(context.history.is_empty());
        assert!(context.read_only_subagent);
        assert_eq!(
            context.session_binding.unwrap().permission_mode,
            Some(evohime_permissions::PermissionMode::Deny)
        );
        let replay = call(&coordinator, "launch_project", launch, 3, "launch").await;
        assert_eq!(replay["status"], "duplicate");
        assert_eq!(replay["chat_seed"], dispatched["chat_seed"]);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), rx.recv())
                .await
                .is_err()
        );
        let database = journal.database().lock().await;
        assert!(
            evohime_local_storage::domains::audit::is_bound_message_dispatched(
                database.connection(),
                &seed.task_id,
                &seed.chat_id,
                &seed.client_message_id,
                &crate::task_memory::project_scope_id(path)
            )
            .unwrap()
        );
        let history: serde_json::Value = serde_json::from_slice(
            &personal_source_history(
                database.connection(),
                "personal-source",
                "local-shell-controller",
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(history["rows"].as_array().unwrap().len(), 1);
        assert_eq!(history["rows"][0]["handoff_id"], "local-project-review");
        assert_eq!(history["rows"][0]["dispatch_state"], "dispatched");
        assert_eq!(history["rows"][0]["objective"], "Review src structure");
        assert!(!history.to_string().contains("private context"));
        let foreign: serde_json::Value = serde_json::from_slice(
            &personal_source_history(database.connection(), "personal-source", "other-controller")
                .unwrap(),
        )
        .unwrap();
        assert!(foreign["rows"].as_array().unwrap().is_empty());
        assert!(personal_source_history(
            database.connection(),
            "missing-source",
            "local-shell-controller"
        )
        .is_err());
    }

    #[test]
    fn delegated_history_exposes_only_exact_bound_task_events() {
        use crate::typed_agent_handoff_contract::{
            DelegatedProjectChatSeed, ProjectHandoffLaunch, ProjectLaunchState,
        };
        use evohime_local_storage::domains::audit;
        let directory = tempfile::tempdir().unwrap();
        let db = evohime_local_storage::LocalDatabase::open(directory.path().join("history.db"))
            .unwrap();
        let connection = db.connection();
        let workspace_path = directory.path().to_str().unwrap();
        let scope = crate::task_memory::project_scope_id(workspace_path);
        let seed = DelegatedProjectChatSeed {
            chat_id: "child-chat".into(),
            workspace_path: workspace_path.into(),
            task_id: "original-task".into(),
            client_message_id: "original-message".into(),
            prompt: "read only".into(),
        };
        let launch = ProjectHandoffLaunch {
            proposal_digest: "unused".into(),
            launch_revision: 3,
            seed: seed.clone(),
            dispatch_state: ProjectLaunchState::Dispatched,
        };
        assert_eq!(
            delegated_execution(connection, &launch).unwrap()["state"],
            "unknown"
        );
        let body = br#"{"content":"read only"}"#;
        audit::accept_message(
            connection,
            audit::AcceptMessageInput {
                conversation_id: &seed.chat_id,
                workspace_id: &scope,
                task_id: &seed.task_id,
                client_message_id: &seed.client_message_id,
                authoritative_payload: body,
                renderer_payload: body,
                content_hash: &"a".repeat(64),
                timestamp_ms: 1,
            },
        )
        .unwrap();
        assert_eq!(
            delegated_execution(connection, &launch).unwrap()["state"],
            "unknown"
        );
        // Use the ordinary durable dispatch state, not the metadata flag alone.
        assert!(
            audit::claim_message_dispatch(connection, &seed.chat_id, &seed.client_message_id)
                .unwrap()
        );
        audit::finish_message_dispatch(connection, &seed.chat_id, &seed.client_message_id, true)
            .unwrap();
        let record = |task: &str, kind: &str, payload: &[u8], timestamp_ms| {
            audit::append_event(
                connection,
                audit::NewConversationEvent {
                    conversation_id: &seed.chat_id,
                    workspace_id: &scope,
                    kind,
                    category: "message",
                    authoritative_payload: payload,
                    renderer_payload: payload,
                    correlation_id: Some(task),
                    causation_id: None,
                    task_id: Some(task),
                    run_id: None,
                    turn_id: None,
                    client_message_id: None,
                    persistence_class: "durable",
                    sensitivity: "user_content",
                    timestamp_ms,
                },
            )
            .unwrap()
        };
        record(&seed.task_id, "task_started", b"{}", 2);
        assert_eq!(
            delegated_execution(connection, &launch).unwrap()["state"],
            "started"
        );
        record(
            &seed.task_id,
            "assistant_message_finalized",
            br#"{"content":"review done"}"#,
            3,
        );
        record(&seed.task_id, "task_completed", b"{}", 4);
        record(
            "other-task",
            "assistant_message_finalized",
            br#"{"content":"unrelated secret"}"#,
            5,
        );
        record("other-task", "task_completed", b"{}", 6);
        let outcome = delegated_execution(connection, &launch).unwrap();
        assert_eq!(outcome["state"], "completed");
        assert_eq!(outcome["excerpt"], "review done");
        assert!(!outcome.to_string().contains("unrelated"));
        // An unmet task with a final explanation is not successful, even
        // though it follows the same task_completed event contract.
        record(
            &seed.task_id,
            "assistant_message_finalized",
            br#"{"content":"partial explanation"}"#,
            7,
        );
        record(
            &seed.task_id,
            "task_completed",
            br#"{"terminal_status":"partial"}"#,
            8,
        );
        let partial = delegated_execution(connection, &launch).unwrap();
        assert_eq!(partial["state"], "partial");
        assert_eq!(partial["excerpt"], "partial explanation");
        record(
            &seed.task_id,
            "assistant_message_finalized",
            br#"{"content":"budget explanation"}"#,
            9,
        );
        record(
            &seed.task_id,
            "task_completed",
            br#"{"terminal_status":"budget_exhausted"}"#,
            10,
        );
        let exhausted = delegated_execution(connection, &launch).unwrap();
        assert_eq!(exhausted["state"], "budget_exhausted");
        assert_eq!(exhausted["excerpt"], "budget explanation");
        record(
            &seed.task_id,
            "task_completed",
            br#"{"terminal_status":"future_status"}"#,
            11,
        );
        let unknown = delegated_execution(connection, &launch).unwrap();
        assert_eq!(unknown["state"], "unknown");
        assert!(unknown.get("excerpt").is_none());
        record(&seed.task_id, "task_failed", b"{}", 12);
        let failure = delegated_execution(connection, &launch).unwrap();
        assert_eq!(failure["state"], "failed");
        assert!(failure.get("excerpt").is_none());
        let mut wrong = launch.clone();
        wrong.seed.task_id = "other-task".into();
        assert_eq!(
            delegated_execution(connection, &wrong).unwrap()["state"],
            "unknown"
        );
    }

    #[test]
    fn shared_handoff_event_never_copies_the_authenticated_get_record() {
        let response = serde_json::json!({
            "handoff_id": "handoff-1",
            "state": "accepted",
            "status": "accepted",
            "version": 2,
            "idempotent": true,
            "chat_seed": {"workspace_path":"private path","prompt":"private task","task_id":"private-id"},
            "record": {
                "packet": {"objective": "private task", "summary": "private context"},
                "provenance": {"source_actor": "ipc-shell:instance", "source_event": "request"},
                "transitions": [{"reason": "private decision"}]
            },
            "reason": "private reason",
            "actor": "private actor"
        });
        let projection: serde_json::Value =
            serde_json::from_str(&handoff_event_projection(Some(&response))).unwrap();
        assert_eq!(
            projection,
            serde_json::json!({
                "handoff_id": "handoff-1",
                "state": "accepted",
                "status": "accepted",
                "version": 2,
                "idempotent": true
            })
        );
        assert_eq!(handoff_event_projection(None), "{}");
    }
}
