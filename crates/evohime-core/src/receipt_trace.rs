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
use rusqlite::OptionalExtension;
use std::collections::{BTreeMap, HashSet};

// Ledger events contain bounded metadata. Reject oversized/corrupt rows before
// deserializing them or passing them to SQLite's JSON functions.
const MAX_CAPTURED_LEDGER_EVENT_BYTES: usize = 65_536;

type ReceiptRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    String,
    Vec<u8>,
);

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
        tool_name: &str,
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
            ("tool_name", tool_name),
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
    completed.verify(keys, run_id, action_id, "bash", &envelope)?;
    normalize(run_id, action_id, &chain, completed)
}

/// Freezes all successful read-only tool calls captured for one real matrix attempt.
/// Every call must have an observed result and a locally signed receipt.
pub fn freeze_benchmark_attempt(
    database: impl std::ops::Deref<Target = LocalDatabase>,
    keys: &ReceiptKeyManager,
    run_id: &str,
    attempt_id: &str,
) -> Result<ExecutionTrace, Error> {
    let unavailable = |_| Error::IncompleteTrace;
    let mut statement = database
        .connection()
        .prepare(
            "SELECT CASE WHEN length(payload) <= ?4 THEN payload END,
                    event_id,event_type,state_after,sequence_id,task_id,action_id
             FROM events
             WHERE run_scope='benchmark_attempt' AND run_id=?1
               AND CASE WHEN length(payload) <= ?4 AND json_valid(CAST(payload AS TEXT))
                   THEN json_extract(CAST(payload AS TEXT),'$.attempt_id') = ?2
                   ELSE 1 END
             ORDER BY sequence_id LIMIT ?3",
        )
        .map_err(unavailable)?;
    // Each successful call has three ledger rows and two normalized events.
    // Read one extra row to detect overflow without retaining an unbounded run.
    let max_rows = evohime_service_contract::execution_trace_evaluation::MAX_TRACE_EVENTS * 3 / 2;
    let mut rows = statement
        .query(rusqlite::params![
            run_id,
            attempt_id,
            (max_rows + 1) as i64,
            MAX_CAPTURED_LEDGER_EVENT_BYTES as i64
        ])
        .map_err(unavailable)?;
    let mut actions: BTreeMap<String, Vec<(i64, ExecutionEventV1)>> = BTreeMap::new();
    let mut event_ids = HashSet::new();
    let mut last_sequence = 0_i64;
    let mut task_id = None;
    while let Some(row) = rows.next().map_err(unavailable)? {
        if event_ids.len() >= max_rows {
            return Err(Error::EventLimitExceeded);
        }
        let payload: Vec<u8> = row.get(0).map_err(unavailable)?;
        let event: ExecutionEventV1 =
            serde_json::from_slice(&payload).map_err(|_| Error::InvalidEventShape)?;
        event.validate().map_err(|_| Error::InvalidEventShape)?;
        let event_id: String = row.get(1).map_err(unavailable)?;
        let event_type: String = row.get(2).map_err(unavailable)?;
        let state_after: Option<String> = row.get(3).map_err(unavailable)?;
        let sequence: i64 = row.get(4).map_err(unavailable)?;
        let stored_task: String = row.get(5).map_err(unavailable)?;
        let stored_action: Option<String> = row.get(6).map_err(unavailable)?;
        if event.run_scope != RunScope::BenchmarkAttempt
            || event.run_id != run_id
            || event.attempt_id.as_deref() != Some(attempt_id)
            || event.task_id != stored_task
            || event.action_id != stored_action
            || task_id.as_ref().is_some_and(|id| id != &event.task_id)
        {
            return Err(Error::InvalidEventShape);
        }
        task_id = Some(event.task_id.clone());
        if event.task_id.trim().is_empty()
            || event.event_id != event_id
            || event.body.kind_str() != event_type
            || event.state_after.map(|state| state.as_str()) != state_after.as_deref()
            || !event_ids.insert(event_id)
            || sequence <= last_sequence
        {
            return Err(Error::InvalidEventShape);
        }
        last_sequence = sequence;
        if event.redaction.secrets_present {
            return Err(Error::IncompleteTrace);
        }
        let Some(action_id) = event.action_id.clone() else {
            return Err(Error::InvalidEventShape);
        };
        actions
            .entry(action_id)
            .or_default()
            .push((sequence, event));
    }
    if actions.is_empty() {
        return Err(Error::IncompleteTrace);
    }
    let mut ordered_trace_events = Vec::with_capacity(actions.len().saturating_mul(2));
    let mut completions = Vec::with_capacity(actions.len());
    for (action_id, mut chain) in actions {
        chain.sort_by_key(|(sequence, _)| *sequence);
        let call_sequence = chain
            .first()
            .map(|(sequence, _)| *sequence)
            .unwrap_or_default();
        let events = chain
            .iter()
            .map(|(_, event)| event.clone())
            .collect::<Vec<_>>();
        if events.len() != 3 {
            return Err(Error::IncompleteTrace);
        }
        let [call, observation, receipt] = events.as_slice() else {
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
            return Err(Error::IncompleteTrace);
        };
        if call.state_after != Some(ActionState::Running)
            || observation.state_after != Some(ActionState::Running)
            || receipt.state_after != Some(ActionState::Succeeded)
            || call.action_id.as_deref() != Some(action_id.as_str())
            || observation.action_id.as_deref() != Some(action_id.as_str())
            || receipt.action_id.as_deref() != Some(action_id.as_str())
            || receipt_action_id != &action_id
        {
            return Err(Error::InvalidEventShape);
        }

        let output_hash = evohime_receipts::result_hash(
            &serde_json::json!({"status":"succeeded","output_digest":summary_digest}),
        )
        .map_err(|_| Error::InvalidEventShape)?;
        let receipt_row: Option<ReceiptRow> = database
            .connection()
            .query_row(
                "SELECT a.task_id,a.tool_name,a.tool_args_hash,a.result_hash,
                        a.approval_id,a.dispatch_effect_id,r.receipt_hash,r.receipt_id,
                        r.canonical_envelope
                 FROM receipt_actions a
                 JOIN receipt_records r ON r.action_id=a.action_id
                   AND r.receipt_hash=a.terminal_receipt_hash
                 WHERE a.action_id=?1 AND a.state='succeeded'
                   AND a.dispatch_state='returned' AND a.completion_source='execution'
                   AND a.policy_decision='allow' AND a.approval_id IS NULL
                   AND a.dispatch_effect_id IS NULL
                   AND r.source='signed' AND r.receipt_kind='post_action'
                   AND r.action_status='succeeded' AND r.run_id=a.run_id
                   AND r.task_id=a.task_id",
                [action_id.as_str()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                    ))
                },
            )
            .optional()
            .map_err(unavailable)?;
        let Some((
            task_id,
            recorded_tool,
            args,
            result,
            approval,
            effect,
            recorded_hash,
            receipt_id,
            envelope,
        )) = receipt_row
        else {
            return Err(Error::IncompleteTrace);
        };
        if recorded_tool != *tool_name
            || args != *tool_call_hash
            || result != output_hash
            || recorded_hash != *receipt_hash
            || approval.is_some()
            || effect.is_some()
            || task_id != call.task_id
        {
            return Err(Error::InvalidEventShape);
        }
        let completed = Completion {
            approval,
            effect,
            args,
            result,
            receipt_hash: recorded_hash,
            receipt_id: receipt_id.clone(),
        };
        completions.push((
            completed,
            task_id,
            action_id.clone(),
            tool_name.clone(),
            envelope,
        ));
        let call_trace = ExecutionTraceEvent {
            sequence: 0,
            event_id: call.event_id.clone(),
            kind: Kind::ToolCall,
            tool_id: Some(tool_name.clone()),
            args_digest: Some(tool_call_hash.clone()),
            approval_id: None,
            effect_id: None,
            evidence_refs: Vec::new(),
            retry_of: None,
            outcome: TraceEventOutcome::Succeeded,
        };
        let evidence_trace = ExecutionTraceEvent {
            sequence: 0,
            event_id: receipt.event_id.clone(),
            kind: Kind::EvidenceAttached,
            tool_id: None,
            args_digest: None,
            approval_id: None,
            effect_id: None,
            evidence_refs: vec![receipt_id],
            retry_of: None,
            outcome: TraceEventOutcome::Succeeded,
        };
        ordered_trace_events.push((call_sequence, call_trace));
        ordered_trace_events.push((chain[2].0, evidence_trace));
    }

    drop(rows);
    drop(statement);
    drop(database);
    for (completed, task_id, action_id, tool_name, envelope) in completions {
        completed.verify(keys, &task_id, &action_id, &tool_name, &envelope)?;
    }
    ordered_trace_events.sort_by_key(|(sequence, _)| *sequence);
    let normalized = ordered_trace_events
        .into_iter()
        .enumerate()
        .map(|(index, (_, mut event))| {
            event.sequence = index as u64 + 1;
            event
        })
        .collect();

    let trace = ExecutionTrace {
        schema_version: TRACE_SCHEMA_VERSION,
        run_id: run_id.to_owned(),
        attempt_id: attempt_id.to_owned(),
        terminal_state: TraceTerminalState::Completed,
        events: normalized,
    };
    trace.validate()?;
    Ok(trace)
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
