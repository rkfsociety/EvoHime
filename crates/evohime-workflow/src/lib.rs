#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]
#![warn(missing_docs)]

//! Isolated `workflow-engine` service module implementing `evohime-service-contract`.

/// Deterministic benchmark matrix types, runners and fixture executors.
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
pub mod agent_benchmark_matrix;
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
/// Versioned contract for repeatable automation triggers.
pub mod automation;
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
/// Deterministic acceptance fixtures for automation plans.
pub mod automation_acceptance;
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
/// Automation queue/FSM/lease primitives.
pub mod automation_runtime;
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
/// Deterministic schedule slot decisions without persistence or side effects.
pub mod automation_scheduler;
/// Bounded automation snapshots and side-effect-free simulation primitives.
pub mod automation_simulation;
#[allow(dead_code)]
pub(crate) mod batch_invocation_runtime;
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
/// Core-owned natural-language workflow proposal contract.
pub mod conversational_workflow_composer;
pub(crate) mod dependency_aware_task_graph;
pub mod domain_workflow_recipes;
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
/// Durable background execution contract.
pub mod durable_background_execution;
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
/// Bounded Event Trigger Runtime contract and ingress validation.
pub mod event_trigger_runtime;
/// Контракт процессного делегирования исполнения workflow-узлов и
/// child-делегирования (план 203.5).
pub mod node_execution_plan;
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
/// Contract for editing a typed `workflow/v1` graph.
pub mod visual_workflow_builder;
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
/// Canonical typed workflow contract `workflow/v1`.
pub mod workflow;
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
/// Side-effectful runner over the deterministic workflow contract.
pub mod workflow_execution;
/// Bounded optimization lab over deterministic benchmark fixtures.
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
pub mod workflow_optimization_lab;
/// Portable workflow package contract (pure packaging logic).
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
pub mod workflow_package;
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
/// Registry of workflow capabilities: blocks, MCP servers, context sources.
pub mod workflow_registry;
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
/// Deterministic planner of static workflows.
pub mod workflow_runner;
/// Pure workflow runtime primitives: adapters, approvals, projections, stepping.
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
pub mod workflow_runtime;
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
/// Built-in workflow template library.
pub mod workflow_templates;

use evohime_service_contract::{
    ServiceCapabilityDescriptor, ServiceContractError, ServiceDescriptor, ServiceHandler,
    ServiceHealthReport, ServiceHealthStatus, SERVICE_CONTRACT_VERSION,
};

/// Service handler for workflows, schedules, triggers, and durable background jobs.
#[derive(Debug, Default)]
pub struct WorkflowEngineService;

impl WorkflowEngineService {
    /// Creates a new [`WorkflowEngineService`] instance.
    pub fn new() -> Self {
        Self
    }
}

impl ServiceHandler for WorkflowEngineService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            service_id: "workflow-engine".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            contract_version: SERVICE_CONTRACT_VERSION,
            capabilities: vec![
                ServiceCapabilityDescriptor {
                    name: "workflow.run_transition_validate".to_owned(),
                    description: "Validates an ordered run lifecycle transition.".to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["states"]
                    }),
                    required_permissions: vec!["workflow.execute".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "workflow.schedule_decide".to_owned(),
                    description: "Determines the due state of one daily automation schedule."
                        .to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["hour", "minute", "timezone_minutes", "missed_grace_ms", "definition_id", "revision", "last_slot", "now_ms"]
                    }),
                    required_permissions: vec!["workflow.read".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "workflow.list".to_owned(),
                    description: "Lists registered workflows and automation schedules.".to_owned(),
                    input_schema: serde_json::json!({ "type": "object", "properties": {} }),
                    required_permissions: vec!["workflow.read".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "workflow.run".to_owned(),
                    description: "Starts a workflow execution by identifier.".to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["workflow_id"],
                        "properties": { "workflow_id": { "type": "string" } }
                    }),
                    required_permissions: vec!["workflow.execute".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "workflow.task_graph_validate".to_owned(),
                    description:
                        "Validates a dependency-aware task graph and computes its ready set."
                            .to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["graph", "grants"],
                        "properties": {
                            "graph": { "type": "object" },
                            "grants": { "type": "array" }
                        }
                    }),
                    required_permissions: vec!["workflow.read".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "workflow.task_graph_patch".to_owned(),
                    description:
                        "Applies validated patch operations to a dependency-aware task graph."
                            .to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["current", "ops", "expected_revision", "grants"],
                        "properties": {
                            "current": { "type": "object" },
                            "ops": { "type": "array" },
                            "expected_revision": { "type": "integer" },
                            "grants": { "type": "array" }
                        }
                    }),
                    required_permissions: vec!["workflow.execute".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "workflow.batch_create".to_owned(),
                    description: "Creates and hashes a bounded batch invocation record.".to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["batch_id", "request", "now_ms"],
                        "properties": {
                            "batch_id": { "type": "string" },
                            "request": { "type": "object" },
                            "now_ms": { "type": "integer" }
                        }
                    }),
                    required_permissions: vec!["workflow.execute".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "workflow.batch_transition".to_owned(),
                    description: "Transitions or projects a stored batch invocation record."
                        .to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["operation", "value", "expected_version", "now_ms"],
                        "properties": {
                            "operation": { "type": "string" },
                            "value": { "type": "object" },
                            "expected_version": { "type": "integer" },
                            "now_ms": { "type": "integer" }
                        }
                    }),
                    required_permissions: vec!["workflow.execute".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: node_execution_plan::NODE_EXECUTION_PLAN_CAPABILITY.to_owned(),
                    description:
                        "Computes a bounded execution plan for one workflow node snapshot."
                            .to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["schema_version", "workflow_run_id", "node_id", "node", "inputs"]
                    }),
                    required_permissions: vec!["workflow.execute".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: node_execution_plan::CHILD_DELEGATE_PLAN_CAPABILITY.to_owned(),
                    description:
                        "Validates a child delegation request against the parent allowlist and computes a bounded delegation plan."
                            .to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["schema_version", "workflow_run_id", "node_id", "child", "parent_grants", "parent_budget"]
                    }),
                    required_permissions: vec!["workflow.execute".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "workflow.simulation_replay_hash".to_owned(),
                    description: "Computes a deterministic replay hash for a simulation input."
                        .to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["schema_version", "definition_revision", "ordered_events", "normalized_inputs", "frozen_clock_ms", "rng_seed", "provider_fixture_ids", "capability_snapshot", "policy_snapshot"]
                    }),
                    required_permissions: vec!["workflow.read".to_owned()],
                    supports_streaming: false,
                },
            ],
        }
    }

    fn health(&self) -> ServiceHealthReport {
        ServiceHealthReport {
            service_id: "workflow-engine".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            status: ServiceHealthStatus::Ready,
            active_requests: 0,
            detail: None,
        }
    }

    fn invoke(
        &self,
        capability: &str,
        payload: serde_json::Value,
        _caller_session_id: Option<&str>,
    ) -> Result<serde_json::Value, ServiceContractError> {
        match capability {
            "workflow.run_transition_validate" => {
                let states: Vec<durable_background_execution::RunState> =
                    serde_json::from_value(payload["states"].clone()).map_err(|_| {
                        ServiceContractError::invalid_input("invalid_run_transition")
                    })?;
                if !(2..=6).contains(&states.len())
                    || !states.windows(2).all(|pair| {
                        durable_background_execution::transition_allowed(pair[0], pair[1])
                    })
                {
                    return Err(ServiceContractError::invalid_input(
                        "invalid_run_transition",
                    ));
                }
                Ok(serde_json::json!({"state": states.last()}))
            }
            "workflow.schedule_decide" => {
                #[derive(serde::Deserialize)]
                struct ScheduleRequest {
                    hour: u8,
                    minute: u8,
                    timezone_minutes: i32,
                    missed_grace_ms: i64,
                    definition_id: String,
                    revision: u64,
                    last_slot: Option<String>,
                    now_ms: i64,
                }
                let request: ScheduleRequest = serde_json::from_value(payload).map_err(|err| {
                    ServiceContractError::invalid_input(format!("invalid_schedule: {err}"))
                })?;
                let schedule = automation_scheduler::DailySchedule::new(
                    request.hour,
                    request.minute,
                    request.timezone_minutes,
                    request.missed_grace_ms,
                )
                .map_err(|err| {
                    ServiceContractError::invalid_input(format!("invalid_schedule: {err:?}"))
                })?;
                let decision = schedule
                    .decide(
                        &request.definition_id,
                        request.revision,
                        &automation_scheduler::SchedulerCursor {
                            last_slot: request.last_slot,
                        },
                        request.now_ms,
                    )
                    .map_err(|err| {
                        ServiceContractError::invalid_input(format!("invalid_schedule: {err:?}"))
                    })?;
                let response = match decision {
                    automation_scheduler::SchedulerDecision::NotDue => {
                        serde_json::json!({ "decision": "not_due" })
                    }
                    automation_scheduler::SchedulerDecision::Trigger {
                        slot,
                        idempotency_key,
                    } => {
                        serde_json::json!({ "decision": "trigger", "slot": slot, "idempotency_key": idempotency_key })
                    }
                    automation_scheduler::SchedulerDecision::Missed {
                        slot,
                        idempotency_key,
                    } => {
                        serde_json::json!({ "decision": "missed", "slot": slot, "idempotency_key": idempotency_key })
                    }
                };
                Ok(response)
            }
            "workflow.list" => {
                let dir = payload
                    .get("dir")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(".");
                let mut workflows = Vec::new();
                if let Ok(entries) = std::fs::read_dir(dir) {
                    for entry in entries.flatten().take(100) {
                        let path = entry.path();
                        if path.extension().and_then(|e| e.to_str()) == Some("json") {
                            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                                workflows.push(stem.to_owned());
                            }
                        }
                    }
                }
                workflows.sort();
                Ok(serde_json::json!({ "workflows": workflows }))
            }
            "workflow.run" => {
                let workflow_id = payload
                    .get("workflow_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| {
                        ServiceContractError::invalid_input(
                            "workflow_id must be a non-empty string",
                        )
                    })?;
                Ok(serde_json::json!({ "workflow_id": workflow_id, "status": "accepted" }))
            }
            "workflow.task_graph_validate" => {
                #[derive(serde::Deserialize)]
                struct ValidateReq {
                    graph: dependency_aware_task_graph::TaskGraph,
                    grants: Vec<String>,
                }
                let req: ValidateReq = serde_json::from_value(payload).map_err(|err| {
                    ServiceContractError::invalid_input(format!("invalid_graph: {err}"))
                })?;
                dependency_aware_task_graph::validate(&req.graph, &req.grants)
                    .map_err(|err| ServiceContractError::invalid_input(err.to_string()))?;
                Ok(serde_json::json!({
                    "status": "valid",
                    "ready": dependency_aware_task_graph::ready_set(&req.graph),
                    "revision": req.graph.revision,
                }))
            }
            "workflow.task_graph_patch" => {
                #[derive(serde::Deserialize)]
                struct PatchReq {
                    current: dependency_aware_task_graph::TaskGraph,
                    ops: Vec<dependency_aware_task_graph::PatchOp>,
                    expected_revision: u64,
                    grants: Vec<String>,
                }
                let req: PatchReq = serde_json::from_value(payload).map_err(|err| {
                    ServiceContractError::invalid_input(format!("invalid_patch: {err}"))
                })?;
                let next = dependency_aware_task_graph::apply_patch(
                    req.current,
                    &req.ops,
                    req.expected_revision,
                    &req.grants,
                )
                .map_err(|err| ServiceContractError::invalid_input(err.to_string()))?;
                serde_json::to_value(next)
                    .map_err(|err| ServiceContractError::unavailable(err.to_string()))
            }
            "workflow.batch_create" => {
                #[derive(serde::Deserialize)]
                struct CreateReq {
                    batch_id: String,
                    request: batch_invocation_runtime::CreateBatchRequest,
                    now_ms: i64,
                }
                let req: CreateReq = serde_json::from_value(payload)
                    .map_err(|_| ServiceContractError::invalid_input("invalid_batch_payload"))?;
                let policy = batch_invocation_runtime::default_policy();
                let value =
                    batch_invocation_runtime::new_batch(batch_invocation_runtime::NewBatchInput {
                        id: req.batch_id,
                        definition_ref: req.request.definition_ref,
                        definition_version: req.request.definition_version,
                        inputs: req.request.inputs,
                        max_concurrency: req.request.max_concurrency,
                        failure_policy: req.request.failure_policy,
                        now_ms: req.now_ms,
                        policy,
                    })
                    .map_err(|e| ServiceContractError::invalid_input(e.to_string()))?;
                let projection = batch_invocation_runtime::projection(&value);
                Ok(serde_json::json!({ "value": value, "projection": projection }))
            }
            "workflow.batch_transition" => {
                #[derive(serde::Deserialize)]
                struct TransitionReq {
                    operation: String,
                    value: batch_invocation_runtime::BatchInvocation,
                    expected_version: u64,
                    now_ms: i64,
                    #[serde(default)]
                    request: Option<batch_invocation_runtime::RecordResultRequest>,
                }
                let mut req: TransitionReq = serde_json::from_value(payload)
                    .map_err(|_| ServiceContractError::invalid_input("corrupt_batch"))?;
                let policy = batch_invocation_runtime::default_policy();
                match req.operation.as_str() {
                    "get" => {}
                    "resume" => {
                        batch_invocation_runtime::resume_pending(
                            &mut req.value,
                            req.expected_version,
                            req.now_ms,
                            &policy,
                        )
                        .map_err(|e| ServiceContractError::invalid_input(e.to_string()))?;
                    }
                    "start" => {
                        batch_invocation_runtime::start_batch(
                            &mut req.value,
                            req.expected_version,
                            req.now_ms,
                            &policy,
                        )
                        .map_err(|e| ServiceContractError::invalid_input(e.to_string()))?;
                    }
                    "result" => {
                        let res_req = req.request.ok_or_else(|| {
                            ServiceContractError::invalid_input("invalid_batch_result")
                        })?;
                        batch_invocation_runtime::record_result(
                            batch_invocation_runtime::RecordResultInput {
                                batch: &mut req.value,
                                item_id: &res_req.item_id,
                                expected_version: req.expected_version,
                                status: res_req.status,
                                result_ref: res_req.result_ref,
                                error_class: res_req.error_class,
                                now_ms: req.now_ms,
                                policy: &policy,
                            },
                        )
                        .map_err(|e| ServiceContractError::invalid_input(e.to_string()))?;
                    }
                    _ => {
                        return Err(ServiceContractError::invalid_input(
                            "unsupported_batch_operation",
                        ));
                    }
                }
                let projection = batch_invocation_runtime::projection(&req.value);
                Ok(serde_json::json!({ "value": req.value, "projection": projection }))
            }
            node_execution_plan::NODE_EXECUTION_PLAN_CAPABILITY => {
                let request: node_execution_plan::NodeExecutionRequestV1 =
                    serde_json::from_value(payload).map_err(|err| {
                        ServiceContractError::invalid_input(format!(
                            "invalid_node_execution_request: {err}"
                        ))
                    })?;
                let plan = node_execution_plan::plan_node_execution(&request)
                    .map_err(ServiceContractError::invalid_input)?;
                serde_json::to_value(plan)
                    .map_err(|err| ServiceContractError::unavailable(err.to_string()))
            }
            node_execution_plan::CHILD_DELEGATE_PLAN_CAPABILITY => {
                let request: node_execution_plan::ChildDelegateRequestV1 =
                    serde_json::from_value(payload).map_err(|err| {
                        ServiceContractError::invalid_input(format!(
                            "invalid_child_delegate_request: {err}"
                        ))
                    })?;
                let plan = node_execution_plan::plan_child_delegation(&request)
                    .map_err(ServiceContractError::invalid_input)?;
                serde_json::to_value(plan)
                    .map_err(|err| ServiceContractError::unavailable(err.to_string()))
            }
            "workflow.simulation_replay_hash" => {
                let input: automation_simulation::ReplayInputV1 = serde_json::from_value(payload)
                    .map_err(|err| {
                    ServiceContractError::invalid_input(format!(
                        "invalid_simulation_replay_input: {err}"
                    ))
                })?;
                let hash = automation_simulation::replay_hash(&input)
                    .map_err(|err| ServiceContractError::invalid_input(err.to_string()))?;
                Ok(serde_json::json!({ "replay_hash": hash }))
            }
            other => Err(ServiceContractError::not_found(format!(
                "unknown workflow-engine capability: {other}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_service_contract::{
        dispatch_request, validate_descriptor, ServiceRequest, ServiceResponse,
    };

    #[test]
    fn descriptor_and_dispatch_work() {
        let svc = WorkflowEngineService::new();
        validate_descriptor(&svc.descriptor()).expect("valid descriptor");
        let resp = dispatch_request(
            &svc,
            ServiceRequest::Invoke {
                request_id: "w1".to_owned(),
                capability: "workflow.list".to_owned(),
                payload: serde_json::json!({}),
                caller_session_id: None,
            },
        );
        assert!(matches!(resp, ServiceResponse::InvokeResult { .. }));

        let decision = dispatch_request(
            &svc,
            ServiceRequest::Invoke {
                request_id: "w-schedule".to_owned(),
                capability: "workflow.schedule_decide".to_owned(),
                payload: serde_json::json!({
                    "hour": 12,
                    "minute": 0,
                    "timezone_minutes": 0,
                    "missed_grace_ms": 300000,
                    "definition_id": "daily.sync",
                    "revision": 3,
                    "last_slot": null,
                    "now_ms": 1787572920000_i64
                }),
                caller_session_id: None,
            },
        );
        assert!(matches!(decision, ServiceResponse::InvokeResult { .. }));
        let ServiceResponse::InvokeResult { payload, .. } = decision else {
            unreachable!("schedule decision must return an invoke result");
        };
        assert_eq!(payload["decision"], "trigger");
        assert_eq!(payload["slot"], "2026-08-24T12:00:00+00:00");
    }

    #[test]
    fn node_execution_plan_capability_returns_a_bounded_plan() {
        use node_execution_plan::{
            ChildDelegateRequestV1, NodeExecutionRequestV1, NodePlanActionV1,
            CHILD_DELEGATE_PLAN_CAPABILITY, CONTRACT_SCHEMA_VERSION,
            NODE_EXECUTION_PLAN_CAPABILITY,
        };
        use std::collections::BTreeMap;
        let svc = WorkflowEngineService::new();
        let node = crate::workflow::WorkflowNode::new(
            "tool",
            crate::workflow::NodeType::Tool {
                tool: crate::workflow::ToolActionProfile {
                    tool_name: "workspace.read".into(),
                    arguments: BTreeMap::from([("path".to_string(), "$path".to_string())]),
                },
            },
            crate::workflow::ExecutionPolicy {
                retry: crate::workflow::RetryPolicy {
                    max_attempts: 1,
                    backoff_ms: 0,
                    retryable_errors: vec![],
                },
                timeout_ms: 1_000,
                cancellation: crate::workflow::CancellationPolicy::Cooperative,
                approval: crate::workflow::ApprovalPolicy {
                    required: false,
                    reason: None,
                },
            },
        );
        let response = dispatch_request(
            &svc,
            ServiceRequest::Invoke {
                request_id: "w-plan".to_owned(),
                capability: NODE_EXECUTION_PLAN_CAPABILITY.to_owned(),
                payload: serde_json::json!(NodeExecutionRequestV1 {
                    schema_version: CONTRACT_SCHEMA_VERSION,
                    workflow_run_id: "run-1".to_owned(),
                    node_id: "tool".to_owned(),
                    node,
                    inputs: BTreeMap::from([(
                        "path".to_string(),
                        serde_json::Value::String("docs/readme.md".into())
                    )]),
                }),
                caller_session_id: None,
            },
        );
        let ServiceResponse::InvokeResult { payload, .. } = response else {
            unreachable!("node plan must return an invoke result");
        };
        let plan: node_execution_plan::NodeExecutionPlanV1 =
            serde_json::from_value(payload).expect("plan payload");
        let NodePlanActionV1::Tool {
            tool_name,
            arguments,
        } = plan.action
        else {
            unreachable!("tool action expected");
        };
        assert_eq!(tool_name, "workspace.read");
        assert_eq!(arguments["path"], serde_json::json!("docs/readme.md"));

        let child_response = dispatch_request(
            &svc,
            ServiceRequest::Invoke {
                request_id: "w-child".to_owned(),
                capability: CHILD_DELEGATE_PLAN_CAPABILITY.to_owned(),
                payload: serde_json::json!(ChildDelegateRequestV1 {
                    schema_version: CONTRACT_SCHEMA_VERSION,
                    workflow_run_id: "run-1".to_owned(),
                    node_id: "child".to_owned(),
                    child: crate::workflow::ChildActionProfile {
                        role: "reviewer".into(),
                        goal: "проверь".into(),
                        output_schema: None,
                        context_allowlist: vec![],
                        artifact_allowlist: vec![],
                        grants: vec!["fs.read".into()],
                        budget: crate::workflow::NodeBudget::default(),
                        max_revisions: 1,
                        delegation: crate::workflow::ChildDelegationPolicy::default(),
                    },
                    parent_grants: vec!["fs.read".into()],
                    parent_budget: crate::workflow::NodeBudget::default(),
                    hive_settings: None,
                }),
                caller_session_id: None,
            },
        );
        let ServiceResponse::InvokeResult { payload, .. } = child_response else {
            unreachable!("child plan must return an invoke result");
        };
        let child_plan: node_execution_plan::ChildDelegatePlanV1 =
            serde_json::from_value(payload).expect("child plan payload");
        assert_eq!(child_plan.child_task_id, "run-1:child");
        assert_eq!(child_plan.grants.len(), 1);
    }
}
