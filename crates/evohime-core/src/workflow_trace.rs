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
    approval_required: bool,
) -> Result<ExecutionTrace, Error> {
    // One snapshot, including failed predecessors. Keep missing dispatch links visible
    // and reject extra rows rather than silently taking only the final success.
    let unavailable = |_| Error::IncompleteTrace;
    let mut statement = database.connection().prepare(
        "SELECT e.payload, w.ledger_event_id, e.action_id, r.task_id, w.payload_json,
                a.attempt_id, a.attempt, n.attempts, a.outcome, a.error_code,
                w.run_sequence, e.sequence_id, a.input_hash,
                n.approval_id, (
                    SELECT g.sequence_id FROM workflow_run_events g
                    WHERE g.run_id=n.run_id AND g.node_id=n.node_id
                      AND g.event_type='workflow.node_approved' AND g.attempt_id=''
                      AND n.approval_id <> '' AND g.run_sequence < w.run_sequence
                      AND json_extract(g.payload_json,'$.approval_id')=n.approval_id
                      AND EXISTS (
                        SELECT 1 FROM workflow_run_events q
                        WHERE q.run_id=g.run_id AND q.node_id=g.node_id
                          AND q.event_type='workflow.node_waiting_approval' AND q.attempt_id=''
                          AND q.run_sequence < g.run_sequence
                          AND json_extract(q.payload_json,'$.approval_id')=n.approval_id
                      )
                    ORDER BY g.run_sequence DESC LIMIT 1
                )
         FROM workflow_node_attempts a
         JOIN workflow_runs r ON r.run_id=a.run_id
         JOIN workflow_run_nodes n ON n.run_id=a.run_id AND n.node_id=a.node_id
         LEFT JOIN workflow_run_events w ON w.run_id=a.run_id AND w.node_id=a.node_id
              AND w.attempt_id=a.attempt_id
              AND (w.ledger_sequence_id IS NOT NULL OR w.event_type='ledger.tool_call')
         LEFT JOIN events e ON e.sequence_id=w.ledger_sequence_id AND e.event_id=w.ledger_event_id
              AND e.run_id=r.run_id AND e.workflow_run_id=r.run_id AND e.task_id=r.task_id
              AND e.run_scope='workflow' AND e.schema_version=1 AND e.state_after='running'
              AND e.event_type=w.event_type AND e.event_type='ledger.tool_call' AND e.effect_id IS NULL
              AND a.graph_hash=r.graph_hash AND a.completed_at_ms IS NOT NULL
         WHERE a.run_id=?1 AND a.node_id=?2 AND n.state='succeeded' AND r.cancel_requested=0
           AND r.state IN ('running','completed')
         ORDER BY a.attempt LIMIT ?3"
    ).map_err(unavailable)?;
    let limit = crate::workflow::MAX_RETRY_ATTEMPTS;
    let mut rows = statement
        .query(rusqlite::params![run, node, limit + 1])
        .map_err(unavailable)?;
    let mut events = Vec::new();
    let mut previous = (-1_i64, 0_i64);
    let mut actions = std::collections::BTreeSet::new();
    let mut inputs = None;
    let mut complete = false;
    while let Some(row) = rows.next().map_err(unavailable)? {
        if approval_required && events.is_empty() {
            let grant: Option<i64> = row.get(14).map_err(unavailable)?;
            let grant = grant.ok_or(Error::ApprovalEffectOrderViolation)?;
            events.push(ExecutionTraceEvent {
                sequence: 1,
                event_id: grant.to_string(),
                kind: TraceEventKind::ApprovalGranted,
                approval_id: Some(row.get(13).map_err(unavailable)?),
                tool_id: None,
                args_digest: None,
                effect_id: None,
                evidence_refs: vec![],
                retry_of: None,
                outcome: TraceEventOutcome::Succeeded,
            });
        }
        let id: String = row.get(5).map_err(unavailable)?;
        let number: u32 = row.get(6).map_err(unavailable)?;
        let total: u32 = row.get(7).map_err(unavailable)?;
        let outcome: String = row.get(8).map_err(unavailable)?;
        let code: String = row.get(9).map_err(unavailable)?;
        let sequence: (i64, i64) = (
            row.get(10).map_err(unavailable)?,
            row.get(11).map_err(unavailable)?,
        );
        let input: String = row.get(12).map_err(unavailable)?;
        let action: String = row.get(2).map_err(unavailable)?;
        if complete
            || number as usize != actions.len() + 1
            || total > limit
            || number > total
            || sequence.0 <= previous.0
            || sequence.1 <= previous.1
            || !actions.insert(action)
            || inputs.as_ref().is_some_and(|prior| prior != &input)
        {
            return Err(Error::InvalidEventSequence);
        }
        previous = sequence;
        inputs = Some(input);
        complete = number == total;
        let result = if complete && id == attempt && outcome == "succeeded" && code.is_empty() {
            TraceEventOutcome::Succeeded
        } else if !complete && outcome == "failed" && code == "execution_failed" {
            // The real adapter only marks execution failures and timeouts transient.
            // A timeout cannot establish whether the external effect committed.
            TraceEventOutcome::Failed
        } else {
            return Err(Error::IncompleteTrace);
        };
        events.push(decode_call(
            row,
            run,
            node,
            &id,
            events.len() as u64 + 1,
            result,
        )?);
    }
    if !complete {
        return Err(Error::IncompleteTrace);
    }
    let trace = ExecutionTrace {
        schema_version: TRACE_SCHEMA_VERSION,
        run_id: run.into(),
        attempt_id: attempt.into(),
        terminal_state: TraceTerminalState::Completed,
        events,
    };
    trace.validate()?;
    Ok(trace)
}

fn decode_call(
    row: &rusqlite::Row<'_>,
    run: &str,
    node: &str,
    attempt: &str,
    sequence: u64,
    outcome: TraceEventOutcome,
) -> Result<ExecutionTraceEvent, Error> {
    let unavailable = |_| Error::IncompleteTrace;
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
    let ExecutionEventBody::ToolCall {
        tool_name,
        tool_call_hash,
        ..
    } = event.body
    else {
        return Err(Error::InvalidEventShape);
    };
    Ok(ExecutionTraceEvent {
        sequence,
        event_id: event.event_id,
        kind: TraceEventKind::ToolCall,
        tool_id: Some(tool_name),
        args_digest: Some(tool_call_hash),
        approval_id: None,
        effect_id: None,
        evidence_refs: vec![],
        retry_of: None,
        outcome,
    })
}

pub(crate) fn evaluate(
    database: &LocalDatabase,
    run: &str,
    node: &str,
    attempt: &str,
    expected: &str,
    arguments: &serde_json::Value,
    policy: &crate::workflow::ExecutionPolicy,
) -> Result<TraceEvaluationReport, Error> {
    let trace = freeze(database, run, node, attempt, policy.approval.required)?;
    if crate::audit::sensitive_tool_input(arguments) || crate::audit::contains_secret(expected) {
        return Err(Error::IncompleteTrace);
    }
    let digest =
        evohime_receipts::runtime::canonical_call_hash(expected, call_scope(arguments), arguments)
            .map_err(|_| Error::InvalidAssertions)?;
    let approval_events = usize::from(policy.approval.required);
    let calls = trace.events.len() - approval_events;
    evaluate_trace(
        &trace,
        &TraceEvaluationContract {
            version: EVALUATION_CONTRACT_VERSION,
            trace_schema_version: TRACE_SCHEMA_VERSION,
            contract_id: "workflow-tool-dispatch-v2".into(),
            assertions: vec![
                TraceAssertion {
                    id: "dispatched-tool".into(),
                    rule: TraceAssertionRule::ExactToolSequence {
                        tool_ids: vec![expected.into(); calls],
                    },
                },
                TraceAssertion {
                    id: "dispatched-arguments".into(),
                    rule: TraceAssertionRule::ExactCallDigests {
                        digests: vec![digest; calls],
                    },
                },
                TraceAssertion {
                    id: "attempt-limit".into(),
                    rule: TraceAssertionRule::MaxEvents {
                        maximum: policy.retry.max_attempts as usize + approval_events,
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
    match evaluate(
        database,
        run,
        &node.id,
        attempt,
        expected,
        &arguments,
        &node.execution,
    ) {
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
