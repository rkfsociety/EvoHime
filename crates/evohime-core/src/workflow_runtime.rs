//! Durable runtime запусков workflow (план 06.2).
//!
//! Runtime — это связка чистого контракта (`workflow`, `workflow_runner`) с
//! реальным Core execution path и durable-состоянием
//! (`evohime_local_storage::workflow_store`). Он владеет только
//! планированием и состоянием; сами эффекты выполняет инъектируемый
//! [`NodeAdapter`](crate::workflow_runtime::NodeAdapter), а approval —
//! [`WorkflowApprovalGate`](crate::workflow_runtime::WorkflowApprovalGate), который в продукте
//! ведёт к тому же approval registry, что и обычные инструменты.
//!
//! Инварианты, ради которых модуль существует:
//!
//! * узел не ставится в очередь, пока не получены и не проверены все
//!   обязательные входы;
//! * перед каждым эффектом заново сверяются graph hash, run policy, grants и
//!   разрешимость capability по реестру;
//! * dispatch marker пишется до эффекта, поэтому падение Core даёт
//!   `unknown_outcome`, а не слепой повтор;
//! * ошибка узла продолжает выполнение только по объявленной failure-ветви;
//! * события durable, монотонны и содержат только bounded projection.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::workflow::{
    ConcurrencyClass, EdgeChannel, JoinMode, NodeExecutionContext, NodeType, WorkflowGraph,
    WorkflowNode,
};
use crate::workflow_registry::{ParentCapabilities, WorkflowRegistry};
use crate::EventJournal;
use evohime_local_storage::domains::workflow::{
    NodeState, RunState, WorkflowAttemptRecord, WorkflowEventRecord, WorkflowNodeRecord,
    WorkflowRunRecord,
};
use evohime_local_storage::workflow_store as store;
use evohime_local_storage::StorageError;

/// Immutable identity of the Core-owned workflow adapter contract captured at
/// workflow admission. It is stored with the run policy and rechecked at every
/// node effect boundary; descriptor metadata never supplies grants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WorkflowCapabilityPin {
    node_id: String,
    capability_id: String,
    version: u32,
    adapter_id: String,
    input_schema_hash: String,
    output_schema_hash: String,
    descriptor_hash: String,
}

fn capability_hash<T: Serialize>(value: &T) -> Result<String, String> {
    let bytes = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    Ok(format!("sha256:{}", hex::encode(Sha256::digest(bytes))))
}

/// Returns the stable schema and complete-descriptor digests shared by the
/// execution pin and Core's workflow-builder catalog projection.
pub(crate) fn workflow_block_contract_hashes(
    descriptor: &crate::workflow_registry::BlockDescriptor,
) -> Result<(String, String, String), String> {
    Ok((
        capability_hash(&descriptor.inputs)?,
        capability_hash(&descriptor.outputs)?,
        capability_hash(descriptor)?,
    ))
}

fn workflow_capability_pins(
    graph: &WorkflowGraph,
    registry: &WorkflowRegistry,
) -> Result<Vec<WorkflowCapabilityPin>, String> {
    let mut pins = Vec::new();
    for node in &graph.nodes {
        if let Some(pin) = workflow_capability_pin(node, registry)? {
            pins.push(pin);
        }
    }
    pins.sort_by(|left, right| left.node_id.cmp(&right.node_id));
    Ok(pins)
}

fn workflow_capability_pin(
    node: &WorkflowNode,
    registry: &WorkflowRegistry,
) -> Result<Option<WorkflowCapabilityPin>, String> {
    let Some(reference) = &node.block else {
        return Ok(None);
    };
    let descriptor = registry
        .block(&reference.block_id)
        .ok_or_else(|| format!("unknown_block:{}", reference.block_id))?;
    let (input_schema_hash, output_schema_hash, descriptor_hash) =
        workflow_block_contract_hashes(descriptor)?;
    // Hash the complete registry-owned descriptor. The explicit fields above
    // remain useful for diagnostics; this digest also covers fixtures and any
    // future policy-relevant descriptor fields without silently omitting them.
    Ok(Some(WorkflowCapabilityPin {
        node_id: node.id.clone(),
        capability_id: descriptor.block_id.clone(),
        version: descriptor.block_version,
        adapter_id: format!("workflow.{}", descriptor.action_kind),
        input_schema_hash,
        output_schema_hash,
        descriptor_hash,
    }))
}

fn validate_workflow_capability_pin(
    node: &WorkflowNode,
    pins: &[WorkflowCapabilityPin],
    registry: &WorkflowRegistry,
) -> Result<(), &'static str> {
    let Some(reference) = &node.block else {
        return Ok(());
    };
    let matching_pins: Vec<_> = pins.iter().filter(|pin| pin.node_id == node.id).collect();
    if matching_pins.is_empty() {
        return Err("capability_pin_missing");
    }
    if matching_pins.len() != 1 {
        return Err("capability_pin_invalid");
    }
    let pin = matching_pins[0];
    if pin.capability_id != reference.block_id {
        return Err("capability_pin_identity_mismatch");
    }
    if pin.version != reference.block_version {
        return Err("capability_pin_version_mismatch");
    }
    let Some(descriptor) = registry.block(&reference.block_id) else {
        return Err("capability_adapter_unavailable");
    };
    let current = workflow_capability_pin(node, registry)
        .map_err(|_| "capability_descriptor_invalid")?
        .ok_or("capability_adapter_unavailable")?;
    if descriptor.block_version != pin.version
        || current.adapter_id != pin.adapter_id
        || current.input_schema_hash != pin.input_schema_hash
        || current.output_schema_hash != pin.output_schema_hash
        || current.descriptor_hash != pin.descriptor_hash
    {
        return Err("capability_pin_changed");
    }
    Ok(())
}

/// Transitional re-export: pure workflow runtime primitives live in the
/// isolated `workflow-engine` service crate.
pub use evohime_workflow::workflow_runtime::*;

impl EventJournal {
    /// Persists a workflow run and its initial node records atomically.
    pub async fn insert_workflow_run(
        &self,
        run: &WorkflowRunRecord,
        nodes: &[WorkflowNodeRecord],
    ) -> Result<(), store::WorkflowStoreError> {
        let database = self.database.lock().await;
        store::insert_run(database.connection(), run, nodes)
    }

    /// Persists a guided workflow run, its initial nodes, and recipe link in one
    /// transaction before execution begins.
    pub async fn insert_guided_workflow_run(
        &self,
        run: &WorkflowRunRecord,
        nodes: &[WorkflowNodeRecord],
        recipe_link: &evohime_local_storage::capability_recipe_store::RecipeRunLink,
    ) -> Result<(), store::WorkflowStoreError> {
        let database = self.database.lock().await;
        store::insert_run_with_recipe(database.connection(), run, nodes, recipe_link)
    }

    /// Persists an admitted workflow and its frozen schedule attribution atomically.
    pub async fn insert_scheduled_workflow_run(
        &self,
        run: &WorkflowRunRecord,
        nodes: &[WorkflowNodeRecord],
        link: &evohime_local_storage::automation_store::ScheduledWorkflowLink,
    ) -> Result<(), store::WorkflowStoreError> {
        let database = self.database.lock().await;
        store::insert_run_with_schedule_link(database.connection(), run, nodes, link)
    }

    /// Looks up an immutable recipe attribution by workflow run id.
    pub async fn capability_recipe_run_by_workflow(
        &self,
        run_id: &str,
    ) -> rusqlite::Result<Option<evohime_local_storage::capability_recipe_store::RecipeRunLink>>
    {
        let database = self.database.lock().await;
        evohime_local_storage::capability_recipe_store::get_by_run(database.connection(), run_id)
    }

    /// Looks up a recipe run by its recipe-scoped idempotency key.
    pub async fn capability_recipe_run_by_idempotency_key(
        &self,
        recipe_id: &str,
        recipe_version: u32,
        idempotency_key: &str,
    ) -> rusqlite::Result<Option<evohime_local_storage::capability_recipe_store::RecipeRunLink>>
    {
        let database = self.database.lock().await;
        evohime_local_storage::capability_recipe_store::get_by_idempotency_key(
            database.connection(),
            recipe_id,
            recipe_version,
            idempotency_key,
        )
    }

    /// Рабочий каталог запуска из снимка политики. Возврат пустой строки
    /// означает «каталог не был записан», а не «текущий каталог оболочки».
    pub async fn workflow_run_workspace(&self, run_id: &str) -> String {
        let Ok(Some(run)) = self.workflow_run(run_id).await else {
            return String::new();
        };
        serde_json::from_str::<Value>(&run.policy_json)
            .ok()
            .and_then(|policy| {
                policy
                    .get("workspace_path")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_default()
    }

    /// Loads the persisted state of one workflow run.
    pub async fn workflow_run(
        &self,
        run_id: &str,
    ) -> Result<Option<WorkflowRunRecord>, store::WorkflowStoreError> {
        let database = self.database.lock().await;
        store::get_run(database.connection(), run_id)
    }

    /// Returns whether the task still has a workflow run that may execute more
    /// nodes.
    pub async fn has_active_workflow_run(
        &self,
        task_id: &str,
    ) -> Result<bool, store::WorkflowStoreError> {
        let database = self.database.lock().await;
        store::has_active_run_for_task(database.connection(), task_id)
    }

    /// Lists workflow runs, bounded by the requested page size.
    pub async fn list_workflow_runs(
        &self,
        limit: usize,
    ) -> Result<Vec<WorkflowRunRecord>, store::WorkflowStoreError> {
        let database = self.database.lock().await;
        store::list_runs(database.connection(), limit)
    }

    /// Loads the persisted node states for one workflow run.
    pub async fn workflow_run_nodes(
        &self,
        run_id: &str,
    ) -> Result<Vec<WorkflowNodeRecord>, store::WorkflowStoreError> {
        let database = self.database.lock().await;
        store::list_nodes(database.connection(), run_id)
    }

    /// Loads execution attempts recorded for one workflow run.
    pub async fn workflow_run_attempts(
        &self,
        run_id: &str,
    ) -> Result<Vec<WorkflowAttemptRecord>, store::WorkflowStoreError> {
        let database = self.database.lock().await;
        store::list_attempts(database.connection(), run_id)
    }

    /// Lists durable events recorded for one workflow run.
    pub async fn list_workflow_events(
        &self,
        run_id: &str,
        after_sequence: i64,
        limit: usize,
    ) -> Result<Vec<WorkflowEventRecord>, store::WorkflowStoreError> {
        let database = self.database.lock().await;
        store::list_events(database.connection(), run_id, after_sequence, limit)
    }

    /// Marks a workflow run for cooperative cancellation.
    pub async fn request_workflow_cancel(
        &self,
        run_id: &str,
        now_ms: i64,
    ) -> Result<bool, store::WorkflowStoreError> {
        let database = self.database.lock().await;
        store::request_cancel(database.connection(), run_id, now_ms)
    }

    /// Recovers nonterminal runs left behind by a previous Core process.
    pub async fn recover_workflow_runs(
        &self,
        now_ms: i64,
    ) -> Result<store::RecoveryOutcome, store::WorkflowStoreError> {
        let database = self.database.lock().await;
        store::recover_after_restart(database.connection(), now_ms)
    }

    async fn append_workflow_event(
        &self,
        run_id: &str,
        node_id: &str,
        attempt_id: &str,
        event_type: &str,
        payload: &Value,
    ) -> Result<i64, store::WorkflowStoreError> {
        let database = self.database.lock().await;
        store::append_event(
            database.connection(),
            run_id,
            node_id,
            attempt_id,
            event_type,
            &payload.to_string(),
            crate::task_memory::now_millis() as i64,
        )
    }
}

// ---------------------------------------------------------------------------
// Runtime.
// ---------------------------------------------------------------------------

/// Bounded runtime that dispatches validated workflow graphs.
#[derive(Clone)]
pub struct WorkflowRuntime {
    journal: EventJournal,
    registry: Arc<WorkflowRegistry>,
    adapter: Arc<dyn NodeAdapter>,
    approvals: Arc<dyn WorkflowApprovalGate>,
    owner_id: String,
    events: Option<tokio::sync::broadcast::Sender<crate::CoreEvent>>,
    metrics: Arc<WorkflowRuntimeMetrics>,
}

/// Bounded runtime health counters. They contain no graph payloads or IDs.
#[derive(Debug, Default)]
pub struct WorkflowRuntimeMetrics {
    /// Принятые запуски.
    pub admissions_total: AtomicU64,
    /// Проверки хэша графа.
    pub graph_hash_checks_total: AtomicU64,
    /// Отправленные batch-итерации диспетчера.
    pub dispatch_batches_total: AtomicU64,
    /// Отправленные на исполнение узлы.
    pub dispatched_nodes_total: AtomicU64,
    /// Максимум одновременно готовых узлов за время работы.
    pub max_ready_nodes: AtomicU64,
}

/// Point-in-time copy of the bounded runtime health counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorkflowRuntimeMetricsSnapshot {
    /// Принятые запуски на момент снимка.
    pub admissions_total: u64,
    /// Проверки хэша графа на момент снимка.
    pub graph_hash_checks_total: u64,
    /// Отправленные batch-итерации диспетчера на момент снимка.
    pub dispatch_batches_total: u64,
    /// Отправленные узлы на момент снимка.
    pub dispatched_nodes_total: u64,
    /// Максимум одновременно готовых узлов.
    pub max_ready_nodes: u64,
}

impl WorkflowRuntimeMetrics {
    /// Снимает мгновенную копию счётчиков без блокировок.
    pub fn snapshot(&self) -> WorkflowRuntimeMetricsSnapshot {
        WorkflowRuntimeMetricsSnapshot {
            admissions_total: self.admissions_total.load(Ordering::Relaxed),
            graph_hash_checks_total: self.graph_hash_checks_total.load(Ordering::Relaxed),
            dispatch_batches_total: self.dispatch_batches_total.load(Ordering::Relaxed),
            dispatched_nodes_total: self.dispatched_nodes_total.load(Ordering::Relaxed),
            max_ready_nodes: self.max_ready_nodes.load(Ordering::Relaxed),
        }
    }

    fn observe_ready_nodes(&self, value: usize) {
        let value = value as u64;
        let mut current = self.max_ready_nodes.load(Ordering::Relaxed);
        while value > current {
            match self.max_ready_nodes.compare_exchange_weak(
                current,
                value,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(observed) => current = observed,
            }
        }
    }
}

impl WorkflowRuntime {
    /// Создаёт runtime поверх журнала событий, реестра, адаптера узлов
    /// и гейта подтверждений.
    pub fn new(
        journal: EventJournal,
        registry: Arc<WorkflowRegistry>,
        adapter: Arc<dyn NodeAdapter>,
        approvals: Arc<dyn WorkflowApprovalGate>,
        owner_id: impl Into<String>,
    ) -> Self {
        Self {
            journal,
            registry,
            adapter,
            approvals,
            owner_id: owner_id.into(),
            events: None,
            metrics: Arc::new(WorkflowRuntimeMetrics::default()),
        }
    }

    /// Подключает рассылку событий запуска подписчикам оболочки.
    pub fn with_events(mut self, events: tokio::sync::broadcast::Sender<crate::CoreEvent>) -> Self {
        self.events = Some(events);
        self
    }

    /// Доступ к реестру для регистрации блоков и провайдеров.
    pub fn registry(&self) -> &WorkflowRegistry {
        &self.registry
    }

    /// Снимок ограниченных счётчиков здоровья runtime.
    pub fn metrics(&self) -> WorkflowRuntimeMetricsSnapshot {
        self.metrics.snapshot()
    }

    /// Registers and persists an existing workflow snapshot.
    pub async fn start(&self, request: StartWorkflowRequest) -> Result<String, RuntimeError> {
        self.start_inner(request, None, None).await
    }

    /// Registers a workflow and its guided recipe link atomically before drive.
    pub async fn start_guided(
        &self,
        request: StartWorkflowRequest,
        recipe_link: evohime_local_storage::capability_recipe_store::RecipeRunLink,
    ) -> Result<String, RuntimeError> {
        self.start_inner(request, Some(recipe_link), None).await
    }

    /// Starts a schedule-owned run through the same workflow policy validation,
    /// with immutable presentation attribution committed before dispatch.
    pub async fn start_scheduled(
        &self,
        request: StartWorkflowRequest,
        link: evohime_local_storage::automation_store::ScheduledWorkflowLink,
    ) -> Result<String, RuntimeError> {
        self.start_inner(request, None, Some(link)).await
    }

    /// Регистрирует запуск: проверяет контракт, реестр и родительские
    /// возможности, затем сохраняет immutable snapshot.
    async fn start_inner(
        &self,
        request: StartWorkflowRequest,
        recipe_link: Option<evohime_local_storage::capability_recipe_store::RecipeRunLink>,
        schedule_link: Option<evohime_local_storage::automation_store::ScheduledWorkflowLink>,
    ) -> Result<String, RuntimeError> {
        request
            .graph
            .validate()
            .map_err(|errors| RuntimeError::InvalidGraph(format!("{errors:?}")))?;
        let graph = self
            .registry
            .expand_subgraphs(&request.graph)
            .map_err(|errors| {
                RuntimeError::CapabilityRejected(
                    errors
                        .iter()
                        .map(|error| error.code().to_string())
                        .collect(),
                )
            })?;
        graph
            .validate()
            .map_err(|errors| RuntimeError::InvalidGraph(format!("{errors:?}")))?;
        self.registry
            .validate_bindings(&graph, &request.parent)
            .map_err(|errors| {
                RuntimeError::CapabilityRejected(
                    errors
                        .iter()
                        .map(|error| error.code().to_string())
                        .collect(),
                )
            })?;
        let capability_pins =
            workflow_capability_pins(&graph, &self.registry).map_err(RuntimeError::InvalidGraph)?;
        self.metrics
            .admissions_total
            .fetch_add(1, Ordering::Relaxed);

        let now_ms = crate::task_memory::now_millis() as i64;
        let graph_json = serde_json::to_string(&graph)
            .map_err(|error| RuntimeError::InvalidGraph(error.to_string()))?;
        let inputs_json = serde_json::to_string(&request.inputs)
            .map_err(|error| RuntimeError::InvalidGraph(error.to_string()))?;
        let policy_json = serde_json::to_string(&json!({
            "grants": request.parent.grants,
            "budget": request.parent.budget,
            "context_allowlist": request.parent.context_allowlist,
            "max_parallel_nodes": graph.budget.max_parallel_nodes,
            "max_tokens": graph.budget.max_tokens,
            "max_tool_calls": graph.budget.max_tool_calls,
            "max_wall_clock_ms": graph.budget.max_wall_clock_ms,
            "workspace_path": request.workspace_path,
            "capability_pins": capability_pins,
        }))
        .map_err(|error| RuntimeError::InvalidGraph(error.to_string()))?;

        let record = WorkflowRunRecord {
            run_id: request.run_id.clone(),
            task_id: request.task_id.clone(),
            template_id: request.template_id.clone(),
            template_version: request.template_version,
            graph_id: graph.graph_id.clone(),
            graph_version: graph.version,
            graph_hash: graph.canonical_hash(),
            graph_json,
            inputs_json,
            policy_json,
            state: RunState::Pending,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            terminal_reason: String::new(),
            cancel_requested: false,
            lease_owner: String::new(),
            lease_expires_at_ms: 0,
        };
        let nodes: Vec<WorkflowNodeRecord> = graph
            .nodes
            .iter()
            .map(|node| WorkflowNodeRecord {
                run_id: request.run_id.clone(),
                node_id: node.id.clone(),
                action_kind: node.node_type.action_kind().to_string(),
                state: NodeState::Pending,
                attempts: 0,
                output_json: String::new(),
                error_code: String::new(),
                error_message: String::new(),
                approval_id: String::new(),
                updated_at_ms: now_ms,
            })
            .collect();
        if let Some(recipe_link) = recipe_link {
            self.journal
                .insert_guided_workflow_run(&record, &nodes, &recipe_link)
                .await?;
        } else if let Some(link) = schedule_link {
            self.journal
                .insert_scheduled_workflow_run(&record, &nodes, &link)
                .await?;
        } else {
            self.journal.insert_workflow_run(&record, &nodes).await?;
        }
        self.emit(
            &request.run_id,
            "",
            "",
            "workflow.run_started",
            json!({
                "template_id": request.template_id,
                "template_version": request.template_version,
                "graph_hash": record.graph_hash,
                "nodes": nodes.len(),
            }),
        )
        .await;
        Ok(request.run_id)
    }

    /// Прогоняет запуск настолько далеко, насколько позволяют входы, approval
    /// и отмена. Метод идемпотентен: повторный вызов после approval
    /// продолжает с того же места.
    pub async fn drive(&self, run_id: &str) -> Result<DriveOutcome, RuntimeError> {
        let run = self
            .journal
            .workflow_run(run_id)
            .await?
            .ok_or_else(|| RuntimeError::UnknownRun(run_id.to_string()))?;
        if run.state.is_terminal() {
            return Ok(DriveOutcome {
                run_id: run_id.to_string(),
                state: run.state,
                executed_nodes: Vec::new(),
                waiting_approval: Vec::new(),
            });
        }

        let graph: WorkflowGraph = serde_json::from_str(&run.graph_json)
            .map_err(|error| RuntimeError::InvalidGraph(error.to_string()))?;
        let actual_hash = graph.canonical_hash();
        self.metrics
            .graph_hash_checks_total
            .fetch_add(1, Ordering::Relaxed);
        if actual_hash != run.graph_hash {
            return Err(RuntimeError::GraphHashMismatch {
                expected: run.graph_hash.clone(),
                actual: actual_hash,
            });
        }
        let parent = parent_from_policy(&run.policy_json);

        let now_ms = crate::task_memory::now_millis() as i64;
        let acquired = {
            let database = self.journal.database.lock().await;
            store::acquire_lease(
                database.connection(),
                run_id,
                &self.owner_id,
                now_ms + LEASE_MS,
                now_ms,
            )?
        };
        if !acquired {
            return Err(RuntimeError::Busy(run_id.to_string()));
        }

        let outcome = self.drive_locked(&run, &graph, &parent, &actual_hash).await;

        {
            let now_ms = crate::task_memory::now_millis() as i64;
            let database = self.journal.database.lock().await;
            store::release_lease(database.connection(), run_id, &self.owner_id, now_ms)?;
        }
        outcome
    }

    async fn drive_locked(
        &self,
        run: &WorkflowRunRecord,
        graph: &WorkflowGraph,
        parent: &ParentCapabilities,
        graph_hash: &str,
    ) -> Result<DriveOutcome, RuntimeError> {
        let run_id = run.run_id.as_str();
        let mut executed = Vec::new();
        let mut waiting = Vec::new();

        loop {
            let current = self
                .journal
                .workflow_run(run_id)
                .await?
                .ok_or_else(|| RuntimeError::UnknownRun(run_id.to_string()))?;
            if current.state.is_terminal() {
                return Ok(DriveOutcome {
                    run_id: run_id.to_string(),
                    state: current.state,
                    executed_nodes: executed,
                    waiting_approval: waiting,
                });
            }
            let nodes = self.journal.workflow_run_nodes(run_id).await?;
            let states: BTreeMap<String, WorkflowNodeRecord> = nodes
                .iter()
                .map(|node| (node.node_id.clone(), node.clone()))
                .collect();

            if current.cancel_requested {
                self.cancel_open_nodes(run_id, &states).await?;
                self.finish_run(run_id, RunState::Cancelled, "cancelled")
                    .await?;
                return Ok(DriveOutcome {
                    run_id: run_id.to_string(),
                    state: RunState::Cancelled,
                    executed_nodes: executed,
                    waiting_approval: waiting,
                });
            }

            // Узлы, потерявшие возможность выполниться, помечаются до выбора
            // готовых: иначе запуск завис бы, ожидая вход, которого уже не
            // будет.
            let blocked = self.mark_blocked_nodes(run_id, graph, &states).await?;
            if blocked {
                continue;
            }

            let ready = ready_nodes(graph, &states);
            self.metrics.observe_ready_nodes(ready.len());
            if ready.is_empty() {
                let terminal = terminal_state(graph, &states);
                if let Some((state, reason)) = terminal {
                    self.finish_run(run_id, state, &reason).await?;
                    return Ok(DriveOutcome {
                        run_id: run_id.to_string(),
                        state,
                        executed_nodes: executed,
                        waiting_approval: waiting,
                    });
                }
                // Единственная нетерминальная причина отсутствия готовых
                // узлов — ожидание approval.
                let state = if states
                    .values()
                    .any(|node| node.state == NodeState::WaitingApproval)
                {
                    RunState::WaitingApproval
                } else {
                    RunState::Interrupted
                };
                self.set_run_state(run_id, state, "").await?;
                return Ok(DriveOutcome {
                    run_id: run_id.to_string(),
                    state,
                    executed_nodes: executed,
                    waiting_approval: waiting,
                });
            }

            self.set_run_state(run_id, RunState::Running, "").await?;

            // Bounded fan-out: параллельно выполняются только узлы, явно
            // объявившие безопасную семантику; всё с побочным эффектом или
            // состоянием идёт по одному.
            let batch = select_batch(graph, &ready, graph.budget.max_parallel_nodes as usize);
            self.metrics
                .dispatch_batches_total
                .fetch_add(1, Ordering::Relaxed);
            self.metrics
                .dispatched_nodes_total
                .fetch_add(batch.len() as u64, Ordering::Relaxed);
            let mut progressed = false;
            for node_id in &batch {
                let Some(node) = graph.node(node_id) else {
                    return Err(RuntimeError::InvalidGraph("validated node missing".into()));
                };
                match self
                    .execute_node(run, graph, graph_hash, node, parent, &states)
                    .await?
                {
                    NodeStep::Executed => {
                        executed.push(node_id.clone());
                        progressed = true;
                    }
                    NodeStep::WaitingApproval => {
                        waiting.push(node_id.clone());
                    }
                    NodeStep::Cancelled => {
                        progressed = true;
                    }
                    NodeStep::Deferred => {}
                }
            }
            if !progressed {
                let state = if waiting.is_empty() {
                    RunState::Interrupted
                } else {
                    RunState::WaitingApproval
                };
                self.set_run_state(run_id, state, "").await?;
                return Ok(DriveOutcome {
                    run_id: run_id.to_string(),
                    state,
                    executed_nodes: executed,
                    waiting_approval: waiting,
                });
            }
        }
    }

    async fn execute_node(
        &self,
        run: &WorkflowRunRecord,
        graph: &WorkflowGraph,
        graph_hash: &str,
        node: &WorkflowNode,
        parent: &ParentCapabilities,
        states: &BTreeMap<String, WorkflowNodeRecord>,
    ) -> Result<NodeStep, RuntimeError> {
        let run_id = run.run_id.as_str();

        // Повторная проверка перед эффектом: hash графа, разрешимость
        // capability и родительские возможности. Между постановкой в очередь и
        // запуском могли измениться и реестр, и окружение.
        if graph_hash != run.graph_hash {
            return Err(RuntimeError::GraphHashMismatch {
                expected: run.graph_hash.clone(),
                actual: graph_hash.to_string(),
            });
        }
        if node.block.is_some() {
            let pin_result = (|| {
                let run_policy: Value =
                    serde_json::from_str(&run.policy_json).map_err(|_| "capability_pin_invalid")?;
                let pins_value = run_policy
                    .get("capability_pins")
                    .cloned()
                    .ok_or("capability_pin_missing")?;
                let pins: Vec<WorkflowCapabilityPin> =
                    serde_json::from_value(pins_value).map_err(|_| "capability_pin_invalid")?;
                validate_workflow_capability_pin(node, &pins, &self.registry)?;
                Ok::<(), &'static str>(())
            })();
            if let Err(code) = pin_result {
                if matches!(
                    code,
                    "capability_adapter_unavailable"
                        | "capability_descriptor_invalid"
                        | "capability_pin_changed"
                ) {
                    self.emit(
                        run_id,
                        &node.id,
                        "",
                        "workflow.node_adapter_deferred",
                        json!({"reason_code": code}),
                    )
                    .await;
                    return Ok(NodeStep::Deferred);
                }
                self.fail_node(
                    run_id,
                    node,
                    0,
                    code,
                    "pinned capability contract unavailable or changed",
                    NodeState::Failed,
                )
                .await?;
                return Ok(NodeStep::Executed);
            }
        }
        let single = single_node_graph(graph, node);
        if let Err(errors) = self.registry.validate_bindings(&single, parent) {
            let codes: Vec<String> = errors.iter().map(|e| e.code().to_string()).collect();
            self.fail_node(
                run_id,
                node,
                0,
                &codes.join(","),
                "capability rejected before dispatch",
                NodeState::Failed,
            )
            .await?;
            return Ok(NodeStep::Executed);
        }

        if node.execution.approval.required {
            match self.approvals.decide(run_id, node).await {
                ApprovalOutcome::Approved => {
                    // Only a previously parked node has an authoritative request ID.
                    // Missing evidence must not change the gate's decision.
                    if let Some(record) = states.get(&node.id).filter(|record| {
                        record.state == NodeState::WaitingApproval
                            && self
                                .approvals
                                .confirms_grant(run_id, &node.id, &record.approval_id)
                    }) {
                        if let Err(error) = self
                            .journal
                            .append_workflow_event(
                                run_id,
                                &node.id,
                                "",
                                "workflow.node_approved",
                                &json!({"approval_id": record.approval_id}),
                            )
                            .await
                        {
                            tracing::warn!(event = "workflow.approval_capture_unavailable", %error);
                        }
                    }
                }
                ApprovalOutcome::Denied => {
                    self.terminate_node(
                        run_id,
                        node,
                        0,
                        NodeState::Denied,
                        "approval_denied",
                        "подтверждение отклонено",
                    )
                    .await?;
                    return Ok(NodeStep::Executed);
                }
                ApprovalOutcome::Pending { approval_id } => {
                    let now_ms = crate::task_memory::now_millis() as i64;
                    {
                        let database = self.journal.database.lock().await;
                        store::set_node_approval(
                            database.connection(),
                            run_id,
                            &node.id,
                            &approval_id,
                            now_ms,
                        )?;
                    }
                    self.emit(
                        run_id,
                        &node.id,
                        "",
                        "workflow.node_waiting_approval",
                        json!({
                            "approval_id": approval_id,
                            "reason": node
                                .execution
                                .approval
                                .reason
                                .clone()
                                .unwrap_or_default(),
                        }),
                    )
                    .await;
                    return Ok(NodeStep::WaitingApproval);
                }
            }
        }

        let inputs = match collect_inputs(graph, node, states) {
            Ok(inputs) => inputs,
            Err(error) => {
                self.fail_node(
                    run_id,
                    node,
                    0,
                    &error.code,
                    &error.message,
                    NodeState::Failed,
                )
                .await?;
                return Ok(NodeStep::Executed);
            }
        };

        let max_attempts = node.execution.retry.max_attempts.max(1);
        let timeout = Duration::from_millis(node.execution.timeout_ms.max(1));
        let input_hash = hash_value(&json!(inputs));
        let mut attempt_number = 0u32;
        let mut last_error: Option<NodeError> = None;
        let mut retried = false;

        while attempt_number < max_attempts {
            attempt_number += 1;
            // Отмена проверяется перед каждой попыткой, а не только перед
            // узлом: длинный retry не должен переживать остановку запуска.
            if self.cancel_requested(run_id).await? {
                self.terminate_node(
                    run_id,
                    node,
                    attempt_number.saturating_sub(1),
                    NodeState::Cancelled,
                    "cancelled",
                    "запуск отменён",
                )
                .await?;
                return Ok(NodeStep::Cancelled);
            }

            let attempt_id = format!("{run_id}:{}:{attempt_number}", node.id);
            let now_ms = crate::task_memory::now_millis() as i64;
            {
                let database = self.journal.database.lock().await;
                store::begin_attempt(
                    database.connection(),
                    &WorkflowAttemptRecord {
                        attempt_id: attempt_id.clone(),
                        run_id: run_id.to_string(),
                        node_id: node.id.clone(),
                        attempt: attempt_number,
                        graph_hash: run.graph_hash.clone(),
                        input_hash: input_hash.clone(),
                        dispatched_at_ms: now_ms,
                        completed_at_ms: None,
                        outcome: String::new(),
                        error_code: String::new(),
                    },
                )?;
            }
            self.emit(
                run_id,
                &node.id,
                &attempt_id,
                "workflow.node_started",
                json!({
                    "action_kind": node.node_type.action_kind(),
                    "attempt": attempt_number,
                    "retry": retried,
                }),
            )
            .await;

            let invocation = NodeInvocation {
                context: NodeExecutionContext {
                    workflow_run_id: run_id.to_string(),
                    node_id: node.id.clone(),
                    attempt_id: attempt_id.clone(),
                    graph_hash: run.graph_hash.clone(),
                },
                node,
                inputs: inputs.clone(),
                parent,
                registry: &self.registry,
            };
            let result = match tokio::time::timeout(timeout, self.adapter.execute(invocation)).await
            {
                Ok(result) => result,
                Err(_) => Err(NodeError {
                    code: "timeout".into(),
                    message: "узел не уложился в timeout".into(),
                    retryable: true,
                }),
            };

            match result {
                Ok(success) => {
                    if let Err(error) = check_acceptance(node, &success) {
                        self.close_attempt(&attempt_id, "failed", &error.code)
                            .await?;
                        last_error = Some(error);
                        break;
                    }
                    self.close_attempt(&attempt_id, "succeeded", "").await?;
                    let state = if success.degraded {
                        NodeState::Degraded
                    } else {
                        NodeState::Succeeded
                    };
                    let output = serde_json::to_string(&success.output).unwrap_or_default();
                    let now_ms = crate::task_memory::now_millis() as i64;
                    {
                        let database = self.journal.database.lock().await;
                        store::update_node_state(
                            database.connection(),
                            store::UpdateNodeStateInput {
                                run_id,
                                node_id: &node.id,
                                state,
                                attempts: attempt_number,
                                output_json: &output,
                                error_code: "",
                                error_message: "",
                                now_ms,
                            },
                        )?;
                        if state == NodeState::Succeeded {
                            crate::workflow_trace::check_dispatch(
                                &database,
                                run_id,
                                node,
                                &attempt_id,
                                &inputs,
                                &self.registry,
                            );
                        }
                    }
                    self.emit(
                        run_id,
                        &node.id,
                        &attempt_id,
                        if success.degraded {
                            "workflow.node_degraded"
                        } else {
                            "workflow.node_succeeded"
                        },
                        json!({
                            "attempt": attempt_number,
                            "status": bounded_text(&success.status),
                            "evidence": success.evidence,
                        }),
                    )
                    .await;
                    return Ok(NodeStep::Executed);
                }
                Err(error) => {
                    self.close_attempt(&attempt_id, "failed", &error.code)
                        .await?;
                    let retryable = is_retryable(node, &error) && attempt_number < max_attempts;
                    last_error = Some(error);
                    if !retryable {
                        break;
                    }
                    retried = true;
                    let backoff = node
                        .execution
                        .retry
                        .backoff_ms
                        .saturating_mul(u64::from(attempt_number))
                        .min(node.execution.timeout_ms);
                    if backoff > 0 {
                        tokio::time::sleep(Duration::from_millis(backoff)).await;
                    }
                }
            }
        }

        let error = last_error.unwrap_or_else(|| NodeError::permanent("unknown", "нет результата"));
        // Исчерпанный retry по повторяемой ошибке — это dead letter; ошибка,
        // которую повторять нельзя, — обычный отказ. Смешивать их нельзя:
        // первая говорит «внешняя система не отвечает», вторая — «так делать
        // нельзя».
        let state = if error.code == "unknown_outcome" {
            NodeState::UnknownOutcome
        } else if error.retryable && attempt_number >= max_attempts && max_attempts > 1 {
            NodeState::DeadLetter
        } else if error.code == "timeout" {
            NodeState::TimedOut
        } else {
            NodeState::Failed
        };
        self.fail_node(
            run_id,
            node,
            attempt_number,
            &error.code,
            &error.message,
            state,
        )
        .await?;
        Ok(NodeStep::Executed)
    }

    async fn cancel_requested(&self, run_id: &str) -> Result<bool, RuntimeError> {
        Ok(self
            .journal
            .workflow_run(run_id)
            .await?
            .map(|run| run.cancel_requested)
            .unwrap_or(false))
    }

    async fn close_attempt(
        &self,
        attempt_id: &str,
        outcome: &str,
        error_code: &str,
    ) -> Result<(), RuntimeError> {
        let now_ms = crate::task_memory::now_millis() as i64;
        let database = self.journal.database.lock().await;
        store::finish_attempt(
            database.connection(),
            attempt_id,
            outcome,
            error_code,
            now_ms,
        )?;
        Ok(())
    }

    async fn fail_node(
        &self,
        run_id: &str,
        node: &WorkflowNode,
        attempts: u32,
        error_code: &str,
        message: &str,
        state: NodeState,
    ) -> Result<(), RuntimeError> {
        self.terminate_node(run_id, node, attempts, state, error_code, message)
            .await
    }

    async fn terminate_node(
        &self,
        run_id: &str,
        node: &WorkflowNode,
        attempts: u32,
        state: NodeState,
        error_code: &str,
        message: &str,
    ) -> Result<(), RuntimeError> {
        let now_ms = crate::task_memory::now_millis() as i64;
        {
            let database = self.journal.database.lock().await;
            store::update_node_state(
                database.connection(),
                store::UpdateNodeStateInput {
                    run_id,
                    node_id: &node.id,
                    state,
                    attempts,
                    output_json: "",
                    error_code,
                    error_message: &bounded_text(message),
                    now_ms,
                },
            )?;
        }
        let event_type = match state {
            NodeState::Cancelled => "workflow.node_cancelled",
            NodeState::Denied => "workflow.node_denied",
            NodeState::DeadLetter => "workflow.node_dead_letter",
            NodeState::TimedOut => "workflow.node_timed_out",
            _ => "workflow.node_failed",
        };
        self.emit(
            run_id,
            &node.id,
            "",
            event_type,
            json!({
                "attempt": attempts,
                "error_code": error_code,
                "message": bounded_text(message),
            }),
        )
        .await;
        Ok(())
    }

    /// Помечает узлы, чьи обязательные входы уже недостижимы. Возвращает
    /// `true`, если состояние изменилось.
    async fn mark_blocked_nodes(
        &self,
        run_id: &str,
        graph: &WorkflowGraph,
        states: &BTreeMap<String, WorkflowNodeRecord>,
    ) -> Result<bool, RuntimeError> {
        let mut changed = false;
        for node in &graph.nodes {
            let Some(record) = states.get(&node.id) else {
                continue;
            };
            if record.state.is_terminal() {
                continue;
            }
            if let Some(blocking) = blocking_dependency(graph, node, states) {
                let now_ms = crate::task_memory::now_millis() as i64;
                {
                    let database = self.journal.database.lock().await;
                    store::update_node_state(
                        database.connection(),
                        store::UpdateNodeStateInput {
                            run_id,
                            node_id: &node.id,
                            state: NodeState::Blocked,
                            attempts: record.attempts,
                            output_json: "",
                            error_code: "dependency_failed",
                            error_message: &bounded_text(&format!(
                                "зависимость {blocking} не выполнена"
                            )),
                            now_ms,
                        },
                    )?;
                }
                self.emit(
                    run_id,
                    &node.id,
                    "",
                    "workflow.node_blocked",
                    json!({ "blocking_dependency": blocking }),
                )
                .await;
                changed = true;
            }
        }
        Ok(changed)
    }

    async fn cancel_open_nodes(
        &self,
        run_id: &str,
        states: &BTreeMap<String, WorkflowNodeRecord>,
    ) -> Result<(), RuntimeError> {
        for record in states.values() {
            if record.state.is_terminal() {
                continue;
            }
            let now_ms = crate::task_memory::now_millis() as i64;
            {
                let database = self.journal.database.lock().await;
                store::update_node_state(
                    database.connection(),
                    store::UpdateNodeStateInput {
                        run_id,
                        node_id: &record.node_id,
                        state: NodeState::Cancelled,
                        attempts: record.attempts,
                        output_json: "",
                        error_code: "cancelled",
                        error_message: "",
                        now_ms,
                    },
                )?;
            }
            self.emit(
                run_id,
                &record.node_id,
                "",
                "workflow.node_cancelled",
                json!({ "attempt": record.attempts }),
            )
            .await;
        }
        Ok(())
    }

    async fn set_run_state(
        &self,
        run_id: &str,
        state: RunState,
        reason: &str,
    ) -> Result<(), RuntimeError> {
        let now_ms = crate::task_memory::now_millis() as i64;
        let database = self.journal.database.lock().await;
        store::update_run_state(database.connection(), run_id, state, reason, now_ms)?;
        Ok(())
    }

    async fn finish_run(
        &self,
        run_id: &str,
        state: RunState,
        reason: &str,
    ) -> Result<(), RuntimeError> {
        self.set_run_state(run_id, state, reason).await?;
        let event_type = match state {
            RunState::Completed => "workflow.run_completed",
            RunState::Cancelled => "workflow.run_cancelled",
            RunState::Degraded => "workflow.run_degraded",
            _ => "workflow.run_failed",
        };
        self.emit(
            run_id,
            "",
            "",
            event_type,
            json!({ "reason": bounded_text(reason) }),
        )
        .await;
        Ok(())
    }

    async fn emit(
        &self,
        run_id: &str,
        node_id: &str,
        attempt_id: &str,
        event_type: &str,
        payload: Value,
    ) {
        let sequence = self
            .journal
            .append_workflow_event(run_id, node_id, attempt_id, event_type, &payload)
            .await
            .unwrap_or(-1);
        if let Some(events) = &self.events {
            let projection = WorkflowEventProjection {
                run_id: run_id.to_string(),
                sequence,
                node_id: node_id.to_string(),
                event_type: event_type.to_string(),
                state: payload
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                attempt: payload
                    .get("attempt")
                    .and_then(Value::as_u64)
                    .unwrap_or_default() as u32,
                error_code: payload
                    .get("error_code")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                message: payload
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            };
            let _ = events.send(crate::CoreEvent::WorkflowProgress {
                run_id: run_id.to_string(),
                projection: Box::new(projection),
            });
        }
    }

    /// Bounded projection запуска для IPC.
    pub async fn projection(
        &self,
        run_id: &str,
    ) -> Result<Option<WorkflowRunProjection>, RuntimeError> {
        let Some(run) = self.journal.workflow_run(run_id).await? else {
            return Ok(None);
        };
        let graph: WorkflowGraph = serde_json::from_str(&run.graph_json)
            .map_err(|error| RuntimeError::InvalidGraph(error.to_string()))?;
        let nodes = self.journal.workflow_run_nodes(run_id).await?;
        let mut node_index = BTreeMap::<&str, &WorkflowNode>::new();
        for node in &graph.nodes {
            node_index.entry(node.id.as_str()).or_insert(node);
        }
        let mut dependency_index = BTreeMap::<&str, BTreeSet<String>>::new();
        for edge in &graph.edges {
            dependency_index
                .entry(edge.to_node.as_str())
                .or_default()
                .insert(edge.from_node.clone());
        }
        let projection = WorkflowRunProjection {
            run_id: run.run_id.clone(),
            task_id: run.task_id.clone(),
            template_id: run.template_id.clone(),
            template_version: run.template_version,
            graph_id: run.graph_id.clone(),
            graph_version: run.graph_version,
            graph_hash: run.graph_hash.clone(),
            state: run.state.as_str().to_string(),
            terminal_reason: bounded_text(&run.terminal_reason),
            created_at_ms: run.created_at_ms,
            updated_at_ms: run.updated_at_ms,
            nodes: nodes
                .iter()
                .map(|record| WorkflowNodeProjection {
                    node_id: record.node_id.clone(),
                    action_kind: record.action_kind.clone(),
                    role: node_index
                        .get(record.node_id.as_str())
                        .map(|node| node_role(node))
                        .unwrap_or_default(),
                    state: record.state.as_str().to_string(),
                    attempts: record.attempts,
                    error_code: record.error_code.clone(),
                    message: bounded_text(&record.error_message),
                    approval_id: record.approval_id.clone(),
                    dependencies: dependency_index
                        .get(record.node_id.as_str())
                        .map(|dependencies| dependencies.iter().cloned().collect())
                        .unwrap_or_default(),
                })
                .collect(),
        };
        Ok(Some(projection))
    }
}

enum NodeStep {
    Executed,
    WaitingApproval,
    Cancelled,
    Deferred,
}

/// Роль узла в терминах продукта: она безопасна для renderer, в отличие от
/// цели и контекста child.
fn node_role(node: &WorkflowNode) -> String {
    match &node.node_type {
        NodeType::Child { child } => child.role.clone(),
        NodeType::ContextProvider { provider } => provider.provider_id.clone(),
        NodeType::McpTool { mcp } => format!("{}:{}", mcp.server_id, mcp.tool_name),
        NodeType::Tool { tool } => tool.tool_name.clone(),
        other => other.action_kind().to_string(),
    }
}

/// Граф из одного узла: используется для повторной проверки capability прямо
/// перед эффектом, без повторной валидации всего графа.
fn single_node_graph(graph: &WorkflowGraph, node: &WorkflowNode) -> WorkflowGraph {
    WorkflowGraph {
        contract: graph.contract.clone(),
        graph_id: graph.graph_id.clone(),
        version: graph.version,
        entry_node: node.id.clone(),
        nodes: vec![node.clone()],
        edges: Vec::new(),
        budget: graph.budget,
    }
}

fn parent_from_policy(policy_json: &str) -> ParentCapabilities {
    #[derive(Deserialize)]
    struct Policy {
        #[serde(default)]
        grants: BTreeSet<String>,
        #[serde(default)]
        budget: Option<crate::workflow::NodeBudget>,
        #[serde(default)]
        context_allowlist: BTreeSet<String>,
    }
    let parsed: Policy = serde_json::from_str(policy_json).unwrap_or(Policy {
        grants: BTreeSet::new(),
        budget: None,
        context_allowlist: BTreeSet::new(),
    });
    ParentCapabilities {
        grants: parsed.grants,
        budget: parsed.budget.unwrap_or(crate::workflow::NodeBudget {
            max_tokens: u64::MAX,
            max_seconds: u64::MAX,
            max_tool_calls: u64::MAX,
        }),
        context_allowlist: parsed.context_allowlist,
    }
}

/// Зависимость, из-за которой узел больше не может выполниться.
fn blocking_dependency(
    graph: &WorkflowGraph,
    node: &WorkflowNode,
    states: &BTreeMap<String, WorkflowNodeRecord>,
) -> Option<String> {
    let mut has_incoming = false;
    let mut failure_alive = false;
    let mut data_edges = 0usize;
    let mut satisfied = 0usize;
    let mut lost: Option<String> = None;
    for edge in graph.edges.iter().filter(|edge| edge.to_node == node.id) {
        has_incoming = true;
        let state = states.get(&edge.from_node).map(|record| record.state);
        match edge.channel {
            EdgeChannel::Failure => {
                // Failure-ветвь жива, пока её источник не завершился успехом.
                failure_alive |= state
                    .map(|state| !state.is_terminal() || is_failure(state))
                    .unwrap_or(false);
            }
            EdgeChannel::Data => {
                data_edges += 1;
                match state {
                    Some(state) if is_success(state) => satisfied += 1,
                    Some(state) if state.is_terminal() => {
                        lost.get_or_insert_with(|| edge.from_node.clone());
                    }
                    _ => return None,
                }
            }
        }
    }
    if !has_incoming || failure_alive {
        return None;
    }
    match node.join {
        JoinMode::All => lost,
        JoinMode::Any => {
            if satisfied == 0 && data_edges > 0 {
                lost
            } else {
                None
            }
        }
    }
}

fn bounded_text(value: &str) -> String {
    value.chars().take(MAX_EVENT_MESSAGE_CHARS).collect()
}

fn hash_value(value: &Value) -> String {
    let mut hasher = Sha256::new();
    hasher.update(value.to_string().as_bytes());
    hex::encode(hasher.finalize())
}

#[cfg(test)]
#[path = "workflow_runtime_tests.rs"]
mod tests;
