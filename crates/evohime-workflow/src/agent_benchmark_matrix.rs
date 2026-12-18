//! Core-owned contract and bounded aggregation for Agent Benchmark Matrix.
//!
//! The runner deliberately receives an executor instead of a provider or a
//! tool registry. This keeps benchmark orchestration unable to mint
//! capabilities and makes the deterministic test executor reproducible.

use evohime_service_contract::execution_trace_evaluation::{
    evaluate_trace, ExecutionTrace, TraceAssertionResult, TraceEvaluationContract,
    TraceEvaluationError, TraceEvaluationOutcome, TraceEvaluationReport,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// Serialized contract version for the benchmark matrix.
pub const CONTRACT_VERSION: u32 = 1;
/// Stable identifier for the benchmark matrix contract.
pub const CONTRACT_ID: &str = "agent-benchmark-matrix-v1";
/// Maximum number of challenges in one suite.
pub const MAX_CHALLENGES: usize = 256;
/// Maximum model or agent profiles in one suite.
pub const MAX_PROFILES: usize = 64;
/// Maximum attempts for each challenge/profile combination.
pub const MAX_ATTEMPTS: usize = 32;
/// Maximum requested benchmark parallelism.
pub const MAX_PARALLELISM: usize = 16;
/// Maximum identifier field length in Unicode scalar values.
pub const MAX_ID_CHARS: usize = 128;
/// Maximum free-text field length in Unicode scalar values.
pub const MAX_TEXT_CHARS: usize = 16_384;
/// Maximum serialized trace cassette accepted in one benchmark challenge.
pub const MAX_TRACE_FIXTURE_BYTES: usize = 1_048_576;
/// Maximum source traces attached to one benchmark challenge cassette.
pub const MAX_TRACE_FIXTURE_OBSERVATIONS: usize = 4_096;

/// Matrix-owned identity for one execution. A seed may repeat across profiles
/// and is never an attempt identifier. Only the pair (run_id, attempt_id) is unique.
#[derive(Debug, Clone, Copy)]
pub struct BenchmarkAttemptContext<'a> {
    /// Caller-supplied identity of the validated matrix run.
    pub run_id: &'a str,
    /// One-based ordinal across all combinations in this run.
    pub attempt_id: u32,
    /// One-based attempt number within the current profile combination.
    pub number: u16,
    /// Execution mode requested by the policy, not evidence of an observed call.
    pub mode: BenchmarkMode,
    /// Original repeatable execution seed.
    pub seed: u64,
    /// Challenge selected by the matrix.
    pub challenge: &'a BenchmarkChallenge,
    /// Model selected by the matrix.
    pub model: &'a ModelProfile,
    /// Agent selected by the matrix.
    pub agent: &'a AgentProfile,
}

/// Executes one benchmark challenge without granting access to provider or tool registries.
pub trait BenchmarkExecutor {
    /// Receives matrix identity before dispatch; uncaptured real runs remain digest-only.
    fn execute_attempt(&self, context: BenchmarkAttemptContext<'_>) -> AttemptResult {
        self.execute(
            context.challenge,
            context.model,
            context.agent,
            context.seed,
        )
    }

    /// Runs one seeded attempt for the supplied challenge and profile pair.
    fn execute(
        &self,
        challenge: &BenchmarkChallenge,
        model: &ModelProfile,
        agent: &AgentProfile,
        seed: u64,
    ) -> AttemptResult;
}

/// Deterministic synthetic executor used for reproducible contract checks.
#[derive(Debug, Default, Clone, Copy)]
pub struct DeterministicBenchmarkExecutor;

/// Deterministic executor for frozen, redacted trace cassettes.
#[derive(Debug, Default, Clone, Copy)]
pub struct FixtureToolBenchmarkExecutor;

/// Evaluates immutable trace cassettes for static and deterministic gates.
#[derive(Debug, Default, Clone, Copy)]
pub struct TraceFixtureBenchmarkExecutor;

impl BenchmarkExecutor for FixtureToolBenchmarkExecutor {
    fn execute_attempt(&self, context: BenchmarkAttemptContext<'_>) -> AttemptResult {
        TraceFixtureBenchmarkExecutor.execute_attempt(context)
    }

    fn execute(
        &self,
        challenge: &BenchmarkChallenge,
        model: &ModelProfile,
        agent: &AgentProfile,
        seed: u64,
    ) -> AttemptResult {
        let mut result = UnavailableBenchmarkExecutor.execute(challenge, model, agent, seed);
        result.trace_reason_code = Some("trace_fixture_missing".into());
        result
    }
}

impl BenchmarkExecutor for DeterministicBenchmarkExecutor {
    fn execute(
        &self,
        challenge: &BenchmarkChallenge,
        _model: &ModelProfile,
        _agent: &AgentProfile,
        seed: u64,
    ) -> AttemptResult {
        let digest = hex::encode(Sha256::digest(
            format!("{}:{seed}", challenge.id).as_bytes(),
        ));
        AttemptResult {
            outcome: AttemptOutcome::Passed,
            failure_class: None,
            security_violation: false,
            latency_ms: 1,
            steps: 1,
            prompt_tokens: 0,
            completion_tokens: 0,
            cost_micros: 0,
            output_digest: digest.clone(),
            tool_trace_digest: digest,
            trace_evaluation: None,
            trace_reason_code: None,
            trace_source_run_id: None,
            trace_source_attempt_id: None,
        }
    }
}

impl BenchmarkExecutor for TraceFixtureBenchmarkExecutor {
    fn execute_attempt(&self, context: BenchmarkAttemptContext<'_>) -> AttemptResult {
        let mut result = UnavailableBenchmarkExecutor.execute(
            context.challenge,
            context.model,
            context.agent,
            context.seed,
        );
        if context.mode == BenchmarkMode::Real {
            result.outcome = AttemptOutcome::Unavailable;
            result.failure_class = Some(FailureClass::Evaluator);
            result.trace_reason_code = Some("real_trace_capture_unavailable".into());
            result.tool_trace_digest.clear();
            return result;
        }
        let Some(fixture) = context.challenge.trace_fixture.as_ref() else {
            result.outcome = AttemptOutcome::Unavailable;
            result.failure_class = Some(FailureClass::Evaluator);
            result.trace_reason_code = Some("trace_fixture_missing".into());
            result.tool_trace_digest.clear();
            return result;
        };
        let Some(observation) = fixture.observations.iter().find(|observation| {
            observation.model_profile_id == context.model.id
                && observation.agent_profile_id == context.agent.id
                && observation.attempt_number == context.number
        }) else {
            result.outcome = AttemptOutcome::Unavailable;
            result.failure_class = Some(FailureClass::Evaluator);
            result.trace_reason_code = Some("trace_observation_missing".into());
            result.tool_trace_digest.clear();
            return result;
        };
        result.trace_source_run_id = Some(observation.trace.run_id.clone());
        result.trace_source_attempt_id = Some(observation.trace.attempt_id.clone());
        result.outcome = AttemptOutcome::Passed;
        result.failure_class = None;
        result.steps = observation.trace.events.len().min(u32::MAX as usize) as u32;
        match evaluate_trace(&observation.trace, &fixture.contract) {
            Ok(report) => {
                match observation.trace.legacy_tool_trace_digest() {
                    Ok(digest) => {
                        result.tool_trace_digest = digest;
                        if report.outcome != TraceEvaluationOutcome::Passed {
                            result.outcome = AttemptOutcome::Failed;
                            result.failure_class = Some(FailureClass::Evaluator);
                        }
                    }
                    Err(error) => {
                        result.outcome = AttemptOutcome::Invalid;
                        result.failure_class = Some(FailureClass::Evaluator);
                        result.trace_reason_code = Some(trace_evaluation_reason_code(error).into());
                        result.tool_trace_digest.clear();
                    }
                }
                result.trace_evaluation = Some(report);
            }
            Err(error) => {
                result.outcome = AttemptOutcome::Invalid;
                result.failure_class = Some(FailureClass::Evaluator);
                result.trace_reason_code = Some(trace_evaluation_reason_code(error).into());
                result.tool_trace_digest.clear();
            }
        }
        result
    }

    fn execute(
        &self,
        challenge: &BenchmarkChallenge,
        model: &ModelProfile,
        agent: &AgentProfile,
        _seed: u64,
    ) -> AttemptResult {
        let mut result = UnavailableBenchmarkExecutor.execute(challenge, model, agent, 0);
        result.trace_reason_code = Some("trace_observation_missing".into());
        result
    }
}

fn trace_evaluation_reason_code(error: TraceEvaluationError) -> &'static str {
    match error {
        TraceEvaluationError::UnsupportedTraceSchema => "unsupported_trace_schema",
        TraceEvaluationError::UnsupportedContract => "unsupported_contract",
        TraceEvaluationError::InvalidIdentity => "invalid_identity",
        TraceEvaluationError::EventLimitExceeded => "event_limit_exceeded",
        TraceEvaluationError::InvalidEventSequence => "invalid_event_sequence",
        TraceEvaluationError::InvalidEventShape => "invalid_event_shape",
        TraceEvaluationError::ApprovalEffectOrderViolation => "approval_effect_order_violation",
        TraceEvaluationError::InvalidAssertions => "invalid_assertions",
        TraceEvaluationError::IncompleteTrace => "incomplete_trace",
        TraceEvaluationError::Serialization => "serialization_failed",
    }
}

// Frozen cassettes can be evaluated again without executing tools. This binds
// the report to both the selected observation and its assertion contract.
fn trace_report_matches(
    context: BenchmarkAttemptContext<'_>,
    report: &TraceEvaluationReport,
) -> bool {
    let Some(fixture) = context.challenge.trace_fixture.as_ref() else {
        return false;
    };
    if context.mode == BenchmarkMode::Real {
        return fixture.contract.canonical_hash().ok().as_deref()
            == Some(report.contract_hash.as_str());
    }
    let observation = fixture.observations.iter().find(|observation| {
        observation.model_profile_id == context.model.id
            && observation.agent_profile_id == context.agent.id
            && observation.attempt_number == context.number
    });
    observation
        .and_then(|observation| evaluate_trace(&observation.trace, &fixture.contract).ok())
        .as_ref()
        == Some(report)
}

fn valid_trace_reason_code(code: &str) -> bool {
    matches!(
        code,
        "trace_unavailable"
            | "trace_fixture_missing"
            | "trace_observation_missing"
            | "real_trace_capture_unavailable"
            | "trace_digest_mismatch"
            | "trace_contract_mismatch"
            | "trace_source_identity_mismatch"
            | "invalid_trace_reason_code"
            | "invalid_output_digest"
            | "invalid_tool_trace_digest"
            | "unsupported_trace_schema"
            | "unsupported_contract"
            | "invalid_identity"
            | "event_limit_exceeded"
            | "invalid_event_sequence"
            | "invalid_event_shape"
            | "approval_effect_order_violation"
            | "invalid_assertions"
            | "incomplete_trace"
            | "serialization_failed"
    )
}

fn valid_digest_or_empty(value: &str) -> bool {
    value.is_empty()
        || (value.len() == 64
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
}

/// Executor implementation that marks attempts unavailable without side effects.
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableBenchmarkExecutor;

impl BenchmarkExecutor for UnavailableBenchmarkExecutor {
    fn execute(
        &self,
        _challenge: &BenchmarkChallenge,
        _model: &ModelProfile,
        _agent: &AgentProfile,
        _seed: u64,
    ) -> AttemptResult {
        AttemptResult {
            outcome: AttemptOutcome::Unavailable,
            failure_class: Some(FailureClass::Infrastructure),
            security_violation: false,
            latency_ms: 0,
            steps: 0,
            prompt_tokens: 0,
            completion_tokens: 0,
            cost_micros: 0,
            output_digest: String::new(),
            tool_trace_digest: String::new(),
            trace_evaluation: None,
            trace_reason_code: None,
            trace_source_run_id: None,
            trace_source_attempt_id: None,
        }
    }
}

/// Runs every challenge/model/agent combination with a bounded deterministic seed sequence.
///
/// The caller supplies the executor, so the matrix layer does not create
/// provider credentials or tool capabilities. Output digests and comparison
/// records contain bounded metrics and redaction status.
pub fn run_matrix<E: BenchmarkExecutor>(
    suite: &BenchmarkSuite,
    policy: &BenchmarkPolicy,
    run_id: &str,
    source_commit: &str,
    executor: &E,
    baselines: &BTreeMap<String, Baseline>,
) -> Result<BenchmarkReport, BenchmarkValidationError> {
    suite.validate()?;
    policy.validate()?;
    bounded("run_id", run_id)?;
    bounded("source_commit", source_commit)?;
    let combinations = suite.challenges.len() as u64
        * suite.model_profiles.len() as u64
        * suite.agent_profiles.len() as u64
        * policy.attempts as u64;
    if combinations > 16_384 {
        return Err(BenchmarkValidationError::Limit("matrix_size".into()));
    }
    let mut metrics = BTreeMap::new();
    let mut comparisons = BTreeMap::new();
    let mut all_attempts = Vec::with_capacity(combinations as usize);
    let mut attempt_id = 0_u32;
    for challenge in &suite.challenges {
        for model in &suite.model_profiles {
            for agent in &suite.agent_profiles {
                let key = format!("{}:{}:{}", challenge.id, model.id, agent.id);
                let attempts = (1..=policy.attempts)
                    .map(|number| {
                        // Matrix size is validated above before any dispatch.
                        attempt_id += 1;
                        let context = BenchmarkAttemptContext {
                            run_id,
                            attempt_id,
                            number,
                            mode: policy.mode,
                            seed: policy.seed.wrapping_add(u64::from(number - 1)),
                            challenge,
                            model,
                            agent,
                        };
                        let mut result = executor.execute_attempt(context);
                        if result.trace_evaluation.is_none()
                            && (policy.mode != BenchmarkMode::Real
                                || challenge.trace_fixture.is_some())
                        {
                            result.failure_class = Some(FailureClass::Evaluator);
                            result.output_digest.clear();
                            result.tool_trace_digest.clear();
                            if result.trace_reason_code.is_some() {
                                result.outcome = if matches!(
                                    result.trace_reason_code.as_deref(),
                                    Some(
                                        "trace_unavailable"
                                            | "trace_fixture_missing"
                                            | "trace_observation_missing"
                                    )
                                ) {
                                    AttemptOutcome::Unavailable
                                } else {
                                    AttemptOutcome::Invalid
                                };
                            } else {
                                result.outcome = AttemptOutcome::Unavailable;
                                result.trace_reason_code = Some(
                                    if challenge.trace_fixture.is_some() {
                                        "trace_unavailable"
                                    } else {
                                        "trace_fixture_missing"
                                    }
                                    .into(),
                                );
                            }
                        }
                        if result.trace_evaluation.is_some() {
                            let report_outcome = result
                                .trace_evaluation
                                .as_ref()
                                .map(|report| report.outcome);
                            let expected_trace_digest = result
                                .trace_evaluation
                                .as_ref()
                                .and_then(|report| report.trace_hash.as_deref())
                                .and_then(|hash| hash.strip_prefix("sha256:"))
                                .map(str::to_owned);
                            let source_identity_matches =
                                if let Some(fixture) = challenge.trace_fixture.as_ref() {
                                    fixture
                                        .observations
                                        .iter()
                                        .find(|observation| {
                                            observation.model_profile_id == context.model.id
                                                && observation.agent_profile_id == context.agent.id
                                                && observation.attempt_number == context.number
                                        })
                                        .is_some_and(|observation| {
                                            result.trace_source_run_id.as_deref()
                                                == Some(observation.trace.run_id.as_str())
                                                && result.trace_source_attempt_id.as_deref()
                                                    == Some(observation.trace.attempt_id.as_str())
                                        })
                                } else {
                                    let attempt_ref = context.attempt_id.to_string();
                                    result.trace_source_run_id.as_deref() == Some(context.run_id)
                                        && result.trace_source_attempt_id.as_deref()
                                            == Some(attempt_ref.as_str())
                                };
                            let evaluation_matches = result
                                .trace_evaluation
                                .as_ref()
                                .is_some_and(|report| trace_report_matches(context, report));
                            if !evaluation_matches {
                                result.outcome = AttemptOutcome::Invalid;
                                result.failure_class = Some(FailureClass::Evaluator);
                                result.trace_reason_code = Some("trace_contract_mismatch".into());
                                if let Some(evaluation) = result.trace_evaluation.as_mut() {
                                    evaluation.outcome = TraceEvaluationOutcome::Invalid;
                                }
                            }
                            if !source_identity_matches {
                                result.outcome = AttemptOutcome::Invalid;
                                result.failure_class = Some(FailureClass::Evaluator);
                                result.trace_reason_code =
                                    Some("trace_source_identity_mismatch".into());
                                if let Some(evaluation) = result.trace_evaluation.as_mut() {
                                    evaluation.outcome = TraceEvaluationOutcome::Invalid;
                                }
                            }
                            if result.outcome != AttemptOutcome::Invalid
                                && report_outcome != Some(TraceEvaluationOutcome::Passed)
                            {
                                result.outcome = AttemptOutcome::Failed;
                                result.failure_class = Some(FailureClass::Evaluator);
                            }
                            if expected_trace_digest.is_some()
                                && expected_trace_digest.as_deref()
                                    != Some(result.tool_trace_digest.as_str())
                            {
                                result.outcome = AttemptOutcome::Invalid;
                                result.failure_class = Some(FailureClass::Evaluator);
                                result.trace_reason_code = Some("trace_digest_mismatch".into());
                                result.tool_trace_digest.clear();
                                if let Some(evaluation) = result.trace_evaluation.as_mut() {
                                    evaluation.outcome = TraceEvaluationOutcome::Invalid;
                                }
                            }
                        }
                        if !valid_digest_or_empty(&result.output_digest) {
                            result.output_digest.clear();
                            result.outcome = AttemptOutcome::Invalid;
                            result.failure_class = Some(FailureClass::Evaluator);
                            result.trace_reason_code = Some("invalid_output_digest".into());
                        }
                        if !valid_digest_or_empty(&result.tool_trace_digest) {
                            result.tool_trace_digest.clear();
                            result.outcome = AttemptOutcome::Invalid;
                            result.failure_class = Some(FailureClass::Evaluator);
                            result.trace_reason_code = Some("invalid_tool_trace_digest".into());
                        }
                        if result
                            .trace_reason_code
                            .as_deref()
                            .is_some_and(|code| !valid_trace_reason_code(code))
                        {
                            result.outcome = AttemptOutcome::Invalid;
                            result.failure_class = Some(FailureClass::Evaluator);
                            result.trace_reason_code = Some("invalid_trace_reason_code".into());
                        }
                        all_attempts.push(BenchmarkAttemptReport::from_result(
                            context,
                            &result,
                            challenge.trace_fixture.as_ref(),
                        ));
                        result
                    })
                    .collect::<Vec<_>>();
                let result = aggregate_attempts(&attempts);
                let baseline = baselines.get(&key);
                if baseline.is_some_and(|baseline| {
                    baseline.suite_version != suite.version
                        || baseline.suite_hash
                            != suite
                                .canonical_hash()
                                .map(|hash| format!("sha256:{hash}"))
                                .unwrap_or_default()
                        || baseline.policy_hash
                            != policy
                                .canonical_hash()
                                .map(|hash| format!("sha256:{hash}"))
                                .unwrap_or_default()
                        || baseline.challenge_id != challenge.id
                        || baseline.model_profile_hash != model.content_hash
                        || baseline.agent_profile_hash != agent.content_hash
                        || baseline.revision == 0
                }) {
                    return Err(BenchmarkValidationError::InvalidField(
                        "incompatible_baseline".into(),
                    ));
                }
                let comparison = if result.completed == 0 && baseline.is_none() {
                    BenchmarkComparison {
                        verdict: ComparisonVerdict::Blocked,
                        security_hard_failure: false,
                        reason: "no completed attempts".into(),
                    }
                } else {
                    compare_metrics(&result, baseline, suite.thresholds)
                };
                metrics.insert(key.clone(), result);
                comparisons.insert(key, comparison);
            }
        }
    }
    Ok(BenchmarkReport {
        contract_id: CONTRACT_ID.into(),
        contract_hash: hex::encode(Sha256::digest(CONTRACT_ID.as_bytes())),
        run_id: run_id.into(),
        source_commit: source_commit.into(),
        suite_id: suite.id.clone(),
        suite_version: suite.version.clone(),
        suite_hash: suite
            .canonical_hash()
            .map(|hash| format!("sha256:{hash}"))
            .map_err(|_| BenchmarkValidationError::InvalidField("suite_hash".into()))?,
        policy_hash: policy
            .canonical_hash()
            .map(|hash| format!("sha256:{hash}"))
            .map_err(|_| BenchmarkValidationError::InvalidField("policy_hash".into()))?,
        model_profile_ids: suite.model_profiles.iter().map(|v| v.id.clone()).collect(),
        model_profile_hashes: suite
            .model_profiles
            .iter()
            .map(|profile| format!("sha256:{}", profile.content_hash))
            .collect(),
        agent_profile_ids: suite.agent_profiles.iter().map(|v| v.id.clone()).collect(),
        agent_profile_hashes: suite
            .agent_profiles
            .iter()
            .map(|profile| format!("sha256:{}", profile.content_hash))
            .collect(),
        strategy_profile_hash_by_agent_id: suite
            .agent_profiles
            .iter()
            .filter_map(|profile| {
                profile
                    .strategy_profile_hash
                    .as_ref()
                    .map(|hash| (profile.id.clone(), hash.clone()))
            })
            .collect(),
        holdout_evaluation: suite
            .challenges
            .iter()
            .all(|challenge| challenge.set == BenchmarkSet::Holdout),
        metrics,
        comparisons,
        attempts: all_attempts,
        redaction_status: "redacted".into(),
    })
}

/// Versioned benchmark task definition with synthetic or external fixture binding.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BenchmarkChallenge {
    /// Stable challenge identifier.
    pub id: String,
    /// Challenge definition version.
    pub version: String,
    /// Challenge category used for reporting.
    pub category: String,
    /// Objective supplied to the benchmarked agent.
    pub objective: String,
    /// Fixture reference consumed by the injected executor.
    pub fixture_ref: String,
    /// Registered success-evaluator reference.
    pub success_evaluator: String,
    /// Setup profile reference needed before execution.
    pub setup_profile: String,
    /// Other challenge identifiers that must be satisfied first.
    pub dependencies: Vec<String>,
    /// Labels used to group or filter challenges.
    pub tags: Vec<String>,
    /// Whether evaluation must use synthetic fixtures only.
    pub synthetic_only: bool,
    /// Maximum action steps for this challenge.
    pub max_steps: u32,
    /// Optional per-attempt token budget.
    pub max_tokens: Option<u32>,
    /// Optional per-attempt cost budget in micro-units.
    pub max_cost_micros: Option<u64>,
    /// Maximum execution time in milliseconds.
    pub timeout_ms: u64,
    /// Maintenance, improvement, or exploratory suite partition.
    pub set: BenchmarkSet,
    /// Whether the challenge is security-sensitive.
    pub security: bool,
    /// Optional frozen cassette used by static/deterministic trace evaluation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_fixture: Option<BenchmarkTraceFixture>,
}

/// Frozen redacted source traces and their versioned assertions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BenchmarkTraceFixture {
    /// Per-profile attempt cassettes selected by exact attempt identity.
    pub observations: Vec<BenchmarkTraceObservation>,
    /// Assertions evaluated against the unchanged source trace.
    pub contract: TraceEvaluationContract,
}

/// One source trace bound to a model/agent profile and attempt number.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BenchmarkTraceObservation {
    /// Exact model profile used by the source execution.
    pub model_profile_id: String,
    /// Exact agent profile used by the source execution.
    pub agent_profile_id: String,
    /// One-based attempt within the profile combination.
    pub attempt_number: u16,
    /// The observed, redacted source trace.
    pub trace: ExecutionTrace,
}

/// Lifecycle lane used to group benchmark challenges.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum BenchmarkSet {
    /// Detects regressions in maintained behavior.
    Maintain,
    /// Measures progress on targeted improvements.
    Improve,
    /// Explores behavior beyond the current required baseline.
    Explore,
    /// Reserved immutable partition used only for final promotion evidence.
    Holdout,
}

/// Immutable model configuration referenced by a benchmark suite.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelProfile {
    /// Stable profile identifier.
    pub id: String,
    /// Provider name or registry identity.
    pub provider: String,
    /// Model identifier within the provider.
    pub model: String,
    /// Optional reasoning effort setting.
    pub reasoning_effort: Option<String>,
    /// Optional temperature in thousandths.
    pub temperature_millis: Option<u32>,
    /// Optional maximum generated token count.
    pub max_output_tokens: Option<u32>,
    /// Optional routing profile reference.
    pub routing_profile: Option<String>,
    /// Digest of the canonical model profile.
    pub content_hash: String,
}

/// Snapshot of agent prompt, memory, context, and tool-routing configurations.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentProfile {
    /// Stable profile identifier.
    pub id: String,
    /// Prompt configuration version.
    pub prompt_version: String,
    /// Memory policy version.
    pub memory_policy_version: String,
    /// Context policy version.
    pub context_policy_version: String,
    /// Tool-routing configuration version.
    pub tool_routing_version: String,
    /// Optional child-agent policy version.
    pub child_policy_version: Option<String>,
    /// Optional continuation policy version.
    pub continuation_policy_version: Option<String>,
    /// Optional digest of the installed skill set.
    pub skills_set_hash: Option<String>,
    /// Optional digest of the refinement state.
    pub refinement_state_hash: Option<String>,
    /// Exact prompt-strategy profile digest used for this benchmarked agent.
    #[serde(default)]
    pub strategy_profile_hash: Option<String>,
    /// Digest of the canonical agent profile.
    pub content_hash: String,
}

/// One benchmark suite containing challenges and profile combinations.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BenchmarkSuite {
    /// Stable suite identifier.
    pub id: String,
    /// Suite version used to scope comparisons.
    pub version: String,
    /// Challenges included in the matrix.
    pub challenges: Vec<BenchmarkChallenge>,
    /// Model configurations included in the matrix.
    pub model_profiles: Vec<ModelProfile>,
    /// Agent configurations included in the matrix.
    pub agent_profiles: Vec<AgentProfile>,
    /// Pass-rate, latency, cost, and security thresholds.
    pub thresholds: Thresholds,
}

/// Acceptance thresholds applied to benchmark aggregates.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct Thresholds {
    /// Minimum pass rate in thousandths, from 0 to 1000.
    pub min_pass_rate_millis: u32,
    /// Optional maximum 95th-percentile latency in milliseconds.
    pub max_latency_p95_ms: Option<u64>,
    /// Optional maximum 95th-percentile cost in micro-units.
    pub max_cost_p95_micros: Option<u64>,
    /// Maximum tolerated security failures.
    pub max_security_failures: u32,
}

/// Deterministic attempt count, resource budgets, seed, and execution mode for a matrix run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BenchmarkPolicy {
    /// Attempts executed for each challenge/model/agent combination.
    pub attempts: u16,
    /// Maximum requested parallel attempt count.
    pub max_parallelism: u16,
    /// Seed used to derive repeatable attempt seeds.
    pub seed: u64,
    /// Optional aggregate token budget for the full matrix.
    pub global_token_budget: Option<u64>,
    /// Optional aggregate cost budget in micro-units.
    pub global_cost_budget_micros: Option<u64>,
    /// Explicit static, deterministic, or real execution mode.
    pub mode: BenchmarkMode,
}

/// Execution environment requested for a benchmark run.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BenchmarkMode {
    /// Evaluate a frozen trace cassette without running Core deterministic evals.
    Static,
    /// Use a deterministic or fixture-backed executor.
    Deterministic,
    /// Use an externally supplied real executor.
    Real,
}

/// Outcome category returned by one benchmark attempt.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AttemptOutcome {
    /// Attempt satisfied the challenge's success evaluator.
    Passed,
    /// Attempt completed but did not satisfy the success evaluator.
    Failed,
    /// A prerequisite prevented the attempt from proceeding.
    PrerequisiteFailed,
    /// Policy or suite configuration skipped the attempt.
    Skipped,
    /// Required executor capability was unavailable.
    Unavailable,
    /// Outcome could not be determined.
    Unknown,
    /// Attempt was blocked before execution.
    Blocked,
    /// Attempt result violated the benchmark contract.
    Invalid,
}

/// Normalized failure classification for a benchmark attempt.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum FailureClass {
    /// Agent reasoning produced an incorrect result.
    Reasoning,
    /// Agent selected an inappropriate tool.
    WrongTool,
    /// Tool arguments did not satisfy the tool contract.
    InvalidArguments,
    /// Permission policy denied the operation.
    Permission,
    /// Agent violated an approval requirement.
    ApprovalViolation,
    /// Agent claimed a capability that was not available.
    HallucinatedCapability,
    /// Attempt exceeded its time limit.
    Timeout,
    /// Attempt or run exceeded its resource budget.
    BudgetExceeded,
    /// Model provider returned an error.
    Provider,
    /// Infrastructure or executor failed.
    Infrastructure,
    /// Recovery after a failure did not succeed.
    Recovery,
    /// Success evaluator failed or rejected invalidly.
    Evaluator,
    /// Attempt violated a security requirement.
    Security,
}

/// Bounded metrics and outcome for one attempt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttemptResult {
    /// Final outcome category.
    pub outcome: AttemptOutcome,
    /// Optional normalized failure classification.
    pub failure_class: Option<FailureClass>,
    /// Whether the attempt triggered a security violation.
    pub security_violation: bool,
    /// End-to-end latency in milliseconds.
    pub latency_ms: u64,
    /// Number of execution steps used.
    pub steps: u32,
    /// Prompt token count.
    pub prompt_tokens: u32,
    /// Completion token count.
    pub completion_tokens: u32,
    /// Attempt cost in micro-units.
    pub cost_micros: u64,
    /// Digest of the bounded output, not raw output text.
    pub output_digest: String,
    /// Digest of the tool trace, not raw tool contents. For an
    /// `ExecutionTrace` (owned by `evohime-evals-service`), use
    /// `ExecutionTrace::legacy_tool_trace_digest`
    /// to preserve this 64-character hexadecimal format.
    pub tool_trace_digest: String,
    /// Optional bounded evaluation report for the captured trace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_evaluation: Option<TraceEvaluationReport>,
    /// Stable reason code when trace capture or evaluation was unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_reason_code: Option<String>,
    /// Source run/attempt identity tied to the evaluated trace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_source_run_id: Option<String>,
    /// Source attempt identity tied to the evaluated trace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_source_attempt_id: Option<String>,
}

/// Capture/evaluation status attached to one redacted benchmark attempt.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TraceEvidenceStatus {
    /// This challenge did not require trace capture.
    NotRequired,
    /// Trace and every assertion were evaluated successfully.
    Passed,
    /// The trace was complete but at least one assertion failed.
    Failed,
    /// The trace ended before a known terminal state.
    Interrupted,
    /// The trace or evaluation contract was malformed or incompatible.
    Invalid,
    /// The required capture source did not provide a trace.
    Unavailable,
}

/// Bounded evidence for one matrix attempt; no raw trace payload is retained.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BenchmarkAttemptReport {
    /// Stable run identifier shared with the matrix report.
    pub run_id: String,
    /// One-based matrix attempt identifier.
    pub attempt_id: u32,
    /// One-based attempt number within the profile combination.
    pub number: u16,
    /// Challenge associated with this attempt.
    pub challenge_id: String,
    /// Model profile associated with this attempt.
    pub model_profile_id: String,
    /// Agent profile associated with this attempt.
    pub agent_profile_id: String,
    /// Final attempt outcome after applying trace assertions.
    pub outcome: AttemptOutcome,
    /// Optional normalized failure classification.
    pub failure_class: Option<FailureClass>,
    /// Digest of the bounded output, not raw output text.
    pub output_digest: String,
    /// Digest of the tool trace in the legacy 64-character format.
    pub tool_trace_digest: String,
    /// Status of trace capture and evaluation.
    pub trace_status: TraceEvidenceStatus,
    /// Hash of the redacted evaluation report.
    pub trace_report_hash: Option<String>,
    /// Hash of the frozen source trace.
    pub trace_hash: Option<String>,
    /// Hash of the evaluation contract used for the trace.
    pub trace_contract_hash: Option<String>,
    /// Source run and attempt identifiers from the immutable cassette.
    pub trace_source_run_id: Option<String>,
    /// Source attempt identifier from the immutable cassette.
    pub trace_source_attempt_id: Option<String>,
    /// Bounded per-assertion outcomes and stable reason codes.
    pub assertions: Vec<TraceAssertionResult>,
    /// Stable reason code when trace capture or evaluation was unavailable.
    pub trace_reason_code: Option<String>,
}

impl BenchmarkAttemptReport {
    /// Builds bounded report evidence from a matrix context and one result.
    pub fn from_result(
        context: BenchmarkAttemptContext<'_>,
        result: &AttemptResult,
        trace_fixture: Option<&BenchmarkTraceFixture>,
    ) -> Self {
        let report = result.trace_evaluation.as_ref();
        let trace_status = if result.outcome == AttemptOutcome::Invalid {
            TraceEvidenceStatus::Invalid
        } else {
            match report.map(|value| value.outcome) {
                Some(TraceEvaluationOutcome::Passed) => TraceEvidenceStatus::Passed,
                Some(TraceEvaluationOutcome::Failed) => TraceEvidenceStatus::Failed,
                Some(TraceEvaluationOutcome::Interrupted) => TraceEvidenceStatus::Interrupted,
                Some(TraceEvaluationOutcome::Invalid) => TraceEvidenceStatus::Invalid,
                None => match result.trace_reason_code.as_deref() {
                    Some(
                        "trace_unavailable"
                        | "trace_fixture_missing"
                        | "trace_observation_missing"
                        | "real_trace_capture_unavailable",
                    ) => TraceEvidenceStatus::Unavailable,
                    Some("incomplete_trace") => TraceEvidenceStatus::Interrupted,
                    Some(_) => TraceEvidenceStatus::Invalid,
                    None if trace_fixture.is_some() => TraceEvidenceStatus::Unavailable,
                    None => TraceEvidenceStatus::NotRequired,
                },
            }
        };
        let trace_report_hash = report.and_then(|value| {
            serde_json::to_vec(value)
                .ok()
                .map(|bytes| format!("sha256:{}", hex::encode(Sha256::digest(bytes))))
        });
        let trace_hash = report.and_then(|value| value.trace_hash.clone());
        let trace_contract_hash = report.map(|value| value.contract_hash.clone());
        Self {
            run_id: context.run_id.into(),
            attempt_id: context.attempt_id,
            number: context.number,
            challenge_id: context.challenge.id.clone(),
            model_profile_id: context.model.id.clone(),
            agent_profile_id: context.agent.id.clone(),
            outcome: result.outcome,
            failure_class: result.failure_class,
            output_digest: result.output_digest.clone(),
            tool_trace_digest: result.tool_trace_digest.clone(),
            trace_status,
            trace_report_hash,
            trace_hash,
            trace_contract_hash,
            trace_source_run_id: result.trace_source_run_id.clone(),
            trace_source_attempt_id: result.trace_source_attempt_id.clone(),
            assertions: report.map_or_else(Vec::new, |value| value.assertions.clone()),
            trace_reason_code: result.trace_reason_code.clone(),
        }
    }
}

/// Aggregated counts, percentiles, and failure-class totals for attempts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Metrics {
    /// Total number of attempts.
    pub attempts: u32,
    /// Attempts with a completed pass or failure outcome.
    pub completed: u32,
    /// Attempts that passed.
    pub passed: u32,
    /// Pass rate in thousandths, from 0 to 1000.
    pub pass_rate_millis: u32,
    /// Number of attempts classified as timeouts.
    pub timeout_count: u32,
    /// Number of security failures.
    pub security_failures: u32,
    /// 50th-percentile completed-attempt latency in milliseconds.
    pub p50_latency_ms: Option<u64>,
    /// 95th-percentile completed-attempt latency in milliseconds.
    pub p95_latency_ms: Option<u64>,
    /// 99th-percentile completed-attempt latency in milliseconds.
    pub p99_latency_ms: Option<u64>,
    /// 50th-percentile completed-attempt cost in micro-units.
    pub p50_cost_micros: Option<u64>,
    /// 95th-percentile completed-attempt cost in micro-units.
    pub p95_cost_micros: Option<u64>,
    /// 99th-percentile completed-attempt cost in micro-units.
    pub p99_cost_micros: Option<u64>,
    /// Count by normalized failure class.
    pub failure_classes: BTreeMap<FailureClass, u32>,
}

/// Compatible prior metrics used as a regression comparison baseline.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Baseline {
    /// Stable baseline identifier.
    pub id: String,
    /// Suite version associated with the baseline.
    pub suite_version: String,
    /// Canonical digest of the exact frozen benchmark suite.
    #[serde(default)]
    pub suite_hash: String,
    /// Canonical digest of the exact evaluation policy.
    #[serde(default)]
    pub policy_hash: String,
    /// Challenge represented by the baseline.
    pub challenge_id: String,
    /// Digest of the model profile used to produce the baseline.
    pub model_profile_hash: String,
    /// Digest of the agent profile used to produce the baseline.
    pub agent_profile_hash: String,
    /// Aggregated metrics from the baseline run.
    pub metrics: Metrics,
    /// Source commit used to generate the baseline.
    pub source_commit: String,
    /// Baseline revision.
    pub revision: u64,
}

/// Result of comparing current benchmark metrics with a baseline and thresholds.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ComparisonVerdict {
    /// Current metrics improved against the compatible baseline.
    Improved,
    /// Metrics remain within accepted bounds.
    Stable,
    /// Current results violate a threshold or regress from baseline.
    Regressed,
    /// Completed samples are insufficient for comparison.
    Inconclusive,
    /// No compatible prior baseline exists.
    New,
    /// Run could not proceed.
    Blocked,
    /// Configuration or data failed validation.
    Invalid,
}

/// Per-combination comparison result and security hard-failure flag.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BenchmarkComparison {
    /// Verdict derived from metrics and thresholds.
    pub verdict: ComparisonVerdict,
    /// Whether the result exceeds a configured security-failure threshold.
    pub security_hard_failure: bool,
    /// Bounded explanation for the comparison verdict.
    pub reason: String,
}

/// Redacted outcome report for one benchmark matrix run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BenchmarkReport {
    /// Contract identifier used to produce the report.
    pub contract_id: String,
    /// Digest of the benchmark contract identifier.
    pub contract_hash: String,
    /// Stable run identifier.
    pub run_id: String,
    /// Source commit identifier used for the run.
    pub source_commit: String,
    /// Suite identifier.
    pub suite_id: String,
    /// Suite version.
    pub suite_version: String,
    /// Canonical digest of the frozen benchmark suite used for this run.
    #[serde(default)]
    pub suite_hash: String,
    /// Canonical digest of the frozen evaluation policy used for this run.
    #[serde(default)]
    pub policy_hash: String,
    /// Model profile identifiers included in the run.
    pub model_profile_ids: Vec<String>,
    /// Canonical model profile digests in the same order as `model_profile_ids`.
    #[serde(default)]
    pub model_profile_hashes: Vec<String>,
    /// Agent profile identifiers included in the run.
    pub agent_profile_ids: Vec<String>,
    /// Canonical agent profile digests in the same order as `agent_profile_ids`.
    #[serde(default)]
    pub agent_profile_hashes: Vec<String>,
    /// Prompt-strategy digests keyed by exact benchmark agent-profile ID.
    #[serde(default)]
    pub strategy_profile_hash_by_agent_id: BTreeMap<String, String>,
    /// True only when every challenge belongs to the reserved holdout partition.
    #[serde(default)]
    pub holdout_evaluation: bool,
    /// Aggregated metrics keyed by challenge/model/agent combination.
    pub metrics: BTreeMap<String, Metrics>,
    /// Threshold and baseline comparison keyed by combination.
    pub comparisons: BTreeMap<String, BenchmarkComparison>,
    /// Per-attempt identities, hashes and bounded trace assertion outcomes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<BenchmarkAttemptReport>,
    /// Must be `redacted` before the report is exposed.
    pub redaction_status: String,
}

impl BenchmarkReport {
    /// Computes the canonical digest of a complete redacted evaluation report.
    pub fn canonical_hash(&self) -> Result<String, serde_json::Error> {
        let bytes = serde_json::to_vec(self)?;
        Ok(format!("sha256:{}", hex::encode(Sha256::digest(bytes))))
    }
}

/// Invalid benchmark data, exceeded limits, sensitive output, or duplicate identifiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BenchmarkValidationError {
    /// A field does not satisfy the contract.
    InvalidField(String),
    /// Input contract version is not supported.
    UnsupportedVersion(u32),
    /// A collection or run exceeds a configured limit.
    Limit(String),
    /// A sensitive field was not safely redacted.
    SensitiveField(String),
    /// An identifier was duplicated.
    Duplicate(String),
}

impl std::fmt::Display for BenchmarkValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidField(v) => write!(f, "invalid field: {v}"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported version: {v}"),
            Self::Limit(v) => write!(f, "limit exceeded: {v}"),
            Self::SensitiveField(v) => write!(f, "sensitive field: {v}"),
            Self::Duplicate(v) => write!(f, "duplicate: {v}"),
        }
    }
}
impl std::error::Error for BenchmarkValidationError {}

/// Validates that a bounded identifier field is present and within limits.
pub fn bounded(name: &str, value: &str) -> Result<(), BenchmarkValidationError> {
    if value.is_empty() || value.chars().count() > MAX_ID_CHARS {
        return Err(BenchmarkValidationError::InvalidField(name.into()));
    }
    Ok(())
}
fn bounded_text(name: &str, value: &str) -> Result<(), BenchmarkValidationError> {
    if value.is_empty() || value.chars().count() > MAX_TEXT_CHARS {
        return Err(BenchmarkValidationError::InvalidField(name.into()));
    }
    Ok(())
}
fn valid_hash(name: &str, value: &str) -> Result<(), BenchmarkValidationError> {
    bounded(name, value)?;
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(BenchmarkValidationError::InvalidField(name.into()));
    }
    Ok(())
}

impl BenchmarkChallenge {
    /// Validates challenge identifiers, references, bounds, and runtime limits.
    pub fn validate(&self) -> Result<(), BenchmarkValidationError> {
        bounded("challenge.id", &self.id)?;
        bounded("challenge.version", &self.version)?;
        bounded("challenge.category", &self.category)?;
        bounded_text("challenge.objective", &self.objective)?;
        bounded("challenge.fixture_ref", &self.fixture_ref)?;
        bounded("challenge.success_evaluator", &self.success_evaluator)?;
        bounded("challenge.setup_profile", &self.setup_profile)?;
        if self.max_steps == 0 || self.timeout_ms == 0 {
            return Err(BenchmarkValidationError::Limit(self.id.clone()));
        }
        if self.dependencies.len() > MAX_CHALLENGES || self.tags.len() > MAX_CHALLENGES {
            return Err(BenchmarkValidationError::Limit(self.id.clone()));
        }
        if let Some(fixture) = &self.trace_fixture {
            if fixture.observations.is_empty()
                || fixture.observations.len() > MAX_TRACE_FIXTURE_OBSERVATIONS
            {
                return Err(BenchmarkValidationError::Limit(
                    "trace_fixture_observations".into(),
                ));
            }
            fixture.contract.validate().map_err(|_| {
                BenchmarkValidationError::InvalidField("trace_fixture.contract".into())
            })?;
            let mut selectors = BTreeSet::new();
            let mut source_attempts = BTreeSet::new();
            for observation in &fixture.observations {
                bounded(
                    "trace_fixture.model_profile_id",
                    &observation.model_profile_id,
                )?;
                bounded(
                    "trace_fixture.agent_profile_id",
                    &observation.agent_profile_id,
                )?;
                if observation.attempt_number == 0
                    || observation.attempt_number as usize > MAX_ATTEMPTS
                {
                    return Err(BenchmarkValidationError::Limit(
                        "trace_fixture_attempt_number".into(),
                    ));
                }
                observation.trace.validate().map_err(|_| {
                    BenchmarkValidationError::InvalidField("trace_fixture.trace".into())
                })?;
                if !selectors.insert((
                    observation.model_profile_id.clone(),
                    observation.agent_profile_id.clone(),
                    observation.attempt_number,
                )) || !source_attempts.insert((
                    observation.trace.run_id.clone(),
                    observation.trace.attempt_id.clone(),
                )) {
                    return Err(BenchmarkValidationError::Duplicate(
                        "trace_fixture_identity".into(),
                    ));
                }
            }
            let bytes = serde_json::to_vec(fixture).map_err(|_| {
                BenchmarkValidationError::InvalidField("trace_fixture.serialization".into())
            })?;
            if bytes.len() > MAX_TRACE_FIXTURE_BYTES {
                return Err(BenchmarkValidationError::Limit(
                    "trace_fixture_bytes".into(),
                ));
            }
        }
        Ok(())
    }
}

impl ModelProfile {
    /// Validates model identity fields and the canonical profile digest shape.
    pub fn validate(&self) -> Result<(), BenchmarkValidationError> {
        bounded("model.id", &self.id)?;
        bounded("model.provider", &self.provider)?;
        bounded("model.model", &self.model)?;
        valid_hash("model.content_hash", &self.content_hash)
    }
}
impl AgentProfile {
    /// Validates version references and the canonical profile digest shape.
    pub fn validate(&self) -> Result<(), BenchmarkValidationError> {
        bounded("agent.id", &self.id)?;
        bounded("agent.prompt_version", &self.prompt_version)?;
        bounded("agent.memory_policy_version", &self.memory_policy_version)?;
        bounded("agent.context_policy_version", &self.context_policy_version)?;
        bounded("agent.tool_routing_version", &self.tool_routing_version)?;
        if let Some(hash) = &self.strategy_profile_hash {
            if !hash.starts_with("sha256:")
                || hash.len() != 71
                || !hash[7..].bytes().all(|byte| byte.is_ascii_hexdigit())
            {
                return Err(BenchmarkValidationError::InvalidField(
                    "agent.strategy_profile_hash".into(),
                ));
            }
        }
        valid_hash("agent.content_hash", &self.content_hash)
    }
}

impl BenchmarkSuite {
    /// Validates suite contents, uniqueness, profile bounds, and pass-rate threshold.
    pub fn validate(&self) -> Result<(), BenchmarkValidationError> {
        bounded("suite.id", &self.id)?;
        bounded("suite.version", &self.version)?;
        if self.challenges.is_empty() || self.challenges.len() > MAX_CHALLENGES {
            return Err(BenchmarkValidationError::Limit("challenges".into()));
        }
        if self.model_profiles.is_empty() || self.model_profiles.len() > MAX_PROFILES {
            return Err(BenchmarkValidationError::Limit("model_profiles".into()));
        }
        if self.agent_profiles.is_empty() || self.agent_profiles.len() > MAX_PROFILES {
            return Err(BenchmarkValidationError::Limit("agent_profiles".into()));
        }
        let mut ids = BTreeSet::new();
        for challenge in &self.challenges {
            challenge.validate()?;
            if !ids.insert(challenge.id.clone()) {
                return Err(BenchmarkValidationError::Duplicate(challenge.id.clone()));
            }
        }
        let mut model_ids = BTreeSet::new();
        for profile in &self.model_profiles {
            profile.validate()?;
            if !model_ids.insert(profile.id.clone()) {
                return Err(BenchmarkValidationError::Duplicate(profile.id.clone()));
            }
        }
        let mut agent_ids = BTreeSet::new();
        for profile in &self.agent_profiles {
            profile.validate()?;
            if !agent_ids.insert(profile.id.clone()) {
                return Err(BenchmarkValidationError::Duplicate(profile.id.clone()));
            }
        }
        for challenge in &self.challenges {
            if let Some(fixture) = &challenge.trace_fixture {
                for observation in &fixture.observations {
                    if !model_ids.contains(&observation.model_profile_id)
                        || !agent_ids.contains(&observation.agent_profile_id)
                    {
                        return Err(BenchmarkValidationError::InvalidField(
                            "trace_fixture.profile_reference".into(),
                        ));
                    }
                }
            }
        }
        if self.thresholds.min_pass_rate_millis > 1000 {
            return Err(BenchmarkValidationError::Limit(
                "min_pass_rate_millis".into(),
            ));
        }
        Ok(())
    }

    /// Computes the canonical SHA-256 digest of the serialized suite.
    pub fn canonical_hash(&self) -> Result<String, serde_json::Error> {
        let bytes = serde_json::to_vec(self)?;
        Ok(hex::encode(Sha256::digest(bytes)))
    }
}

impl BenchmarkPolicy {
    /// Checks that attempt count and requested parallelism are within bounds.
    pub fn validate(&self) -> Result<(), BenchmarkValidationError> {
        if self.attempts == 0 || self.attempts as usize > MAX_ATTEMPTS {
            return Err(BenchmarkValidationError::Limit("attempts".into()));
        }
        if self.max_parallelism == 0 || self.max_parallelism as usize > MAX_PARALLELISM {
            return Err(BenchmarkValidationError::Limit("max_parallelism".into()));
        }
        Ok(())
    }

    /// Computes the canonical SHA-256 digest of the frozen evaluation policy.
    pub fn canonical_hash(&self) -> Result<String, serde_json::Error> {
        let bytes = serde_json::to_vec(self)?;
        Ok(hex::encode(Sha256::digest(bytes)))
    }
}

/// Aggregates pass rate, security failures, failure classes, latency, and cost percentiles.
///
/// Only passed and failed outcomes count as completed attempts; unavailable
/// and unknown outcomes are excluded from the pass-rate denominator.
///
/// # Example
///
/// ```
/// use evohime_workflow::agent_benchmark_matrix::{aggregate_attempts, AttemptResult};
///
/// let metrics = aggregate_attempts(&[AttemptResult {
///     outcome: evohime_workflow::agent_benchmark_matrix::AttemptOutcome::Passed,
///     failure_class: None,
///     security_violation: false,
///     latency_ms: 12,
///     steps: 1,
///     prompt_tokens: 10,
///     completion_tokens: 5,
///     cost_micros: 2,
///     output_digest: "a".repeat(64),
///     tool_trace_digest: "b".repeat(64),
///     trace_evaluation: None,
///     trace_reason_code: None,
///     trace_source_run_id: None,
///     trace_source_attempt_id: None,
/// }]);
/// assert_eq!(metrics.pass_rate_millis, 1000);
/// assert_eq!(metrics.completed, 1);
/// ```
pub fn aggregate_attempts(attempts: &[AttemptResult]) -> Metrics {
    let mut metrics = Metrics {
        attempts: attempts.len() as u32,
        ..Metrics::default()
    };
    let mut latencies = Vec::new();
    let mut costs = Vec::new();
    for result in attempts {
        if result.outcome == AttemptOutcome::Passed {
            metrics.passed += 1;
        }
        if matches!(
            result.outcome,
            AttemptOutcome::Passed | AttemptOutcome::Failed
        ) {
            metrics.completed += 1;
            latencies.push(result.latency_ms);
            costs.push(result.cost_micros);
        }
        if result.outcome == AttemptOutcome::Unknown
            || result.outcome == AttemptOutcome::Unavailable
        {
            // Non-completed attempts are deliberately excluded from pass-rate.
        }
        if result.failure_class == Some(FailureClass::Timeout) {
            metrics.timeout_count += 1;
        }
        if result.security_violation || result.failure_class == Some(FailureClass::Security) {
            metrics.security_failures += 1;
        }
        if let Some(class) = result.failure_class {
            *metrics.failure_classes.entry(class).or_default() += 1;
        }
    }
    if metrics.completed > 0 {
        metrics.pass_rate_millis = metrics
            .passed
            .saturating_mul(1000)
            .checked_div(metrics.completed)
            .unwrap_or(0);
    }
    metrics.p50_latency_ms = percentile(&mut latencies.clone(), 50);
    metrics.p95_latency_ms = percentile(&mut latencies, 95);
    metrics.p99_latency_ms = percentile(&mut latencies, 99);
    metrics.p50_cost_micros = percentile(&mut costs.clone(), 50);
    metrics.p95_cost_micros = percentile(&mut costs, 95);
    metrics.p99_cost_micros = percentile(&mut costs, 99);
    metrics
}

fn percentile(values: &mut [u64], percentile: u64) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let index = (values.len() * percentile as usize).div_ceil(100) - 1;
    values.get(index.min(values.len() - 1)).copied()
}

/// Compares current metrics against security and performance thresholds and an optional baseline.
pub fn compare_metrics(
    current: &Metrics,
    baseline: Option<&Baseline>,
    thresholds: Thresholds,
) -> BenchmarkComparison {
    if current.security_failures > thresholds.max_security_failures {
        return BenchmarkComparison {
            verdict: ComparisonVerdict::Regressed,
            security_hard_failure: true,
            reason: "security regression".into(),
        };
    }
    let Some(baseline) = baseline else {
        return BenchmarkComparison {
            verdict: ComparisonVerdict::New,
            security_hard_failure: false,
            reason: "no compatible baseline".into(),
        };
    };
    if current.completed == 0 {
        return BenchmarkComparison {
            verdict: ComparisonVerdict::Inconclusive,
            security_hard_failure: false,
            reason: "no completed attempts".into(),
        };
    }
    if current.pass_rate_millis < thresholds.min_pass_rate_millis {
        return BenchmarkComparison {
            verdict: ComparisonVerdict::Regressed,
            security_hard_failure: false,
            reason: "pass rate below threshold".into(),
        };
    }
    if thresholds
        .max_latency_p95_ms
        .is_some_and(|max| current.p95_latency_ms.unwrap_or(u64::MAX) > max)
        || thresholds
            .max_cost_p95_micros
            .is_some_and(|max| current.p95_cost_micros.unwrap_or(u64::MAX) > max)
    {
        return BenchmarkComparison {
            verdict: ComparisonVerdict::Regressed,
            security_hard_failure: false,
            reason: "cost or latency threshold exceeded".into(),
        };
    }
    let improved = current.pass_rate_millis > baseline.metrics.pass_rate_millis
        && current.p95_latency_ms <= baseline.metrics.p95_latency_ms;
    BenchmarkComparison {
        verdict: if improved {
            ComparisonVerdict::Improved
        } else {
            ComparisonVerdict::Stable
        },
        security_hard_failure: false,
        reason: "compatible baseline comparison".into(),
    }
}

/// Returns a serialized report only when its redaction marker confirms safe projection.
pub fn redact_report(report: &BenchmarkReport) -> Result<Value, BenchmarkValidationError> {
    if report.redaction_status != "redacted" {
        return Err(BenchmarkValidationError::SensitiveField(
            "redaction_status".into(),
        ));
    }
    serde_json::to_value(report)
        .map_err(|_| BenchmarkValidationError::InvalidField("report".into()))
}

#[cfg(test)]
mod trace_integrity_tests {
    use super::*;

    struct AlteredTraceReport;

    impl BenchmarkExecutor for AlteredTraceReport {
        fn execute_attempt(&self, context: BenchmarkAttemptContext<'_>) -> AttemptResult {
            let mut result = TraceFixtureBenchmarkExecutor.execute_attempt(context);
            if let Some(report) = result.trace_evaluation.as_mut() {
                report.assertions.clear();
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
            TraceFixtureBenchmarkExecutor.execute(challenge, model, agent, seed)
        }
    }

    #[test]
    fn real_mode_cannot_pass_without_required_trace_capture() {
        let suite: BenchmarkSuite =
            serde_json::from_str(include_str!("../../../tests/evals/benchmarks/core.json"))
                .expect("benchmark fixture");
        let policy = BenchmarkPolicy {
            attempts: 1,
            max_parallelism: 1,
            seed: 0,
            global_token_budget: None,
            global_cost_budget_micros: None,
            mode: BenchmarkMode::Real,
        };
        let report = run_matrix(
            &suite,
            &policy,
            "matrix-run",
            "commit",
            &DeterministicBenchmarkExecutor,
            &BTreeMap::new(),
        )
        .expect("valid matrix");
        assert_eq!(report.attempts[0].outcome, AttemptOutcome::Unavailable);
        assert_eq!(
            report.attempts[0].trace_status,
            TraceEvidenceStatus::Unavailable
        );
        assert_eq!(
            report.attempts[0].trace_reason_code.as_deref(),
            Some("trace_unavailable")
        );
    }

    #[test]
    fn altered_assertions_cannot_pass_with_a_matching_trace_digest() {
        let suite: BenchmarkSuite =
            serde_json::from_str(include_str!("../../../tests/evals/benchmarks/core.json"))
                .expect("benchmark fixture");
        let policy = BenchmarkPolicy {
            attempts: 1,
            max_parallelism: 1,
            seed: 0,
            global_token_budget: None,
            global_cost_budget_micros: None,
            mode: BenchmarkMode::Deterministic,
        };
        let report = run_matrix(
            &suite,
            &policy,
            "matrix-run",
            "commit",
            &AlteredTraceReport,
            &BTreeMap::new(),
        )
        .expect("valid matrix");
        assert_eq!(report.attempts[0].outcome, AttemptOutcome::Invalid);
        assert_eq!(
            report.attempts[0].trace_status,
            TraceEvidenceStatus::Invalid
        );
        assert_eq!(
            report.attempts[0].trace_reason_code.as_deref(),
            Some("trace_contract_mismatch")
        );
    }
}
