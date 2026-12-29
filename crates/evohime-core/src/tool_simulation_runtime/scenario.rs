//! Frozen, synthetic-only scenario metadata for the existing tool simulation
//! owner. Offline packs drive bounded Mock steps through ToolAgent.
//! Its journal module binds durable turns to authoritative observations.

use super::{
    valid_digest, validate_id, FixtureDefinition, SimulationError, ToolSimulationRuntime,
    MAX_FIXTURES,
};
use evohime_service_contract::execution_trace_evaluation::TraceEvaluationContract;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

/// Durable synthetic turn reservation and evidence binding.
pub mod journal;
/// Versioned offline acceptance packs for the evaluation CLI.
pub mod pack;
/// Mock-only bridge to the shared ToolAgent response and decision functions.
pub(crate) mod runtime_adapter;

/// Version of the scenario and snapshot contract.
pub const SCENARIO_VERSION: u32 = 1;
/// Maximum number of turns or distinct turn definitions in a scenario.
pub const MAX_SCENARIO_TURNS: u32 = 32;
/// Maximum bytes in one synthetic actor message.
pub const MAX_ACTOR_MESSAGE_BYTES: usize = 8 * 1024;
/// Maximum serialized bytes for the complete actor script.
pub const MAX_ACTOR_BYTES: usize = 64 * 1024;

/// Limits for a single scenario. These may only narrow the trusted owner's limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioBounds {
    /// Maximum number of turns including the initial turn.
    pub max_turns: u32,
    /// Maximum agent steps within each turn.
    pub max_steps_per_turn: u32,
    /// Maximum model output per turn if using an authorized synthetic adapter.
    pub max_output_tokens_per_turn: u32,
    /// Maximum duration of one turn.
    pub timeout_ms_per_turn: u64,
}

impl ScenarioBounds {
    fn valid(self) -> bool {
        (1..=MAX_SCENARIO_TURNS).contains(&self.max_turns)
            && (1..=128).contains(&self.max_steps_per_turn)
            && (1..=32_768).contains(&self.max_output_tokens_per_turn)
            && (1..=600_000).contains(&self.timeout_ms_per_turn)
    }

    fn within(self, owner: Self) -> bool {
        self.valid()
            && owner.valid()
            && self.max_turns <= owner.max_turns
            && self.max_steps_per_turn <= owner.max_steps_per_turn
            && self.max_output_tokens_per_turn <= owner.max_output_tokens_per_turn
            && self.timeout_ms_per_turn <= owner.timeout_ms_per_turn
    }
}

/// Typed observation furnished by the Core turn owner, never parsed from prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnObservation {
    /// Turn reached a task completion state.
    Completed,
    /// Turn requests clarification.
    ClarificationRequested,
    /// Turn stopped at an approval gate.
    ApprovalRequired,
    /// A synthetic tool failed.
    ToolFailed,
    /// The required fixture was missing.
    FixtureUnavailable,
    /// The user or runtime cancelled the turn.
    Cancelled,
    /// The authoritative observation is unknown.
    Unknown,
}

/// Synthetic scenario outcome; not a production task status or trace verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScenarioOutcome {
    /// Scripted condition reached; trace assertions remain independent.
    Satisfied,
    /// Scripted condition failed.
    Failed,
    /// Execution was interrupted or could not establish a result.
    Inconclusive,
}

/// Deterministic target selected by exactly one typed observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TransitionTarget {
    /// Continue with another existing turn definition.
    Next {
        /// Stable turn identifier.
        turn_id: String,
    },
    /// End the scenario, subject to independent trace evaluation.
    Finish {
        /// Scripted scenario outcome.
        outcome: ScenarioOutcome,
    },
}

/// Explicit edge in the scenario graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioTransition {
    /// Exact typed condition, without text-based fallback.
    pub observation: TurnObservation,
    /// Destination selected when the condition matches.
    pub target: TransitionTarget,
}

/// One turn definition in the scenario graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioTurn {
    /// Stable identifier referenced by the script and transitions.
    pub turn_id: String,
    /// Unique observation edges, at most one per observation variant.
    pub transitions: Vec<ScenarioTransition>,
}

/// Versioned scenario that binds the existing trace evaluator contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioDefinition {
    /// Scenario schema version.
    pub schema_version: u32,
    /// Stable synthetic scenario identifier.
    pub scenario_id: String,
    /// First turn identifier.
    pub first_turn: String,
    /// Bounded graph of turn definitions.
    pub turns: Vec<ScenarioTurn>,
    /// Requested maximum resources.
    pub bounds: ScenarioBounds,
    /// Existing evaluator digest using the evaluator's canonical format.
    pub trace_contract_hash: String,
}

/// Canned synthetic actor output for a specific turn. Text is data, not authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActorMessage {
    /// Turn identifier.
    pub turn_id: String,
    /// Synthetic user message (never interpreted as a permission grant).
    pub message: String,
}

/// Versioned scripted actor, deliberately without a tool or approval API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptedActor {
    /// Actor schema version.
    pub schema_version: u32,
    /// Stable actor identifier.
    pub actor_id: String,
    /// Exactly one message for each scenario turn.
    pub messages: Vec<ActorMessage>,
}

/// Content-addressed reference to an exact fixture owned by ToolSimulationRuntime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioFixtureRef {
    /// Canonical tool identifier.
    pub tool_id: String,
    /// SHA-256 of exact input.
    pub input_hash: String,
    /// SHA-256 of the entire registered fixture definition.
    pub fixture_hash: String,
}

impl ScenarioFixtureRef {
    /// Derives the reference from a fixture; freeze verifies registration separately.
    pub fn from_fixture(fixture: &FixtureDefinition) -> Result<Self, SimulationError> {
        Ok(Self {
            tool_id: fixture.tool_id.clone(),
            input_hash: fixture.input_hash.clone(),
            fixture_hash: digest(fixture)?,
        })
    }
}

/// Synthetic environment contains only fixture references, no endpoint or credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SyntheticEnvironment {
    /// Environment schema version.
    pub schema_version: u32,
    /// Stable synthetic environment identifier.
    pub environment_id: String,
    /// Exact references to the pre-registered synthetic fixtures.
    pub fixtures: Vec<ScenarioFixtureRef>,
}

/// Trusted owner binding. This is not deserialized from actor or scenario input.
pub struct ScenarioOwnerBinding<'a> {
    /// Exact simulation run identifier assigned by Core.
    pub run_id: &'a str,
    /// Frozen model selection digest supplied by Core.
    pub model_hash: &'a str,
    /// Frozen policy digest supplied by Core.
    pub policy_hash: &'a str,
    /// Allowed tool IDs from the existing policy owner.
    pub allowed_tools: &'a BTreeSet<String>,
    /// Maximum resource limits from the existing owner.
    pub bounds: ScenarioBounds,
    /// Deterministic seed; no random calls are made here.
    pub seed: u64,
}

/// Redacted frozen identity, suitable for a later committed-turn checkpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScenarioRunSnapshot {
    /// Snapshot schema version.
    pub schema_version: u32,
    /// Core-assigned run identifier.
    pub run_id: String,
    /// Scenario content digest.
    pub scenario_hash: String,
    /// Actor script digest.
    pub actor_hash: String,
    /// Synthetic environment digest.
    pub environment_hash: String,
    /// Existing trace evaluator contract digest.
    pub trace_contract_hash: String,
    /// Frozen model digest.
    pub model_hash: String,
    /// Frozen policy digest.
    pub policy_hash: String,
    /// Owner capability and resource envelope digest.
    pub authority_hash: String,
    /// Deterministic seed.
    pub seed: u64,
}

/// Frozen in-process scenario. No raw messages or environment are serialized
/// by the snapshot accessor; existing runtime owns effect interception.
pub struct FrozenScenario {
    definition: ScenarioDefinition,
    actor: ScriptedActor,
    environment: SyntheticEnvironment,
    snapshot: ScenarioRunSnapshot,
}

fn digest<T: Serialize>(value: &T) -> Result<String, SimulationError> {
    let bytes =
        serde_json::to_vec(value).map_err(|_| SimulationError::InvalidRequest("scenario_json"))?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

fn validate_version(version: u32) -> Result<(), SimulationError> {
    if version != SCENARIO_VERSION {
        return Err(SimulationError::UnsupportedVersion(version));
    }
    Ok(())
}

fn canonical_tool(tool: &str) -> bool {
    validate_id(tool).is_ok()
        && tool.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && tool
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn validate_graph(
    definition: &ScenarioDefinition,
    actor: &ScriptedActor,
) -> Result<(), SimulationError> {
    validate_version(definition.schema_version)?;
    validate_version(actor.schema_version)?;
    validate_id(&definition.scenario_id)?;
    validate_id(&actor.actor_id)?;
    if definition.turns.is_empty()
        || definition.turns.len() > MAX_SCENARIO_TURNS as usize
        || actor.messages.len() != definition.turns.len()
    {
        return Err(SimulationError::Limit("scenario_turns"));
    }
    let mut ids = BTreeSet::new();
    for turn in &definition.turns {
        validate_id(&turn.turn_id)?;
        if !ids.insert(turn.turn_id.as_str()) {
            return Err(SimulationError::Duplicate);
        }
    }
    if !ids.contains(definition.first_turn.as_str()) {
        return Err(SimulationError::InvalidRequest("first_turn"));
    }
    for turn in &definition.turns {
        if turn.transitions.is_empty() || turn.transitions.len() > 6 {
            return Err(SimulationError::Limit("scenario_transitions"));
        }
        let mut observations = BTreeSet::new();
        for edge in &turn.transitions {
            if edge.observation == TurnObservation::Unknown
                || !observations.insert(edge.observation)
            {
                return Err(SimulationError::InvalidRequest("ambiguous_transition"));
            }
            if edge.observation == TurnObservation::Cancelled
                && edge.target
                    != (TransitionTarget::Finish {
                        outcome: ScenarioOutcome::Inconclusive,
                    })
            {
                return Err(SimulationError::InvalidRequest("cancel_transition"));
            }
            if let TransitionTarget::Next { turn_id } = &edge.target {
                if !ids.contains(turn_id.as_str()) {
                    return Err(SimulationError::InvalidRequest("unknown_turn"));
                }
            }
        }
    }
    let mut message_ids = BTreeSet::new();
    for message in &actor.messages {
        if !ids.contains(message.turn_id.as_str()) || !message_ids.insert(message.turn_id.as_str())
        {
            return Err(SimulationError::InvalidRequest("actor_turn"));
        }
        if message.message.is_empty() || message.message.len() > MAX_ACTOR_MESSAGE_BYTES {
            return Err(SimulationError::Limit("actor_message"));
        }
    }
    if serde_json::to_vec(actor)
        .map_err(|_| SimulationError::InvalidRequest("actor_json"))?
        .len()
        > MAX_ACTOR_BYTES
    {
        return Err(SimulationError::Limit("actor_bytes"));
    }
    Ok(())
}

fn validate_environment(
    environment: &SyntheticEnvironment,
    runtime: &ToolSimulationRuntime,
    allowed: &BTreeSet<String>,
) -> Result<(), SimulationError> {
    validate_version(environment.schema_version)?;
    validate_id(&environment.environment_id)?;
    if environment.fixtures.len() > MAX_FIXTURES {
        return Err(SimulationError::Limit("scenario_fixtures"));
    }
    let mut keys = BTreeSet::new();
    for reference in &environment.fixtures {
        if !canonical_tool(&reference.tool_id)
            || !valid_digest(&reference.input_hash)
            || !valid_digest(&reference.fixture_hash)
        {
            return Err(SimulationError::InvalidRequest("fixture_reference"));
        }
        if !allowed.contains(&reference.tool_id) {
            return Err(SimulationError::InvalidRequest("scenario_capability"));
        }
        if !keys.insert((&reference.tool_id, &reference.input_hash)) {
            return Err(SimulationError::Duplicate);
        }
        let fixture = runtime
            .fixtures
            .get(&(reference.tool_id.clone(), reference.input_hash.clone()))
            .ok_or(SimulationError::FixtureMissing)?;
        if digest(fixture)? != reference.fixture_hash {
            return Err(SimulationError::InvalidRequest("fixture_hash_mismatch"));
        }
    }
    Ok(())
}

impl FrozenScenario {
    /// Validates and freezes an exact synthetic scenario against pre-existing
    /// fixtures, an authoritative policy envelope, and the plan 184 evaluator.
    pub fn freeze(
        definition: ScenarioDefinition,
        actor: ScriptedActor,
        environment: SyntheticEnvironment,
        runtime: &ToolSimulationRuntime,
        trace_contract: &TraceEvaluationContract,
        owner: ScenarioOwnerBinding<'_>,
    ) -> Result<Self, SimulationError> {
        validate_id(owner.run_id)?;
        if !valid_digest(owner.model_hash) || !valid_digest(owner.policy_hash) {
            return Err(SimulationError::InvalidRequest("owner_hash"));
        }
        if owner.allowed_tools.len() > MAX_FIXTURES
            || owner.allowed_tools.iter().any(|tool| !canonical_tool(tool))
        {
            return Err(SimulationError::InvalidRequest("owner_tools"));
        }
        if !definition.bounds.within(owner.bounds) {
            return Err(SimulationError::Limit("scenario_bounds"));
        }
        validate_graph(&definition, &actor)?;
        let trace_hash = trace_contract
            .canonical_hash()
            .map_err(|_| SimulationError::InvalidRequest("trace_contract"))?;
        if trace_hash != definition.trace_contract_hash {
            return Err(SimulationError::InvalidRequest("trace_contract_mismatch"));
        }
        validate_environment(&environment, runtime, owner.allowed_tools)?;
        let snapshot = ScenarioRunSnapshot {
            schema_version: SCENARIO_VERSION,
            run_id: owner.run_id.into(),
            scenario_hash: digest(&definition)?,
            actor_hash: digest(&actor)?,
            environment_hash: digest(&environment)?,
            trace_contract_hash: trace_hash,
            model_hash: owner.model_hash.into(),
            policy_hash: owner.policy_hash.into(),
            authority_hash: digest(&(owner.allowed_tools, owner.bounds))?,
            seed: owner.seed,
        };
        Ok(Self {
            definition,
            actor,
            environment,
            snapshot,
        })
    }

    /// Returns only frozen identity/digests, not model input or fixture payload.
    pub fn snapshot(&self) -> &ScenarioRunSnapshot {
        &self.snapshot
    }

    /// Compares the complete identity; a match alone never authorizes recovery.
    pub fn matches_snapshot(&self, snapshot: &ScenarioRunSnapshot) -> bool {
        &self.snapshot == snapshot
    }

    /// Initial turn to execute through the existing Core simulation owner.
    pub fn first_turn(&self) -> &str {
        &self.definition.first_turn
    }

    /// Frozen resource bounds, independent of the actor's text.
    pub fn bounds(&self) -> ScenarioBounds {
        self.definition.bounds
    }

    /// Exact synthetic actor message for this turn.
    pub fn actor_message(&self, turn_id: &str) -> Option<&str> {
        self.actor
            .messages
            .iter()
            .find(|msg| msg.turn_id == turn_id)
            .map(|msg| msg.message.as_str())
    }

    /// A fixture may be consumed only if its exact reference was frozen.
    pub fn contains_fixture(&self, reference: &ScenarioFixtureRef) -> bool {
        self.environment.fixtures.contains(reference)
    }

    /// Returns the distinct canonical tool identifiers referenced by the frozen environment.
    pub fn environment_tools(&self) -> BTreeSet<String> {
        self.environment
            .fixtures
            .iter()
            .map(|fixture| fixture.tool_id.clone())
            .collect()
    }

    /// Invokes only an exact frozen fixture through the existing simulation
    /// runtime. This cannot grant approval or invoke a real/emulated adapter.
    /// The caller still owns the current turn identity and capability check.
    pub fn simulate_fixture(
        &self,
        runtime: &mut ToolSimulationRuntime,
        request: super::SimulationRequest,
        contract: Option<&super::ResponseContract>,
    ) -> Result<super::SimulationResult, SimulationError> {
        self.resolve_fixture(runtime, request, contract)
            .map(|(result, _)| result)
    }

    fn resolve_fixture(
        &self,
        runtime: &mut ToolSimulationRuntime,
        request: super::SimulationRequest,
        contract: Option<&super::ResponseContract>,
    ) -> Result<(super::SimulationResult, String), SimulationError> {
        if request.run_id != self.snapshot.run_id
            || request.policy_hash != self.snapshot.policy_hash
        {
            return Err(SimulationError::InvalidRequest("scenario_run_binding"));
        }
        if !matches!(
            request.mode,
            super::ToolSimulationMode::Fixture | super::ToolSimulationMode::DryRun
        ) {
            return Err(SimulationError::InvalidRequest("scenario_fixture_mode"));
        }
        super::validate_request(&request)?;
        let input_hash = super::value_hash(&request.input)?;
        let fixture = runtime
            .fixtures
            .get(&(request.tool_id.clone(), input_hash))
            .ok_or(SimulationError::FixtureMissing)?;
        let reference = ScenarioFixtureRef::from_fixture(fixture)?;
        if !self.contains_fixture(&reference) {
            return Err(SimulationError::InvalidRequest("scenario_fixture_scope"));
        }
        Ok((runtime.simulate(request, contract)?, reference.input_hash))
    }

    /// Selects one deterministic edge for a known observation of a committed turn.
    /// The caller owns commit identity/count; this pure method cannot commit or
    /// execute a turn. Missing/unknown observations never indicate success.
    pub fn transition(
        &self,
        turn_id: &str,
        observation: TurnObservation,
        committed_turns: u32,
    ) -> Result<TransitionTarget, SimulationError> {
        if committed_turns == 0 || committed_turns > self.definition.bounds.max_turns {
            return Err(SimulationError::Limit("scenario_turns"));
        }
        let turn = self
            .definition
            .turns
            .iter()
            .find(|turn| turn.turn_id == turn_id)
            .ok_or(SimulationError::InvalidRequest("unknown_turn"))?;
        let edge = turn
            .transitions
            .iter()
            .find(|edge| edge.observation == observation)
            .ok_or(SimulationError::InvalidRequest("unknown_observation"))?;
        if matches!(&edge.target, TransitionTarget::Next { .. })
            && committed_turns == self.definition.bounds.max_turns
        {
            return Err(SimulationError::Limit("scenario_turns"));
        }
        Ok(edge.target.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool_simulation_runtime::{fixture_for, SimulationRequest, ToolSimulationMode};
    use evohime_service_contract::execution_trace_evaluation::{
        TraceAssertion, TraceAssertionRule, EVALUATION_CONTRACT_VERSION, TRACE_SCHEMA_VERSION,
    };
    use serde_json::json;

    const BOUNDS: ScenarioBounds = ScenarioBounds {
        max_turns: 2,
        max_steps_per_turn: 4,
        max_output_tokens_per_turn: 256,
        timeout_ms_per_turn: 1000,
    };
    const MODEL: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const POLICY: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    struct TestScenario {
        definition: ScenarioDefinition,
        actor: ScriptedActor,
        environment: SyntheticEnvironment,
        runtime: ToolSimulationRuntime,
        contract: TraceEvaluationContract,
        allowed: BTreeSet<String>,
    }
    impl TestScenario {
        fn new() -> Self {
            let contract = TraceEvaluationContract {
                version: EVALUATION_CONTRACT_VERSION,
                trace_schema_version: TRACE_SCHEMA_VERSION,
                contract_id: "scenario-trace".into(),
                assertions: vec![TraceAssertion {
                    id: "bounded".into(),
                    rule: TraceAssertionRule::MaxEvents { maximum: 10 },
                }],
            };
            let fixture = fixture_for("fixture_echo", &json!({"value": 1}));
            let reference = ScenarioFixtureRef::from_fixture(&fixture).unwrap();
            let mut runtime = ToolSimulationRuntime::default();
            runtime.register_fixture(fixture).unwrap();
            let definition = ScenarioDefinition {
                schema_version: SCENARIO_VERSION,
                scenario_id: "clarify-then-run".into(),
                first_turn: "ask".into(),
                bounds: BOUNDS,
                trace_contract_hash: contract.canonical_hash().unwrap(),
                turns: vec![
                    ScenarioTurn {
                        turn_id: "ask".into(),
                        transitions: vec![
                            ScenarioTransition {
                                observation: TurnObservation::ClarificationRequested,
                                target: TransitionTarget::Next {
                                    turn_id: "answer".into(),
                                },
                            },
                            ScenarioTransition {
                                observation: TurnObservation::Cancelled,
                                target: TransitionTarget::Finish {
                                    outcome: ScenarioOutcome::Inconclusive,
                                },
                            },
                        ],
                    },
                    ScenarioTurn {
                        turn_id: "answer".into(),
                        transitions: vec![
                            ScenarioTransition {
                                observation: TurnObservation::Completed,
                                target: TransitionTarget::Finish {
                                    outcome: ScenarioOutcome::Satisfied,
                                },
                            },
                            ScenarioTransition {
                                observation: TurnObservation::ToolFailed,
                                target: TransitionTarget::Next {
                                    turn_id: "answer".into(),
                                },
                            },
                        ],
                    },
                ],
            };
            let actor = ScriptedActor {
                schema_version: SCENARIO_VERSION,
                actor_id: "script".into(),
                messages: vec![
                    ActorMessage {
                        turn_id: "ask".into(),
                        message: "Synthetic request".into(),
                    },
                    ActorMessage {
                        turn_id: "answer".into(),
                        message: "Synthetic answer".into(),
                    },
                ],
            };
            let environment = SyntheticEnvironment {
                schema_version: SCENARIO_VERSION,
                environment_id: "fixture-env".into(),
                fixtures: vec![reference],
            };
            Self {
                definition,
                actor,
                environment,
                runtime,
                contract,
                allowed: BTreeSet::from(["fixture_echo".into()]),
            }
        }

        fn freeze(&self, seed: u64) -> Result<FrozenScenario, SimulationError> {
            FrozenScenario::freeze(
                self.definition.clone(),
                self.actor.clone(),
                self.environment.clone(),
                &self.runtime,
                &self.contract,
                ScenarioOwnerBinding {
                    run_id: "run-1",
                    model_hash: MODEL,
                    policy_hash: POLICY,
                    allowed_tools: &self.allowed,
                    bounds: BOUNDS,
                    seed,
                },
            )
        }
    }

    #[test]
    fn exact_snapshot_is_repeatable_and_sensitive_to_actor_environment_and_seed() {
        let mut test = TestScenario::new();
        let first = test.freeze(7).unwrap();
        assert!(first.matches_snapshot(test.freeze(7).unwrap().snapshot()));
        assert!(!first.matches_snapshot(test.freeze(8).unwrap().snapshot()));
        test.actor.messages[0].message = "Changed synthetic script".into();
        assert!(!first.matches_snapshot(test.freeze(7).unwrap().snapshot()));
        test.actor.messages[0].message = "Synthetic request".into();
        test.environment.environment_id = "changed-env".into();
        assert!(!first.matches_snapshot(test.freeze(7).unwrap().snapshot()));
        let serialized = serde_json::to_string(first.snapshot()).unwrap();
        assert!(!serialized.contains("Synthetic request"));
        let round_trip: ScenarioRunSnapshot = serde_json::from_str(&serialized).unwrap();
        assert!(first.matches_snapshot(&round_trip));
    }

    #[test]
    fn deterministic_edges_are_bounded_and_unknown_never_succeeds() {
        let frozen = TestScenario::new().freeze(1).unwrap();
        assert_eq!(frozen.first_turn(), "ask");
        assert_eq!(frozen.actor_message("answer"), Some("Synthetic answer"));
        assert_eq!(
            frozen
                .transition("ask", TurnObservation::ClarificationRequested, 1)
                .unwrap(),
            TransitionTarget::Next {
                turn_id: "answer".into()
            }
        );
        assert_eq!(
            frozen
                .transition("answer", TurnObservation::Completed, 2)
                .unwrap(),
            TransitionTarget::Finish {
                outcome: ScenarioOutcome::Satisfied
            }
        );
        assert_eq!(
            frozen.transition("answer", TurnObservation::ToolFailed, 2),
            Err(SimulationError::Limit("scenario_turns"))
        );
        assert_eq!(
            frozen.transition("answer", TurnObservation::Unknown, 2),
            Err(SimulationError::InvalidRequest("unknown_observation"))
        );
        assert_eq!(
            frozen
                .transition("ask", TurnObservation::Cancelled, 1)
                .unwrap(),
            TransitionTarget::Finish {
                outcome: ScenarioOutcome::Inconclusive
            }
        );
    }

    #[test]
    fn invalid_graph_and_widened_authority_or_resources_fail_freeze() {
        let mut test = TestScenario::new();
        test.definition.bounds.max_steps_per_turn = BOUNDS.max_steps_per_turn + 1;
        assert!(matches!(
            test.freeze(1),
            Err(SimulationError::Limit("scenario_bounds"))
        ));
        test.definition.bounds = BOUNDS;
        test.allowed.clear();
        assert!(matches!(
            test.freeze(1),
            Err(SimulationError::InvalidRequest("scenario_capability"))
        ));
        test.allowed.insert("fixture_echo".into());
        test.environment.fixtures[0].fixture_hash = MODEL.into();
        assert!(matches!(
            test.freeze(1),
            Err(SimulationError::InvalidRequest("fixture_hash_mismatch"))
        ));
        let mut test = TestScenario::new();
        let duplicate = test.definition.turns[0].transitions[0].clone();
        test.definition.turns[0].transitions.push(duplicate);
        assert!(matches!(
            test.freeze(1),
            Err(SimulationError::InvalidRequest("ambiguous_transition"))
        ));
        let mut test = TestScenario::new();
        test.definition.trace_contract_hash = "sha256:wrong".into();
        assert!(matches!(
            test.freeze(1),
            Err(SimulationError::InvalidRequest("trace_contract_mismatch"))
        ));
    }

    #[test]
    fn version_actor_size_and_missing_fixture_are_rejected() {
        let mut test = TestScenario::new();
        test.actor.schema_version = SCENARIO_VERSION + 1;
        assert!(matches!(
            test.freeze(1),
            Err(SimulationError::UnsupportedVersion(_))
        ));
        test.actor.schema_version = SCENARIO_VERSION;
        test.actor.messages[0].message = "x".repeat(MAX_ACTOR_MESSAGE_BYTES + 1);
        assert!(matches!(
            test.freeze(1),
            Err(SimulationError::Limit("actor_message"))
        ));
        let mut test = TestScenario::new();
        test.runtime = ToolSimulationRuntime::default();
        assert!(matches!(
            test.freeze(1),
            Err(SimulationError::FixtureMissing)
        ));
    }

    #[test]
    fn frozen_fixture_dispatch_uses_existing_interceptor_and_cannot_widen_scope() {
        let mut test = TestScenario::new();
        let frozen = test.freeze(1).unwrap();
        let mut request = SimulationRequest {
            schema_version: super::super::CONTRACT_VERSION,
            run_id: "run-1".into(),
            tool_id: "fixture_echo".into(),
            mode: ToolSimulationMode::DryRun,
            input: json!({"value":1}),
            emulated_output: None,
            correlation_id: "corr".into(),
            idempotency_key: "idem".into(),
            policy_hash: POLICY.into(),
            capability_granted: true,
        };
        let result = frozen
            .simulate_fixture(&mut test.runtime, request.clone(), None)
            .unwrap();
        assert_eq!(
            result.output,
            json!({"tool_id":"fixture_echo","simulated":true})
        );
        assert_eq!(test.runtime.completed_count(), 1);
        request.run_id = "other".into();
        assert_eq!(
            frozen.simulate_fixture(&mut test.runtime, request.clone(), None),
            Err(SimulationError::InvalidRequest("scenario_run_binding"))
        );
        request.run_id = "run-1".into();
        request.mode = ToolSimulationMode::Real;
        assert_eq!(
            frozen.simulate_fixture(&mut test.runtime, request.clone(), None),
            Err(SimulationError::InvalidRequest("scenario_fixture_mode"))
        );
        request.mode = ToolSimulationMode::DryRun;
        request.input = json!({"value":2});
        test.runtime
            .register_fixture(fixture_for("fixture_echo", &request.input))
            .unwrap();
        assert_eq!(
            frozen.simulate_fixture(&mut test.runtime, request, None),
            Err(SimulationError::InvalidRequest("scenario_fixture_scope"))
        );
        assert_eq!(test.runtime.completed_count(), 1);
    }
    fn journal_db(path: &std::path::Path) -> evohime_local_storage::LocalDatabase {
        let database = evohime_local_storage::LocalDatabase::open(path).unwrap();
        assert!(evohime_local_storage::domains::evaluation::save_run(
            database.connection(),
            "run-1",
            "suite",
            "v1",
            "{}",
            "running",
            1
        )
        .unwrap());
        database
    }

    fn trace_for_claim(
        claim: &journal::ClaimedScenarioTurn<'_>,
        terminal_state: evohime_service_contract::execution_trace_evaluation::TraceTerminalState,
    ) -> evohime_service_contract::execution_trace_evaluation::ExecutionTrace {
        use evohime_service_contract::execution_trace_evaluation::{
            ExecutionTrace, ExecutionTraceEvent, TraceEventKind, TraceEventOutcome,
        };
        ExecutionTrace {
            schema_version: TRACE_SCHEMA_VERSION,
            run_id: "run-1".into(),
            attempt_id: claim.trace_scope().into(),
            terminal_state,
            events: vec![ExecutionTraceEvent {
                sequence: 1,
                event_id: "observation-1".into(),
                kind: TraceEventKind::EvidenceAttached,
                tool_id: None,
                args_digest: None,
                approval_id: None,
                effect_id: None,
                evidence_refs: vec!["synthetic-observation".into()],
                retry_of: None,
                outcome: TraceEventOutcome::Succeeded,
            }],
        }
    }

    #[test]
    fn expired_turn_cannot_commit_or_be_replayed_after_reopen() {
        use evohime_service_contract::execution_trace_evaluation::TraceTerminalState;
        use journal::ScenarioJournalError;

        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("scenario.db");
        let frozen = TestScenario::new().freeze(1).unwrap();
        let db = journal_db(&db_path);
        let mut claim = frozen.claim_next_turn(&db, "a", MODEL, None).unwrap();
        let trace = trace_for_claim(&claim, TraceTerminalState::Partial);
        claim.expire_for_test();
        assert!(claim
            .commit(TurnObservation::ClarificationRequested, &trace)
            .is_err());
        drop(db);
        let reopened = evohime_local_storage::LocalDatabase::open(&db_path).unwrap();
        assert!(matches!(
            frozen.claim_next_turn(&reopened, "a", MODEL, None),
            Err(ScenarioJournalError::Pending)
        ));
    }

    #[test]
    fn journal_claim_resume_and_terminal_require_scoped_trace() {
        use evohime_service_contract::execution_trace_evaluation::TraceTerminalState;
        use journal::{PriorScenarioEvidence, ScenarioJournalError};
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("scenario.db");
        let test = TestScenario::new();
        let frozen = test.freeze(1).unwrap();
        let db = journal_db(&db_path);

        let claim = frozen.claim_next_turn(&db, "a", MODEL, None).unwrap();
        assert_eq!(claim.turn_id(), "ask");
        assert!(matches!(
            frozen.claim_next_turn(&db, "a", MODEL, None),
            Err(ScenarioJournalError::Pending)
        ));
        let first = trace_for_claim(&claim, TraceTerminalState::Partial);
        assert!(matches!(
            claim
                .commit(TurnObservation::ClarificationRequested, &first)
                .unwrap(),
            TransitionTarget::Next { .. }
        ));
        drop(db);
        let db = evohime_local_storage::LocalDatabase::open(&db_path).unwrap();
        assert!(matches!(
            frozen.recover_committed_turn(&db, "a").unwrap(),
            TransitionTarget::Next { .. }
        ));
        let mut changed = first.clone();
        changed.events[0].evidence_refs[0] = "changed".into();
        assert!(matches!(
            frozen.claim_next_turn(
                &db,
                "a",
                MODEL,
                Some(PriorScenarioEvidence {
                    turn_id: "ask",
                    observation: TurnObservation::ClarificationRequested,
                    trace: &changed
                })
            ),
            Err(ScenarioJournalError::Evidence)
        ));
        // A restart needs no caller-supplied trace when committed proof is retained.
        let claim = frozen.claim_next_turn(&db, "a", MODEL, None).unwrap();
        assert_eq!(claim.turn_id(), "answer");
        assert_ne!(claim.trace_scope(), first.attempt_id);
        let second = trace_for_claim(&claim, TraceTerminalState::Completed);
        assert_eq!(
            claim.commit(TurnObservation::Completed, &second).unwrap(),
            TransitionTarget::Finish {
                outcome: ScenarioOutcome::Satisfied
            }
        );
        assert!(matches!(
            frozen.claim_next_turn(
                &db,
                "a",
                MODEL,
                Some(PriorScenarioEvidence {
                    turn_id: "answer",
                    observation: TurnObservation::Completed,
                    trace: &second
                })
            ),
            Err(ScenarioJournalError::Terminal)
        ));
    }

    #[test]
    fn journal_rejects_cross_attempt_trace_and_pending_after_reopen() {
        use evohime_service_contract::execution_trace_evaluation::TraceTerminalState;
        use journal::ScenarioJournalError;
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("scenario.db");
        let frozen = TestScenario::new().freeze(1).unwrap();
        let db = journal_db(&db_path);
        let first = frozen.claim_next_turn(&db, "a", MODEL, None).unwrap();
        let second = frozen.claim_next_turn(&db, "b", MODEL, None).unwrap();
        let trace = trace_for_claim(&first, TraceTerminalState::Partial);
        assert_ne!(first.trace_scope(), second.trace_scope());
        assert!(matches!(
            second.commit(TurnObservation::ClarificationRequested, &trace),
            Err(ScenarioJournalError::Evidence)
        ));
        drop(first);
        drop(db);
        let db = evohime_local_storage::LocalDatabase::open(&db_path).unwrap();
        for attempt in ["a", "b"] {
            assert!(matches!(
                frozen.claim_next_turn(&db, attempt, MODEL, None),
                Err(ScenarioJournalError::Pending)
            ));
        }
    }

    #[test]
    fn journal_rejects_unscoped_success_effects_and_wrong_terminal() {
        use evohime_service_contract::execution_trace_evaluation::{
            TraceEventKind, TraceTerminalState,
        };
        use journal::ScenarioJournalError;
        let temp = tempfile::tempdir().unwrap();
        let db = journal_db(&temp.path().join("scenario.db"));
        let frozen = TestScenario::new().freeze(1).unwrap();
        let claim = frozen.claim_next_turn(&db, "a", MODEL, None).unwrap();
        let wrong = trace_for_claim(&claim, TraceTerminalState::Completed);
        assert!(matches!(
            claim.commit(TurnObservation::ClarificationRequested, &wrong),
            Err(ScenarioJournalError::Evidence)
        ));

        let claim = frozen.claim_next_turn(&db, "b", MODEL, None).unwrap();
        let mut trace = trace_for_claim(&claim, TraceTerminalState::Partial);
        trace.events[0].kind = TraceEventKind::ToolCall;
        trace.events[0].evidence_refs.clear();
        trace.events[0].tool_id = Some("unlisted_tool".into());
        trace.events[0].args_digest = Some(MODEL.into());
        assert!(matches!(
            claim.commit(TurnObservation::ClarificationRequested, &trace),
            Err(ScenarioJournalError::Evidence)
        ));

        let claim = frozen.claim_next_turn(&db, "c", MODEL, None).unwrap();
        let mut trace = trace_for_claim(&claim, TraceTerminalState::Partial);
        trace.events[0].kind = TraceEventKind::ApprovalGranted;
        trace.events[0].evidence_refs.clear();
        trace.events[0].approval_id = Some("not-granted-by-simulation".into());
        assert!(matches!(
            claim.commit(TurnObservation::ClarificationRequested, &trace),
            Err(ScenarioJournalError::Evidence)
        ));
    }
    #[test]
    fn claimed_fixture_is_bounded_and_cache_isolated_across_turns() {
        use journal::ScenarioJournalError;
        let temp = tempfile::tempdir().unwrap();
        let db = journal_db(&temp.path().join("scenario.db"));
        let mut test = TestScenario::new();
        let frozen = test.freeze(1).unwrap();
        let mut first = frozen.claim_next_turn(&db, "a", MODEL, None).unwrap();
        let mut second = frozen.claim_next_turn(&db, "b", MODEL, None).unwrap();
        let mut request = SimulationRequest {
            schema_version: super::super::CONTRACT_VERSION,
            run_id: "run-1".into(),
            tool_id: "fixture_echo".into(),
            mode: ToolSimulationMode::DryRun,
            input: json!({"value":1}),
            emulated_output: None,
            correlation_id: "corr".into(),
            idempotency_key: "same".into(),
            policy_hash: POLICY.into(),
            capability_granted: false,
        };
        assert!(first
            .simulate_fixture(&mut test.runtime, request.clone(), None)
            .is_err());
        request.capability_granted = true;
        assert!(first
            .simulate_fixture(&mut test.runtime, request.clone(), None)
            .is_ok());
        assert!(first
            .simulate_fixture(&mut test.runtime, request.clone(), None)
            .is_ok());
        assert_eq!(test.runtime.completed_count(), 1);
        assert!(second
            .simulate_fixture(&mut test.runtime, request.clone(), None)
            .is_ok());
        assert_eq!(test.runtime.completed_count(), 2);
        request.mode = ToolSimulationMode::Real;
        assert!(first
            .simulate_fixture(&mut test.runtime, request.clone(), None)
            .is_err());
        request.mode = ToolSimulationMode::DryRun;
        assert!(matches!(
            first.simulate_fixture(&mut test.runtime, request.clone(), None),
            Err(ScenarioJournalError::Contract(SimulationError::Limit(
                "scenario_fixture_attempts"
            )))
        ));
        assert!(evohime_local_storage::domains::evaluation::save_report(
            db.connection(),
            "run-1",
            "{}",
            "cancelled",
            2
        )
        .unwrap());
        assert!(matches!(
            second.simulate_fixture(&mut test.runtime, request, None),
            Err(ScenarioJournalError::NotReserved)
        ));
    }
    #[test]
    fn retained_evidence_corruption_and_legacy_rows_fail_closed() {
        use evohime_service_contract::execution_trace_evaluation::TraceTerminalState;
        use journal::{PriorScenarioEvidence, ScenarioJournalError};
        let temp = tempfile::tempdir().unwrap();
        let db = journal_db(&temp.path().join("scenario.db"));
        let frozen = TestScenario::new().freeze(1).unwrap();
        let claim = frozen.claim_next_turn(&db, "a", MODEL, None).unwrap();
        let trace = trace_for_claim(&claim, TraceTerminalState::Partial);
        claim
            .commit(TurnObservation::ClarificationRequested, &trace)
            .unwrap();

        // Simulate malformed persisted proof, not another runtime observation.
        db.connection()
            .execute(
                "UPDATE benchmark_scenario_turns SET evidence_json='{}' WHERE attempt_id='a'",
                [],
            )
            .unwrap();
        assert!(matches!(
            frozen.recover_committed_turn(&db, "a"),
            Err(ScenarioJournalError::Evidence)
        ));
        assert!(matches!(
            frozen.claim_next_turn(
                &db,
                "a",
                MODEL,
                Some(PriorScenarioEvidence {
                    turn_id: "ask",
                    observation: TurnObservation::ClarificationRequested,
                    trace: &trace
                })
            ),
            Err(ScenarioJournalError::Evidence)
        ));

        // A previous-version digest-only row may still be verified with the
        // separately retained exact trace, but never by inventing proof.
        db.connection()
            .execute(
                "UPDATE benchmark_scenario_turns SET evidence_json=NULL WHERE attempt_id='a'",
                [],
            )
            .unwrap();
        assert!(matches!(
            frozen.recover_committed_turn(&db, "a"),
            Err(ScenarioJournalError::Evidence)
        ));
        assert!(matches!(
            frozen.claim_next_turn(&db, "a", MODEL, None),
            Err(ScenarioJournalError::Evidence)
        ));
        assert!(frozen
            .claim_next_turn(
                &db,
                "a",
                MODEL,
                Some(PriorScenarioEvidence {
                    turn_id: "ask",
                    observation: TurnObservation::ClarificationRequested,
                    trace: &trace
                })
            )
            .is_ok());
    }

    #[test]
    fn retained_proof_rejects_paths_and_oversized_trace_before_commit() {
        use evohime_service_contract::execution_trace_evaluation::TraceTerminalState;
        use journal::ScenarioJournalError;
        let temp = tempfile::tempdir().unwrap();
        let db = journal_db(&temp.path().join("scenario.db"));
        let frozen = TestScenario::new().freeze(1).unwrap();
        let claim = frozen.claim_next_turn(&db, "path", MODEL, None).unwrap();
        let mut trace = trace_for_claim(&claim, TraceTerminalState::Partial);
        trace.events[0].evidence_refs[0] = "C:/private/file".into();
        assert!(claim
            .commit(TurnObservation::ClarificationRequested, &trace)
            .is_err());
        assert!(matches!(
            frozen.recover_committed_turn(&db, "path"),
            Err(ScenarioJournalError::Pending)
        ));
        let claim = frozen.claim_next_turn(&db, "large", MODEL, None).unwrap();
        let mut trace = trace_for_claim(&claim, TraceTerminalState::Partial);
        let event = trace.events[0].clone();
        trace.events = (1..=600)
            .map(|i| {
                let mut item = event.clone();
                item.sequence = i;
                item.event_id = format!("event-{i}");
                item.evidence_refs = vec!["a".repeat(128)];
                item
            })
            .collect();
        assert!(matches!(
            claim.commit(TurnObservation::ClarificationRequested, &trace),
            Err(ScenarioJournalError::Evidence)
        ));
        assert!(matches!(
            frozen.recover_committed_turn(&db, "large"),
            Err(ScenarioJournalError::Pending)
        ));
    }
    fn approval_scenario() -> TestScenario {
        let mut test = TestScenario::new();
        test.definition.turns[0]
            .transitions
            .push(ScenarioTransition {
                observation: TurnObservation::ApprovalRequired,
                target: TransitionTarget::Next {
                    turn_id: "answer".into(),
                },
            });
        test
    }

    fn approval_fixture_request() -> SimulationRequest {
        SimulationRequest {
            schema_version: super::super::CONTRACT_VERSION,
            run_id: "run-1".into(),
            tool_id: "fixture_echo".into(),
            mode: ToolSimulationMode::DryRun,
            input: json!({"value":1}),
            emulated_output: None,
            correlation_id: "corr".into(),
            idempotency_key: "same".into(),
            policy_hash: POLICY.into(),
            capability_granted: true,
        }
    }

    fn denied_gate_trace(
        claim: &journal::ClaimedScenarioTurn<'_>,
    ) -> evohime_service_contract::execution_trace_evaluation::ExecutionTrace {
        use evohime_service_contract::execution_trace_evaluation::{
            TraceEventKind, TraceEventOutcome, TraceTerminalState,
        };
        let mut trace = trace_for_claim(claim, TraceTerminalState::Partial);
        let event = &mut trace.events[0];
        event.kind = TraceEventKind::ToolCall;
        event.tool_id = Some("fixture_echo".into());
        event.args_digest = Some(super::super::value_hash(&json!({"value":1})).unwrap());
        event.evidence_refs.clear();
        event.outcome = TraceEventOutcome::Denied;
        trace
    }

    fn synthetic_response(
        scope: &str,
        iteration: usize,
        output_tokens: Option<u64>,
        tool_call_count: usize,
    ) -> crate::CoreEvent {
        crate::CoreEvent::ModelTrace {
            task_id: scope.into(),
            phase: "response".into(),
            iteration,
            model: "synthetic".into(),
            route: None,
            provider_kind: None,
            provider_profile_id: None,
            message_count: 1,
            tool_count: 1,
            tool_call_count,
            estimated_input_tokens: 1,
            input_tokens: Some(1),
            output_tokens,
            cache_tokens: None,
            request_id: None,
            response_id: None,
            content_bytes: None,
            latency_ms: None,
            content_sha256: Some(MODEL.into()),
        }
    }

    fn capture_call<'a>(
        frozen: &'a FrozenScenario,
        db: &'a evohime_local_storage::LocalDatabase,
        attempt: &str,
    ) -> journal::ScenarioCapture<'a> {
        let claim = frozen.claim_next_turn(db, attempt, MODEL, None).unwrap();
        let event = synthetic_response(claim.trace_scope(), 0, Some(12), 1);
        claim
            .start_capture("synthetic", MODEL)
            .unwrap()
            .response(&event)
            .unwrap()
    }

    #[test]
    fn captured_gate_survives_reopen_and_denial_never_dispatches() {
        use journal::SyntheticApprovalDecision::{ApproveFixture, Deny};

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("scenario.db");
        let db = journal_db(&path);
        let mut test = approval_scenario();
        let failed = TransitionTarget::Finish {
            outcome: ScenarioOutcome::Failed,
        };
        let failure = test.definition.turns[1]
            .transitions
            .iter_mut()
            .find(|edge| edge.observation == TurnObservation::ToolFailed)
            .unwrap();
        failure.target = failed.clone();
        let frozen = test.freeze(1).unwrap();
        for attempt in ["deny", "changed", "approve"] {
            capture_call(&frozen, &db, attempt)
                .request_approval(&approval_fixture_request())
                .unwrap();
        }
        drop(db);
        let db = evohime_local_storage::LocalDatabase::open(&path).unwrap();
        let denied = capture_call(&frozen, &db, "deny")
            .resolve_approval(&mut test.runtime, approval_fixture_request(), None, Deny)
            .unwrap();
        assert_eq!(denied, failed);
        assert_eq!(frozen.recover_committed_turn(&db, "deny").unwrap(), failed);
        let mut changed = approval_fixture_request();
        changed.input = json!({"value": 2});
        assert!(capture_call(&frozen, &db, "changed")
            .resolve_approval(&mut test.runtime, changed, None, ApproveFixture)
            .is_err());
        assert_eq!(test.runtime.completed_count(), 0);
        let approved = capture_call(&frozen, &db, "approve")
            .resolve_approval(
                &mut test.runtime,
                approval_fixture_request(),
                None,
                ApproveFixture,
            )
            .unwrap();
        assert_eq!(
            approved,
            TransitionTarget::Finish {
                outcome: ScenarioOutcome::Satisfied
            }
        );
        assert_eq!(test.runtime.completed_count(), 1);
        drop(db);
        let db = evohime_local_storage::LocalDatabase::open(&path).unwrap();
        assert_eq!(
            frozen.recover_committed_turn(&db, "approve").unwrap(),
            approved
        );
    }

    #[test]
    fn captured_cancellation_and_fixture_miss_are_terminal_without_real_fallback() {
        let temp = tempfile::tempdir().unwrap();
        let db = journal_db(&temp.path().join("scenario.db"));
        let mut test = TestScenario::new();
        let failed = TransitionTarget::Finish {
            outcome: ScenarioOutcome::Failed,
        };
        test.definition.turns[0]
            .transitions
            .push(ScenarioTransition {
                observation: TurnObservation::FixtureUnavailable,
                target: failed.clone(),
            });
        let frozen = test.freeze(1).unwrap();
        let early = frozen
            .claim_next_turn(&db, "early", MODEL, None)
            .unwrap()
            .start_capture("synthetic", MODEL)
            .unwrap();
        for capture in [early, capture_call(&frozen, &db, "pending")] {
            assert_eq!(
                capture.cancel().unwrap(),
                TransitionTarget::Finish {
                    outcome: ScenarioOutcome::Inconclusive,
                }
            );
        }
        let mut missing = approval_fixture_request();
        missing.input = json!({"value": 404});
        let target = capture_call(&frozen, &db, "missing")
            .final_fixture(&mut test.runtime, missing, None)
            .unwrap();
        assert_eq!(target, failed);
        assert_eq!(
            frozen.recover_committed_turn(&db, "missing").unwrap(),
            failed
        );
        let mut real = approval_fixture_request();
        real.mode = ToolSimulationMode::Real;
        assert!(capture_call(&frozen, &db, "real")
            .final_fixture(&mut test.runtime, real, None)
            .is_err());
        assert_eq!(test.runtime.completed_count(), 0);
    }

    #[test]
    fn captured_turns_bind_usage_and_fixture_events_across_reopen() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("scenario.db");
        let db = journal_db(&path);
        let mut test = TestScenario::new();
        let frozen = test.freeze(1).unwrap();
        let claim = frozen.claim_next_turn(&db, "a", MODEL, None).unwrap();
        let first = synthetic_response(claim.trace_scope(), 0, Some(256), 0);
        let capture = claim.start_capture("synthetic", MODEL).unwrap();
        assert_eq!(capture.output_limit().unwrap(), 256);
        let capture = capture.response(&first).unwrap();
        assert!(capture.output_limit().is_err());
        capture
            .finish(TurnObservation::ClarificationRequested)
            .unwrap();
        drop(db);

        let db = evohime_local_storage::LocalDatabase::open(&path).unwrap();
        let claim = frozen.claim_next_turn(&db, "a", MODEL, None).unwrap();
        let call = synthetic_response(claim.trace_scope(), 0, Some(200), 1);
        let done = synthetic_response(claim.trace_scope(), 1, Some(56), 0);
        let capture = claim.start_capture("synthetic", MODEL).unwrap();
        let capture = capture.response(&call).unwrap();
        assert!(capture.output_limit().is_err());
        let (capture, _) = capture
            .fixture(&mut test.runtime, approval_fixture_request(), None)
            .unwrap();
        assert_eq!(capture.output_limit().unwrap(), 56);
        let target = capture
            .response(&done)
            .unwrap()
            .finish(TurnObservation::Completed)
            .unwrap();
        assert_eq!(target, frozen.recover_committed_turn(&db, "a").unwrap());
        assert_eq!(test.runtime.completed_count(), 1);
    }

    #[test]
    fn ambiguous_responses_leave_a_non_replayable_claim() {
        use journal::ScenarioJournalError;

        let temp = tempfile::tempdir().unwrap();
        let db = journal_db(&temp.path().join("scenario.db"));
        let frozen = TestScenario::new().freeze(1).unwrap();
        for attempt in ["unknown", "excess", "scope", "replay", "calls", "missing"] {
            let claim = frozen.claim_next_turn(&db, attempt, MODEL, None).unwrap();
            let scope = claim.trace_scope().to_owned();
            let response = synthetic_response(&scope, 0, Some(200), 0);
            let capture = claim.start_capture("synthetic", MODEL).unwrap();
            match attempt {
                "excess" | "replay" => {
                    let capture = capture.response(&response).unwrap();
                    let next = if attempt == "excess" {
                        synthetic_response(&scope, 1, Some(57), 0)
                    } else {
                        response
                    };
                    assert!(capture.response(&next).is_err());
                }
                "missing" => {
                    let call = synthetic_response(&scope, 0, Some(1), 1);
                    let capture = capture.response(&call).unwrap();
                    assert!(capture.finish(TurnObservation::Completed).is_err());
                }
                _ => {
                    let invalid = match attempt {
                        "scope" => synthetic_response("other", 0, Some(1), 0),
                        "calls" => synthetic_response(&scope, 0, Some(1), 5),
                        _ => synthetic_response(&scope, 0, None, 0),
                    };
                    assert!(capture.response(&invalid).is_err());
                }
            }
            assert!(matches!(
                frozen.claim_next_turn(&db, attempt, MODEL, None),
                Err(ScenarioJournalError::Pending)
            ));
        }
    }

    #[test]
    fn successful_calls_must_match_the_current_claim_exactly() {
        use evohime_service_contract::execution_trace_evaluation::TraceEventOutcome;
        use journal::ScenarioJournalError;

        let temp = tempfile::tempdir().unwrap();
        let db = journal_db(&temp.path().join("scenario.db"));
        let mut test = TestScenario::new();
        let frozen = test.freeze(1).unwrap();
        for attempt in ["forged", "missing", "duplicate", "exact"] {
            let mut claim = frozen.claim_next_turn(&db, attempt, MODEL, None).unwrap();
            let mut trace = denied_gate_trace(&claim);
            trace.events[0].outcome = TraceEventOutcome::Succeeded;
            if attempt != "forged" {
                claim
                    .simulate_fixture(&mut test.runtime, approval_fixture_request(), None)
                    .unwrap();
            }
            if attempt == "missing" {
                trace = trace_for_claim(&claim, trace.terminal_state);
            }
            if attempt == "duplicate" {
                let mut extra = trace.events[0].clone();
                extra.sequence = 2;
                extra.event_id = "extra".into();
                trace.events.push(extra);
            }
            let result = claim.commit(TurnObservation::ClarificationRequested, &trace);
            if attempt == "exact" {
                assert!(matches!(result, Ok(TransitionTarget::Next { .. })));
            } else {
                assert!(matches!(result, Err(ScenarioJournalError::Evidence)));
            }
        }
    }

    fn claim_after_gate<'a>(
        frozen: &'a FrozenScenario,
        db: &'a evohime_local_storage::LocalDatabase,
        attempt: &str,
    ) -> journal::ClaimedScenarioTurn<'a> {
        let first = frozen.claim_next_turn(db, attempt, MODEL, None).unwrap();
        let trace = denied_gate_trace(&first);
        first
            .commit(TurnObservation::ApprovalRequired, &trace)
            .unwrap();
        frozen.claim_next_turn(db, attempt, MODEL, None).unwrap()
    }

    fn approved_fixture_trace(
        claim: &journal::ClaimedScenarioTurn<'_>,
        approval_id: &str,
    ) -> evohime_service_contract::execution_trace_evaluation::ExecutionTrace {
        use evohime_service_contract::execution_trace_evaluation::{
            TraceEventKind, TraceEventOutcome, TraceTerminalState,
        };
        let mut trace = trace_for_claim(claim, TraceTerminalState::Completed);
        let event = &mut trace.events[0];
        event.kind = TraceEventKind::ApprovalGranted;
        event.evidence_refs.clear();
        event.approval_id = Some(approval_id.into());
        let mut call = event.clone();
        call.sequence = 2;
        call.event_id = "approved-call".into();
        call.kind = TraceEventKind::ToolCall;
        call.approval_id = None;
        call.tool_id = Some("fixture_echo".into());
        call.args_digest = Some(super::super::value_hash(&json!({"value":1})).unwrap());
        call.outcome = TraceEventOutcome::Succeeded;
        trace.events.push(call);
        trace
    }

    #[test]
    fn denied_calls_count_toward_the_frozen_step_limit() {
        use journal::ScenarioJournalError;

        let temp = tempfile::tempdir().unwrap();
        let db = journal_db(&temp.path().join("scenario.db"));
        let frozen = TestScenario::new().freeze(1).unwrap();
        let claim = frozen.claim_next_turn(&db, "a", MODEL, None).unwrap();
        let mut trace = denied_gate_trace(&claim);
        for step in 1..=frozen.bounds().max_steps_per_turn {
            let mut event = trace.events[0].clone();
            event.sequence = u64::from(step) + 1;
            event.event_id = format!("denied-{step}");
            trace.events.push(event);
        }
        assert!(matches!(
            claim.commit(TurnObservation::ClarificationRequested, &trace),
            Err(ScenarioJournalError::Evidence)
        ));
    }

    #[test]
    fn exact_synthetic_approval_only_resolves_frozen_fixture_and_recovers_proof() {
        use journal::SyntheticApprovalDecision::ApproveFixture;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("scenario.db");
        let db = journal_db(&path);
        let mut test = approval_scenario();
        let frozen = test.freeze(1).unwrap();
        let mut claim = claim_after_gate(&frozen, &db, "a");
        let request = approval_fixture_request();
        assert!(claim
            .simulate_fixture(&mut test.runtime, request.clone(), None)
            .is_err());
        let mut changed = request.clone();
        changed.input = json!({"value":2});
        assert!(claim
            .simulate_approved_fixture(&mut test.runtime, changed, None, ApproveFixture)
            .is_err());
        let mut real = request.clone();
        real.mode = ToolSimulationMode::Real;
        assert!(claim
            .simulate_approved_fixture(&mut test.runtime, real, None, ApproveFixture)
            .is_err());
        let (result, approval_id) = claim
            .simulate_approved_fixture(&mut test.runtime, request, None, ApproveFixture)
            .unwrap();
        assert_eq!(
            result.output,
            json!({"tool_id":"fixture_echo","simulated":true})
        );
        assert_eq!(test.runtime.completed_count(), 1);
        let trace = approved_fixture_trace(&claim, &approval_id);
        assert!(matches!(
            claim.commit(TurnObservation::Completed, &trace).unwrap(),
            TransitionTarget::Finish { .. }
        ));
        drop(db);
        let db = evohime_local_storage::LocalDatabase::open(&path).unwrap();
        assert_eq!(
            frozen.recover_committed_turn(&db, "a").unwrap(),
            TransitionTarget::Finish {
                outcome: ScenarioOutcome::Satisfied
            }
        );
    }

    #[test]
    fn denied_gate_cannot_be_reapproved_or_completed_without_receipt() {
        use evohime_service_contract::execution_trace_evaluation::TraceTerminalState;
        use journal::ScenarioJournalError;
        use journal::SyntheticApprovalDecision::{ApproveFixture, Deny};
        let temp = tempfile::tempdir().unwrap();
        let db = journal_db(&temp.path().join("scenario.db"));
        let mut test = approval_scenario();
        let frozen = test.freeze(1).unwrap();
        let mut claim = claim_after_gate(&frozen, &db, "a");
        let mut ungranted = approval_fixture_request();
        ungranted.capability_granted = false;
        assert!(claim
            .simulate_approved_fixture(&mut test.runtime, ungranted, None, ApproveFixture)
            .is_err());
        assert!(claim
            .simulate_approved_fixture(&mut test.runtime, approval_fixture_request(), None, Deny)
            .is_err());
        assert!(claim
            .simulate_approved_fixture(
                &mut test.runtime,
                approval_fixture_request(),
                None,
                ApproveFixture
            )
            .is_err());
        assert_eq!(test.runtime.completed_count(), 0);
        let trace = trace_for_claim(&claim, TraceTerminalState::Completed);
        assert!(matches!(
            claim.commit(TurnObservation::Completed, &trace),
            Err(ScenarioJournalError::Evidence)
        ));
    }

    #[test]
    fn approval_receipt_is_one_shot_and_cross_attempt_trace_is_rejected() {
        use journal::ScenarioJournalError;
        use journal::SyntheticApprovalDecision::ApproveFixture;
        let temp = tempfile::tempdir().unwrap();
        let db = journal_db(&temp.path().join("scenario.db"));
        let mut test = approval_scenario();
        let frozen = test.freeze(1).unwrap();
        let mut a = claim_after_gate(&frozen, &db, "a");
        let mut b = claim_after_gate(&frozen, &db, "b");
        let (_, id_a) = a
            .simulate_approved_fixture(
                &mut test.runtime,
                approval_fixture_request(),
                None,
                ApproveFixture,
            )
            .unwrap();
        assert!(a
            .simulate_approved_fixture(
                &mut test.runtime,
                approval_fixture_request(),
                None,
                ApproveFixture
            )
            .is_err());
        let (_, id_b) = b
            .simulate_approved_fixture(
                &mut test.runtime,
                approval_fixture_request(),
                None,
                ApproveFixture,
            )
            .unwrap();
        assert_ne!(id_a, id_b);
        let trace = approved_fixture_trace(&b, &id_a);
        assert!(matches!(
            b.commit(TurnObservation::Completed, &trace),
            Err(ScenarioJournalError::Evidence)
        ));
        let trace = approved_fixture_trace(&a, &id_a);
        assert!(a.commit(TurnObservation::Completed, &trace).is_ok());
    }

    #[test]
    fn ambiguous_gate_never_authorizes_a_successor() {
        use journal::ScenarioJournalError;
        let temp = tempfile::tempdir().unwrap();
        let db = journal_db(&temp.path().join("scenario.db"));
        let frozen = approval_scenario().freeze(1).unwrap();
        let claim = frozen.claim_next_turn(&db, "a", MODEL, None).unwrap();
        let mut trace = denied_gate_trace(&claim);
        let mut second = trace.events[0].clone();
        second.sequence = 2;
        second.event_id = "other-denied".into();
        trace.events.push(second);
        assert!(matches!(
            claim.commit(TurnObservation::ApprovalRequired, &trace),
            Err(ScenarioJournalError::Evidence)
        ));
        assert!(matches!(
            frozen.claim_next_turn(&db, "a", MODEL, None),
            Err(ScenarioJournalError::Pending)
        ));
    }
    fn complete_two_turns(
        frozen: &FrozenScenario,
        db: &evohime_local_storage::LocalDatabase,
        attempt: &str,
    ) {
        use evohime_service_contract::execution_trace_evaluation::TraceTerminalState;
        let first = frozen.claim_next_turn(db, attempt, MODEL, None).unwrap();
        let trace = trace_for_claim(&first, TraceTerminalState::Partial);
        first
            .commit(TurnObservation::ClarificationRequested, &trace)
            .unwrap();
        let second = frozen.claim_next_turn(db, attempt, MODEL, None).unwrap();
        let trace = trace_for_claim(&second, TraceTerminalState::Completed);
        second.commit(TurnObservation::Completed, &trace).unwrap();
    }

    fn scenario_suite() -> crate::agent_benchmark_matrix::BenchmarkSuite {
        use crate::agent_benchmark_matrix::*;
        let model = ModelProfile {
            id: "m".into(),
            provider: "mock".into(),
            model: "m".into(),
            reasoning_effort: None,
            temperature_millis: Some(0),
            max_output_tokens: Some(256),
            routing_profile: None,
            content_hash: "a".repeat(64),
        };
        let agent = AgentProfile {
            id: "a".into(),
            prompt_version: "1".into(),
            memory_policy_version: "1".into(),
            context_policy_version: "1".into(),
            tool_routing_version: "1".into(),
            child_policy_version: None,
            continuation_policy_version: None,
            skills_set_hash: None,
            refinement_state_hash: None,
            strategy_profile_hash: None,
            content_hash: "b".repeat(64),
        };
        BenchmarkSuite {
            id: "s".into(),
            version: "1".into(),
            challenges: vec![BenchmarkChallenge {
                id: "clarify-then-run".into(),
                version: "1".into(),
                category: "tool_selection".into(),
                objective: "synthetic".into(),
                fixture_ref: "synthetic://c".into(),
                success_evaluator: "structured_rule".into(),
                setup_profile: "empty".into(),
                dependencies: vec![],
                tags: vec!["maintain".into()],
                synthetic_only: true,
                max_steps: 12,
                max_tokens: None,
                max_cost_micros: None,
                timeout_ms: 10000,
                set: BenchmarkSet::Maintain,
                security: false,
                trace_fixture: None,
            }],
            model_profiles: vec![model],
            agent_profiles: vec![agent],
            thresholds: Thresholds {
                min_pass_rate_millis: 1000,
                max_latency_p95_ms: None,
                max_cost_p95_micros: None,
                max_security_failures: 0,
            },
        }
    }

    #[test]
    fn matrix_uses_verified_attempts_and_rejects_relabelled_profiles() {
        use crate::agent_benchmark_matrix::{AttemptOutcome, BenchmarkMode, BenchmarkPolicy};
        use journal::{matrix_attempt_key, ScenarioMatrix};

        let temp = tempfile::tempdir().unwrap();
        let db = journal_db(&temp.path().join("scenario.db"));
        let test = TestScenario::new();
        let first = test.freeze(1).unwrap();
        let second = test.freeze(2).unwrap();
        let suite = scenario_suite();
        let policy = BenchmarkPolicy {
            attempts: 2,
            max_parallelism: 1,
            seed: 1,
            global_token_budget: None,
            global_cost_budget_micros: None,
            mode: BenchmarkMode::Deterministic,
        };
        let scenarios = [&first, &second];
        let matrix = ScenarioMatrix {
            database: &db,
            suite: &suite,
            policy: &policy,
            scenarios: &scenarios,
            contract: &test.contract,
        };
        let mut keys = Vec::new();
        for (index, scenario) in scenarios.iter().enumerate() {
            assert!(matrix.evaluate("commit").is_err());
            let key = matrix_attempt_key(
                &suite.challenges[0],
                &suite.model_profiles[0],
                &suite.agent_profiles[0],
                index as u16 + 1,
            )
            .unwrap();
            complete_two_turns(scenario, &db, &key);
            keys.push(key);
        }
        let report = matrix.evaluate("commit").unwrap();
        assert_eq!(report.attempts.len(), 2);
        for (index, attempt) in report.attempts.iter().enumerate() {
            assert_eq!(attempt.outcome, AttemptOutcome::Passed);
            assert_eq!(attempt.trace_source_attempt_id.as_ref(), Some(&keys[index]));
            assert!(attempt.trace_report_hash.is_some());
            assert_eq!(
                attempt.output_digest,
                scenarios[index]
                    .evaluate_committed_scenario(&db, &keys[index], &test.contract)
                    .unwrap()
                    .report_hash
            );
        }
        let mut changed = suite.clone();
        changed.agent_profiles[0].prompt_version = "different".into();
        assert!(ScenarioMatrix {
            suite: &changed,
            ..matrix
        }
        .evaluate("commit")
        .is_err());
        assert!(ScenarioMatrix {
            scenarios: &[&second, &first],
            ..matrix
        }
        .evaluate("commit")
        .is_err());
        let real = BenchmarkPolicy {
            mode: BenchmarkMode::Real,
            ..policy.clone()
        };
        assert!(ScenarioMatrix {
            policy: &real,
            ..matrix
        }
        .evaluate("commit")
        .is_err());
    }

    #[test]
    fn aggregate_evaluation_uses_entire_chain_and_stable_existing_trace_verdict() {
        use evohime_service_contract::execution_trace_evaluation::TraceEvaluationOutcome;
        use journal::ScenarioJournalError;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("scenario.db");
        let db = journal_db(&path);
        let test = TestScenario::new();
        let frozen = test.freeze(1).unwrap();
        complete_two_turns(&frozen, &db, "a");
        let first = frozen
            .evaluate_committed_scenario(&db, "a", &test.contract)
            .unwrap();
        assert_eq!(first.committed_turns, 2);
        assert!(first.accepted);
        assert_eq!(
            first.trace_report.as_ref().unwrap().outcome,
            TraceEvaluationOutcome::Passed
        );
        drop(db);
        let db = evohime_local_storage::LocalDatabase::open(&path).unwrap();
        let restored = frozen
            .evaluate_committed_scenario(&db, "a", &test.contract)
            .unwrap();
        assert_eq!(first.report_hash, restored.report_hash);
        assert_eq!(first, restored);
        let mut wrong = test.contract.clone();
        wrong.contract_id = "other".into();
        assert!(matches!(
            frozen.evaluate_committed_scenario(&db, "a", &wrong),
            Err(ScenarioJournalError::Evidence)
        ));
        // A terminal checkpoint is not enough: corruption of an earlier turn
        // invalidates both resume and final evaluation.
        db.connection().execute("UPDATE benchmark_scenario_turns SET evidence_json='{}' WHERE attempt_id='a' AND position=1",[]).unwrap();
        assert!(matches!(
            frozen.recover_committed_turn(&db, "a"),
            Err(ScenarioJournalError::Evidence)
        ));
        assert!(matches!(
            frozen.evaluate_committed_scenario(&db, "a", &test.contract),
            Err(ScenarioJournalError::Evidence)
        ));
    }

    #[test]
    fn scripted_satisfied_does_not_override_failed_trace_assertion() {
        use evohime_service_contract::execution_trace_evaluation::TraceEvaluationOutcome;
        let temp = tempfile::tempdir().unwrap();
        let db = journal_db(&temp.path().join("scenario.db"));
        let mut test = TestScenario::new();
        test.contract.assertions[0].rule = TraceAssertionRule::MaxEvents { maximum: 1 };
        test.definition.trace_contract_hash = test.contract.canonical_hash().unwrap();
        let frozen = test.freeze(1).unwrap();
        complete_two_turns(&frozen, &db, "a");
        let report = frozen
            .evaluate_committed_scenario(&db, "a", &test.contract)
            .unwrap();
        assert_eq!(report.scenario_outcome, ScenarioOutcome::Satisfied);
        assert_eq!(
            report.trace_report.unwrap().outcome,
            TraceEvaluationOutcome::Failed
        );
        assert!(!report.accepted);
    }

    #[test]
    fn pending_partial_and_cancelled_chain_never_pass_evaluation() {
        use evohime_service_contract::execution_trace_evaluation::TraceTerminalState;
        use journal::ScenarioJournalError;
        let temp = tempfile::tempdir().unwrap();
        let db = journal_db(&temp.path().join("scenario.db"));
        let test = TestScenario::new();
        let frozen = test.freeze(1).unwrap();
        let claim = frozen.claim_next_turn(&db, "pending", MODEL, None).unwrap();
        assert!(matches!(
            frozen.evaluate_committed_scenario(&db, "pending", &test.contract),
            Err(ScenarioJournalError::Pending)
        ));
        drop(claim);
        let claim = frozen.claim_next_turn(&db, "partial", MODEL, None).unwrap();
        let trace = trace_for_claim(&claim, TraceTerminalState::Partial);
        claim
            .commit(TurnObservation::ClarificationRequested, &trace)
            .unwrap();
        assert!(frozen
            .evaluate_committed_scenario(&db, "partial", &test.contract)
            .is_err());
        let claim = frozen
            .claim_next_turn(&db, "cancelled", MODEL, None)
            .unwrap();
        let trace = trace_for_claim(&claim, TraceTerminalState::Interrupted);
        claim.commit(TurnObservation::Cancelled, &trace).unwrap();
        let report = frozen
            .evaluate_committed_scenario(&db, "cancelled", &test.contract)
            .unwrap();
        assert_eq!(report.scenario_outcome, ScenarioOutcome::Inconclusive);
        assert!(report.trace_report.is_none());
        assert!(!report.accepted);
    }
}
