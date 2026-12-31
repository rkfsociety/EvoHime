use super::*;

/// Coordinates Core commands, task execution, event persistence, and shell notifications.
///
/// Clones share the same command queue and state. Required event delivery uses
/// bounded channels, while the broadcast receiver is intended for observers.
#[derive(Clone)]
pub struct TaskCoordinator {
    commands: mpsc::Sender<CoreCommand>,
    state: Arc<Mutex<CoordinatorState>>,
    journalled: tokio::sync::watch::Receiver<u64>,
    /// Тот же канал, по которому координатор сообщает о записанном событии.
    ///
    /// Нужен производителям, которые пишут в журнал напрямую (ambient-путь):
    /// pipe-сервер сбрасывает хвост журнала только по этому сигналу, и без
    /// него запись легла бы в базу, но не дошла бы до открытого окна.
    journalled_tx: Arc<tokio::sync::watch::Sender<u64>>,
}

pub(crate) struct CoordinatorState {
    command_tx: mpsc::Sender<CoreCommand>,
    marker_gate: crate::code_anchored_intent_markers::MarkerGate,
    tasks: HashMap<String, ActiveTask>,
    workspace_index_cancellations: HashMap<String, CancellationToken>,
    backup_cancellations: HashMap<String, CancellationToken>,
    adaptation_benchmark_cancellations: HashMap<String, CancellationToken>,
    backup_approvals: HashMap<String, String>,
    routing_decisions: HashMap<String, bool>,
    routing_approvals: RoutingApprovalRegistry,
    events: EventSink,
    notifications: broadcast::Sender<CoreEvent>,
    journalled_tx: Arc<tokio::sync::watch::Sender<u64>>,
    executor: Option<Arc<dyn TaskExecutor>>,
    journal: Option<EventJournal>,
    audit: crate::audit::AuditTrail,
    retained_children: crate::retained_child::RetainedRegistry,
    background_tasks: Arc<crate::bounded_tasks::BoundedTaskGroup>,
    /// Отдельный пул слотов для задач Улья: Улей и обычные чаты не делят
    /// ёмкость и не могут вытеснять друг друга.
    hive_tasks: Arc<crate::bounded_tasks::BoundedTaskGroup>,
    host_telemetry: crate::host_resource_telemetry::HostTelemetryService,
    kernel_host: Option<Arc<crate::analysis_kernel_host::CoreKernelHost>>,
    persistence_error: Option<String>,
    /// Runtime registry of isolated service modules used by coordinator handlers.
    module_registry: crate::module_registry::ModuleRegistry,
}

// Keep the trusted wrapper limited to a single StartTask. A nested wrapper
// or other command cannot change its permissions or bypass its own handler.
fn hive_owned_start_task(command: CoreCommand) -> Option<CoreCommand> {
    match command {
        task @ CoreCommand::StartTask { .. } => Some(task),
        _ => None,
    }
}

#[cfg(test)]
mod hive_owned_command_tests {
    use super::*;

    #[test]
    fn hive_wrapper_preserves_start_route_and_rejects_other_commands() {
        let start = CoreCommand::StartTask {
            task_id: "hive-test".into(),
            prompt: "test".into(),
            workspace_root: None,
            hive_project_root: None,
            hive_project_id: None,
            preferred_route_hint: None,
            conversation: None,
            goal_id: None,
            session_binding: None,
        };
        assert!(matches!(
            hive_owned_start_task(start),
            Some(CoreCommand::StartTask {
                preferred_route_hint: None,
                ..
            })
        ));
        assert!(hive_owned_start_task(CoreCommand::StopTask {
            task_id: "hive-test".into()
        })
        .is_none());
        assert!(
            hive_owned_start_task(CoreCommand::StartHiveOwnedTask(Box::new(
                CoreCommand::StopTask {
                    task_id: "hive-test".into()
                }
            )))
            .is_none()
        );
    }
}

struct ActiveTask {
    cancellation: CancellationToken,
    hive_project_id: Option<String>,
}

#[cfg(test)]
impl TaskCoordinator {
    pub(crate) fn set_command_sender_for_test(&mut self, sender: mpsc::Sender<CoreCommand>) {
        self.commands = sender;
    }

    pub(crate) async fn insert_active_task_for_test(&self, task_id: &str) {
        let mut state = self.state.lock().await;
        state.tasks.insert(
            task_id.to_owned(),
            ActiveTask {
                cancellation: CancellationToken::new(),
                hive_project_id: None,
            },
        );
    }

    pub(crate) async fn remove_active_task_for_test(&self, task_id: &str) {
        let mut state = self.state.lock().await;
        state.tasks.remove(task_id);
    }
}

#[path = "core_coordinator_build.rs"]
mod build;
#[path = "core_coordinator_build_runtime.rs"]
mod build_runtime;
#[path = "core_coordinator_capabilities.rs"]
mod capabilities;
#[path = "core_coordinator_capabilities_runtime.rs"]
mod capabilities_runtime;
#[path = "core_coordinator_context_namespace.rs"]
mod context_namespace;
#[path = "core_coordinator_durable_background_execution.rs"]
mod durable_background_execution;
#[path = "core_coordinator_memory.rs"]
mod memory;
#[path = "core_coordinator_memory_runtime.rs"]
mod memory_runtime;
#[path = "core_coordinator_models.rs"]
mod models;
#[path = "core_coordinator_models_observability.rs"]
mod models_observability;
#[path = "core_coordinator_models_runtime.rs"]
mod models_runtime;
#[path = "core_coordinator_models_tail.rs"]
mod models_tail;
#[path = "core_coordinator_orchestration.rs"]
mod orchestration;
#[path = "core_coordinator_orchestration_runtime.rs"]
mod orchestration_runtime;
#[path = "core_coordinator_routing.rs"]
pub(crate) mod routing;
#[path = "core_coordinator_tasks.rs"]
mod tasks;
#[path = "core_coordinator_workflow.rs"]
mod workflow;
#[path = "core_coordinator_workflow_capabilities.rs"]
mod workflow_capabilities;
#[path = "core_coordinator_workflow_runtime.rs"]
mod workflow_runtime;
#[path = "core_coordinator_workflow_subsystems.rs"]
mod workflow_subsystems;
#[path = "core_coordinator_workspace.rs"]
mod workspace;
#[path = "core_coordinator_workspace_children.rs"]
mod workspace_children;
#[path = "core_coordinator_workspace_context.rs"]
mod workspace_context;

impl TaskCoordinator {
    /// Creates a coordinator without an executor or event journal.
    ///
    /// `buffer` sets the bounded command and notification capacities; zero is
    /// promoted to one. The returned receiver observes broadcast events.
    pub fn new(buffer: usize) -> (Self, broadcast::Receiver<CoreEvent>) {
        Self::build(buffer, None, None)
    }

    /// Additional listener on the same event stream. Used by the pipe server to
    /// know when to flush the journal tail to a connected shell.
    pub async fn subscribe(&self) -> broadcast::Receiver<CoreEvent> {
        self.state.lock().await.notifications.subscribe()
    }

    /// Fires after an event is durably recorded, carrying its sequence. The
    /// pipe server flushes the journal tail on this, so a shell never has to
    /// wait for the next event to see the previous one.
    pub fn journalled(&self) -> tokio::sync::watch::Receiver<u64> {
        self.journalled.clone()
    }

    /// Publishes an event produced outside the task executor.
    ///
    /// Recording straight into the journal is not enough: the pipe server
    /// flushes its tail only on the `journalled` signal, which the coordinator
    /// raises after it records an event taken from this broadcast. A producer
    /// that bypasses the broadcast lands in the database but never reaches a
    /// connected shell.
    pub async fn emit(&self, event: CoreEvent) {
        let events = self.state.lock().await.events.clone();
        let _ = events.send(event).await;
    }

    pub(crate) async fn emit_state_event(state: &Arc<Mutex<CoordinatorState>>, event: CoreEvent) {
        let events = state.lock().await.events.clone();
        let _ = events.send(event).await;
    }

    /// Сообщает, что в журнал легла запись, минуя broadcast координатора.
    ///
    /// Ambient-события пишутся прямо в журнал: у них нет варианта `CoreEvent`
    /// и не должно быть — иначе текстовые поля `CoreEvent` стали бы для них
    /// доступны. Сигнал остаётся общим, поэтому оболочка получает их так же
    /// быстро, как события задач.
    pub fn notify_journalled(&self, sequence: u64) {
        let _ = self.journalled_tx.send(sequence);
    }

    /// Replaces the registry used to approve provider/model routing changes.
    pub async fn attach_routing_approvals(&self, approvals: RoutingApprovalRegistry) {
        self.state.lock().await.routing_approvals = approvals;
    }

    /// Attaches the Core-owned analysis kernel host so finished tasks stop their sessions.
    pub async fn attach_kernel_host(&self, host: Arc<crate::analysis_kernel_host::CoreKernelHost>) {
        self.state.lock().await.kernel_host = Some(host);
    }

    /// Attaches the runtime [`crate::module_registry::ModuleRegistry`] so
    /// coordinator handlers can delegate capabilities to isolated service
    /// modules instead of executing their business logic in Core.
    pub async fn attach_module_registry(&self, registry: crate::module_registry::ModuleRegistry) {
        self.state.lock().await.module_registry = registry;
    }

    /// Records a validated host snapshot in the Core-owned bounded ring.
    /// Collectors remain adapters and cannot publish a fabricated pressure
    /// value directly to the renderer or scheduler.
    pub async fn record_host_resource_snapshot(
        &self,
        snapshot: crate::host_resource_telemetry::HostResourceSnapshot,
        now_ms: i64,
    ) -> Result<
        crate::host_resource_telemetry::PressureLevel,
        crate::host_resource_telemetry::TelemetryError,
    > {
        self.state
            .lock()
            .await
            .host_telemetry
            .record(snapshot, now_ms)
    }

    /// Returns the latest retained Core-owned host sample, if available.
    pub async fn latest_host_resource_snapshot(
        &self,
    ) -> Option<crate::host_resource_telemetry::HostResourceSnapshot> {
        self.state.lock().await.host_telemetry.latest().cloned()
    }

    /// Creates a coordinator with an optional task executor and no journal.
    ///
    /// The returned broadcast receiver observes emitted events.
    pub fn new_with_executor(
        buffer: usize,
        executor: Option<Arc<dyn TaskExecutor>>,
    ) -> (Self, broadcast::Receiver<CoreEvent>) {
        Self::build(buffer, executor, None)
    }

    /// Creates a coordinator with an optional executor and durable event journal.
    ///
    /// Journal writes complete before the `journalled` watch signal advances.
    /// The returned broadcast receiver is for observers, not durable delivery.
    pub fn new_with_journal(
        buffer: usize,
        executor: Option<Arc<dyn TaskExecutor>>,
        journal: EventJournal,
    ) -> (Self, broadcast::Receiver<CoreEvent>) {
        Self::build(buffer, executor, Some(journal))
    }

    pub(crate) fn build(
        buffer: usize,
        executor: Option<Arc<dyn TaskExecutor>>,
        journal: Option<EventJournal>,
    ) -> (Self, broadcast::Receiver<CoreEvent>) {
        let (commands, mut command_rx) = mpsc::channel(buffer.max(1));
        let (notifications, notification_rx) = broadcast::channel(buffer.max(1));
        let (event_tx, mut event_rx) = mpsc::channel(buffer.max(1));
        let (journalled, journalled_rx) = tokio::sync::watch::channel(0_u64);
        let journalled = Arc::new(journalled);
        let events = EventSink::new(event_tx);
        let background_tasks = Arc::new(crate::bounded_tasks::BoundedTaskGroup::new(
            crate::bounded_tasks::DEFAULT_CAPACITY,
        ));
        let state = Arc::new(Mutex::new(CoordinatorState {
            command_tx: commands.clone(),
            marker_gate: crate::code_anchored_intent_markers::MarkerGate::default(),
            tasks: HashMap::new(),
            workspace_index_cancellations: HashMap::new(),
            backup_cancellations: HashMap::new(),
            adaptation_benchmark_cancellations: HashMap::new(),
            backup_approvals: HashMap::new(),
            routing_decisions: HashMap::new(),
            routing_approvals: RoutingApprovalRegistry::default(),
            events,
            notifications: notifications.clone(),
            journalled_tx: Arc::clone(&journalled),
            executor,
            journal,
            audit: crate::audit::AuditTrail::default(),
            retained_children: crate::retained_child::RetainedRegistry::default(),
            background_tasks,
            hive_tasks: Arc::new(crate::bounded_tasks::BoundedTaskGroup::new(
                crate::bounded_tasks::DEFAULT_CAPACITY,
            )),
            host_telemetry: crate::host_resource_telemetry::HostTelemetryService::new(
                crate::host_resource_telemetry::PressurePolicy::default(),
            ),
            kernel_host: None,
            persistence_error: None,
            module_registry: crate::module_registry::ModuleRegistry::new(),
        }));
        // The shell is fed from the journal, so it must be told after a record
        // lands — not when the event was broadcast. Watching the broadcast
        // directly raced the writer and left the last event of a task unsent.
        let audit_state = Arc::clone(&state);
        let journal_state = Arc::clone(&state);
        let journalled_for_worker = Arc::clone(&journalled);
        tokio::spawn(async move {
            while let Some(event) = event_rx.recv().await {
                let journal = { journal_state.lock().await.journal.clone() };
                if let Some(journal) = journal {
                    match journal.record(&event).await {
                        Ok(sequence) => {
                            let _ = journalled_for_worker.send(sequence.max(0) as u64);
                        }
                        Err(error) => {
                            Self::report_persistence_error(
                                &journal_state,
                                "journal",
                                error.to_string(),
                            )
                            .await;
                        }
                    }
                }
                Self::record_audit_for_event(&audit_state, &event).await;
                let _ = notifications.send(event);
            }
        });
        let worker_state = Arc::clone(&state);
        tokio::spawn(async move {
            while let Some(command) = command_rx.recv().await {
                Self::handle_command(Arc::clone(&worker_state), command).await;
            }
        });
        (
            Self {
                commands,
                state,
                journalled: journalled_rx,
                journalled_tx: journalled,
            },
            notification_rx,
        )
    }

    async fn report_persistence_error(
        state: &Arc<Mutex<CoordinatorState>>,
        source: &str,
        error: String,
    ) {
        let message = format!("{source}: {error}");
        let notifications = {
            let mut state_guard = state.lock().await;
            state_guard.persistence_error = Some(message);
            state_guard.notifications.clone()
        };
        let _ = notifications.send(CoreEvent::EventPersistenceFailed {
            source: source.to_owned(),
            error,
        });
    }

    pub(crate) async fn persist_and_emit_state_event(
        state: &Arc<Mutex<CoordinatorState>>,
        event: CoreEvent,
    ) -> Result<i64, String> {
        let (journal, journalled, notifications) = {
            let state = state.lock().await;
            (
                state.journal.clone(),
                Arc::clone(&state.journalled_tx),
                state.notifications.clone(),
            )
        };
        let Some(journal) = journal else {
            let error = "event journal is not configured".to_owned();
            Self::report_persistence_error(state, "journal", error.clone()).await;
            return Err(error);
        };
        let sequence = match journal.record(&event).await {
            Ok(sequence) => sequence,
            Err(error) => {
                let error = error.to_string();
                Self::report_persistence_error(state, "journal", error.clone()).await;
                return Err(error);
            }
        };
        let _ = journalled.send(sequence.max(0) as u64);
        Self::record_audit_for_event(state, &event).await;
        let _ = notifications.send(event);
        Ok(sequence)
    }

    /// Возвращает последнюю ошибку обязательной записи событий.
    pub async fn persistence_error(&self) -> Option<String> {
        self.state.lock().await.persistence_error.clone()
    }

    /// Schedules the executor's bounded startup reconciliation through the
    /// coordinator's existing background task capacity.
    pub async fn recover_memory_extractions(&self) -> bool {
        let (executor, background_tasks, events) = {
            let state = self.state.lock().await;
            (
                state.executor.clone(),
                Arc::clone(&state.background_tasks),
                state.events.clone(),
            )
        };
        let Some(executor) = executor else {
            return false;
        };
        background_tasks
            .try_spawn(async move { executor.recover_memory_extractions(events).await })
            .await
    }

    #[cfg(test)]
    pub(crate) async fn record_test_audit_failure(&self) {
        Self::record_audit(
            &self.state,
            crate::audit::AuditKind::Failure,
            "",
            "invalid",
            [],
        )
        .await;
    }

    // `SendError` по контракту tokio возвращает вызывающему саму неотправленную
    // команду, поэтому размер Err-варианта здесь неизбежен и боксировать его нельзя
    // без слома API диспетчеризации.
    #[allow(clippy::result_large_err)]
    /// Enqueues a Core command and waits for bounded queue capacity.
    ///
    /// # Errors
    ///
    /// Returns the unsent command if the coordinator's receiver has closed.
    pub async fn dispatch(
        &self,
        command: CoreCommand,
    ) -> Result<(), mpsc::error::SendError<CoreCommand>> {
        self.commands.send(command).await
    }

    /// Enqueues an already authorized command without waiting for queue capacity.
    /// The caller can hold the durable grant lock until acceptance is known.
    #[allow(clippy::result_large_err)]
    pub(crate) fn try_dispatch(
        &self,
        command: CoreCommand,
    ) -> Result<(), mpsc::error::TrySendError<CoreCommand>> {
        self.commands.try_send(command)
    }

    // Native ordinary turns own the same exact task slot as ordinary
    // executors so StopTask and update blockers remain effective. Reservation
    // must precede the durable native CAS; no duplicate replaces a token.
    #[cfg(windows)]
    pub(crate) async fn reserve_native_turn(&self, task_id: &str) -> Option<CancellationToken> {
        let mut state = self.state.lock().await;
        if state.tasks.contains_key(task_id) {
            return None;
        }
        let token = CancellationToken::new();
        state.tasks.insert(
            task_id.to_owned(),
            ActiveTask {
                cancellation: token.clone(),
                hive_project_id: None,
            },
        );
        Some(token)
    }
    #[cfg(windows)]
    pub(crate) async fn release_native_turn(&self, task_id: &str) {
        self.state.lock().await.tasks.remove(task_id);
    }

    /// Returns whether `task_id` is currently active in the coordinator.
    pub async fn has_active_task(&self, task_id: &str) -> bool {
        let state = self.state.lock().await;
        state.tasks.contains_key(task_id)
    }

    /// Live Hive root IDs for the exact registered project; no inference from
    /// daemon counters, task names or journal history.
    pub(crate) async fn active_hive_task_ids(&self, project_id: &str) -> Vec<String> {
        let state = self.state.lock().await;
        let mut ids: Vec<_> = state
            .tasks
            .iter()
            .filter(|(_, task)| task.hive_project_id.as_deref() == Some(project_id))
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        ids
    }

    /// Returns whether any foreground Core task is currently active.
    pub async fn has_active_tasks(&self) -> bool {
        let state = self.state.lock().await;
        !state.tasks.is_empty()
    }

    /// Returns a bounded projection of live update blockers, never journal history.
    pub(crate) async fn update_blockers(&self) -> Vec<String> {
        let state = self.state.lock().await;
        let mut ids: Vec<String> = state
            .tasks
            .keys()
            .take(128)
            .map(|id| id.chars().take(128).collect())
            .collect();
        if !state.workspace_index_cancellations.is_empty() {
            ids.push("core:workspace-index".into());
        }
        if !state.backup_cancellations.is_empty() {
            ids.push("core:backup".into());
        }
        if !state.adaptation_benchmark_cancellations.is_empty() {
            ids.push("core:benchmark".into());
        }
        if state.background_tasks.has_in_flight() {
            ids.push("core:background".into());
        }
        if state.hive_tasks.has_in_flight() {
            ids.push("core:hive".into());
        }
        ids.sort_unstable();
        ids
    }

    /// Appends a bounded, durable audit record. Failures to append (bounds
    /// exceeded, invalid fields) are non-fatal to the caller: audit logging
    /// must never block or fail a live command.
    pub(super) async fn record_audit(
        state: &Arc<Mutex<CoordinatorState>>,
        kind: crate::audit::AuditKind,
        actor: impl Into<String>,
        event_id: impl Into<String>,
        fields: impl IntoIterator<Item = (String, String)>,
    ) {
        let mut state_guard = state.lock().await;
        let sequence = state_guard.audit.records().len() as u64;
        let record = match crate::audit::AuditRecord::new(sequence, event_id, kind, actor, fields) {
            Ok(record) => record,
            Err(error) => {
                drop(state_guard);
                Self::report_persistence_error(state, "audit", error.to_string()).await;
                return;
            }
        };
        let line = match record.to_json_line() {
            Ok(line) => line,
            Err(error) => {
                drop(state_guard);
                Self::report_persistence_error(state, "audit", error.to_string()).await;
                return;
            }
        };
        if let Err(error) = state_guard.audit.append(record) {
            drop(state_guard);
            Self::report_persistence_error(state, "audit", error.to_string()).await;
            return;
        }
        drop(state_guard);
        append_audit_line(&line);
    }

    /// Shared confirm/reject path. Both are approval-gated, batched and
    /// idempotent: each id reports the state the store actually holds after
    /// the call, so a replayed request produces the same answer instead of a
    /// second transition. Concurrent actions on one id are serialized by the
    /// storage transaction inside `transition_memory_state`.
    pub(super) async fn apply_memory_decision(
        state: &Arc<Mutex<CoordinatorState>>,
        ids: Vec<String>,
        approval_id: String,
        idempotency_key: String,
        operation: crate::memory_api::MemoryOperation,
        target: crate::memory_extraction::ConfirmationState,
        audit_event: &str,
    ) -> Result<Vec<u8>, String> {
        let journal = state.lock().await.journal.clone();
        let journal = journal.ok_or_else(|| "storage journal is not configured".to_string())?;
        crate::memory_api::Approval::new(approval_id.clone(), operation)
            .map_err(|error| error.to_string())?;
        validate_memory_idempotency_key(&idempotency_key)?;
        if ids.is_empty() {
            return Err("at least one memory id is required".to_string());
        }
        if ids.len() > MAX_MEMORY_BATCH {
            return Err(format!("batch is limited to {MAX_MEMORY_BATCH} memory ids"));
        }
        let mut results = Vec::with_capacity(ids.len());
        for id in &ids {
            // A contradictory decision on one id (rejecting an already
            // confirmed record, say) reports that id's real state instead of
            // aborting the rest of the batch.
            let actual = match journal.transition_memory_state(id, target.as_str()).await {
                Ok(state) => state,
                Err(error) => {
                    let current = journal
                        .get_memory(id)
                        .await
                        .ok()
                        .flatten()
                        .map(|record| record.extraction.confirmation_state);
                    match current {
                        Some(state) => state,
                        // No such record at all: that is a real failure.
                        None => return Err(error),
                    }
                }
            };
            results.push(serde_json::json!({
                "id": id,
                "state": actual,
                "applied": actual == target.as_str(),
            }));
            Self::record_audit(
                state,
                crate::audit::AuditKind::Approval,
                id.clone(),
                audit_event,
                [
                    ("memory_id".to_owned(), id.clone()),
                    ("state".to_owned(), actual),
                    ("approval_id".to_owned(), approval_id.clone()),
                    ("idempotency_key".to_owned(), idempotency_key.clone()),
                ],
            )
            .await;
        }
        serde_json::to_vec(&serde_json::json!({ "results": results }))
            .map_err(|error| error.to_string())
    }

    pub(crate) async fn record_audit_for_event(
        state: &Arc<Mutex<CoordinatorState>>,
        event: &CoreEvent,
    ) {
        match event {
            CoreEvent::ApprovalRequired {
                task_id,
                approval_id,
                tool_name,
                permission,
                scope,
                ..
            } => {
                Self::record_audit(
                    state,
                    crate::audit::AuditKind::Approval,
                    task_id.to_string(),
                    "approval.required",
                    [
                        ("approval_id".to_owned(), approval_id.to_string()),
                        ("tool_name".to_owned(), tool_name.to_string()),
                        ("permission".to_owned(), permission.to_string()),
                        ("scope".to_owned(), scope.to_string()),
                    ],
                )
                .await;
            }
            CoreEvent::ToolStarted {
                task_id, tool_name, ..
            } => {
                Self::record_audit(
                    state,
                    crate::audit::AuditKind::ToolCall,
                    task_id.to_string(),
                    "tool.started",
                    [("tool_name".to_owned(), tool_name.to_string())],
                )
                .await;
            }
            CoreEvent::TaskFailed { task_id, error } => {
                let diagnostics = crate::conversation_event_log::failure_projection(
                    &serde_json::json!({"error": error}),
                );
                Self::record_audit(
                    state,
                    crate::audit::AuditKind::Failure,
                    task_id.to_string(),
                    "task.failed",
                    ["error_code", "source", "operation"]
                        .into_iter()
                        .filter_map(|key| {
                            diagnostics
                                .get(key)
                                .and_then(serde_json::Value::as_str)
                                .map(|value| (key.to_owned(), value.to_owned()))
                        }),
                )
                .await;
            }
            _ => {}
        }
    }

    /// Returns the current in-memory audit trail as JSONL, primarily for
    /// tests and diagnostics. The durable copy lives on disk at
    /// `<data_dir>/logs/audit.jsonl`.
    pub async fn audit_jsonl(&self) -> String {
        self.state.lock().await.audit.as_jsonl().unwrap_or_default()
    }

    /// Returns a snapshot of the current in-memory audit records, primarily
    /// for tests and diagnostics.
    pub async fn audit_records(&self) -> Vec<crate::audit::AuditRecord> {
        self.state.lock().await.audit.records().to_vec()
    }

    pub(crate) async fn handle_command(state: Arc<Mutex<CoordinatorState>>, command: CoreCommand) {
        match command {
            c @ CoreCommand::StartTask { .. } => routing::handle(state, c, None).await,
            CoreCommand::StartHiveOwnedTask(command) => {
                if let Some(task) = hive_owned_start_task(*command) {
                    routing::handle(
                        state,
                        task,
                        Some(evohime_local_storage::domains::receipts::DispatchTrafficScope::Hive),
                    )
                    .await;
                } else {
                    tracing::warn!(target: "core.dispatch", "invalid Hive-owned task wrapper");
                }
            }
            c @ CoreCommand::ResolveRoutingDecision { .. } => routing::handle(state, c, None).await,
            c @ CoreCommand::ExtractAmbientMemory { .. } => routing::handle(state, c, None).await,
            c @ CoreCommand::StopTask { .. } => routing::handle(state, c, None).await,
            c @ CoreCommand::CreateProject { .. } => tasks::handle(state, c).await,
            c @ CoreCommand::CreateTask { .. } => tasks::handle(state, c).await,
            c @ CoreCommand::UpdateTaskStatus { .. } => tasks::handle(state, c).await,
            c @ CoreCommand::AddTaskEdge { .. } => tasks::handle(state, c).await,
            c @ CoreCommand::GetTaskGraph { .. } => tasks::handle(state, c).await,
            c @ CoreCommand::NextReadyTask { .. } => tasks::handle(state, c).await,
            c @ CoreCommand::ImportPrd { .. } => tasks::handle(state, c).await,
            c @ CoreCommand::GetTaskHistory { .. } => tasks::handle(state, c).await,
            c @ CoreCommand::GetTaskContext { .. } => tasks::handle(state, c).await,
            c @ CoreCommand::GetTaskPlanSpec { .. } => tasks::handle(state, c).await,
            c @ CoreCommand::PlanArtifact { .. } => tasks::handle(state, c).await,
            c @ CoreCommand::WorkspaceStateCheckpoint { .. } => workflow::handle(state, c).await,
            c @ CoreCommand::IncrementalChangeProtocol { .. } => workflow::handle(state, c).await,
            c @ CoreCommand::RevisionSafeWorkspaceFiles { .. } => workflow::handle(state, c).await,
            c @ CoreCommand::TaskWorktreeIsolation { .. } => workflow::handle(state, c).await,
            c @ CoreCommand::TeamResourceBudget { .. } => workflow::handle(state, c).await,
            c @ CoreCommand::ComposableTerminationConditions { .. } => {
                workflow::handle(state, c).await
            }
            c @ CoreCommand::WorkspaceBootstrapManifest { .. } => {
                workflow_runtime::handle(state, c).await
            }
            c @ CoreCommand::TeamCoordinationPolicies { .. } => {
                workflow_runtime::handle(state, c).await
            }
            c @ CoreCommand::TypedAgentHandoffContract { .. } => {
                workflow_runtime::handle(state, c).await
            }
            c @ CoreCommand::SchemaDrivenAgentConfiguration { .. } => {
                workflow_runtime::handle(state, c).await
            }
            c @ CoreCommand::ExperienceReplayLibrary { .. } => {
                workflow_runtime::handle(state, c).await
            }
            c @ CoreCommand::RuntimeInterventionPipeline { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::CodeDiagnosticsFeedbackLoop { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::CodeReviewLane { .. } => workflow_subsystems::handle(state, c).await,
            c @ CoreCommand::MultiReviewerEnsemble { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::LanguageIntelligence { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::StaticAnalysisPacks { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::ContextLoadouts { .. } => workflow_subsystems::handle(state, c).await,
            c @ CoreCommand::SkillSourceLifecycle { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::KernelCapabilityFacade { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::AuthorizedSecurityAssessment { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::RuntimeServiceGraph { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::AgentProgramOptimizer { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::ProjectKnowledgeNotebook { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::GitRemotePublicationProtocol { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::VoiceInputDictation { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::OfflineExperienceConsolidation { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::DeterministicReviewExecutionPlan { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::WorkflowOptimizationLab { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::CoreTopicSubscriptionEventBus { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::DependencyAwareTaskGraph { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::DeclarativeAgentComponentRegistry { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::TypedContextReferences { .. } => {
                workflow_subsystems::handle(state, c).await
            }
            c @ CoreCommand::SafeUiExtensionFramework { .. } => {
                workflow_capabilities::handle(state, c).await
            }
            c @ CoreCommand::CapabilityWorkbench { .. } => {
                workflow_capabilities::handle(state, c).await
            }
            c @ CoreCommand::TeamCoordinator { .. } => orchestration::handle(state, c).await,
            c @ CoreCommand::ProjectInstructionStack { .. } => {
                orchestration::handle(state, c).await
            }
            c @ CoreCommand::WorkspaceSets { .. } => orchestration::handle(state, c).await,
            c @ CoreCommand::KnowledgeSourceRegistryProjectRole { .. } => {
                orchestration_runtime::handle(state, c).await
            }
            c @ CoreCommand::DurableRemoteTaskBridge { .. } => {
                orchestration_runtime::handle(state, c).await
            }
            c @ CoreCommand::MessageInterventionPolicies { .. } => {
                orchestration_runtime::handle(state, c).await
            }
            c @ CoreCommand::BatchInvocationRuntime { .. } => {
                orchestration_runtime::handle(state, c).await
            }
            c @ CoreCommand::ArchitectureSnapshot { .. } => models::handle(state, c).await,
            c @ CoreCommand::LocalModelRuntimeManager { .. } => models::handle(state, c).await,
            c @ CoreCommand::ModelPurposeRouting { .. } => models_runtime::handle(state, c).await,
            c @ CoreCommand::CodeAnchoredIntentMarkers { .. } => {
                models_runtime::handle(state, c).await
            }
            c @ CoreCommand::AgentGitChangeSets { .. } => models_runtime::handle(state, c).await,
            c @ CoreCommand::PolicyAwareToolResultCache { .. } => {
                models_runtime::handle(state, c).await
            }
            c @ CoreCommand::ArchitectEditorModelPipeline { .. } => {
                models_runtime::handle(state, c).await
            }
            c @ CoreCommand::EventVisualizerRegistry { .. } => {
                models_observability::handle(state, c).await
            }
            c @ CoreCommand::ReasoningOperatorLibrary { .. } => {
                models_observability::handle(state, c).await
            }
            c @ CoreCommand::OutputGuardrailPipeline { .. } => {
                models_observability::handle(state, c).await
            }
            c @ CoreCommand::CustomizationInventory { .. } => {
                models_observability::handle(state, c).await
            }
            c @ CoreCommand::StandingApprovalProfiles { .. } => {
                models_observability::handle(state, c).await
            }
            c @ CoreCommand::ApprovalPolicyProfiles { .. } => {
                models_observability::handle(state, c).await
            }
            c @ CoreCommand::CheckpointForking { .. } => {
                models_observability::handle(state, c).await
            }
            c @ CoreCommand::PrivacyTelemetryGovernance { .. } => {
                models_observability::handle(state, c).await
            }
            c @ CoreCommand::ConversationBridgeAdapters { .. } => {
                models_tail::handle(state, c).await
            }
            c @ CoreCommand::GetTaskSnapshot { .. } => build::handle(state, c).await,
            c @ CoreCommand::RestoreTaskSnapshot { .. } => build::handle(state, c).await,
            c @ CoreCommand::GetBuildPolicy { .. } => build::handle(state, c).await,
            c @ CoreCommand::SaveBuildPolicy { .. } => build::handle(state, c).await,
            c @ CoreCommand::ApplyApprovedBuild { .. } => build::handle(state, c).await,
            c @ CoreCommand::PrepareBuild { .. } => build::handle(state, c).await,
            c @ CoreCommand::RunDoctor { .. } => build::handle(state, c).await,
            c @ CoreCommand::CreateDiagnosticsSnapshot { .. } => {
                build_runtime::handle(state, c).await
            }
            c @ CoreCommand::ExportDoctorLogs { .. } => build_runtime::handle(state, c).await,
            c @ CoreCommand::CreateDatabaseBackup { .. } => build_runtime::handle(state, c).await,
            c @ CoreCommand::PrepareDatabaseRestore { .. } => build_runtime::handle(state, c).await,
            c @ CoreCommand::RestoreDatabase { .. } => build_runtime::handle(state, c).await,
            c @ CoreCommand::CancelDatabaseOperation { .. } => {
                build_runtime::handle(state, c).await
            }
            c @ CoreCommand::SaveResearchEvidence { .. } => build_runtime::handle(state, c).await,
            c @ CoreCommand::ListResearchEvidence { .. } => build_runtime::handle(state, c).await,
            c @ CoreCommand::PersistResearchFetchOutcome { .. } => {
                build_runtime::handle(state, c).await
            }
            c @ CoreCommand::CreateMemory { .. } => memory::handle(state, c).await,
            c @ CoreCommand::ListMemory { .. } => memory::handle(state, c).await,
            c @ CoreCommand::SearchMemory { .. } => memory::handle(state, c).await,
            c @ CoreCommand::ArchiveMemory { .. } => memory::handle(state, c).await,
            c @ CoreCommand::ForgetMemory { .. } => memory::handle(state, c).await,
            c @ CoreCommand::MemoryViewsAndAdaptiveRecall { .. } => memory::handle(state, c).await,
            c @ CoreCommand::ModelEditProtocolRegistry { .. } => memory::handle(state, c).await,
            c @ CoreCommand::RemoteConversationChannels { .. } => memory::handle(state, c).await,
            c @ CoreCommand::PromptCachePlanner { .. } => memory::handle(state, c).await,
            c @ CoreCommand::DeclarativeRuntimeComponents { .. } => memory::handle(state, c).await,
            c @ CoreCommand::GuidedCalibrationSessions { .. } => {
                memory_runtime::handle(state, c).await
            }
            c @ CoreCommand::ExtensionConformanceKit { .. } => {
                memory_runtime::handle(state, c).await
            }
            c @ CoreCommand::PersistentAgentOrganizationRegistry { .. } => {
                memory_runtime::handle(state, c).await
            }
            c @ CoreCommand::ExecutionEnvironmentProfile { .. } => {
                memory_runtime::handle(state, c).await
            }
            c @ CoreCommand::ContextNamespace { .. } => context_namespace::handle(state, c).await,
            c @ CoreCommand::DurableBackgroundExecution { .. } => {
                durable_background_execution::handle(state, c).await
            }
            c @ CoreCommand::GetMemory { .. } => memory_runtime::handle(state, c).await,
            c @ CoreCommand::ListMemoryPending { .. } => memory_runtime::handle(state, c).await,
            c @ CoreCommand::GetMemoryConflicts { .. } => memory_runtime::handle(state, c).await,
            c @ CoreCommand::ConfirmMemory { .. } => memory_runtime::handle(state, c).await,
            c @ CoreCommand::RejectMemory { .. } => memory_runtime::handle(state, c).await,
            c @ CoreCommand::ReviseMemoryCandidate { .. } => memory_runtime::handle(state, c).await,
            c @ CoreCommand::SupersedeMemory { .. } => memory_runtime::handle(state, c).await,
            c @ CoreCommand::InstallCapability { .. } => capabilities::handle(state, c).await,
            c @ CoreCommand::ListCapabilities { .. } => capabilities::handle(state, c).await,
            c @ CoreCommand::MatchCapabilities { .. } => capabilities::handle(state, c).await,
            c @ CoreCommand::RemoveCapability { .. } => capabilities::handle(state, c).await,
            c @ CoreCommand::GetCapabilitySelection { .. } => capabilities::handle(state, c).await,
            c @ CoreCommand::PinCapabilitySelection { .. } => capabilities::handle(state, c).await,
            c @ CoreCommand::ReplaceCapabilitySelection { .. } => {
                capabilities::handle(state, c).await
            }
            c @ CoreCommand::RequestChildHandoff { .. } => capabilities::handle(state, c).await,
            c @ CoreCommand::ListChildHandoffs { .. } => capabilities::handle(state, c).await,
            c @ CoreCommand::SubmitChildRequest { .. } => capabilities::handle(state, c).await,
            c @ CoreCommand::SubmitChildReport { .. } => {
                capabilities_runtime::handle(state, c).await
            }
            c @ CoreCommand::IndexWorkspace { .. } => workspace::handle(state, c).await,
            c @ CoreCommand::RebuildIndex { .. } => workspace::handle(state, c).await,
            c @ CoreCommand::CancelWorkspaceIndex { .. } => {
                capabilities_runtime::handle(state, c).await
            }
            c @ CoreCommand::SearchWorkspaceKnowledge { .. } => {
                capabilities_runtime::handle(state, c).await
            }
            c @ CoreCommand::GetIndexStatus { .. } => workspace::handle(state, c).await,
            c @ CoreCommand::SubmitFeedback { .. } => workspace::handle(state, c).await,
            c @ CoreCommand::ListFeedback { .. } => workspace::handle(state, c).await,
            c @ CoreCommand::GetContextLedger { .. } => workspace::handle(state, c).await,
            c @ CoreCommand::ListTaskScratchpad { .. } => workspace::handle(state, c).await,
            c @ CoreCommand::ClearTaskScratchpad { .. } => {
                workspace_context::handle(state, c).await
            }
            c @ CoreCommand::SummarizeContextNow { .. } => {
                workspace_context::handle(state, c).await
            }
            c @ CoreCommand::PinContextItem { .. } => workspace_context::handle(state, c).await,
            c @ CoreCommand::ReadContextArtifact { .. } => {
                workspace_context::handle(state, c).await
            }
            c @ CoreCommand::RetainChild { .. } => workspace_children::handle(state, c).await,
            c @ CoreCommand::GetRetainedChild { .. } => workspace_children::handle(state, c).await,
            c @ CoreCommand::SendChildFollowUp { .. } => workspace_children::handle(state, c).await,
            c @ CoreCommand::ListRetainedChildren { .. } => {
                workspace_children::handle(state, c).await
            }
            c @ CoreCommand::DeleteRetainedChild { .. } => {
                workspace_children::handle(state, c).await
            }
        }
    }
}

#[cfg(test)]
mod routing_tests {
    use super::*;

    #[tokio::test]
    async fn active_task_snapshot_tracks_foreground_tasks() {
        let directory = tempfile::tempdir().expect("temp dir");
        let journal = crate::EventJournal::open(directory.path().join("active-tasks.db"))
            .expect("journal opens");
        let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal);

        assert!(!coordinator.has_active_tasks().await);
        assert!(coordinator.update_blockers().await.is_empty());
        coordinator.insert_active_task_for_test("active-task").await;
        assert!(coordinator.has_active_tasks().await);
        assert_eq!(
            coordinator.update_blockers().await,
            vec!["active-task".to_owned()]
        );
        coordinator.remove_active_task_for_test("active-task").await;
        assert!(!coordinator.has_active_tasks().await);
        assert!(coordinator.update_blockers().await.is_empty());
    }

    /// Регрессия инцидента 2026-11-30: IndexWorkspace/RebuildIndex
    /// маршрутизировались в `capabilities_runtime`, а GetTaskSnapshot/
    /// RestoreTaskSnapshot — в `models_tail`, где веток для них не было.
    /// `unreachable!` в доменном обработчике убивал командный воркер
    /// координатора, после чего Core переставал отвечать на любые команды.
    /// Тест требует, чтобы каждая команда доходила до своего домена и
    /// получала ответ вместо падения воркера.
    #[tokio::test]
    async fn workspace_index_and_snapshot_commands_reach_their_domain() {
        let journal = crate::EventJournal::open(
            tempfile::tempdir()
                .expect("temp dir")
                .path()
                .join("routing-regression.db"),
        )
        .expect("journal");
        let (coordinator, _events) = TaskCoordinator::new_with_journal(8, None, journal);

        // Индексация workspace: ответ приходит из workspace-домена даже
        // без настроенного storage journal (ошибка конфигурации, не падение).
        let (reply, response) = tokio::sync::oneshot::channel();
        coordinator
            .dispatch(CoreCommand::RebuildIndex {
                workspace_path: r"C:\does-not-exist".into(),
                enable_embeddings: false,
                reply,
            })
            .await
            .expect("RebuildIndex must be accepted");
        let rebuild = response
            .await
            .expect("command worker must stay alive after RebuildIndex");
        assert!(rebuild.is_err(), "missing workspace must fail gracefully");

        let (reply, response) = tokio::sync::oneshot::channel();
        coordinator
            .dispatch(CoreCommand::IndexWorkspace {
                workspace_path: r"C:\does-not-exist".into(),
                enable_embeddings: false,
                reply,
            })
            .await
            .expect("IndexWorkspace must be accepted");
        let index = response
            .await
            .expect("command worker must stay alive after IndexWorkspace");
        assert!(index.is_err(), "missing workspace must fail gracefully");

        // Снимки задачи: ответ из build-домена.
        let (reply, response) = tokio::sync::oneshot::channel();
        coordinator
            .dispatch(CoreCommand::GetTaskSnapshot {
                project_id: "p".into(),
                task_id: "t".into(),
                reply,
            })
            .await
            .expect("GetTaskSnapshot must be accepted");
        let snapshot = response
            .await
            .expect("command worker must stay alive after GetTaskSnapshot");
        assert!(snapshot.is_err(), "unknown task must fail gracefully");

        let (reply, response) = tokio::sync::oneshot::channel();
        coordinator
            .dispatch(CoreCommand::RestoreTaskSnapshot {
                project_id: "p".into(),
                task_id: "t".into(),
                snapshot_id: "s".into(),
                reply,
            })
            .await
            .expect("RestoreTaskSnapshot must be accepted");
        let restore = response
            .await
            .expect("command worker must stay alive after RestoreTaskSnapshot");
        assert!(restore.is_err(), "unknown snapshot must fail gracefully");

        // Воркер жив: следующая команда тоже получает ответ.
        let (reply, response) = tokio::sync::oneshot::channel();
        coordinator
            .dispatch(CoreCommand::GetTaskSnapshot {
                project_id: "p".into(),
                task_id: "t".into(),
                reply,
            })
            .await
            .expect("follow-up command must be accepted");
        let _ = response
            .await
            .expect("command worker must survive repeated commands");
    }
}
