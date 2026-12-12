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

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::workflow::{
    ConcurrencyClass, EdgeChannel, JoinMode, NodeExecutionContext, NodeType, WorkflowGraph,
    WorkflowNode,
};
use crate::workflow_registry::{ParentCapabilities, WorkflowRegistry};

use evohime_local_storage::domains::workflow::{NodeState, RunState, WorkflowNodeRecord};
use evohime_local_storage::workflow_store as store;
use evohime_local_storage::StorageError;

/// Потолок текста ошибки в projection и событиях.
pub const MAX_EVENT_MESSAGE_CHARS: usize = 512;
/// Срок аренды запуска. После истечения запуск может продолжить другой Core.
pub const LEASE_MS: i64 = 60_000;
/// Максимум элементов batch-итерации по умолчанию.
pub const DEFAULT_BATCH_ITEMS: usize = 16;

// ---------------------------------------------------------------------------
// Контракт адаптера узла.
// ---------------------------------------------------------------------------

/// Успешный результат узла.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeSuccess {
    /// JSON-вывод узла, ограниченный контракт узла.
    pub output: Value,
    /// Число подтверждающих evidence. Проверяется по acceptance contract.
    pub evidence: u32,
    /// Статус узла (`accepted`, `degraded`, ...). Проверяется по allowed
    /// statuses, если они объявлены.
    pub status: String,
    /// Источник недоступен или устарел: результат честно помечается
    /// вырожденным, а не выдаётся за уверенный.
    pub degraded: bool,
}

impl NodeSuccess {
    /// Создаёт принятый результат без evidence и без деградации.
    pub fn new(output: Value) -> Self {
        Self {
            output,
            evidence: 0,
            status: "accepted".into(),
            degraded: false,
        }
    }

    /// Задаёт число подтверждающих evidence.
    pub fn with_evidence(mut self, evidence: u32) -> Self {
        self.evidence = evidence;
        self
    }

    /// Помечает результат вырожденным и задаёт статус деградации.
    pub fn degraded(mut self, status: &str) -> Self {
        self.degraded = true;
        self.status = status.into();
        self
    }
}

/// Ошибка узла. `retryable` — свойство ошибки, а не желание вызывающего:
/// повтор дополнительно ограничен acceptance contract узла.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeError {
    /// Стабильный код ошибки узла.
    pub code: String,
    /// Короткое человекочитаемое описание, без секретов.
    pub message: String,
    /// Свойство ошибки: допускает ли повтор.
    pub retryable: bool,
}

impl NodeError {
    /// Создаёт неповторяемую ошибку.
    pub fn permanent(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: false,
        }
    }

    /// Создаёт повторяемую ошибку.
    pub fn transient(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: true,
        }
    }
}

/// Всё, что узел получает на вход. Ни prompt родителя, ни произвольный
/// контекст запуска сюда не попадают: только объявленные входы и уже
/// проверенные capability.
pub struct NodeInvocation<'a> {
    /// Контекст исполнения (run, attempt, рабочие границы).
    pub context: NodeExecutionContext,
    /// Узел графа, который исполняется.
    pub node: &'a WorkflowNode,
    /// Объявленные входы узла после резолва.
    pub inputs: BTreeMap<String, Value>,
    /// Проверенные capability родительского запуска.
    pub parent: &'a ParentCapabilities,
    /// Реестр блоков, провайдеров, MCP-серверов и подграфов.
    pub registry: &'a WorkflowRegistry,
}

/// Future returned by [`NodeAdapter::execute`] for one node invocation.
pub type NodeFuture<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<NodeSuccess, NodeError>> + Send + 'a>,
>;

/// Выполняет реальную работу узла: child request, tool call, `mcp_call`,
/// контекстный провайдер или deterministic-операция Core.
pub trait NodeAdapter: Send + Sync {
    /// Executes one node invocation and reports success or a node error.
    fn execute<'a>(&'a self, invocation: NodeInvocation<'a>) -> NodeFuture<'a>;
}

/// Результат запроса подтверждения.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalOutcome {
    /// The approval was granted.
    Approved,
    /// The approval was denied.
    Denied,
    /// Решение ещё не принято. `approval_id` — тот же идентификатор, который
    /// разрешает существующая команда `ResolveApproval`.
    Pending {
        /// Identifier usable with the existing `ResolveApproval` command.
        approval_id: String,
    },
}

/// Future returned by [`WorkflowApprovalGate::decide`] for one node.
pub type ApprovalFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = ApprovalOutcome> + Send + 'a>>;

/// Source of approval decisions for workflow nodes.
pub trait WorkflowApprovalGate: Send + Sync {
    /// Resolves the approval outcome for one node of a run.
    fn decide<'a>(&'a self, run_id: &'a str, node: &'a WorkflowNode) -> ApprovalFuture<'a>;

    /// Confirms a previously issued grant for trace capture without creating a request.
    /// Gates without durable request identity cannot attest a matching decision.
    fn confirms_grant(&self, _run_id: &str, _node_id: &str, _approval_id: &str) -> bool {
        false
    }
}

/// Реестр подтверждений workflow.
///
/// Он не заводит второй механизм approval: идентификатор здесь тот же UUID,
/// который renderer разрешает существующей командой `ResolveApproval`, а
/// решение приходит из того же места, что и для обычных инструментов.
/// Собственная таблица нужна ровно для одного: отличить «ещё не решено» от
/// «отклонено», потому что запуск не должен выполнять узел ни в том, ни в
/// другом случае, но состояния это разные.
#[derive(Default)]
pub struct WorkflowApprovalRegistry {
    pending: std::sync::Mutex<BTreeMap<(String, String), String>>,
    decisions: std::sync::Mutex<BTreeMap<String, bool>>,
}

impl WorkflowApprovalRegistry {
    /// Создаёт пустой реестр подтверждений.
    pub fn new() -> Self {
        Self::default()
    }

    /// Возвращает идентификатор подтверждения узла, создавая его при первом
    /// обращении. Повторный вызов даёт тот же идентификатор, поэтому
    /// перезапуск драйвера не плодит карточки.
    pub fn approval_id(&self, run_id: &str, node_id: &str) -> String {
        let key = (run_id.to_owned(), node_id.to_owned());
        let mut pending = match self.pending.lock() {
            Ok(guard) => guard,
            Err(error) => {
                tracing::error!("workflow approval registry lock poisoned: recovering state");
                error.into_inner()
            }
        };
        pending
            .entry(key)
            .or_insert_with(|| uuid::Uuid::new_v4().to_string())
            .clone()
    }

    /// Записывает решение по подтверждению. Возвращает `false`, если
    /// идентификатор неизвестен: карточка из другого запуска не применяется.
    pub fn resolve(&self, approval_id: &str, granted: bool) -> bool {
        let known = match self.pending.lock() {
            Ok(guard) => guard.values().any(|value| value == approval_id),
            Err(error) => {
                tracing::error!("workflow approval registry lock poisoned: recovering state");
                error
                    .into_inner()
                    .values()
                    .any(|value| value == approval_id)
            }
        };
        if !known {
            return false;
        }
        match self.decisions.lock() {
            Ok(mut decisions) => {
                decisions.insert(approval_id.to_string(), granted);
            }
            Err(error) => {
                tracing::error!("workflow approval registry lock poisoned: recovering state");
                error.into_inner().insert(approval_id.to_string(), granted);
            }
        }
        true
    }

    /// Запуск, которому принадлежит подтверждение. Нужен, чтобы после
    /// решения продолжить именно его.
    pub fn run_for(&self, approval_id: &str) -> Option<String> {
        match self.pending.lock() {
            Ok(pending) => pending
                .iter()
                .find(|(_, value)| value.as_str() == approval_id)
                .map(|((run_id, _), _)| run_id.clone()),
            Err(error) => {
                tracing::error!("workflow approval registry lock poisoned: recovering state");
                error
                    .into_inner()
                    .iter()
                    .find(|(_, value)| value.as_str() == approval_id)
                    .map(|((run_id, _), _)| run_id.clone())
            }
        }
    }

    /// Возвращает записанное решение по подтверждению, если оно есть.
    pub fn decision(&self, approval_id: &str) -> Option<bool> {
        match self.decisions.lock() {
            Ok(decisions) => decisions.get(approval_id).copied(),
            Err(error) => {
                tracing::error!("workflow approval registry lock poisoned: recovering state");
                error.into_inner().get(approval_id).copied()
            }
        }
    }
}

impl WorkflowApprovalGate for WorkflowApprovalRegistry {
    fn confirms_grant(&self, run_id: &str, node_id: &str, approval_id: &str) -> bool {
        let Ok(pending) = self.pending.lock() else {
            return false;
        };
        pending
            .get(&(run_id.to_owned(), node_id.to_owned()))
            .is_some_and(|id| id == approval_id)
            && self.decision(approval_id) == Some(true)
    }

    fn decide<'a>(&'a self, run_id: &'a str, node: &'a WorkflowNode) -> ApprovalFuture<'a> {
        let approval_id = self.approval_id(run_id, &node.id);
        let decision = self.decision(&approval_id);
        Box::pin(async move {
            match decision {
                Some(true) => ApprovalOutcome::Approved,
                Some(false) => ApprovalOutcome::Denied,
                None => ApprovalOutcome::Pending { approval_id },
            }
        })
    }
}

/// Approval-шлюз, который всегда отвечает «ожидание». Используется, когда
/// approval registry не подключён: запуск встаёт в `waiting_approval`, а не
/// выполняется без подтверждения.
pub struct AlwaysPendingApproval;

impl WorkflowApprovalGate for AlwaysPendingApproval {
    fn decide<'a>(&'a self, run_id: &'a str, node: &'a WorkflowNode) -> ApprovalFuture<'a> {
        let approval_id = format!("{run_id}:{}", node.id);
        Box::pin(async move { ApprovalOutcome::Pending { approval_id } })
    }
}

// ---------------------------------------------------------------------------
// Проекции и ошибки runtime.
// ---------------------------------------------------------------------------

/// Bounded projection события для timeline и renderer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowEventProjection {
    /// Запуск, к которому относится событие.
    pub run_id: String,
    /// Монотонный номер события внутри запуска.
    pub sequence: i64,
    /// Узел, к которому относится событие (пусто для событий запуска).
    pub node_id: String,
    /// Тип события.
    pub event_type: String,
    /// Состояние после события.
    pub state: String,
    /// Номер попытки узла.
    pub attempt: u32,
    /// Стабильный код ошибки, если событие ошибочное.
    pub error_code: String,
    /// Короткое человекочитаемое сообщение, ограничено [`MAX_EVENT_MESSAGE_CHARS`].
    pub message: String,
}

/// Bounded projection узла.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowNodeProjection {
    /// Идентификатор узла графа.
    pub node_id: String,
    /// Вид действия узла (`model_call`, `tool`, ...).
    pub action_kind: String,
    /// Роль узла в сценарии.
    pub role: String,
    /// Текущее состояние узла.
    pub state: String,
    /// Число выполненных попыток.
    pub attempts: u32,
    /// Стабильный код последней ошибки, если была.
    pub error_code: String,
    /// Короткое человекочитаемое сообщение последней ошибки.
    pub message: String,
    /// Идентификатор подтверждения, если узел ждёт approval.
    pub approval_id: String,
    /// Идентификаторы узлов-предшественников.
    pub dependencies: Vec<String>,
}

/// Bounded projection запуска. Ни prompt, ни сырой вывод child, ни секреты
/// здесь не появляются: только идентификаторы, состояния и коды.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowRunProjection {
    /// Идентификатор запуска.
    pub run_id: String,
    /// Задача, породившая запуск.
    pub task_id: String,
    /// Шаблон, из которого инстанцирован граф.
    pub template_id: String,
    /// Версия шаблона на момент запуска.
    pub template_version: u32,
    /// Идентификатор графа.
    pub graph_id: String,
    /// Версия графа.
    pub graph_version: u64,
    /// Хэш snapshot графа; используется для проверки целостности.
    pub graph_hash: String,
    /// Текущее состояние запуска.
    pub state: String,
    /// Причина терминального состояния, если запуск завершён.
    pub terminal_reason: String,
    /// Время создания (мс от эпохи).
    pub created_at_ms: i64,
    /// Время последнего обновления (мс от эпохи).
    pub updated_at_ms: i64,
    /// Проекции узлов в порядке графа.
    pub nodes: Vec<WorkflowNodeProjection>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Failures raised by the workflow runtime.
pub enum RuntimeError {
    /// The referenced run does not exist.
    UnknownRun(String),
    /// The graph failed contract validation.
    InvalidGraph(String),
    /// Snapshot графа в базе не совпадает со своим hash: запись повреждена
    /// или подменена, запускать по ней нельзя.
    GraphHashMismatch {
        /// Graph hash recorded in the database.
        expected: String,
        /// Graph hash recomputed from the stored snapshot.
        actual: String,
    },
    /// The node's capability profile was rejected by policy.
    CapabilityRejected(Vec<String>),
    /// The run or subsystem is busy and cannot accept work now.
    Busy(String),
    /// Persistence-layer failure.
    Storage(String),
}

impl RuntimeError {
    /// Стабильный машиночитаемый код ошибки для IPC и логов.
    pub fn code(&self) -> &'static str {
        match self {
            RuntimeError::UnknownRun(_) => "unknown_run",
            RuntimeError::InvalidGraph(_) => "invalid_graph",
            RuntimeError::GraphHashMismatch { .. } => "graph_hash_mismatch",
            RuntimeError::CapabilityRejected(_) => "capability_rejected",
            RuntimeError::Busy(_) => "run_busy",
            RuntimeError::Storage(_) => "storage_failed",
        }
    }
}

impl From<store::WorkflowStoreError> for RuntimeError {
    fn from(error: store::WorkflowStoreError) -> Self {
        RuntimeError::Storage(error.to_string())
    }
}

impl From<StorageError> for RuntimeError {
    fn from(error: StorageError) -> Self {
        RuntimeError::Storage(error.to_string())
    }
}

/// Запрос на запуск. `graph` — уже инстанцированный snapshot шаблона.
#[derive(Debug, Clone, PartialEq)]
pub struct StartWorkflowRequest {
    /// Идентификатор нового запуска.
    pub run_id: String,
    /// Задача, породившая запуск.
    pub task_id: String,
    /// Рабочий каталог запуска. Он сохраняется в snapshot политики, потому
    /// что продолжение после approval или перезапуска обязано идти в том же
    /// каталоге, а не в том, который окажется открыт в оболочке позже.
    pub workspace_path: String,
    /// Шаблон, из которого инстанцирован граф.
    pub template_id: String,
    /// Версия шаблона.
    pub template_version: u32,
    /// Входы запуска; значения ограничены шаблоном.
    pub inputs: BTreeMap<String, String>,
    /// Уже инстанцированный snapshot графа.
    pub graph: WorkflowGraph,
    /// Проверенные capability родителя.
    pub parent: ParentCapabilities,
}

/// Итог одного прогона драйвера.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveOutcome {
    /// Идентификатор запуска.
    pub run_id: String,
    /// Состояние запуска после прогона драйвера.
    pub state: RunState,
    /// Узлы, исполненные в этом прогоне.
    pub executed_nodes: Vec<String>,
    /// Узлы, ожидающие подтверждения после прогона.
    pub waiting_approval: Vec<String>,
}

// ---------------------------------------------------------------------------
// Хранилищный слой поверх EventJournal.
// ---------------------------------------------------------------------------

pub fn is_success(state: NodeState) -> bool {
    matches!(state, NodeState::Succeeded | NodeState::Degraded)
}

pub fn is_failure(state: NodeState) -> bool {
    matches!(
        state,
        NodeState::Failed | NodeState::TimedOut | NodeState::DeadLetter
    )
}

/// Узлы, у которых получены все обязательные входы.
/// Узлы, готовые к постановке в очередь. Функция чистая: она получает
/// снимок состояний и не обращается ни к базе, ни к часам, поэтому её же
/// используют deterministic evals.
pub fn ready_nodes(
    graph: &WorkflowGraph,
    states: &BTreeMap<String, WorkflowNodeRecord>,
) -> Vec<String> {
    let mut ready = Vec::new();
    let mut incoming_by_node = BTreeMap::<&str, Vec<&crate::workflow::WorkflowEdge>>::new();
    for edge in &graph.edges {
        incoming_by_node
            .entry(edge.to_node.as_str())
            .or_default()
            .push(edge);
    }
    for node in &graph.nodes {
        let Some(record) = states.get(&node.id) else {
            continue;
        };
        // Узел, ожидающий подтверждения, снова попадает в кандидаты: решение
        // могло прийти между прогонами драйвера, и шлюз перепроверит его.
        if !matches!(
            record.state,
            NodeState::Pending | NodeState::Ready | NodeState::WaitingApproval
        ) {
            continue;
        }
        let Some(incoming) = incoming_by_node.get(node.id.as_str()) else {
            ready.push(node.id.clone());
            continue;
        };
        let mut has_data = false;
        let mut data_edges = 0usize;
        let mut satisfied_data = 0usize;
        let mut has_failure = false;
        let mut all_failures_ready = true;
        for edge in incoming {
            let state = states.get(&edge.from_node).map(|record| record.state);
            match edge.channel {
                EdgeChannel::Data => {
                    has_data = true;
                    data_edges += 1;
                    if state.is_some_and(is_success) {
                        satisfied_data += 1;
                    }
                }
                EdgeChannel::Failure => {
                    has_failure = true;
                    all_failures_ready &= state.is_some_and(is_failure);
                }
            }
        }
        // Failure-ветвь становится готовой ровно тогда, когда её источник
        // действительно отказал, и только если источник объявил ветвление.
        if has_failure && all_failures_ready {
            ready.push(node.id.clone());
            continue;
        }
        if !has_data {
            continue;
        }
        let all = satisfied_data == data_edges;
        let enough = match node.join {
            JoinMode::All => all,
            JoinMode::Any => satisfied_data > 0,
        };
        if enough {
            ready.push(node.id.clone());
        }
    }
    ready.sort();
    ready
}

/// Терминальное состояние запуска, когда готовых узлов больше нет.
/// Терминальное состояние запуска по снимку состояний узлов. Чистая
/// функция: тот же снимок всегда даёт тот же ответ.
pub fn terminal_state(
    graph: &WorkflowGraph,
    states: &BTreeMap<String, WorkflowNodeRecord>,
) -> Option<(RunState, String)> {
    let mut has_open = false;
    let mut has_failure = false;
    let mut has_degraded = false;
    let mut dead_letter: Option<String> = None;
    for node in &graph.nodes {
        let Some(record) = states.get(&node.id) else {
            continue;
        };
        match record.state {
            NodeState::Pending | NodeState::Ready | NodeState::Running => has_open = true,
            NodeState::WaitingApproval => return None,
            NodeState::Degraded => has_degraded = true,
            NodeState::DeadLetter => {
                has_failure = true;
                dead_letter.get_or_insert_with(|| record.node_id.clone());
            }
            NodeState::Failed
            | NodeState::TimedOut
            | NodeState::Denied
            | NodeState::Blocked
            | NodeState::UnknownOutcome => has_failure = true,
            NodeState::Cancelled => return Some((RunState::Cancelled, "cancelled".into())),
            NodeState::Succeeded | NodeState::Skipped => {}
        }
    }
    if has_open {
        return None;
    }
    if let Some(node_id) = dead_letter {
        return Some((RunState::Failed, format!("dead_letter:{node_id}")));
    }
    if has_failure {
        return Some((RunState::Failed, "node_failed".into()));
    }
    if has_degraded {
        return Some((RunState::Degraded, "degraded_source".into()));
    }
    Some((RunState::Completed, "completed".into()))
}

/// Bounded fan-out: параллельно выполняется только группа узлов, каждый из
/// которых объявил `ConcurrencyClass::Parallel` и не является stateful.
/// Выбор bounded-группы для параллельного исполнения. Чистая функция.
pub fn select_batch(graph: &WorkflowGraph, ready: &[String], max_parallel: usize) -> Vec<String> {
    let max_parallel = max_parallel.max(1);
    let mut batch = Vec::new();
    for node_id in ready {
        let Some(node) = graph.node(node_id) else {
            continue;
        };
        let parallel_safe =
            node.concurrency == ConcurrencyClass::Parallel && !node.execution.approval.required;
        if batch.is_empty() {
            batch.push(node_id.clone());
            if !parallel_safe {
                // Stateful-узел и узел с approval выполняются в одиночку.
                break;
            }
            continue;
        }
        if parallel_safe && batch.len() < max_parallel {
            batch.push(node_id.clone());
        } else {
            break;
        }
    }
    batch
}

/// Собирает входы узла из выходов уже выполненных зависимостей. Отсутствие
/// обязательного входа — ошибка, а не пустое значение.
/// Сбор входов узла из выходов зависимостей. Чистая функция.
pub fn collect_inputs(
    graph: &WorkflowGraph,
    node: &WorkflowNode,
    states: &BTreeMap<String, WorkflowNodeRecord>,
) -> Result<BTreeMap<String, Value>, NodeError> {
    let mut inputs = BTreeMap::new();
    for edge in graph.edges.iter().filter(|edge| edge.to_node == node.id) {
        let Some(record) = states.get(&edge.from_node) else {
            continue;
        };
        match edge.channel {
            EdgeChannel::Data => {
                if !is_success(record.state) {
                    continue;
                }
                let value: Value = serde_json::from_str(&record.output_json).unwrap_or(Value::Null);
                let value = value.get(&edge.from_port).cloned().unwrap_or(value);
                inputs.insert(edge.to_port.clone(), value);
            }
            EdgeChannel::Failure => {
                if !is_failure(record.state) {
                    continue;
                }
                inputs.insert(
                    edge.to_port.clone(),
                    json!({
                        "failed_node": record.node_id,
                        "error_code": record.error_code,
                    }),
                );
            }
        }
    }
    for port in node.inputs.iter().filter(|port| port.required) {
        if !inputs.contains_key(&port.name) {
            return Err(NodeError::permanent(
                "missing_required_input",
                format!("обязательный вход {} не получен", port.name),
            ));
        }
    }
    if let Some(batch) = node.batch {
        for value in inputs.values() {
            if let Some(items) = value.as_array() {
                if items.len() > batch.max_items as usize {
                    return Err(NodeError::permanent(
                        "batch_overflow",
                        format!(
                            "batch содержит {} элементов при пределе {}",
                            items.len(),
                            batch.max_items
                        ),
                    ));
                }
            }
        }
    }
    Ok(inputs)
}

/// Проверка acceptance contract до того, как результат станет входом
/// следующего узла.
/// Проверка acceptance contract узла. Чистая функция, вынесенная наружу для
/// deterministic evals.
pub fn check_acceptance(node: &WorkflowNode, success: &NodeSuccess) -> Result<(), NodeError> {
    let acceptance = &node.acceptance;
    if !acceptance.allowed_statuses.is_empty()
        && !acceptance
            .allowed_statuses
            .iter()
            .any(|status| status == &success.status)
    {
        return Err(NodeError::permanent(
            "status_not_allowed",
            format!("статус {} не разрешён контрактом узла", success.status),
        ));
    }
    if success.evidence < acceptance.required_evidence {
        return Err(NodeError::permanent(
            "insufficient_evidence",
            format!(
                "получено {} evidence при требуемых {}",
                success.evidence, acceptance.required_evidence
            ),
        ));
    }
    let schema = acceptance.output_schema.as_ref().or(match &node.node_type {
        NodeType::Child { child } => child.output_schema.as_ref(),
        _ => None,
    });
    if let Some(schema) = schema {
        let Ok(parsed) = serde_json::from_str::<Value>(schema) else {
            return Err(NodeError::permanent(
                "invalid_output_schema",
                "схема результата узла нечитаема",
            ));
        };
        let Ok(compiled) = jsonschema::validator_for(&parsed) else {
            return Err(NodeError::permanent(
                "invalid_output_schema",
                "схема результата узла не компилируется",
            ));
        };
        if !compiled.is_valid(&success.output) {
            return Err(NodeError::permanent(
                "output_schema_violation",
                "результат узла не соответствует объявленной схеме",
            ));
        }
    }
    Ok(())
}

/// Повтор разрешён только для ошибок, объявленных повторяемыми, и только если
/// узел не сузил список классов ошибок.
/// Разрешён ли повтор попытки. Чистая функция.
pub fn is_retryable(node: &WorkflowNode, error: &NodeError) -> bool {
    if !error.retryable || error.code == "unknown_outcome" {
        return false;
    }
    let classes = &node.acceptance.retryable_error_classes;
    if !classes.is_empty() {
        return classes.iter().any(|class| class == &error.code);
    }
    let patterns = &node.execution.retry.retryable_errors;
    if patterns.is_empty() {
        return true;
    }
    patterns.iter().any(|pattern| {
        error.code.contains(pattern.as_str()) || error.message.contains(pattern.as_str())
    })
}

#[cfg(test)]
mod approval_binding_tests {
    use super::{WorkflowApprovalGate, WorkflowApprovalRegistry};

    #[test]
    fn composite_run_and_node_ids_cannot_share_approval() {
        let registry = WorkflowApprovalRegistry::new();
        let first = registry.approval_id("run:part", "node");
        let second = registry.approval_id("run", "part:node");
        assert_ne!(first, second);
        assert_eq!(registry.run_for(&first).as_deref(), Some("run:part"));
        assert!(!registry.confirms_grant("run:part", "node", &first));
        assert!(registry.resolve(&first, true));
        assert!(registry.resolve(&second, false));
        assert!(registry.confirms_grant("run:part", "node", &first));
        assert!(!registry.confirms_grant("run", "part:node", &first));
        assert!(!registry.confirms_grant("run", "part:node", &second));
    }
}
