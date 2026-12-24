//! Durable turn binding for the existing simulation owner.
//! No scheduler, model dispatch, live adapter or approval grant is provided.
//! Trace and observation inputs must originate from the trusted capture owner,
//! never from the scripted actor or model text.

use super::{digest, valid_digest, validate_id, FrozenScenario, TransitionTarget, TurnObservation};
use crate::tool_simulation_runtime::{
    ResponseContract, SimulationError, SimulationRequest, SimulationResult, ToolSimulationRuntime,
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
}

struct EvidenceDigests {
    target: TransitionTarget,
    transition: String,
    trace: String,
    next: Option<String>,
    retained_json: String,
}

const RETAINED_EVIDENCE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RetainedScenarioEvidence<T> {
    version: u32,
    turn_id: String,
    observation: TurnObservation,
    trace: T,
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
        version: RETAINED_EVIDENCE_VERSION,
        turn_id: turn_id.into(),
        observation,
        trace,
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
) -> Result<EvidenceDigests, ScenarioJournalError> {
    if trace.run_id != key.run_id
        || trace.attempt_id != turn_scope(key)?
        || digest(&turn_id)? != key.turn_hash
    {
        return Err(ScenarioJournalError::Evidence);
    }
    let retained_json = encode_retained_evidence(turn_id, observation, trace)?;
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

    // Until the separate synthetic approval contract is installed, any
    // approval/effect event is unsupported here. No real-adapter fallback.
    for event in &trace.events {
        if matches!(
            event.kind,
            TraceEventKind::ApprovalGranted | TraceEventKind::EffectCommitted
        ) {
            return Err(ScenarioJournalError::Evidence);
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
    let target = scenario.transition(turn_id, observation, key.position)?;
    let next = match &target {
        TransitionTarget::Next { turn_id } => Some(digest(turn_id)?),
        TransitionTarget::Finish { .. } => None,
    };
    let transition = digest(&(
        "scenario-turn-transition-v1",
        turn_scope(key)?,
        observation,
        &target,
        &trace_hash,
    ))?;
    Ok(EvidenceDigests {
        target,
        transition,
        trace: trace_hash,
        next,
        retained_json,
    })
}

impl FrozenScenario {
    fn verify_checkpoint(
        &self,
        attempt_id: &str,
        row: &ScenarioTurnCheckpoint,
        prior: PriorScenarioEvidence<'_>,
    ) -> Result<TransitionTarget, ScenarioJournalError> {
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
        let observed = checked_evidence(self, key, prior.turn_id, prior.observation, prior.trace)?;
        if row.transition_hash.as_deref() != Some(observed.transition.as_str())
            || row.trace_hash.as_deref() != Some(observed.trace.as_str())
            || row.next_turn_hash != observed.next
        {
            return Err(ScenarioJournalError::Evidence);
        }
        Ok(observed.target)
    }

    fn resolve_checkpoint(
        &self,
        attempt_id: &str,
        row: &ScenarioTurnCheckpoint,
        prior: Option<PriorScenarioEvidence<'_>>,
    ) -> Result<TransitionTarget, ScenarioJournalError> {
        if row.transition_hash.is_none() {
            return Err(ScenarioJournalError::Pending);
        }
        if let Some(raw) = &row.evidence_json {
            if raw.len() > MAX_SCENARIO_EVIDENCE_BYTES {
                return Err(ScenarioJournalError::Evidence);
            }
            let retained: RetainedScenarioEvidence<ExecutionTrace> =
                serde_json::from_str(raw).map_err(|_| ScenarioJournalError::Evidence)?;
            if retained.version != RETAINED_EVIDENCE_VERSION {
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
            )?;
            // If the caller has external proof, it must independently agree.
            // Never ignore corrupted retained evidence in favor of a new source.
            if let Some(prior) = prior {
                self.verify_checkpoint(attempt_id, row, prior)?;
            }
            return Ok(target);
        }
        // Older digest-only rows need actual separately retained proof, not a
        // manufactured transition or a fresh dispatch.
        self.verify_checkpoint(
            attempt_id,
            row,
            prior.ok_or(ScenarioJournalError::Evidence)?,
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
        self.resolve_checkpoint(attempt_id, &row, None)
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
        self.resolve_checkpoint(attempt_id, &row, Some(prior))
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
        let (position, turn_id, predecessor) = match latest {
            None if prior.is_none() => (1, self.first_turn().to_owned(), None),
            None => return Err(ScenarioJournalError::Evidence),
            Some(row) if row.transition_hash.is_none() => {
                return Err(ScenarioJournalError::Pending)
            }
            Some(row) => {
                let target = self.resolve_checkpoint(attempt_id, &row, prior)?;
                match target {
                    TransitionTarget::Next { turn_id } => {
                        (row.position + 1, turn_id, row.transition_hash)
                    }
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
        mut request: SimulationRequest,
        contract: Option<&ResponseContract>,
    ) -> Result<SimulationResult, ScenarioJournalError> {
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
        // Validate the original caller key before hashing it. Rejecting invalid
        // or denied requests still consumes the bounded attempt allowance.
        self.fixture_attempts += 1;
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
        let key = ScenarioTurnKey {
            run_id: &self.scenario.snapshot.run_id,
            attempt_id: &self.attempt_id,
            position: self.position,
            snapshot_hash: &self.snapshot_hash,
            turn_hash: &self.turn_hash,
            input_hash: &self.input_hash,
        };
        let evidence = checked_evidence(self.scenario, key, &self.turn_id, observation, trace)?;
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
