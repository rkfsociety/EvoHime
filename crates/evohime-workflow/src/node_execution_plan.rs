//! Контракт процессного делегирования исполнения workflow-узлов (план 203.5).
//!
//! Ядро (`evohime-core`) передаёт сервису сериализованный снимок узла
//! (node_type, resolved inputs, allowlist-контекст) и получает bounded план
//! исполнения: какое действие выполнить, с какими аргументами и с какой
//! retry-политикой. Ядро сохраняет за собой permission-check и исполнение
//! через собственные `ToolRegistry`/child executor; persistence
//! (`EventJournal`) не покидает ядро.
//!
//! Детерминированные узлы (`transform`, `condition`, `approval`, `loop`,
//! `subgraph`) в сервис не делегируются: их решение не несёт сервисной логики.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Capability процесса `evohime-workflow`, вычисляющая план исполнения узла.
pub const NODE_EXECUTION_PLAN_CAPABILITY: &str = "workflow.node_execute_plan";
/// Capability процесса `evohime-workflow`, вычисляющая план child-делегирования.
pub const CHILD_DELEGATE_PLAN_CAPABILITY: &str = "workflow.child_delegate_plan";
/// Версия схемы контрактных сообщений этого модуля.
pub const CONTRACT_SCHEMA_VERSION: u32 = 1;
/// Максимум символов цели child-задачи; совпадает с ограничением ядра.
pub const MAX_CHILD_GOAL_CHARS: usize = 512;

/// Снимок узла, который ядро передаёт сервису для вычисления плана.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeExecutionRequestV1 {
    /// Версия схемы контрактного сообщения.
    pub schema_version: u32,
    /// Идентификатор запуска workflow, в котором исполняется узел.
    pub workflow_run_id: String,
    /// Идентификатор исполняемого узла.
    pub node_id: String,
    /// Полный typed-узел графа, включая его action-профиль и policy.
    pub node: crate::workflow::WorkflowNode,
    /// Уже разрешённые значения входных портов узла.
    pub inputs: BTreeMap<String, Value>,
}

/// Bounded план исполнения одного узла, возвращаемый сервисом.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeExecutionPlanV1 {
    /// Действие, которое ядро должно исполнить.
    pub action: NodePlanActionV1,
    /// Retry/timeout-политика для исполнения действия.
    pub retry: NodeRetryPlanV1,
    /// Причина выбора действия (bounded человекочитаемый текст).
    pub reason: String,
}

/// Действие из плана сервиса. Ядро исполняет его через собственные
/// реестры инструментов, MCP-реестр и provider runtime.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NodePlanActionV1 {
    /// Вызвать зарегистрированный инструмент Core с готовыми аргументами.
    Tool {
        /// Имя зарегистрированного инструмента Core.
        tool_name: String,
        /// Аргументы с уже подставленными значениями входных портов.
        arguments: Value,
    },
    /// Вызвать инструмент зарегистрированного MCP-сервера. Endpoint и
    /// allowlist ядро проверяет по своему Core-owned реестру.
    McpTool {
        /// Идентификатор записи MCP-сервера в реестре ядра.
        server_id: String,
        /// Имя вызываемого MCP-инструмента.
        tool_name: String,
        /// Параметры с уже подставленными значениями входных портов.
        params: Value,
    },
    /// Вызвать версионированное интеграционное действие.
    Integration {
        /// Идентификатор зарегистрированного провайдера.
        provider_id: String,
        /// Идентификатор действия провайдера.
        action_id: String,
        /// Вход действия, собранный из входных портов узла.
        input: Value,
    },
    /// Получить ограниченный read-only контекст у провайдера ядра.
    ContextProvider {
        /// Идентификатор зарегистрированного провайдера контекста.
        provider_id: String,
        /// Поисковый запрос провайдера.
        query: String,
        /// Максимум элементов выборки.
        max_items: u32,
        /// Максимальный возраст evidence в миллисекундах.
        max_age_ms: u64,
    },
    /// Собрать сохранённые research-evidence.
    Research {
        /// Максимум элементов выборки.
        max_items: u32,
    },
}

/// Retry/timeout-политика исполнения действия из плана.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeRetryPlanV1 {
    /// Максимум попыток исполнения.
    pub max_attempts: u32,
    /// Задержка между попытками в миллисекундах.
    pub backoff_ms: u64,
    /// Таймаут одной попытки в миллисекундах.
    pub timeout_ms: u64,
}

/// Запрос плана child-делегирования: снимок child-профиля плюс
/// allowlist-контекст родителя (grants, бюджет, hive-настройки).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChildDelegateRequestV1 {
    /// Версия схемы контрактного сообщения.
    pub schema_version: u32,
    /// Идентификатор запуска workflow (он же parent task id).
    pub workflow_run_id: String,
    /// Идентификатор child-узла графа.
    pub node_id: String,
    /// Typed-профиль child-действия из графа.
    pub child: crate::workflow::ChildActionProfile,
    /// Права, которыми родитель уже владеет. Child не может получить право
    /// вне этого множества — сервис проверяет подмножество, ядро перепроверяет.
    pub parent_grants: Vec<String>,
    /// Бюджетный потолок родителя, который child не может превысить.
    pub parent_budget: crate::workflow::NodeBudget,
    /// Действующие hive-настройки: из них сервис считает потолок делегирования.
    pub hive_settings: Option<evohime_hive_contract::settings::HiveSettings>,
}

/// Bounded план child-делегирования. Ядро собирает из него
/// `TypedChildTaskRequest` механически и перепроверяет permission-check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChildDelegatePlanV1 {
    /// Стабильный идентификатор child-задачи (`<run>:<node>`).
    pub child_task_id: String,
    /// Идентификатор родительской задачи.
    pub parent_task_id: String,
    /// Роль дочернего агента.
    pub role: String,
    /// Цель дочернего агента, ограниченная [`MAX_CHILD_GOAL_CHARS`].
    pub goal: String,
    /// Разобранные права child-задачи; ядро перепроверяет их подмножество
    /// относительно актуальных родительских прав.
    pub grants: Vec<ChildGrantPlanV1>,
    /// Идентификаторы контекста, доступные child-задаче.
    pub context_allowlist: Vec<String>,
    /// Бюджет child-задачи, проверенный на подмножество родительского.
    pub budget: ChildBudgetPlanV1,
    /// Опциональная JSON-схема выхода child-задачи.
    pub output_schema: Option<String>,
    /// Максимум ревизий результата child-задачи.
    pub max_revisions: u32,
    /// Разрешение на lazy fan-out sub-агентов с выбранном потолком.
    pub delegation: Option<ChildDelegationPlanV1>,
    /// Причина выбора параметров плана.
    pub reason: String,
}

/// Право child-задачи в терминах плана: вид и опциональный scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildGrantPlanV1 {
    /// Вид права (например, `fs.read`).
    pub grant_type: String,
    /// Опциональный scope права после `:`.
    pub scope: Option<String>,
}

/// Бюджет child-задачи в терминах плана.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildBudgetPlanV1 {
    /// Максимум модельных токенов.
    pub max_tokens: u64,
    /// Максимум секунд исполнения.
    pub max_seconds: u64,
    /// Максимум инструментальных вызовов.
    pub max_tool_calls: u64,
}

/// Разрешение child-задаче на lazy fan-out sub-агентов.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildDelegationPlanV1 {
    /// Роль, от которой выдаётся разрешение.
    pub role: String,
    /// Ограниченное описание цели делегирования.
    pub purpose: String,
    /// Выбранный и проверенный потолок числа sub-агентов.
    pub max_children: u32,
}

/// Вычисляет план исполнения узла по его снимку.
///
/// Детерминированные узлы (`transform`, `condition`, `approval`, `loop`,
/// `subgraph`) сервис не планирует — их решение остаётся в ядре.
pub fn plan_node_execution(
    request: &NodeExecutionRequestV1,
) -> Result<NodeExecutionPlanV1, String> {
    if request.schema_version != CONTRACT_SCHEMA_VERSION {
        return Err(format!(
            "unsupported_node_plan_schema: {}",
            request.schema_version
        ));
    }
    let retry = NodeRetryPlanV1 {
        max_attempts: request.node.execution.retry.max_attempts,
        backoff_ms: request.node.execution.retry.backoff_ms,
        timeout_ms: request.node.execution.timeout_ms,
    };
    let reason = format!("node_plan:{}", request.node.node_type.action_kind());
    let action = match &request.node.node_type {
        crate::workflow::NodeType::Tool { tool } => NodePlanActionV1::Tool {
            tool_name: tool.tool_name.clone(),
            arguments: resolve_arguments(&tool.arguments, &request.inputs),
        },
        crate::workflow::NodeType::McpTool { mcp } => NodePlanActionV1::McpTool {
            server_id: mcp.server_id.clone(),
            tool_name: mcp.tool_name.clone(),
            params: resolve_arguments(&mcp.arguments, &request.inputs),
        },
        crate::workflow::NodeType::IntegrationAction { integration } => {
            NodePlanActionV1::Integration {
                provider_id: integration.provider_id.clone(),
                action_id: integration.action_id.clone(),
                input: merge_inputs(&request.inputs),
            }
        }
        crate::workflow::NodeType::ContextProvider { provider } => {
            NodePlanActionV1::ContextProvider {
                provider_id: provider.provider_id.clone(),
                query: provider.query.clone(),
                max_items: provider.max_items,
                max_age_ms: provider.max_age_ms,
            }
        }
        crate::workflow::NodeType::Research => NodePlanActionV1::Research { max_items: 8 },
        other => {
            return Err(format!(
                "node_type_not_planned_by_service: {}",
                other.action_kind()
            ))
        }
    };
    Ok(NodeExecutionPlanV1 {
        action,
        retry,
        reason,
    })
}

/// Вычисляет план child-делегирования: проверяет grants/бюджет против
/// родительского allowlist-контекста и выбирает потолок делегирования.
///
/// Ядро сохраняет за собой permission-check: перепроверяет подмножество
/// прав и canonical capability перед исполнением через `ChildExecutor`.
pub fn plan_child_delegation(
    request: &ChildDelegateRequestV1,
) -> Result<ChildDelegatePlanV1, String> {
    if request.schema_version != CONTRACT_SCHEMA_VERSION {
        return Err(format!(
            "unsupported_child_plan_schema: {}",
            request.schema_version
        ));
    }
    let child = &request.child;
    let child_task_id = format!("{}:{}", request.workflow_run_id, request.node_id);
    let mut grants = Vec::new();
    for grant in &child.grants {
        if !request.parent_grants.iter().any(|held| held == grant) {
            return Err(format!(
                "grant_escalation: родитель не выдавал право {grant}"
            ));
        }
        let (grant_type, scope) = match grant.split_once(':') {
            Some((kind, scope)) => (kind.to_owned(), Some(scope.to_owned())),
            None => (grant.clone(), None),
        };
        if grant_type.trim().is_empty() {
            return Err(format!("invalid_grant: {grant}"));
        }
        grants.push(ChildGrantPlanV1 { grant_type, scope });
    }
    if !child.budget.is_within(&request.parent_budget) {
        return Err(
            "child_cannot_escalate_budget: бюджет child-узла превышает остаток родителя".into(),
        );
    }
    let delegation = if child.delegation.enabled {
        let settings = request.hive_settings.as_ref().ok_or_else(|| {
            "hive_settings_unavailable: делегирование требует действующих hive-настроек".to_owned()
        })?;
        let ceiling = match child.delegation.max_children {
            Some(requested) => settings
                .ensure_worker_ceiling(requested)
                .map_err(|error| format!("child_delegation_ceiling_rejected: {error}"))?,
            None => settings.choose_delegation_ceiling(
                evohime_hive_contract::settings::DelegationComplexity {
                    goal_chars: child.goal.chars().count(),
                    context_items: child.context_allowlist.len(),
                    grant_count: child.grants.len(),
                    independent_areas: child.grants.len() as u32,
                },
            ),
        };
        Some(ChildDelegationPlanV1 {
            role: child.role.clone(),
            purpose: child.goal.chars().take(MAX_CHILD_GOAL_CHARS).collect(),
            max_children: ceiling,
        })
    } else {
        None
    };
    Ok(ChildDelegatePlanV1 {
        child_task_id,
        parent_task_id: request.workflow_run_id.clone(),
        role: child.role.clone(),
        goal: child.goal.chars().take(MAX_CHILD_GOAL_CHARS).collect(),
        grants,
        context_allowlist: child.context_allowlist.clone(),
        budget: ChildBudgetPlanV1 {
            max_tokens: child.budget.max_tokens,
            max_seconds: child.budget.max_seconds,
            max_tool_calls: child.budget.max_tool_calls,
        },
        output_schema: child.output_schema.clone(),
        max_revisions: child.max_revisions,
        delegation,
        reason: format!("child_plan:{}", child.role),
    })
}

/// Подставляет значения входных портов в статические аргументы: `$port`
/// заменяется значением одноимённого входа. Ничего, кроме объявленных
/// входов, подставить нельзя.
pub fn resolve_arguments(
    arguments: &BTreeMap<String, String>,
    inputs: &BTreeMap<String, Value>,
) -> Value {
    let mut object = serde_json::Map::new();
    for (key, value) in arguments {
        let resolved = if let Some(port) = value.strip_prefix('$') {
            inputs.get(port).cloned().unwrap_or(Value::Null)
        } else {
            Value::String(value.clone())
        };
        object.insert(key.clone(), resolved);
    }
    Value::Object(object)
}

/// Собирает один вход или объект всех входов: один порт передаётся как есть.
pub fn merge_inputs(inputs: &BTreeMap<String, Value>) -> Value {
    if inputs.len() == 1 {
        return inputs.values().next().cloned().unwrap_or(Value::Null);
    }
    Value::Object(inputs.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::{
        ApprovalPolicy, CancellationPolicy, ExecutionPolicy, NodeBudget, RetryPolicy, WorkflowNode,
    };

    fn policy() -> ExecutionPolicy {
        ExecutionPolicy {
            retry: RetryPolicy {
                max_attempts: 2,
                backoff_ms: 10,
                retryable_errors: vec![],
            },
            timeout_ms: 1_500,
            cancellation: CancellationPolicy::Cooperative,
            approval: ApprovalPolicy {
                required: false,
                reason: None,
            },
        }
    }

    fn request(node: WorkflowNode) -> NodeExecutionRequestV1 {
        NodeExecutionRequestV1 {
            schema_version: CONTRACT_SCHEMA_VERSION,
            workflow_run_id: "run-1".into(),
            node_id: node.id.clone(),
            node,
            inputs: BTreeMap::from([("path".to_string(), Value::String("a.md".into()))]),
        }
    }

    #[test]
    fn tool_plan_resolves_only_declared_input_ports() {
        let node = WorkflowNode::new(
            "tool",
            crate::workflow::NodeType::Tool {
                tool: crate::workflow::ToolActionProfile {
                    tool_name: "workspace.read".into(),
                    arguments: BTreeMap::from([
                        ("path".to_string(), "$path".to_string()),
                        ("mode".to_string(), "read".to_string()),
                        ("missing".to_string(), "$nope".to_string()),
                    ]),
                },
            },
            policy(),
        );
        let plan = plan_node_execution(&request(node)).expect("plan");
        let NodePlanActionV1::Tool {
            tool_name,
            arguments,
        } = plan.action
        else {
            panic!("tool plan expected");
        };
        assert_eq!(tool_name, "workspace.read");
        assert_eq!(arguments["path"], Value::String("a.md".into()));
        assert_eq!(arguments["mode"], Value::String("read".into()));
        assert_eq!(arguments["missing"], Value::Null);
        assert_eq!(plan.retry.max_attempts, 2);
        assert_eq!(plan.retry.timeout_ms, 1_500);
    }

    #[test]
    fn deterministic_node_types_are_not_planned_by_the_service() {
        let node = WorkflowNode::new(
            "cond",
            crate::workflow::NodeType::Condition {
                mode: crate::workflow::ConditionMode::All,
            },
            policy(),
        );
        assert!(plan_node_execution(&request(node))
            .expect_err("deterministic")
            .starts_with("node_type_not_planned_by_service"));
    }

    #[test]
    fn child_plan_rejects_a_grant_the_parent_never_had() {
        let child_request = ChildDelegateRequestV1 {
            schema_version: CONTRACT_SCHEMA_VERSION,
            workflow_run_id: "run-1".into(),
            node_id: "child".into(),
            child: crate::workflow::ChildActionProfile {
                role: "reviewer".into(),
                goal: "проверь".into(),
                output_schema: None,
                context_allowlist: vec![],
                artifact_allowlist: vec![],
                grants: vec!["fs.write".into()],
                budget: NodeBudget::default(),
                max_revisions: 1,
                delegation: crate::workflow::ChildDelegationPolicy::default(),
            },
            parent_grants: vec!["fs.read".into()],
            parent_budget: NodeBudget::default(),
            hive_settings: None,
        };
        let error = plan_child_delegation(&child_request).expect_err("escalation");
        assert!(error.starts_with("grant_escalation"));
    }

    #[test]
    fn child_plan_checks_budget_and_chooses_a_bounded_ceiling() {
        let child_profile = crate::workflow::ChildActionProfile {
            role: "researcher".into(),
            goal: "Проверь".into(),
            output_schema: None,
            context_allowlist: vec![],
            artifact_allowlist: vec![],
            grants: vec!["fs.read".into()],
            budget: NodeBudget {
                max_tokens: 1,
                max_seconds: 1,
                max_tool_calls: 1,
            },
            max_revisions: 1,
            delegation: crate::workflow::ChildDelegationPolicy {
                enabled: true,
                max_children: Some(4),
            },
        };
        let child_request = ChildDelegateRequestV1 {
            schema_version: CONTRACT_SCHEMA_VERSION,
            workflow_run_id: "run-1".into(),
            node_id: "child".into(),
            child: child_profile.clone(),
            parent_grants: vec!["fs.read".into()],
            parent_budget: NodeBudget::default(),
            hive_settings: Some(evohime_hive_contract::settings::HiveSettings::default()),
        };
        // Бюджет child меньше родительского — план собирается, потолок — 4.
        let plan = plan_child_delegation(&child_request).expect("plan");
        assert_eq!(plan.child_task_id, "run-1:child");
        let delegation = plan.delegation.expect("delegation plan");
        assert_eq!(delegation.max_children, 4);

        // Бюджет child больше родительского — отказ.
        let escalated = ChildDelegateRequestV1 {
            child: crate::workflow::ChildActionProfile {
                budget: NodeBudget {
                    max_tokens: u64::MAX,
                    max_seconds: u64::MAX,
                    max_tool_calls: u64::MAX,
                },
                ..child_request.child.clone()
            },
            ..child_request
        };
        let error = plan_child_delegation(&escalated).expect_err("budget escalation");
        assert!(error.starts_with("child_cannot_escalate_budget"));
    }
}
