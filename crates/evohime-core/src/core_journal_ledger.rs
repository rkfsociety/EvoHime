use super::*;

fn serialize_payload<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, StorageError> {
    serde_json::to_vec(value).map_err(|error| StorageError::InvalidInput(error.to_string()))
}

fn diagnostic_lifecycle(event: &CoreEvent) -> Option<(&str, &'static str)> {
    match event {
        CoreEvent::TaskStarted { task_id, .. } => Some((task_id, "started")),
        CoreEvent::TaskCompleted {
            task_id,
            terminal_status,
            ..
        } => {
            let state = match terminal_status {
                None => "completed",
                Some("budget_exhausted") => "budget_exhausted",
                Some("partial") => "partial",
                Some("waiting_for_ci") => "waiting_for_ci",
                Some(_) => "unknown",
            };
            Some((task_id, state))
        }
        CoreEvent::TaskFailed { task_id, .. } => Some((task_id, "failed")),
        CoreEvent::TaskStopped { task_id } => Some((task_id, "stopped")),
        _ => None,
    }
}

impl EventJournal {
    /// Replays a bounded page of selected durable events newer than `start_ms`.
    pub async fn replay_events_since_ms(
        &self,
        start_ms: i64,
        event_types: &[&str],
        limit: usize,
    ) -> Result<Vec<EventRecord>, StorageError> {
        let lease = self.checkout_read_database().await?;
        let database = lease
            .database()
            .ok_or_else(|| StorageError::InvalidInput("journal read lease is empty".into()))?;
        database.read_events_since_ms(start_ms, event_types, limit)
    }

    /// Appends one Core event to the durable journal and returns its sequence.
    ///
    /// Writes are serialized through the journal writer so event ordering is
    /// stable across concurrent producers.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if the writer stops, serialization fails, or
    /// persistence fails.
    pub async fn record(&self, event: &CoreEvent) -> Result<i64, StorageError> {
        let task_id = match event {
            CoreEvent::ModelContext { task_id, .. }
            | CoreEvent::ModelTrace { task_id, .. }
            | CoreEvent::RoutingTrace { task_id, .. }
            | CoreEvent::PendingRoutingApproval { task_id, .. }
            | CoreEvent::TaskStarted { task_id, .. }
            | CoreEvent::AssistantDelta { task_id, .. }
            | CoreEvent::ToolStarted { task_id, .. }
            | CoreEvent::ToolOutput { task_id, .. }
            | CoreEvent::ApprovalRequired { task_id, .. }
            | CoreEvent::TaskCompleted { task_id, .. }
            | CoreEvent::TaskFailed { task_id, .. }
            | CoreEvent::TaskStopped { task_id } => task_id,
            CoreEvent::MemoryExtractionDiagnostic { task_id, .. } => task_id,
            CoreEvent::EventPersistenceFailed { .. } => "event-persistence",
            CoreEvent::ReviewProgress { review_id, .. } => review_id,
            CoreEvent::RevisionProgress { revision_id, .. } => revision_id,
            CoreEvent::StorageProgress { operation_id, .. } => operation_id,
            CoreEvent::WorkspaceIndexProgress { .. }
            | CoreEvent::WorkspaceRetrievalProgress { .. } => "workspace-rag",
            CoreEvent::ReviewHistoryCleared { marker_id } => marker_id,
            CoreEvent::ChildWorkflowProjection { task_id, .. } => task_id,
            CoreEvent::WorkflowProgress { run_id, .. } => run_id,
            CoreEvent::WorkspaceBootstrapManifest { workspace_id, .. } => workspace_id,
            CoreEvent::TeamCoordinationPolicies { team_id, .. } => team_id,
            CoreEvent::TypedAgentHandoffContract { handoff_id, .. } => handoff_id,
            CoreEvent::SchemaDrivenAgentConfiguration { scope, .. } => scope,
            CoreEvent::ExperienceReplayLibrary { scope, .. } => scope,
            CoreEvent::RuntimeInterventionPipeline { run_id, .. } => run_id,
            CoreEvent::CodeDiagnosticsFeedbackLoop {
                workspace_root_id, ..
            } => workspace_root_id,
            CoreEvent::CodeReviewLane { review_id, .. } => review_id,
            CoreEvent::MultiReviewerEnsemble { ensemble_id, .. } => ensemble_id,
            CoreEvent::LanguageIntelligence { request_id, .. } => request_id,
            CoreEvent::StaticAnalysisPacks { pack_id, .. } => pack_id,
            CoreEvent::ContextLoadouts { profile_id, .. } => profile_id,
            CoreEvent::SkillSourceLifecycle {
                installation_id, ..
            } => installation_id,
            CoreEvent::KernelCapabilityFacade { record_id, .. } => record_id,
            CoreEvent::AuthorizedSecurityAssessment { assessment_id, .. } => assessment_id,
            CoreEvent::RuntimeServiceGraph { graph_id, .. } => graph_id,
            CoreEvent::AgentProgramOptimizer { program_id, .. } => program_id,
            CoreEvent::ProjectKnowledgeNotebook { notebook_id, .. } => notebook_id,
            CoreEvent::GitRemotePublicationProtocol { protocol_id, .. } => protocol_id,
            CoreEvent::VoiceInputDictation { profile_id, .. } => profile_id,
            CoreEvent::OfflineExperienceConsolidation { cycle_id, .. } => cycle_id,
            CoreEvent::DeterministicReviewExecutionPlan { plan_id, .. } => plan_id,
            CoreEvent::WorkflowOptimizationLab { run_id, .. } => run_id,
            CoreEvent::CoreTopicSubscriptionEventBus { .. } => "core-topic-bus",
            CoreEvent::DependencyAwareTaskGraph { graph_id, .. } => graph_id,
            CoreEvent::DeclarativeAgentComponentRegistry { registry_id, .. } => registry_id,
            CoreEvent::TypedContextReferences { ref_id, .. } => ref_id,
            CoreEvent::SafeUiExtensionFramework { extension_id, .. } => extension_id,
            CoreEvent::CapabilityWorkbench { instance_id, .. } => instance_id,
            CoreEvent::TeamCoordinator { work_item_id, .. } => work_item_id,
            CoreEvent::ProjectInstructionStack { workspace_root, .. } => workspace_root,
            CoreEvent::WorkspaceSets { set_id, .. } => set_id,
            CoreEvent::KnowledgeSourceRegistryProjectRole { source_id, .. } => source_id,
            CoreEvent::DurableRemoteTaskBridge { remote_task_id, .. } => remote_task_id,
            CoreEvent::MessageInterventionPolicies { operation, .. } => operation,
            CoreEvent::BatchInvocationRuntime { batch_id, .. } => batch_id,
            CoreEvent::PolicyAwareToolResultCache { cache_key, .. } => cache_key,
            CoreEvent::CodeAnchoredIntentMarkers { operation, .. } => operation,
            CoreEvent::ModelPurposeRouting { operation, .. } => operation,
            CoreEvent::LocalModelRuntimeManager { operation, .. } => operation,
            CoreEvent::ArchitectureSnapshot { operation, .. } => operation,
            CoreEvent::AgentGitChangeSets { change_set_id, .. } => change_set_id,
            CoreEvent::ArchitectEditorModelPipeline { pipeline_id, .. } => pipeline_id,
            CoreEvent::EventVisualizerRegistry { visualizer_id, .. } => visualizer_id,
            CoreEvent::ReasoningOperatorLibrary { operator_id, .. } => operator_id,
            CoreEvent::OutputGuardrailPipeline { pipeline_id, .. } => pipeline_id,
            CoreEvent::CustomizationInventory { item_id, .. } => item_id,
            CoreEvent::StandingApprovalProfiles { profile_id, .. } => profile_id,
            CoreEvent::ApprovalPolicyProfiles { profile_id, .. } => profile_id,
            CoreEvent::CheckpointForking { fork_run_id, .. } => fork_run_id,
            CoreEvent::PrivacyTelemetryGovernance { category, .. } => category,
            CoreEvent::ConversationBridgeAdapters { bridge_id, .. } => bridge_id,
            CoreEvent::MemoryViewsAndAdaptiveRecall { view_id, .. } => view_id,
            CoreEvent::ModelEditProtocolRegistry { protocol_id, .. } => protocol_id,
            CoreEvent::RemoteConversationChannels { connection_id, .. } => connection_id,
            CoreEvent::PromptCachePlanner { plan_id, .. } => plan_id,
            CoreEvent::DeclarativeRuntimeComponents { component_id, .. } => component_id,
            CoreEvent::GuidedCalibrationSessions { session_id, .. } => session_id,
            CoreEvent::ExtensionConformanceKit { subject_id, .. } => subject_id,
            CoreEvent::PersistentAgentOrganizationRegistry { agent_id, .. } => agent_id,
            CoreEvent::ExecutionEnvironmentProfile { profile_id, .. } => profile_id,
            CoreEvent::ContextNamespace { namespace_id, .. } => namespace_id,
            CoreEvent::DurableBackgroundExecution { run_id, .. } => {
                if run_id.is_empty() {
                    "background-execution"
                } else {
                    run_id
                }
            }
        };
        let event_type = match event {
            CoreEvent::ModelContext { .. } => "model.context",
            CoreEvent::ModelTrace { .. } => "model.trace",
            CoreEvent::RoutingTrace { .. } => "routing.terminal",
            CoreEvent::PendingRoutingApproval { .. } => "routing.pending_approval",
            CoreEvent::TaskStarted { .. } => "task.started",
            CoreEvent::AssistantDelta { .. } => "agent.message.delta",
            CoreEvent::ToolStarted { .. } => "tool.started",
            CoreEvent::ToolOutput { .. } => "tool.output",
            CoreEvent::ApprovalRequired { .. } => "approval.required",
            CoreEvent::TaskCompleted { .. } => "task.completed",
            CoreEvent::TaskFailed { .. } => "task.failed",
            CoreEvent::TaskStopped { .. } => "task.stopped",
            CoreEvent::MemoryExtractionDiagnostic { .. } => "memory.extraction",
            CoreEvent::EventPersistenceFailed { .. } => "event.persistence_failed",
            CoreEvent::ReviewProgress { .. } => "review.progress",
            CoreEvent::RevisionProgress { .. } => "revision.progress",
            CoreEvent::StorageProgress { .. } => "storage.progress",
            CoreEvent::WorkspaceIndexProgress { .. } => "workspace.index_progress",
            CoreEvent::WorkspaceRetrievalProgress { .. } => "workspace.retrieval_progress",
            CoreEvent::ReviewHistoryCleared { .. } => "review.history_cleared",
            CoreEvent::ChildWorkflowProjection { .. } => "child.workflow",
            CoreEvent::WorkflowProgress { .. } => "workflow.progress",
            CoreEvent::WorkspaceBootstrapManifest { .. } => "workspace_bootstrap_manifest.result",
            CoreEvent::TeamCoordinationPolicies { .. } => "team_coordination_policies.result",
            CoreEvent::TypedAgentHandoffContract { .. } => "typed_agent_handoff_contract.result",
            CoreEvent::SchemaDrivenAgentConfiguration { .. } => {
                "schema_driven_agent_configuration.result"
            }
            CoreEvent::ExperienceReplayLibrary { .. } => "experience_replay_library.result",
            CoreEvent::RuntimeInterventionPipeline { .. } => "runtime_intervention_pipeline.result",
            CoreEvent::CodeDiagnosticsFeedbackLoop { .. } => {
                "code_diagnostics_feedback_loop.result"
            }
            CoreEvent::CodeReviewLane { .. } => "code_review_lane.result",
            CoreEvent::MultiReviewerEnsemble { .. } => "multi_reviewer_ensemble.result",
            CoreEvent::LanguageIntelligence { .. } => "language_intelligence.result",
            CoreEvent::StaticAnalysisPacks { .. } => "static_analysis_packs.result",
            CoreEvent::ContextLoadouts { .. } => "context_loadouts.result",
            CoreEvent::SkillSourceLifecycle { .. } => "skill_source_lifecycle.result",
            CoreEvent::KernelCapabilityFacade { .. } => "kernel_capability_facade.result",
            CoreEvent::AuthorizedSecurityAssessment { .. } => {
                "authorized_security_assessment.result"
            }
            CoreEvent::RuntimeServiceGraph { .. } => "runtime_service_graph.result",
            CoreEvent::AgentProgramOptimizer { .. } => "agent_program_optimizer.result",
            CoreEvent::ProjectKnowledgeNotebook { .. } => "project_knowledge_notebook.result",
            CoreEvent::GitRemotePublicationProtocol { .. } => {
                "git_remote_publication_protocol.result"
            }
            CoreEvent::VoiceInputDictation { .. } => "voice_input_dictation.result",
            CoreEvent::OfflineExperienceConsolidation { .. } => {
                "offline_experience_consolidation.result"
            }
            CoreEvent::DeterministicReviewExecutionPlan { .. } => {
                "deterministic_review_execution_plan.result"
            }
            CoreEvent::WorkflowOptimizationLab { .. } => "workflow_optimization_lab.result",
            CoreEvent::CoreTopicSubscriptionEventBus { .. } => {
                "core_topic_subscription_event_bus.result"
            }
            CoreEvent::DependencyAwareTaskGraph { .. } => "dependency_aware_task_graph.result",
            CoreEvent::DeclarativeAgentComponentRegistry { .. } => {
                "declarative_agent_component_registry.result"
            }
            CoreEvent::TypedContextReferences { .. } => "typed_context_references.result",
            CoreEvent::SafeUiExtensionFramework { .. } => "safe_ui_extension_framework.result",
            CoreEvent::CapabilityWorkbench { .. } => "capability_workbench.result",
            CoreEvent::TeamCoordinator { .. } => "team_coordinator.result",
            CoreEvent::ProjectInstructionStack { .. } => "project_instruction_stack.result",
            CoreEvent::WorkspaceSets { .. } => "workspace_sets.result",
            CoreEvent::KnowledgeSourceRegistryProjectRole { .. } => {
                "knowledge_source_registry.result"
            }
            CoreEvent::DurableRemoteTaskBridge { .. } => "durable_remote_task_bridge.result",
            CoreEvent::MessageInterventionPolicies { .. } => "message_intervention_policies.result",
            CoreEvent::BatchInvocationRuntime { .. } => "batch_invocation_runtime.result",
            CoreEvent::PolicyAwareToolResultCache { .. } => "policy_aware_tool_result_cache.result",
            CoreEvent::CodeAnchoredIntentMarkers { .. } => "code_anchored_intent_markers.result",
            CoreEvent::ModelPurposeRouting { .. } => "model_purpose_routing.result",
            CoreEvent::LocalModelRuntimeManager { .. } => "local_model_runtime_manager.result",
            CoreEvent::ArchitectureSnapshot { .. } => "architecture_snapshot.result",
            CoreEvent::AgentGitChangeSets { .. } => "agent_git_change_sets.result",
            CoreEvent::ArchitectEditorModelPipeline { .. } => "architect_editor_pipeline.result",
            CoreEvent::EventVisualizerRegistry { .. } => "event_visualizer_registry.result",
            CoreEvent::ReasoningOperatorLibrary { .. } => "reasoning_operator_library.result",
            CoreEvent::OutputGuardrailPipeline { .. } => "output_guardrail_pipeline.result",
            CoreEvent::CustomizationInventory { .. } => "customization_inventory.result",
            CoreEvent::StandingApprovalProfiles { .. } => "standing_approval_profiles.result",
            CoreEvent::ApprovalPolicyProfiles { .. } => "approval_policy_profiles.result",
            CoreEvent::CheckpointForking { .. } => "checkpoint_forking.result",
            CoreEvent::PrivacyTelemetryGovernance { .. } => "privacy_telemetry_governance.result",
            CoreEvent::ConversationBridgeAdapters { .. } => "conversation_bridge_adapters.result",
            CoreEvent::MemoryViewsAndAdaptiveRecall { .. } => {
                "memory_views_and_adaptive_recall.result"
            }
            CoreEvent::ModelEditProtocolRegistry { .. } => "model_edit_protocol_registry.result",
            CoreEvent::RemoteConversationChannels { .. } => "remote_conversation_channels.result",
            CoreEvent::PromptCachePlanner { .. } => "prompt_cache_planner.result",
            CoreEvent::DeclarativeRuntimeComponents { .. } => {
                "declarative_runtime_components.result"
            }
            CoreEvent::GuidedCalibrationSessions { .. } => "guided_calibration_sessions.result",
            CoreEvent::ExtensionConformanceKit { .. } => "extension_conformance_kit.result",
            CoreEvent::PersistentAgentOrganizationRegistry { .. } => {
                "persistent_agent_organization_registry.result"
            }
            CoreEvent::ExecutionEnvironmentProfile { .. } => "execution_environment_profile.result",
            CoreEvent::ContextNamespace { .. } => "context_namespace.result",
            CoreEvent::DurableBackgroundExecution { .. } => "background_execution.result",
        };
        let payload = match event {
            CoreEvent::StorageProgress { progress, .. } => serialize_payload(progress)?,
            CoreEvent::WorkspaceIndexProgress { progress, .. } => serialize_payload(progress)?,
            CoreEvent::WorkspaceRetrievalProgress { progress, .. } => serialize_payload(progress)?,
            CoreEvent::ChildWorkflowProjection { projection, .. } => {
                let mut payload = serde_json::to_value(projection)
                    .map_err(|error| StorageError::InvalidInput(error.to_string()))?;
                if let Some(object) = payload.as_object_mut() {
                    object.insert(
                        "receipt_source".into(),
                        serde_json::json!("core.child_projection.v1"),
                    );
                }
                serialize_payload(&payload)?
            }
            CoreEvent::WorkflowProgress { projection, .. } => serialize_payload(projection)?,
            CoreEvent::WorkspaceBootstrapManifest { .. } => serialize_payload(event)?,
            CoreEvent::TeamCoordinationPolicies { .. } => serialize_payload(event)?,
            CoreEvent::MemoryViewsAndAdaptiveRecall { .. } => serialize_payload(event)?,
            CoreEvent::MemoryExtractionDiagnostic { .. } => serialize_payload(event)?,
            CoreEvent::ModelEditProtocolRegistry { .. } => serialize_payload(event)?,
            CoreEvent::RemoteConversationChannels { .. } => serialize_payload(event)?,
            CoreEvent::PromptCachePlanner { .. } => serialize_payload(event)?,
            CoreEvent::TypedAgentHandoffContract { .. } => serialize_payload(event)?,
            CoreEvent::TaskFailed { task_id, error } => {
                // The global event journal is durable too. Keep its terminal
                // failure payload on the same safe contract as the
                // conversation projection; the original provider error may
                // contain URLs, prompts, headers or credentials.
                let mut safe = crate::conversation_event_log::failure_projection(
                    &serde_json::json!({"error": error}),
                );
                if let Some(object) = safe.as_object_mut() {
                    object.insert("task_id".into(), serde_json::json!(task_id));
                }
                serialize_payload(&safe)?
            }
            _ => serialize_payload(event)?,
        };
        // Conversation projection is additive and must not break the existing
        // bounded global journal. If a legacy event is too large or malformed,
        // keep its payload out of the conversation log and record only a
        // non-authoritative metadata marker for the bound conversation.
        let projected = crate::conversation_event_log::project_core_event(event_type, &payload)
            .or_else(|_| {
                crate::conversation_event_log::project_core_event(
                    "conversation.projection_failed",
                    br#"{}"#,
                )
            })
            .map_err(|error| StorageError::InvalidInput(error.to_string()))?;
        let task_id = task_id.to_owned();
        let event_type = event_type.to_owned();
        let event_type_for_sql = event_type.clone();
        let blocking_submitted_at = std::time::Instant::now();
        let writer = self.writer.clone();
        #[cfg(test)]
        let test_fail_after_primary = self.test_fail_after_primary.clone();
        let result = tokio::task::spawn_blocking(move || -> Result<i64, StorageError> {
            let blocking_pool_wait_ms = blocking_submitted_at.elapsed().as_secs_f64() * 1000.0;
            let (result_sender, result_receiver) = std::sync::mpsc::channel();
            let enqueued_at = std::time::Instant::now();
            writer
                .send(JournalWrite(
                    Box::new(move |database| {
                        let transaction = database.connection_mut().transaction()?;
                        let sql_started = std::time::Instant::now();
                        let mut last_sequence =
                            evohime_local_storage::LocalDatabase::append_event_in_transaction(
                                &transaction,
                                &task_id,
                                &event_type_for_sql,
                                &payload,
                            )?;
                        let mut sql_ms = sql_started.elapsed().as_secs_f64() * 1000.0;
                        #[cfg(test)]
                        if test_fail_after_primary.swap(
                            false,
                            std::sync::atomic::Ordering::SeqCst,
                        ) {
                            return Err(StorageError::InvalidInput(
                                "injected journal failure after primary event".into(),
                            ));
                        }
                        let binding = if task_id.is_empty() {
                            None
                        } else {
                            match evohime_local_storage::domains::audit::task_binding(
                                &transaction,
                                &task_id,
                            ) {
                                Ok(binding) => binding,
                                Err(evohime_local_storage::domains::audit::ConversationStoreError::InvalidInput) => None,
                                Err(error) => return Err(error.into()),
                            }
                        };
                        if let Some((conversation_id, client_message_id, workspace_id)) = binding
                        {
                            for draft in projected {
                                let stored = evohime_local_storage::domains::audit::append_event_in_transaction(
                                    &transaction,
                                    evohime_local_storage::domains::audit::NewConversationEvent {
                                        conversation_id: &conversation_id,
                                        workspace_id: &workspace_id,
                                        kind: &draft.kind,
                                        category: &draft.category,
                                        authoritative_payload: &draft.authoritative_payload,
                                        renderer_payload: &draft.renderer_payload,
                                        correlation_id: Some(&client_message_id),
                                        causation_id: Some(&client_message_id),
                                        task_id: Some(&task_id),
                                        run_id: Some(&task_id),
                                        turn_id: Some(&task_id),
                                        client_message_id: Some(&client_message_id),
                                        persistence_class: &draft.persistence_class,
                                        sensitivity: &draft.sensitivity,
                                        timestamp_ms: task_memory::now_millis() as i64,
                                    },
                                )?;
                                let renderer =
                                    crate::conversation_event_log::renderer_event(&stored)
                                        .map_err(|error| {
                                            StorageError::InvalidInput(error.to_string())
                                        })?;
                                let event_sql_started = std::time::Instant::now();
                                let sequence = evohime_local_storage::LocalDatabase::append_event_in_transaction(
                                    &transaction,
                                        &task_id,
                                        "conversation.event",
                                        &serde_json::to_vec(&renderer)?,
                                    )?;
                                last_sequence = sequence;
                                sql_ms += event_sql_started.elapsed().as_secs_f64() * 1000.0;
                            }
                        }
                        let commit_started = std::time::Instant::now();
                        transaction.commit()?;
                        let commit_ms = commit_started.elapsed().as_secs_f64() * 1000.0;
                        tracing::debug!(
                            sql_ms,
                            commit_ms,
                            "core event journal SQL and commit completed"
                        );
                        Ok(last_sequence)
                    }),
                    result_sender,
                    enqueued_at,
                ))
                .map_err(|_| StorageError::InvalidInput("journal writer stopped".into()))?;
            let result = result_receiver
                .recv()
                .map_err(|_| StorageError::InvalidInput("journal writer stopped".into()))?;
            tracing::debug!(
                blocking_pool_wait_ms,
                "core event journal blocking pool wait completed"
            );
            result
        })
        .await
        .map_err(|error| StorageError::InvalidInput(format!("journal worker failed: {error}")))?;
        tracing::debug!(event_type, "core event SQL write completed");
        // Metadata-only lifecycle survives chat removal in the dated Core trace.
        // Never copy the final message, prompt or provider error.
        if result.is_ok() {
            if let Some((task_id, state)) = diagnostic_lifecycle(event) {
                crate::logging::write_model_trace(
                    "diagnostic.run.lifecycle",
                    serde_json::json!({"task_id": task_id, "state": state}),
                );
            }
        }
        result
    }

    /// Persists one tool execution metric and returns its record sequence.
    ///
    /// The iteration counter is saturated to the storage integer range.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if the metric cannot be written.
    pub async fn record_tool_metric(&self, metric: ToolMetric<'_>) -> Result<i64, StorageError> {
        let result = {
            let database = self.database.lock().await;
            database.record_tool_metric(evohime_local_storage::ToolMetricInput {
                task_id: metric.task_id,
                tool_name: metric.tool_name,
                iteration: metric.iteration.min(i64::MAX as usize) as i64,
                ok: metric.ok,
                failure_kind: metric.failure_kind,
                recovery_hint: metric.recovery_hint,
                escalated: metric.escalated,
            })
        };
        if result.is_ok() {
            crate::logging::write_model_trace(
                "diagnostic.tool_metric",
                serde_json::json!({
                    "task_id": metric.task_id, "tool_name": metric.tool_name,
                    "iteration": metric.iteration, "ok": metric.ok, "failure_kind": metric.failure_kind
                }),
            );
        }
        result
    }

    /// Reads up to `limit` tool metrics associated with a task.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if the journal query fails.
    pub async fn tool_metrics(
        &self,
        task_id: &str,
        limit: usize,
    ) -> Result<Vec<ToolMetricRecord>, StorageError> {
        let database = self.database.lock().await;
        database.read_tool_metrics(task_id, limit)
    }

    /// Searches project-scoped lessons matching a query.
    ///
    /// Results are read from the durable memory store using the supplied time
    /// and result limit.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if the memory query fails.
    pub async fn search_lessons(
        &self,
        scope_id: &str,
        query: &str,
        now: &str,
        limit: u32,
    ) -> Result<Vec<evohime_local_storage::domains::memory::MemoryRecord>, StorageError> {
        let database = self.database.lock().await;
        evohime_local_storage::domains::memory::MemoryStoreSql::search_lessons(
            database.connection(),
            evohime_local_storage::domains::memory::MemoryScope::Project,
            scope_id,
            query,
            now,
            limit,
        )
        .map_err(|error| StorageError::InvalidRecovery(error.to_string()))
    }

    /// Validates and stores a project lesson through the memory write gate.
    ///
    /// Returns the record after the store applies its upsert semantics.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if governance validation or persistence fails.
    pub async fn record_lesson(
        &self,
        record: &evohime_local_storage::domains::memory::MemoryRecord,
    ) -> Result<evohime_local_storage::domains::memory::MemoryRecord, StorageError> {
        crate::memory_governance::MemoryWriteGate::validate(record)
            .map_err(|error| StorageError::InvalidRecovery(error.to_string()))?;
        let database = self.database.lock().await;
        evohime_local_storage::domains::memory::MemoryStoreSql::upsert_lesson(
            database.connection(),
            record,
        )
        .map_err(|error| StorageError::InvalidRecovery(error.to_string()))
    }

    /// Reads journal events strictly after `after_sequence`.
    ///
    /// The caller chooses the page limit. Use [`Self::replay_bounded`] when a
    /// hard upper bound and replay-gap metadata are needed.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if a read lease or query fails.
    pub async fn replay(
        &self,
        after_sequence: i64,
        limit: usize,
    ) -> Result<Vec<EventRecord>, StorageError> {
        let lease = self.checkout_read_database().await?;
        let database = lease
            .database()
            .ok_or_else(|| StorageError::InvalidInput("journal read lease is empty".into()))?;
        database.read_events_after(after_sequence, limit)
    }

    /// Reads up to `limit` most recent events matching any of `event_types`,
    /// returned oldest first.
    pub async fn replay_recent_by_types(
        &self,
        event_types: &[&str],
        limit: usize,
    ) -> Result<Vec<EventRecord>, StorageError> {
        let lease = self.checkout_read_database().await?;
        let database = lease
            .database()
            .ok_or_else(|| StorageError::InvalidInput("journal read lease is empty".into()))?;
        database.read_recent_events_by_types(event_types, limit)
    }

    /// Highest recorded sequence; zero when nothing has been journalled yet.
    pub async fn latest_sequence(&self) -> i64 {
        let Ok(lease) = self.checkout_read_database().await else {
            return 0;
        };
        lease
            .database()
            .and_then(|database| database.latest_event_sequence().ok())
            .unwrap_or(0)
    }

    /// Reads a bounded journal page and reports whether earlier events are absent.
    ///
    /// At most 512 events are returned regardless of the requested limit. The
    /// batch includes first/last sequence information for reconnect recovery.
    ///
    /// `gap_detected` means the requested cursor predates the *retained*
    /// journal, not merely that the next sequence number is missing. Sequence
    /// numbers are monotonic but not contiguous (`ambient.%` rows expire and
    /// leave holes), so comparing the cursor with the first row of this page
    /// would report a false replay gap on every hole and force the client into
    /// an endless resync loop.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if a read lease or query fails.
    pub async fn replay_bounded(
        &self,
        after_sequence: i64,
        limit: usize,
    ) -> Result<DurableReplayBatch, StorageError> {
        const MAX_DURABLE_REPLAY_EVENTS: usize = 512;
        let (records, earliest_retained) = {
            let lease = self.checkout_read_database().await?;
            let database = lease
                .database()
                .ok_or_else(|| StorageError::InvalidInput("journal read lease is empty".into()))?;
            let earliest = database.earliest_event_sequence()?;
            let records =
                database.read_events_after(after_sequence, limit.min(MAX_DURABLE_REPLAY_EVENTS))?;
            (records, earliest)
        };
        let first_available_sequence = (earliest_retained > 0).then_some(earliest_retained);
        let gap_detected =
            earliest_retained > 0 && after_sequence.saturating_add(1) < earliest_retained;
        let last_sequence = records
            .last()
            .map(|record| record.sequence_id)
            .unwrap_or(after_sequence);
        Ok(DurableReplayBatch {
            events: records,
            gap_detected,
            first_available_sequence,
            last_sequence,
        })
    }

    /// Reads the most recent review-history events up to `limit`.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if a read lease or query fails.
    pub async fn review_history(&self, limit: usize) -> Result<Vec<EventRecord>, StorageError> {
        let lease = self.checkout_read_database().await?;
        let database = lease
            .database()
            .ok_or_else(|| StorageError::InvalidInput("journal read lease is empty".into()))?;
        database.read_review_events(limit)
    }

    /// Inspects a backup file without restoring it.
    ///
    /// The preview runs on a blocking worker and returns the backup metadata
    /// used to decide whether a restore is compatible.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if the file is unreadable, invalid, or the
    /// preview worker fails.
    pub async fn preview_database_backup(
        &self,
        path: impl AsRef<std::path::Path>,
    ) -> Result<BackupPreview, StorageError> {
        let path = path.as_ref().to_owned();
        tokio::task::spawn_blocking(move || LocalDatabase::preview_backup(path))
            .await
            .map_err(|error| {
                StorageError::InvalidInput(format!("backup preview worker failed: {error}"))
            })?
    }

    /// Creates a database backup and reports progress on the supplied callback.
    ///
    /// Backup construction runs on a blocking worker while holding the database
    /// lease for a consistent snapshot.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if backup validation, writing, or the worker
    /// fails.
    pub async fn create_database_backup(
        &self,
        path: impl AsRef<std::path::Path>,
        app_version: &str,
        progress: impl FnMut(BackupProgress) + Send + 'static,
    ) -> Result<BackupResult, StorageError> {
        let path = path.as_ref().to_owned();
        let app_version = app_version.to_owned();
        let database = Arc::clone(&self.database).lock_owned().await;
        tokio::task::spawn_blocking(move || database.create_backup(path, &app_version, progress))
            .await
            .map_err(|error| StorageError::InvalidInput(format!("backup worker failed: {error}")))?
    }

    /// Creates a database backup with progress and cooperative cancellation.
    ///
    /// The cancellation callback is polled by the backup worker between work
    /// units; cancellation is reported as an error and does not publish a
    /// completed backup.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if cancelled or if backup construction fails.
    pub async fn create_database_backup_with_cancel(
        &self,
        path: impl AsRef<std::path::Path>,
        app_version: &str,
        progress: impl FnMut(BackupProgress) + Send + 'static,
        cancelled: impl FnMut() -> bool + Send + 'static,
    ) -> Result<BackupResult, StorageError> {
        let path = path.as_ref().to_owned();
        let app_version = app_version.to_owned();
        let database = Arc::clone(&self.database).lock_owned().await;
        tokio::task::spawn_blocking(move || {
            database.create_backup_with_cancel(path, &app_version, progress, cancelled)
        })
        .await
        .map_err(|error| StorageError::InvalidInput(format!("backup worker failed: {error}")))?
    }

    /// Restores a backup after creating a safety copy at `safety_path`.
    ///
    /// After restoration, the prepared read-database pool is invalidated so
    /// subsequent reads reopen the restored schema.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if backup validation, safety-copy creation,
    /// restoration, or the worker fails.
    pub async fn restore_database(
        &self,
        backup_path: impl AsRef<std::path::Path>,
        safety_path: impl AsRef<std::path::Path>,
        app_version: &str,
        progress: impl FnMut(BackupProgress) + Send + 'static,
    ) -> Result<RestoreResult, StorageError> {
        let backup_path = backup_path.as_ref().to_owned();
        let safety_path = safety_path.as_ref().to_owned();
        let app_version = app_version.to_owned();
        let mut database = Arc::clone(&self.database).lock_owned().await;
        let _pool_maintenance = self.database_pool.try_begin_maintenance().ok_or_else(|| {
            StorageError::InvalidInput(
                "database restore requires idle readers and index workers".into(),
            )
        })?;
        let result = tokio::task::spawn_blocking(move || {
            database.restore_backup(backup_path, safety_path, &app_version, progress)
        })
        .await
        .map_err(|error| StorageError::InvalidInput(format!("restore worker failed: {error}")))?;
        self.database_pool.invalidate();
        result
    }

    /// Restores a backup with progress reporting and cooperative cancellation.
    ///
    /// A safety copy is created before replacement. The read pool is invalidated
    /// after the restore attempt completes.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if cancelled or if validation, safety-copy
    /// creation, restoration, or the worker fails.
    pub async fn restore_database_with_cancel(
        &self,
        backup_path: impl AsRef<std::path::Path>,
        safety_path: impl AsRef<std::path::Path>,
        app_version: &str,
        progress: impl FnMut(BackupProgress) + Send + 'static,
        cancelled: impl FnMut() -> bool + Send + 'static,
    ) -> Result<RestoreResult, StorageError> {
        let backup_path = backup_path.as_ref().to_owned();
        let safety_path = safety_path.as_ref().to_owned();
        let app_version = app_version.to_owned();
        let mut database = Arc::clone(&self.database).lock_owned().await;
        let _pool_maintenance = self.database_pool.try_begin_maintenance().ok_or_else(|| {
            StorageError::InvalidInput(
                "database restore requires idle readers and index workers".into(),
            )
        })?;
        let result = tokio::task::spawn_blocking(move || {
            database.restore_backup_with_cancel(
                backup_path,
                safety_path,
                &app_version,
                progress,
                cancelled,
            )
        })
        .await
        .map_err(|error| StorageError::InvalidInput(format!("restore worker failed: {error}")))?;
        self.database_pool.invalidate();
        result
    }

    /// Bounded, read-only storage facts for diagnostics (Core Doctor).
    pub async fn storage_snapshot(&self) -> Result<(PathBuf, u32), StorageError> {
        let database = self.database.lock().await;
        Ok((database.path().to_path_buf(), database.schema_version()?))
    }

    /// Bounded, read-only recovery facts for diagnostics (Core Doctor). This
    /// only performs SELECTs and never mutates run/effect state.
    pub async fn recovery_probe(&self) -> Result<crate::doctor::RecoveryProbe, StorageError> {
        let database = self.database.lock().await;
        let health = database.read_recovery_health()?;
        let state = if health.unknown_effects > 0 || health.lease_expired || health.blocked_runs > 0
        {
            "BLOCKED"
        } else if health.resumable_runs > 0 {
            "RESUMABLE"
        } else {
            "CLEAN"
        };
        Ok(crate::doctor::RecoveryProbe {
            state: state.into(),
            unknown_effects: health.unknown_effects.max(0) as u32,
            lease_expired: health.lease_expired,
            blocked_runs: health.blocked_runs.clamp(0, u32::MAX as i64) as u32,
            resumable_runs: health.resumable_runs.clamp(0, u32::MAX as i64) as u32,
        })
    }

    /// Persists a verified recovery decision for one run/effect transition.
    ///
    /// The supplied recovery record carries the idempotency key, verifier,
    /// evidence, and decision needed by the storage transition contract.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] for invalid transitions, conflicting replay, or
    /// persistence failure.
    pub async fn transition_recovery(
        &self,
        transition: RecoveryTransition<'_>,
    ) -> Result<RunRecoveryRecord, StorageError> {
        let database = self.database.lock().await;
        database.transition_recovery(evohime_local_storage::RecoveryTransitionInput {
            run_id: transition.run_id,
            next: transition.state,
            effect_id: transition.effect_id,
            idempotency_key: transition.idempotency_key,
            verifier: transition.verifier,
            evidence_json: transition.evidence_json,
            decision: transition.decision,
        })
    }
}

#[cfg(test)]
mod diagnostic_lifecycle_tests {
    use super::*;

    #[test]
    fn lifecycle_does_not_copy_message_or_treat_partial_as_success() {
        let partial = CoreEvent::TaskCompleted {
            task_id: "task-a".into(),
            final_message: "private-message".into(),
            terminal_status: Some("partial"),
        };
        assert_eq!(diagnostic_lifecycle(&partial), Some(("task-a", "partial")));
        let waiting = CoreEvent::TaskCompleted {
            task_id: "task-a".into(),
            final_message: "private-message".into(),
            terminal_status: Some("waiting_for_ci"),
        };
        assert_eq!(
            diagnostic_lifecycle(&waiting),
            Some(("task-a", "waiting_for_ci"))
        );
        let failed = CoreEvent::TaskFailed {
            task_id: "task-b".into(),
            error: "private-error".into(),
        };
        assert_eq!(diagnostic_lifecycle(&failed), Some(("task-b", "failed")));
        let delta = CoreEvent::AssistantDelta {
            task_id: "task-a".into(),
            content: "private-message".into(),
        };
        assert_eq!(diagnostic_lifecycle(&delta), None);
    }
}
