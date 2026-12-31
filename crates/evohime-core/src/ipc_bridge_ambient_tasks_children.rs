use super::*;

/// Только подтверждённый shell-клиент Electron владеет чатом Улья.
fn is_trusted_hive_shell(client: Option<&AuthenticatedIpcClient>) -> bool {
    client.is_some_and(|identity| identity.client_role == "shell")
}

// The standalone daemon uses the authenticated Shell channel and a distinct
// UUID client identity/capability. Neither a route hint nor a command payload
// can create this verified connection context.
fn is_trusted_hive_daemon(client: Option<&AuthenticatedIpcClient>) -> bool {
    client.is_some_and(|identity| {
        identity.client_role == "shell"
            && identity.is_hive_daemon()
            && identity
                .client_id
                .strip_prefix("hive-")
                .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
    })
}

// Scope and terminal outcomes are Core-owned projections. The generic
// audit command must not manufacture evidence consumed by Survey.
fn hive_audit_source_allowed(
    client: Option<&AuthenticatedIpcClient>,
    task_id: &str,
    event_type: &str,
    payload: &[u8],
) -> bool {
    match event_type {
        "hive.task.scope"
        | "task.started"
        | "task.completed"
        | "task.failed"
        | "task.stopped"
        | "task.delivery_result"
        | "task.efficiency.final" => false,
        // The daemon reconciles stale child leases on startup. It may only
        // submit an aborted receipt; accepted/running reports originate in
        // typed Core workflow producers, never in the generic audit command.
        "child.workflow" => {
            if !is_trusted_hive_daemon(client) || payload.len() > 16 * 1024 {
                return false;
            }
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(payload) else {
                return false;
            };
            let Some(child) = value.get("child_task_id").and_then(|v| v.as_str()) else {
                return false;
            };
            let Some(parent) = value.get("parent_task_id").and_then(|v| v.as_str()) else {
                return false;
            };
            !child.is_empty()
                && child.len() <= 256
                && parent.len() <= 256
                && (task_id == child || (!parent.is_empty() && task_id == parent))
                && value.get("state").and_then(|v| v.as_str()) == Some("aborted")
                && value.get("receipt_source").is_none()
        }
        "hive.survey.workspace_basis" => {
            task_id.starts_with("eva-pulse-") && is_trusted_hive_daemon(client)
        }
        _ => true,
    }
}

// Native Antigravity execution has no verified Core effect adapter yet.
// Reject explicit native selection before any conversation acceptance or fallback.
fn native_antigravity_requested(start: &generated::StartTask) -> bool {
    [&start.provider, &start.preferred_route_hint]
        .into_iter()
        .map(|value| value.trim())
        .any(|value| {
            ["antigravity-native", "antigravity_native", "antigravity"]
                .iter()
                .any(|name| value.eq_ignore_ascii_case(name))
        })
}

fn start_task_route_hint(start: &generated::StartTask) -> Option<String> {
    if start.conversation_id == crate::conversation_event_log::HIVE_SYSTEM_CHAT_ID {
        return Some("hive".into());
    }
    match start.preferred_route_hint.as_str() {
        "local" | "cloud" => Some(start.preferred_route_hint.clone()),
        "codex_cli" if start.execution_kind == "coding" => Some("codex_cli".into()),
        // Route hints are user-selectable except for the isolated Hive route.
        _ => None,
    }
}

impl IpcBridge {
    pub(super) async fn dispatch_tasks_children<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        request_id: String,
        client_id: String,
        authenticated_client: Option<&AuthenticatedIpcClient>,
        command_hash: String,
        command: Option<generated::command_envelope::Command>,
    ) -> Result<(), IpcBridgeError> {
        match command {
            Some(generated::command_envelope::Command::PermissionMode(request)) => {
                if let Some(tools) = &self.tools {
                    let mode = match request.mode.as_str() {
                        "full" => PermissionMode::Allow,
                        "read_only" => PermissionMode::Deny,
                        _ => PermissionMode::Ask,
                    };
                    tools.permissions().set_all_modes(mode).await;
                    if request.mode == "read_only" {
                        tools
                            .permissions()
                            .set_mode(Permission::FilesystemRead, PermissionMode::Allow)
                            .await;
                        tools
                            .permissions()
                            .set_mode(Permission::GitRead, PermissionMode::Allow)
                            .await;
                    }
                }
            }
            Some(generated::command_envelope::Command::CreateProject(request)) => {
                let result = self
                    .dispatch_create_project(client_id, request_id, command_hash, request)
                    .await?;
                self.write_response(writer, "project.created", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::CreateTask(request)) => {
                let item = WorkItemRecord {
                    id: request.task_id,
                    project_id: request.project_id,
                    parent_id: (!request.parent_id.is_empty()).then_some(request.parent_id),
                    title: request.title,
                    description: request.description,
                    source_ref: (!request.source_ref.is_empty()).then_some(request.source_ref),
                    acceptance_criteria: request.acceptance_criteria,
                    non_goals: request.non_goals,
                    status: if request.status.is_empty() {
                        "backlog".into()
                    } else {
                        request.status
                    },
                    priority: request.priority,
                    estimate: (request.estimate != 0).then_some(request.estimate),
                    complexity: (!request.complexity.is_empty()).then_some(request.complexity),
                    attempt_count: 0,
                    version: 1,
                };
                let result = self
                    .dispatch_create_task(client_id, request_id, command_hash, item)
                    .await?;
                self.write_response(writer, "task.created", result).await?;
            }
            Some(generated::command_envelope::Command::UpdateTaskStatus(request)) => {
                let result = self
                    .dispatch_update_status(
                        client_id,
                        request_id,
                        command_hash,
                        request.task_id,
                        request.expected_version,
                        request.status,
                    )
                    .await?;
                self.write_response(writer, "task.status_updated", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::AddTaskEdge(request)) => {
                let result = self
                    .dispatch_add_edge(
                        client_id,
                        request_id,
                        command_hash,
                        request.from_task_id,
                        request.to_task_id,
                        request.kind,
                    )
                    .await?;
                self.write_response(writer, "task.edge_added", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::GetTaskGraph(request)) => {
                let result = self.dispatch_get_task_graph(request.project_id).await?;
                self.write_response(writer, "task.graph", result).await?;
            }
            Some(generated::command_envelope::Command::NextReadyTask(request)) => {
                let result = self.dispatch_next_ready_task(request.project_id).await?;
                self.write_response(writer, "task.next_ready", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::ImportPrd(request)) => {
                let result = self
                    .dispatch_import_prd(client_id, request_id, command_hash, request)
                    .await?;
                self.write_response(writer, "prd.imported", result).await?;
            }
            Some(generated::command_envelope::Command::GetTaskHistory(request)) => {
                let result = self
                    .dispatch_get_task_history(request.task_id, request.limit as usize)
                    .await?;
                self.write_response(writer, "task.history", result).await?;
            }
            Some(generated::command_envelope::Command::GetTaskContext(request)) => {
                let result = self
                    .dispatch_get_task_context(
                        request.project_id,
                        request.task_id,
                        request.max_chars as usize,
                    )
                    .await?;
                self.write_response(writer, "task.context", result).await?;
            }
            Some(generated::command_envelope::Command::GetTaskPlanSpec(request)) => {
                let result = self
                    .dispatch_get_task_plan_spec(
                        request.project_id,
                        request.task_id,
                        request.max_chars as usize,
                    )
                    .await?;
                self.write_response(writer, "task.plan_spec", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::ApplyApprovedBuild(request)) => {
                let result = self
                    .dispatch_apply_approved_build(
                        request.project_id,
                        request.run_id,
                        request.task_id,
                        request.approved_build_json,
                    )
                    .await?;
                self.write_response(writer, "build.applied", result).await?;
            }
            Some(generated::command_envelope::Command::PrepareBuild(request)) => {
                let result = self
                    .dispatch_prepare_build(request.project_id, request.proposal_json)
                    .await?;
                self.write_response(writer, "build.prepared", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::GetTaskSnapshot(request)) => {
                let task_id = request.task_id;
                let result = self
                    .dispatch_get_task_snapshot(request.project_id, task_id.clone())
                    .await?;
                self.write_task_response(writer, "task.snapshot", &task_id, result)
                    .await?;
            }
            Some(generated::command_envelope::Command::RestoreTaskSnapshot(request)) => {
                let result = self
                    .dispatch_restore_task_snapshot(
                        request.project_id,
                        request.task_id,
                        request.snapshot_id,
                    )
                    .await?;
                self.write_response(writer, "snapshot.restored", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::GetBuildPolicy(request)) => {
                let result = self.dispatch_get_build_policy(request.project_id).await?;
                self.write_response(writer, "build.policy", result).await?;
            }
            Some(generated::command_envelope::Command::SaveBuildPolicy(request)) => {
                let result = self
                    .dispatch_save_build_policy(
                        request.project_id,
                        request.policy_json,
                        request.expected_version,
                    )
                    .await?;
                self.write_response(writer, "build.policy.saved", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::StartTask(start)) => {
                let native_requested = native_antigravity_requested(&start);
                if native_requested
                    && (!crate::ordinary_chat_turn_queue::native_dispatch_available()
                        || start.preferred_route_hint != "antigravity_native"
                        || !start.provider.is_empty()
                        || !start.profile_id.is_empty()
                        || !start.goal_id.is_empty()
                        || !start.hive_project_id.is_empty()
                        || !start.hive_project_root.is_empty()
                        || start.workspace_path.is_empty()
                        || start.workspace_selection.is_some()
                        || start.permission_mode != "full"
                        || start.isolation_mode != "shared_workspace"
                        || start.model != "gemini-4-carbon-medium"
                        || start.reasoning_effort != "medium"
                        || start.prompt.is_empty()
                        || start.prompt.len() > 8192
                        || !crate::ordinary_chat_turn_queue::ordinary_chat_id(
                            &start.conversation_id,
                        )
                        || !crate::ordinary_chat_turn_queue::ordinary_chat_id(&start.task_id)
                        || !crate::ordinary_chat_turn_queue::ordinary_chat_id(
                            &start.client_message_id,
                        )
                        || !authenticated_client.is_some_and(|client| {
                            client.client_role == "shell"
                                && client.owner_shell_verified
                                && !client.is_hive_daemon()
                                && client.has_capability("ordinary_chat_turn_queue")
                                && client.has_capability("ordinary_chat_native_antigravity_v1")
                                && self
                                    .journal
                                    .owner_shell_is_live(&client.connection_generation)
                        }))
                {
                    self.write_conversation_event_log_response(
                        writer,
                        conversation_event_log_error(
                            "accept",
                            &start.conversation_id,
                            "antigravity_native_execution_unavailable",
                        ),
                    )
                    .await?;
                    return Ok(());
                }
                // Initial delegation is dispatched only by the authenticated
                // handoff claim, not by a generic StartTask with caller-chosen
                // permission mode. Later user turns need the real seed binding.
                // Initial local assistant seeds are only admitted by the signed
                // reservation path; caller-chosen generic task/turn IDs cannot
                // manufacture a dispatch receipt or start them again.
                if start.task_id.starts_with("local-assistant-task-")
                    || start
                        .client_message_id
                        .starts_with("local-assistant-message-")
                {
                    self.write_conversation_event_log_response(
                        writer,
                        conversation_event_log_error("accept", &start.conversation_id, "forbidden"),
                    )
                    .await?;
                    return Ok(());
                }
                if let Some(seed) = start.conversation_id.strip_prefix("local-assistant-chat-") {
                    let allowed = {
                        let database = self.journal.database().lock().await;
                        let task_id = format!("local-assistant-task-{seed}");
                        let message_id = format!("local-assistant-message-{seed}");
                        let admitted = database.connection().query_row(
                            "SELECT EXISTS(SELECT 1 FROM local_assistant_chat_requests
                             WHERE chat_id=?1 AND task_id=?2 AND message_id=?3 AND state='admitted')",
                            rusqlite::params![start.conversation_id, task_id, message_id],
                            |row| row.get::<_, bool>(0),
                        ).unwrap_or(false);
                        admitted
                            && evohime_local_storage::domains::audit::is_bound_message_dispatched(
                                database.connection(),
                                &task_id,
                                &start.conversation_id,
                                &message_id,
                                &crate::task_memory::project_scope_id(&start.workspace_path),
                            )
                            .unwrap_or(false)
                    };
                    if !allowed {
                        self.write_conversation_event_log_response(
                            writer,
                            conversation_event_log_error(
                                "accept",
                                &start.conversation_id,
                                "forbidden",
                            ),
                        )
                        .await?;
                        return Ok(());
                    }
                }
                if crate::typed_agent_handoff_contract::reserved_delegated_seed(
                    &start.task_id,
                    &start.client_message_id,
                ) {
                    self.write_conversation_event_log_response(
                        writer,
                        conversation_event_log_error("accept", &start.conversation_id, "forbidden"),
                    )
                    .await?;
                    return Ok(());
                }
                if start.conversation_id.starts_with("delegated-chat-") {
                    let allowed = if let Some((task_id, message_id)) =
                        crate::typed_agent_handoff_contract::delegated_seed_ids(
                            &start.conversation_id,
                        ) {
                        let database = self.journal.database().lock().await;
                        evohime_local_storage::domains::audit::is_bound_message_dispatched(
                            database.connection(),
                            &task_id,
                            &start.conversation_id,
                            &message_id,
                            &crate::task_memory::project_scope_id(&start.workspace_path),
                        )
                        .unwrap_or(false)
                    } else {
                        false
                    };
                    if !allowed {
                        self.write_conversation_event_log_response(
                            writer,
                            conversation_event_log_error(
                                "accept",
                                &start.conversation_id,
                                "forbidden",
                            ),
                        )
                        .await?;
                        return Ok(());
                    }
                }
                let trusted_hive_shell = is_trusted_hive_shell(authenticated_client);
                let trusted_hive_daemon = is_trusted_hive_daemon(authenticated_client);
                let hive_conversation =
                    start.conversation_id == crate::conversation_event_log::HIVE_SYSTEM_CHAT_ID;
                if hive_conversation && !trusted_hive_shell {
                    self.write_conversation_event_log_response(
                        writer,
                        conversation_event_log_error("accept", &start.conversation_id, "forbidden"),
                    )
                    .await?;
                    return Ok(());
                }
                if trusted_hive_daemon
                    && hive_conversation
                    && (start.task_id.is_empty() || start.client_message_id != start.task_id)
                {
                    self.write_conversation_event_log_response(
                        writer,
                        conversation_event_log_error(
                            "accept",
                            &start.conversation_id,
                            "invalid_argument",
                        ),
                    )
                    .await?;
                    return Ok(());
                }
                let has_conversation = !start.conversation_id.is_empty();
                let has_client_message = !start.client_message_id.is_empty();
                if has_conversation != has_client_message {
                    self.write_conversation_event_log_response(
                        writer,
                        conversation_event_log_error(
                            "accept",
                            &start.conversation_id,
                            "invalid_argument",
                        ),
                    )
                    .await?;
                    return Ok(());
                }
                // Only an authenticated ordinary workspace chat may request
                // reference roots. The shell sends set identity/version/hash,
                // never arbitrary paths or additional grants.
                let pinned_workspace = if let Some(selection) = &start.workspace_selection {
                    if !trusted_hive_shell
                        || !has_conversation
                        || hive_conversation
                        || start.workspace_path.is_empty()
                        || start.isolation_mode == "isolated_worktree"
                        || !matches!(start.preferred_route_hint.as_str(), "cloud" | "local")
                        || !start.hive_project_id.is_empty()
                        || !start.hive_project_root.is_empty()
                    {
                        self.write_conversation_event_log_response(
                            writer,
                            conversation_event_log_error(
                                "accept",
                                &start.conversation_id,
                                "forbidden",
                            ),
                        )
                        .await?;
                        return Ok(());
                    }
                    let selection = crate::workspace_sets::TaskWorkspaceSelection {
                        set_id: selection.set_id.clone(),
                        version: selection.version,
                        content_hash: selection.content_hash.clone(),
                        reference_root_ids: selection.reference_root_ids.clone(),
                    };
                    let database = self.journal.database().lock().await;
                    let result = (|| {
                        let json = evohime_local_storage::workspace_sets_store::get(
                            database.connection(),
                            &selection.set_id,
                        )
                        .ok()??;
                        let set: crate::workspace_sets::WorkspaceSet =
                            serde_json::from_slice(&json).ok()?;
                        let identity = crate::workspace_sets::TrustedChatTask {
                            task_id: &start.task_id,
                            conversation_id: &start.conversation_id,
                            workspace_root: std::path::Path::new(&start.workspace_path),
                        };
                        crate::workspace_sets::pin_chat_workspace(&set, selection, &identity).ok()
                    })();
                    drop(database);
                    let Some(receipt) = result else {
                        self.write_conversation_event_log_response(
                            writer,
                            conversation_event_log_error(
                                "accept",
                                &start.conversation_id,
                                "invalid_workspace_binding",
                            ),
                        )
                        .await?;
                        return Ok(());
                    };
                    Some(receipt)
                } else {
                    None
                };
                // Normal project UUID chats take the owner-owned FIFO path.
                // Reserved API/delegation/Hive/scheduled namespaces remain separate.
                if crate::ordinary_chat_turn_queue::ordinary_chat_id(&start.conversation_id)
                    && has_client_message
                    && !start.workspace_path.is_empty()
                    && authenticated_client.is_some_and(|client| {
                        client
                            .client_capabilities
                            .iter()
                            .any(|cap| cap == "ordinary_chat_turn_queue")
                    })
                {
                    let verified = authenticated_client.is_some_and(|client| {
                        client.client_role == "shell" && client.owner_shell_verified
                    });
                    let result = async {
                        if !verified
                            || !start.hive_project_id.is_empty()
                            || !start.hive_project_root.is_empty()
                        {
                            return Err("permission_denied");
                        }
                        let coordinator = self
                            .coordinator
                            .as_ref()
                            .ok_or("task_runtime_unavailable")?;
                        let project_id = format!(
                            "shell-project-{}",
                            crate::task_memory::project_scope_id(&start.workspace_path)
                        );
                        let identity = {
                            let db = self.journal.database().lock().await;
                            if !crate::ipc_bridge::ipc_bridge_ambient_workflow::local_assistant_project_admitted(
                                db.connection(),
                                &project_id,
                            )? {
                                return Err("project_not_available");
                            }
                            let record = db
                                .get_project(&project_id)
                                .map_err(|_| "storage_failed")?
                                .ok_or("project_not_available")?;
                            crate::typed_agent_handoff_contract::resolve_project_identity(&record)
                                .map_err(|_| "project_not_available")?
                        };
                        let mut binding = build_session_binding_from_start_task(&start);
                        if let Some(receipt) = pinned_workspace {
                            binding
                                .get_or_insert_with(Default::default)
                                .pinned_workspace = Some(receipt);
                        }
                        let turn = crate::ordinary_chat_turn_queue::Turn {
                            conversation_id: start.conversation_id.clone(),
                            task_id: start.task_id.clone(),
                            client_message_id: start.client_message_id.clone(),
                            prompt: start.prompt.clone(),
                            workspace_path: start.workspace_path.clone(),
                            canonical_workspace: identity.canonical_workspace,
                            project_id,
                            project_version: identity.project_version,
                            identity_digest: identity.identity_digest,
                            preferred_route_hint: if native_requested { Some("antigravity_native".into()) } else { start_task_route_hint(&start) },
                            goal_id: (!start.goal_id.is_empty()).then_some(start.goal_id.clone()),
                            session_binding: binding,
                            workspace_selection_version: start
                                .workspace_selection
                                .as_ref()
                                .map(|value| value.version),
                            signed_authority: None,
                        };
                        crate::ordinary_chat_turn_queue::accept(&self.journal, coordinator, &turn)
                            .await
                    }
                    .await;
                    let payload=serde_json::to_vec(&serde_json::json!({
                        "request_id":request_id,"conversation_id":start.conversation_id,"task_id":start.task_id,
                        "client_message_id":start.client_message_id,
                        "accepted":result.is_ok(),"state":result.as_ref().ok(),"error_code":result.as_ref().err()
                    })).map_err(|error|FrameError::Io(error.to_string()))?;
                    self.write_response(writer, "conversation.turn_queue.result", payload)
                        .await?;
                    return Ok(());
                }
                if native_requested {
                    return Err(FrameError::Io("native FIFO unavailable".into()).into());
                }
                let mut should_dispatch = true;
                let mut conversation_context = None;
                if has_conversation {
                    let workspace_id = if hive_conversation {
                        // Системный чат Улья общий для всех проектов и worktree:
                        // его метаданные не привязываются к конкретному workspace_path.
                        crate::task_memory::project_scope_id("")
                    } else {
                        crate::task_memory::project_scope_id(&start.workspace_path)
                    };
                    let accepted = self
                        .journal
                        .accept_conversation_message(
                            &start.conversation_id,
                            &workspace_id,
                            &start.task_id,
                            &start.client_message_id,
                            &start.prompt,
                        )
                        .await;
                    let (acceptance, sequence) = match accepted {
                            Ok(value) => value,
                            Err(StorageError::ConversationEventLog(
                                evohime_local_storage::domains::audit::ConversationStoreError::IdempotencyConflict,
                            )) => {
                                self.write_conversation_event_log_response(
                                    writer,
                                    conversation_event_log_error(
                                        "accept",
                                        &start.conversation_id,
                                        "idempotency_conflict",
                                    ),
                                )
                                .await?;
                                return Ok(());
                            }
                            Err(error) => {
                                self.write_conversation_event_log_response(
                                    writer,
                                    conversation_event_log_error(
                                        "accept",
                                        &start.conversation_id,
                                        &conversation_accept_error_code(&error),
                                    ),
                                )
                                .await?;
                                return Ok(());
                            }
                        };
                    conversation_context = Some(crate::ConversationTaskContext {
                        conversation_id: start.conversation_id.clone(),
                        before_sequence: acceptance.event.sequence,
                    });
                    if let Some(coordinator) = &self.coordinator {
                        coordinator.notify_journalled(sequence.max(0) as u64);
                    }
                    should_dispatch = self
                        .journal
                        .claim_conversation_dispatch(
                            &start.conversation_id,
                            &start.client_message_id,
                        )
                        .await
                        .unwrap_or(false);
                    if !should_dispatch && acceptance.dispatch_state == "dispatching" {
                        self.write_conversation_event_log_response(
                            writer,
                            conversation_event_log_error(
                                "accept",
                                &start.conversation_id,
                                "dispatch_unknown",
                            ),
                        )
                        .await?;
                        return Ok(());
                    }
                }
                if should_dispatch {
                    let mut session_binding = build_session_binding_from_start_task(&start);
                    if let Some(receipt) = pinned_workspace {
                        // Persist the immutable receipt only for the accepted
                        // task claim; no model-supplied task id enters here.
                        let bytes = serde_json::to_vec(&receipt)
                            .map_err(|error| FrameError::Io(error.to_string()))?;
                        let database = self.journal.database().lock().await;
                        let pinned = evohime_local_storage::workspace_sets_store::bind_run(
                            database.connection(),
                            &start.task_id,
                            receipt.set_id(),
                            start
                                .workspace_selection
                                .as_ref()
                                .map_or(0, |value| value.version),
                            &bytes,
                            crate::task_memory::now_millis() as i64,
                        )
                        .is_ok();
                        drop(database);
                        if !pinned {
                            self.journal
                                .finish_conversation_dispatch(
                                    &start.conversation_id,
                                    &start.client_message_id,
                                    false,
                                )
                                .await
                                .map_err(|error| FrameError::Io(error.to_string()))?;
                            self.write_conversation_event_log_response(
                                writer,
                                conversation_event_log_error(
                                    "accept",
                                    &start.conversation_id,
                                    "invalid_workspace_binding",
                                ),
                            )
                            .await?;
                            return Ok(());
                        }
                        session_binding
                            .get_or_insert_with(Default::default)
                            .pinned_workspace = Some(receipt);
                    }
                    let preferred_route_hint = if trusted_hive_shell && hive_conversation {
                        if start.preferred_route_hint.trim() == "hive_fallback" {
                            Some("hive_fallback".into())
                        } else {
                            Some("hive".into())
                        }
                    } else {
                        start_task_route_hint(&start)
                    };
                    if let Some(coordinator) = &self.coordinator {
                        let command = CoreCommand::StartTask {
                            task_id: start.task_id,
                            prompt: start.prompt,
                            workspace_root: (!start.workspace_path.is_empty())
                                .then(|| std::path::PathBuf::from(start.workspace_path)),
                            hive_project_root: (!start.hive_project_root.is_empty())
                                .then(|| std::path::PathBuf::from(start.hive_project_root.clone())),
                            hive_project_id: (!start.hive_project_id.is_empty())
                                .then_some(start.hive_project_id),
                            preferred_route_hint,
                            conversation: conversation_context,
                            goal_id: (!start.goal_id.is_empty()).then_some(start.goal_id),
                            session_binding,
                        };
                        let command = if trusted_hive_daemon && hive_conversation {
                            CoreCommand::StartHiveOwnedTask(Box::new(command))
                        } else {
                            command
                        };
                        let dispatched = coordinator.dispatch(command).await;
                        if has_conversation {
                            self.journal
                                .finish_conversation_dispatch(
                                    &start.conversation_id,
                                    &start.client_message_id,
                                    dispatched.is_ok(),
                                )
                                .await
                                .map_err(|error| FrameError::Io(error.to_string()))?;
                        }
                        dispatched.map_err(|error| FrameError::Io(error.to_string()))?;
                    } else if has_conversation {
                        self.journal
                            .finish_conversation_dispatch(
                                &start.conversation_id,
                                &start.client_message_id,
                                false,
                            )
                            .await
                            .map_err(|error| FrameError::Io(error.to_string()))?;
                    }
                }
            }
            Some(generated::command_envelope::Command::GetTaskCheckpoint(request)) => {
                let projection = self.dispatch_get_task_checkpoint(request).await;
                self.write_task_checkpoint_projection(writer, projection)
                    .await?;
            }
            Some(generated::command_envelope::Command::ResolveTaskCheckpoint(request)) => {
                let result = self.dispatch_resolve_task_checkpoint(request).await?;
                self.write_task_checkpoint_action_result(writer, result)
                    .await?;
            }
            Some(generated::command_envelope::Command::ListSkills(request)) => {
                self.dispatch_list_skills(request, writer).await?;
            }
            Some(generated::command_envelope::Command::LoadSkill(request)) => {
                self.dispatch_load_skill(request, writer).await?;
            }
            Some(generated::command_envelope::Command::LoadSkillReference(request)) => {
                self.dispatch_load_skill_reference(request, writer).await?;
            }
            Some(generated::command_envelope::Command::CreateGoal(request)) => {
                let result = self.dispatch_create_goal(request, &command_hash).await;
                self.write_goal_action_result(writer, result).await?;
            }
            Some(generated::command_envelope::Command::GetGoal(request)) => {
                let projection = self.dispatch_get_goal(request).await;
                self.write_goal_projection(writer, projection).await?;
            }
            Some(generated::command_envelope::Command::ListGoals(request)) => {
                let projection = self.dispatch_list_goals(request).await;
                self.write_goal_list_projection(writer, projection).await?;
            }
            Some(generated::command_envelope::Command::PauseGoal(request)) => {
                let result = self
                    .dispatch_goal_transition(
                        request,
                        crate::goal::GoalStatus::Paused,
                        &command_hash,
                    )
                    .await;
                self.write_goal_action_result(writer, result).await?;
            }
            Some(generated::command_envelope::Command::ResumeGoal(request)) => {
                let result = self
                    .dispatch_goal_transition(
                        request,
                        crate::goal::GoalStatus::Active,
                        &command_hash,
                    )
                    .await;
                self.write_goal_action_result(writer, result).await?;
            }
            Some(generated::command_envelope::Command::CancelGoal(request)) => {
                let result = self
                    .dispatch_goal_transition(
                        request,
                        crate::goal::GoalStatus::Cancelled,
                        &command_hash,
                    )
                    .await;
                self.write_goal_action_result(writer, result).await?;
            }
            Some(generated::command_envelope::Command::UpdateGoal(request)) => {
                let result = self.dispatch_update_goal(request, &command_hash).await;
                self.write_goal_action_result(writer, result).await?;
            }
            Some(generated::command_envelope::Command::VerifyGoalCriterion(request)) => {
                let result = self
                    .dispatch_verify_goal_criterion(request, &command_hash)
                    .await;
                self.write_goal_action_result(writer, result).await?;
            }
            Some(generated::command_envelope::Command::LinkGoalReference(request)) => {
                let result = self
                    .dispatch_link_goal_reference(request, &command_hash)
                    .await;
                self.write_goal_action_result(writer, result).await?;
            }
            Some(generated::command_envelope::Command::SaveContinuationPolicy(request)) => {
                let result = self
                    .dispatch_save_continuation_policy(
                        request,
                        &client_id,
                        &request_id,
                        &command_hash,
                    )
                    .await;
                self.write_response(
                    writer,
                    "continuation.policy",
                    result.unwrap_or_else(error_response_payload),
                )
                .await?;
            }
            Some(generated::command_envelope::Command::StartContinuationRun(request)) => {
                let result = self.dispatch_start_continuation(request).await;
                let payload = result.unwrap_or_else(error_response_payload);
                if serde_json::from_slice::<serde_json::Value>(&payload)
                    .ok()
                    .and_then(|v| v.get("run_id").cloned())
                    .is_some()
                {
                    self.write_continuation_projection(writer, payload).await?;
                } else {
                    self.write_response(writer, "continuation.run", payload)
                        .await?;
                }
            }
            Some(generated::command_envelope::Command::GetContinuationRun(request)) => {
                let result = self.dispatch_get_continuation(request).await;
                let payload = result.unwrap_or_else(error_response_payload);
                if serde_json::from_slice::<serde_json::Value>(&payload)
                    .ok()
                    .and_then(|v| v.get("run_id").cloned())
                    .is_some()
                {
                    self.write_continuation_projection(writer, payload).await?;
                } else {
                    self.write_response(writer, "continuation.run", payload)
                        .await?;
                }
            }
            Some(generated::command_envelope::Command::StopContinuation(request)) => {
                let result = self.dispatch_stop_continuation(request).await;
                let payload = result.unwrap_or_else(error_response_payload);
                if serde_json::from_slice::<serde_json::Value>(&payload)
                    .ok()
                    .and_then(|v| v.get("run_id").cloned())
                    .is_some()
                {
                    self.write_continuation_action(writer, payload).await?;
                } else {
                    self.write_response(writer, "continuation.action", payload)
                        .await?;
                }
            }
            Some(generated::command_envelope::Command::ListRetainedChildren(request)) => {
                let (reply, response) = oneshot::channel();
                let parent_id = client_id.clone();
                let coordinator = self
                    .coordinator
                    .as_ref()
                    .ok_or_else(|| FrameError::Io("coordinator_unavailable".into()))?;
                coordinator
                    .dispatch(CoreCommand::ListRetainedChildren {
                        parent_id,
                        now_ms: crate::task_memory::now_millis(),
                        limit: request.limit,
                        reply,
                    })
                    .await
                    .map_err(|e| FrameError::Io(e.to_string()))?;
                let payload = response
                    .await
                    .map_err(|e| FrameError::Io(e.to_string()))?
                    .map_err(FrameError::Io)?;
                self.write_response(writer, "retained_child.list", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::HiveState(_)) => {
                // The daemon itself reads Core state through this command; an
                // answer that proxies back into the daemon would re-enter its
                // single serialized IPC session forever, so the daemon always
                // receives the journal-built snapshot directly.
                let serve_without_proxy =
                    authenticated_client.is_some_and(|identity| identity.is_hive_daemon());
                let snapshot = self
                    .hive_state_snapshot_with_options(serve_without_proxy)
                    .await;
                let (event, payload) = match snapshot {
                    Ok(state) => ("hive_state.snapshot", serde_json::to_vec(&state)?),
                    Err(error) => ("hive_state.unavailable", error_response_payload(error)),
                };
                self.write_response(writer, event, payload).await?;
            }
            Some(generated::command_envelope::Command::HiveObservationStatus(_)) => {
                let payload = self.hive_observation_status_payload().await?;
                self.write_response(writer, "hive.observation_status", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::SetHiveSetting(request))
                if request.key == "project_specialists" =>
            {
                let owner_shell = authenticated_client.is_some_and(|identity| {
                    identity.client_role == "shell" && identity.owner_shell_verified
                });
                let gateway = if owner_shell {
                    self.gateway_config_snapshot()
                } else {
                    None
                };
                let projection = crate::hive_project_specialists::handle(
                    &self.journal,
                    gateway.as_ref(),
                    &request.value,
                    &request_id,
                    owner_shell,
                )
                .await;
                self.write_response(
                    writer,
                    "hive.project_specialists.result",
                    serde_json::to_vec(&projection)?,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::SetHiveSetting(request))
                if request.key == "project_instruction" =>
            {
                let authenticated_shell =
                    authenticated_client.is_some_and(|identity| identity.client_role == "shell");
                let projection = crate::hive_project_instruction::handle(
                    &self.journal,
                    &request.value,
                    &request_id,
                    authenticated_shell,
                )
                .await;
                self.write_response(
                    writer,
                    "hive.project_instruction.result",
                    serde_json::to_vec(&projection)?,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::SetHiveSetting(request)) => {
                let client_role = authenticated_client
                    .map(|identity| identity.client_role.clone())
                    .unwrap_or_else(|| "unknown".to_owned());
                let payload = self
                    .set_hive_setting(&request.key, &request.value, &client_role)
                    .await
                    .unwrap_or_else(error_response_payload);
                self.write_response(writer, "hive_settings.saved", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::SubmitHiveAudit(request)) => {
                let payload = if !hive_audit_source_allowed(
                    authenticated_client,
                    &request.task_id,
                    &request.event_type,
                    &request.payload,
                ) {
                    serde_json::to_vec(&serde_json::json!({
                        "accepted": false,
                        "error_code": "hive_audit_source_not_authorized",
                    }))?
                } else {
                    self.submit_hive_audit(&request.task_id, &request.event_type, &request.payload)
                        .await
                        .unwrap_or_else(error_response_payload)
                };
                self.write_response(writer, "hive_audit.submitted", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::PruneHiveSignalRecords(request)) => {
                let payload = self
                    .prune_hive_signal_records(&request.event_types, request.keep_limit as usize)
                    .await
                    .unwrap_or_else(error_response_payload);
                self.write_response(writer, "hive_signals.pruned", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::GetHiveModelUsage(request)) => {
                let payload = self
                    .get_hive_model_usage(&request)
                    .await
                    .unwrap_or_else(error_response_payload);
                self.write_response(writer, "hive_model_usage.snapshot", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::ManageWorktreeLease(request)) => {
                let payload = if is_trusted_hive_daemon(authenticated_client) {
                    self.manage_worktree_lease(&request)
                        .await
                        .unwrap_or_else(error_response_payload)
                } else {
                    error_response_payload("permission_denied".to_owned())
                };
                self.write_response(writer, "hive_worktree.managed", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::FilterHiveRootTasks(request)) => {
                let payload = self
                    .filter_hive_root_tasks(request.roots)
                    .await
                    .unwrap_or_else(error_response_payload);
                self.write_response(writer, "hive_root_tasks.filtered", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::HiveProjectLifecycle(request)) => {
                let payload = self
                    .hive_project_lifecycle(&request)
                    .await
                    .unwrap_or_else(error_response_payload);
                self.write_response(writer, "hive_project.lifecycle", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::HiveProjectDetail(request)) => {
                let payload = self
                    .hive_project_detail(&request)
                    .await
                    .unwrap_or_else(error_response_payload);
                self.write_response(writer, "hive_project.detail", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::ReplayHiveProjectionEvents(request)) => {
                let payload = self
                    .replay_hive_projection_events(&request)
                    .await
                    .unwrap_or_else(error_response_payload);
                self.write_response(writer, "hive_projection_events.snapshot", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::GetRetainedChild(request)) => {
                let (reply, response) = oneshot::channel();
                let coordinator = self
                    .coordinator
                    .as_ref()
                    .ok_or_else(|| FrameError::Io("coordinator_unavailable".into()))?;
                coordinator
                    .dispatch(CoreCommand::GetRetainedChild {
                        parent_id: client_id.clone(),
                        child_id: request.child_id,
                        now_ms: crate::task_memory::now_millis(),
                        reply,
                    })
                    .await
                    .map_err(|e| FrameError::Io(e.to_string()))?;
                let payload = response
                    .await
                    .map_err(|e| FrameError::Io(e.to_string()))?
                    .map_err(FrameError::Io)?;
                self.write_response(writer, "retained_child", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::RetainChild(request)) => {
                let (reply, response) = oneshot::channel();
                let now_ms = crate::task_memory::now_millis();
                let child = crate::retained_child::RetainedChildV1 {
                    version: 1,
                    child_id: request.child_id,
                    parent_id: client_id.clone(),
                    family_root_id: if request.family_root_id.is_empty() {
                        client_id.clone()
                    } else {
                        request.family_root_id
                    },
                    role: request.role,
                    stable_name: (!request.stable_name.is_empty()).then_some(request.stable_name),
                    lifecycle: crate::retained_child::RetainedLifecycle::Active,
                    revision: request.revision,
                    active_session_id: None,
                    grant_snapshot_hash: request.grant_snapshot_hash,
                    context_scope_hash: request.context_scope_hash,
                    workspace_state_ref: (!request.workspace_state_ref.is_empty())
                        .then_some(request.workspace_state_ref),
                    last_report_ref: (!request.last_report_ref.is_empty())
                        .then_some(request.last_report_ref),
                    retained_until_ms: if request.retained_until_ms == 0 {
                        now_ms.saturating_add(crate::retained_child::DEFAULT_TTL_MS)
                    } else {
                        request.retained_until_ms
                    },
                    created_at_ms: if request.created_at_ms == 0 {
                        now_ms
                    } else {
                        request.created_at_ms
                    },
                    last_active_at_ms: if request.last_active_at_ms == 0 {
                        now_ms
                    } else {
                        request.last_active_at_ms
                    },
                    registry_version: request.expected_registry_version.saturating_add(1),
                };
                let coordinator = self
                    .coordinator
                    .as_ref()
                    .ok_or_else(|| FrameError::Io("coordinator_unavailable".into()))?;
                coordinator
                    .dispatch(CoreCommand::RetainChild {
                        child,
                        now_ms,
                        reply,
                    })
                    .await
                    .map_err(|e| FrameError::Io(e.to_string()))?;
                let payload = response
                    .await
                    .map_err(|e| FrameError::Io(e.to_string()))?
                    .map_err(FrameError::Io)?;
                self.write_response(writer, "retained_child.retained", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::SendChildFollowUp(request)) => {
                let (reply, response) = oneshot::channel();
                let mode = match request.mode.as_str() {
                    "auto" => crate::retained_child::FollowUpMode::Auto,
                    "follow_up" | "" => crate::retained_child::FollowUpMode::FollowUp,
                    "steer" => crate::retained_child::FollowUpMode::Steer,
                    _ => {
                        self.write_response(
                            writer,
                            "retained_child.follow_up",
                            b"{\"error_code\":\"invalid_scope\"}".to_vec(),
                        )
                        .await?;
                        return Ok(());
                    }
                };
                let follow = crate::retained_child::ChildFollowUpRequestV1 {
                    version: 1,
                    idempotency_key: request.idempotency_key,
                    parent_id: client_id.clone(),
                    child_id: request.child_id,
                    family_root_id: client_id.clone(),
                    parent_sequence: 0,
                    expected_child_revision: request.expected_child_revision,
                    instruction: request.instruction,
                    context_refs: request.context_refs,
                    requested_grants: request.requested_grants,
                    budget_json: request.budget_json,
                    mode,
                    correlation_id: request.correlation_id,
                };
                let coordinator = self
                    .coordinator
                    .as_ref()
                    .ok_or_else(|| FrameError::Io("coordinator_unavailable".into()))?;
                coordinator
                    .dispatch(CoreCommand::SendChildFollowUp {
                        request: follow,
                        now_ms: crate::task_memory::now_millis(),
                        busy: false,
                        reply,
                    })
                    .await
                    .map_err(|e| FrameError::Io(e.to_string()))?;
                let payload = response
                    .await
                    .map_err(|e| FrameError::Io(e.to_string()))?
                    .map_err(FrameError::Io)?;
                self.write_response(writer, "retained_child.follow_up", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::DeleteRetainedChild(request)) => {
                let (reply, response) = oneshot::channel();
                let coordinator = self
                    .coordinator
                    .as_ref()
                    .ok_or_else(|| FrameError::Io("coordinator_unavailable".into()))?;
                coordinator
                    .dispatch(CoreCommand::DeleteRetainedChild {
                        parent_id: client_id.clone(),
                        child_id: request.child_id,
                        expected_registry_version: request.expected_registry_version,
                        reply,
                    })
                    .await
                    .map_err(|e| FrameError::Io(e.to_string()))?;
                let payload = response
                    .await
                    .map_err(|e| FrameError::Io(e.to_string()))?
                    .map_err(FrameError::Io)?;
                self.write_response(writer, "retained_child.delete", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::CreateAnalysisKernel(request)) => {
                let projection = self.dispatch_create_analysis_kernel(request).await;
                write_analysis_kernel_projection(
                    writer,
                    projection,
                    &self.core_instance_id,
                    self.session_epoch,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::GetAnalysisKernel(request)) => {
                let projection = self.dispatch_get_analysis_kernel(request).await;
                write_analysis_kernel_projection(
                    writer,
                    projection,
                    &self.core_instance_id,
                    self.session_epoch,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::ListAnalysisKernels(request)) => {
                let payload = self.dispatch_list_analysis_kernels(request).await;
                self.write_response(writer, "analysis_kernel.list", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::ExecuteAnalysisKernel(request)) => {
                let result = self.dispatch_execute_analysis_kernel(request).await;
                write_analysis_kernel_result(
                    writer,
                    result,
                    &self.core_instance_id,
                    self.session_epoch,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::ResetAnalysisKernel(request)) => {
                let result = self.dispatch_reset_analysis_kernel(request).await;
                write_analysis_kernel_result(
                    writer,
                    result,
                    &self.core_instance_id,
                    self.session_epoch,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::ListRefinementCandidates(request)) => {
                let projection = self.dispatch_list_refinement_candidates(request).await;
                write_refinement_list_projection(
                    writer,
                    projection,
                    &self.core_instance_id,
                    self.session_epoch,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::GetRefinementCandidate(request)) => {
                let projection = self.dispatch_get_refinement_candidate(request).await;
                write_refinement_projection(
                    writer,
                    projection,
                    &self.core_instance_id,
                    self.session_epoch,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::RefinementAction(request)) => {
                let result = self.dispatch_refinement_action(request).await;
                write_refinement_action_result(
                    writer,
                    result,
                    &self.core_instance_id,
                    self.session_epoch,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::PreviewWorkflowPackage(request)) => {
                let result = crate::workflow_package::preview_from_json(
                    &request.graph_json,
                    request.name,
                    request.description,
                    request.portable_argument_keys,
                    &request.credential_slots_json,
                    request.created_at,
                )
                .map(|preview| {
                    serde_json::json!({
                        "status": "previewed",
                        "package_hash": preview.package_hash,
                        "stripped_fields": preview.stripped_fields,
                        "package": preview.package,
                    })
                })
                .map_err(
                    |error| serde_json::json!({"status":"rejected","error_code":error.to_string()}),
                );
                let payload = match result {
                    Ok(value) | Err(value) => serde_json::to_vec(&value)?,
                };
                self.write_package_response(writer, "preview", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::ExportWorkflowPackage(request)) => {
                let result = crate::workflow_package::preview_from_json(
                        &request.graph_json,
                        request.name,
                        request.description,
                        request.portable_argument_keys,
                        &request.credential_slots_json,
                        request.created_at,
                    )
                    .and_then(|preview| {
                        crate::workflow_package::write_package(
                            std::path::Path::new(&request.destination_path),
                            &preview.package,
                        )?;
                        Ok(serde_json::json!({"status":"exported","package_hash":preview.package_hash,"stripped_fields":preview.stripped_fields}))
                    })
                    .map_err(|error: crate::workflow_package::WorkflowPackageError| serde_json::json!({"status":"rejected","error_code":error.to_string()}));
                let payload = match result {
                    Ok(value) | Err(value) => serde_json::to_vec(&value)?,
                };
                self.write_package_response(writer, "export", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::CommitWorkflowPackage(request)) => {
                let result = async {
                        let package = crate::workflow_package::parse_bounded(&request.package_json)?;
                        let database = self.journal.database().lock().await;
                        crate::workflow_package::commit_import(
                            &database,
                            std::path::Path::new(&request.source_path),
                            &package,
                            &request.idempotency_key,
                            now_ms(),
                        )
                    }
                    .await
                    .map(|record| serde_json::json!({"status":"committed","import_id":record.import_id,"local_workflow_id":record.local_workflow_id,"package_hash":record.package_hash}))
                    .map_err(|error: crate::workflow_package::WorkflowPackageError| serde_json::json!({"status":"rejected","error_code":error.to_string()}));
                let payload = match result {
                    Ok(value) | Err(value) => serde_json::to_vec(&value)?,
                };
                self.write_package_response(writer, "commit", payload)
                    .await?;
            }
            Some(generated::command_envelope::Command::RebindWorkflowPackage(request)) => {
                let result = async {
                    let package = crate::workflow_package::parse_bounded(&request.package_json)?;
                    let database = self.journal.database().lock().await;
                    crate::workflow_package::persist_rebind(
                        &database,
                        &package,
                        &request.slot_id,
                        &request.local_credential_reference,
                        now_ms(),
                    )
                }
                .await;
                let payload = match result {
                    Ok(value) => serde_json::to_vec(
                        &serde_json::json!({"status":"rebound","binding":value}),
                    )?,
                    Err(error) => serde_json::to_vec(
                        &serde_json::json!({"status":"rejected","error_code":error.to_string()}),
                    )?,
                };
                self.write_package_response(writer, "rebind", payload)
                    .await?;
            }

            _ => unreachable!("command routed to the wrong domain"),
        }
        Ok(())
    }
}

fn build_session_binding_from_start_task(
    start: &generated::StartTask,
) -> Option<crate::SessionBinding> {
    let provider = (!start.provider.trim().is_empty()).then(|| start.provider.trim().to_owned());
    let profile_id =
        (!start.profile_id.trim().is_empty()).then(|| start.profile_id.trim().to_owned());
    let model = (!start.model.trim().is_empty()).then(|| start.model.trim().to_owned());
    let permission_mode = match start.permission_mode.trim() {
        "full" => Some(PermissionMode::Allow),
        "read_only" => Some(PermissionMode::Deny),
        "ask" => Some(PermissionMode::Ask),
        _ => None,
    };
    let isolation_mode = match start.isolation_mode.trim() {
        "isolated_worktree" => crate::IsolationMode::IsolatedWorktree,
        _ => crate::IsolationMode::SharedWorkspace,
    };
    let reasoning_effort =
        evohime_model_gateway::ReasoningEffort::from_str_opt(&start.reasoning_effort);
    if provider.is_none()
        && profile_id.is_none()
        && model.is_none()
        && permission_mode.is_none()
        && isolation_mode == crate::IsolationMode::SharedWorkspace
        && reasoning_effort.is_none()
    {
        return None;
    }
    Some(crate::SessionBinding {
        provider,
        profile_id,
        model,
        permission_mode,
        isolation_mode,
        reasoning_effort,
        pinned_workspace: None,
    })
}

#[cfg(test)]
mod start_task_route_tests {
    use super::start_task_route_hint;
    use evohime_desktop_ipc::generated;

    #[test]
    fn native_antigravity_selection_is_blocked_even_without_workspace_or_conversation() {
        for name in ["antigravity-native", "Antigravity_Native", " antigravity "] {
            let provider = generated::StartTask {
                provider: name.into(),
                ..Default::default()
            };
            assert!(super::native_antigravity_requested(&provider));
            let hint = generated::StartTask {
                preferred_route_hint: name.into(),
                ..Default::default()
            };
            assert!(super::native_antigravity_requested(&hint));
        }
        assert!(!super::native_antigravity_requested(
            &generated::StartTask {
                provider: "openai_compatible".into(),
                preferred_route_hint: "cloud".into(),
                ..Default::default()
            }
        ));
    }

    #[test]
    fn only_hive_system_conversation_can_select_the_hive_route() {
        let ordinary = generated::StartTask {
            conversation_id: "ordinary-chat".into(),
            preferred_route_hint: "hive".into(),
            provider: "hive".into(),
            profile_id: "hive".into(),
            ..Default::default()
        };
        assert_eq!(start_task_route_hint(&ordinary), None);
        let ordinary_fallback = generated::StartTask {
            preferred_route_hint: "hive_fallback".into(),
            ..ordinary.clone()
        };
        assert_eq!(start_task_route_hint(&ordinary_fallback), None);

        let unbound = generated::StartTask {
            preferred_route_hint: "hive".into(),
            ..Default::default()
        };
        assert_eq!(start_task_route_hint(&unbound), None);

        let hive = generated::StartTask {
            conversation_id: "hive-system-chat".into(),
            preferred_route_hint: "cloud".into(),
            ..Default::default()
        };
        assert_eq!(start_task_route_hint(&hive).as_deref(), Some("hive"));
    }

    #[test]
    fn hive_chat_requires_the_authenticated_shell_role() {
        let client = |client_role: &str| super::super::AuthenticatedIpcClient {
            connection_generation: "test-connection".into(),
            owner_shell_verified: false,
            client_id: "electron-shell".into(),
            client_role: client_role.into(),
            client_capabilities: Vec::new(),
        };
        assert!(super::is_trusted_hive_shell(Some(&client("shell"))));
        assert!(!super::is_trusted_hive_shell(Some(&client("cli"))));
        assert!(!super::is_trusted_hive_shell(Some(&client("listener"))));
        assert!(!super::is_trusted_hive_shell(None));
    }

    #[test]
    fn daemon_lease_route_requires_authenticated_daemon_connection() {
        let daemon = super::super::AuthenticatedIpcClient {
            connection_generation: "test-connection".into(),
            owner_shell_verified: false,
            client_id: "hive-12345678-1234-1234-1234-1234567890ab".into(),
            client_role: "shell".into(),
            client_capabilities: vec!["hive-daemon".into()],
        };
        assert!(super::is_trusted_hive_daemon(Some(&daemon)));
        assert!(!super::is_trusted_hive_daemon(Some(
            &super::super::AuthenticatedIpcClient {
                connection_generation: "test-connection".into(),
                owner_shell_verified: false,
                client_id: "electron-shell".into(),
                ..daemon.clone()
            }
        )));
        assert!(!super::is_trusted_hive_daemon(Some(
            &super::super::AuthenticatedIpcClient {
                client_role: "cli".into(),
                ..daemon.clone()
            }
        )));
        assert!(!super::is_trusted_hive_daemon(Some(
            &super::super::AuthenticatedIpcClient {
                client_capabilities: Vec::new(),
                ..daemon
            }
        )));
        assert!(!super::is_trusted_hive_daemon(None));
    }
    #[test]
    fn survey_basis_and_core_scope_cannot_be_forged_by_generic_audit() {
        let daemon = super::super::AuthenticatedIpcClient {
            connection_generation: "test-connection".into(),
            owner_shell_verified: false,
            client_id: "hive-12345678-1234-1234-1234-1234567890ab".into(),
            client_role: "shell".into(),
            client_capabilities: vec!["hive-daemon".into()],
        };
        let shell = super::super::AuthenticatedIpcClient {
            connection_generation: "test-connection".into(),
            owner_shell_verified: false,
            client_id: "electron-shell".into(),
            client_capabilities: Vec::new(),
            ..daemon.clone()
        };
        let task = "eva-pulse-test";
        let basis = "hive.survey.workspace_basis";
        assert!(super::hive_audit_source_allowed(
            Some(&daemon),
            task,
            basis,
            b"{}"
        ));
        assert!(!super::hive_audit_source_allowed(
            Some(&shell),
            task,
            basis,
            b"{}"
        ));
        assert!(!super::hive_audit_source_allowed(None, task, basis, b"{}"));
        assert!(!super::hive_audit_source_allowed(
            Some(&daemon),
            "ordinary-chat",
            basis,
            b"{}"
        ));
        for event in [
            "hive.task.scope",
            "task.started",
            "task.completed",
            "task.failed",
            "task.stopped",
            "task.delivery_result",
            "task.efficiency.final",
        ] {
            assert!(!super::hive_audit_source_allowed(
                Some(&daemon),
                task,
                event,
                b"{}"
            ));
            assert!(!super::hive_audit_source_allowed(
                Some(&shell),
                task,
                event,
                b"{}"
            ));
        }
        assert!(super::hive_audit_source_allowed(
            Some(&daemon),
            task,
            "eva_pulse.signal.accepted",
            b"{}"
        ));
    }
    #[test]
    fn generic_child_audit_only_allows_authenticated_daemon_aborted_reconciliation() {
        let daemon = super::super::AuthenticatedIpcClient {
            connection_generation: "test-connection".into(),
            owner_shell_verified: false,
            client_id: "hive-12345678-1234-1234-1234-1234567890ab".into(),
            client_role: "shell".into(),
            client_capabilities: vec!["hive-daemon".into()],
        };
        let shell = super::super::AuthenticatedIpcClient {
            connection_generation: "test-connection".into(),
            owner_shell_verified: false,
            client_id: "electron-shell".into(),
            client_capabilities: Vec::new(),
            ..daemon.clone()
        };
        let aborted = br#"{"parent_task_id":"root","child_task_id":"child","state":"aborted"}"#;
        let forged = br#"{"parent_task_id":"root","child_task_id":"child","state":"accepted","receipt_source":"core.hive_delegate.v1"}"#;
        let forged_aborted = br#"{"parent_task_id":"root","child_task_id":"child","state":"aborted","receipt_source":"core.child_projection.v1"}"#;
        for client in [None, Some(&shell), Some(&daemon)] {
            assert!(!super::hive_audit_source_allowed(
                client,
                "root",
                "child.workflow",
                forged
            ));
            assert!(!super::hive_audit_source_allowed(
                client,
                "root",
                "child.workflow",
                forged_aborted
            ));
        }
        assert!(super::hive_audit_source_allowed(
            Some(&daemon),
            "root",
            "child.workflow",
            aborted
        ));
        assert!(super::hive_audit_source_allowed(
            Some(&daemon),
            "child",
            "child.workflow",
            aborted
        ));
        assert!(!super::hive_audit_source_allowed(
            Some(&daemon),
            "unrelated",
            "child.workflow",
            aborted
        ));
        assert!(!super::hive_audit_source_allowed(
            Some(&shell),
            "root",
            "child.workflow",
            aborted
        ));
    }
}
