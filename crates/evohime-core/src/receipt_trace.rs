//! Read-only evaluation of a single receipt-tracked terminal action.
//! Receipt attempts are distinct from benchmark and workflow node attempts.

use evohime_local_storage::{
    execution_ledger::{
        ActionState, ApprovalOutcome, ExecutionEventBody as Body, ExecutionEventV1, RunScope,
    },
    LocalDatabase,
};
use evohime_receipts::key_lifecycle::{key_id, public_key_bytes, ReceiptKeyManager};
use evohime_service_contract::execution_trace_evaluation::{
    evaluate_trace, ExecutionTrace, ExecutionTraceEvent, TraceAssertion, TraceAssertionRule,
    TraceEvaluationContract, TraceEvaluationError as Error, TraceEvaluationReport,
    TraceEventKind as Kind, TraceEventOutcome, TraceTerminalState, EVALUATION_CONTRACT_VERSION,
    TRACE_SCHEMA_VERSION,
};

/// An immutable snapshot. Evaluation cannot dispatch tools or change approvals.
#[derive(Debug)]
pub struct FrozenReceiptTrace(ExecutionTrace);

impl FrozenReceiptTrace {
    /// Evaluate only the events read from the ledger, without re-reading live state.
    pub fn evaluate(
        &self,
        contract: &TraceEvaluationContract,
    ) -> Result<TraceEvaluationReport, Error> {
        evaluate_trace(&self.0, contract)
    }
}

struct Completion {
    approval: Option<String>,
    effect: Option<String>,
    args: String,
    result: String,
    receipt_hash: String,
    receipt_id: String,
}

impl Completion {
    // Verify the receipt against the local signer history. This checks the
    // individual signature, not the trust root of an exported chain.
    fn verify(
        &self,
        keys: &ReceiptKeyManager,
        run: &str,
        action: &str,
        bytes: &[u8],
    ) -> Result<(), Error> {
        let invalid = Error::InvalidEventShape;
        let canonical = evohime_receipts::canonicalize_json(bytes).map_err(|_| invalid)?;
        let envelope: evohime_receipts::Envelope =
            serde_json::from_slice(&canonical).map_err(|_| invalid)?;
        if canonical != bytes
            || evohime_receipts::receipt_hash(&envelope).map_err(|_| invalid)? != self.receipt_hash
        {
            return Err(invalid);
        }
        let history = keys.load_history().map_err(|_| Error::IncompleteTrace)?;
        let signer = history
            .iter()
            .find(|item| item.new_key_id == envelope.key_id)
            .ok_or(Error::IncompleteTrace)?;
        let public = public_key_bytes(&signer.new_public_key).map_err(|_| invalid)?;
        if key_id(&public) != envelope.key_id {
            return Err(invalid);
        }
        evohime_receipts::verify_runtime_signature(&envelope, &public).map_err(|_| invalid)?;
        let payload = &envelope.payload;
        for (field, expected) in [
            ("receipt_id", self.receipt_id.as_str()),
            ("action_id", action),
            ("run_id", run),
            ("task_id", run),
            ("tool_name", "bash"),
            ("receipt_kind", "post_action"),
            ("action_status", "succeeded"),
            ("tool_args_hash", self.args.as_str()),
            ("result_hash", self.result.as_str()),
            (
                "policy_decision",
                if self.approval.is_some() {
                    "approval_required"
                } else {
                    "allow"
                },
            ),
        ] {
            if payload[field].as_str() != Some(expected) {
                return Err(invalid);
            }
        }
        if payload["approval_id"].as_str() != self.approval.as_deref() {
            return Err(Error::ApprovalEffectOrderViolation);
        }
        Ok(())
    }
}

/// Freeze a completed standalone terminal attempt in one SQLite read snapshot.
/// Missing, interrupted, redacted or pruned chains are never eligible for a pass.
pub fn freeze_terminal_attempt(
    database: impl std::ops::Deref<Target = LocalDatabase>,
    keys: &ReceiptKeyManager,
    run_id: &str,
    action_id: &str,
) -> Result<FrozenReceiptTrace, Error> {
    let unavailable = |_| Error::IncompleteTrace;
    let mut statement = database.connection().prepare(
        "SELECT e.payload, e.event_id, e.event_type, e.state_after,
                a.approval_id, a.tool_args_hash, a.result_hash, r.receipt_hash, r.receipt_id,
                e.run_id=a.run_id AND e.task_id=a.task_id AND e.run_scope='receipt_attempt'
                AND e.schema_version=1, e.effect_id, a.dispatch_effect_id, r.canonical_envelope
         FROM events e JOIN receipt_actions a ON a.action_id=e.action_id
         JOIN receipt_records r ON r.action_id=a.action_id AND r.receipt_hash=a.terminal_receipt_hash
         WHERE a.run_id=?1 AND a.action_id=?2 AND a.tool_name='bash'
           AND a.state='succeeded' AND a.dispatch_state='returned' AND a.completion_source='execution'
           AND r.source='signed' AND r.receipt_kind='post_action' AND r.action_status='succeeded'
           AND r.run_id=a.run_id AND r.task_id=a.task_id
           AND ((a.policy_decision='allow' AND a.approval_id IS NULL)
             OR (a.policy_decision='approval_required' AND EXISTS (
                 SELECT 1 FROM receipt_approval_intents i WHERE i.action_id=a.action_id
                 AND i.approval_id=a.approval_id AND i.state='claimed'
                 AND i.call_hash=a.tool_args_hash AND i.run_id=a.run_id AND i.task_id=a.task_id)))
         ORDER BY e.sequence_id LIMIT 5"
    ).map_err(unavailable)?;
    let mut rows = statement.query([run_id, action_id]).map_err(unavailable)?;
    let mut chain = Vec::new();
    let mut completion = None;
    while let Some(row) = rows.next().map_err(unavailable)? {
        let payload: Vec<u8> = row.get(0).map_err(unavailable)?;
        let event: ExecutionEventV1 =
            serde_json::from_slice(&payload).map_err(|_| Error::InvalidEventShape)?;
        event.validate().map_err(|_| Error::InvalidEventShape)?;
        if !row.get::<_, bool>(9).map_err(unavailable)?
            || event.schema_version != 1
            || event.run_scope != RunScope::ReceiptAttempt
            || event.run_id != run_id
            || event.task_id != run_id
            || event.action_id.as_deref() != Some(action_id)
            || event.event_id != row.get::<_, String>(1).map_err(unavailable)?
            || event.body.kind_str() != row.get::<_, String>(2).map_err(unavailable)?
            || event.state_after.map(|s| s.as_str())
                != Some(row.get::<_, String>(3).map_err(unavailable)?.as_str())
            || event.effect_id != row.get::<_, Option<String>>(10).map_err(unavailable)?
        {
            return Err(Error::InvalidEventShape);
        }
        if event.redaction.secrets_present {
            return Err(Error::IncompleteTrace);
        }
        if completion.is_none() {
            let completed = Completion {
                effect: row.get(11).map_err(unavailable)?,
                approval: row.get(4).map_err(unavailable)?,
                args: row.get(5).map_err(unavailable)?,
                result: row.get(6).map_err(unavailable)?,
                receipt_hash: row.get(7).map_err(unavailable)?,
                receipt_id: row.get(8).map_err(unavailable)?,
            };
            let envelope: Vec<u8> = row.get(12).map_err(unavailable)?;
            completion = Some((completed, envelope));
        }
        chain.push(event);
    }
    // Production passes the journal guard by value. Release it and the read
    // snapshot before accessing the key history or doing signature work.
    drop(rows);
    drop(statement);
    drop(database);
    let (completed, envelope) = completion.ok_or(Error::IncompleteTrace)?;
    completed.verify(keys, run_id, action_id, &envelope)?;
    normalize(run_id, action_id, &chain, completed)
}

fn normalize(
    run_id: &str,
    action_id: &str,
    chain: &[ExecutionEventV1],
    completed: Completion,
) -> Result<FrozenReceiptTrace, Error> {
    let mut events = Vec::new();
    let marker = |source: &ExecutionEventV1, sequence, kind| ExecutionTraceEvent {
        sequence,
        event_id: source.event_id.clone(),
        kind,
        tool_id: None,
        args_digest: None,
        approval_id: None,
        effect_id: None,
        evidence_refs: Vec::new(),
        retry_of: None,
        outcome: TraceEventOutcome::Succeeded,
    };
    let mut remaining = chain;
    if let Some(id) = &completed.approval {
        let Some((first, rest)) = chain.split_first() else {
            return Err(Error::IncompleteTrace);
        };
        if first.effect_id.is_some()
            || first.state_after != Some(ActionState::Running)
            || !matches!(&first.body, Body::ApprovalDecision { approval_intent_id, decision: ApprovalOutcome::Approved, .. } if approval_intent_id == id)
        {
            return Err(Error::ApprovalEffectOrderViolation);
        }
        events.push(ExecutionTraceEvent {
            approval_id: Some(id.clone()),
            ..marker(first, 1, Kind::ApprovalGranted)
        });
        remaining = rest;
    }
    let [call, observation, receipt] = remaining else {
        return Err(Error::IncompleteTrace);
    };
    let Body::ToolCall {
        tool_name,
        tool_call_hash,
        ..
    } = &call.body
    else {
        return Err(Error::InvalidEventSequence);
    };
    let Body::Observation { summary_digest, .. } = &observation.body else {
        return Err(Error::InvalidEventSequence);
    };
    let Body::ToolReceipt {
        receipt_action_id,
        receipt_hash,
    } = &receipt.body
    else {
        return Err(Error::InvalidEventSequence);
    };
    let result = evohime_receipts::result_hash(
        &serde_json::json!({"status":"succeeded","output_digest":summary_digest}),
    )
    .map_err(|_| Error::InvalidEventShape)?;
    if call.state_after != Some(ActionState::Running)
        || observation.state_after != Some(ActionState::Running)
        || receipt.state_after != Some(ActionState::Succeeded)
        || tool_name != "bash"
        || tool_call_hash != &completed.args
        || result != completed.result
        || receipt_action_id != action_id
        || receipt_hash != &completed.receipt_hash
    {
        return Err(Error::InvalidEventShape);
    }
    events.push(ExecutionTraceEvent {
        tool_id: Some(tool_name.clone()),
        args_digest: Some(completed.args),
        ..marker(call, events.len() as u64 + 1, Kind::ToolCall)
    });
    // The observed return is the effect boundary. Only a linked successful
    // signed receipt can establish it, never a start marker alone.
    if remaining
        .iter()
        .any(|event| event.effect_id != completed.effect)
    {
        return Err(Error::InvalidEventShape);
    }
    match (completed.approval, completed.effect) {
        (Some(approval), Some(effect))
            if uuid::Uuid::parse_str(&effect).is_ok_and(|id| id.get_version_num() == 7) =>
        {
            events.push(ExecutionTraceEvent {
                approval_id: Some(approval),
                effect_id: Some(effect),
                ..marker(observation, events.len() as u64 + 1, Kind::EffectCommitted)
            });
        }
        (None, None) => {}
        _ => return Err(Error::IncompleteTrace),
    }
    events.push(ExecutionTraceEvent {
        evidence_refs: vec![completed.receipt_id],
        ..marker(receipt, events.len() as u64 + 1, Kind::EvidenceAttached)
    });
    let trace = ExecutionTrace {
        schema_version: TRACE_SCHEMA_VERSION,
        run_id: run_id.into(),
        attempt_id: action_id.into(),
        terminal_state: TraceTerminalState::Completed,
        events,
    };
    trace.validate()?;
    Ok(FrozenReceiptTrace(trace))
}

pub(crate) fn terminal_contract() -> TraceEvaluationContract {
    TraceEvaluationContract {
        version: EVALUATION_CONTRACT_VERSION,
        trace_schema_version: TRACE_SCHEMA_VERSION,
        contract_id: "terminal-receipt-v2".into(),
        assertions: vec![
            TraceAssertion {
                id: "terminal-call".into(),
                rule: TraceAssertionRule::ExactToolSequence {
                    tool_ids: vec!["bash".into()],
                },
            },
            TraceAssertion {
                id: "signed-receipt".into(),
                rule: TraceAssertionRule::RequiresEvidence,
            },
            TraceAssertion {
                id: "approval-before-dispatch".into(),
                rule: TraceAssertionRule::ApprovalBeforeEffect,
            },
        ],
    }
}

/// Diagnostic only. Receipt and permission owners already decided the outcome.
pub(crate) fn check_terminal_completion(
    database: impl std::ops::Deref<Target = LocalDatabase>,
    keys: &ReceiptKeyManager,
    run_id: &str,
    action_id: &str,
) {
    match freeze_terminal_attempt(database, keys, run_id, action_id)
        .and_then(|trace| trace.evaluate(&terminal_contract()))
    {
        Ok(report) => tracing::debug!(
            event = "terminal.trace_evaluated", run_id, action_id,
            trace_hash = ?report.trace_hash, contract_hash = %report.contract_hash,
            outcome = ?report.outcome,
        ),
        Err(error) => tracing::debug!(
            event = "terminal.trace_unavailable", run_id, action_id, reason = %error,
        ),
    }
}
