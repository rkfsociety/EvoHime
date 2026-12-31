use super::*;

fn local_assistant_bridge_response_event(operation: &str) -> &'static str {
    match operation {
        "local_bridge.owner_write_prepare"
        | "local_bridge.owner_write_commit"
        | "local_bridge.owner_write_inspect"
        | "local_bridge.owner_write_revoke"
        | "local_bridge.owner_write_invalidate"
        | "local_bridge.owner_effect_poll"
        | "local_bridge.owner_effect_ack"
        | "local_bridge.owner_effect_inspect" => "local_assistant_owner_effect.result",
        "local_bridge.owner_task_requests"
        | "local_bridge.owner_task_ack"
        | "local_bridge.owner_queue_poll"
        | "local_bridge.owner_queue_ack"
        | "local_bridge.owner_native_hello_v2"
        | "local_bridge.owner_native_cancel_v2"
        | "local_bridge.owner_native_prepare_v2"
        | "local_bridge.owner_native_commit_v2"
        | "local_bridge.owner_queue_resume" => "local_assistant_owner_task.result",
        "local_bridge.owner_project_create_poll"
        | "local_bridge.owner_project_create_commit"
        | "local_bridge.owner_project_create_ack"
        | "local_bridge.owner_project_root_status"
        | "local_bridge.owner_project_root_approve"
        | "local_bridge.owner_project_root_revoke" => "local_assistant_owner_project_create.result",
        "local_bridge.owner_antigravity_probe" => "antigravity.metadata.result",
        "local_bridge.owner_update_poll" | "local_bridge.owner_update_ack" => {
            "local_assistant_owner_update.result"
        }
        "local_bridge.owner_ui_view_poll"
        | "local_bridge.owner_ui_view_authorize"
        | "local_bridge.owner_ui_view_ack" => "local_assistant_owner_ui_view.result",
        "local_bridge.owner_snapshot_poll"
        | "local_bridge.owner_snapshot_authorize"
        | "local_bridge.owner_snapshot_begin"
        | "local_bridge.owner_snapshot_chunk"
        | "local_bridge.owner_snapshot_finish" => "local_assistant_owner_snapshot.result",
        "local_bridge.owner_chat_lifecycle_poll"
        | "local_bridge.owner_chat_lifecycle_authorize"
        | "local_bridge.owner_chat_lifecycle_ack"
        | "local_bridge.owner_chat_lifecycle_reconcile" => {
            "local_assistant_owner_chat_lifecycle.result"
        }
        _ => "local_assistant_bridge.result",
    }
}

#[path = "ipc_bridge_local_assistant.rs"]
mod local_assistant;

pub(crate) use local_assistant::project_create_control::project_admitted as local_assistant_project_admitted;
pub(crate) fn local_assistant_selected_write_policy_receipt_matches(
    db: &LocalDatabase,
    connection: &str,
    parent_revision: u64,
    receipt: &crate::local_assistant_selected_seed::OwnerWritePolicyReceipt,
    now: i64,
) -> bool {
    local_assistant::selected_write_policy_receipt_matches(
        db,
        connection,
        parent_revision,
        receipt,
        now,
    )
}

pub(crate) fn local_assistant_effect_active_connection(
    db: &rusqlite::Connection,
    connection: &str,
    now: i64,
) -> Result<evohime_service_contract::remote_conversation_channels::ChannelConnection, &'static str>
{
    local_assistant::local_assistant_effect_active_connection(db, connection, now)
}

pub(crate) fn local_assistant_effect_require_full_mode(
    db: &rusqlite::Connection,
    record: &evohime_service_contract::remote_conversation_channels::ChannelConnection,
) -> Result<(), &'static str> {
    local_assistant::local_assistant_effect_require_full_mode(db, record)
}

/// A declared packet actor or envelope client ID is not a principal. Only
/// the authenticated local Shell connection controls handoff metadata.
fn handoff_ipc_principal(
    client: Option<&AuthenticatedIpcClient>,
) -> Option<(&'static str, String)> {
    // The local database and handshake are protected by the installation's
    // local-user boundary. The Shell client ID can rotate on restart and is
    // only provenance; it is not a durable identity or a project grant.
    client
        .filter(|client| client.client_role == "shell")
        .map(|client| {
            (
                "local-shell-controller",
                format!("ipc-shell:{}", client.client_id),
            )
        })
}

impl IpcBridge {
    pub(super) async fn dispatch_workspace_contracts<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        request_id: String,
        _client_id: String,
        _command_hash: String,
        authenticated_client: Option<&AuthenticatedIpcClient>,
        command: Option<generated::command_envelope::Command>,
    ) -> Result<(), IpcBridgeError> {
        match command {
            Some(generated::command_envelope::Command::StartPlanReview(request)) => {
                self.start_plan_review(request, writer).await?;
            }
            Some(generated::command_envelope::Command::PlanArtifactCreate(request))
            | Some(generated::command_envelope::Command::PlanArtifactRead(request))
            | Some(generated::command_envelope::Command::PlanArtifactAction(request)) => {
                let operation = if request.operation.is_empty() {
                    "read".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self.dispatch_plan_artifact(operation, request).await?;
                self.write_response(writer, "plan_artifact.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::WorkspaceStateCheckpoint(request)) => {
                let operation = if request.operation.is_empty() {
                    "compare".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_workspace_state_checkpoint(operation, request)
                    .await?;
                self.write_response(writer, "workspace_state_checkpoint.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::IncrementalChangeProtocol(request)) => {
                let operation = if request.operation.is_empty() {
                    "status".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_incremental_change_protocol(operation, request)
                    .await?;
                self.write_response(writer, "incremental_change_protocol.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::RevisionSafeWorkspaceFiles(request)) => {
                let operation = if request.operation.is_empty() {
                    "read".to_owned()
                } else {
                    request.operation.clone()
                };
                if operation == "source_preview" {
                    let verified = authenticated_client.is_some_and(|client| {
                        client.client_role == "shell" && client.owner_shell_verified
                    });
                    let project_id = request.owner_scope.clone();
                    let logical_path = request.logical_path.clone();
                    let result = if verified
                        && request.request_id == request_id
                        && request.content.is_empty()
                        && request.expected_hash.len() == 64
                        && request.expected_hash.bytes().all(|b| b.is_ascii_hexdigit())
                        && request.idempotency_key == request_id
                    {
                        self.dispatch_revision_safe_workspace_files(operation, request)
                            .await
                            .ok()
                            .and_then(|bytes| {
                                serde_json::from_slice::<serde_json::Value>(&bytes).ok()
                            })
                    } else {
                        None
                    };
                    let payload = serde_json::to_vec(&serde_json::json!({
                        "request_id":request_id,"project_id":project_id,"logical_path":logical_path,"result":result
                    })).map_err(|error| FrameError::Io(error.to_string()))?;
                    self.write_response(writer, "workspace.source_preview", payload)
                        .await?;
                    return Ok(());
                }
                let result = self
                    .dispatch_revision_safe_workspace_files(operation, request)
                    .await?;
                self.write_response(writer, "revision_safe_workspace_files.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::TaskWorktreeIsolation(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_task_worktree_isolation(operation, request)
                    .await?;
                self.write_response(writer, "task_worktree_isolation.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::TeamResourceBudget(request)) => {
                let operation = if request.operation.is_empty() {
                    "validate_policy".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_team_resource_budget(operation, request)
                    .await?;
                self.write_response(writer, "team_resource_budget.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::ComposableTerminationConditions(
                request,
            )) => {
                let operation = if request.operation.is_empty() {
                    "validate_policy".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_composable_termination_conditions(operation, request)
                    .await?;
                self.write_response(writer, "composable_termination_conditions.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::WorkspaceBootstrapManifest(request)) => {
                let operation = if request.operation.is_empty() {
                    "validate".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_workspace_bootstrap_manifest(operation, request)
                    .await?;
                self.write_response(writer, "workspace_bootstrap_manifest.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::TeamCoordinationPolicies(request)) => {
                let operation = if request.operation.is_empty() {
                    "validate_policy".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_team_coordination_policies(operation, request)
                    .await?;
                self.write_response(writer, "team_coordination_policies.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::TypedAgentHandoffContract(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                // The command's actor and client_id are declarations only.
                // No metadata handoff may be read or changed without a
                // handshake-authenticated local Shell controller.
                let result = if let Some((principal, verified_actor)) =
                    handoff_ipc_principal(authenticated_client)
                {
                    self.dispatch_typed_agent_handoff_contract(
                        operation,
                        request,
                        principal.to_owned(),
                        verified_actor,
                        request_id.clone(),
                    )
                    .await
                    .unwrap_or_else(|_| br#"{"status":"operation_rejected"}"#.to_vec())
                } else {
                    serde_json::to_vec(&serde_json::json!({"status":"unauthorized"}))?
                };
                let mut projection: serde_json::Value = serde_json::from_slice(&result)?;
                projection["request_id"] = serde_json::json!(request_id);
                self.write_response(
                    writer,
                    "typed_agent_handoff_contract.result",
                    serde_json::to_vec(&projection)?,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::SchemaDrivenAgentConfiguration(request)) => {
                let operation = if request.operation.is_empty() {
                    "get_schema".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_schema_driven_agent_configuration(operation, request)
                    .await?;
                self.write_response(writer, "schema_driven_agent_configuration.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::ExperienceReplayLibrary(request)) => {
                let operation = if request.operation.is_empty() {
                    "list".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_experience_replay_library(operation, request)
                    .await?;
                self.write_response(writer, "experience_replay_library.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::RuntimeInterventionPipeline(request)) => {
                let operation = if request.operation.is_empty() {
                    "evaluate".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_runtime_intervention_pipeline(operation, request)
                    .await?;
                self.write_response(writer, "runtime_intervention_pipeline.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::CodeDiagnosticsFeedbackLoop(request)) => {
                let operation = if request.operation.is_empty() {
                    "status".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_code_diagnostics_feedback_loop(operation, request)
                    .await?;
                self.write_response(writer, "code_diagnostics_feedback_loop.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::CodeReviewLane(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self.dispatch_code_review_lane(request).await?;
                self.write_response(writer, &format!("code_review_lane.{operation}"), result)
                    .await?;
            }
            Some(generated::command_envelope::Command::StaticAnalysisPacks(request)) => {
                let operation = if request.operation.is_empty() {
                    "inspect".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self.dispatch_static_analysis_packs(request).await?;
                self.write_response(
                    writer,
                    &format!("static_analysis_packs.{operation}"),
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::ContextLoadouts(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self.dispatch_context_loadouts(request).await?;
                self.write_response(writer, &format!("context_loadouts.{operation}"), result)
                    .await?;
            }
            Some(generated::command_envelope::Command::SkillSourceLifecycle(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self.dispatch_skill_source_lifecycle(request).await?;
                self.write_response(
                    writer,
                    &format!("skill_source_lifecycle.{operation}"),
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::KernelCapabilityFacade(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self.dispatch_kernel_capability_facade(request).await?;
                self.write_response(
                    writer,
                    &format!("kernel_capability_facade.{operation}"),
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::AuthorizedSecurityAssessment(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_authorized_security_assessment(request)
                    .await?;
                self.write_response(
                    writer,
                    &format!("authorized_security_assessment.{operation}"),
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::RuntimeServiceGraph(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self.dispatch_runtime_service_graph(request).await?;
                self.write_response(
                    writer,
                    &format!("runtime_service_graph.{operation}"),
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::AgentProgramOptimizer(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self.dispatch_agent_program_optimizer(request).await?;
                self.write_response(
                    writer,
                    &format!("agent_program_optimizer.{operation}"),
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::ProjectKnowledgeNotebook(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self.dispatch_project_knowledge_notebook(request).await?;
                self.write_response(
                    writer,
                    &format!("project_knowledge_notebook.{operation}"),
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::GitRemotePublicationProtocol(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_git_remote_publication_protocol(request)
                    .await?;
                self.write_response(
                    writer,
                    &format!("git_remote_publication_protocol.{operation}"),
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::VoiceInputDictation(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self.dispatch_voice_input_dictation(request).await?;
                self.write_response(
                    writer,
                    &format!("voice_input_dictation.{operation}"),
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::OfflineExperienceConsolidation(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_offline_experience_consolidation(request)
                    .await?;
                self.write_response(
                    writer,
                    &format!("offline_experience_consolidation.{operation}"),
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::DeterministicReviewExecutionPlan(
                request,
            )) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_deterministic_review_execution_plan(request)
                    .await?;
                self.write_response(
                    writer,
                    &format!("deterministic_review_execution_plan.{operation}"),
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::HardwareFitEvidence(request)) => {
                let operation = if request.operation.is_empty() {
                    "list".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_hardware_fit_evidence(&operation, request)
                    .await;
                self.write_response(
                    writer,
                    "hardware_fit_evidence.result",
                    serde_json::to_vec(&result)?,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::MultiReviewerEnsemble(request)) => {
                let operation = if request.operation.is_empty() {
                    "status".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self.dispatch_multi_reviewer_ensemble(request).await?;
                self.write_response(
                    writer,
                    &format!("multi_reviewer_ensemble.{operation}"),
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::LanguageIntelligence(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self.dispatch_language_intelligence(request).await?;
                self.write_response(
                    writer,
                    &format!("language_intelligence.{operation}"),
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::WorkflowOptimizationLab(request)) => {
                let operation = if request.operation.is_empty() {
                    "get_run".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_workflow_optimization_lab(operation, request)
                    .await?;
                self.write_response(writer, "workflow_optimization_lab.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::CoreTopicSubscriptionEventBus(request)) => {
                let operation = if request.operation.is_empty() {
                    "subscribe".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_core_topic_subscription_event_bus(operation, request)
                    .await?;
                self.write_response(writer, "core_topic_subscription_event_bus.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::DependencyAwareTaskGraph(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_dependency_aware_task_graph(operation, request)
                    .await?;
                self.write_response(writer, "dependency_aware_task_graph.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::DeclarativeAgentComponentRegistry(
                request,
            )) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_declarative_agent_component_registry(operation, request)
                    .await?;
                self.write_response(
                    writer,
                    "declarative_agent_component_registry.result",
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::TypedContextReferences(request)) => {
                let operation = if request.operation.is_empty() {
                    "resolve".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_typed_context_references(operation, request)
                    .await?;
                self.write_response(writer, "typed_context_references.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::SafeUiExtensionFramework(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_safe_ui_extension_framework(operation, request)
                    .await?;
                self.write_response(writer, "safe_ui_extension_framework.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::CapabilityWorkbench(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_capability_workbench(operation, request)
                    .await?;
                self.write_response(writer, "capability_workbench.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::TeamCoordinator(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self.dispatch_team_coordinator(operation, request).await?;
                self.write_response(writer, "team_coordinator.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::ProjectInstructionStack(request)) => {
                let operation = if request.operation.is_empty() {
                    "discover".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_project_instruction_stack(operation, request)
                    .await?;
                self.write_response(writer, "project_instruction_stack.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::WorkspaceSets(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                if operation == "register_shell_project" {
                    // Only Shell's explicit, native project settings Save can
                    // carry this operation. Generic renderer WorkspaceSets
                    // commands intentionally cannot submit it.
                    let projection = if handoff_ipc_principal(authenticated_client).is_some()
                        && request.schema_version == 1
                        && request.payload.len() <= 8192
                    {
                        let decoded = serde_json::from_slice::<
                            crate::typed_agent_handoff_contract::RegisterShellProject,
                        >(&request.payload)
                        .ok();
                        if let Some(decoded) = decoded {
                            match tokio::time::timeout(
                                std::time::Duration::from_millis(2_000),
                                self.journal.owner_effect_gate().lock_owned(),
                            )
                            .await
                            {
                                Ok(_owner_effect_gate) => {
                                    let database = self.journal.database().lock().await;
                                    crate::typed_agent_handoff_contract::register_shell_project(
                                        &database,
                                        &request.set_id,
                                        request.expected_version,
                                        decoded,
                                    )
                                    .ok()
                                    .and_then(|identity| {
                                        crate::owner_effect_coordinator::invalidate_project(
                                            database.connection(),
                                            &identity.project_id,
                                            "project_registration_changed",
                                            crate::task_memory::now_millis() as i64,
                                        )
                                        .ok()?;
                                        Some(identity)
                                    })
                                    .map(|identity| {
                                        serde_json::json!({
                                            "project_id": identity.project_id,
                                            "version": identity.project_version,
                                            "identity_digest": identity.identity_digest
                                        })
                                    })
                                }
                                Err(_) => None,
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    let payload = serde_json::to_vec(&serde_json::json!({
                        "request_id": request_id, "ok": projection.is_some(), "projection": projection
                    }))?;
                    self.write_response(writer, "workspace_sets.project_registered", payload)
                        .await?;
                } else if operation == "configure_project" {
                    // This operation is sent by Shell's native folder picker,
                    // never by a generic renderer or agent command.
                    let result = if handoff_ipc_principal(authenticated_client).is_some() {
                        match tokio::time::timeout(
                            std::time::Duration::from_millis(2_000),
                            self.journal.owner_effect_gate().lock_owned(),
                        )
                        .await
                        {
                            Ok(_owner_effect_gate) => {
                                let result = self
                                    .dispatch_workspace_sets(operation, request)
                                    .await
                                    .ok()
                                    .and_then(|bytes| {
                                        serde_json::from_slice::<serde_json::Value>(&bytes).ok()
                                    });
                                if let Some(project_id) = result
                                    .as_ref()
                                    .and_then(|value| value.get("project_id"))
                                    .and_then(serde_json::Value::as_str)
                                {
                                    let database = self.journal.database().lock().await;
                                    if crate::owner_effect_coordinator::invalidate_project(
                                        database.connection(),
                                        project_id,
                                        "project_configuration_changed",
                                        crate::task_memory::now_millis() as i64,
                                    )
                                    .is_err()
                                    {
                                        None
                                    } else {
                                        result
                                    }
                                } else {
                                    result
                                }
                            }
                            Err(_) => None,
                        }
                    } else {
                        None
                    };
                    let payload = serde_json::to_vec(&serde_json::json!({
                        "request_id": request_id, "ok":result.is_some(), "projection":result
                    }))?;
                    self.write_response(writer, "workspace_sets.project_configured", payload)
                        .await?;
                } else {
                    let result = self.dispatch_workspace_sets(operation, request).await?;
                    self.write_response(writer, "workspace_sets.result", result)
                        .await?;
                }
            }
            Some(generated::command_envelope::Command::KnowledgeSourceRegistry(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_knowledge_source_registry(operation, request)
                    .await?;
                self.write_response(writer, "knowledge_source_registry.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::AgentGitChangeSets(request)) => {
                let operation = if request.operation.is_empty() {
                    "get_candidate".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_agent_git_change_sets(operation, request)
                    .await?;
                self.write_response(writer, "agent_git_change_sets.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::ArchitectEditorPipeline(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_architect_editor_pipeline(operation, request)
                    .await?;
                self.write_response(writer, "architect_editor_pipeline.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::EventVisualizerRegistry(request)) => {
                let operation = if request.operation.is_empty() {
                    "list".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_event_visualizer_registry(operation, request)
                    .await?;
                self.write_response(writer, "event_visualizer_registry.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::ReasoningOperatorLibrary(request)) => {
                let operation = if request.operation.is_empty() {
                    "list".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_reasoning_operator_library(operation, request)
                    .await?;
                self.write_response(writer, "reasoning_operator_library.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::OutputGuardrailPipeline(request)) => {
                let operation = if request.operation.is_empty() {
                    "evaluate".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_output_guardrail_pipeline(operation, request)
                    .await?;
                self.write_response(writer, "output_guardrail_pipeline.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::CustomizationInventory(request)) => {
                let operation = if request.operation.is_empty() {
                    "list".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_customization_inventory(operation, request)
                    .await?;
                self.write_response(writer, "customization_inventory.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::StandingApprovalProfiles(request)) => {
                let operation = if request.operation.is_empty() {
                    "list".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_standing_approval_profiles(operation, request)
                    .await?;
                self.write_response(writer, "standing_approval_profiles.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::ApprovalPolicyProfiles(request)) => {
                let operation = if request.operation.is_empty() {
                    "list".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_approval_policy_profiles(operation, request)
                    .await?;
                self.write_response(writer, "approval_policy_profiles.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::CheckpointForking(request)) => {
                let operation = if request.operation.is_empty() {
                    "fork".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self.dispatch_checkpoint_forking(operation, request).await?;
                self.write_response(writer, "checkpoint_forking.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::PrivacyTelemetryGovernance(request)) => {
                let operation = if request.operation.is_empty() {
                    "list".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_privacy_telemetry_governance(operation, request)
                    .await?;
                self.write_response(writer, "privacy_telemetry_governance.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::ConversationBridgeAdapters(request)) => {
                let operation = if request.operation.is_empty() {
                    "list".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_conversation_bridge_adapters(operation, request)
                    .await?;
                self.write_response(writer, "conversation_bridge_adapters.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::MemoryViewsAndAdaptiveRecall(request)) => {
                let operation = if request.operation.is_empty() {
                    "inspect".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_memory_views_and_adaptive_recall(operation, request)
                    .await?;
                self.write_response(writer, "memory_views_and_adaptive_recall.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::ModelEditProtocolRegistry(request)) => {
                let operation = if request.operation.is_empty() {
                    "inspect".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_model_edit_protocol_registry(operation, request)
                    .await?;
                self.write_response(writer, "model_edit_protocol_registry.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::RemoteConversationChannels(request))
                if request.operation.starts_with("local_bridge.") =>
            {
                let event_type = local_assistant_bridge_response_event(&request.operation);
                let result = self
                    .local_assistant_bridge(&request_id, &request, authenticated_client)
                    .await;
                self.write_response(writer, event_type, result).await?;
            }
            Some(generated::command_envelope::Command::RemoteConversationChannels(request)) => {
                let operation = if request.operation.is_empty() {
                    "inspect".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_remote_conversation_channels(operation, request)
                    .await?;
                self.write_response(writer, "remote_conversation_channels.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::PromptCachePlanner(request)) => {
                let operation = if request.operation.is_empty() {
                    "inspect".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_prompt_cache_planner(operation, request)
                    .await?;
                self.write_response(writer, "prompt_cache_planner.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::DeclarativeRuntimeComponents(request)) => {
                let operation = if request.operation.is_empty() {
                    "inspect".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_declarative_runtime_components(operation, request)
                    .await?;
                self.write_response(writer, "declarative_runtime_components.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::GuidedCalibrationSessions(request)) => {
                let operation = if request.operation.is_empty() {
                    "inspect".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_guided_calibration_sessions(operation, request)
                    .await?;
                self.write_response(writer, "guided_calibration_sessions.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::ExtensionConformanceKit(request)) => {
                let operation = if request.operation.is_empty() {
                    "inspect".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_extension_conformance_kit(operation, request)
                    .await?;
                self.write_response(writer, "extension_conformance_kit.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::DurableRemoteTaskBridge(request)) => {
                let operation = if request.operation.is_empty() {
                    "status".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_durable_remote_task_bridge(operation, request)
                    .await?;
                self.write_response(writer, "durable_remote_task_bridge.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::MessageInterventionPolicies(request)) => {
                let operation = if request.operation.is_empty() {
                    "evaluate".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_message_intervention_policies(operation, request)
                    .await?;
                self.write_response(writer, "message_intervention_policies.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::BatchInvocationRuntime(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_batch_invocation_runtime(operation, request)
                    .await?;
                self.write_response(writer, "batch_invocation_runtime.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::PolicyAwareToolResultCache(request)) => {
                let operation = if request.operation.is_empty() {
                    "inspect".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_policy_aware_tool_result_cache(operation, request)
                    .await?;
                self.write_response(writer, "policy_aware_tool_result_cache.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::CodeAnchoredIntentMarkers(request)) => {
                let operation = if request.operation.is_empty() {
                    "scan".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_code_anchored_intent_markers(operation, request)
                    .await?;
                self.write_response(writer, "code_anchored_intent_markers.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::ModelPurposeRouting(request)) => {
                let operation = if request.operation.is_empty() {
                    "get".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_model_purpose_routing(operation, request)
                    .await?;
                self.write_response(writer, "model_purpose_routing.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::LocalModelRuntimeManager(request)) => {
                let operation = if request.operation.is_empty() {
                    "inspect".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_local_model_runtime_manager(operation, request)
                    .await?;
                self.write_response(writer, "local_model_runtime_manager.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::ArchitectureSnapshot(request)) => {
                let operation = if request.operation.is_empty() {
                    "current".to_owned()
                } else {
                    request.operation.clone()
                };
                let result = self
                    .dispatch_architecture_snapshot(operation, request)
                    .await?;
                self.write_response(writer, "architecture_snapshot.result", result)
                    .await?;
            }
            Some(generated::command_envelope::Command::PersistentAgentOrganizationRegistry(
                request,
            )) => {
                let operation = if request.operation.is_empty() {
                    "list".to_owned()
                } else {
                    request.operation.clone()
                };
                let agent_id = request.agent_id.clone();
                let request_id = request.request_id.clone();
                let result = self
                    .dispatch_persistent_agent_organization_registry(operation, request)
                    .await?;
                self.write_persistent_agent_organization_registry_response(
                    writer,
                    &request_id,
                    &agent_id,
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::ExecutionEnvironmentProfile(request)) => {
                let operation = if request.operation.is_empty() {
                    "list".to_owned()
                } else {
                    request.operation.clone()
                };
                let profile_id = request.profile_id.clone();
                let request_id = request.request_id.clone();
                let result = self
                    .dispatch_execution_environment_profile(operation, request)
                    .await?;
                self.write_execution_environment_profile_response(
                    writer,
                    &request_id,
                    &profile_id,
                    result,
                )
                .await?;
            }
            Some(generated::command_envelope::Command::ContextNamespace(request)) => {
                let operation = if request.operation.is_empty() {
                    "list_children".to_owned()
                } else {
                    request.operation.clone()
                };
                let request_id = request.request_id.clone();
                let result = self.dispatch_context_namespace(operation, request).await?;
                self.write_context_namespace_response(writer, &request_id, result)
                    .await?;
            }
            Some(generated::command_envelope::Command::BackgroundExecution(request)) => {
                let operation = if request.operation.is_empty() {
                    "list_runs".to_owned()
                } else {
                    request.operation.clone()
                };
                let request_id = request.request_id.clone();
                let run_id = request.run_id.clone();
                let result = self
                    .dispatch_durable_background_execution(operation.clone(), request)
                    .await?;
                self.write_durable_background_execution_response(
                    writer,
                    &request_id,
                    &run_id,
                    &operation,
                    result,
                )
                .await?;
            }

            _ => unreachable!("command routed to the wrong domain"),
        }
        Ok(())
    }

    async fn dispatch_hardware_fit_evidence(
        &self,
        operation: &str,
        request: generated::HardwareFitEvidenceCommand,
    ) -> serde_json::Value {
        use crate::hardware_fit_evidence::{projection, validate_observation, SCHEMA_VERSION};
        if request.schema_version != SCHEMA_VERSION
            || request.request_id.is_empty()
            || request.idempotency_key.is_empty()
            || request.owner_scope.is_empty()
            || request.payload.len() > 128 * 1024
        {
            return serde_json::json!({"schema_version":1,"status":"rejected","error_code":"invalid_request","raw_payload":false});
        }
        if operation != "import" && operation != "list" && operation != "get" {
            return serde_json::json!({"schema_version":1,"status":"rejected","error_code":"unsupported_operation","raw_payload":false});
        }
        if operation == "list" {
            let count = self
                .journal
                .database()
                .try_lock()
                .ok()
                .and_then(|db| {
                    evohime_local_storage::hardware_fit_evidence_store::count(db.connection()).ok()
                })
                .unwrap_or(0);
            return serde_json::json!({"schema_version":1,"status":"ok","observation_count":count,"raw_payload":false,"external_upload":false});
        }
        if operation == "get" && request.payload.is_empty() {
            if request.observation_id.is_empty() {
                return serde_json::json!({"schema_version":1,"status":"rejected","error_code":"observation_id_required","raw_payload":false});
            }
            if let Ok(db) = self.journal.database().try_lock() {
                if let Ok(Some((revision, json, _))) =
                    evohime_local_storage::hardware_fit_evidence_store::get(
                        db.connection(),
                        &request.observation_id,
                    )
                {
                    if let Ok(observation) = serde_json::from_slice::<
                        crate::hardware_fit_evidence::HardwareFitObservation,
                    >(&json)
                    {
                        return serde_json::json!({"schema_version":1,"status":"ok","revision":revision,"projection":projection(&observation).ok(),"raw_payload":false});
                    }
                }
            }
            return serde_json::json!({"schema_version":1,"status":"rejected","error_code":"observation_not_found","raw_payload":false});
        }
        let value: crate::hardware_fit_evidence::HardwareFitObservation =
            match serde_json::from_slice(&request.payload) {
                Ok(value) => value,
                Err(_) => {
                    return serde_json::json!({"schema_version":1,"status":"rejected","error_code":"invalid_payload","raw_payload":false})
                }
            };
        if let Err(error) = validate_observation(&value) {
            return serde_json::json!({"schema_version":1,"status":"rejected","error_code":error.to_string(),"raw_payload":false});
        }
        if operation == "get" && !request.observation_id.is_empty() {
            if let Ok(journal) = self.journal.database().try_lock() {
                if let Ok(Some((revision, json, _))) =
                    evohime_local_storage::hardware_fit_evidence_store::get(
                        journal.connection(),
                        &request.observation_id,
                    )
                {
                    if let Ok(observation) = serde_json::from_slice::<
                        crate::hardware_fit_evidence::HardwareFitObservation,
                    >(&json)
                    {
                        return serde_json::json!({"schema_version":1,"status":"ok","revision":revision,"projection":projection(&observation).ok(),"raw_payload":false});
                    }
                }
            }
        }
        let id = if request.observation_id.is_empty() {
            value.content_hash.clone()
        } else {
            request.observation_id
        };
        let json = serde_json::to_vec(&value).unwrap_or_default();
        let saved = self
            .journal
            .database()
            .try_lock()
            .ok()
            .and_then(|db| {
                evohime_local_storage::hardware_fit_evidence_store::put(
                    db.connection(),
                    &id,
                    request.expected_revision.max(1) as i64,
                    &value.content_hash,
                    &json,
                    &value.source_class,
                    chrono::Utc::now().timestamp_millis(),
                )
                .ok()
            })
            .unwrap_or(false);
        serde_json::json!({"schema_version":1,"status":if saved {"accepted"} else {"rejected"},"observation_id":id,"revision":request.expected_revision.max(1),"projection":projection(&value).ok(),"raw_payload":false,"external_upload":false})
    }
}

#[cfg(test)]
mod handoff_auth_tests {
    use super::*;

    #[test]
    fn only_a_handshake_authenticated_shell_has_a_handoff_principal() {
        let client = |role: &str| AuthenticatedIpcClient {
            connection_generation: "test-connection".into(),
            owner_shell_verified: false,
            client_id: "desktop".into(),
            client_role: role.into(),
            client_capabilities: Vec::new(),
        };
        assert_eq!(handoff_ipc_principal(None), None);
        assert_eq!(handoff_ipc_principal(Some(&client("listener"))), None);
        assert_eq!(handoff_ipc_principal(Some(&client("cli"))), None);
        assert_eq!(
            handoff_ipc_principal(Some(&client("shell"))),
            Some(("local-shell-controller", "ipc-shell:desktop".to_owned()))
        );
    }

    #[test]
    fn owner_write_and_effect_replies_use_private_result_channel() {
        for operation in [
            "local_bridge.owner_write_prepare",
            "local_bridge.owner_write_commit",
            "local_bridge.owner_write_inspect",
            "local_bridge.owner_write_revoke",
            "local_bridge.owner_write_invalidate",
            "local_bridge.owner_effect_poll",
            "local_bridge.owner_effect_ack",
            "local_bridge.owner_effect_inspect",
        ] {
            assert_eq!(
                local_assistant_bridge_response_event(operation),
                "local_assistant_owner_effect.result"
            );
        }
        for operation in [
            "local_bridge.owner_project_create_poll",
            "local_bridge.owner_project_create_commit",
            "local_bridge.owner_project_create_ack",
            "local_bridge.owner_project_root_status",
            "local_bridge.owner_project_root_approve",
            "local_bridge.owner_project_root_revoke",
        ] {
            assert_eq!(
                local_assistant_bridge_response_event(operation),
                "local_assistant_owner_project_create.result"
            );
        }
        for operation in [
            "local_bridge.owner_native_hello_v2",
            "local_bridge.owner_native_prepare_v2",
            "local_bridge.owner_native_commit_v2",
            "local_bridge.owner_native_cancel_v2",
        ] {
            assert_eq!(
                local_assistant_bridge_response_event(operation),
                "local_assistant_owner_task.result"
            );
        }
        assert_eq!(
            local_assistant_bridge_response_event("local_bridge.owner_queue_poll"),
            "local_assistant_owner_task.result"
        );
        assert_eq!(
            local_assistant_bridge_response_event("local_bridge.inspect"),
            "local_assistant_bridge.result"
        );
    }
}
