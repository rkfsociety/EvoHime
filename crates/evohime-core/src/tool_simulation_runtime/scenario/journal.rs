//! Durable turn binding for the existing simulation owner.
//! No scheduler, model dispatch, live adapter or production approval grant is provided.
//! Trace and observation inputs must originate from the trusted capture owner,
//! never from the scripted actor or model text.

use super::{
    digest, valid_digest, validate_id, FrozenScenario, ScenarioOutcome, TransitionTarget,
    TurnObservation,
};
use crate::agent_benchmark_matrix::{
    run_matrix, AgentProfile, AttemptOutcome, AttemptResult, BenchmarkAttemptContext,
    BenchmarkChallenge, BenchmarkExecutor, BenchmarkMode, BenchmarkPolicy, BenchmarkReport,
    BenchmarkSuite, BenchmarkTraceFixture, BenchmarkTraceObservation, FailureClass, ModelProfile,
    TraceFixtureBenchmarkExecutor, UnavailableBenchmarkExecutor, MAX_TRACE_FIXTURE_OBSERVATIONS,
};
use crate::tool_simulation_runtime::{
    ResponseContract, SimulationError, SimulationRequest, SimulationResult, ToolSimulationMode,
    ToolSimulationRuntime,
};
use evohime_local_storage::{
    domains::evaluation::{
        begin_scenario_turn, commit_scenario_turn_with_evidence, get_run, latest_scenario_turn,
        scenario_turn_history, ScenarioTurnCheckpoint, ScenarioTurnCommit, ScenarioTurnEvidence,
        ScenarioTurnKey, MAX_SCENARIO_EVIDENCE_BYTES,
    },
    LocalDatabase, StorageError,
};
use serde::{Deserialize, Serialize};
use std::io::{self, Write};

use evohime_service_contract::execution_trace_evaluation::{
    evaluate_trace, ExecutionTrace, ExecutionTraceEvent, TraceEvaluationContract,
    TraceEvaluationOutcome, TraceEvaluationReport, TraceEventKind, TraceEventOutcome,
    TraceTerminalState, MAX_TRACE_EVENTS, TRACE_SCHEMA_VERSION,
};

/// Errors for the durable synthetic turn owner. No raw trace or actor text is logged.
#[derive(Debug, thiserror::Error)]
pub enum ScenarioJournalError {
    /// The requested simulation does not match the stored run.
    #[error("scenario_identity_mismatch")]
    Identity,
    /// The owner cancelled the run.
    #[error("scenario_cancelled")]
    Cancelled,
    /// The synthetic registry has no authority for this action.
    #[error("scenario tool or route forbidden")]
    Forbidden,
    /// Scenario definition or typed transition was invalid.
    #[error("scenario contract: {0}")]
    Contract(#[from] SimulationError),
    /// Existing benchmark store rejected the operation.
    #[error("scenario journal storage")]
    Storage(#[from] StorageError),
    /// A pending turn may have executed before interruption; do not redispatch.
    #[error("ambiguous pending scenario turn")]
    Pending,
    /// Expected committed evidence is absent or mismatched.
    #[error("scenario evidence mismatch")]
    Evidence,
    /// A scenario reached a terminal scripted transition.
    #[error("scenario is terminal")]
    Terminal,
    /// Another owner reserved the turn or the benchmark run is no longer active.
    #[error("scenario turn not reserved")]
    NotReserved,
}

/// Prior evidence retrieved from the authoritative capture/evidence owner.
/// This is not a persisted permission and cannot substitute for the actual trace.
pub struct PriorScenarioEvidence<'a> {
    /// Exact graph node of the prior checkpoint.
    pub turn_id: &'a str,
    /// Typed observation recorded by the runtime.
    pub observation: TurnObservation,
    /// Complete redacted trace for that particular turn scope.
    pub trace: &'a ExecutionTrace,
}

/// Non-cloneable in-process claim returned only after a new durable reservation.
/// Dropping it leaves the row pending; reopening cannot recreate this claim.
pub struct ClaimedScenarioTurn<'a> {
    scenario: &'a FrozenScenario,
    database: &'a LocalDatabase,
    attempt_id: String,
    position: u32,
    turn_id: String,
    turn_hash: String,
    snapshot_hash: String,
    input_hash: String,
    trace_scope: String,
    deadline: std::time::Instant,
    successful_calls: Vec<(String, String)>,
    fixture_attempts: u32,
    reserved_count: Option<usize>,
    approval_gate: Option<SyntheticApprovalGate>,
    approved_proof: Option<SyntheticApprovalProof>,
    approval_decided: bool,
}

struct EvidenceDigests {
    target: TransitionTarget,
    transition: String,
    trace: String,
    next: Option<String>,
    retained_json: String,
    approval_gate: Option<SyntheticApprovalGate>,
    approved_proof: Option<SyntheticApprovalProof>,
    observation: TurnObservation,
    trace_value: ExecutionTrace,
}

const RETAINED_EVIDENCE_VERSION: u32 = 1;
const RETAINED_APPROVAL_VERSION: u32 = 2;

/// Trusted simulation-owner decision, never parsed from actor/model prose.
/// It cannot grant real access or widen the existing capability policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntheticApprovalDecision {
    /// Owner allowed the exact fixture request inside this simulation only.
    ApproveFixture,
    /// Owner denied the test request.
    Deny,
}

#[derive(Clone)]
struct SyntheticApprovalGate {
    trace_scope: String,
    tool_id: String,
    input_hash: String,
}

/// Redacted receipt of a successful fixture-only approved call. Private fields
/// and no public constructor: the live claim is the only issuing owner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SyntheticApprovalProof {
    turn_scope: String,
    gate_scope: String,
    policy_hash: String,
    tool_id: String,
    input_hash: String,
    fixture_hash: String,
    request_hash: String,
    output_hash: String,
}

impl SyntheticApprovalProof {
    fn approval_id(&self) -> Result<String, SimulationError> {
        digest(&("synthetic-fixture-approval-v1", self))
    }
}

fn proof_version(proof: Option<&SyntheticApprovalProof>) -> u32 {
    if proof.is_some() {
        RETAINED_APPROVAL_VERSION
    } else {
        RETAINED_EVIDENCE_VERSION
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RetainedScenarioEvidence<T> {
    version: u32,
    turn_id: String,
    observation: TurnObservation,
    trace: T,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    synthetic_approval: Option<SyntheticApprovalProof>,
}

struct BoundedEvidence(Vec<u8>);

impl Write for BoundedEvidence {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > MAX_SCENARIO_EVIDENCE_BYTES.saturating_sub(self.0.len()) {
            return Err(io::Error::other("scenario_evidence_limit"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encode_retained_evidence(
    turn_id: &str,
    observation: TurnObservation,
    trace: &ExecutionTrace,
    approval: Option<&SyntheticApprovalProof>,
) -> Result<String, ScenarioJournalError> {
    // This is the existing redacted trace contract, not arbitrary event JSON.
    // Reject paths, free-form text and oversized identifiers before retention.
    validate_id(turn_id)?;
    validate_id(&trace.run_id)?;
    validate_id(&trace.attempt_id)?;
    if trace.events.len() > evohime_service_contract::execution_trace_evaluation::MAX_TRACE_EVENTS {
        return Err(ScenarioJournalError::Evidence);
    }
    for event in &trace.events {
        validate_id(&event.event_id)?;
        if event.evidence_refs.len()
            > evohime_service_contract::execution_trace_evaluation::MAX_ASSERTION_ITEMS
        {
            return Err(ScenarioJournalError::Evidence);
        }
        for reference in event.evidence_refs.iter().map(String::as_str).chain(
            [
                event.tool_id.as_deref(),
                event.approval_id.as_deref(),
                event.effect_id.as_deref(),
                event.retry_of.as_deref(),
            ]
            .into_iter()
            .flatten(),
        ) {
            validate_id(reference)?;
        }
        if event
            .args_digest
            .as_deref()
            .is_some_and(|hash| !valid_digest(hash))
        {
            return Err(ScenarioJournalError::Evidence);
        }
    }
    let payload = RetainedScenarioEvidence {
        version: proof_version(approval),
        turn_id: turn_id.into(),
        observation,
        trace,
        synthetic_approval: approval.cloned(),
    };
    let mut buffer = BoundedEvidence(Vec::with_capacity(1024));
    serde_json::to_writer(&mut buffer, &payload).map_err(|_| ScenarioJournalError::Evidence)?;
    String::from_utf8(buffer.0).map_err(|_| ScenarioJournalError::Evidence)
}

fn turn_scope(key: ScenarioTurnKey<'_>) -> Result<String, SimulationError> {
    digest(&(
        "scenario-turn-trace-v1",
        key.run_id,
        key.attempt_id,
        key.position,
        key.snapshot_hash,
        key.turn_hash,
        key.input_hash,
    ))
}

fn checked_evidence(
    scenario: &FrozenScenario,
    key: ScenarioTurnKey<'_>,
    turn_id: &str,
    observation: TurnObservation,
    trace: &ExecutionTrace,
    approval: Option<&SyntheticApprovalProof>,
) -> Result<EvidenceDigests, ScenarioJournalError> {
    if trace.run_id != key.run_id
        || trace.attempt_id != turn_scope(key)?
        || digest(&turn_id)? != key.turn_hash
    {
        return Err(ScenarioJournalError::Evidence);
    }
    // A trace may include denied or failed calls outside successful receipts.
    // Count those too, both on commit and when verifying retained evidence.
    if trace.events.len() > MAX_TRACE_EVENTS
        || trace
            .events
            .iter()
            .filter(|event| event.kind == TraceEventKind::ToolCall)
            .count()
            > scenario.bounds().max_steps_per_turn as usize
    {
        return Err(ScenarioJournalError::Evidence);
    }
    let retained_json = encode_retained_evidence(turn_id, observation, trace, approval)?;
    let trace_hash = trace
        .legacy_tool_trace_digest()
        .map_err(|_| ScenarioJournalError::Evidence)?;
    // A trace for an interrupted gate is not proof of completion. The typed
    // gate/fixture observation itself is supplied by the existing runtime owner.
    let compatible = match observation {
        TurnObservation::Completed => trace.terminal_state == TraceTerminalState::Completed,
        TurnObservation::ClarificationRequested | TurnObservation::ApprovalRequired => {
            trace.terminal_state == TraceTerminalState::Partial
        }
        TurnObservation::ToolFailed | TurnObservation::FixtureUnavailable => {
            matches!(
                trace.terminal_state,
                TraceTerminalState::Failed | TraceTerminalState::Partial
            ) && trace.events.iter().any(|e| {
                e.kind == TraceEventKind::ToolCall
                    && matches!(
                        e.outcome,
                        TraceEventOutcome::Failed | TraceEventOutcome::Denied
                    )
            })
        }
        TurnObservation::Cancelled => trace.terminal_state == TraceTerminalState::Interrupted,
        TurnObservation::Unknown => false,
    };
    if !compatible {
        return Err(ScenarioJournalError::Evidence);
    }

    let mut approval_sequence = None;
    let mut approved_call_count = 0;
    let approval_id = if let Some(proof) = approval {
        if key.position <= 1
            || proof.turn_scope != turn_scope(key)?
            || proof.gate_scope == proof.turn_scope
            || proof.policy_hash != scenario.snapshot.policy_hash
            || ![&proof.gate_scope, &proof.request_hash, &proof.output_hash]
                .iter()
                .all(|hash| valid_digest(hash))
            || !scenario.environment.fixtures.iter().any(|fixture| {
                fixture.tool_id == proof.tool_id
                    && fixture.input_hash == proof.input_hash
                    && fixture.fixture_hash == proof.fixture_hash
            })
        {
            return Err(ScenarioJournalError::Evidence);
        }
        Some(proof.approval_id()?)
    } else {
        None
    };
    for event in &trace.events {
        // This contract recognizes only synthetic approval events bound to
        // a real fixture-only receipt. Real effect events remain forbidden.
        if event.kind == TraceEventKind::EffectCommitted {
            return Err(ScenarioJournalError::Evidence);
        }
        if event.kind == TraceEventKind::ApprovalGranted {
            if approval_id.is_none()
                || event.approval_id != approval_id
                || approval_sequence.is_some()
            {
                return Err(ScenarioJournalError::Evidence);
            }
            approval_sequence = Some(event.sequence);
        }
        if let Some(proof) = approval {
            if event.kind == TraceEventKind::ToolCall
                && event.outcome == TraceEventOutcome::Succeeded
            {
                if event.tool_id.as_deref() != Some(proof.tool_id.as_str())
                    || event.args_digest.as_deref() != Some(proof.input_hash.as_str())
                    || approval_sequence.is_none_or(|sequence| sequence >= event.sequence)
                {
                    return Err(ScenarioJournalError::Evidence);
                }
                approved_call_count += 1;
            }
        }
        if event.kind == TraceEventKind::ToolCall
            && event.outcome == TraceEventOutcome::Succeeded
            && !scenario.environment.fixtures.iter().any(|fixture| {
                event.tool_id.as_deref() == Some(fixture.tool_id.as_str())
                    && event.args_digest.as_deref() == Some(fixture.input_hash.as_str())
            })
        {
            return Err(ScenarioJournalError::Evidence);
        }
    }
    if approval.is_some() && (approval_sequence.is_none() || approved_call_count != 1) {
        return Err(ScenarioJournalError::Evidence);
    }
    // A gate binds the exact denied request, not the actor's statement that
    // approval was requested. Ambiguous/missing denied calls cannot authorize.
    let approval_gate = if observation == TurnObservation::ApprovalRequired {
        let mut denied = trace.events.iter().filter(|event| {
            event.kind == TraceEventKind::ToolCall && event.outcome == TraceEventOutcome::Denied
        });
        let gate = denied.next().and_then(|event| {
            Some(SyntheticApprovalGate {
                trace_scope: trace.attempt_id.clone(),
                tool_id: event.tool_id.clone()?,
                input_hash: event.args_digest.clone()?,
            })
        });
        if denied.next().is_some() {
            None
        } else {
            gate
        }
    } else {
        None
    };
    if observation == TurnObservation::ApprovalRequired && approval_gate.is_none() {
        return Err(ScenarioJournalError::Evidence);
    }
    let target = scenario.transition(turn_id, observation, key.position)?;
    let next = match &target {
        TransitionTarget::Next { turn_id } => Some(digest(turn_id)?),
        TransitionTarget::Finish { .. } => None,
    };
    let transition = if let Some(proof) = approval {
        digest(&(
            "scenario-turn-transition-v2",
            turn_scope(key)?,
            observation,
            &target,
            &trace_hash,
            proof,
        ))?
    } else {
        digest(&(
            "scenario-turn-transition-v1",
            turn_scope(key)?,
            observation,
            &target,
            &trace_hash,
        ))?
    };
    Ok(EvidenceDigests {
        target,
        transition,
        trace: trace_hash,
        next,
        retained_json,
        approval_gate,
        approved_proof: approval.cloned(),
        observation,
        trace_value: trace.clone(),
    })
}

/// Result of the existing trace evaluator applied to a verified committed
/// scenario chain. A scripted condition alone never constitutes acceptance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommittedScenarioEvaluation {
    /// Scripted graph outcome, independently of trace assertions.
    pub scenario_outcome: ScenarioOutcome,
    /// Number of verified committed turns.
    pub committed_turns: u32,
    /// Existing plan 184 trace report, absent when terminal trace not completed.
    pub trace_report: Option<TraceEvaluationReport>,
    /// Both scripted condition and actual trace assertions passed.
    pub accepted: bool,
    /// Stable report digest bound to frozen snapshot and attempt identity.
    pub report_hash: String,
}

/// Matrix binding for retained scenarios. The suite supplies one synthetic
/// challenge without external traces. Snapshots are ordered by model, then
/// attempt number. Agent profiles share snapshots but never journal keys.
pub struct ScenarioMatrix<'a> {
    /// Database that owns the committed turn chains.
    pub database: &'a LocalDatabase,
    /// Original validated suite, before attaching verified observations.
    pub suite: &'a BenchmarkSuite,
    /// Deterministic execution policy used when reserving turns.
    pub policy: &'a BenchmarkPolicy,
    /// Frozen snapshots for each model and seed.
    pub scenarios: &'a [&'a FrozenScenario],
    /// Assertions used when freezing the scenarios.
    pub contract: &'a TraceEvaluationContract,
}

/// Stable storage key for use with claim_next_turn before matrix evaluation.
/// Bind full inputs so a repeated seed or a relabeled profile cannot borrow proof.
pub fn matrix_attempt_key(
    challenge: &BenchmarkChallenge,
    model: &ModelProfile,
    agent: &AgentProfile,
    number: u16,
) -> Result<String, ScenarioJournalError> {
    if number == 0 || !challenge.synthetic_only || challenge.trace_fixture.is_some() {
        return Err(ScenarioJournalError::Evidence);
    }
    challenge
        .validate()
        .map_err(|_| ScenarioJournalError::Evidence)?;
    model
        .validate()
        .map_err(|_| ScenarioJournalError::Evidence)?;
    agent
        .validate()
        .map_err(|_| ScenarioJournalError::Evidence)?;
    Ok(digest(&(
        "scenario-matrix-v1",
        challenge,
        model,
        agent,
        number,
    ))?)
}

struct VerifiedAttempts(std::collections::BTreeMap<String, CommittedScenarioEvaluation>);

impl BenchmarkExecutor for VerifiedAttempts {
    fn execute_attempt(&self, context: BenchmarkAttemptContext<'_>) -> AttemptResult {
        let mut result = TraceFixtureBenchmarkExecutor.execute_attempt(context);
        let Some(verified) = result
            .trace_source_attempt_id
            .as_ref()
            .and_then(|id| self.0.get(id))
        else {
            result.outcome = AttemptOutcome::Unavailable;
            result.trace_evaluation = None;
            result.trace_reason_code = Some("trace_observation_missing".into());
            return result;
        };
        if result.trace_evaluation != verified.trace_report || verified.trace_report.is_none() {
            result.outcome = AttemptOutcome::Unavailable;
            result.failure_class = Some(FailureClass::Evaluator);
            result.trace_evaluation = None;
            result.trace_reason_code = Some("trace_unavailable".into());
            return result;
        }
        result.output_digest = verified.report_hash.clone();
        if !verified.accepted {
            result.outcome = AttemptOutcome::Failed;
            result.failure_class = Some(FailureClass::Evaluator);
        }
        result
    }

    fn execute(
        &self,
        challenge: &BenchmarkChallenge,
        model: &ModelProfile,
        agent: &AgentProfile,
        seed: u64,
    ) -> AttemptResult {
        UnavailableBenchmarkExecutor.execute(challenge, model, agent, seed)
    }
}

impl ScenarioMatrix<'_> {
    /// Revalidate committed evidence and aggregate it through the existing
    /// matrix. No live execution, replay or external trace injection is allowed.
    pub fn evaluate(&self, source_commit: &str) -> Result<BenchmarkReport, ScenarioJournalError> {
        self.suite
            .validate()
            .map_err(|_| ScenarioJournalError::Evidence)?;
        self.policy
            .validate()
            .map_err(|_| ScenarioJournalError::Evidence)?;
        let [challenge] = self.suite.challenges.as_slice() else {
            return Err(ScenarioJournalError::Evidence);
        };
        let count = self.suite.model_profiles.len() * usize::from(self.policy.attempts);
        if self.policy.mode != BenchmarkMode::Deterministic
            || count != self.scenarios.len()
            || count * self.suite.agent_profiles.len() > MAX_TRACE_FIXTURE_OBSERVATIONS
            || !challenge.synthetic_only
            || challenge.trace_fixture.is_some()
            || self.suite.thresholds.max_latency_p95_ms.is_some()
            || self.suite.thresholds.max_cost_p95_micros.is_some()
            || self.policy.global_cost_budget_micros.is_some()
            || challenge.max_cost_micros.is_some()
            || challenge.max_tokens.is_some()
            || self.policy.global_token_budget.is_some()
        {
            return Err(ScenarioJournalError::Evidence);
        }
        let first = self
            .scenarios
            .first()
            .ok_or(ScenarioJournalError::Evidence)?;
        let run_id = &first.snapshot.run_id;
        let mut attempts = VerifiedAttempts(std::collections::BTreeMap::new());
        let mut observations = Vec::new();
        let mut event_count = 0usize;
        for (index, scenario) in self.scenarios.iter().enumerate() {
            let repeats = usize::from(self.policy.attempts);
            let model = &self.suite.model_profiles[index / repeats];
            let number = (index % repeats) as u16 + 1;
            let snapshot = scenario.snapshot();
            if snapshot.run_id != *run_id
                || snapshot.model_hash != model.content_hash
                || snapshot.seed != self.policy.seed.wrapping_add(u64::from(number - 1))
                || scenario.bounds().timeout_ms_per_turn > challenge.timeout_ms
                || scenario.definition.scenario_id != challenge.id
                || snapshot.scenario_hash != first.snapshot.scenario_hash
                || snapshot.actor_hash != first.snapshot.actor_hash
                || snapshot.environment_hash != first.snapshot.environment_hash
                || snapshot.policy_hash != first.snapshot.policy_hash
                || snapshot.authority_hash != first.snapshot.authority_hash
                || model
                    .max_output_tokens
                    .is_some_and(|max| scenario.bounds().max_output_tokens_per_turn > max)
            {
                return Err(ScenarioJournalError::Evidence);
            }
            for agent in &self.suite.agent_profiles {
                let key = matrix_attempt_key(challenge, model, agent, number)?;
                let (evaluation, trace) =
                    scenario.evaluation_with_trace(self.database, &key, self.contract)?;
                event_count += trace.events.len();
                if event_count > MAX_TRACE_EVENTS
                    || trace.events.len() > challenge.max_steps as usize
                {
                    return Err(SimulationError::Limit("scenario_matrix_events").into());
                }
                if attempts.0.insert(key, evaluation).is_some() {
                    return Err(ScenarioJournalError::Evidence);
                }
                observations.push(BenchmarkTraceObservation {
                    model_profile_id: model.id.clone(),
                    agent_profile_id: agent.id.clone(),
                    attempt_number: number,
                    trace,
                });
            }
        }
        let mut suite = self.suite.clone();
        suite.challenges[0].trace_fixture = Some(BenchmarkTraceFixture {
            observations,
            contract: self.contract.clone(),
        });
        run_matrix(
            &suite,
            self.policy,
            run_id,
            source_commit,
            &attempts,
            &Default::default(),
        )
        .map_err(|_| ScenarioJournalError::Evidence)
    }
}

impl FrozenScenario {
    fn verify_checkpoint(
        &self,
        attempt_id: &str,
        row: &ScenarioTurnCheckpoint,
        prior: PriorScenarioEvidence<'_>,
        approval: Option<&SyntheticApprovalProof>,
    ) -> Result<EvidenceDigests, ScenarioJournalError> {
        if row.transition_hash.is_none() {
            return Err(ScenarioJournalError::Pending);
        }
        let key = ScenarioTurnKey {
            run_id: &self.snapshot.run_id,
            attempt_id,
            position: row.position,
            snapshot_hash: &row.snapshot_hash,
            turn_hash: &row.turn_hash,
            input_hash: &row.input_hash,
        };
        let observed = checked_evidence(
            self,
            key,
            prior.turn_id,
            prior.observation,
            prior.trace,
            approval,
        )?;
        if row.transition_hash.as_deref() != Some(observed.transition.as_str())
            || row.trace_hash.as_deref() != Some(observed.trace.as_str())
            || row.next_turn_hash != observed.next
        {
            return Err(ScenarioJournalError::Evidence);
        }
        Ok(observed)
    }

    fn resolve_checkpoint(
        &self,
        attempt_id: &str,
        row: &ScenarioTurnCheckpoint,
        prior: Option<PriorScenarioEvidence<'_>>,
    ) -> Result<EvidenceDigests, ScenarioJournalError> {
        if row.transition_hash.is_none() {
            return Err(ScenarioJournalError::Pending);
        }
        if let Some(raw) = &row.evidence_json {
            if raw.len() > MAX_SCENARIO_EVIDENCE_BYTES {
                return Err(ScenarioJournalError::Evidence);
            }
            let retained: RetainedScenarioEvidence<ExecutionTrace> =
                serde_json::from_str(raw).map_err(|_| ScenarioJournalError::Evidence)?;
            if retained.version != proof_version(retained.synthetic_approval.as_ref()) {
                return Err(ScenarioJournalError::Evidence);
            }
            let target = self.verify_checkpoint(
                attempt_id,
                row,
                PriorScenarioEvidence {
                    turn_id: &retained.turn_id,
                    observation: retained.observation,
                    trace: &retained.trace,
                },
                retained.synthetic_approval.as_ref(),
            )?;
            // If the caller has external proof, it must independently agree.
            // Never ignore corrupted retained evidence in favor of a new source.
            if let Some(prior) = prior {
                self.verify_checkpoint(
                    attempt_id,
                    row,
                    prior,
                    retained.synthetic_approval.as_ref(),
                )?;
            }
            return Ok(target);
        }
        // Older digest-only rows need actual separately retained proof, not a
        // manufactured transition or a fresh dispatch.
        self.verify_checkpoint(
            attempt_id,
            row,
            prior.ok_or(ScenarioJournalError::Evidence)?,
            None,
        )
    }

    fn verify_chain(
        &self,
        attempt_id: &str,
        rows: &[ScenarioTurnCheckpoint],
        mut prior: Option<PriorScenarioEvidence<'_>>,
    ) -> Result<Vec<EvidenceDigests>, ScenarioJournalError> {
        if rows.len() > self.bounds().max_turns as usize {
            return Err(ScenarioJournalError::Evidence);
        }
        let mut verified = Vec::<EvidenceDigests>::with_capacity(rows.len());
        let mut expected = Some(digest(&self.first_turn())?);
        for (index, row) in rows.iter().enumerate() {
            if row.position as usize != index + 1
                || expected.as_deref() != Some(row.turn_hash.as_str())
            {
                return Err(ScenarioJournalError::Evidence);
            }
            // Only the latest legacy digest-only row may use the caller's
            // separately retained exact trace. Earlier missing proof is not
            // silently replaced by the latest trace.
            let supplied = if index + 1 == rows.len() {
                prior.take()
            } else {
                None
            };
            let observed = self.resolve_checkpoint(attempt_id, row, supplied)?;
            let previous_gate = verified
                .last()
                .and_then(|previous| previous.approval_gate.as_ref());
            match (previous_gate, observed.approved_proof.as_ref()) {
                (Some(gate), Some(proof)) => {
                    if proof.gate_scope != gate.trace_scope
                        || proof.tool_id != gate.tool_id
                        || proof.input_hash != gate.input_hash
                    {
                        return Err(ScenarioJournalError::Evidence);
                    }
                }
                (None, Some(_)) => return Err(ScenarioJournalError::Evidence),
                (Some(_), None) => {
                    if observed.observation == TurnObservation::Completed
                        || observed.trace_value.events.iter().any(|e| {
                            e.kind == TraceEventKind::ToolCall
                                && e.outcome == TraceEventOutcome::Succeeded
                        })
                    {
                        return Err(ScenarioJournalError::Evidence);
                    }
                }
                (None, None) => {}
            }
            expected = observed.next.clone();
            verified.push(observed);
        }
        Ok(verified)
    }

    fn load_chain(
        &self,
        database: &LocalDatabase,
        attempt_id: &str,
    ) -> Result<Vec<ScenarioTurnCheckpoint>, ScenarioJournalError> {
        let snapshot_hash = digest(&self.snapshot)?;
        Ok(scenario_turn_history(
            database.connection(),
            &self.snapshot.run_id,
            attempt_id,
            &snapshot_hash,
        )?)
    }

    /// Evaluates a fully committed terminal scenario through the existing
    /// deterministic trace evaluator (no second evaluation engine). Ordered
    /// per-turn events are reindexed and their IDs namespaced by position.
    /// No evidence or events are synthesized; incomplete terminal traces
    /// remain unaccepted regardless of the scripted outcome.
    pub fn evaluate_committed_scenario(
        &self,
        database: &LocalDatabase,
        attempt_id: &str,
        contract: &TraceEvaluationContract,
    ) -> Result<CommittedScenarioEvaluation, ScenarioJournalError> {
        self.evaluation_with_trace(database, attempt_id, contract)
            .map(|(evaluation, _)| evaluation)
    }

    fn evaluation_with_trace(
        &self,
        database: &LocalDatabase,
        attempt_id: &str,
        contract: &TraceEvaluationContract,
    ) -> Result<(CommittedScenarioEvaluation, ExecutionTrace), ScenarioJournalError> {
        if contract
            .canonical_hash()
            .map_err(|_| ScenarioJournalError::Evidence)?
            != self.snapshot.trace_contract_hash
        {
            return Err(ScenarioJournalError::Evidence);
        }
        let rows = self.load_chain(database, attempt_id)?;
        let verified = self.verify_chain(attempt_id, &rows, None)?;
        let terminal = verified.last().ok_or(ScenarioJournalError::Evidence)?;
        let scenario_outcome = match &terminal.target {
            TransitionTarget::Finish { outcome } => *outcome,
            TransitionTarget::Next { .. } => return Err(ScenarioJournalError::Evidence),
        };
        let committed_turns = verified.len() as u32;
        let terminal_state = terminal.trace_value.terminal_state;
        let mut events = Vec::new();
        for (index, turn) in verified.into_iter().enumerate() {
            let position = (index + 1) as u32;
            if events.len() + turn.trace_value.events.len() > MAX_TRACE_EVENTS {
                return Err(SimulationError::Limit("scenario_aggregate_events").into());
            }
            for mut event in turn.trace_value.events {
                event.sequence = events.len() as u64 + 1;
                event.event_id =
                    digest(&("scenario-aggregate-event-v1", position, &event.event_id))?;
                event.retry_of = event
                    .retry_of
                    .as_ref()
                    .map(|original| digest(&("scenario-aggregate-event-v1", position, original)))
                    .transpose()?;
                events.push(event);
            }
        }
        let trace = ExecutionTrace {
            schema_version: TRACE_SCHEMA_VERSION,
            run_id: self.snapshot.run_id.clone(),
            attempt_id: attempt_id.into(),
            terminal_state,
            events,
        };
        let aggregate_hash = trace
            .canonical_hash()
            .map_err(|_| ScenarioJournalError::Evidence)?;
        let trace_report = if terminal_state == TraceTerminalState::Completed {
            Some(evaluate_trace(&trace, contract).map_err(|_| ScenarioJournalError::Evidence)?)
        } else {
            None
        };
        let accepted = scenario_outcome == ScenarioOutcome::Satisfied
            && trace_report
                .as_ref()
                .is_some_and(|report| report.outcome == TraceEvaluationOutcome::Passed);
        let report_hash = digest(&(
            "scenario-evaluation-v1",
            &self.snapshot,
            attempt_id,
            scenario_outcome,
            committed_turns,
            &aggregate_hash,
            &trace_report,
            accepted,
        ))?;
        Ok((
            CommittedScenarioEvaluation {
                scenario_outcome,
                committed_turns,
                trace_report,
                accepted,
                report_hash,
            },
            trace,
        ))
    }

    /// Reconstructs and validates the latest retained committed evidence.
    /// Legacy digest-only rows and pending rows cannot be recovered this way.
    pub fn recover_committed_turn(
        &self,
        database: &LocalDatabase,
        attempt_id: &str,
    ) -> Result<TransitionTarget, ScenarioJournalError> {
        let rows = self.load_chain(database, attempt_id)?;
        Ok(self
            .verify_chain(attempt_id, &rows, None)?
            .pop()
            .ok_or(ScenarioJournalError::Evidence)?
            .target)
    }

    /// Verifies the latest committed transition against the actual retained
    /// evidence. A hash alone is insufficient; pending checkpoints fail closed.
    pub fn verify_committed_turn(
        &self,
        database: &LocalDatabase,
        attempt_id: &str,
        prior: PriorScenarioEvidence<'_>,
    ) -> Result<TransitionTarget, ScenarioJournalError> {
        let rows = self.load_chain(database, attempt_id)?;
        Ok(self
            .verify_chain(attempt_id, &rows, Some(prior))?
            .pop()
            .ok_or(ScenarioJournalError::Evidence)?
            .target)
    }

    // Reconstruct from verified evidence, including the trusted input envelope
    // on every link. Never choose an edge from the script's expected verdict.
    pub(super) fn verified_prefix(
        &self,
        db: &LocalDatabase,
        key: &str,
        owner: &str,
        pack: &super::pack::ExternalScenarioPack,
    ) -> Result<Vec<(String, TransitionTarget)>, ScenarioJournalError> {
        let rows = self.load_chain(db, key)?;
        let verified = self.verify_chain(key, &rows, None)?;
        let snapshot = digest(&self.snapshot)?;
        let mut node = Some(self.first_turn().to_owned());
        let mut prior: Option<String> = None;
        let mut prefix = Vec::new();
        for (row, proof) in rows.iter().zip(verified) {
            let id = node.take().ok_or(ScenarioJournalError::Evidence)?;
            let message = self
                .actor_message(&id)
                .ok_or(ScenarioJournalError::Evidence)?;
            if row.input_hash
                != digest(&(
                    "scenario-turn-input-v1",
                    &snapshot,
                    key,
                    row.position,
                    &row.turn_hash,
                    message,
                    owner,
                    &prior,
                ))?
            {
                return Err(ScenarioJournalError::Evidence);
            }
            if proof.observation == TurnObservation::Cancelled {
                return Err(ScenarioJournalError::Cancelled);
            }
            verify_script_history(
                pack,
                &id,
                &proof,
                &db.scenario_call_hashes(&self.snapshot.run_id, key, row.position)?,
            )?;
            prior = row.transition_hash.clone();
            if let TransitionTarget::Next { turn_id } = &proof.target {
                node = Some(turn_id.clone());
            }
            prefix.push((id, proof.target));
        }
        Ok(prefix)
    }

    /// Reserves only the initial node or the verified committed successor.
    /// The owner supplies a digest of its trusted input envelope (context and
    /// mode). Frozen actor text, position and predecessor are also bound.
    /// No model call or tool permission is granted by this method.
    pub fn claim_next_turn<'a>(
        &'a self,
        database: &'a LocalDatabase,
        attempt_id: &str,
        owner_input_hash: &str,
        prior: Option<PriorScenarioEvidence<'_>>,
    ) -> Result<ClaimedScenarioTurn<'a>, ScenarioJournalError> {
        self.reserve_turn(database, attempt_id, owner_input_hash, prior, None)
    }

    pub(super) fn reserve_turn<'a>(
        &'a self,
        database: &'a LocalDatabase,
        attempt_id: &str,
        owner_input_hash: &str,
        prior: Option<PriorScenarioEvidence<'_>>,
        expected: Option<(u32, &str)>,
    ) -> Result<ClaimedScenarioTurn<'a>, ScenarioJournalError> {
        validate_id(attempt_id)?;
        if !valid_digest(owner_input_hash) {
            return Err(SimulationError::InvalidRequest("turn_input_digest").into());
        }
        let snapshot_hash = digest(&self.snapshot)?;
        let history = self.load_chain(database, attempt_id)?;
        let (position, turn_id, predecessor, approval_gate) = match history.last() {
            None if prior.is_none() => (1, self.first_turn().to_owned(), None, None),
            None => return Err(ScenarioJournalError::Evidence),
            Some(row) if row.transition_hash.is_none() => {
                return Err(ScenarioJournalError::Pending)
            }
            Some(row) => {
                let observed = self
                    .verify_chain(attempt_id, &history, prior)?
                    .pop()
                    .ok_or(ScenarioJournalError::Evidence)?;
                match observed.target {
                    TransitionTarget::Next { turn_id } => (
                        row.position + 1,
                        turn_id,
                        row.transition_hash.clone(),
                        observed.approval_gate,
                    ),
                    TransitionTarget::Finish { .. } => return Err(ScenarioJournalError::Terminal),
                }
            }
        };
        if expected.is_some_and(|(p, id)| p != position || id != turn_id) {
            return Err(ScenarioJournalError::NotReserved);
        }
        if position > self.bounds().max_turns {
            return Err(SimulationError::Limit("scenario_turns").into());
        }
        let turn_hash = digest(&turn_id)?;
        let message = self
            .actor_message(&turn_id)
            .ok_or(SimulationError::InvalidRequest("actor_turn"))?;
        let input_hash = digest(&(
            "scenario-turn-input-v1",
            &snapshot_hash,
            attempt_id,
            position,
            &turn_hash,
            message,
            owner_input_hash,
            &predecessor,
        ))?;
        let key = ScenarioTurnKey {
            run_id: &self.snapshot.run_id,
            attempt_id,
            position,
            snapshot_hash: &snapshot_hash,
            turn_hash: &turn_hash,
            input_hash: &input_hash,
        };
        let trace_scope = turn_scope(key)?;
        let deadline = std::time::Instant::now()
            .checked_add(std::time::Duration::from_millis(
                self.bounds().timeout_ms_per_turn,
            ))
            .ok_or(SimulationError::Limit("scenario_turn_timeout"))?;
        if !begin_scenario_turn(database.connection(), key)? {
            return Err(ScenarioJournalError::NotReserved);
        }
        Ok(ClaimedScenarioTurn {
            scenario: self,
            database,
            attempt_id: attempt_id.into(),
            position,
            turn_id,
            turn_hash,
            snapshot_hash,
            input_hash,
            trace_scope,
            deadline,
            successful_calls: Vec::new(),
            fixture_attempts: 0,
            reserved_count: None,
            approval_gate,
            approved_proof: None,
            approval_decided: false,
        })
    }
}

/// Capture for one isolated synthetic adapter. Consuming operations leave
/// the reservation pending on ambiguous failures. No provider is invoked.
pub struct ScenarioCapture<'a> {
    claim: ClaimedScenarioTurn<'a>,
    model: String,
    responses: usize,
    remaining: u32,
    outstanding: usize,
    events: Vec<ExecutionTraceEvent>,
}

impl<'a> ClaimedScenarioTurn<'a> {
    pub(super) fn snapshot_for_adapter(&self) -> &super::ScenarioRunSnapshot {
        self.scenario.snapshot()
    }

    /// Bind the trusted owner's frozen selection before any synthetic dispatch.
    /// The caller must route only this claim's Core events to the capture.
    pub fn start_capture(
        self,
        model: &str,
        selection_hash: &str,
    ) -> Result<ScenarioCapture<'a>, ScenarioJournalError> {
        self.check_active()?;
        if selection_hash != self.scenario.snapshot.model_hash
            || model.trim().is_empty()
            || model.len() > 256
            || self.fixture_attempts != 0
        {
            return Err(ScenarioJournalError::Evidence);
        }
        Ok(ScenarioCapture {
            remaining: self.scenario.bounds().max_output_tokens_per_turn,
            claim: self,
            model: model.to_owned(),
            responses: 0,
            outstanding: 0,
            events: Vec::new(),
        })
    }
}

impl ScenarioCapture<'_> {
    pub(super) fn reserve_call(
        &mut self,
        hash: &str,
        runtime: &ToolSimulationRuntime,
    ) -> Result<(), ScenarioJournalError> {
        let c = &self.claim;
        c.check_active()?;
        if self.outstanding == 0 || c.fixture_attempts >= c.scenario.bounds().max_steps_per_turn {
            return Err(SimulationError::Limit("scenario_calls").into());
        }
        let key = ScenarioTurnKey {
            run_id: &c.scenario.snapshot.run_id,
            attempt_id: &c.attempt_id,
            position: c.position,
            snapshot_hash: &c.snapshot_hash,
            turn_hash: &c.turn_hash,
            input_hash: &c.input_hash,
        };
        if !c
            .database
            .reserve_scenario_call(key, c.fixture_attempts + 1, hash)?
        {
            return Err(ScenarioJournalError::NotReserved);
        }
        self.claim.reserved_count = Some(runtime.completed_count());
        Ok(())
    }

    /// Maximum permitted output for the next synthetic response.
    pub fn output_limit(&self) -> Result<u32, ScenarioJournalError> {
        self.claim.check_active()?;
        if self.outstanding != 0
            || self.responses >= self.claim.scenario.bounds().max_steps_per_turn as usize
            || self.remaining == 0
        {
            return Err(SimulationError::Limit("scenario_response_budget").into());
        }
        Ok(self.remaining)
    }

    /// Accept an ordered response from the trusted, turn-scoped Core event sink.
    /// Usage is mandatory. The journal stores only a deterministic receipt.
    pub fn response(mut self, event: &crate::CoreEvent) -> Result<Self, ScenarioJournalError> {
        let limit = self.output_limit()?;
        let crate::CoreEvent::ModelTrace {
            task_id,
            phase,
            iteration,
            model,
            output_tokens: Some(tokens),
            tool_call_count,
            content_sha256,
            ..
        } = event
        else {
            return Err(ScenarioJournalError::Evidence);
        };
        let calls_left =
            self.claim.scenario.bounds().max_steps_per_turn - self.claim.fixture_attempts;
        if task_id != self.claim.trace_scope()
            || phase != "response"
            || *iteration != self.responses
            || model != &self.model
            || *tokens > u64::from(limit)
            || *tool_call_count > calls_left as usize
            || content_sha256
                .as_deref()
                .is_some_and(|hash| !valid_digest(hash))
        {
            return Err(ScenarioJournalError::Evidence);
        }
        let receipt = response_receipt(
            task_id,
            *iteration,
            *tokens,
            *tool_call_count,
            content_sha256.as_deref(),
        )?;
        self.remaining -= *tokens as u32;
        self.responses += 1;
        self.outstanding = *tool_call_count;
        let mut event = self.event(TraceEventKind::EvidenceAttached)?;
        event.evidence_refs.push(receipt);
        self.events.push(event);
        Ok(self)
    }

    fn event(&self, kind: TraceEventKind) -> Result<ExecutionTraceEvent, ScenarioJournalError> {
        if self.events.len() >= MAX_TRACE_EVENTS {
            return Err(SimulationError::Limit("scenario_capture_events").into());
        }
        Ok(capture_event(self.events.len() as u64 + 1, kind))
    }

    /// Resolve a declared tool call through the exact frozen interceptor only.
    pub fn fixture(
        mut self,
        runtime: &mut ToolSimulationRuntime,
        request: SimulationRequest,
        contract: Option<&ResponseContract>,
    ) -> Result<(Self, SimulationResult), ScenarioJournalError> {
        if self.outstanding == 0 {
            return Err(ScenarioJournalError::Evidence);
        }
        let mut event = self.event(TraceEventKind::ToolCall)?;
        let result = self.claim.simulate_fixture(runtime, request, contract)?;
        let (tool, input) = self
            .claim
            .successful_calls
            .last()
            .ok_or(ScenarioJournalError::Evidence)?;
        event.tool_id = Some(tool.clone());
        event.args_digest = Some(input.clone());
        self.events.push(event);
        self.outstanding -= 1;
        Ok((self, result))
    }

    /// Record the owner's requirement for explicit approval without dispatching
    /// the request. This does not grant a policy capability.
    pub fn request_approval(
        mut self,
        request: &SimulationRequest,
    ) -> Result<TransitionTarget, ScenarioJournalError> {
        if self.claim.approval_gate.is_some() {
            return Err(ScenarioJournalError::Evidence);
        }
        let mut event = self.checked_call(request)?;
        self.claim.begin_fixture_attempt()?;
        if !self
            .claim
            .scenario
            .environment
            .fixtures
            .iter()
            .any(|fixture| {
                event.tool_id.as_ref() == Some(&fixture.tool_id)
                    && event.args_digest.as_ref() == Some(&fixture.input_hash)
            })
        {
            return Err(SimulationError::FixtureMissing.into());
        }
        event.outcome = TraceEventOutcome::Denied;
        self.events.push(event);
        self.commit_trace(
            TurnObservation::ApprovalRequired,
            TraceTerminalState::Partial,
        )
    }

    fn checked_call(
        &self,
        request: &SimulationRequest,
    ) -> Result<ExecutionTraceEvent, ScenarioJournalError> {
        let snapshot = &self.claim.scenario.snapshot;
        if self.outstanding != 1
            || request.run_id != snapshot.run_id
            || request.policy_hash != snapshot.policy_hash
            || !matches!(
                request.mode,
                ToolSimulationMode::Fixture | ToolSimulationMode::DryRun
            )
        {
            return Err(ScenarioJournalError::Evidence);
        }
        super::super::validate_request(request)?;
        let mut event = self.event(TraceEventKind::ToolCall)?;
        event.tool_id = Some(request.tool_id.clone());
        event.args_digest = Some(super::super::value_hash(&request.input)?);
        Ok(event)
    }

    /// Resolve the previous committed gate. Denial uses the existing failure
    /// edge and cannot dispatch a tool or manufacture an approval receipt.
    pub fn resolve_approval(
        mut self,
        runtime: &mut ToolSimulationRuntime,
        request: SimulationRequest,
        contract: Option<&ResponseContract>,
        decision: SyntheticApprovalDecision,
    ) -> Result<TransitionTarget, ScenarioJournalError> {
        let mut call = self.checked_call(&request)?;
        let gate = self
            .claim
            .approval_gate
            .as_ref()
            .ok_or(ScenarioJournalError::Evidence)?;
        if call.tool_id.as_ref() != Some(&gate.tool_id)
            || call.args_digest.as_ref() != Some(&gate.input_hash)
        {
            return Err(ScenarioJournalError::Evidence);
        }
        if decision == SyntheticApprovalDecision::Deny {
            let target = self.claim.scenario.transition(
                &self.claim.turn_id,
                TurnObservation::ToolFailed,
                self.claim.position,
            )?;
            if !matches!(
                target,
                TransitionTarget::Finish {
                    outcome: ScenarioOutcome::Failed | ScenarioOutcome::Inconclusive
                }
            ) {
                return Err(ScenarioJournalError::Evidence);
            }
            self.claim.begin_fixture_attempt()?;
            call.outcome = TraceEventOutcome::Denied;
            self.events.push(call);
            return self.commit_trace(TurnObservation::ToolFailed, TraceTerminalState::Failed);
        }
        let (_, id) = self
            .claim
            .simulate_approved_fixture(runtime, request, contract, decision)?;
        let mut granted = self.event(TraceEventKind::ApprovalGranted)?;
        granted.approval_id = Some(id);
        self.events.push(granted);
        let mut success = self.event(TraceEventKind::ToolCall)?;
        success.tool_id = call.tool_id;
        success.args_digest = call.args_digest;
        self.events.push(success);
        self.commit_trace(TurnObservation::Completed, TraceTerminalState::Completed)
    }

    /// Execute a final synthetic tool step. Only known fixture misses or
    /// response-contract failures may follow a scripted failure edge.
    pub fn final_fixture(
        mut self,
        runtime: &mut ToolSimulationRuntime,
        request: SimulationRequest,
        contract: Option<&ResponseContract>,
    ) -> Result<TransitionTarget, ScenarioJournalError> {
        let mut call = self.checked_call(&request)?;
        let observation = match self.claim.simulate_fixture(runtime, request, contract) {
            Ok(_) => TurnObservation::Completed,
            Err(ScenarioJournalError::Contract(SimulationError::FixtureMissing)) => {
                TurnObservation::FixtureUnavailable
            }
            Err(error @ ScenarioJournalError::Contract(SimulationError::StructuredResponse(_))) => {
                if self
                    .claim
                    .scenario
                    .transition(
                        &self.claim.turn_id,
                        TurnObservation::ToolFailed,
                        self.claim.position,
                    )
                    .is_err()
                {
                    return Err(error);
                }
                TurnObservation::ToolFailed
            }
            Err(error) => return Err(error),
        };
        let state = if observation == TurnObservation::Completed {
            TraceTerminalState::Completed
        } else {
            call.outcome = TraceEventOutcome::Failed;
            TraceTerminalState::Failed
        };
        self.events.push(call);
        self.commit_trace(observation, state)
    }

    /// Cancel even before the first response or while a call is outstanding.
    pub fn cancel(mut self) -> Result<TransitionTarget, ScenarioJournalError> {
        let mut event = self.event(TraceEventKind::EvidenceAttached)?;
        event.evidence_refs.push("synthetic-cancelled".into());
        self.events.push(event);
        self.commit_trace(TurnObservation::Cancelled, TraceTerminalState::Interrupted)
    }

    /// Commit only the trace built by this capture. Gate and failure paths
    /// require separate evidence and cannot be synthesized from a response.
    pub fn finish(
        self,
        observation: TurnObservation,
    ) -> Result<TransitionTarget, ScenarioJournalError> {
        if observation == TurnObservation::Cancelled {
            return self.cancel();
        }
        if self.responses == 0 || self.outstanding != 0 || self.claim.approval_gate.is_some() {
            return Err(ScenarioJournalError::Evidence);
        }
        let terminal_state = match observation {
            TurnObservation::Completed => TraceTerminalState::Completed,
            TurnObservation::ClarificationRequested => TraceTerminalState::Partial,
            _ => return Err(ScenarioJournalError::Evidence),
        };
        self.commit_trace(observation, terminal_state)
    }

    fn commit_trace(
        self,
        observation: TurnObservation,
        terminal_state: TraceTerminalState,
    ) -> Result<TransitionTarget, ScenarioJournalError> {
        let trace = ExecutionTrace {
            schema_version: TRACE_SCHEMA_VERSION,
            run_id: self.claim.scenario.snapshot.run_id.clone(),
            attempt_id: self.claim.trace_scope.clone(),
            terminal_state,
            events: self.events,
        };
        self.claim.commit(observation, &trace)
    }
}

impl ClaimedScenarioTurn<'_> {
    #[cfg(test)]
    pub(super) fn expire_for_test(&mut self) {
        self.deadline = std::time::Instant::now();
    }

    /// Exact graph node reserved for this turn.
    pub fn turn_id(&self) -> &str {
        &self.turn_id
    }

    /// Scope to use as the redacted trace's attempt_id, distinct for every
    /// position and input even when a graph node repeats.
    pub fn trace_scope(&self) -> &str {
        &self.trace_scope
    }

    /// Intercepts a bounded synthetic fixture call using the existing owner.
    /// The caller must supply its real capability decision; the claim never
    /// makes that decision or enables Real/Emulated execution. Scope the cache
    /// key to this exact reserved turn, avoiding reuse after a graph-node repeat.
    pub fn simulate_fixture(
        &mut self,
        runtime: &mut ToolSimulationRuntime,
        request: SimulationRequest,
        contract: Option<&ResponseContract>,
    ) -> Result<SimulationResult, ScenarioJournalError> {
        self.begin_fixture_attempt()?;
        if self.approval_gate.is_some() {
            return Err(SimulationError::InvalidRequest("synthetic_approval_required").into());
        }
        self.simulate_fixture_inner(runtime, request, contract)
    }

    /// The owner may explicitly approve one exact denied request from the
    /// preceding committed gate. Existing policy capability must already be
    /// granted; this API cannot authorize a production action. Returns a
    /// synthetic approval identifier for a subsequent scoped trace event,
    /// only after the known frozen fixture actually resolves.
    pub fn simulate_approved_fixture(
        &mut self,
        runtime: &mut ToolSimulationRuntime,
        request: SimulationRequest,
        contract: Option<&ResponseContract>,
        decision: SyntheticApprovalDecision,
    ) -> Result<(SimulationResult, String), ScenarioJournalError> {
        self.begin_fixture_attempt()?;
        let gate = self
            .approval_gate
            .clone()
            .ok_or(SimulationError::InvalidRequest("synthetic_approval_gate"))?;
        if self.approval_decided {
            return Err(SimulationError::InvalidRequest("synthetic_approval_decided").into());
        }
        if decision == SyntheticApprovalDecision::Deny {
            self.approval_decided = true;
            return Err(SimulationError::InvalidRequest("synthetic_approval_denied").into());
        }
        if !request.capability_granted
            || !matches!(
                request.mode,
                ToolSimulationMode::Fixture | ToolSimulationMode::DryRun
            )
        {
            return Err(SimulationError::InvalidRequest("synthetic_approval_denied").into());
        }
        super::super::validate_request(&request)?;
        let input_hash = super::super::value_hash(&request.input)?;
        if request.tool_id != gate.tool_id || input_hash != gate.input_hash {
            return Err(SimulationError::InvalidRequest("synthetic_approval_scope").into());
        }
        let fixture = self
            .scenario
            .environment
            .fixtures
            .iter()
            .find(|fixture| fixture.tool_id == gate.tool_id && fixture.input_hash == input_hash)
            .ok_or(SimulationError::FixtureMissing)?
            .clone();
        let request_hash = digest(&request)?;
        self.approval_decided = true;
        let result = self.simulate_fixture_inner(runtime, request, contract)?;
        let proof = SyntheticApprovalProof {
            turn_scope: self.trace_scope.clone(),
            gate_scope: gate.trace_scope,
            policy_hash: self.scenario.snapshot.policy_hash.clone(),
            tool_id: fixture.tool_id,
            input_hash,
            fixture_hash: fixture.fixture_hash,
            request_hash: digest(&(request_hash, &result.contract_hash))?,
            output_hash: result
                .output_hash
                .clone()
                .ok_or(ScenarioJournalError::Evidence)?,
        };
        let approval_id = proof.approval_id()?;
        self.approved_proof = Some(proof);
        Ok((result, approval_id))
    }

    fn check_active(&self) -> Result<(), ScenarioJournalError> {
        check_deadline(self.deadline, std::time::Instant::now())?;
        // Recheck the existing run and durable claim before each synthetic
        // invocation. The eventual turn owner still handles cancellation races.
        let running = get_run(self.database.connection(), &self.scenario.snapshot.run_id)?
            .is_some_and(|run| run.2 == "running");
        let pending = latest_scenario_turn(
            self.database.connection(),
            &self.scenario.snapshot.run_id,
            &self.attempt_id,
            &self.snapshot_hash,
        )?
        .is_some_and(|row| {
            row.position == self.position
                && row.turn_hash == self.turn_hash
                && row.input_hash == self.input_hash
                && row.transition_hash.is_none()
        });
        if !running || !pending {
            return Err(ScenarioJournalError::NotReserved);
        }
        check_deadline(self.deadline, std::time::Instant::now())
    }

    fn begin_fixture_attempt(&mut self) -> Result<(), ScenarioJournalError> {
        self.check_active()?;
        if self.fixture_attempts >= self.scenario.bounds().max_steps_per_turn {
            return Err(SimulationError::Limit("scenario_fixture_attempts").into());
        }
        // Rejecting invalid or denied requests also consumes an attempt.
        self.fixture_attempts += 1;
        Ok(())
    }

    fn simulate_fixture_inner(
        &mut self,
        runtime: &mut ToolSimulationRuntime,
        mut request: SimulationRequest,
        contract: Option<&ResponseContract>,
    ) -> Result<SimulationResult, ScenarioJournalError> {
        validate_id(&request.idempotency_key)?;
        request.idempotency_key = digest(&(
            "scenario-fixture-request-v1",
            &self.trace_scope,
            &request.idempotency_key,
        ))?;
        check_deadline(self.deadline, std::time::Instant::now())?;
        let resolution = self.scenario.resolve_fixture(runtime, request, contract);
        // Only a freshly reserved adapter call must be new. Direct idempotent
        // callers of simulate_fixture may still retrieve a cached result.
        if let Some(before) = self.reserved_count.take() {
            let mut expected = before;
            if resolution.is_ok() {
                expected = expected
                    .checked_add(1)
                    .ok_or(ScenarioJournalError::Evidence)?;
            }
            let after = runtime.completed_count();
            #[cfg(test)]
            let after =
                if resolution.is_ok() && FORCE_COUNT_MISMATCH.with(|flag| flag.replace(false)) {
                    before
                } else {
                    after
                };
            if after != expected {
                return Err(ScenarioJournalError::Evidence);
            }
        }
        let (result, input_hash) = resolution?;
        if result.state == super::super::SimulationState::FixtureResolved {
            self.successful_calls
                .push((result.tool_id.clone(), input_hash));
        }
        check_deadline(self.deadline, std::time::Instant::now())?;
        Ok(result)
    }

    /// Commits the trusted observation and validated scoped trace once.
    /// Consuming the claim prevents a second in-process dispatch/commit.
    /// A scripted terminal target is not an independent evaluator verdict.
    pub fn commit(
        self,
        observation: TurnObservation,
        trace: &ExecutionTrace,
    ) -> Result<TransitionTarget, ScenarioJournalError> {
        if trace.events.len() > MAX_TRACE_EVENTS {
            return Err(ScenarioJournalError::Evidence);
        }
        // Match ordered invocations, including repeated calls. A fixture being
        // registered does not establish that this claim actually resolved it.
        let reported = trace
            .events
            .iter()
            .filter(|event| {
                event.kind == TraceEventKind::ToolCall
                    && event.outcome == TraceEventOutcome::Succeeded
            })
            .map(|event| (event.tool_id.as_deref(), event.args_digest.as_deref()));
        let observed = self
            .successful_calls
            .iter()
            .map(|(tool, input)| (Some(tool.as_str()), Some(input.as_str())));
        if !reported.eq(observed) {
            return Err(ScenarioJournalError::Evidence);
        }
        if self.approval_gate.is_some()
            && self.approved_proof.is_none()
            && (observation == TurnObservation::Completed
                || trace.events.iter().any(|event| {
                    event.kind == TraceEventKind::ToolCall
                        && event.outcome == TraceEventOutcome::Succeeded
                }))
        {
            return Err(ScenarioJournalError::Evidence);
        }
        let key = ScenarioTurnKey {
            run_id: &self.scenario.snapshot.run_id,
            attempt_id: &self.attempt_id,
            position: self.position,
            snapshot_hash: &self.snapshot_hash,
            turn_hash: &self.turn_hash,
            input_hash: &self.input_hash,
        };
        let evidence = checked_evidence(
            self.scenario,
            key,
            &self.turn_id,
            observation,
            trace,
            self.approved_proof.as_ref(),
        )?;
        // Keep expired claims pending. Only explicit cancellation may close one.
        if observation != TurnObservation::Cancelled {
            check_deadline(self.deadline, std::time::Instant::now())?;
        }
        let result = commit_scenario_turn_with_evidence(
            self.database.connection(),
            key,
            ScenarioTurnEvidence {
                transition_hash: &evidence.transition,
                trace_hash: &evidence.trace,
                next_turn_hash: evidence.next.as_deref(),
            },
            &evidence.retained_json,
        )?;
        if result != ScenarioTurnCommit::Committed {
            return Err(ScenarioJournalError::NotReserved);
        }
        Ok(evidence.target)
    }
}

fn check_deadline(
    deadline: std::time::Instant,
    now: std::time::Instant,
) -> Result<(), ScenarioJournalError> {
    if now >= deadline {
        return Err(SimulationError::Limit("scenario_turn_timeout").into());
    }
    Ok(())
}

#[test]
fn scenario_deadline_excludes_the_boundary_without_sleeping() {
    let start = std::time::Instant::now();
    let deadline = start + std::time::Duration::from_millis(1);
    assert!(check_deadline(deadline, start).is_ok());
    assert!(check_deadline(deadline, deadline).is_err());
    assert!(check_deadline(deadline, deadline + std::time::Duration::from_nanos(1)).is_err());
}

#[cfg(test)]
thread_local! {
 pub(super) static FORCE_COUNT_MISMATCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn response_receipt(
    scope: &str,
    iteration: usize,
    tokens: u64,
    calls: usize,
    hash: Option<&str>,
) -> Result<String, SimulationError> {
    digest(&(
        "scenario-response-v1",
        scope,
        iteration,
        tokens,
        calls,
        hash,
    ))
}

fn capture_event(sequence: u64, kind: TraceEventKind) -> ExecutionTraceEvent {
    ExecutionTraceEvent {
        sequence,
        event_id: format!("capture-{sequence}"),
        kind,
        tool_id: None,
        args_digest: None,
        approval_id: None,
        effect_id: None,
        evidence_refs: Vec::new(),
        retry_of: None,
        outcome: TraceEventOutcome::Succeeded,
    }
}

fn verify_script_history(
    pack: &super::pack::ExternalScenarioPack,
    id: &str,
    proof: &EvidenceDigests,
    claims: &[String],
) -> Result<(), ScenarioJournalError> {
    use super::pack::ExternalTurnMode as Mode;
    use sha2::{Digest, Sha256};
    let steps = pack
        .model_script
        .get(id)
        .ok_or(ScenarioJournalError::Evidence)?;
    let mode = *pack
        .turn_modes
        .get(id)
        .ok_or(ScenarioJournalError::Evidence)?;
    let scope = &proof.trace_value.attempt_id;
    let mut expected = Vec::new();
    let mut hashes = Vec::new();
    for (iteration, step) in steps.iter().enumerate() {
        let mut response =
            capture_event(expected.len() as u64 + 1, TraceEventKind::EvidenceAttached);
        let hash = hex::encode(Sha256::digest(step.content.as_bytes()));
        response.evidence_refs.push(response_receipt(
            scope,
            iteration,
            u64::from(step.output_tokens),
            step.tool_calls.len(),
            Some(&hash),
        )?);
        expected.push(response);
        if step.tool_calls.is_empty()
            && super::runtime_adapter::terminal_observation(mode, &step.content)?
                != proof.observation
        {
            return Err(ScenarioJournalError::Evidence);
        }
        for (index, call) in step.tool_calls.iter().enumerate() {
            let input = super::runtime_adapter::checked_input(&call.arguments)?;
            let args = super::super::value_hash(&input)?;
            hashes.push(super::runtime_adapter::call_key(
                scope, iteration, index, &call.id, &call.name, &args,
            )?);
            if mode == Mode::ApproveFixture {
                let mut granted =
                    capture_event(expected.len() as u64 + 1, TraceEventKind::ApprovalGranted);
                granted.approval_id = Some(
                    proof
                        .approved_proof
                        .as_ref()
                        .ok_or(ScenarioJournalError::Evidence)?
                        .approval_id()?,
                );
                expected.push(granted);
            }
            let mut event = capture_event(expected.len() as u64 + 1, TraceEventKind::ToolCall);
            event.tool_id = Some(call.name.clone());
            event.args_digest = Some(args);
            if iteration + 1 == steps.len() && index + 1 == step.tool_calls.len() {
                event.outcome = match (mode, proof.observation) {
                    (Mode::ApprovalGate, TurnObservation::ApprovalRequired)
                    | (Mode::DenyFixture, TurnObservation::ToolFailed) => TraceEventOutcome::Denied,
                    (
                        Mode::Standard,
                        TurnObservation::ToolFailed | TurnObservation::FixtureUnavailable,
                    ) => TraceEventOutcome::Failed,
                    (Mode::Standard | Mode::ApproveFixture, TurnObservation::Completed) => {
                        TraceEventOutcome::Succeeded
                    }
                    _ => return Err(ScenarioJournalError::Evidence),
                };
            }
            expected.push(event);
        }
    }
    if expected != proof.trace_value.events || hashes != claims {
        return Err(ScenarioJournalError::Evidence);
    }
    Ok(())
}

#[test]
fn historical_receipts_require_exact_response_order_tool_and_input() {
    use super::pack::{build_approval_pack, TOOL};
    use super::runtime_adapter::call_key;
    use sha2::{Digest, Sha256};
    let pack = build_approval_pack(7).unwrap();
    let args = super::super::value_hash(&serde_json::json!({"value":404})).unwrap();
    let key = |name: &str, input: &str| call_key("scope", 0, 0, "tc-missing", name, input).unwrap();
    let claims = [key(TOOL, &args)];
    assert_ne!(claims[0], key("other", &args));
    assert_ne!(claims[0], key(TOOL, "other"));
    let mut response = capture_event(1, TraceEventKind::EvidenceAttached);
    response.evidence_refs.push(
        digest(&(
            "scenario-response-v1",
            "scope",
            0,
            4,
            1,
            Some(hex::encode(Sha256::digest(b""))),
        ))
        .unwrap(),
    );
    let mut call = capture_event(2, TraceEventKind::ToolCall);
    call.tool_id = Some(TOOL.into());
    call.args_digest = Some(args);
    call.outcome = TraceEventOutcome::Failed;
    let mut proof = EvidenceDigests {
        target: TransitionTarget::Next {
            turn_id: "gate".into(),
        },
        transition: String::new(),
        trace: String::new(),
        next: None,
        retained_json: String::new(),
        approval_gate: None,
        approved_proof: None,
        observation: TurnObservation::FixtureUnavailable,
        trace_value: ExecutionTrace {
            schema_version: TRACE_SCHEMA_VERSION,
            run_id: "run".into(),
            attempt_id: "scope".into(),
            terminal_state: TraceTerminalState::Failed,
            events: vec![response, call],
        },
    };
    let check = |proof: &EvidenceDigests| verify_script_history(&pack, "missing", proof, &claims);
    check(&proof).unwrap();
    proof.trace_value.events.swap(0, 1);
    assert!(check(&proof).is_err());
    proof.trace_value.events.swap(0, 1);
    let original = proof.trace_value.events.clone();
    for case in 0..4 {
        proof.trace_value.events = original.clone();
        match case {
            0 => proof.trace_value.events[0].evidence_refs[0] = "0".repeat(64),
            1 => proof.trace_value.events[1].args_digest = Some("1".repeat(64)),
            2 => proof.trace_value.events[1].tool_id = Some("other".into()),
            _ => proof.trace_value.events[1].outcome = TraceEventOutcome::Succeeded,
        }
        assert!(check(&proof).is_err());
    }
}
