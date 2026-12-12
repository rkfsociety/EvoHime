//! Thin Core facade over the benchmark matrix contract.
//!
//! Types, deterministic runners and fixture executors live in the isolated
//! `workflow-engine` service crate and are re-exported here transitionally.
//! Only the local-model matrix runner stays in the Core because it calls the
//! Core-owned local model adaptation port.

pub use evohime_workflow::agent_benchmark_matrix::*;

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

use crate::local_model_adaptation::local_inference_stream;

/// Runs the single-model benchmark matrix against the Core-owned local model
/// adaptation port.
///
/// Validates the suite and policy, then executes every challenge and agent
/// combination for the one supervised model profile with the declared number
/// of attempts, grades each completion against the challenge evaluator digest
/// and compares aggregate metrics against the supplied baselines. Returns the
/// assembled report, or a validation error when the suite or policy is
/// unsupported by the local executor.
pub async fn run_local_model_matrix(
    suite: &BenchmarkSuite,
    policy: &BenchmarkPolicy,
    run_id: &str,
    source_commit: &str,
    port: u16,
    model_alias: &str,
    baselines: &BTreeMap<String, Baseline>,
) -> Result<BenchmarkReport, BenchmarkValidationError> {
    suite.validate()?;
    policy.validate()?;
    bounded("run_id", run_id)?;
    bounded("source_commit", source_commit)?;
    if policy.mode != BenchmarkMode::Real
        || port == 0
        || policy.global_token_budget.is_some()
        || policy.global_cost_budget_micros.is_some()
        || suite.thresholds.max_cost_p95_micros.is_some()
    {
        return Err(BenchmarkValidationError::InvalidField(
            "real_executor".into(),
        ));
    }
    let combinations = suite.challenges.len() as u64
        * suite.model_profiles.len() as u64
        * suite.agent_profiles.len() as u64
        * policy.attempts as u64;
    if combinations > 16_384 {
        return Err(BenchmarkValidationError::Limit("matrix_size".into()));
    }
    if suite.challenges.iter().any(|challenge| {
        challenge.synthetic_only
            || challenge.security
            || !challenge.dependencies.is_empty()
            || challenge.max_cost_micros.is_some()
            || challenge.timeout_ms < 300_000
            || challenge
                .max_tokens
                .is_some_and(|value| value == 0 || value > 4096)
    }) {
        return Err(BenchmarkValidationError::InvalidField(
            "unsupported_challenge".into(),
        ));
    }
    if suite.model_profiles.iter().any(|profile| {
        profile
            .max_output_tokens
            .is_some_and(|value| value == 0 || value > 4096)
    }) {
        return Err(BenchmarkValidationError::InvalidField(
            "unsupported_model_budget".into(),
        ));
    }
    // This adapter supervises exactly one local model. Running a multi-model
    // suite here would attribute the same runtime's output to profiles that
    // were never actually executed. The stable profile identity describes the
    // benchmark configuration; the supervised alias is intentionally derived
    // from this run's verified artifact and is not part of the frozen suite.
    if suite.model_profiles.len() != 1 {
        return Err(BenchmarkValidationError::InvalidField(
            "local_model_profile_count".into(),
        ));
    }
    let mut metrics = BTreeMap::new();
    let mut comparisons = BTreeMap::new();
    let mut benchmark_attempts = Vec::with_capacity(combinations as usize);
    let mut attempt_id = 0_u32;
    for challenge in &suite.challenges {
        let expected_digest = challenge
            .success_evaluator
            .strip_prefix("sha256:")
            .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or_else(|| {
                BenchmarkValidationError::InvalidField("unsupported_evaluator".into())
            })?;
        for model in &suite.model_profiles {
            for agent in &suite.agent_profiles {
                let key = format!("{}:{}:{}", challenge.id, model.id, agent.id);
                let mut attempts = Vec::with_capacity(policy.attempts as usize);
                for number in 1..=policy.attempts {
                    attempt_id += 1;
                    let max_tokens = challenge
                        .max_tokens
                        .into_iter()
                        .chain(model.max_output_tokens)
                        .min()
                        .unwrap_or(256);
                    let inference = crate::local_model_adaptation::local_inference_stream(
                        port,
                        model_alias,
                        &challenge.objective,
                        max_tokens,
                        None,
                    )
                    .await;
                    let mut result = match inference {
                        Ok(evidence) => {
                            let timed_out = evidence.latency_ms > challenge.timeout_ms;
                            let passed = challenge.trace_fixture.is_none()
                                && !timed_out
                                && evidence
                                    .completion_sha256
                                    .eq_ignore_ascii_case(expected_digest);
                            AttemptResult {
                                outcome: if passed {
                                    AttemptOutcome::Passed
                                } else {
                                    AttemptOutcome::Failed
                                },
                                failure_class: if timed_out {
                                    Some(FailureClass::Timeout)
                                } else if passed {
                                    None
                                } else {
                                    Some(FailureClass::Evaluator)
                                },
                                security_violation: false,
                                latency_ms: evidence.latency_ms,
                                steps: 1,
                                prompt_tokens: evidence
                                    .prompt_tokens
                                    .unwrap_or(0)
                                    .min(u32::MAX as u64)
                                    as u32,
                                completion_tokens: evidence
                                    .completion_tokens
                                    .unwrap_or(0)
                                    .min(u32::MAX as u64)
                                    as u32,
                                cost_micros: 0,
                                output_digest: evidence.completion_sha256,
                                tool_trace_digest: String::new(),
                                trace_evaluation: None,
                                trace_reason_code: challenge
                                    .trace_fixture
                                    .as_ref()
                                    .map(|_| "real_trace_capture_unavailable".into()),
                                trace_source_run_id: None,
                                trace_source_attempt_id: None,
                            }
                        }
                        Err(_) => AttemptResult {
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
                            trace_reason_code: challenge
                                .trace_fixture
                                .as_ref()
                                .map(|_| "real_trace_capture_unavailable".into()),
                            trace_source_run_id: None,
                            trace_source_attempt_id: None,
                        },
                    };
                    if challenge.trace_fixture.is_some()
                        && result.outcome == AttemptOutcome::Failed
                        && result.failure_class == Some(FailureClass::Evaluator)
                    {
                        result.outcome = AttemptOutcome::Unavailable;
                    }
                    benchmark_attempts.push(BenchmarkAttemptReport::from_result(
                        BenchmarkAttemptContext {
                            run_id,
                            attempt_id,
                            number,
                            mode: policy.mode,
                            seed: policy.seed.wrapping_add(u64::from(number - 1)),
                            challenge,
                            model,
                            agent,
                        },
                        &result,
                        challenge.trace_fixture.as_ref(),
                    ));
                    attempts.push(result);
                }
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
                        || baseline.metrics.attempts == 0
                }) {
                    return Err(BenchmarkValidationError::InvalidField(
                        "incompatible_baseline".into(),
                    ));
                }
                // A real run with no approved baseline is durable evidence for
                // the explicit approveBaseline flow, but remains New and can
                // never by itself unlock adaptation promotion.
                let comparison = compare_metrics(&result, baseline, suite.thresholds);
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
        model_profile_ids: suite
            .model_profiles
            .iter()
            .map(|profile| profile.id.clone())
            .collect(),
        model_profile_hashes: suite
            .model_profiles
            .iter()
            .map(|profile| format!("sha256:{}", profile.content_hash))
            .collect(),
        agent_profile_ids: suite
            .agent_profiles
            .iter()
            .map(|profile| profile.id.clone())
            .collect(),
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
        attempts: benchmark_attempts,
        redaction_status: "redacted".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_service_contract::execution_trace_evaluation::{
        ExecutionTrace, ExecutionTraceEvent, TraceAssertion, TraceAssertionRule,
        TraceEvaluationContract, TraceEventKind, TraceEventOutcome, TraceTerminalState,
    };

    fn result(outcome: AttemptOutcome, latency_ms: u64, cost_micros: u64) -> AttemptResult {
        AttemptResult {
            outcome,
            failure_class: None,
            security_violation: false,
            latency_ms,
            steps: 1,
            prompt_tokens: 2,
            completion_tokens: 3,
            cost_micros,
            output_digest: "a".into(),
            tool_trace_digest: "b".into(),
            trace_evaluation: None,
            trace_reason_code: None,
            trace_source_run_id: None,
            trace_source_attempt_id: None,
        }
    }

    #[test]
    fn aggregates_completed_only_and_uses_percentiles() {
        let values = vec![
            result(AttemptOutcome::Passed, 10, 100),
            result(AttemptOutcome::Failed, 20, 200),
            result(AttemptOutcome::Unknown, 999, 999),
        ];
        let metrics = aggregate_attempts(&values);
        assert_eq!(metrics.completed, 2);
        assert_eq!(metrics.pass_rate_millis, 500);
        assert_eq!(metrics.p50_latency_ms, Some(10));
        assert_eq!(metrics.p95_latency_ms, Some(20));
    }

    #[test]
    fn security_regression_is_hard_failure() {
        let current = Metrics {
            security_failures: 1,
            ..Metrics::default()
        };
        let comparison = compare_metrics(
            &current,
            None,
            Thresholds {
                min_pass_rate_millis: 0,
                max_latency_p95_ms: None,
                max_cost_p95_micros: None,
                max_security_failures: 0,
            },
        );
        assert_eq!(comparison.verdict, ComparisonVerdict::Regressed);
        assert!(comparison.security_hard_failure);
    }

    #[test]
    fn unknown_is_inconclusive_and_not_success() {
        let metrics = aggregate_attempts(&[result(AttemptOutcome::Unknown, 10, 1)]);
        let comparison = compare_metrics(
            &metrics,
            Some(&Baseline {
                id: "b".into(),
                suite_version: "1".into(),
                suite_hash:
                    "sha256:0000000000000000000000000000000000000000000000000000000000000000".into(),
                policy_hash:
                    "sha256:0000000000000000000000000000000000000000000000000000000000000000".into(),
                challenge_id: "c".into(),
                model_profile_hash: "m".into(),
                agent_profile_hash: "a".into(),
                metrics: Metrics::default(),
                source_commit: "c".into(),
                revision: 1,
            }),
            Thresholds {
                min_pass_rate_millis: 0,
                max_latency_p95_ms: None,
                max_cost_p95_micros: None,
                max_security_failures: 0,
            },
        );
        assert_eq!(comparison.verdict, ComparisonVerdict::Inconclusive);
    }

    fn suite() -> BenchmarkSuite {
        let model = ModelProfile {
            id: "m".into(),
            provider: "mock".into(),
            model: "m".into(),
            reasoning_effort: None,
            temperature_millis: Some(0),
            max_output_tokens: Some(32),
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
                id: "c".into(),
                version: "1".into(),
                category: "tool_selection".into(),
                objective: "synthetic".into(),
                fixture_ref: "synthetic://c".into(),
                success_evaluator: "structured_rule".into(),
                setup_profile: "empty".into(),
                dependencies: vec![],
                tags: vec!["maintain".into()],
                synthetic_only: true,
                max_steps: 1,
                max_tokens: None,
                max_cost_micros: None,
                timeout_ms: 100,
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

    fn trace_fixture(expected_tool: &str) -> BenchmarkTraceFixture {
        let args_digest = evohime_receipts::runtime::canonical_call_hash(
            "observed.tool",
            "workspace",
            &serde_json::json!({}),
        )
        .expect("canonical call hash");
        BenchmarkTraceFixture {
            observations: (1..=MAX_ATTEMPTS as u16)
                .map(|attempt_number| BenchmarkTraceObservation {
                    model_profile_id: "m".into(),
                    agent_profile_id: "a".into(),
                    attempt_number,
                    trace: ExecutionTrace {
                        schema_version: 1,
                        run_id: "source-run".into(),
                        attempt_id: format!("source-attempt-{attempt_number}"),
                        terminal_state: TraceTerminalState::Completed,
                        events: vec![ExecutionTraceEvent {
                            sequence: 1,
                            event_id: format!("source-call-{attempt_number}"),
                            kind: TraceEventKind::ToolCall,
                            tool_id: Some("observed.tool".into()),
                            args_digest: Some(args_digest.clone()),
                            approval_id: None,
                            effect_id: None,
                            evidence_refs: Vec::new(),
                            retry_of: None,
                            outcome: TraceEventOutcome::Succeeded,
                        }],
                    },
                })
                .collect(),
            contract: TraceEvaluationContract {
                version: 1,
                trace_schema_version: 1,
                contract_id: "attempt-trace-contract-v1".into(),
                assertions: vec![
                    TraceAssertion {
                        id: "tool-order".into(),
                        rule: TraceAssertionRule::ExactToolSequence {
                            tool_ids: vec![expected_tool.into()],
                        },
                    },
                    TraceAssertion {
                        id: "args-digest".into(),
                        rule: TraceAssertionRule::ExactCallDigests {
                            digests: vec![args_digest.into()],
                        },
                    },
                ],
            },
        }
    }

    #[test]
    fn benchmark_attempts_keep_only_trace_hashes_and_bounded_assertions() {
        let mut benchmark = suite();
        benchmark.challenges[0].trace_fixture = Some(trace_fixture("observed.tool"));
        let report = run_matrix(
            &benchmark,
            &BenchmarkPolicy {
                attempts: 2,
                max_parallelism: 1,
                seed: 3,
                global_token_budget: None,
                global_cost_budget_micros: None,
                mode: BenchmarkMode::Deterministic,
            },
            "matrix-run",
            "commit",
            &TraceFixtureBenchmarkExecutor,
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(report.attempts.len(), 2);
        for (index, attempt) in report.attempts.iter().enumerate() {
            assert_eq!(attempt.run_id, "matrix-run");
            assert_eq!(attempt.attempt_id, index as u32 + 1);
            assert_eq!(attempt.trace_source_run_id.as_deref(), Some("source-run"));
            assert_eq!(
                attempt.trace_source_attempt_id.as_deref(),
                Some(if index == 0 {
                    "source-attempt-1"
                } else {
                    "source-attempt-2"
                })
            );
            assert_eq!(attempt.trace_status, TraceEvidenceStatus::Passed);
            assert!(attempt
                .trace_hash
                .as_deref()
                .is_some_and(|hash| hash.starts_with("sha256:")));
            assert!(attempt
                .trace_contract_hash
                .as_deref()
                .is_some_and(|hash| hash.starts_with("sha256:")));
            assert!(attempt
                .trace_report_hash
                .as_deref()
                .is_some_and(|hash| hash.starts_with("sha256:")));
        }
        let json = serde_json::to_string(&report).unwrap();
        assert!(!json.contains("raw tool output"));
    }

    #[test]
    fn failed_trace_assertion_fails_the_benchmark_attempt() {
        let mut benchmark = suite();
        benchmark.challenges[0].trace_fixture = Some(trace_fixture("unexpected.tool"));
        let report = run_matrix(
            &benchmark,
            &BenchmarkPolicy {
                attempts: 1,
                max_parallelism: 1,
                seed: 0,
                global_token_budget: None,
                global_cost_budget_micros: None,
                mode: BenchmarkMode::Static,
            },
            "matrix-run",
            "commit",
            &TraceFixtureBenchmarkExecutor,
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(report.attempts[0].outcome, AttemptOutcome::Failed);
        assert_eq!(report.attempts[0].trace_status, TraceEvidenceStatus::Failed);
        assert_eq!(report.metrics["c:m:a"].passed, 0);
    }

    #[test]
    fn missing_attempt_cassette_is_unavailable_and_never_reused() {
        let mut benchmark = suite();
        let mut fixture = trace_fixture("observed.tool");
        fixture
            .observations
            .retain(|observation| observation.attempt_number != 2);
        benchmark.challenges[0].trace_fixture = Some(fixture);
        let report = run_matrix(
            &benchmark,
            &BenchmarkPolicy {
                attempts: 2,
                max_parallelism: 1,
                seed: 0,
                global_token_budget: None,
                global_cost_budget_micros: None,
                mode: BenchmarkMode::Deterministic,
            },
            "matrix-run",
            "commit",
            &TraceFixtureBenchmarkExecutor,
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(report.attempts[0].outcome, AttemptOutcome::Passed);
        assert_eq!(report.attempts[1].outcome, AttemptOutcome::Unavailable);
        assert_eq!(
            report.attempts[1].trace_reason_code.as_deref(),
            Some("trace_observation_missing")
        );
    }

    #[test]
    fn matrix_assigns_distinct_attempts_before_dispatch_even_when_seeds_repeat() {
        type Dispatch = (String, u32, u16, u64, String);
        #[derive(Default)]
        struct Recorder(std::cell::RefCell<Vec<Dispatch>>);
        impl BenchmarkExecutor for Recorder {
            fn execute_attempt(&self, context: BenchmarkAttemptContext<'_>) -> AttemptResult {
                assert_eq!(context.mode, BenchmarkMode::Deterministic);
                self.0.borrow_mut().push((
                    context.run_id.to_owned(),
                    context.attempt_id,
                    context.number,
                    context.seed,
                    context.challenge.id.clone(),
                ));
                result(AttemptOutcome::Unavailable, 0, 0)
            }

            fn execute(
                &self,
                _: &BenchmarkChallenge,
                _: &ModelProfile,
                _: &AgentProfile,
                _: u64,
            ) -> AttemptResult {
                panic!("run_matrix must pass the attempt context")
            }
        }
        let mut benchmark = suite();
        let mut another = benchmark.challenges[0].clone();
        another.id = "other".into();
        benchmark.challenges.push(another);
        let executor = Recorder::default();
        let policy = BenchmarkPolicy {
            attempts: 2,
            max_parallelism: 1,
            seed: u64::MAX,
            global_token_budget: None,
            global_cost_budget_micros: None,
            mode: BenchmarkMode::Deterministic,
        };
        for run in ["one", "two"] {
            run_matrix(
                &benchmark,
                &policy,
                run,
                "commit",
                &executor,
                &BTreeMap::new(),
            )
            .unwrap();
            assert_eq!(
                executor.0.take(),
                vec![
                    (run.into(), 1, 1, u64::MAX, "c".into()),
                    (run.into(), 2, 2, 0, "c".into()),
                    (run.into(), 3, 1, u64::MAX, "other".into()),
                    (run.into(), 4, 2, 0, "other".into()),
                ]
            );
        }
    }

    #[test]
    fn matrix_runs_profiles_and_attempts_with_bounded_policy() {
        let mut benchmark = suite();
        benchmark.challenges[0].trace_fixture = Some(trace_fixture("observed.tool"));
        let report = run_matrix(
            &benchmark,
            &BenchmarkPolicy {
                attempts: 3,
                max_parallelism: 2,
                seed: 7,
                global_token_budget: None,
                global_cost_budget_micros: None,
                mode: BenchmarkMode::Deterministic,
            },
            "run",
            "commit",
            &TraceFixtureBenchmarkExecutor,
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(report.metrics["c:m:a"].attempts, 3);
        assert_eq!(report.metrics["c:m:a"].pass_rate_millis, 1000);
        assert_eq!(report.comparisons["c:m:a"].verdict, ComparisonVerdict::New);
        assert_eq!(report.suite_hash.len(), 71);
        assert_eq!(report.policy_hash.len(), 71);
        assert_eq!(
            report.model_profile_hashes,
            vec![format!("sha256:{}", "a".repeat(64))]
        );
        assert!(!report.holdout_evaluation);
        assert!(report.canonical_hash().is_ok());
    }

    #[test]
    fn matrix_rejects_baseline_from_a_different_evaluation_policy() {
        let benchmark = suite();
        let policy = BenchmarkPolicy {
            attempts: 1,
            max_parallelism: 1,
            seed: 7,
            global_token_budget: None,
            global_cost_budget_micros: None,
            mode: BenchmarkMode::Deterministic,
        };
        let baseline = Baseline {
            id: "baseline".into(),
            suite_version: benchmark.version.clone(),
            suite_hash: format!("sha256:{}", benchmark.canonical_hash().unwrap()),
            policy_hash: "sha256:0000000000000000000000000000000000000000000000000000000000000000"
                .into(),
            challenge_id: "c".into(),
            model_profile_hash: "a".repeat(64),
            agent_profile_hash: "b".repeat(64),
            metrics: Metrics {
                attempts: 1,
                ..Metrics::default()
            },
            source_commit: "commit".into(),
            revision: 1,
        };
        let baselines = BTreeMap::from([("c:m:a".into(), baseline)]);
        assert!(matches!(
            run_matrix(&benchmark, &policy, "run", "commit", &DeterministicBenchmarkExecutor, &baselines),
            Err(BenchmarkValidationError::InvalidField(reason)) if reason == "incompatible_baseline"
        ));
    }

    #[test]
    fn fixture_declaration_without_observed_trace_cannot_pass() {
        let mut benchmark = suite();
        benchmark.challenges[0].fixture_ref = "fixture:echo-v1".into();
        let report = run_matrix(
            &benchmark,
            &BenchmarkPolicy {
                attempts: 1,
                max_parallelism: 1,
                seed: 9,
                global_token_budget: None,
                global_cost_budget_micros: None,
                mode: BenchmarkMode::Deterministic,
            },
            "run",
            "commit",
            &FixtureToolBenchmarkExecutor,
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(report.metrics["c:m:a"].completed, 0);
        assert_eq!(report.metrics["c:m:a"].passed, 0);
        assert_eq!(
            report.attempts[0].trace_status,
            TraceEvidenceStatus::Unavailable
        );
    }

    #[test]
    fn unavailable_matrix_is_blocked_and_never_passes() {
        let report = run_matrix(
            &suite(),
            &BenchmarkPolicy {
                attempts: 3,
                max_parallelism: 1,
                seed: 0,
                global_token_budget: None,
                global_cost_budget_micros: None,
                mode: BenchmarkMode::Real,
            },
            "run",
            "commit",
            &UnavailableBenchmarkExecutor,
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(
            report.comparisons["c:m:a"].verdict,
            ComparisonVerdict::Blocked
        );
    }

    #[tokio::test]
    async fn local_executor_rejects_multiple_model_profiles_before_inference() {
        let mut benchmark = suite();
        benchmark.challenges[0].synthetic_only = false;
        benchmark.challenges[0].timeout_ms = 300_000;
        benchmark.challenges[0].success_evaluator = format!("sha256:{}", "0".repeat(64));
        let mut second_model = benchmark.model_profiles[0].clone();
        second_model.id = "m2".into();
        second_model.content_hash = "c".repeat(64);
        benchmark.model_profiles.push(second_model);
        let error = run_local_model_matrix(
            &benchmark,
            &BenchmarkPolicy {
                attempts: 1,
                max_parallelism: 1,
                seed: 0,
                global_token_budget: None,
                global_cost_budget_micros: None,
                mode: BenchmarkMode::Real,
            },
            "run",
            "commit",
            1,
            "managed-local-model",
            &BTreeMap::new(),
        )
        .await
        .unwrap_err();
        assert_eq!(
            error,
            BenchmarkValidationError::InvalidField("local_model_profile_count".into())
        );
    }
}
