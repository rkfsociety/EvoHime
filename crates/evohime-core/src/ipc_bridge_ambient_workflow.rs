use super::*;

impl IpcBridge {
    /// Reads and handles one ambient workflow request from an asynchronous
    /// client stream.
    ///
    /// The method consumes a framed request, validates it against the bridge's
    /// authorization and workflow rules, then writes the corresponding framed
    /// response. It is intended to be called by the connection loop once per
    /// request; callers retain ownership of the stream and decide whether to
    /// continue serving the connection.
    ///
    /// # Errors
    ///
    /// Returns an IPC error if frame I/O, request decoding, authorization, or
    /// workflow processing fails.
    pub fn process_once<'a, R: AsyncRead + Unpin + Send + 'a, W: AsyncWrite + Unpin + Send + 'a>(
        &'a self,
        reader: &'a mut R,
        writer: &'a mut W,
    ) -> Pin<Box<dyn Future<Output = Result<(), IpcBridgeError>> + Send + 'a>> {
        self.process_once_as(None, None, reader, writer)
    }

    /// Reads and handles one request while carrying the identity confirmed by
    /// the connection handshake.
    ///
    /// The command envelope's `client_id` is self-declared, so privileged
    /// routes must be gated on `authenticated_client` instead.
    ///
    /// `conversation_subscription` is the live-filter slot owned by this
    /// connection; a `None` value means the caller keeps no live subscription.
    ///
    /// # Errors
    ///
    /// Returns an IPC error if frame I/O, request decoding, authorization, or
    /// workflow processing fails.
    pub(crate) fn process_once_as<
        'a,
        R: AsyncRead + Unpin + Send + 'a,
        W: AsyncWrite + Unpin + Send + 'a,
    >(
        &'a self,
        authenticated_client: Option<&'a AuthenticatedIpcClient>,
        conversation_subscription: Option<&'a ConversationSubscription>,
        reader: &'a mut R,
        writer: &'a mut W,
    ) -> Pin<Box<dyn Future<Output = Result<(), IpcBridgeError>> + Send + 'a>> {
        Box::pin(async move {
            let payload = transport::read_frame(reader).await?;
            let command = generated::CommandEnvelope::decode(payload.as_slice())?;
            let request_id = command.request_id.clone();
            let client_id = command.client_id.clone();
            let command_hash = hex_encode(&payload);
            let stale_generation = self.stale_generation(&command);
            let protocol = command.protocol;
            #[allow(unreachable_patterns)]
            match command.command {
                None => {}
                Some(command) => match command {
                generated::command_envelope::Command::LocalObservation(request) => {
                    let result = if authenticated_client
                        .is_some_and(|client| client.client_role == "shell")
                    {
                        if request.operation.starts_with("activity.") {
                            let result = crate::activity_observation::command(
                                &request.operation, &request.settings_json, &self.module_registry()
                            ).await;
                            let event = if request.operation == "activity.list" { "local.activity.windows" } else { "local.activity" };
                            self.write_response(writer, event, serde_json::to_vec(&result)?).await?;
                            return Ok(());
                        }
                        crate::local_observation::command(request)
                    } else {
                        serde_json::json!({"active":false,"status":"unauthorized"})
                    };
                    self.write_response(writer, "local.observation", serde_json::to_vec(&result)?)
                        .await?;
                }
            c @ generated::command_envelope::Command::ContextNamespace(..) | c @ generated::command_envelope::Command::BackgroundExecution(..) | c @ generated::command_envelope::Command::CodeReviewLane(..) | c @ generated::command_envelope::Command::StaticAnalysisPacks(..) | c @ generated::command_envelope::Command::ContextLoadouts(..) | c @ generated::command_envelope::Command::SkillSourceLifecycle(..) | c @ generated::command_envelope::Command::KernelCapabilityFacade(..) | c @ generated::command_envelope::Command::AuthorizedSecurityAssessment(..) | c @ generated::command_envelope::Command::RuntimeServiceGraph(..) | c @ generated::command_envelope::Command::AgentProgramOptimizer(..) | c @ generated::command_envelope::Command::ProjectKnowledgeNotebook(..) | c @ generated::command_envelope::Command::GitRemotePublicationProtocol(..) | c @ generated::command_envelope::Command::VoiceInputDictation(..) | c @ generated::command_envelope::Command::OfflineExperienceConsolidation(..) | c @ generated::command_envelope::Command::DeterministicReviewExecutionPlan(..) | c @ generated::command_envelope::Command::MultiReviewerEnsemble(..) | c @ generated::command_envelope::Command::LanguageIntelligence(..) => self.dispatch_workspace_contracts(writer, request_id, client_id, command_hash, authenticated_client, Some(c)).await?,
            c @ generated::command_envelope::Command::HardwareFitEvidence(..) => self.dispatch_workspace_contracts(writer, request_id, client_id, command_hash, authenticated_client, Some(c)).await?,
            c @ generated::command_envelope::Command::Handshake(..) | c @ generated::command_envelope::Command::GetReceiptKeyStatus(..) | c @ generated::command_envelope::Command::ClosePendingReceiptAction(..) | c @ generated::command_envelope::Command::SetReceiptAuditSamplingRate(..) | c @ generated::command_envelope::Command::ReconcilePendingReceiptAction(..) | c @ generated::command_envelope::Command::UnquarantineReceiptAction(..) | c @ generated::command_envelope::Command::ListReceipts(..) | c @ generated::command_envelope::Command::VerifyReceipts(..) | c @ generated::command_envelope::Command::ExportReceipts(..) | c @ generated::command_envelope::Command::TrustReceiptGenesis(..) | c @ generated::command_envelope::Command::CreateNewReceiptGenesis(..) | c @ generated::command_envelope::Command::RotateReceiptKey(..) => self.dispatch_receipts(writer, request_id, client_id, command_hash, Some(c)).await?,
            c @ generated::command_envelope::Command::ResyncRequest(..) | c @ generated::command_envelope::Command::ReplayEvents(..) | c @ generated::command_envelope::Command::SelectModel(..) | c @ generated::command_envelope::Command::ModelConfig(..) | c @ generated::command_envelope::Command::ModelCatalog(..) | c @ generated::command_envelope::Command::UpdateProviderConfig(..) => self.dispatch_model_and_protocol(writer, request_id, client_id, command_hash, Some(c), stale_generation).await?,
            c @ generated::command_envelope::Command::StartPlanReview(..) | c @ generated::command_envelope::Command::PlanArtifactCreate(..) | c @ generated::command_envelope::Command::PlanArtifactRead(..) | c @ generated::command_envelope::Command::PlanArtifactAction(..) | c @ generated::command_envelope::Command::WorkspaceStateCheckpoint(..) | c @ generated::command_envelope::Command::IncrementalChangeProtocol(..) | c @ generated::command_envelope::Command::RevisionSafeWorkspaceFiles(..) | c @ generated::command_envelope::Command::TaskWorktreeIsolation(..) | c @ generated::command_envelope::Command::TeamResourceBudget(..) | c @ generated::command_envelope::Command::ComposableTerminationConditions(..) | c @ generated::command_envelope::Command::WorkspaceBootstrapManifest(..) | c @ generated::command_envelope::Command::TeamCoordinationPolicies(..) | c @ generated::command_envelope::Command::TypedAgentHandoffContract(..) | c @ generated::command_envelope::Command::SchemaDrivenAgentConfiguration(..) | c @ generated::command_envelope::Command::ExperienceReplayLibrary(..) | c @ generated::command_envelope::Command::RuntimeInterventionPipeline(..) | c @ generated::command_envelope::Command::CodeDiagnosticsFeedbackLoop(..) | c @ generated::command_envelope::Command::WorkflowOptimizationLab(..) | c @ generated::command_envelope::Command::CoreTopicSubscriptionEventBus(..) | c @ generated::command_envelope::Command::DependencyAwareTaskGraph(..) | c @ generated::command_envelope::Command::DeclarativeAgentComponentRegistry(..) | c @ generated::command_envelope::Command::TypedContextReferences(..) | c @ generated::command_envelope::Command::SafeUiExtensionFramework(..) | c @ generated::command_envelope::Command::CapabilityWorkbench(..) | c @ generated::command_envelope::Command::TeamCoordinator(..) | c @ generated::command_envelope::Command::ProjectInstructionStack(..) | c @ generated::command_envelope::Command::WorkspaceSets(..) | c @ generated::command_envelope::Command::KnowledgeSourceRegistry(..) | c @ generated::command_envelope::Command::AgentGitChangeSets(..) | c @ generated::command_envelope::Command::ArchitectEditorPipeline(..) | c @ generated::command_envelope::Command::EventVisualizerRegistry(..) | c @ generated::command_envelope::Command::ReasoningOperatorLibrary(..) | c @ generated::command_envelope::Command::OutputGuardrailPipeline(..) | c @ generated::command_envelope::Command::CustomizationInventory(..) | c @ generated::command_envelope::Command::StandingApprovalProfiles(..) | c @ generated::command_envelope::Command::ApprovalPolicyProfiles(..) | c @ generated::command_envelope::Command::CheckpointForking(..) | c @ generated::command_envelope::Command::PrivacyTelemetryGovernance(..) | c @ generated::command_envelope::Command::ConversationBridgeAdapters(..) | c @ generated::command_envelope::Command::MemoryViewsAndAdaptiveRecall(..) | c @ generated::command_envelope::Command::ModelEditProtocolRegistry(..) | c @ generated::command_envelope::Command::RemoteConversationChannels(..) | c @ generated::command_envelope::Command::PromptCachePlanner(..) | c @ generated::command_envelope::Command::DeclarativeRuntimeComponents(..) | c @ generated::command_envelope::Command::GuidedCalibrationSessions(..) | c @ generated::command_envelope::Command::ExtensionConformanceKit(..) | c @ generated::command_envelope::Command::DurableRemoteTaskBridge(..) | c @ generated::command_envelope::Command::MessageInterventionPolicies(..) | c @ generated::command_envelope::Command::BatchInvocationRuntime(..) | c @ generated::command_envelope::Command::PolicyAwareToolResultCache(..) | c @ generated::command_envelope::Command::CodeAnchoredIntentMarkers(..) | c @ generated::command_envelope::Command::ModelPurposeRouting(..) | c @ generated::command_envelope::Command::LocalModelRuntimeManager(..) | c @ generated::command_envelope::Command::ArchitectureSnapshot(..) | c @ generated::command_envelope::Command::PersistentAgentOrganizationRegistry(..) | c @ generated::command_envelope::Command::ExecutionEnvironmentProfile(..) => self.dispatch_workspace_contracts(writer, request_id, client_id, command_hash, authenticated_client, Some(c)).await?,
            c @ generated::command_envelope::Command::StopPlanReview(..) | c @ generated::command_envelope::Command::ListPlanReviews(..) | c @ generated::command_envelope::Command::ClearPlanReviewHistory(..) | c @ generated::command_envelope::Command::GetPlanReview(..) | c @ generated::command_envelope::Command::ExportPlanReview(..) | c @ generated::command_envelope::Command::RevisePlan(..) | c @ generated::command_envelope::Command::StopRevision(..) | c @ generated::command_envelope::Command::SaveRevisedPlan(..) => self.dispatch_plan_review(writer, request_id, client_id, command_hash, Some(c)).await?,
            c @ generated::command_envelope::Command::PermissionMode(..) | c @ generated::command_envelope::Command::CreateProject(..) | c @ generated::command_envelope::Command::CreateTask(..) | c @ generated::command_envelope::Command::UpdateTaskStatus(..) | c @ generated::command_envelope::Command::AddTaskEdge(..) | c @ generated::command_envelope::Command::GetTaskGraph(..) | c @ generated::command_envelope::Command::NextReadyTask(..) | c @ generated::command_envelope::Command::ImportPrd(..) | c @ generated::command_envelope::Command::GetTaskHistory(..) | c @ generated::command_envelope::Command::GetTaskContext(..) | c @ generated::command_envelope::Command::GetTaskPlanSpec(..) | c @ generated::command_envelope::Command::ApplyApprovedBuild(..) | c @ generated::command_envelope::Command::PrepareBuild(..) | c @ generated::command_envelope::Command::GetTaskSnapshot(..) | c @ generated::command_envelope::Command::RestoreTaskSnapshot(..) | c @ generated::command_envelope::Command::GetBuildPolicy(..) | c @ generated::command_envelope::Command::SaveBuildPolicy(..) | c @ generated::command_envelope::Command::StartTask(..) | c @ generated::command_envelope::Command::GetTaskCheckpoint(..) | c @ generated::command_envelope::Command::ResolveTaskCheckpoint(..) | c @ generated::command_envelope::Command::ListSkills(..) | c @ generated::command_envelope::Command::LoadSkill(..) | c @ generated::command_envelope::Command::LoadSkillReference(..) | c @ generated::command_envelope::Command::CreateGoal(..) | c @ generated::command_envelope::Command::GetGoal(..) | c @ generated::command_envelope::Command::ListGoals(..) | c @ generated::command_envelope::Command::PauseGoal(..) | c @ generated::command_envelope::Command::ResumeGoal(..) | c @ generated::command_envelope::Command::CancelGoal(..) | c @ generated::command_envelope::Command::UpdateGoal(..) | c @ generated::command_envelope::Command::VerifyGoalCriterion(..) | c @ generated::command_envelope::Command::LinkGoalReference(..) | c @ generated::command_envelope::Command::SaveContinuationPolicy(..) | c @ generated::command_envelope::Command::StartContinuationRun(..) | c @ generated::command_envelope::Command::GetContinuationRun(..) | c @ generated::command_envelope::Command::StopContinuation(..) | c @ generated::command_envelope::Command::ListRetainedChildren(..) | c @ generated::command_envelope::Command::HiveState(..) | c @ generated::command_envelope::Command::SetHiveSetting(..) | c @ generated::command_envelope::Command::SubmitHiveAudit(..) | c @ generated::command_envelope::Command::PruneHiveSignalRecords(..) | c @ generated::command_envelope::Command::GetHiveModelUsage(..) | c @ generated::command_envelope::Command::ManageWorktreeLease(..) | c @ generated::command_envelope::Command::FilterHiveRootTasks(..) | c @ generated::command_envelope::Command::HiveProjectLifecycle(..) | c @ generated::command_envelope::Command::HiveProjectDetail(..) | c @ generated::command_envelope::Command::ReplayHiveProjectionEvents(..) | c @ generated::command_envelope::Command::GetRetainedChild(..) | c @ generated::command_envelope::Command::RetainChild(..) | c @ generated::command_envelope::Command::SendChildFollowUp(..) | c @ generated::command_envelope::Command::DeleteRetainedChild(..) | c @ generated::command_envelope::Command::CreateAnalysisKernel(..) | c @ generated::command_envelope::Command::GetAnalysisKernel(..) | c @ generated::command_envelope::Command::ListAnalysisKernels(..) | c @ generated::command_envelope::Command::ExecuteAnalysisKernel(..) | c @ generated::command_envelope::Command::ResetAnalysisKernel(..) | c @ generated::command_envelope::Command::ListRefinementCandidates(..) | c @ generated::command_envelope::Command::GetRefinementCandidate(..) | c @ generated::command_envelope::Command::RefinementAction(..) | c @ generated::command_envelope::Command::PreviewWorkflowPackage(..) | c @ generated::command_envelope::Command::ExportWorkflowPackage(..) | c @ generated::command_envelope::Command::CommitWorkflowPackage(..) | c @ generated::command_envelope::Command::RebindWorkflowPackage(..) => self.dispatch_tasks_children(writer, request_id, client_id, authenticated_client, command_hash, Some(c)).await?,
            c @ generated::command_envelope::Command::StopTask(..) | c @ generated::command_envelope::Command::ListWorkspace(..) | c @ generated::command_envelope::Command::PauseContinuation(..) | c @ generated::command_envelope::Command::ResumeContinuation(..) | c @ generated::command_envelope::Command::StartTask(..) | c @ generated::command_envelope::Command::ReadWorkspaceFile(..) | c @ generated::command_envelope::Command::GitStatus(..) | c @ generated::command_envelope::Command::GitDiff(..) | c @ generated::command_envelope::Command::TerminalExecute(..) | c @ generated::command_envelope::Command::RunDoctor(..) | c @ generated::command_envelope::Command::CreateDiagnosticsSnapshot(..) | c @ generated::command_envelope::Command::ExportDoctorLogs(..) | c @ generated::command_envelope::Command::CreateDatabaseBackup(..) | c @ generated::command_envelope::Command::PrepareDatabaseRestore(..) | c @ generated::command_envelope::Command::RestoreDatabase(..) | c @ generated::command_envelope::Command::CancelDatabaseOperation(..) | c @ generated::command_envelope::Command::SaveResearchEvidence(..) | c @ generated::command_envelope::Command::ListResearchEvidence(..) | c @ generated::command_envelope::Command::RunResearchFetch(..) | c @ generated::command_envelope::Command::CreateMemory(..) | c @ generated::command_envelope::Command::ListMemory(..) | c @ generated::command_envelope::Command::SearchMemory(..) | c @ generated::command_envelope::Command::ArchiveMemory(..) | c @ generated::command_envelope::Command::GetMemory(..) | c @ generated::command_envelope::Command::ListMemoryPending(..) | c @ generated::command_envelope::Command::GetMemoryConflicts(..) | c @ generated::command_envelope::Command::ConfirmMemory(..) | c @ generated::command_envelope::Command::RejectMemory(..) | c @ generated::command_envelope::Command::ReviseMemoryCandidate(..) | c @ generated::command_envelope::Command::SupersedeMemory(..) | c @ generated::command_envelope::Command::ForgetMemory(..) | c @ generated::command_envelope::Command::InstallCapability(..) | c @ generated::command_envelope::Command::ListCapabilities(..) | c @ generated::command_envelope::Command::MatchCapabilities(..) | c @ generated::command_envelope::Command::RemoveCapability(..) | c @ generated::command_envelope::Command::ListToolkits(..) | c @ generated::command_envelope::Command::EnableToolkit(..) | c @ generated::command_envelope::Command::DisableToolkit(..) | c @ generated::command_envelope::Command::RollbackToolkit(..) | c @ generated::command_envelope::Command::GetCapabilitySelection(..) | c @ generated::command_envelope::Command::PinCapabilitySelection(..) | c @ generated::command_envelope::Command::ReplaceCapabilitySelection(..) | c @ generated::command_envelope::Command::RequestChildHandoff(..) | c @ generated::command_envelope::Command::ListChildHandoffs(..) | c @ generated::command_envelope::Command::SubmitChildRequest(..) | c @ generated::command_envelope::Command::SubmitChildReport(..) | c @ generated::command_envelope::Command::SubmitFeedback(..) | c @ generated::command_envelope::Command::IndexWorkspace(..) | c @ generated::command_envelope::Command::RebuildIndex(..) | c @ generated::command_envelope::Command::SearchWorkspaceKnowledge(..) | c @ generated::command_envelope::Command::GetIndexStatus(..) | c @ generated::command_envelope::Command::CancelWorkspaceIndex(..) | c @ generated::command_envelope::Command::GetContextLedger(..) | c @ generated::command_envelope::Command::ListTaskScratchpad(..) | c @ generated::command_envelope::Command::ClearTaskScratchpad(..) | c @ generated::command_envelope::Command::SummarizeContextNow(..) | c @ generated::command_envelope::Command::PinContextItem(..) | c @ generated::command_envelope::Command::ReadContextArtifact(..) | c @ generated::command_envelope::Command::ListFeedback(..) | c @ generated::command_envelope::Command::ResolveApproval(..) | c @ generated::command_envelope::Command::ResolveRoutingDecision(..) => self.dispatch_workspace_memory(writer, request_id, client_id, command_hash, Some(c), protocol).await?,
            c @ generated::command_envelope::Command::SetAmbientListening(..) | c @ generated::command_envelope::Command::GetAmbientStatus(..) | c @ generated::command_envelope::Command::ListAmbientEpisodes(..) | c @ generated::command_envelope::Command::GetAmbientEpisode(..) | c @ generated::command_envelope::Command::DeleteAmbientTranscripts(..) | c @ generated::command_envelope::Command::ForgetAmbientWindow(..) | c @ generated::command_envelope::Command::GetAmbientPolicy(..) | c @ generated::command_envelope::Command::SaveAmbientPolicy(..) | c @ generated::command_envelope::Command::ResolveAmbientProposal(..) | c @ generated::command_envelope::Command::ListAmbientProposals(..) | c @ generated::command_envelope::Command::ListVoiceCommands(..) | c @ generated::command_envelope::Command::ResolveVoiceCommand(..) | c @ generated::command_envelope::Command::ListWorkflowTemplates(..) | c @ generated::command_envelope::Command::GetWorkflowDefinition(..) | c @ generated::command_envelope::Command::StartWorkflow(..) | c @ generated::command_envelope::Command::GetWorkflowRun(..) | c @ generated::command_envelope::Command::CancelWorkflow(..) | c @ generated::command_envelope::Command::ListWorkflowEvents(..) | c @ generated::command_envelope::Command::ListCapabilityRecipes(..) | c @ generated::command_envelope::Command::PreflightCapabilityRecipe(..) | c @ generated::command_envelope::Command::StartCapabilityRecipe(..) | c @ generated::command_envelope::Command::GetCapabilityRecipeRun(..) | c @ generated::command_envelope::Command::ForkCapabilityRecipeRun(..) | c @ generated::command_envelope::Command::VisualWorkflowBuilder(..) | c @ generated::command_envelope::Command::ConversationalWorkflowComposer(..) | c @ generated::command_envelope::Command::IntegrationProviderSdkCatalog(..) | c @ generated::command_envelope::Command::IntegrationProviderSdkAction(..) | c @ generated::command_envelope::Command::EventTriggerRuntimeList(..) | c @ generated::command_envelope::Command::EventTriggerRuntimeAction(..) | c @ generated::command_envelope::Command::InvocationPresetList(..) | c @ generated::command_envelope::Command::InvocationPresetAction(..) | c @ generated::command_envelope::Command::BenchmarkMatrixList(..) | c @ generated::command_envelope::Command::BenchmarkMatrixAction(..) | c @ generated::command_envelope::Command::AgentMiddlewarePipelineList(..) | c @ generated::command_envelope::Command::AgentMiddlewarePipelineAction(..) | c @ generated::command_envelope::Command::StructuredResponse(..) | c @ generated::command_envelope::Command::SensitiveDataGuardrails(..) | c @ generated::command_envelope::Command::ExecutionPolicyProfiles(..) | c @ generated::command_envelope::Command::ModelResiliencePolicy(..) | c @ generated::command_envelope::Command::ExecutionBackendRegistry(..) | c @ generated::command_envelope::Command::ToolSimulationRuntime(..) | c @ generated::command_envelope::Command::ExternalCodingAgentAdapterList(..) | c @ generated::command_envelope::Command::ExternalCodingAgentAdapterAction(..) | c @ generated::command_envelope::Command::AgentClientProtocolBridge(..) | c @ generated::command_envelope::Command::AgentRoleProfilesList(..) | c @ generated::command_envelope::Command::AgentRoleProfilesAction(..) | c @ generated::command_envelope::Command::ImageGeneration(..) => self.dispatch_ambient_workflow(writer, request_id, client_id, command_hash, Some(c)).await?,
             generated::command_envelope::Command::HiveObservationStatus(_) => {
                 let payload = self.hive_observation_status_payload().await?;
                 self.write_response(writer, "hive.observation_status", payload).await?;
             }
             c @ generated::command_envelope::Command::ListAutomationSchedules(..) | c @ generated::command_envelope::Command::TeamSopProtocolsList(..) | c @ generated::command_envelope::Command::TeamSopProtocolsAction(..) | c @ generated::command_envelope::Command::HumanWorkItems(..) | c @ generated::command_envelope::Command::AgenticBrowserSession(..) | c @ generated::command_envelope::Command::ArtifactHandoffRegistry(..) | c @ generated::command_envelope::Command::GetConversationEvents(..) | c @ generated::command_envelope::Command::SubscribeConversationEvents(..) | c @ generated::command_envelope::Command::GetConversationWorkbench(..) | c @ generated::command_envelope::Command::CausalCollaborationBus(..) | c @ generated::command_envelope::Command::CausalCollaborationBusSubscribe(..) | c @ generated::command_envelope::Command::SaveAutomationSchedule(..) | c @ generated::command_envelope::Command::TriggerAutomation(..) | c @ generated::command_envelope::Command::ListAutomationRuns(..) | c @ generated::command_envelope::Command::GetAutomationRun(..) | c @ generated::command_envelope::Command::ListAutomationEvents(..) | c @ generated::command_envelope::Command::CancelAutomationRun(..) | c @ generated::command_envelope::Command::SetAutomationScheduleEnabled(..) | c @ generated::command_envelope::Command::DeleteAutomationSchedule(..) => self.dispatch_automation_collaboration(writer, request_id, client_id, conversation_subscription, command_hash, Some(c)).await?,
                },
            }
            Ok(())
        })
    }

    // ------------------------------------------------------------------
    // Постоянное слушание (план 04.5).
    //
    // Девять команд ходят прямо через мост, а не через очередь задач: им
    // нужны журнал, разрешения и реестр состояния, и ни одна из них не
    // запускает агента. Ответ уходит JSON-полезной нагрузкой тем же
    // `write_response`, что и у чеков.
    // ------------------------------------------------------------------
}

#[path = "ipc_bridge_ambient_ambient_workflow.rs"]
mod ambient_workflow;
#[path = "ipc_bridge_ambient_automation_collaboration.rs"]
mod automation_collaboration;
#[path = "ipc_bridge_ambient_model_and_protocol.rs"]
mod model_and_protocol;
#[path = "ipc_bridge_ambient_plan_review.rs"]
mod plan_review;
#[path = "ipc_bridge_ambient_receipts.rs"]
mod receipts;
#[path = "ipc_bridge_ambient_tasks_children.rs"]
mod tasks_children;
#[path = "ipc_bridge_ambient_workspace_contracts.rs"]
mod workspace_contracts;

pub(crate) use workspace_contracts::local_assistant_project_admitted;
pub(crate) use workspace_contracts::local_assistant_selected_write_policy_receipt_matches;
pub(crate) use workspace_contracts::{
    local_assistant_effect_active_connection, local_assistant_effect_require_full_mode,
};
#[path = "ipc_bridge_ambient_workspace_memory.rs"]
mod workspace_memory;

#[path = "ipc_bridge_ambient_state.rs"]
mod ambient_state;
#[path = "ipc_bridge_automation.rs"]
mod automation;
#[path = "ipc_bridge_ambient_proposals.rs"]
pub(crate) mod proposals;
#[path = "ipc_bridge_ambient_transport.rs"]
mod transport_domain;
#[path = "ipc_bridge_workflow.rs"]
mod workflow;
