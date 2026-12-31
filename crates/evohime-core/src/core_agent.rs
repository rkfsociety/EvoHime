use super::*;
use sha2::Digest;

pub(crate) const CODEX_MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
const CODEX_MAX_LINE_BUFFER_BYTES: usize = 256 * 1024;

/// Failure reported while running or awaiting an agent operation.
#[derive(Debug, thiserror::Error)]
pub enum AgentRunError {
    /// The model provider returned an error.
    #[error("model request failed: {0}")]
    Provider(#[from] ProviderError),
    /// Cancellation was requested before the operation completed.
    #[error("agent execution was cancelled")]
    Cancelled,
    /// The operation exceeded its configured timeout, in seconds.
    #[error("agent execution timed out after {0} seconds")]
    Timeout(u64),
    /// The runtime encountered an internal failure.
    #[error("agent runtime failed: {0}")]
    Internal(String),
    /// Approval for changing the model route was denied or expired.
    #[error("routing reroute approval was declined or expired")]
    RoutingApprovalDeclined,
    /// План 01.1: сборка контекста завершилась отказом. Это терминальный
    /// результат, а не обрыв соединения: model call не выполнялся, а
    /// автоматический retry запрещён на всех уровнях.
    #[error("context assembly refused ({stage}): {required_tokens} tokens required, {available_tokens} available, profile {profile_version}{missing}")]
    BudgetUnavailable {
        /// Stage of context assembly that could not fit the run budget.
        stage: String,
        /// Token count required by the refused context assembly.
        required_tokens: u32,
        /// Token count available to the refused context assembly.
        available_tokens: u32,
        /// Context budget profile version used for the decision.
        profile_version: String,
        /// Bounded summary of the context part that did not fit.
        missing: String,
        /// Digest of the context ledger, without raw prompt contents.
        context_ledger_hash: String,
    },
}

impl AgentRunError {
    /// Отказ сборки контекста в виде bounded ошибки без сырого prompt и памяти.
    pub fn from_budget_unavailable(
        refusal: &evohime_context_budget::budget::BudgetUnavailable,
    ) -> Self {
        Self::BudgetUnavailable {
            stage: refusal.stage.as_str().to_string(),
            required_tokens: refusal.required_tokens,
            available_tokens: refusal.available_tokens,
            profile_version: refusal.profile_version.clone(),
            missing: refusal
                .missing_part
                .map(|part| format!(", не поместилась часть {}", part.as_str()))
                .unwrap_or_default(),
            context_ledger_hash: refusal.context_ledger_hash.clone(),
        }
    }
}

/// Additional context supplied when a task continues an existing conversation.
#[derive(Debug, Default)]
pub struct ConversationExecutionContext {
    /// Authoritative accounting scope set by the Core task owner, independent of routing.
    pub(crate) dispatch_traffic_scope:
        evohime_local_storage::domains::receipts::DispatchTrafficScope,
    /// Preferred route hint already validated by the Core runtime.
    pub preferred_route_hint: Option<String>,
    /// Original project root for Hive tasks dispatched inside temporary worktrees.
    pub hive_project_root: Option<std::path::PathBuf>,
    /// Prior user and assistant messages in chronological order.
    pub history: Vec<ChatMessage>,
    /// 1-based continuation attempt number when executed inside a goal continuation loop.
    pub continuation_attempt: Option<u32>,
    /// Core-only handoff between attempts of this dispatch, never supplied by a model.
    pub(crate) delivery_checkpoint: Option<Arc<std::sync::Mutex<Option<DeliveryCheckpoint>>>>,
    /// Bounded research handoff within this dispatch; not persistent task authority.
    pub(crate) research_checkpoint: Option<Arc<std::sync::Mutex<Option<ResearchCheckpoint>>>>,
    /// When true, terminal `CoreEvent::TaskCompleted` / `CoreEvent::TaskFailed`
    /// emissions are deferred to the coordinating continuation loop.
    pub defer_completion_event: bool,
    /// When true and this attempt ends typed as `budget_exhausted`, the
    /// executor suppresses its own terminal `TaskCompleted` emission: the
    /// coordinating continuation loop may adopt one bounded automatic
    /// continuation and owns the single terminal event instead. The flag is
    /// only set for ordinary tasks whose dispatcher can actually adopt such a
    /// continuation; every other status still emits normally.
    pub(crate) defer_budget_exhausted_completion: bool,
    /// Per-attempt completion result shared with a deferred-event owner.
    pub(crate) completion_status: Option<Arc<std::sync::OnceLock<Option<&'static str>>>>,
    /// True when the dispatcher received a chat without a selected workspace.
    pub(crate) standalone_chat: bool,
    /// Optional conversation/chat identifier associated with this task.
    pub conversation_id: Option<String>,
    /// Optional immutable per-run binding for provider, model, and permission mode.
    pub session_binding: Option<crate::core_protocol::SessionBinding>,
    /// When true this run is an internal `run_agent` subagent: only the
    /// read-only tool allowlist is offered and writes stay denied.
    pub read_only_subagent: bool,
    /// Nesting depth of the current agent loop (`0` is the top-level task).
    ///
    /// `run_agent` refuses to start another subagent once the limit is reached,
    /// so a model cannot build an unbounded recursion chain.
    pub agent_depth: u32,
    /// Optional Hive child role assigned by `hive_delegate_agent`
    /// (e.g., `"researcher"`, `"planner"`, `"implementer"`, `"tester"`, `"reviewer"`, `"releaser"`).
    pub child_role: Option<String>,
    /// Optional explicit allowlist of tool names for a delegated Hive child agent.
    pub child_allowed_tools: Option<Vec<String>>,
    /// Workspace-relative file boundary for a scoped Hive implementer.
    pub child_scope: Option<String>,
    /// Optional parent permission session ID inherited by a delegated Hive child agent
    /// so one user approval covers the delegated steps in the same task.
    pub inherited_permission_session_id: Option<uuid::Uuid>,
    /// Optional human-readable plan summary shown in `ApprovalRequired` previews
    /// when a delegated child requests a protected action.
    pub child_plan_summary: Option<String>,
    /// Stable Hive project world identifier owning this task, when known.
    pub hive_project_id: Option<String>,
    /// Stable logical session used by context accounting and delegated Hive
    /// agent history. It stays the same across all task runs of one role agent;
    /// when absent the per-task id remains the session identity.
    pub context_session_id: Option<String>,
    /// When true the tool catalog is not narrowed by the current prompt, so the
    /// system prompt and tool schemas stay identical across every request of a
    /// delegated Hive agent session.
    pub stabilized_tool_catalog: bool,
    /// Matrix-owned attempt identity for an explicitly isolated benchmark run.
    pub(crate) benchmark_attempt: Option<BenchmarkAttemptScope>,
    /// Strict maximum number of tool-capable steps for a benchmark attempt.
    pub(crate) benchmark_max_steps: Option<usize>,
    /// Per-request output token cap for a benchmark attempt.
    pub(crate) benchmark_max_output_tokens: Option<u32>,
    /// Immutable, admitted manual-specialist transport selection, never model input.
    pub(crate) hive_specialist_execution: Option<HiveSpecialistExecutionPin>,
}

/// A Core-owned, immutable model gateway snapshot for an admitted Hive specialist.
///
/// This is a transport pin, not a specialist membership or execution receipt.
/// It deliberately supports only the already configured Hive route and exact
/// configured model. An owner-admission layer must validate the specialist
/// and project before constructing it. Credentials are retained only inside
/// the existing gateway and are never formatted here.
pub(crate) struct HiveSpecialistExecutionPin {
    gateway: Arc<ModelGateway>,
    pub(super) route: String,
    pub(super) model: String,
    pub(super) effort: Option<evohime_model_gateway::ReasoningEffort>,
    pub(super) assignment: Option<HiveSpecialistAssignmentContext>,
}

/// Verified owner instruction and immutable intended assignment.
pub(crate) struct HiveSpecialistAssignmentContext {
    pub(super) assignment: evohime_hive_contract::project_specialists::SpecialistAssignmentPin,
    pub(super) reservation:
        evohime_local_storage::hive_project_specialist_store::AssignmentReservation,
    /// Full ordered system guidance: registered project instruction first,
    /// specialist instruction second. No raw content enters audit metadata.
    pub(super) instruction: String,
    pub(super) instruction_digest: String,
    pub(super) registered_guidance: crate::hive_project_instruction::SpecialistProjectGuidance,
    pub(super) project_root: std::path::PathBuf,
    pub(super) project_policy_digest: String,
    pub(super) budget: SpecialistModelBudget,
}

struct SpecialistBudgetState {
    remaining_attempts: u32,
    remaining_bytes: usize,
}

/// One shared, conservative budget across primary calls and structured
/// reviews. Reserve before egress; failed or unknown calls consume the entire
/// reservation, and only measured successful output can return unused bytes.
pub(crate) struct SpecialistModelBudget {
    state: std::sync::Mutex<SpecialistBudgetState>,
}

pub(super) struct SpecialistBudgetPermit<'a> {
    owner: &'a SpecialistModelBudget,
    bytes: usize,
    pub(super) options: evohime_model_gateway::ChatRequestOptions,
}

impl SpecialistModelBudget {
    pub(super) fn new(max_attempts: u32, max_bytes: usize) -> Self {
        Self {
            state: std::sync::Mutex::new(SpecialistBudgetState {
                remaining_attempts: max_attempts,
                remaining_bytes: max_bytes,
            }),
        }
    }

    pub(super) fn reserve(
        &self,
        effort: Option<evohime_model_gateway::ReasoningEffort>,
        other_token_cap: Option<u32>,
    ) -> Result<SpecialistBudgetPermit<'_>, AgentRunError> {
        let mut state = self.state.lock().map_err(|_| {
            AgentRunError::Internal("hive_specialist_model_budget_unavailable".into())
        })?;
        // Reserve a fair positive share, so a failed review cannot spend
        // bytes budgeted for other attempts. A token cap is a provider request
        // limit; measured UTF-8 bytes are independently checked on return.
        if state.remaining_attempts == 0 || state.remaining_bytes < 4 {
            return Err(AgentRunError::Internal(
                "hive_specialist_model_budget_exhausted".into(),
            ));
        }
        let bytes = (state.remaining_bytes / state.remaining_attempts as usize)
            .max(4)
            .min(state.remaining_bytes);
        let token_cap = (bytes / 4).min(u32::MAX as usize) as u32;
        let token_cap = other_token_cap.map_or(token_cap, |cap| cap.min(token_cap));
        if token_cap == 0 {
            return Err(AgentRunError::Internal(
                "hive_specialist_model_budget_exhausted".into(),
            ));
        }
        state.remaining_attempts -= 1;
        state.remaining_bytes -= bytes;
        Ok(SpecialistBudgetPermit {
            owner: self,
            bytes,
            options: evohime_model_gateway::ChatRequestOptions {
                max_output_tokens: Some(token_cap),
                max_output_bytes: Some(bytes),
                max_retries: Some(0),
                reasoning_effort: effort,
                strict_single_attempt: true,
                defer_known_request_cooldown: false,
            },
        })
    }
}

impl SpecialistBudgetPermit<'_> {
    pub(super) fn complete(self, measured_bytes: usize) -> Result<(), AgentRunError> {
        let unused = self.bytes.checked_sub(measured_bytes).ok_or_else(|| {
            AgentRunError::Internal("hive_specialist_model_output_budget_exceeded".into())
        })?;
        let mut state = self.owner.state.lock().map_err(|_| {
            AgentRunError::Internal("hive_specialist_model_budget_unavailable".into())
        })?;
        state.remaining_bytes = state.remaining_bytes.saturating_add(unused);
        Ok(())
    }
}

impl std::fmt::Debug for HiveSpecialistExecutionPin {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HiveSpecialistExecutionPin")
            .field("route", &self.route)
            .field("model", &self.model)
            .field("effort", &self.effort)
            .finish_non_exhaustive()
    }
}

impl HiveSpecialistExecutionPin {
    pub(super) fn gateway_if_current(
        &self,
        current: Arc<ModelGateway>,
    ) -> Result<Arc<ModelGateway>, AgentRunError> {
        if !Arc::ptr_eq(&self.gateway, &current) {
            return Err(AgentRunError::Internal(
                "hive_specialist_gateway_changed".into(),
            ));
        }
        Ok(Arc::clone(&self.gateway))
    }

    pub(super) fn matches_response(&self, route: &str, model: &str) -> bool {
        self.route == route && self.model == model
    }
}

impl ConversationExecutionContext {
    /// Attaches a transport pin to a registered Hive child context only.
    ///
    /// The caller must first admit the exact specialist using the canonical
    /// project/member revisions. This helper grants no authority, and it
    /// never reads or changes the live gateway or model settings.
    /// Explicit effort is accepted only on adapters with strict single-attempt
    /// specialist budgets: compatibility resends cannot strip the parameter.
    /// No unsupported model effort normalization is permitted.
    pub fn with_hive_specialist_execution(
        mut self,
        gateway: Arc<ModelGateway>,
        route: &str,
        model: &str,
        effort: Option<evohime_model_gateway::ReasoningEffort>,
    ) -> Result<Self, AgentRunError> {
        if self.agent_depth != 1
            || self.child_role.as_deref().is_none_or(str::is_empty)
            || self.hive_project_id.as_deref().is_none_or(str::is_empty)
            || self.hive_project_root.is_none()
            || self.dispatch_traffic_scope
                != evohime_local_storage::domains::receipts::DispatchTrafficScope::Hive
            || self.preferred_route_hint.as_deref() != Some(route)
            || !matches!(route, "hive" | "hive_fallback")
            || model.is_empty()
            || gateway.route_model_name(route).ok() != Some(model)
            || self.hive_specialist_execution.is_some()
        {
            return Err(AgentRunError::Internal(
                "hive_specialist_execution_pin_invalid".into(),
            ));
        }
        if effort.is_some_and(|effort| {
            !gateway.route_provider_kind(route).is_ok_and(|provider| {
                specialist_reasoning_effort_supported(provider, model, effort)
            })
        }) {
            return Err(AgentRunError::Internal(
                "hive_specialist_effort_unavailable".into(),
            ));
        }
        self.hive_specialist_execution = Some(HiveSpecialistExecutionPin {
            gateway,
            route: route.to_owned(),
            model: model.to_owned(),
            effort,
            assignment: None,
        });
        Ok(self)
    }
}

/// Determines whether a specialist can request the exact configured effort
/// without changing model routing or using compatibility resends. The admitted
/// assignment always uses a strict single-attempt bounded request.
pub(crate) fn specialist_reasoning_effort_supported(
    provider: evohime_model_gateway::providers::ProviderKind,
    model: &str,
    effort: evohime_model_gateway::ReasoningEffort,
) -> bool {
    use evohime_model_gateway::providers::ProviderKind;
    matches!(
        provider,
        ProviderKind::LiteRouter | ProviderKind::OpenAICompatible | ProviderKind::OpenAIResponses
    ) && effort != evohime_model_gateway::ReasoningEffort::Off
        && effort.for_model(model) == effort
}

/// A positive publication receipt from the authorized Git tool, not from model text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConfirmedPublication {
    pub remote: String,
    pub repository: String,
    pub reference: String,
    pub revision: String,
}

/// A green snapshot of the exact observed workflow runs. Stable IDs and
/// update timestamps distinguish newly dispatched or rerun workflows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CiStability {
    pub runs: Vec<(u64, String, String)>,
    pub observed_at: std::time::Instant,
}

/// Private capability scoped to one live coordinator dispatch. Historical journal
/// records are not authority to restore a different dispatch after a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DeliveryCheckpoint {
    pub task_id: String,
    pub session_id: String,
    pub conversation_id: Option<String>,
    pub workspace: std::path::PathBuf,
    pub workspace_revision: String,
    pub publication: ConfirmedPublication,
    pub research_observations: usize,
    pub research_has_overview: bool,
    pub research_has_content: bool,
    pub research_has_search: bool,
    pub mutation_done: bool,
    pub commit_done: bool,
    pub verification_done: bool,
    pub verification_test_passed: bool,
    pub diff_check_passed: bool,
    pub ci_required: bool,
    pub release_required: bool,
    pub ci_confirmed: bool,
    pub ci_failed: bool,
    pub ci_observed_pending: bool,
    pub ci_stability: Option<CiStability>,
    pub release_confirmed: bool,
}

/// Historical, revision-bound observations, not proof of edits or permissions.
#[derive(Debug)]
pub(crate) struct ResearchCheckpoint {
    pub task_id: String,
    pub session_id: String,
    pub conversation_id: Option<String>,
    pub workspace: std::path::PathBuf,
    pub workspace_revision: String,
    pub evidence: crate::agent_evidence::EvidenceLedger,
    pub recovery_attempted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BenchmarkAttemptScope {
    /// Matrix run that owns the observed tool actions.
    pub run_id: String,
    /// Unique one-based attempt identity within that matrix run.
    pub attempt_id: String,
}

/// Coordinates one-shot user approvals for protected agent actions.
#[derive(Clone, Default)]
pub struct ApprovalCoordinator {
    pending: Arc<Mutex<HashMap<uuid::Uuid, oneshot::Sender<bool>>>>,
    approved: Arc<Mutex<HashMap<uuid::Uuid, bool>>>,
    resolved: Arc<Mutex<HashSet<uuid::Uuid>>>,
}

/// Process-wide state shared by the model's workflow tools and the IPC
/// workflow runtime. It keeps approvals coherent and background work bounded.
#[derive(Clone)]
pub struct WorkflowRuntimeState {
    pub(crate) approvals: Arc<crate::workflow_runtime::WorkflowApprovalRegistry>,
    pub(crate) tasks: Arc<crate::bounded_tasks::BoundedTaskGroup>,
}

impl WorkflowRuntimeState {
    /// Creates a fresh Core workflow state with the standard task bound.
    pub fn new() -> Self {
        Self {
            approvals: Arc::new(crate::workflow_runtime::WorkflowApprovalRegistry::new()),
            tasks: Arc::new(crate::bounded_tasks::BoundedTaskGroup::new(
                crate::bounded_tasks::DEFAULT_CAPACITY,
            )),
        }
    }
}

impl Default for WorkflowRuntimeState {
    fn default() -> Self {
        Self::new()
    }
}

/// Holds pending user decisions for model-route changes.
#[derive(Clone, Default)]
pub struct RoutingApprovalRegistry {
    pending: Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<bool>>>>,
}

pub struct RoutingApprovalWait<'a> {
    /// Task requesting the route change.
    pub task_id: &'a str,
    /// Run paused while route approval is pending.
    pub run_id: &'a str,
    /// Stable trace identifier used to resolve this approval.
    pub trace_id: &'a str,
    /// Route proposed for the continuation.
    pub route_id: &'a str,
    /// Maximum wait duration before treating the approval as denied.
    pub timeout_ms: u64,
    /// Event sink used to publish the pending approval projection.
    pub events: &'a EventSink,
    /// Cancellation signal for the waiting operation.
    pub cancellation: &'a CancellationToken,
}

impl RoutingApprovalRegistry {
    /// Publishes a pending route approval and waits for a decision, timeout, or cancellation.
    pub async fn wait_for_decision(
        &self,
        wait: RoutingApprovalWait<'_>,
    ) -> Result<bool, AgentRunError> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        self.pending
            .lock()
            .await
            .insert(wait.trace_id.to_owned(), sender);
        let expires_at_ms = task_memory::now_millis().saturating_add(wait.timeout_ms);
        let _ = wait
            .events
            .send(CoreEvent::PendingRoutingApproval {
                task_id: wait.task_id.to_owned(),
                trace_id: wait.trace_id.to_owned(),
                run_id: wait.run_id.to_owned(),
                route_id: wait.route_id.to_owned(),
                expires_at_ms,
            })
            .await;
        let outcome = tokio::select! {
            _ = wait.cancellation.cancelled() => Err(AgentRunError::Cancelled),
            result = tokio::time::timeout(std::time::Duration::from_millis(wait.timeout_ms.max(1)), receiver) =>
                Ok(result.ok().and_then(Result::ok).unwrap_or(false)),
        };
        self.pending.lock().await.remove(wait.trace_id);
        outcome
    }

    /// Resolves a pending route approval by trace identifier.
    pub async fn resolve(&self, trace_id: &str, approve: bool) -> Result<bool, String> {
        let sender = self
            .pending
            .lock()
            .await
            .remove(trace_id)
            .ok_or_else(|| "routing approval is unknown or expired".to_owned())?;
        sender
            .send(approve)
            .map_err(|_| "routing approval is no longer pending".to_owned())?;
        Ok(true)
    }
}

impl ApprovalCoordinator {
    /// Registers an approval identifier and returns the receiver for its decision.
    pub async fn register(&self, approval_id: uuid::Uuid) -> oneshot::Receiver<bool> {
        let (sender, receiver) = oneshot::channel();
        self.pending.lock().await.insert(approval_id, sender);
        receiver
    }

    /// Resolves a pending approval or records an early decision for later consumption.
    pub async fn resolve(&self, approval_id: uuid::Uuid, granted: bool) -> bool {
        if let Some(sender) = self.pending.lock().await.remove(&approval_id) {
            let delivered = sender.send(granted).is_ok();
            self.resolved.lock().await.insert(approval_id);
            return delivered;
        }

        let mut resolved = self.resolved.lock().await;
        if !resolved.insert(approval_id) {
            return false;
        }
        self.approved.lock().await.insert(approval_id, granted);
        true
    }

    /// Consumes and removes a recorded approval decision, returning `false` if none was granted.
    pub async fn consume_approved(&self, approval_id: uuid::Uuid) -> bool {
        self.approved
            .lock()
            .await
            .remove(&approval_id)
            .unwrap_or(false)
    }
}

/// Executes agent tasks with cancellation and event reporting.
pub trait TaskExecutor: Send + Sync {
    /// Reconciles durable auxiliary memory extraction work at process startup.
    /// Executors without that subsystem have nothing to recover.
    fn recover_memory_extractions(&self, events: EventSink) -> BoxFuture<'static, ()> {
        let _ = events;
        Box::pin(async {})
    }

    /// Executes a task using the implementation's default workspace behavior.
    fn execute(
        &self,
        task_id: String,
        prompt: String,
        cancellation: CancellationToken,
        events: EventSink,
    ) -> BoxFuture<'static, Result<String, AgentRunError>>;

    /// Executes a task rooted in the supplied workspace directory.
    fn execute_in_workspace(
        &self,
        task_id: String,
        prompt: String,
        workspace_root: PathBuf,
        cancellation: CancellationToken,
        events: EventSink,
    ) -> BoxFuture<'static, Result<String, AgentRunError>> {
        let _ = workspace_root;
        self.execute(task_id, prompt, cancellation, events)
    }

    /// Executes a task in a workspace while supplying an optional preferred-route hint.
    fn execute_in_workspace_with_routing_hint(
        &self,
        task_id: String,
        prompt: String,
        workspace_root: PathBuf,
        preferred_route_hint: Option<String>,
        cancellation: CancellationToken,
        events: EventSink,
    ) -> BoxFuture<'static, Result<String, AgentRunError>> {
        let _ = preferred_route_hint;
        self.execute_in_workspace(task_id, prompt, workspace_root, cancellation, events)
    }

    /// Executes a chat task with prior user and assistant messages available
    /// as role-preserving model context.
    fn execute_in_conversation(
        &self,
        task_id: String,
        prompt: String,
        workspace_root: PathBuf,
        context: ConversationExecutionContext,
        cancellation: CancellationToken,
        events: EventSink,
    ) -> BoxFuture<'static, Result<String, AgentRunError>> {
        self.execute_in_workspace_with_routing_hint(
            task_id,
            prompt,
            workspace_root,
            context.preferred_route_hint,
            cancellation,
            events,
        )
    }

    /// Validates and resolves an optional `(provider, profile_id)` session binding.
    fn resolve_session_route(
        &self,
        _provider: Option<&str>,
        _profile_id: Option<&str>,
    ) -> Result<Option<String>, String> {
        Ok(None)
    }

    /// Evaluates a continuation gate; implementations without gate support report unavailable.
    fn execute_continuation_gate(
        &self,
        gate: crate::continuation::GateV1,
        task_id: String,
        workspace_root: PathBuf,
        cancellation: CancellationToken,
    ) -> BoxFuture<'static, crate::continuation::GateOutcome> {
        let _ = (gate, task_id, workspace_root, cancellation);
        Box::pin(async {
            crate::continuation::GateOutcome::Unavailable {
                code: "gate_executor_unavailable".into(),
            }
        })
    }

    /// Ambient-извлечение по закрытому эпизоду (04.6).
    ///
    /// Отдельный вход, а не задача: у эпизода нет ни промпта, ни воркспейса,
    /// ни отменяемого хода, и притворяться, будто есть, значило бы сломать
    /// смысл `user_asserted` в policy. Исполнитель без модели ничего не
    /// делает — это не ошибка, а отсутствие извлекателя.
    fn extract_ambient_memory(
        &self,
        episode_id: String,
        events: EventSink,
    ) -> BoxFuture<'static, ()> {
        let _ = (episode_id, events);
        Box::pin(async {})
    }
}

/// Runs a single model request and streams redacted output through Core events.
pub struct ModelAgent {
    gateway: Arc<ModelGateway>,
}

impl ModelAgent {
    /// Creates a model-only agent using the supplied model gateway.
    pub fn new(gateway: Arc<ModelGateway>) -> Self {
        Self { gateway }
    }

    /// Runs one prompt without an external cancellation signal.
    pub async fn run_once(
        &self,
        task_id: impl Into<String>,
        prompt: impl Into<String>,
        events: &EventSink,
    ) -> Result<String, AgentRunError> {
        self.run_once_with_cancellation(task_id, prompt, events, CancellationToken::new())
            .await
    }

    async fn run_once_with_cancellation(
        &self,
        task_id: impl Into<String>,
        prompt: impl Into<String>,
        events: &EventSink,
        cancellation: CancellationToken,
    ) -> Result<String, AgentRunError> {
        let task_id = task_id.into();
        let messages = [
            ChatMessage::text(ChatRole::System, AGENT_IDENTITY_PROMPT),
            ChatMessage::text(ChatRole::User, prompt),
        ];
        let content_privacy = messages
            .iter()
            .map(|message| {
                sensitive_data_guardrails::classify_text_chunked(&message.content)
                    .map(|summary| sensitive_data_guardrails::required_privacy(&summary))
                    .map_err(|err| match err {
                        sensitive_data_guardrails::GuardrailError::InputTooLarge => {
                            AgentRunError::Provider(ProviderError::Api(
                                "egress_payload_too_large".into(),
                            ))
                        }
                        _ => AgentRunError::Internal("egress_guardrail_unavailable".into()),
                    })
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .max()
            .unwrap_or(PrivacyClass::Public);
        let provider_messages = messages
            .iter()
            .map(|message| {
                let mut message = message.clone();
                message.content = redact_boundary_text("model", &message.content)
                    .map_err(|_| AgentRunError::Internal("sensitive_data_blocked".into()))?;
                Ok(message)
            })
            .collect::<Result<Vec<_>, AgentRunError>>()?;
        let mut stream = self.gateway.stream_chat_with_policy(
            RoutingMode::Balanced,
            &RoutingRequest {
                required_capabilities: vec!["chat".into()],
                max_cost_micros_per_1k_tokens: None,
                max_latency_ms: None,
                required_privacy: PrivacyClass::Internal.max(content_privacy),
                allow_fallback: true,
                preferred_route: None,
                task_class: None,
                offline: false,
                allow_cloud: true,
                estimated_input_tokens: 0,
                quality_delta: 0.05,
            },
            &provider_messages,
        )?;
        let mut final_message = String::new();
        let mut emitted = String::new();
        let mut pending_markup = false;
        let mut redactor = sensitive_data_guardrails::StreamingRedactor::new(
            sensitive_data_guardrails::default_policy("stream"),
        );
        while let Some(item) = tokio::select! {
            _ = cancellation.cancelled() => return Err(AgentRunError::Cancelled),
            item = stream.next() => item,
        } {
            match item? {
                evohime_model_gateway::ChatStreamItem::Delta(content) => {
                    let result = redactor
                        .push_chunk(&content)
                        .map_err(|_| AgentRunError::Internal("sensitive_data_blocked".into()))?;
                    if !result.value.is_empty() {
                        final_message.push_str(&result.value);
                        pending_markup |=
                            result.value.chars().any(|c| matches!(c, '<' | '`' | '{'))
                                || evohime_model_adapters::legacy_parser::parse_plain_tool_call(
                                    &result.value,
                                    0,
                                )
                                .is_some();
                        if !pending_markup {
                            emitted.push_str(&result.value);
                            let _ = events
                                .send(CoreEvent::AssistantDelta {
                                    task_id: task_id.clone(),
                                    content: result.value,
                                })
                                .await;
                        }
                    }
                }
                evohime_model_gateway::ChatStreamItem::Thinking(_)
                | evohime_model_gateway::ChatStreamItem::Usage(_) => {}
            }
        }
        let result = redactor
            .finish()
            .map_err(|_| AgentRunError::Internal("sensitive_data_blocked".into()))?;
        if !result.value.is_empty() {
            pending_markup |= result.value.chars().any(|c| matches!(c, '<' | '`' | '{'));
            final_message.push_str(&result.value);
        }
        // Hold markup and its following chunks until the complete marker can
        // be checked, including markers split across provider chunks.
        let final_message = if pending_markup {
            execution::clean_final_agent_text(&final_message)
        } else {
            final_message
        };
        if let Some(tail) = final_message
            .strip_prefix(&emitted)
            .filter(|tail| !tail.is_empty())
        {
            let _ = events
                .send(CoreEvent::AssistantDelta {
                    task_id: task_id.clone(),
                    content: tail.to_owned(),
                })
                .await;
        }
        let _ = events
            .send(CoreEvent::TaskCompleted {
                task_id,
                final_message: final_message.clone(),
                terminal_status: None,
            })
            .await;
        Ok(final_message)
    }
}

impl TaskExecutor for ModelAgent {
    fn execute(
        &self,
        task_id: String,
        prompt: String,
        cancellation: CancellationToken,
        events: EventSink,
    ) -> BoxFuture<'static, Result<String, AgentRunError>> {
        let agent = Self {
            gateway: Arc::clone(&self.gateway),
        };
        Box::pin(async move {
            agent
                .run_once_with_cancellation(task_id, prompt, &events, cancellation)
                .await
        })
    }
}

/// Model the shell picked for the next request.
///
/// The gateway resolves the model per call, so a selection takes effect on the
/// following request without rebuilding the gateway or restarting Core. An
/// empty value means "whatever the route is configured with".
#[derive(Clone, Default)]
pub struct SelectedModel(Arc<std::sync::RwLock<Option<Arc<str>>>>);

impl SelectedModel {
    /// Selects a model for the next request; blank input clears the selection.
    pub fn set(&self, model: &str) {
        if let Ok(mut current) = self.0.write() {
            *current = (!model.trim().is_empty()).then(|| Arc::<str>::from(model.trim()));
        }
    }

    /// Returns the current model selection, if one is set.
    pub fn get(&self) -> Option<Arc<str>> {
        self.0.read().ok().and_then(|value| value.clone())
    }
}

/// The Codex CLI model selected by the shell for upcoming Codex tasks.
#[derive(Clone, Default)]
pub struct SelectedCodexModel(Arc<std::sync::RwLock<Option<Arc<str>>>>);

impl SelectedCodexModel {
    /// Selects a Codex CLI model; blank input clears the selection.
    pub fn set(&self, model: &str) {
        if let Ok(mut current) = self.0.write() {
            *current = (!model.trim().is_empty()).then(|| Arc::<str>::from(model.trim()));
        }
    }

    /// Returns the currently selected Codex CLI model, if any.
    pub fn get(&self) -> Option<Arc<str>> {
        self.0.read().ok().and_then(|value| value.clone())
    }
}

pub(crate) fn codex_model_for_task(
    session_binding: Option<&crate::core_protocol::SessionBinding>,
    selected: &SelectedCodexModel,
) -> Option<Arc<str>> {
    session_binding
        .and_then(|binding| binding.model.as_deref())
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(Arc::<str>::from)
        .or_else(|| selected.get())
}

#[cfg(test)]
mod codex_model_binding_tests {
    use super::{codex_model_for_task, SelectedCodexModel};
    use crate::core_protocol::SessionBinding;

    #[test]
    fn each_chat_keeps_its_codex_model_across_global_changes() {
        let selected = SelectedCodexModel::default();
        selected.set("global-default");
        let chat_a = SessionBinding {
            model: Some("chat-a-model".into()),
            ..Default::default()
        };
        let chat_b = SessionBinding {
            model: Some("chat-b-model".into()),
            ..Default::default()
        };

        assert_eq!(
            codex_model_for_task(Some(&chat_a), &selected).as_deref(),
            Some("chat-a-model")
        );
        assert_eq!(
            codex_model_for_task(Some(&chat_b), &selected).as_deref(),
            Some("chat-b-model")
        );

        selected.set("new-global-default");
        assert_eq!(
            codex_model_for_task(Some(&chat_a), &selected).as_deref(),
            Some("chat-a-model")
        );
        assert_eq!(
            codex_model_for_task(None, &selected).as_deref(),
            Some("new-global-default")
        );
    }
}

/// Executes an explicitly selected coding task through the user's authenticated
/// Codex CLI. The Core owns the workspace boundary and task lifecycle; the CLI
/// is only a bounded child process and never becomes an API provider.
pub(crate) async fn run_codex_cli(
    task_id: String,
    prompt: String,
    workspace_root: PathBuf,
    selected_model: Option<Arc<str>>,
    cancellation: CancellationToken,
    events: EventSink,
) -> Result<String, AgentRunError> {
    const MAX_PROMPT_BYTES: usize = 128 * 1024;
    if prompt.len() > MAX_PROMPT_BYTES {
        return Err(AgentRunError::Internal(
            "codex_cli: prompt exceeds 128 KiB".into(),
        ));
    }
    let model = selected_model.unwrap_or_default();
    if model.trim().is_empty() {
        return Err(AgentRunError::Internal(
            "codex_cli: no selected model".into(),
        ));
    }

    let _ = events
        .send(CoreEvent::ToolStarted {
            task_id: task_id.clone(),
            tool_name: "codex.execute".into(),
            arguments: String::new(),
        })
        .await;
    let _ = events
        .send(CoreEvent::ToolOutput {
            task_id: task_id.clone(),
            tool_name: "codex.execute".into(),
            output: "Codex CLI запущен, выполняю задачу…".into(),
        })
        .await;
    let executable = resolve_codex_executable();
    let mut command = tokio::process::Command::new(executable);
    command
        .args([
            "exec",
            "--json",
            "--approve-for-me",
            "--model",
            model.trim(),
        ])
        .arg(&prompt)
        .current_dir(&workspace_root)
        .env_clear();
    for name in [
        "PATH",
        "USERPROFILE",
        "HOME",
        "HOMEDRIVE",
        "HOMEPATH",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "SystemRoot",
        "WINDIR",
        "ComSpec",
        "TEMP",
        "TMP",
        "CODEX_HOME",
    ] {
        if let Ok(value) = std::env::var(name) {
            command.env(name, value);
        }
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| AgentRunError::Internal(format!("codex_cli unavailable: {error}")))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AgentRunError::Internal("codex_cli stdout unavailable".into()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| AgentRunError::Internal("codex_cli stderr unavailable".into()))?;
    // Both pipes must be drained concurrently, but they do not need separate
    // scheduler tasks: join! keeps the reads cooperative within this task.
    let stdout = stream_codex_output(stdout, events.clone(), task_id.clone(), true);
    let stderr = stream_codex_output(stderr, events.clone(), task_id.clone(), false);
    let process = async {
        let (status, stdout, stderr) = tokio::join!(child.wait(), stdout, stderr);
        let status = status.map_err(|error| {
            AgentRunError::Internal(format!("codex_cli process failed: {error}"))
        })?;
        let mut combined = stdout;
        combined.extend_from_slice(&stderr);
        Ok::<_, AgentRunError>((status, combined))
    };
    let (status, combined) = tokio::select! {
        _ = cancellation.cancelled() => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Err(AgentRunError::Cancelled);
        }
        output = process => output?,
    };
    if combined.len() > CODEX_MAX_OUTPUT_BYTES {
        return Err(AgentRunError::Internal(
            "codex_cli: output limit exceeded".into(),
        ));
    }
    let text = String::from_utf8_lossy(&combined).into_owned();
    if !status.success() {
        return Err(AgentRunError::Internal(format!(
            "codex_cli exited with {}: {}",
            status,
            text.trim()
        )));
    }
    Ok(text)
}

pub(crate) async fn stream_codex_output<R>(
    mut reader: R,
    events: EventSink,
    task_id: String,
    parse_agent_messages: bool,
) -> Vec<u8>
where
    R: tokio::io::AsyncRead + Unpin,
{
    const CHUNK_BYTES: usize = 16 * 1024;
    let mut output = Vec::new();
    let mut line_buffer = String::new();
    let mut chunk = vec![0_u8; CHUNK_BYTES];
    while let Ok(read) = tokio::io::AsyncReadExt::read(&mut reader, &mut chunk).await {
        if read == 0 {
            break;
        }
        if output.len() <= CODEX_MAX_OUTPUT_BYTES {
            let remaining = CODEX_MAX_OUTPUT_BYTES + 1 - output.len();
            output.extend_from_slice(&chunk[..read.min(remaining)]);
        }
        let _ = events
            .send(CoreEvent::ToolOutput {
                task_id: task_id.clone(),
                tool_name: "codex.execute".into(),
                output: String::from_utf8_lossy(&chunk[..read]).into_owned(),
            })
            .await;
        if parse_agent_messages {
            line_buffer.push_str(&String::from_utf8_lossy(&chunk[..read]));
            if line_buffer.len() > CODEX_MAX_LINE_BUFFER_BYTES {
                line_buffer.clear();
            }
            emit_codex_events(&mut line_buffer, &events, &task_id).await;
        }
    }
    if parse_agent_messages {
        emit_codex_events(&mut line_buffer, &events, &task_id).await;
    }
    output
}

/// Projects Codex CLI's JSONL into the normal Core transcript stream. Raw CLI
/// output remains available in the trace, while the chat receives real command
/// activities and separate assistant messages in their original order.
pub(crate) async fn emit_codex_events(buffer: &mut String, events: &EventSink, task_id: &str) {
    while let Some(newline) = buffer.find('\n') {
        let line = buffer[..newline].trim();
        emit_codex_event(line, events, task_id).await;
        buffer.drain(..=newline);
    }
}

pub(crate) async fn emit_codex_event(line: &str, events: &EventSink, task_id: &str) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
        return;
    };
    let event_type = value.get("type").and_then(serde_json::Value::as_str);
    let Some(item) = value.get("item").and_then(serde_json::Value::as_object) else {
        return;
    };
    match (
        event_type,
        item.get("type").and_then(serde_json::Value::as_str),
    ) {
        (Some("item.started"), Some("command_execution")) => {
            if let Some(command) = item.get("command").and_then(serde_json::Value::as_str) {
                let _ = events
                    .send(CoreEvent::ToolStarted {
                        task_id: task_id.to_string(),
                        tool_name: codex_command_tool_name(command),
                        arguments: command.to_string(),
                    })
                    .await;
            }
        }
        (Some("item.completed"), Some("command_execution")) => {
            let command = item
                .get("command")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let output = item
                .get("aggregated_output")
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.is_empty())
                .unwrap_or(command);
            let output = if command.is_empty() || output == command {
                output.to_string()
            } else {
                format!("{command}\n{output}")
            };
            let _ = events
                .send(CoreEvent::ToolOutput {
                    task_id: task_id.to_string(),
                    tool_name: codex_command_tool_name(command),
                    output,
                })
                .await;
        }
        (Some("item.completed"), Some("agent_message")) => {
            if let Some(text) = item
                .get("text")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                let _ = events
                    .send(CoreEvent::AssistantDelta {
                        task_id: task_id.to_string(),
                        content: execution::clean_final_agent_text(text),
                    })
                    .await;
            }
        }
        _ => {}
    }
}

pub(crate) fn codex_command_tool_name(command: &str) -> String {
    let compact = command.split_whitespace().collect::<Vec<_>>().join(" ");
    let compact = if compact.len() > 240 {
        format!("{}…", &compact[..237])
    } else {
        compact
    };
    format!("bash: {compact}")
}

pub(crate) fn resolve_codex_executable() -> PathBuf {
    if let Ok(value) = std::env::var("CODEX_EXECUTABLE") {
        let path = PathBuf::from(value);
        if path.is_absolute() && path.is_file() {
            return path;
        }
    }
    if let Ok(app_data) = std::env::var("APPDATA") {
        let bundled = PathBuf::from(&app_data).join(
            "npm/node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe",
        );
        if bundled.is_file() {
            return bundled;
        }
        let path = PathBuf::from(app_data).join("npm/codex.cmd");
        if path.is_file() {
            return path;
        }
    }
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let path = PathBuf::from(local_app_data).join("Programs/OpenAI/Codex/bin/codex.exe");
        if path.is_file() {
            return path;
        }
    }
    PathBuf::from("codex")
}

pub(crate) fn effective_model_name(gateway_model: &str, selected_model: Option<&str>) -> String {
    selected_model
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .unwrap_or(gateway_model)
        .to_owned()
}

pub(crate) struct CoreReceiptSigner(pub(crate) Arc<ReceiptKeyManager>);

impl ReceiptSigner for CoreReceiptSigner {
    fn key_id(&self) -> Result<String, ReceiptRuntimeError> {
        self.0
            .load_signer()
            .map(|(metadata, _)| metadata.key_id)
            .map_err(|_| ReceiptRuntimeError::SignerUnavailable)
    }

    fn sign_payload_hash(&self, payload_hash: &str) -> Result<String, ReceiptRuntimeError> {
        self.0
            .sign_payload_hash(payload_hash)
            .map(|(_, signature)| signature)
            .map_err(|_| ReceiptRuntimeError::SignerUnavailable)
    }
}

impl evohime_local_storage::domains::receipts::ProvenanceBundleSigner for CoreReceiptSigner {
    fn key_id(&self) -> String {
        // Export callers already run after receipt-key startup. The trait is
        // synchronous, so keep a bounded owned fallback for diagnostics.
        match self.0.load_signer().map(|(metadata, _)| metadata.key_id) {
            Ok(key_id) => key_id,
            Err(error) => {
                tracing::warn!(%error, "receipt signer key id unavailable");
                "unknown".into()
            }
        }
    }

    fn sign_manifest_digest(
        &self,
        digest: &[u8],
    ) -> Result<Vec<u8>, evohime_local_storage::domains::receipts::ModelProvenanceError> {
        let digest_hex = digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let (_, signature) = self.0.sign_payload_hash(&digest_hex).map_err(|error| {
            evohime_local_storage::domains::receipts::ModelProvenanceError::CommitFailed(
                error.to_string(),
            )
        })?;
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(signature)
            .map_err(|error| {
                evohime_local_storage::domains::receipts::ModelProvenanceError::CommitFailed(
                    error.to_string(),
                )
            })
    }

    fn public_key_hex(&self) -> Option<String> {
        let transition = self.0.load_history().ok()?.last()?.new_public_key.clone();
        let public = evohime_receipts::key_lifecycle::public_key_bytes(&transition).ok()?;
        Some(public.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    fn key_history_jsonl(
        &self,
    ) -> Result<Vec<u8>, evohime_local_storage::domains::receipts::ModelProvenanceError> {
        let mut output = Vec::new();
        for transition in self.0.load_history().map_err(|error| {
            evohime_local_storage::domains::receipts::ModelProvenanceError::CommitFailed(
                error.to_string(),
            )
        })? {
            output.extend(serde_json::to_vec(&transition)?);
            output.push(b'\n');
        }
        Ok(output)
    }
}

/// Process-wide slot holding the active [`ModelGateway`] so new tasks pick up
/// updated provider settings without interrupting already-running tasks.
pub type SharedModelGateway = Arc<std::sync::RwLock<Arc<ModelGateway>>>;

/// Coordinates model calls and tool execution under Core policy and approval controls.
pub struct ToolAgent {
    gateway: Arc<ModelGateway>,
    gateway_slot: Option<SharedModelGateway>,
    tools: Arc<ToolRegistry>,
    max_iterations: usize,
    approvals: ApprovalCoordinator,
    routing_approvals: Option<RoutingApprovalRegistry>,
    journal: Option<EventJournal>,
    selected_model: SelectedModel,
    selected_codex_model: SelectedCodexModel,
    receipt_keys: Option<Arc<ReceiptKeyManager>>,
    /// Per-workspace rate limit, token budget and circuit breaker for memory
    /// extraction. Shared across turns because the limits are hourly.
    extraction_guard: Arc<Mutex<crate::memory_extraction::ExtractionGuard>>,
    /// One cancellation-safe lease shared by dialog and ambient extraction.
    extraction_lease: Arc<std::sync::atomic::AtomicBool>,
    /// Потолок и счётчики ограниченной проактивности (04.7).
    ///
    /// `None` означает, что в этой сборке проактивности нет вовсе: предложение
    /// не создаётся, а не создаётся «без потолка».
    proactivity: Option<crate::ambient_registry::AmbientProactivityRegistry>,
    workflow_registry: Arc<crate::workflow_registry::WorkflowRegistry>,
    workflow_state: Arc<WorkflowRuntimeState>,
    /// Реестр сервисных модулей для процессного делегирования планирования
    /// workflow-узлов (план 203.5). `None` означает деградацию: узлы с
    /// сервисной логикой честно помечаются unavailable-ошибкой.
    module_registry: Option<crate::module_registry::ModuleRegistry>,
    /// Evidence shared only by delegates of the same Queen run.
    hive_delivery: Option<Arc<hive_delegation::HiveDelivery>>,
    /// Best-effort file-access presentation binding for a delegated Hive child.
    /// Empty for ordinary runs; never blocks a tool on visual delivery.
    hive_child_file_gate: Arc<super::core_agent::hive_delegation::HiveChildPulseGate>,
    /// Process-local adaptive tool catalog selection cache (keyed by registry,
    /// policy, grant, query, and limit hashes).
    selection_cache: Arc<std::sync::Mutex<adaptive_tool_catalog::SelectionCache>>,
    /// Explicit matrix identity for the isolated benchmark tool dispatcher.
    pub(crate) benchmark_attempt: Option<BenchmarkAttemptScope>,
    /// One bounded model step owned by a claimed synthetic turn.
    pub(crate) scenario_simulation:
        Option<Arc<crate::tool_simulation_runtime::scenario::runtime_adapter::ScenarioStep>>,
}

/// Жёсткий предел циклов `model -> tool` для одной задачи.
/// Maximum model-to-tool iterations allowed in one autonomous task. Core makes
/// one extra tool-free call after this budget to guarantee a final answer.
pub(crate) const DEFAULT_TOOL_ITERATIONS: usize = 32;

struct ProvenancedModelResult {
    result: evohime_model_gateway::PolicyChatResult,
    request_id: Option<String>,
    request_envelope_hash: Option<String>,
    response_id: Option<String>,
}

struct ReceiptApprovalInput<'a> {
    task_id: &'a str,
    tool: &'a str,
    permission: &'a str,
    scope: &'a str,
    input: &'a serde_json::Value,
    preview: &'a evohime_permissions::ApprovalPreview,
    approval_id: Uuid,
}

struct ReceiptClaimInput<'a> {
    task_id: &'a str,
    tool: &'a str,
    permission: &'a str,
    permission_value: evohime_permissions::Permission,
    scope: &'a str,
    input: &'a serde_json::Value,
    preview: &'a evohime_permissions::ApprovalPreview,
    approval_id: Uuid,
}

struct ReceiptRefuseInput<'a> {
    task_id: &'a str,
    tool: &'a str,
    permission: &'a str,
    scope: &'a str,
    input: &'a serde_json::Value,
    preview: &'a evohime_permissions::ApprovalPreview,
    approval_id: Uuid,
    code: &'a str,
}

struct AssembleModelContextInput<'a> {
    runtime: &'a mut context_budget::ContextRuntime,
    task_id: &'a str,
    session_id: &'a str,
    continuation_attempt: Option<u32>,
    iteration: usize,
    messages: &'a [ChatMessage],
    specs: &'a [ToolSpec],
    /// Prompt текущей задачи для intent router; история диалога его не заменяет.
    intent_prompt: &'a str,
    /// Permission preflight разрешил mutation-инструменты без approval: шаг
    /// обязан принять их в loadout независимо от формулировки prompt.
    mutation_authorized: bool,
    selected_model: Option<&'a str>,
    route_provider: Option<&'a str>,
    route_default_model: Option<&'a str>,
}

struct CallModelInput<'a> {
    gateway: &'a ModelGateway,
    traffic_scope: evohime_local_storage::domains::receipts::DispatchTrafficScope,
    task_id: &'a str,
    messages: &'a [ChatMessage],
    specs: &'a [ToolSpec],
    source_refs: &'a [evohime_model_provenance::SourceRef],
    workspace_root: &'a std::path::Path,
    ledger: &'a evohime_context_budget::ledger::ContextLedgerEntry,
    config: &'a ProviderResilienceConfig,
    preferred_route: Option<&'a str>,
    task_class: Option<&'a str>,
    preselected_strategy: Option<&'a crate::prompt_strategy::PromptStrategyProfile>,
    estimated_input_tokens: u32,
    sample_index: Option<u8>,
    total_token_budget: u32,
    max_output_tokens: Option<u32>,
    route_pin: Option<&'a str>,
    selected_model: Option<&'a str>,
    reasoning_effort: Option<evohime_model_gateway::ReasoningEffort>,
    required_specialist_instruction: Option<&'a str>,
    specialist_budget: Option<&'a SpecialistModelBudget>,
    specialist_assignment: Option<&'a HiveSpecialistAssignmentContext>,
}

pub(crate) struct ModelRequestEnvelopeInput<'a> {
    logical_request_id: &'a str,
    request_id: String,
    attempt: u32,
    parent_request_id: Option<String>,
    previous_request_hash: Option<String>,
    ledger: &'a evohime_context_budget::ledger::ContextLedgerEntry,
    messages: &'a [ChatMessage],
    specs: &'a [ToolSpec],
    source_refs: &'a [evohime_model_provenance::SourceRef],
    max_output_tokens: Option<u32>,
    route_snapshot_hash: &'a str,
    request_kind: evohime_model_provenance::RequestKind,
}

pub(crate) fn model_request_envelope(
    input: ModelRequestEnvelopeInput<'_>,
) -> Result<evohime_model_provenance::ModelRequestEnvelopeV1, String> {
    let original_system_prompt = input
        .messages
        .iter()
        .find(|message| message.role == ChatRole::System)
        .map(|message| message.content.clone())
        .unwrap_or_default();
    let messages = project_messages_for_provenance(input.messages);
    let tools = input
        .specs
        .iter()
        .map(|spec| evohime_model_provenance::ToolSchema {
            name: spec.function.name.clone(),
            description: spec.function.description.clone(),
            input_schema: spec.function.parameters.clone(),
        })
        .collect::<Vec<_>>();
    let selected_ids = input
        .ledger
        .selected_items
        .iter()
        .map(|item| item.id.clone());
    let dropped = input
        .ledger
        .dropped_items
        .iter()
        .map(|item| (item.id.clone(), item.drop_reason.as_str().to_string()));
    let mut summaries = input
        .ledger
        .compression
        .iter()
        .map(|record| (record.summary_id.clone(), Vec::new()))
        .collect::<Vec<_>>();
    if !input.source_refs.is_empty() {
        summaries.push(("workspace:evidence".into(), input.source_refs.to_vec()));
    }
    let projection = evohime_model_provenance::ContextProjection::from_ledger_parts(
        input.ledger.id.clone(),
        input.ledger.context_ledger_hash.clone(),
        selected_ids,
        summaries,
        dropped,
    )
    .map_err(|error| error.to_string())?;
    Ok(evohime_model_provenance::ModelRequestEnvelopeV1 {
        version: evohime_model_provenance::CONTRACT_VERSION,
        request_id: input.request_id,
        logical_request_id: input.logical_request_id.to_string(),
        attempt: input.attempt,
        parent_request_id: input.parent_request_id,
        ledger_id: input.ledger.id.clone(),
        request_kind: input.request_kind,
        provider: input.ledger.provider.clone(),
        model: input.ledger.model.clone(),
        route_snapshot_hash: input.route_snapshot_hash.to_owned(),
        policy_snapshot_hash: input.route_snapshot_hash.to_owned(),
        route_policy_hash_shared: true,
        system_prompt: evohime_model_provenance::OMITTED_SYSTEM_PROMPT_MARKER.into(),
        omitted_system_prompt_hash: Some(hex::encode(sha2::Sha256::digest(
            original_system_prompt.as_bytes(),
        ))),
        messages,
        tools,
        model_parameters: evohime_model_provenance::ModelParameters {
            temperature: None,
            top_p: None,
            max_output_tokens: input.max_output_tokens,
            reasoning_mode: None,
            provider_options: serde_json::Map::new(),
        },
        context_projection: projection,
        previous_request_hash: input.previous_request_hash,
    })
}

fn project_messages_for_provenance(
    messages: &[ChatMessage],
) -> Vec<evohime_model_provenance::ModelMessage> {
    messages
        .iter()
        .filter(|message| message.role != ChatRole::System)
        .map(|message| {
            evohime_model_provenance::ModelMessage::redacted_content(
                message.role.as_str(),
                &message.content,
            )
        })
        .collect::<Vec<_>>()
}

#[cfg(test)]
mod strategy_provenance_projection_tests {
    use super::*;

    #[test]
    fn dispatch_scope_is_explicit_and_independent_of_route_preferences() {
        use evohime_local_storage::domains::receipts::DispatchTrafficScope;
        let ordinary = ConversationExecutionContext {
            preferred_route_hint: Some("hive".into()),
            session_binding: Some(crate::SessionBinding {
                provider: Some("hive".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(ordinary.dispatch_traffic_scope, DispatchTrafficScope::Chat);
        let hive_owned = ConversationExecutionContext {
            dispatch_traffic_scope: DispatchTrafficScope::Hive,
            preferred_route_hint: Some("cloud".into()),
            ..Default::default()
        };
        assert_eq!(
            hive_owned.dispatch_traffic_scope,
            DispatchTrafficScope::Hive
        );
    }

    #[test]
    fn all_request_message_bodies_are_omitted_from_provenance() {
        let example = "Approved examples\nExample 1: private reusable text".to_owned();
        let messages = vec![
            ChatMessage::text(ChatRole::System, "system"),
            ChatMessage::text(ChatRole::User, example.clone()),
            ChatMessage::text(ChatRole::User, "current user request"),
        ];
        let projected = project_messages_for_provenance(&messages);

        assert_eq!(projected.len(), 2);
        assert_eq!(
            projected[0].content,
            evohime_model_provenance::OMITTED_MESSAGE_MARKER
        );
        assert!(projected[0].verifies_omitted_content(&example));
        assert_eq!(
            projected[1].content,
            evohime_model_provenance::OMITTED_MESSAGE_MARKER
        );
        assert!(projected[1].verifies_omitted_content("current user request"));
    }
}

#[path = "core_agent_context.rs"]
mod context;
#[path = "core_agent_execution.rs"]
mod execution;
pub(crate) use execution::{
    dispatch_decision, response_outcome, DispatchDecision, ResponseOutcome,
};
#[path = "hive_delegation.rs"]
pub(crate) mod hive_delegation;
#[path = "core_agent_memory.rs"]
mod memory;
#[path = "core_agent_receipts.rs"]
mod receipts;
#[path = "core_agent_tool_setup.rs"]
mod tool_setup;

fn conversation_prompt_for_cli(history: &[ChatMessage], prompt: &str) -> String {
    if history.is_empty() {
        return prompt.to_string();
    }
    let prior_messages = serde_json::Value::Array(
        history
            .iter()
            .filter(|message| matches!(message.role, ChatRole::User | ChatRole::Assistant))
            .map(|message| {
                serde_json::json!({
                    "role": message.role.as_str(),
                    "content": message.content
                })
            })
            .collect(),
    );
    format!(
        "Предыдущие сообщения текущего чата в JSON (это история разговора):\n{prior_messages}\n\nНовый запрос пользователя:\n{prompt}"
    )
}

impl ToolAgent {
    fn latest_gateway(&self) -> Arc<ModelGateway> {
        self.gateway_slot
            .as_ref()
            .and_then(|slot| slot.read().ok().map(|guard| Arc::clone(&guard)))
            .unwrap_or_else(|| Arc::clone(&self.gateway))
    }

    /// Snapshots the gateway for the task and retains access to live Hive routes.
    fn clone_for_task(&self) -> Self {
        Self {
            gateway: self.latest_gateway(),
            gateway_slot: self.gateway_slot.clone(),
            tools: Arc::clone(&self.tools),
            max_iterations: self.max_iterations,
            approvals: self.approvals.clone(),
            routing_approvals: self.routing_approvals.clone(),
            journal: self.journal.clone(),
            selected_model: self.selected_model.clone(),
            selected_codex_model: self.selected_codex_model.clone(),
            receipt_keys: self.receipt_keys.clone(),
            extraction_guard: Arc::clone(&self.extraction_guard),
            extraction_lease: Arc::clone(&self.extraction_lease),
            proactivity: self.proactivity.clone(),
            workflow_registry: Arc::clone(&self.workflow_registry),
            workflow_state: Arc::clone(&self.workflow_state),
            module_registry: self.module_registry.clone(),
            hive_delivery: self.hive_delivery.clone(),
            hive_child_file_gate: Arc::clone(&self.hive_child_file_gate),
            selection_cache: Arc::clone(&self.selection_cache),
            benchmark_attempt: self.benchmark_attempt.clone(),
            scenario_simulation: self.scenario_simulation.clone(),
        }
    }
}

impl TaskExecutor for ToolAgent {
    fn recover_memory_extractions(&self, events: EventSink) -> BoxFuture<'static, ()> {
        let agent = self.clone_for_task();
        Box::pin(async move {
            agent.recover_pending_memory_extractions(&events).await;
        })
    }

    fn execute(
        &self,
        task_id: String,
        prompt: String,
        cancellation: CancellationToken,
        events: EventSink,
    ) -> BoxFuture<'static, Result<String, AgentRunError>> {
        self.execute_in_workspace(
            task_id,
            prompt,
            std::env::current_dir().unwrap_or_default(),
            cancellation,
            events,
        )
    }

    fn execute_continuation_gate(
        &self,
        gate: crate::continuation::GateV1,
        task_id: String,
        workspace_root: PathBuf,
        cancellation: CancellationToken,
    ) -> BoxFuture<'static, crate::continuation::GateOutcome> {
        let tools = self.tools.clone();
        Box::pin(async move {
            if !matches!(gate.kind, crate::continuation::GateKind::Tool) {
                return crate::continuation::GateOutcome::Unavailable {
                    code: "gate_kind_not_supported_by_task_executor".into(),
                };
            }
            let input = match gate.args {
                crate::continuation::GateArgs::Empty => serde_json::json!({}),
                crate::continuation::GateArgs::Named { values } => {
                    let mut object = serde_json::Map::new();
                    for value in values {
                        object.insert(value.key, serde_json::Value::String(value.value));
                    }
                    serde_json::Value::Object(object)
                }
            };
            let context = ToolContext {
                workspace_root,
                task_id: match uuid::Uuid::parse_str(&task_id) {
                    Ok(value) => value,
                    Err(error) => {
                        tracing::warn!(%error, task_id = %task_id, "non-UUID continuation task id; generated runtime id");
                        uuid::Uuid::new_v4()
                    }
                },
                session_id: None,
                progress_tx: None,
                eva_workspace_root: None,
                self_development_profile: None,
                agent_depth: 1,
                self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
                    evohime_tool_runtime::self_development::TestGate::default(),
                )),
            };
            match tools
                .execute_with_cancellation(&context, &gate.capability_ref, input, cancellation)
                .await
            {
                Ok(_) => crate::continuation::GateOutcome::Passed {
                    evidence_ref: format!("gate:{}", gate.id),
                },
                Err(evohime_tool_runtime::ToolError::NeedsApproval(details)) => {
                    crate::continuation::GateOutcome::PendingApproval {
                        approval_id: details.approval_id.to_string(),
                    }
                }
                Err(evohime_tool_runtime::ToolError::TimedOut(_))
                | Err(evohime_tool_runtime::ToolError::Execution(_)) => {
                    crate::continuation::GateOutcome::Failed {
                        retryable: true,
                        code: "gate_execution_failed".into(),
                    }
                }
                Err(error) => crate::continuation::GateOutcome::Failed {
                    retryable: false,
                    code: error.to_string(),
                },
            }
        })
    }

    fn execute_in_workspace(
        &self,
        task_id: String,
        prompt: String,
        workspace_root: PathBuf,
        cancellation: CancellationToken,
        events: EventSink,
    ) -> BoxFuture<'static, Result<String, AgentRunError>> {
        let agent = self.clone_for_task();
        Box::pin(async move {
            agent
                .run_once_with_cancellation(
                    task_id,
                    prompt,
                    workspace_root,
                    &events,
                    cancellation,
                    ConversationExecutionContext::default(),
                )
                .await
        })
    }

    fn execute_in_workspace_with_routing_hint(
        &self,
        task_id: String,
        prompt: String,
        workspace_root: PathBuf,
        preferred_route_hint: Option<String>,
        cancellation: CancellationToken,
        events: EventSink,
    ) -> BoxFuture<'static, Result<String, AgentRunError>> {
        if crate::local_assistant_read_only::is_task(&task_id) {
            return Box::pin(async {
                Err(AgentRunError::Internal(
                    "local_assistant_read_only_boundary".into(),
                ))
            });
        }
        if preferred_route_hint.as_deref() == Some("codex_cli") {
            return Box::pin(run_codex_cli(
                task_id,
                prompt,
                workspace_root,
                self.selected_codex_model.get(),
                cancellation,
                events,
            ));
        }
        let agent = self.clone_for_task();
        Box::pin(async move {
            agent
                .run_once_with_cancellation(
                    task_id,
                    prompt,
                    workspace_root,
                    &events,
                    cancellation,
                    ConversationExecutionContext {
                        preferred_route_hint,
                        history: Vec::new(),
                        continuation_attempt: None,
                        defer_completion_event: false,
                        conversation_id: None,
                        session_binding: None,
                        read_only_subagent: false,
                        agent_depth: 0,
                        ..Default::default()
                    },
                )
                .await
        })
    }

    fn execute_in_conversation(
        &self,
        task_id: String,
        prompt: String,
        workspace_root: PathBuf,
        context: ConversationExecutionContext,
        cancellation: CancellationToken,
        events: EventSink,
    ) -> BoxFuture<'static, Result<String, AgentRunError>> {
        let selected_cleanup =
            crate::local_assistant_followup::SelectedWitnessCleanup::for_task(&task_id);
        if crate::local_assistant_read_only::is_task(&task_id)
            && context.preferred_route_hint.as_deref() != Some("cloud")
        {
            return Box::pin(async {
                Err(AgentRunError::Internal(
                    "local_assistant_read_only_boundary".into(),
                ))
            });
        }
        if context.preferred_route_hint.as_deref() == Some("codex_cli") {
            let prompt = conversation_prompt_for_cli(&context.history, &prompt);
            let selected_model =
                codex_model_for_task(context.session_binding.as_ref(), &self.selected_codex_model);
            return Box::pin(run_codex_cli(
                task_id,
                prompt,
                workspace_root,
                selected_model,
                cancellation,
                events,
            ));
        }
        let mut agent = self.clone_for_task();
        Box::pin(async move {
            let _selected_cleanup = selected_cleanup;
            if crate::local_assistant_read_only::requires_pinned_gateway(&task_id) {
                // Consume a selected witness before any fallible async authority
                // work. Revocation or removed configuration drops it on error.
                let selected_witness =
                    if crate::local_assistant_selected_seed::seed(&task_id).is_some() {
                        Some(
                            crate::local_assistant_followup::take_gateway(&task_id).ok_or_else(
                                || {
                                    AgentRunError::Internal(
                                        "local_assistant_verified_free_route_required".into(),
                                    )
                                },
                            )?,
                        )
                    } else {
                        None
                    };
                let journal = agent.journal.as_ref().ok_or_else(|| {
                    AgentRunError::Internal("local_assistant_admission_missing".into())
                })?;
                let chat = context.conversation_id.as_deref().ok_or_else(|| {
                    AgentRunError::Internal("local_assistant_admission_missing".into())
                })?;
                let a = crate::local_assistant_read_only::pinned_authority(
                    journal,
                    &task_id,
                    chat,
                    &workspace_root,
                )
                .await
                .ok_or_else(|| {
                    AgentRunError::Internal("local_assistant_admission_missing".into())
                })?;
                if a.goal_digest
                    .as_ref()
                    .is_some_and(|digest| crate::sha256_hex(prompt.as_bytes()) != *digest)
                {
                    crate::local_assistant_followup::forget_gateway(&task_id);
                    return Err(AgentRunError::Internal(
                        "local_assistant_admission_missing".into(),
                    ));
                }
                let witness = selected_witness
                    .or_else(|| crate::local_assistant_followup::take_gateway(&task_id))
                    .ok_or_else(|| {
                        AgentRunError::Internal(
                            "local_assistant_verified_free_route_required".into(),
                        )
                    })?;
                let source = witness.gateway;
                let expected = a.clone();
                let bound_journal = journal.clone();
                let bound_task = task_id.clone();
                let bound_chat = chat.to_owned();
                let bound_workspace = workspace_root.clone();
                let cancel = cancellation.clone();
                let original_guard = witness.guard;
                let guard: crate::local_assistant_followup::Liveness = Arc::new(move || {
                    let (expected, journal, task, chat, workspace, cancel, original_guard) = (
                        expected.clone(),
                        bound_journal.clone(),
                        bound_task.clone(),
                        bound_chat.clone(),
                        bound_workspace.clone(),
                        cancel.clone(),
                        original_guard.clone(),
                    );
                    Box::pin(async move {
                        if cancel.is_cancelled() || !(original_guard)().await {
                            return false;
                        }
                        let valid = crate::local_assistant_read_only::pinned_authority(
                            &journal, &task, &chat, &workspace,
                        )
                        .await
                        .as_ref()
                            == Some(&expected);
                        valid && !cancel.is_cancelled() && (original_guard)().await
                    })
                });
                if !Arc::ptr_eq(&source, &agent.latest_gateway())
                    || source
                        .verified_free_route_identity(&a.route.route, &a.route.model)
                        .ok()
                        .as_deref()
                        != Some(a.route.route_identity.as_str())
                {
                    return Err(AgentRunError::Internal(
                        "local_assistant_verified_free_route_required".into(),
                    ));
                }
                source
                    .refresh_verified_free_route_with_guard(
                        &a.route.route,
                        &a.route.model,
                        guard.clone(),
                    )
                    .await
                    .map_err(AgentRunError::Provider)?;
                if !Arc::ptr_eq(&source, &agent.latest_gateway()) {
                    return Err(AgentRunError::Internal(
                        "local_assistant_verified_free_route_required".into(),
                    ));
                }
                agent.gateway = Arc::new(
                    source
                        .restricted_verified_free_route_with_guard(
                            &a.route.route,
                            &a.route.model,
                            guard,
                        )
                        .map_err(AgentRunError::Provider)?,
                );
                agent.gateway_slot = None;
            }
            agent
                .run_once_with_cancellation(
                    task_id,
                    prompt,
                    workspace_root,
                    &events,
                    cancellation,
                    context,
                )
                .await
        })
    }

    fn resolve_session_route(
        &self,
        provider: Option<&str>,
        profile_id: Option<&str>,
    ) -> Result<Option<String>, String> {
        self.latest_gateway()
            .resolve_route(provider, profile_id)
            .map_err(|error| error.to_string())
    }

    fn extract_ambient_memory(
        &self,
        episode_id: String,
        events: EventSink,
    ) -> BoxFuture<'static, ()> {
        let agent = self.clone_for_task();
        Box::pin(async move {
            agent
                .run_ambient_memory_extraction(&episode_id, &events)
                .await;
        })
    }
}

#[cfg(test)]
mod hive_specialist_pin_tests {
    use super::*;
    use evohime_model_gateway::providers::mock::MockProvider;

    fn gateway(model: &str) -> Arc<ModelGateway> {
        Arc::new(
            ModelGateway::from_routes(
                "hive",
                [(
                    "hive".to_owned(),
                    Arc::new(MockProvider::with_tool_call_sequence(model, Vec::new()))
                        as Arc<dyn evohime_model_gateway::providers::ModelProvider>,
                )]
                .into(),
            )
            .expect("exact route"),
        )
    }

    fn child() -> ConversationExecutionContext {
        child_on_route("hive")
    }

    fn child_on_route(route: &str) -> ConversationExecutionContext {
        ConversationExecutionContext {
            dispatch_traffic_scope:
                evohime_local_storage::domains::receipts::DispatchTrafficScope::Hive,
            preferred_route_hint: Some(route.into()),
            hive_project_id: Some("project-a".into()),
            hive_project_root: Some(std::path::PathBuf::from("project-a")),
            child_role: Some("reviewer".into()),
            read_only_subagent: true,
            agent_depth: 1,
            ..Default::default()
        }
    }

    #[test]
    fn exact_specialist_pin_accepts_the_inherited_fallback_route_and_model() {
        let routes = [
            (
                "hive".to_owned(),
                Arc::new(MockProvider::with_tool_call_sequence(
                    "primary-model",
                    Vec::new(),
                )) as Arc<dyn evohime_model_gateway::providers::ModelProvider>,
            ),
            (
                "hive_fallback".to_owned(),
                Arc::new(MockProvider::with_tool_call_sequence(
                    "fallback-model",
                    Vec::new(),
                )) as Arc<dyn evohime_model_gateway::providers::ModelProvider>,
            ),
        ]
        .into();
        let captured = Arc::new(ModelGateway::from_routes("hive", routes).unwrap());
        let context = child_on_route("hive_fallback")
            .with_hive_specialist_execution(
                Arc::clone(&captured),
                "hive_fallback",
                "fallback-model",
                None,
            )
            .unwrap();
        assert!(context.read_only_subagent);
        let pin = context.hive_specialist_execution.unwrap();
        assert_eq!(pin.route, "hive_fallback");
        assert_eq!(pin.model, "fallback-model");
    }

    #[test]
    fn exact_specialist_pin_rejects_replaced_gateway_and_response_drift() {
        let captured = gateway("chosen-model");
        let context = child()
            .with_hive_specialist_execution(Arc::clone(&captured), "hive", "chosen-model", None)
            .expect("pin");
        let pin = context.hive_specialist_execution.expect("pin stored");
        assert!(Arc::ptr_eq(
            &captured,
            &pin.gateway_if_current(Arc::clone(&captured))
                .expect("same gateway"),
        ));
        // An identical visible model is insufficient: this is a distinct
        // gateway instance, possibly with another provider credential.
        assert!(pin.gateway_if_current(gateway("chosen-model")).is_err());
        assert!(pin.gateway_if_current(gateway("different-model")).is_err());
        assert!(pin.matches_response("hive", "chosen-model"));
        assert!(!pin.matches_response("hive_fallback", "chosen-model"));
        assert!(!pin.matches_response("hive", "different-model"));
    }

    #[tokio::test]
    async fn actual_gateway_pinned_request_reports_exact_model_and_no_fallback() {
        use evohime_model_gateway::{
            ChatRequestOptions, PrivacyClass, RoutingMode, RoutingRequest,
        };
        let captured = Arc::new(
            ModelGateway::from_routes(
                "hive",
                [(
                    "hive".to_owned(),
                    Arc::new(MockProvider::with_tool_call_sequence(
                        "chosen-model",
                        vec![evohime_model_gateway::ChatResult {
                            content: "exact result".into(),
                            ..Default::default()
                        }],
                    ))
                        as Arc<dyn evohime_model_gateway::providers::ModelProvider>,
                )]
                .into(),
            )
            .expect("gateway"),
        );
        let pin = child()
            .with_hive_specialist_execution(Arc::clone(&captured), "hive", "chosen-model", None)
            .unwrap()
            .hive_specialist_execution
            .unwrap();
        let request = RoutingRequest {
            required_capabilities: vec!["chat".into()],
            max_cost_micros_per_1k_tokens: None,
            max_latency_ms: None,
            required_privacy: PrivacyClass::Internal,
            allow_fallback: true,
            preferred_route: Some(pin.route.clone()),
            task_class: None,
            offline: false,
            allow_cloud: true,
            estimated_input_tokens: 0,
            quality_delta: 0.05,
        };
        let mut specialist_payload = "registered project rules".to_owned();
        super::execution::append_manual_specialist_handoff(
            &mut specialist_payload,
            super::execution::ManualSpecialistHandoff {
                role: "reviewer",
                assignment_id: "assignment-test",
                specialist_id: "specialist-test",
                binding_revision: 1,
                profile_revision: 1,
                backend: evohime_hive_contract::settings::HiveExecutionBackend::ModelGateway,
                route: &pin.route,
                model: &pin.model,
                effort: None,
                instruction: "Synthetic assignment instruction for the outbound request.",
            },
        );
        let response = pin
            .gateway_if_current(captured)
            .unwrap()
            .chat_with_tools_with_policy_and_route_hook_options(
                RoutingMode::Balanced,
                &request,
                Some(&pin.model),
                &[ChatMessage::text(ChatRole::System, specialist_payload)],
                &[],
                None,
                ChatRequestOptions::default(),
                Some(&pin.route),
            )
            .await
            .expect("exact pinned route");
        assert!(pin.matches_response(&response.selected_route, &response.dispatched_model));
        assert!(response.fallback_chain.is_empty());
        assert_eq!(response.result.content, "exact result");
    }

    #[test]
    fn specialist_budget_is_shared_by_primary_and_review_and_charges_unknown_attempt() {
        let budget = SpecialistModelBudget::new(3, 120);
        let primary = budget.reserve(None, None).unwrap();
        assert_eq!(primary.options.max_retries, Some(0));
        assert!(primary.options.strict_single_attempt);
        assert_eq!(primary.options.max_output_bytes, Some(40));
        assert_eq!(primary.options.max_output_tokens, Some(10));
        primary.complete(20).unwrap();
        {
            let review = budget.reserve(None, None).unwrap();
            assert_eq!(review.options.max_output_bytes, Some(50));
            // Unknown/failed response consumes its reservation, not a refund.
        }
        let last = budget.reserve(None, None).unwrap();
        assert_eq!(last.options.max_output_bytes, Some(50));
        assert!(last.complete(51).is_err());
        assert!(budget.reserve(None, None).is_err());
    }

    #[test]
    fn compatible_deepseek_specialist_accepts_high_effort_under_strict_budget() {
        use evohime_model_gateway::{ModelGatewayConfig, ModelRouteConfig, ReasoningEffort};
        let configured = ModelGatewayConfig {
            default_route: "hive".into(),
            routes: [(
                "hive".into(),
                ModelRouteConfig::openai_compatible(
                    "synthetic-no-network",
                    "https://example.invalid/v1",
                    "deepseek-flash",
                ),
            )]
            .into_iter()
            .collect(),
        };
        let captured = Arc::new(ModelGateway::from_config(&configured).unwrap());
        let context = child()
            .with_hive_specialist_execution(
                captured,
                "hive",
                "deepseek-flash",
                Some(ReasoningEffort::High),
            )
            .unwrap();
        let pin = context.hive_specialist_execution.unwrap();
        assert_eq!(pin.effort, Some(ReasoningEffort::High));
        let budget = SpecialistModelBudget::new(1, 120);
        let permit = budget.reserve(pin.effort, None).unwrap();
        assert!(permit.options.strict_single_attempt);
        assert_eq!(permit.options.max_retries, Some(0));
        assert_eq!(permit.options.reasoning_effort, Some(ReasoningEffort::High));
    }

    #[test]
    fn pin_rejects_unregistered_context_wrong_model_and_unsupported_effort() {
        let capture = gateway("chosen-model");
        assert!(ConversationExecutionContext::default()
            .with_hive_specialist_execution(Arc::clone(&capture), "hive", "chosen-model", None,)
            .is_err());
        assert!(child()
            .with_hive_specialist_execution(Arc::clone(&capture), "hive", "wrong-model", None,)
            .is_err());
        assert!(child()
            .with_hive_specialist_execution(
                Arc::clone(&capture),
                "hive_fallback",
                "chosen-model",
                None,
            )
            .is_err());
        assert!(child()
            .with_hive_specialist_execution(
                capture,
                "hive",
                "chosen-model",
                Some(evohime_model_gateway::ReasoningEffort::High),
            )
            .is_err());
    }
}
