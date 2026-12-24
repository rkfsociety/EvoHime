//! Durable turn binding for the existing simulation owner.
//! No scheduler, model dispatch, live adapter or production approval grant is provided.
//! Trace and observation inputs must originate from the trusted capture owner,
//! never from the scripted actor or model text.

use super::{digest, valid_digest, validate_id, FrozenScenario, TransitionTarget, TurnObservation};
use crate::tool_simulation_runtime::{
    ResponseContract, SimulationError, SimulationRequest, SimulationResult, ToolSimulationMode,
    ToolSimulationRuntime,
};
use evohime_local_storage::{
    domains::evaluation::{
        begin_scenario_turn, commit_scenario_turn_with_evidence, get_run, latest_scenario_turn,
        ScenarioTurnCheckpoint, ScenarioTurnCommit, ScenarioTurnEvidence, ScenarioTurnKey,
        MAX_SCENARIO_EVIDENCE_BYTES,
    },
    LocalDatabase, StorageError,
};
use serde::{Deserialize, Serialize};
use std::io::{self, Write};

use evohime_service_contract::execution_trace_evaluation::{
    ExecutionTrace, TraceEventKind, TraceEventOutcome, TraceTerminalState,
};

/// Errors for the durable synthetic turn owner. No raw trace or actor text is logged.
#[derive(Debug, thiserror::Error)]
pub enum ScenarioJournalError {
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
    fixture_attempts: u32,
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
    })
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

    /// Reconstructs and validates the latest retained committed evidence.
    /// Legacy digest-only rows and pending rows cannot be recovered this way.
    pub fn recover_committed_turn(
        &self,
        database: &LocalDatabase,
        attempt_id: &str,
    ) -> Result<TransitionTarget, ScenarioJournalError> {
        let snapshot_hash = digest(&self.snapshot)?;
        let row = latest_scenario_turn(
            database.connection(),
            &self.snapshot.run_id,
            attempt_id,
            &snapshot_hash,
        )?
        .ok_or(ScenarioJournalError::Evidence)?;
        Ok(self.resolve_checkpoint(attempt_id, &row, None)?.target)
    }

    /// Verifies the latest committed transition against the actual retained
    /// evidence. A hash alone is insufficient; pending checkpoints fail closed.
    pub fn verify_committed_turn(
        &self,
        database: &LocalDatabase,
        attempt_id: &str,
        prior: PriorScenarioEvidence<'_>,
    ) -> Result<TransitionTarget, ScenarioJournalError> {
        let snapshot_hash = digest(&self.snapshot)?;
        let row = latest_scenario_turn(
            database.connection(),
            &self.snapshot.run_id,
            attempt_id,
            &snapshot_hash,
        )?
        .ok_or(ScenarioJournalError::Evidence)?;
        Ok(self
            .resolve_checkpoint(attempt_id, &row, Some(prior))?
            .target)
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
        validate_id(attempt_id)?;
        if !valid_digest(owner_input_hash) {
            return Err(SimulationError::InvalidRequest("turn_input_digest").into());
        }
        let snapshot_hash = digest(&self.snapshot)?;
        let latest = latest_scenario_turn(
            database.connection(),
            &self.snapshot.run_id,
            attempt_id,
            &snapshot_hash,
        )?;
        let (position, turn_id, predecessor, approval_gate) = match latest {
            None if prior.is_none() => (1, self.first_turn().to_owned(), None, None),
            None => return Err(ScenarioJournalError::Evidence),
            Some(row) if row.transition_hash.is_none() => {
                return Err(ScenarioJournalError::Pending)
            }
            Some(row) => {
                let observed = self.resolve_checkpoint(attempt_id, &row, prior)?;
                match observed.target {
                    TransitionTarget::Next { turn_id } => (
                        row.position + 1,
                        turn_id,
                        row.transition_hash,
                        observed.approval_gate,
                    ),
                    TransitionTarget::Finish { .. } => return Err(ScenarioJournalError::Terminal),
                }
            }
        };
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
            fixture_attempts: 0,
            approval_gate,
            approved_proof: None,
            approval_decided: false,
        })
    }
}

impl ClaimedScenarioTurn<'_> {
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

    fn begin_fixture_attempt(&mut self) -> Result<(), ScenarioJournalError> {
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
        Ok(self.scenario.simulate_fixture(runtime, request, contract)?)
    }

    /// Commits the trusted observation and validated scoped trace once.
    /// Consuming the claim prevents a second in-process dispatch/commit.
    /// A scripted terminal target is not an independent evaluator verdict.
    pub fn commit(
        self,
        observation: TurnObservation,
        trace: &ExecutionTrace,
    ) -> Result<TransitionTarget, ScenarioJournalError> {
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
