//! Workflow tool dispatch evidence. A node attempt is not a signed receipt.
//! Only the real adapter writes a dispatch, and only node acceptance closes it.

use crate::{policy_gate::EffectBinding, workflow::NodeExecutionContext};
use evohime_local_storage::{
    execution_ledger::{ActionState, ExecutionEventBody, ExecutionEventV1, RunScope},
    LocalDatabase, StorageError,
};
use evohime_service_contract::execution_trace_evaluation::{
    evaluate_trace, ExecutionTrace, ExecutionTraceEvent, TraceAssertion, TraceAssertionRule,
    TraceEvaluationContract, TraceEvaluationError as Error, TraceEvaluationReport, TraceEventKind,
    TraceEventOutcome, TraceTerminalState, EVALUATION_CONTRACT_VERSION, TRACE_SCHEMA_VERSION,
};

pub(crate) fn call_scope(input: &serde_json::Value) -> &str {
    input
        .get("path")
        .or_else(|| input.get("cwd"))
        .or_else(|| input.get("url"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("workspace")
}

pub(crate) fn record_dispatch(
    database: &LocalDatabase,
    attempt: &NodeExecutionContext,
    binding: &EffectBinding,
    session_id: Option<String>,
) -> Result<i64, StorageError> {
    let task_id: String = database.connection().query_row(
        "SELECT task_id FROM workflow_runs WHERE run_id=?1",
        [&attempt.workflow_run_id],
        |row| row.get(0),
    )?;
    database.append_workflow_dispatch(
        &ExecutionEventV1 {
            schema_version: 1,
            event_id: uuid::Uuid::now_v7().to_string(),
            sequence_id: None,
            run_scope: RunScope::Workflow,
            run_id: attempt.workflow_run_id.clone(),
            session_id: Some(session_id.unwrap_or_else(|| task_id.clone())),
            task_id,
            created_at_ms: crate::task_memory::now_millis() as i64,
            state_after: Some(ActionState::Running),
            action_id: Some(binding.action_id.clone()),
            tool_call_id: None,
            observation_id: None,
            receipt_id: None,
            failure_id: None,
            workflow_run_id: Some(attempt.workflow_run_id.clone()),
            node_id: Some(attempt.node_id.clone()),
            attempt_id: Some(attempt.attempt_id.clone()),
            effect_id: None,
            model_request_id: None,
            body: ExecutionEventBody::ToolCall {
                tool_name: binding.tool_name.clone(),
                tool_call_hash: binding.input_hash.clone(),
                manifest_hash: None,
            },
            redaction: Default::default(),
        },
        &attempt.graph_hash,
    )
}

fn freeze(
    database: &LocalDatabase,
    run: &str,
    node: &str,
    attempt: &str,
) -> Result<ExecutionTrace, Error> {
    // Read both sides of the link and the durable outcome in one snapshot.
    // A closed marker alone is insufficient if the process died before node acceptance.
    let unavailable = |_| Error::IncompleteTrace;
    let mut statement = database.connection().prepare(
        "SELECT e.payload, w.ledger_event_id, e.action_id, r.task_id, w.payload_json
         FROM workflow_node_attempts a
         JOIN workflow_runs r ON r.run_id=a.run_id AND r.graph_hash=a.graph_hash
         JOIN workflow_run_nodes n ON n.run_id=a.run_id AND n.node_id=a.node_id
         JOIN workflow_run_events w ON w.run_id=a.run_id AND w.node_id=a.node_id
              AND w.attempt_id=a.attempt_id
         LEFT JOIN events e ON e.sequence_id=w.ledger_sequence_id AND e.event_id=w.ledger_event_id
              AND e.run_id=r.run_id AND e.workflow_run_id=r.run_id AND e.task_id=r.task_id
              AND e.run_scope='workflow' AND e.schema_version=1 AND e.state_after='running'
              AND e.event_type=w.event_type AND e.event_type='ledger.tool_call' AND e.effect_id IS NULL
         WHERE a.run_id=?1 AND a.node_id=?2 AND a.attempt_id=?3
           AND a.completed_at_ms IS NOT NULL AND a.outcome='succeeded' AND a.error_code=''
           AND n.attempts=a.attempt AND n.state='succeeded' AND r.cancel_requested=0
           AND r.state IN ('running','completed')
           AND (w.ledger_sequence_id IS NOT NULL OR w.event_type='ledger.tool_call')
         ORDER BY w.run_sequence LIMIT 2"
    ).map_err(unavailable)?;
    let mut rows = statement.query([run, node, attempt]).map_err(unavailable)?;
    let row = rows
        .next()
        .map_err(unavailable)?
        .ok_or(Error::IncompleteTrace)?;
    let payload: Vec<u8> = row.get(0).map_err(unavailable)?;
    let event: ExecutionEventV1 =
        serde_json::from_slice(&payload).map_err(|_| Error::InvalidEventShape)?;
    event.validate().map_err(|_| Error::InvalidEventShape)?;
    if event.schema_version != 1
        || event.run_scope != RunScope::Workflow
        || event.run_id != run
        || event.workflow_run_id.as_deref() != Some(run)
        || event.node_id.as_deref() != Some(node)
        || event.attempt_id.as_deref() != Some(attempt)
        || event.state_after != Some(ActionState::Running)
        || event.effect_id.is_some()
        || event.redaction.secrets_present
        || event.event_id != row.get::<_, String>(1).map_err(unavailable)?
        || event.action_id != Some(row.get(2).map_err(unavailable)?)
        || event.task_id != row.get::<_, String>(3).map_err(unavailable)?
        || payload != row.get::<_, String>(4).map_err(unavailable)?.as_bytes()
    {
        return Err(Error::InvalidEventShape);
    }
    if rows.next().map_err(unavailable)?.is_some() {
        return Err(Error::InvalidEventSequence);
    }
    let ExecutionEventBody::ToolCall {
        tool_name,
        tool_call_hash,
        ..
    } = event.body
    else {
        return Err(Error::InvalidEventShape);
    };
    let trace = ExecutionTrace {
        schema_version: TRACE_SCHEMA_VERSION,
        run_id: run.into(),
        attempt_id: attempt.into(),
        terminal_state: TraceTerminalState::Completed,
        events: vec![ExecutionTraceEvent {
            sequence: 1,
            event_id: event.event_id,
            kind: TraceEventKind::ToolCall,
            tool_id: Some(tool_name),
            args_digest: Some(tool_call_hash),
            approval_id: None,
            effect_id: None,
            evidence_refs: vec![],
            retry_of: None,
            outcome: TraceEventOutcome::Succeeded,
        }],
    };
    trace.validate()?;
    Ok(trace)
}

pub(crate) fn evaluate(
    database: &LocalDatabase,
    run: &str,
    node: &str,
    attempt: &str,
    expected: &str,
    arguments: &serde_json::Value,
) -> Result<TraceEvaluationReport, Error> {
    let trace = freeze(database, run, node, attempt)?;
    if crate::audit::sensitive_tool_input(arguments) || crate::audit::contains_secret(expected) {
        return Err(Error::IncompleteTrace);
    }
    let digest =
        evohime_receipts::runtime::canonical_call_hash(expected, call_scope(arguments), arguments)
            .map_err(|_| Error::InvalidAssertions)?;
    evaluate_trace(
        &trace,
        &TraceEvaluationContract {
            version: EVALUATION_CONTRACT_VERSION,
            trace_schema_version: TRACE_SCHEMA_VERSION,
            contract_id: "workflow-tool-dispatch-v1".into(),
            assertions: vec![
                TraceAssertion {
                    id: "dispatched-tool".into(),
                    rule: TraceAssertionRule::ExactToolSequence {
                        tool_ids: vec![expected.into()],
                    },
                },
                TraceAssertion {
                    id: "dispatched-arguments".into(),
                    rule: TraceAssertionRule::ExactCallDigests {
                        digests: vec![digest],
                    },
                },
            ],
        },
    )
}

pub(crate) fn check_dispatch(
    database: &LocalDatabase,
    run: &str,
    node: &crate::workflow::WorkflowNode,
    attempt: &str,
    inputs: &std::collections::BTreeMap<String, serde_json::Value>,
    registry: &crate::workflow_registry::WorkflowRegistry,
) {
    use crate::workflow::NodeType;
    use evohime_workflow::node_execution_plan::resolve_arguments;

    // Derive expectations from the graph independently of the adapter response.
    let (expected, arguments) = match &node.node_type {
        NodeType::Tool { tool } => (
            tool.tool_name.as_str(),
            resolve_arguments(&tool.arguments, inputs),
        ),
        NodeType::McpTool { mcp } => {
            let Some(entry) = registry.mcp_server(&mcp.server_id) else {
                tracing::debug!(
                    event = "workflow.dispatch_unavailable",
                    reason = "missing_server"
                );
                return;
            };
            (
                crate::workflow_registry::MCP_TOOL_NAME,
                serde_json::json!({
                    "url":entry.endpoint, "method":mcp.tool_name,
                    "params":resolve_arguments(&mcp.arguments,inputs),
                }),
            )
        }
        _ => return,
    };
    match evaluate(database, run, &node.id, attempt, expected, &arguments) {
        Ok(report) => tracing::debug!(
            event = "workflow.dispatch_evaluated",
            trace_hash = ?report.trace_hash, contract_hash = %report.contract_hash,
            outcome = ?report.outcome,
        ),
        Err(error) => tracing::debug!(
            event = "workflow.dispatch_unavailable", reason = %error,
        ),
    }
}
