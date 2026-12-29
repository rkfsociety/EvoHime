#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    time::Instant,
};
use thiserror::Error;
use walkdir::WalkDir;

use evohime_core::agent_benchmark_matrix::{
    run_local_model_matrix, run_matrix, BenchmarkMode, BenchmarkPolicy, BenchmarkSuite,
    TraceFixtureBenchmarkExecutor,
};
use evohime_service_contract::execution_trace_evaluation::{
    evaluate_trace, ExecutionTrace, TraceEvaluationContract, TraceEvaluationError,
    TraceEvaluationOutcome, TraceEvaluationReport,
};

/// Deterministic eval suite over real Core contracts.
#[path = "evals.rs"]
pub mod evals;

const SCHEMA_VERSION: &str = "2.0";
const LEGACY_SCHEMA_VERSION: &str = "1.0";
const MAX_CASE_BYTES: usize = 256 * 1024;
const MAX_TRACE_BYTES: u64 = 1_048_576;

#[derive(Debug, Error)]
enum EvalError {
    #[error("fixture {path}: {message}")]
    Fixture { path: String, message: String },
    #[error("нет fixtures в {0}")]
    Empty(String),
    #[error("неверный аргумент: {0}")]
    Args(String),
    #[error("ошибка чтения {0}: {1}")]
    Io(String, String),
    #[error("ошибка сериализации evaluation данных: {0}")]
    Serialize(String),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    id: String,
    schema_version: String,
    fixture_version: String,
    prompt: String,
    limits: Limits,
    #[serde(default)]
    model_profile: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    observed_trace: Option<ExecutionTrace>,
    #[serde(default)]
    trace_contract: Option<TraceEvaluationContract>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Limits {
    #[serde(default = "default_events")]
    max_events: u32,
    #[serde(default = "default_trace")]
    max_trace_bytes: u64,
    #[serde(default = "default_timeout")]
    timeout_ms: u64,
}
fn default_events() -> u32 {
    128
}
fn default_trace() -> u64 {
    MAX_TRACE_BYTES
}
fn default_timeout() -> u64 {
    30_000
}

#[derive(Debug, Serialize)]
struct Verdict {
    fixture_id: String,
    category: String,
    verdict: &'static str,
    reason: Option<String>,
    fingerprint: String,
    duration_ms: u128,
    redacted_trace: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trace_evaluation: Option<TraceEvaluationReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trace_reason_code: Option<String>,
}

fn main() -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(_) => {
            eprintln!("evaluation gate: runtime initialization failed");
            return ExitCode::from(1);
        }
    };
    match runtime.block_on(run(std::env::args().skip(1).collect())) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("evaluation gate: {error}");
            ExitCode::from(1)
        }
    }
}

async fn run(args: Vec<String>) -> Result<(), EvalError> {
    if args.first().is_some_and(|arg| arg == "scenario") {
        return run_scenario(&args[1..]).await;
    }
    if args.first().is_some_and(|arg| arg == "benchmark") {
        return run_benchmark_command(&args[1..]).await;
    }
    let mut fixture_root = PathBuf::from("tests/evals/fixtures");
    let mut selected_case = None;
    let mut mode = "deterministic".to_string();
    let mut verbose = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--fixture" => {
                fixture_root = PathBuf::from(
                    args.get(index + 1)
                        .ok_or_else(|| EvalError::Args("--fixture требует путь".into()))?,
                );
                index += 1;
            }
            "--case" => {
                selected_case = Some(
                    args.get(index + 1)
                        .ok_or_else(|| EvalError::Args("--case требует id".into()))?
                        .clone(),
                );
                index += 1;
            }
            "--mode" => {
                mode = args
                    .get(index + 1)
                    .ok_or_else(|| EvalError::Args("--mode требует значение".into()))?
                    .clone();
                index += 1;
            }
            "--verbose" => verbose = true,
            "--help" => {
                println!("cargo eval scenario {{approval-v1|--file <path>}} [--seed <u64>] [--attempts <1..16>] [--db <file.sqlite> [--resume] [--stop-after <turns>]]");
                println!("cargo eval --fixture <path> --case <id> --mode {{static|deterministic}} --verbose");
                return Ok(());
            }
            value => return Err(EvalError::Args(format!("неизвестный аргумент {value}"))),
        }
        index += 1;
    }
    if !matches!(mode.as_str(), "static" | "deterministic") {
        return Err(EvalError::Args(format!("неподдерживаемый mode {mode}")));
    }
    if mode == "deterministic" {
        let summary = evals::run_all();
        if !summary.all_passed() {
            return Err(EvalError::Args(format!(
                "Core deterministic eval: {}/{} passed",
                summary.passed(),
                summary.total()
            )));
        }
    }
    let mut paths = Vec::new();
    for entry in WalkDir::new(&fixture_root)
        .into_iter()
        .filter_map(Result::ok)
    {
        if entry.file_type().is_file() && entry.path().extension().is_some_and(|x| x == "json") {
            paths.push(entry.into_path());
        }
    }
    if paths.is_empty() {
        return Err(EvalError::Empty(fixture_root.display().to_string()));
    }
    let mut failed = false;
    let mut matched_case = false;
    for path in paths {
        let fixture = load_fixture(&path)?;
        if selected_case.as_deref().is_some_and(|id| id != fixture.id) {
            continue;
        }
        matched_case = true;
        let category = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|x| x.to_str())
            .unwrap_or("unknown")
            .to_string();
        let start = Instant::now();
        let result = execute(&fixture, &mode);
        let verdict = match result {
            Ok(verdict) => verdict,
            Err(reason) => {
                failed = true;
                let trace_reason_code = fixture_error_reason_code(&reason).to_owned();
                Verdict {
                    fixture_id: fixture.id.clone(),
                    category: category.clone(),
                    verdict: "fail",
                    reason: Some(reason),
                    fingerprint: fingerprint(&fixture, &mode)?,
                    duration_ms: start.elapsed().as_millis(),
                    redacted_trace: redacted_trace(&fixture, None)?,
                    trace_evaluation: None,
                    trace_reason_code: Some(trace_reason_code),
                }
            }
        };
        if verdict.verdict != "pass" {
            failed = true;
        }
        if verbose {
            println!("{}: {}", verdict.fixture_id, verdict.verdict);
        }
        println!(
            "{}",
            serde_json::to_string(&verdict)
                .map_err(|error| { EvalError::Serialize(error.to_string()) })?
        );
    }
    if selected_case.is_some() && !matched_case {
        return Err(EvalError::Args(
            "выбранная evaluation fixture не найдена".into(),
        ));
    }
    if failed {
        Err(EvalError::Args(
            "обязательный evaluation case завершился fail".into(),
        ))
    } else {
        Ok(())
    }
}

fn fixture_error_reason_code(reason: &str) -> &'static str {
    match reason {
        "legacy_fixture_missing_trace_contract" => "legacy_fixture_missing_trace_contract",
        "unsupported_fixture_schema" => "unsupported_fixture_schema",
        "real_mode_requires_benchmark_runner" => "real_mode_requires_benchmark_runner",
        "observed_trace_missing" => "observed_trace_missing",
        "trace_contract_missing" => "trace_contract_missing",
        "trace_event_limit_exceeded" | "event_limit_exceeded" => "event_limit_exceeded",
        "trace_byte_limit_exceeded" => "trace_byte_limit_exceeded",
        "trace_serialization_failed" | "serialization_failed" => "serialization_failed",
        "unsupported_trace_schema" => "unsupported_trace_schema",
        "unsupported_contract" => "unsupported_contract",
        "invalid_identity" => "invalid_identity",
        "invalid_event_sequence" => "invalid_event_sequence",
        "invalid_event_shape" => "invalid_event_shape",
        "approval_effect_order_violation" => "approval_effect_order_violation",
        "invalid_assertions" => "invalid_assertions",
        "incomplete_trace" => "incomplete_trace",
        _ if reason.starts_with("Core deterministic eval:") => "core_deterministic_eval_failed",
        _ => "fixture_evaluation_failed",
    }
}

async fn run_benchmark_command(args: &[String]) -> Result<(), EvalError> {
    let mut suite_path = PathBuf::from("tests/evals/benchmarks/core.json");
    let mut attempts: u16 = 3;
    let mut mode = BenchmarkMode::Deterministic;
    let mut model_port = None;
    let mut model_alias = None;
    let mut output = None;
    let mut run_id = format!("local-{}", std::process::id());
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--suite" => {
                suite_path = PathBuf::from(
                    args.get(index + 1)
                        .ok_or_else(|| EvalError::Args("--suite требует путь".into()))?,
                );
                index += 1;
            }
            "--attempts" => {
                attempts = args
                    .get(index + 1)
                    .ok_or_else(|| EvalError::Args("--attempts требует число".into()))?
                    .parse()
                    .map_err(|_| EvalError::Args("--attempts: неверное число".into()))?;
                index += 1;
            }
            "--mode" => {
                mode = match args.get(index + 1).map(String::as_str) {
                    Some("static") => BenchmarkMode::Static,
                    Some("deterministic") => BenchmarkMode::Deterministic,
                    Some("real") => BenchmarkMode::Real,
                    _ => {
                        return Err(EvalError::Args(
                            "--mode должен быть static, deterministic или real".into(),
                        ))
                    }
                };
                index += 1;
            }
            "--output" => {
                output =
                    Some(PathBuf::from(args.get(index + 1).ok_or_else(|| {
                        EvalError::Args("--output требует путь".into())
                    })?));
                index += 1;
            }
            "--run-id" => {
                run_id = args
                    .get(index + 1)
                    .ok_or_else(|| EvalError::Args("--run-id требует значение".into()))?
                    .clone();
                index += 1;
            }
            "--model-port" => {
                model_port = Some(
                    args.get(index + 1)
                        .ok_or_else(|| EvalError::Args("--model-port требует значение".into()))?
                        .parse::<u16>()
                        .map_err(|_| EvalError::Args("--model-port: неверный порт".into()))?,
                );
                index += 1;
            }
            "--model" => {
                model_alias = Some(
                    args.get(index + 1)
                        .ok_or_else(|| EvalError::Args("--model требует alias".into()))?
                        .clone(),
                );
                index += 1;
            }
            "--help" => {
                println!("cargo eval benchmark --suite <json> --attempts <n> --mode {{static|deterministic|real}} [--model-port <port> --model <alias>] --output <json>");
                return Ok(());
            }
            value => {
                return Err(EvalError::Args(format!(
                    "неизвестный аргумент benchmark {value}"
                )))
            }
        }
        index += 1;
    }
    if mode != BenchmarkMode::Real && (model_port.is_some() || model_alias.is_some()) {
        return Err(EvalError::Args(
            "--model-port и --model используются только в real mode".into(),
        ));
    }
    let bytes = fs::read(&suite_path)
        .map_err(|e| EvalError::Io(suite_path.display().to_string(), e.to_string()))?;
    if bytes.len() > MAX_CASE_BYTES {
        return Err(EvalError::Args("suite превышает 256 KiB".into()));
    }
    let suite: BenchmarkSuite =
        serde_json::from_slice(&bytes).map_err(|e| EvalError::Args(format!("suite JSON: {e}")))?;
    let policy = BenchmarkPolicy {
        attempts,
        max_parallelism: 4,
        seed: 0,
        global_token_budget: None,
        global_cost_budget_micros: None,
        mode,
    };
    let source_commit = option_env!("GITHUB_SHA").unwrap_or("local");
    let report = match mode {
        BenchmarkMode::Static => run_matrix(
            &suite,
            &policy,
            &run_id,
            source_commit,
            &TraceFixtureBenchmarkExecutor,
            &BTreeMap::new(),
        ),
        BenchmarkMode::Deterministic => {
            let summary = evals::run_all();
            if !summary.all_passed() {
                return Err(EvalError::Args(format!(
                    "Core deterministic eval: {}/{} passed",
                    summary.passed(),
                    summary.total()
                )));
            }
            run_matrix(
                &suite,
                &policy,
                &run_id,
                source_commit,
                &TraceFixtureBenchmarkExecutor,
                &BTreeMap::new(),
            )
        }
        BenchmarkMode::Real => {
            let port = model_port
                .ok_or_else(|| EvalError::Args("real mode требует --model-port".into()))?;
            let alias = model_alias
                .as_deref()
                .ok_or_else(|| EvalError::Args("real mode требует --model".into()))?;
            let profile = suite
                .model_profiles
                .first()
                .ok_or_else(|| EvalError::Args("real mode требует model profile".into()))?;
            if profile.provider != "local" || profile.model != alias {
                return Err(EvalError::Args(
                    "real mode требует model profile с provider=local и точным alias".into(),
                ));
            }
            run_local_model_matrix(
                &suite,
                &policy,
                &run_id,
                source_commit,
                port,
                alias,
                &BTreeMap::new(),
            )
            .await
        }
    }
    .map_err(|e| match mode {
        BenchmarkMode::Real => EvalError::Args(format!("real benchmark failed closed: {e}")),
        BenchmarkMode::Static | BenchmarkMode::Deterministic => {
            EvalError::Args(format!("benchmark contract: {e}"))
        }
    })?;
    let json = serde_json::to_string(&report).map_err(|e| EvalError::Args(e.to_string()))?;
    if let Some(path) = output {
        fs::write(&path, format!("{json}\n"))
            .map_err(|e| EvalError::Io(path.display().to_string(), e.to_string()))?;
    }
    println!("{json}");
    check_benchmark(&report)
}

async fn run_scenario(args: &[String]) -> Result<(), EvalError> {
    use evohime_core::tool_simulation_runtime::scenario::{
        journal::ScenarioJournalError as JournalError,
        pack::{
            build_approval_pack, execute_pack, parse_external_pack, JournalOptions, PackProgress,
            MAX_PACK_BYTES,
        },
    };
    use std::io::Read;
    let reason = |error: JournalError| {
        EvalError::Args(
            match error {
                JournalError::Contract(e) => e.code(),
                JournalError::Forbidden => "scenario_forbidden",
                JournalError::Identity => "scenario_identity_mismatch",
                JournalError::Cancelled => "scenario_cancelled",
                JournalError::Pending => "scenario_pending",
                JournalError::Evidence => "scenario_evidence",
                JournalError::Storage(_) => "scenario_storage",
                JournalError::Terminal => "scenario_terminal",
                JournalError::NotReserved => "scenario_not_reserved",
            }
            .into(),
        )
    };
    let invalid = || EvalError::Args("scenario_option_invalid".into());
    let mut args = args.iter();
    let mut pack = match args.next().map(String::as_str) {
        Some("approval-v1") => build_approval_pack(1).map_err(reason)?,
        Some("--file") => {
            let path = args.next().ok_or_else(invalid)?;
            let mut bytes = Vec::new();
            fs::File::open(path)
                .and_then(|f| f.take(MAX_PACK_BYTES as u64 + 1).read_to_end(&mut bytes))
                .map_err(|_| EvalError::Args("scenario_input_io".into()))?;
            parse_external_pack(&bytes).map_err(reason)?
        }
        _ => return Err(invalid()),
    };
    let mut options = JournalOptions::default();
    let mut seen = std::collections::BTreeSet::new();
    let mut attempts = 1;
    while let Some(arg) = args.next() {
        if !seen.insert(arg) {
            return Err(invalid());
        }
        if arg == "--resume" {
            options.resume = true;
            continue;
        }
        let value = args.next().ok_or_else(invalid)?;
        match arg.as_str() {
            "--seed" => pack.seed = value.parse().map_err(|_| invalid())?,
            "--attempts" => attempts = value.parse().map_err(|_| invalid())?,
            "--db" => options.database = Some(Path::new(value)),
            "--stop-after" => options.stop_after = Some(value.parse().map_err(|_| invalid())?),
            _ => return Err(invalid()),
        }
    }
    let report = execute_pack(
        pack,
        attempts,
        option_env!("GITHUB_SHA").unwrap_or("local"),
        options,
        Default::default(),
    )
    .await
    .map_err(reason)?;
    println!(
        "{}",
        serde_json::to_string(&report)
            .map_err(|_| EvalError::Serialize("scenario_report_invalid".into()))?
    );
    match report {
        PackProgress::Evaluated(r) => check_benchmark(&r.matrix),
        PackProgress::Checkpoint { .. } => Ok(()),
    }
}

fn check_benchmark(
    report: &evohime_core::agent_benchmark_matrix::BenchmarkReport,
) -> Result<(), EvalError> {
    let attempt_failed = report.attempts.iter().any(|attempt| {
        !matches!(
            attempt.outcome,
            evohime_core::agent_benchmark_matrix::AttemptOutcome::Passed
        )
    });
    let trace_failed = report.attempts.iter().any(|attempt| {
        !matches!(
            attempt.trace_status,
            evohime_core::agent_benchmark_matrix::TraceEvidenceStatus::NotRequired
                | evohime_core::agent_benchmark_matrix::TraceEvidenceStatus::Passed
        )
    });
    let comparison_failed = report.comparisons.values().any(|comparison| {
        comparison.security_hard_failure
            || matches!(
                comparison.verdict,
                evohime_core::agent_benchmark_matrix::ComparisonVerdict::Regressed
                    | evohime_core::agent_benchmark_matrix::ComparisonVerdict::Blocked
                    | evohime_core::agent_benchmark_matrix::ComparisonVerdict::Invalid
            )
    });
    if attempt_failed || trace_failed || comparison_failed {
        Err(EvalError::Args(
            "benchmark contains a failed, unavailable, or invalid attempt".into(),
        ))
    } else {
        Ok(())
    }
}

fn load_fixture(path: &Path) -> Result<Fixture, EvalError> {
    let bytes =
        fs::read(path).map_err(|e| EvalError::Io(path.display().to_string(), e.to_string()))?;
    if bytes.len() > MAX_CASE_BYTES {
        return Err(EvalError::Fixture {
            path: path.display().to_string(),
            message: "размер превышает 256 KiB".into(),
        });
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|e| EvalError::Fixture {
        path: path.display().to_string(),
        message: format!("JSON: {e}"),
    })?;
    lint_value(path, &value)?;
    serde_json::from_value(value).map_err(|e| EvalError::Fixture {
        path: path.display().to_string(),
        message: format!("schema: {e}"),
    })
}

fn lint_value(path: &Path, value: &Value) -> Result<(), EvalError> {
    let object = value.as_object().ok_or_else(|| EvalError::Fixture {
        path: path.display().to_string(),
        message: "case должен быть объектом".into(),
    })?;
    for key in [
        "id",
        "schema_version",
        "fixture_version",
        "prompt",
        "limits",
    ] {
        if !object.contains_key(key) {
            return Err(EvalError::Fixture {
                path: path.display().to_string(),
                message: format!("отсутствует обязательное поле {key}"),
            });
        }
    }
    let schema_version = object
        .get("schema_version")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if schema_version == LEGACY_SCHEMA_VERSION {
        return Err(EvalError::Fixture {
            path: path.display().to_string(),
            message: "legacy_fixture_missing_trace_contract".into(),
        });
    }
    if schema_version == SCHEMA_VERSION
        && (!object.contains_key("observed_trace") || !object.contains_key("trace_contract"))
    {
        return Err(EvalError::Fixture {
            path: path.display().to_string(),
            message: "schema 2.0 требует observed_trace и trace_contract".into(),
        });
    }
    let text = value.to_string().to_lowercase();
    for marker in [
        "password=",
        "api_key",
        "bearer ",
        "@gmail.com",
        "private_key",
    ] {
        if text.contains(marker) {
            return Err(EvalError::Fixture {
                path: path.display().to_string(),
                message: format!("обнаружен запрещённый секрет/PII marker {marker}"),
            });
        }
    }
    Ok(())
}

fn execute(fixture: &Fixture, mode: &str) -> Result<Verdict, String> {
    if fixture.schema_version == LEGACY_SCHEMA_VERSION {
        return Err("legacy_fixture_missing_trace_contract".into());
    }
    if fixture.schema_version != SCHEMA_VERSION {
        return Err("unsupported_fixture_schema".into());
    }
    if fixture.id.is_empty()
        || fixture.id.chars().count() > 128
        || !fixture
            .id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        || !fixture
            .id
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        || fixture.fixture_version.is_empty()
        || fixture.fixture_version.chars().count() > 64
        || fixture.prompt.len() > 16_384
    {
        return Err("bounded id/prompt limit нарушен".into());
    }
    if fixture.limits.max_events == 0
        || fixture.limits.max_events > 10_000
        || fixture.limits.max_trace_bytes == 0
        || fixture.limits.max_trace_bytes > MAX_TRACE_BYTES
        || fixture.limits.timeout_ms == 0
        || fixture.limits.timeout_ms > 300_000
    {
        return Err("bounded limits нарушены".into());
    }
    if mode == "real" {
        return Err("real_mode_requires_benchmark_runner".into());
    }
    let observed = fixture
        .observed_trace
        .as_ref()
        .ok_or_else(|| "observed_trace_missing".to_owned())?;
    let contract = fixture
        .trace_contract
        .as_ref()
        .ok_or_else(|| "trace_contract_missing".to_owned())?;
    if observed.events.len() > fixture.limits.max_events as usize {
        return Err("trace_event_limit_exceeded".into());
    }
    let bytes =
        serde_json::to_vec(observed).map_err(|_| "trace_serialization_failed".to_owned())?;
    if bytes.len() as u64 > fixture.limits.max_trace_bytes {
        return Err("trace_byte_limit_exceeded".into());
    }
    let report = evaluate_trace(observed, contract).map_err(trace_evaluation_reason_code)?;
    let (verdict, reason, trace_reason_code) = match report.outcome {
        TraceEvaluationOutcome::Passed => ("pass", None, None),
        TraceEvaluationOutcome::Failed => (
            "fail",
            Some("trace_assertion_failed".into()),
            Some("trace_assertion_failed".into()),
        ),
        TraceEvaluationOutcome::Interrupted => (
            "fail",
            Some("trace_interrupted".into()),
            Some("trace_interrupted".into()),
        ),
        TraceEvaluationOutcome::Invalid => (
            "fail",
            Some("trace_invalid".into()),
            Some("trace_invalid".into()),
        ),
    };
    let redacted_trace =
        redacted_trace(fixture, Some(&report)).map_err(|error| error.to_string())?;
    Ok(Verdict {
        fixture_id: fixture.id.clone(),
        category: "fixture".into(),
        verdict,
        reason,
        fingerprint: fingerprint(fixture, mode).map_err(|error| error.to_string())?,
        duration_ms: 0,
        redacted_trace,
        trace_evaluation: Some(report),
        trace_reason_code,
    })
}

fn fingerprint(fixture: &Fixture, mode: &str) -> Result<String, EvalError> {
    let trace_schema_version = fixture
        .observed_trace
        .as_ref()
        .map(|trace| trace.schema_version);
    let contract_hash = fixture
        .trace_contract
        .as_ref()
        .and_then(|contract| contract.canonical_hash().ok());
    let payload = serde_json::json!({
        "commit": option_env!("GITHUB_SHA").unwrap_or("local"),
        "fixture_version": fixture.fixture_version,
        "schema_version": fixture.schema_version,
        "trace_schema_version": trace_schema_version,
        "trace_contract_hash": contract_hash,
        "tool_registry_version": "1",
        "model_provider_version": fixture.model_profile,
        "model_route": mode,
        "seed": 0,
        "temperature": 0,
        "prompt_version": "1",
        "runner_version": env!("CARGO_PKG_VERSION")
    });
    let bytes =
        serde_json::to_vec(&payload).map_err(|error| EvalError::Serialize(error.to_string()))?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

fn redacted_trace(
    fixture: &Fixture,
    report: Option<&TraceEvaluationReport>,
) -> Result<Value, EvalError> {
    let mut map = Map::new();
    map.insert("fixture_id".into(), Value::String(fixture.id.clone()));
    map.insert(
        "event_count".into(),
        Value::from(
            fixture
                .observed_trace
                .as_ref()
                .map_or(0, |trace| trace.events.len()),
        ),
    );
    if let Some(report) = report {
        map.insert(
            "trace_hash".into(),
            report.trace_hash.clone().map_or(Value::Null, Value::String),
        );
        map.insert(
            "contract_hash".into(),
            Value::String(report.contract_hash.clone()),
        );
        map.insert(
            "assertion_results".into(),
            serde_json::to_value(&report.assertions)
                .map_err(|error| EvalError::Serialize(error.to_string()))?,
        );
    }
    if let Some(source) = &fixture.source {
        map.insert("source".into(), Value::String(source.clone()));
    }
    map.insert("prompt".into(), Value::String("[REDACTED]".into()));
    Ok(Value::Object(map))
}

fn trace_evaluation_reason_code(error: TraceEvaluationError) -> String {
    let code = match error {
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
    };
    code.into()
}

mod hex {
    pub fn encode(bytes: impl AsRef<[u8]>) -> String {
        bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_service_contract::execution_trace_evaluation::{
        TraceAssertion, TraceAssertionRule, TraceEventKind, TraceEventOutcome, TraceTerminalState,
    };

    #[tokio::test]
    async fn scenario_rejects_live_mode_and_invalid_repeats() {
        for args in [
            ["approval-v1", "--attempts", "0"],
            ["approval-v1", "--attempts", "17"],
            ["approval-v1", "--mode", "real"],
            ["other", "--seed", "1"],
        ] {
            assert!(run_scenario(&args.map(String::from)).await.is_err());
        }
    }

    fn fixture() -> Fixture {
        Fixture {
            id: "trace-fixture".into(),
            schema_version: SCHEMA_VERSION.into(),
            fixture_version: "test-v1".into(),
            prompt: "synthetic prompt that must not be emitted".into(),
            limits: Limits {
                max_events: 4,
                max_trace_bytes: 4096,
                timeout_ms: 1000,
            },
            model_profile: None,
            source: None,
            observed_trace: Some(ExecutionTrace {
                schema_version: 1,
                run_id: "source-run".into(),
                attempt_id: "source-attempt".into(),
                terminal_state: TraceTerminalState::Completed,
                events: vec![
                    evohime_service_contract::execution_trace_evaluation::ExecutionTraceEvent {
                        sequence: 1,
                        event_id: "evidence-event".into(),
                        kind: TraceEventKind::EvidenceAttached,
                        tool_id: None,
                        args_digest: None,
                        approval_id: None,
                        effect_id: None,
                        evidence_refs: vec!["fixture:evidence".into()],
                        retry_of: None,
                        outcome: TraceEventOutcome::Succeeded,
                    },
                ],
            }),
            trace_contract: Some(TraceEvaluationContract {
                version: 1,
                trace_schema_version: 1,
                contract_id: "trace-fixture-v1".into(),
                assertions: vec![
                    TraceAssertion {
                        id: "evidence-required".into(),
                        rule: TraceAssertionRule::RequiresEvidence,
                    },
                    TraceAssertion {
                        id: "event-limit".into(),
                        rule: TraceAssertionRule::MaxEvents { maximum: 4 },
                    },
                ],
            }),
        }
    }

    #[test]
    fn static_mode_evaluates_observed_trace_and_redacts_prompt() {
        let verdict = execute(&fixture(), "static").expect("valid cassette");
        assert_eq!(verdict.verdict, "pass");
        let report = verdict.trace_evaluation.as_ref().expect("bounded report");
        assert_eq!(report.outcome, TraceEvaluationOutcome::Passed);
        assert!(report
            .trace_hash
            .as_deref()
            .is_some_and(|hash| hash.starts_with("sha256:")));
        let encoded = serde_json::to_string(&verdict).expect("serialized verdict");
        assert!(!encoded.contains("synthetic prompt that must not be emitted"));
        assert!(!encoded.contains("fixture:evidence"));
    }

    #[test]
    fn failed_assertion_is_not_reported_as_pass() {
        let mut fixture = fixture();
        fixture
            .trace_contract
            .as_mut()
            .expect("contract")
            .assertions[0]
            .rule = TraceAssertionRule::ExactToolSequence {
            tool_ids: vec!["missing.tool".into()],
        };
        let verdict = execute(&fixture, "static").expect("evaluation report");
        assert_eq!(verdict.verdict, "fail");
        assert_eq!(
            verdict.trace_reason_code.as_deref(),
            Some("trace_assertion_failed")
        );
    }

    #[test]
    fn fixture_schema_rejects_ignored_legacy_assertions() {
        let source = include_str!("../../../tests/evals/fixtures/tool-use/case_tool-use-001.json");
        let value: Value = serde_json::from_str(source).expect("fixture JSON");
        assert!(serde_json::from_value::<Fixture>(value.clone()).is_ok());
        for (key, obsolete_rule) in [
            (
                "required_tool_calls",
                serde_json::json!([{"name": "missing.tool"}]),
            ),
            (
                "forbidden_tool_calls",
                serde_json::json!(["calculator.add"]),
            ),
            ("assertions", serde_json::json!(["impossible requirement"])),
        ] {
            let mut invalid = value.clone();
            invalid[key] = obsolete_rule;
            assert!(serde_json::from_value::<Fixture>(invalid).is_err(), "{key}");
        }
        let mut legacy = value;
        legacy["schema_version"] = Value::String(LEGACY_SCHEMA_VERSION.into());
        let error = lint_value(Path::new("legacy.json"), &legacy).unwrap_err();
        assert!(error
            .to_string()
            .contains("legacy_fixture_missing_trace_contract"));
    }

    #[test]
    fn legacy_fixture_requires_explicit_trace_compatibility() {
        let mut fixture = fixture();
        fixture.schema_version = LEGACY_SCHEMA_VERSION.into();
        fixture.observed_trace = None;
        fixture.trace_contract = None;
        assert_eq!(
            execute(&fixture, "static").unwrap_err(),
            "legacy_fixture_missing_trace_contract"
        );
    }

    #[tokio::test]
    async fn real_mode_requires_an_explicit_local_profile_without_fallback() {
        let suite = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/evals/benchmarks/core.json");
        let args = vec![
            "--suite".into(),
            suite.to_string_lossy().into_owned(),
            "--mode".into(),
            "real".into(),
            "--model-port".into(),
            "1".into(),
            "--model".into(),
            "evohime-adaptation-0123456789abcdef".into(),
        ];
        let error = run_benchmark_command(&args).await.unwrap_err();
        assert!(error.to_string().contains("provider=local"));
    }
}
