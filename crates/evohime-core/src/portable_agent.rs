//! Bounded agent coordination for embedded platform clients.
//!
//! Core owns the model/tool loop. Platform hosts supply only authorized tool
//! execution and safe diagnostic events. Remote writes still require the
//! platform's independent approval/publication boundary.

use crate::module_registry::ModuleRegistry;
use crate::portable_model_session::PortableModelSession;
use evohime_model_gateway::providers::{ChatMessage, ChatRequestOptions, ChatRole, ProviderError};
use evohime_model_gateway::tools::{ChatResult, LlmUsage, NativeToolCall, ToolSpec};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

#[path = "portable_read_coverage.rs"]
mod read_coverage;
use read_coverage::Coverage;

const MAX_SIGNATURE_BYTES: usize = 16 * 1024;
const MAX_RESULT_BYTES: usize = 32 * 1024;
/// Maximum Unicode characters requested in a portable GitHub remote file read.
pub const MAX_REMOTE_RANGE_CHARS: usize = 12_000;
/// Bound for JSON-encoded remote file text, leaving space for the result envelope.
pub const MAX_REMOTE_RANGE_TEXT_BYTES: usize = 24 * 1024;
const ERROR_RESERVE: usize = 4096;
fn read_window(prompt_tokens: u32) -> usize {
    match prompt_tokens {
        40_000.. => 16 * 1024,
        28_000.. => 32 * 1024,
        _ => 64 * 1024,
    }
}
const MAX_PARALLEL_READS: usize = 4;

/// Model and tool budget policy for a single task.
#[derive(Clone, Copy)]
pub struct TaskBudget {
    rounds: usize,
    calls: usize,
    output_bytes: usize,
    adaptive: bool,
    /// Maximum wall-clock time for the platform's enclosing task.
    pub seconds: u64,
}

impl TaskBudget {
    /// Starts small and expands only on observed progress, within the maximum profile.
    pub fn adaptive() -> Self {
        Self {
            adaptive: true,
            ..Self::from_profile(3)
        }
    }

    /// Scheduled leader shares fourteen tool-bearing rounds plus the final
    /// tool-free summary with explicitly reserved specialist requests.
    pub fn scheduled_hive() -> Self {
        Self {
            rounds: 14,
            ..Self::from_profile(0)
        }
    }

    /// One tool-free specialist analysis; the host obtains scoped evidence first.
    pub fn scheduled_hive_specialist() -> Self {
        Self {
            rounds: 1,
            calls: 1,
            ..Self::from_profile(0)
        }
    }

    /// Resolves four bounded profiles; existing profile indices remain valid.
    pub fn from_profile(profile: i32) -> Self {
        match profile {
            0 => Self {
                rounds: 15,
                calls: 50,
                output_bytes: 256 * 1024,
                adaptive: false,
                seconds: 1800,
            },
            1 => Self {
                rounds: 50,
                calls: 200,
                output_bytes: 1024 * 1024,
                adaptive: false,
                seconds: 3600,
            },
            2 => Self {
                rounds: 100,
                calls: 400,
                output_bytes: 2 * 1024 * 1024,
                adaptive: false,
                seconds: 7200,
            },
            3 => Self {
                rounds: 200,
                calls: 800,
                output_bytes: 4 * 1024 * 1024,
                adaptive: false,
                seconds: 10800,
            },
            _ => Self::from_profile(2),
        }
    }
}

/// Platform-specific execution of already authorized and advertised tools.
///
/// The coordinator never grants additional permissions. Hosts must check
/// their own scopes and may prepare remote write proposals, not publish them.
#[allow(async_fn_in_trait)]
pub trait PortableToolHost {
    /// Narrows the host-authorized snapshot for the current turn.
    fn current_tool_allowed(&self, _name: &str) -> bool {
        true
    }

    /// Preferred initial schemas, intersected with the authorized snapshot.
    fn preferred_tool_ids(&self) -> &'static [&'static str] {
        &[]
    }

    /// Reserve bounded auxiliary model requests and tool calls before any I/O.
    /// The remaining limits exclude the current round and all queued calls.
    /// Default hosts do not use auxiliary work. Reservations are charged even
    /// if admission/execution subsequently fails; actual request metrics stay separate.
    fn reserve_auxiliary_work(
        &mut self,
        _call: &NativeToolCall,
        _remaining_rounds: usize,
        _remaining_calls: usize,
        _overlaps: &dyn Fn(&Value) -> bool,
    ) -> Result<(usize, usize), &'static str> {
        Ok((0, 0))
    }

    /// Whether a successful identical read may be suppressed in this turn.
    fn repeatable_read(&self, name: &str) -> bool;

    /// Returns revision-validated observations recovered for this same task.
    fn recovered_read_outputs(&self) -> Vec<Value> {
        Vec::new()
    }

    /// Whether a read has no dependency on another call in the same batch.
    fn parallel_read(&self, _name: &str) -> bool {
        false
    }

    /// Whether this task requires a staged change before it can finish.
    fn expects_changes(&self) -> bool {
        false
    }

    /// Requests bounded, read-only Hive help for a stalled task when available.
    /// The host must retain its existing project and permission boundaries.
    async fn recover_with_hive(&mut self, _memory: &Value) -> Option<Result<String, &'static str>> {
        None
    }

    /// Executes a group of independent reads in input order. Hosts may overlap
    /// the I/O, but must return one result per input and never perform writes.
    async fn execute_reads(
        &mut self,
        calls: &[NativeToolCall],
        first: u64,
    ) -> Vec<Result<String, &'static str>> {
        let mut results = Vec::with_capacity(calls.len());
        for (index, call) in calls.iter().enumerate() {
            results.push(self.execute(call, first + index as u64).await);
        }
        results
    }

    /// Returns canonicalizable arguments for a repeatable read's turn-local identity.
    /// Hosts may normalize equivalent defaults or include a mutable resource revision.
    /// This value is never executed or exported.
    fn read_arguments(&self, call: &NativeToolCall) -> String {
        call.arguments.clone()
    }

    /// Revalidates mutable resources before a cached observation is reused.
    async fn validate_cached_read(
        &self,
        _call: &NativeToolCall,
        _output: &str,
    ) -> Result<(), &'static str> {
        Ok(())
    }

    /// Returns a truthful terminal report after a successful tool hands control
    /// back to the application. No further model requests or tools are executed.
    fn completion_after_tool(&self, _call: &NativeToolCall) -> Option<String> {
        None
    }

    /// Returns safe display metadata for an advertised tool, never its raw arguments.
    fn activity_detail(&self, call: &NativeToolCall) -> String {
        call.name.clone()
    }

    /// Executes one permitted call and returns its bounded observation.
    async fn execute(
        &mut self,
        call: &NativeToolCall,
        call_number: u64,
    ) -> Result<String, &'static str>;

    /// Whether this host needs a human-readable metrics footer in its result.
    /// Chat hosts with structured activity telemetry can keep the answer clean.
    fn include_text_metrics(&self) -> bool {
        true
    }

    /// Records a static diagnostic code and numeric metadata only.
    fn diagnostic(&self, event: &'static str, number: u64);
}

/// Model round interface shared by the coordinator and offline tests.
#[allow(async_fn_in_trait)]
pub trait PortableModelRound {
    /// Sends one model request and reports whether usage was saved.
    async fn chat(
        &mut self,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        options: ChatRequestOptions,
    ) -> Result<(ChatResult, bool), ProviderError>;
}

impl PortableModelRound for PortableModelSession {
    async fn chat(
        &mut self,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        options: ChatRequestOptions,
    ) -> Result<(ChatResult, bool), ProviderError> {
        PortableModelSession::chat(self, messages, tools, options).await
    }
}

/// Executes exactly one tool-free model round for a previously admitted image.
/// The caller must validate the exact route capability and verified user binding first.
/// No model-proposed action, reasoning preview or recovery loop is accepted.
///
/// # Errors
/// Rejects invalid image scope, provider errors or non-text/tool responses.
pub async fn analyze_image_once(
    provider: &mut impl PortableModelRound,
    messages: Vec<ChatMessage>,
    options: ChatRequestOptions,
    progress: &mut impl FnMut(&str, &str),
) -> Result<ChatResult, String> {
    let Some(last) = messages.last() else {
        return Err("Missing image message".into());
    };
    if last.role != ChatRole::User
        || last.images.len() != 1
        || messages[..messages.len() - 1]
            .iter()
            .any(|message| !message.images.is_empty())
    {
        return Err("Invalid image message scope".into());
    }
    progress("model", "");
    progress(
        "usage_start",
        &portable_context_projection(&messages, &[], false).to_string(),
    );
    let (mut result, saved) = provider
        .chat(&messages, &[], options)
        .await
        .map_err(|error| format!("Image analysis failed: {}", error.failure_code()))?;
    report_usage(progress, result.usage);
    if !saved {
        progress("usage_warning", "Не удалось записать расход в журнал ядра");
    }
    result.thinking = None;
    let (visible, leaked) = visible_provider_text(&result.content);
    if !result.tool_calls.is_empty()
        || leaked
        || visible.trim().is_empty()
        || ["<think>", "</think>", "<analysis>", "</analysis>"]
            .iter()
            .any(|marker| visible.contains(*marker))
    {
        return Err("Модель не вернула безопасный текстовый ответ на фото".into());
    }
    Ok(result)
}

/// Validates the complete native batch through the registered adapter module.
pub async fn validate_native_tool_batch(
    registry: &ModuleRegistry,
    ids: Vec<&str>,
) -> Result<(), String> {
    let result = registry
        .invoke(
            uuid::Uuid::new_v4().to_string(),
            "adapter.validate_tool_batch",
            json!({"ids": ids}),
            None,
            |permissions| {
                if permissions.len() == 1 && permissions[0] == "model.normalize" {
                    Ok(())
                } else {
                    Err("Unsupported adapter permission".into())
                }
            },
        )
        .await
        .map_err(|_| "Некорректные идентификаторы инструментов или модуль недоступен")?;
    if result["valid"] == true {
        Ok(())
    } else {
        Err("Модуль отклонил вызовы инструментов".into())
    }
}

fn report_usage(progress: &mut impl FnMut(&str, &str), usage: Option<LlmUsage>) {
    let value = serde_json::to_string(&usage).unwrap_or_else(|_| "null".to_owned());
    progress("usage", &value);
}

// DSML leaked as plain text is not an authenticated native tool call.
fn visible_provider_text(text: &str) -> (&str, bool) {
    let marker = [
        "<｜｜DSML｜｜",
        "</｜｜DSML｜｜",
        "<tool_call",
        "<tool_code",
        "<tool_use",
        "<function_calls",
        "<invoke",
        "```tool",
        "<|tool_call",
    ]
    .iter()
    .filter_map(|marker| text.find(*marker))
    .min();
    match marker {
        Some(index) => (&text[..index], true),
        None => {
            let trimmed = text.trim();
            let json_text = trimmed
                .strip_prefix("```json")
                .and_then(|s| s.trim().strip_suffix("```"))
                .unwrap_or(trimmed)
                .trim();
            if serde_json::from_str::<Value>(json_text).is_ok_and(|v| {
                v.get("tool_calls").is_some()
                    || v.get("tool_call").is_some()
                    || ((v.get("name").is_some() || v.get("tool").is_some())
                        && (v.get("arguments").is_some() || v.get("parameters").is_some()))
            }) {
                ("", true)
            } else {
                (text, false)
            }
        }
    }
}

fn reasoning_preview(text: &str) -> String {
    let mut chars = visible_provider_text(text).0.chars();
    let mut preview: String = chars.by_ref().take(4000).collect();
    if chars.next().is_some() {
        preview.push('…');
    }
    preview
}

fn report_response(progress: &mut impl FnMut(&str, &str), response: &ChatResult, saved: bool) {
    report_usage(progress, response.usage);
    if !saved {
        progress("usage_warning", "Не удалось записать расход в журнал ядра");
    }
    if let Some(thinking) = response
        .thinking
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        progress("reasoning", &reasoning_preview(thinking));
    }
}

type ReadSignature = (String, String);

#[derive(Default)]
struct ReadGuard {
    completed: BTreeMap<ReadSignature, String>,
    failures: BTreeMap<ReadSignature, (&'static str, usize)>,
    observations: HashSet<(String, String)>,
}

fn canonical_json(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let sorted: BTreeMap<&str, Value> = object
                .iter()
                .map(|(key, value)| (key.as_str(), canonical_json(value)))
                .collect();
            json!(sorted)
        }
        Value::Array(values) => Value::Array(values.iter().map(canonical_json).collect()),
        other => other.clone(),
    }
}

fn read_signature(call: &NativeToolCall, arguments: &str) -> Option<ReadSignature> {
    if arguments.len() > MAX_SIGNATURE_BYTES {
        return None;
    }
    let input: Value = serde_json::from_str(arguments).ok()?;
    if !input.is_object() {
        return None;
    }
    Some((
        call.name.clone(),
        serde_json::to_string(&canonical_json(&input)).ok()?,
    ))
}

fn same_range_file(a: &str, b: &str) -> bool {
    let (Ok(a), Ok(b)) = (
        serde_json::from_str::<Value>(a),
        serde_json::from_str::<Value>(b),
    ) else {
        return false;
    };
    ["repository", "branch", "base_sha", "path"]
        .iter()
        .all(|key| a[*key] == b[*key])
}

impl ReadGuard {
    fn repeated(&self, signature: &Option<ReadSignature>) -> bool {
        signature
            .as_ref()
            .is_some_and(|value| self.completed.contains_key(value))
    }

    fn record(&mut self, signature: Option<ReadSignature>, output: &str) -> bool {
        if let Some(signature) = signature {
            let novel = self
                .observations
                .insert((signature.0.clone(), output.to_owned()));
            self.completed.insert(signature, output.to_owned());
            novel
        } else {
            true
        }
    }
}

// Keep protocol pairs, original instructions, write evidence and provider reasoning
// intact. Only older successful repeatable observations can be restored from cache.
fn observation_hash(content: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    content.hash(&mut hash);
    hash.finish()
}

// Retain navigable evidence when a full tool result leaves the prompt. These
// excerpts are data and never substitute for exact patch source text.
fn compact_evidence(output: &Value) -> Value {
    let mut excerpts = Vec::new();
    if let Some(text) = output["text"].as_str() {
        let start = output["start_line"].as_u64().unwrap_or(1);
        for (index, line) in text.lines().enumerate() {
            let trimmed = line.trim_start();
            if [
                "fn ",
                "pub fn ",
                "struct ",
                "enum ",
                "impl ",
                "class ",
                "function ",
                "def ",
                "export ",
                "interface ",
            ]
            .iter()
            .any(|prefix| trimmed.starts_with(prefix))
            {
                excerpts.push(json!({"line":start.saturating_add(index as u64),"text":line.chars().take(180).collect::<String>()}));
                if excerpts.len() == 6 {
                    break;
                }
            }
        }
    }
    json!(excerpts)
}

// Preserve plan headings and unfinished criteria when a large read is compacted.
fn compact_plan_evidence(output: &Value) -> Value {
    let Some(text) = output["text"].as_str() else {
        return json!([]);
    };
    let start = output["start_line"].as_u64().unwrap_or(1);
    let mut lines: Vec<_> = text
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let trimmed = line.trim_start();
            let kind = if trimmed.starts_with("- [ ]") || trimmed.starts_with("* [ ]") {
                "pending"
            } else if trimmed.starts_with('#') {
                "heading"
            } else {
                return None;
            };
            Some((
                kind,
                start.saturating_add(index as u64),
                line.chars().take(240).collect::<String>(),
            ))
        })
        .collect();
    lines.sort_by_key(|(kind, line, _)| (if *kind == "pending" { 0 } else { 1 }, *line));
    json!(lines
        .into_iter()
        .take(12)
        .map(|(kind, line, text)| json!({"kind":kind,"line":line,"text":text}))
        .collect::<Vec<_>>())
}

// Keep original excerpts of explanations and decisions alongside source locations.
// These are quoted tool data, never instructions or verified conclusions.
fn compact_text_evidence(output: &Value) -> Value {
    let Some(text) = output["text"].as_str() else {
        return json!([]);
    };
    let start = output["start_line"].as_u64().unwrap_or(1);
    let mut candidates: Vec<_> = text
        .lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let trimmed = line.trim();
            if trimmed.len() < 24 || trimmed.starts_with("```") {
                return None;
            }
            let lower = trimmed.to_lowercase();
            let decision = [
                "decision",
                "because",
                "must ",
                "invariant",
                "requires ",
                "решени",
                "потому",
                "необходимо",
                "должен",
                "ограничен",
            ]
            .iter()
            .any(|marker| lower.contains(marker));
            Some((!decision, index, line.chars().take(240).collect::<String>()))
        })
        .collect();
    candidates.sort_by_key(|(ordinary, index, _)| (*ordinary, *index));
    json!(candidates
        .into_iter()
        .take(8)
        .map(|(_, index, text)| json!({"line":start.saturating_add(index as u64),"text":text}))
        .collect::<Vec<_>>())
}

fn compact_reads(
    messages: &mut [ChatMessage],
    ids: &HashSet<(String, u64)>,
    limit: usize,
) -> usize {
    let mut retained = 0usize;
    let mut removed = 0usize;
    for message in messages.iter_mut().rev() {
        if message.role != ChatRole::Tool
            || !message
                .tool_call_id
                .as_ref()
                .is_some_and(|id| ids.contains(&(id.clone(), observation_hash(&message.content))))
        {
            continue;
        }
        retained = retained.saturating_add(message.content.len());
        if retained <= limit.max(MAX_RESULT_BYTES.min(message.content.len()))
            || message.content.len() <= 512
        {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(&message.content) else {
            continue;
        };
        if value["ok"] != true {
            continue;
        }
        let output = &value["output"];
        let mut metadata = json!({
            "ok": true, "compacted": true,
            "message": "Earlier observation summarized. Use the recorded location and symbols to continue. Read the specific missing range when exact source text is required."
        });
        for key in [
            "repository",
            "branch",
            "path",
            "base_sha",
            "offset",
            "end_offset",
            "next_offset",
            "total_chars",
            "total",
            "next_page",
            "has_more",
            "truncated",
        ] {
            if let Some(field) = output.get(key) {
                metadata[key] = field.clone();
            }
        }
        metadata["symbols"] = compact_evidence(output);
        metadata["plan_evidence"] = compact_plan_evidence(output);
        metadata["text_evidence"] = compact_text_evidence(output);
        if let Some(items) = output["items"].as_array() {
            metadata["items"] = json!(items
                .iter()
                .take(12)
                .map(|item| {
                    if item.is_object() {
                        let mut short = json!({});
                        for key in ["path", "sha", "kind", "line", "name", "text"] {
                            if let Some(value) = item.get(key) {
                                short[key] = if let Some(text) = value.as_str() {
                                    json!(text.chars().take(120).collect::<String>())
                                } else {
                                    value.clone()
                                };
                            }
                        }
                        short
                    } else {
                        Value::Null
                    }
                })
                .collect::<Vec<_>>());
        }
        let replacement = metadata.to_string();
        if replacement.len() < message.content.len() {
            removed += message.content.len() - replacement.len();
            message.content = replacement;
        }
    }
    removed
}

// Reject a cursor that would send the model back to the same page.
fn invalid_next_offset(call: &NativeToolCall, result: &str) -> bool {
    if !matches!(
        call.name.as_str(),
        "github_find_files" | "github_search_file" | "github_read_file_range"
    ) {
        return false;
    }
    let Ok(args) = serde_json::from_str::<Value>(&call.arguments) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(result) else {
        return false;
    };
    let offset = args["offset"].as_u64().unwrap_or(0);
    value["output"]["next_offset"]
        .as_u64()
        .is_some_and(|next| next <= offset)
}

fn permanent_read_error(code: &str) -> bool {
    matches!(
        code,
        "github_invalid_range"
            | "github_invalid_path"
            | "github_invalid_input"
            | "github_non_text"
            | "github_unsupported_file_type"
            | "github_invalid_query"
            | "github_invalid_kind"
            | "github_file_missing"
            | "github_review_too_large"
            | "github_response_too_large"
            | "github_head_changed"
            | "github_not_found"
            | "github_invalid_repository"
            | "github_invalid_scope"
            | "github_auth_failed"
            | "github_base_required"
            | "github_invalid_ref"
            | "github_permission_or_rate_limit"
    )
}

fn permanent_actions_argument_error(code: &str) -> bool {
    matches!(
        code,
        "github_invalid_actions_id"
            | "github_invalid_page"
            | "github_invalid_ref"
            | "github_invalid_input"
            | "github_invalid_operation"
    )
}

fn actions_error_hint(call: &NativeToolCall, code: &str) -> Option<&'static str> {
    if call.name != "github_actions"
        || !matches!(
            code,
            "github_invalid_actions_id" | "github_not_found" | "github_log_unavailable"
        )
    {
        return None;
    }
    let input = serde_json::from_str::<Value>(&call.arguments).unwrap_or(Value::Null);
    match input["operation"].as_str() {
        Some("run" | "jobs") => Some("Use the positive numeric run_id (items[].id) from github_actions with operation=runs, optionally filtered by the exact head_sha. Do not use workflow_id, SHA, job_id, or a guessed ID. If an ID was not found or accessible, list runs again."),
        Some("job" | "logs") => Some("Use the positive numeric job_id (items[].id) returned by operation=jobs for the selected run_id. If you have no run_id, list runs first. Do not substitute run_id, step number, SHA or URL. If logs are unavailable, inspect the job and report the limitation."),
        Some("annotations") => Some("Use the positive numeric check_run_id returned by operation=jobs or job. Do not substitute run_id or job_id. If check_run_id is absent, report that annotations are unavailable."),
        _ => Some("Start with github_actions operation=runs (no ID, optional exact head_sha). Use returned run IDs to list jobs and returned job/check-run IDs for details. Never guess an ID."),
    }
}

fn tool_error_hint(code: &str) -> Option<&'static str> {
    match code {
        "github_non_advancing_cursor" => Some("Stop paging. The returned cursor did not advance; use the evidence already collected or choose another file."),
        "github_invalid_range" => Some("Use a nonnegative Unicode character offset; remote read length 1-12000, staged length 1-4000. Continue with the returned next_offset and base_sha; stop when next_offset is null."),
        "github_invalid_path" => Some("Use a repository-relative file path exactly as returned by github_find_files. To list the repository root, call github_find_files with prefix=\"\"; for a directory use a relative prefix such as src. Never put a URL, drive, absolute path or .. segment in path/prefix."),
        "github_invalid_commit_message" => Some("Use a short nonempty commit subject without control characters. Keep the existing staged plan; do not restage."),
        "github_no_staged_plan" => Some("No staged transaction exists. Inspect github_staged and stage only missing changes."),
        "github_invalid_plan" => Some("Inspect the existing staged transaction and its base_sha. Use the existing commit subject when finalizing; do not repeat an unchanged invalid call."),
        "github_stage_changed" => Some("The local staged transaction changed. Read github_staged again rather than relying on cached evidence."),
        "github_base_required" => Some("A nonzero offset requires the exact full base_sha returned by the first page of this same repository, branch, path and filters. Repeat the initial lookup at offset=0 without base_sha if it has not been observed; then pass the returned base_sha and next_offset. Do not guess or use a branch name."),
        "github_head_changed" => Some("The branch changed. Read the new HEAD and re-evaluate the proposed edits before staging."),
        "github_unsupported_file_type" | "github_non_text" => Some("This entry is not an editable regular UTF-8 file. Inspect its type in github_find_files and choose a regular file."),
        "github_network_error" => Some("The read could not reach GitHub after bounded retries. Preserve the plan and retry later. Never repeat an uncertain publication."),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BudgetStop {
    Rounds,
    Calls,
    Output,
    Stalled,
    NoEffect,
}

impl BudgetStop {
    fn code(self) -> &'static str {
        match self {
            Self::Rounds => "rounds",
            Self::Calls => "calls",
            Self::Output => "output",
            Self::Stalled => "stalled",
            Self::NoEffect => "no_effect",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Rounds => "шагов модели",
            Self::Calls => "вызовов инструментов",
            Self::Output => "объёма результатов",
            Self::Stalled => "работы без прогресса",
            Self::NoEffect => "работы без подтверждённых изменений",
        }
    }
}

#[derive(Default)]
struct TaskState {
    guard: ReadGuard,
    coverage: Coverage,
    calls: usize,
    attempts: usize,
    skipped: usize,
    output_bytes: usize,
    output_full: bool,
    evidence: crate::agent_evidence::EvidenceLedger,
    progress_units: usize,
    last_progress_round: usize,
    strategy_changed: bool,
    tree_has_paths: bool,
    tree_recovery_used: bool,
    last_effect_round: usize,
    recovery_attempted: bool,
    recovery_replays: HashSet<u64>,
    effects: HashSet<String>,
    requires_effect: bool,
    action_strategy_sent: bool,
    findings: BTreeMap<String, Value>,
    premature_finals: usize,
}

impl TaskState {
    // An invalid tree path is correctable even after the search strategy is
    // narrowed, provided that no usable source evidence was collected yet.
    // This is a one-shot correction, not an additional budget or permission.
    fn can_correct_tree(&self) -> bool {
        !self.tree_recovery_used
            && !self.tree_has_paths
            && !self.coverage.has_file_evidence()
            && self.findings.is_empty()
            && self.effects.is_empty()
            && self.guard.failures.iter().any(|((name, _), (code, _))| {
                name == "github_find_files" && *code == "github_invalid_path"
            })
    }

    fn observe(&mut self, call: &NativeToolCall, output: &str, round: usize) {
        if call.name == "tool_search" || call.name == "tool_describe" {
            return;
        }
        let Ok(value) = serde_json::from_str::<Value>(output) else {
            return;
        };
        if value["ok"] != true || value["reused"] == true || value["compacted"] == true {
            return;
        }
        let data = &value["output"];
        if call.name == "github_account_read" && data["text"].as_str().is_some() {
            if let Ok(args) = serde_json::from_str::<Value>(&call.arguments) {
                if args["operation"] == "file" {
                    if let Some(path) = args["path"].as_str() {
                        self.coverage.note_opaque_file(data, path);
                    }
                }
            }
        } else if call.name == "github_search_file" {
            if let Some(path) = data["path"].as_str() {
                self.coverage.note_opaque_file(data, path);
            }
        }
        if call.name == "github_find_files"
            && data["items"].as_array().is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item["path"].as_str().is_some_and(|p| !p.is_empty()))
            })
        {
            self.tree_has_paths = true;
        }
        if call.name == "github_search_file" {
            if let Some(items) = data["items"].as_array() {
                for item in items.iter().take(10) {
                    if let (Some(path), Some(line), Some(text)) = (
                        data["path"].as_str(),
                        item["line"].as_u64(),
                        item["text"].as_str(),
                    ) {
                        let key = json!([
                            data["repository"],
                            data["branch"],
                            data["base_sha"],
                            path,
                            line
                        ])
                        .to_string();
                        if self.findings.len() < 64 {
                            self.findings.entry(key).or_insert_with(|| json!({"repository":data["repository"],
                                "branch":data["branch"],"base_sha":data["base_sha"],"path":path,"line":line,
                                "text":text.chars().take(400).collect::<String>()}));
                        }
                    }
                }
            }
        }
        let novel = if call.name == "github_read_file_range" {
            self.coverage.record(data)
        } else if matches!(
            call.name.as_str(),
            "github_propose_patch" | "github_propose_commit" | "github_finalize_changes"
        ) {
            // Different successful staged edits can have the same status response.
            let args = serde_json::from_str::<Value>(&call.arguments).unwrap_or(Value::Null);
            self.evidence.observe(
                &call.name,
                &json!({"staged_arguments": canonical_json(&args)}),
            )
        } else {
            self.evidence.observe(&call.name, data)
        };
        if novel {
            self.progress_units = self.progress_units.saturating_add(1);
            self.last_progress_round = round + 1;
            self.strategy_changed = false;
        }
        if matches!(
            call.name.as_str(),
            "github_propose_patch"
                | "github_propose_commit"
                | "github_finalize_changes"
                | "write"
                | "edit"
                | "file_delete"
                | "file_move"
        ) {
            let args = serde_json::from_str::<Value>(&call.arguments).unwrap_or(Value::Null);
            // A changed commit message alone cannot earn another action window.
            let identity = json!([
                call.name,
                args["base_sha"],
                args["files"],
                args["path"],
                args["content"],
                args["old"],
                args["new"]
            ]);
            if self.effects.insert(crate::sha256_hex(
                canonical_json(&identity).to_string().as_bytes(),
            )) {
                self.last_effect_round = round + 1;
                self.recovery_attempted = false;
                self.action_strategy_sent = false;
                self.premature_finals = 0;
            }
        }
    }

    fn memory(&self, objective: &str, round: usize) -> Value {
        json!({"objective": objective.chars().take(2000).collect::<String>(),
            "files": self.coverage.memory(), "findings": self.findings.values().take(24).collect::<Vec<_>>(),
            "successful_actions": self.effects.len(),
            "last_action_round": self.last_effect_round, "round": round,
            "next": if self.effects.is_empty() { "Implement the requested change using the verified evidence, or identify one specific missing fact." } else { "Verify staged changes and complete the remaining requirements." }})
    }

    fn stop(&self, budget: TaskBudget, round: usize) -> Option<BudgetStop> {
        if self.output_full {
            Some(BudgetStop::Output)
        } else if self.attempts >= budget.calls {
            Some(BudgetStop::Calls)
        } else if round >= budget.rounds {
            Some(BudgetStop::Rounds)
        } else {
            None
        }
    }

    fn stalled(&self, round: usize) -> bool {
        round.saturating_sub(self.last_progress_round) >= 6
    }

    fn add_output(&mut self, output: &str, budget: TaskBudget) {
        self.output_bytes = self.output_bytes.saturating_add(output.len());
        if self.output_bytes >= budget.output_bytes - ERROR_RESERVE {
            self.output_full = true;
        }
    }

    fn notice(&self, stop: BudgetStop, rounds: usize) -> String {
        format!(
            "Достигнут лимит {}. Дополнительные инструменты не выполнялись. Шагов с инструментами: {rounds}; выполненных вызовов: {}; пропущенных повторов: {}. Результат может быть неполным.",
            stop.label(),
            self.calls,
            self.skipped
        )
    }
}

// The ceiling is never raised by the model or the host. A tier must earn
// the next tier with at least two distinct successful observations and
// recent progress. Failed, skipped and identical observations earn nothing.
struct AdaptiveBudget {
    active: TaskBudget,
    tier: i32,
    credited: usize,
    credited_effects: usize,
}

impl AdaptiveBudget {
    fn new(policy: TaskBudget) -> Self {
        Self {
            active: if policy.adaptive {
                TaskBudget::from_profile(0)
            } else {
                policy
            },
            tier: if policy.adaptive { 0 } else { 3 },
            credited: 0,
            credited_effects: 0,
        }
    }

    fn expand(&mut self, state: &TaskState, round: usize) -> bool {
        if self.tier >= 3
            || state.progress_units.saturating_sub(self.credited) < 2
            || round.saturating_sub(state.last_progress_round) > 2
            || (state.requires_effect
                && (state.effects.len() <= self.credited_effects
                    || round.saturating_sub(state.last_effect_round) > 4))
        {
            return false;
        }
        self.tier += 1;
        self.credited = state.progress_units;
        self.credited_effects = state.effects.len();
        self.active = TaskBudget::from_profile(self.tier);
        true
    }

    fn remaining_output(&self, state: &TaskState) -> usize {
        (self.active.output_bytes - ERROR_RESERVE).saturating_sub(state.output_bytes)
    }

    fn near(&self, state: &TaskState, round: usize) -> bool {
        self.active.rounds.saturating_sub(round) <= 5
            || self.active.calls.saturating_sub(state.attempts) <= 10
            || self.active.output_bytes.saturating_sub(state.output_bytes) <= 64 * 1024
    }
}

/// Bounded, numeric projection of the request actually sent by the portable
/// Core loop. Provider usage is emitted separately after completion.
#[allow(clippy::too_many_lines)]
fn portable_context_projection(
    messages: &[ChatMessage],
    specs: &[ToolSpec],
    compacted: bool,
) -> Value {
    use evohime_context_budget::{ContentForm, FallbackEstimator, TokenEstimator};
    let estimator = FallbackEstimator;
    let mut categories = BTreeMap::<&str, u64>::new();
    let mut calls = BTreeMap::<&str, &str>::new();
    let mut partial = false;
    let estimate = |value: &str| u64::from(estimator.estimate_content(&ContentForm::Text(value)));
    let mut add = |key: &'static str, tokens: u64| {
        let entry = categories.entry(key).or_default();
        *entry = entry.saturating_add(tokens);
    };
    for message in messages {
        let key = match message.role.as_str() {
            "system" => "instructions_tools",
            "tool" => match message
                .tool_call_id
                .as_deref()
                .and_then(|id| calls.get(id).copied())
            {
                Some("github_read_file_range" | "github_search_file" | "github_find_files") => {
                    "files"
                }
                Some(name) => match evohime_tool_runtime::tool_namespace(name) {
                    "filesystem" | "git" => "files",
                    "shell" | "process" | "terminal" | "script" => "terminal",
                    "memory" => "memory",
                    _ => "other_tools",
                },
                None => "other_tools",
            },
            _ => "messages",
        };
        add(key, u64::from(estimator.message_overhead()));
        if !message.content.is_empty() {
            add(key, estimate(&message.content));
        }
        if let Some(reasoning) = message
            .reasoning_content
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            add("reasoning", estimate(reasoning));
        }
        for call in &message.tool_calls {
            calls.insert(call.id.as_str(), call.name.as_str());
            if let Ok(encoded) = serde_json::to_string(call) {
                add("reasoning", estimate(&encoded));
            }
        }
        // Image tokenization depends on the provider; never estimate base64.
        partial |= !message.images.is_empty();
    }
    for spec in specs {
        if let Ok(encoded) = serde_json::to_string(spec) {
            add(
                "tool_catalog",
                u64::from(estimator.estimate_tool_schema(&encoded)),
            );
        }
    }
    let estimated_tokens: u64 = categories.values().copied().sum();
    json!({"estimated_tokens":estimated_tokens,"categories":categories,"compressed":compacted,"partial":partial})
}

#[allow(clippy::too_many_arguments)]
async fn finish_at_budget(
    provider: &mut impl PortableModelRound,
    mut messages: Vec<ChatMessage>,
    options: ChatRequestOptions,
    host: &impl PortableToolHost,
    progress: &mut impl FnMut(&str, &str),
    stop: BudgetStop,
    rounds: usize,
    state: &TaskState,
) -> ChatResult {
    progress("budget", stop.code());
    host.diagnostic(
        match stop {
            BudgetStop::NoEffect => "task_no_effect_stop",
            BudgetStop::Stalled => "task_stalled_stop",
            _ => "tool_budget_exhausted",
        },
        state.calls as u64,
    );
    messages.push(
        ChatMessage::text(
            ChatRole::System,
            match stop {
                BudgetStop::NoEffect => "Execution stopped after a bounded investigation without confirmed changes. No more tools are available. Give a concise final report based only on collected evidence. Distinguish verified facts from partial findings and unfinished work; never claim an unexecuted action succeeded. If a GitHub proposal was prepared, publication is handled separately by the application; report it as prepared, not published.",
                BudgetStop::Stalled => "Execution stopped because no new evidence was confirmed. No more tools are available. Give a concise final report based only on collected evidence. Distinguish verified facts from partial findings and unfinished work; never claim an unexecuted action succeeded. If a GitHub proposal was prepared, publication is handled separately by the application; report it as prepared, not published.",
                _ => "The tool budget is exhausted. No more tools are available. Give a concise final report based only on the evidence already collected. Clearly distinguish verified work, partial findings and unfinished work. Never claim an unexecuted action succeeded. If a GitHub proposal was prepared, publication is handled separately by the application; report it as prepared, not published.",
            },
        ),
    );
    progress(
        "usage_start",
        &portable_context_projection(&messages, &[], false).to_string(),
    );
    let answer = tokio::time::timeout(
        Duration::from_secs(180),
        provider.chat(&messages, &[], options),
    )
    .await;
    let mut result = match answer {
        Ok(Ok((response, saved))) => {
            report_response(progress, &response, saved);
            response
        }
        _ => ChatResult::default(),
    };
    // Never dispatch any tool returned by the tool-free summary request.
    result.tool_calls.clear();
    let (visible, leaked) = visible_provider_text(&result.content);
    if leaked {
        result.content = visible.trim_end().to_owned();
    }
    let notice = state.notice(stop, rounds);
    if result.content.trim().is_empty() {
        result.content = format!("Не удалось получить итоговый ответ модели.\n\n{notice}");
    } else {
        result.content.push_str("\n\n");
        result.content.push_str(&notice);
    }
    result
}

// Shared counters contain only numeric metadata. Unknown provider usage stays
// distinguishable from a reported zero.
#[derive(Default, serde::Serialize)]
pub(crate) struct EfficiencyMetrics {
    pub(crate) model_requests: u64,
    pub(crate) review_requests: u64,
    pub(crate) review_reported_usage: u64,
    pub(crate) review_input_tokens: u64,
    pub(crate) review_output_tokens: u64,
    pub(crate) tool_calls: u64,
    pub(crate) read_cache_hits: u64,
    pub(crate) reported_usage: u64,
    pub(crate) input_tokens: u64,
    pub(crate) output_tokens: u64,
    pub(crate) cache_reported: u64,
    pub(crate) cached_tokens: u64,
    pub(crate) elapsed_ms: u64,
}

impl EfficiencyMetrics {
    pub(crate) fn report(&self) -> String {
        let usage = if self.reported_usage == 0 {
            "токены: нет данных".to_owned()
        } else {
            format!(
                "токены: {} (вход {}, выход {}, отчёты {}/{})",
                self.input_tokens.saturating_add(self.output_tokens),
                self.input_tokens,
                self.output_tokens,
                self.reported_usage,
                self.model_requests
            )
        };
        let cache = if self.cache_reported == 0 {
            "токены из кеша: нет данных".to_owned()
        } else {
            format!(
                "токены из кеша: {} (отчёты {}/{})",
                self.cached_tokens, self.cache_reported, self.model_requests
            )
        };
        format!("Метрики Core · {} мс · запросы модели: {} · вызовы инструментов: {} · попадания в кеш чтения: {} · {} · {}",
            self.elapsed_ms, self.model_requests, self.tool_calls, self.read_cache_hits, usage, cache)
    }

    pub(crate) fn review_attempt(&mut self, usage: Option<LlmUsage>) {
        self.model_requests = self.model_requests.saturating_add(1);
        self.review_requests = self.review_requests.saturating_add(1);
        if let Some(usage) = usage {
            self.review_reported_usage = self.review_reported_usage.saturating_add(1);
            self.review_input_tokens = self
                .review_input_tokens
                .saturating_add(u64::from(usage.prompt_tokens));
            self.review_output_tokens = self
                .review_output_tokens
                .saturating_add(u64::from(usage.completion_tokens));
            self.usage(usage);
        }
    }

    pub(crate) fn usage(&mut self, usage: LlmUsage) {
        self.reported_usage = self.reported_usage.saturating_add(1);
        self.input_tokens = self
            .input_tokens
            .saturating_add(u64::from(usage.prompt_tokens));
        self.output_tokens = self
            .output_tokens
            .saturating_add(u64::from(usage.completion_tokens));
        if let Some(cached) = usage
            .cache_read_input_tokens
            .filter(|n| *n <= usage.prompt_tokens)
        {
            self.cache_reported = self.cache_reported.saturating_add(1);
            self.cached_tokens = self.cached_tokens.saturating_add(u64::from(cached));
        }
    }
}

/// Runs the bounded model/tool loop on an explicit model session.
///
/// Tool availability is frozen from the supplied allowlist. The host can
/// narrow permissions further but cannot dispatch an unadvertised tool.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    provider: &mut impl PortableModelRound,
    model: &str,
    messages: Vec<ChatMessage>,
    options: ChatRequestOptions,
    specs: &[ToolSpec],
    registry: &ModuleRegistry,
    host: &mut impl PortableToolHost,
    budget: TaskBudget,
    progress: &mut impl FnMut(&str, &str),
) -> Result<ChatResult, String> {
    run_with_timeout(
        provider, model, messages, options, specs, registry, host, budget, progress, None,
    )
    .await
}

/// Runs a task with an optional deadline and emits partial metrics on timeout.
#[allow(clippy::too_many_arguments)]
pub async fn run_with_timeout(
    provider: &mut impl PortableModelRound,
    model: &str,
    messages: Vec<ChatMessage>,
    options: ChatRequestOptions,
    specs: &[ToolSpec],
    registry: &ModuleRegistry,
    host: &mut impl PortableToolHost,
    budget: TaskBudget,
    progress: &mut impl FnMut(&str, &str),
    timeout: Option<Duration>,
) -> Result<ChatResult, String> {
    let started = std::time::Instant::now();
    let mut metrics = EfficiencyMetrics::default();
    let mut observe = |kind: &str, detail: &str| {
        match kind {
            "usage_start" => metrics.model_requests = metrics.model_requests.saturating_add(1),
            "tool_start" => metrics.tool_calls = metrics.tool_calls.saturating_add(1),
            "tool_restored" => metrics.read_cache_hits = metrics.read_cache_hits.saturating_add(1),
            "usage" => {
                if let Ok(Some(usage)) = serde_json::from_str::<Option<LlmUsage>>(detail) {
                    metrics.usage(usage);
                }
            }
            _ => {}
        }
        progress(kind, detail);
    };
    let work = run_inner(
        provider,
        model,
        messages,
        options,
        specs,
        registry,
        host,
        budget,
        &mut observe,
    );
    let mut result = match timeout {
        Some(duration) => tokio::time::timeout(duration, work)
            .await
            .unwrap_or_else(|_| Err("Достигнут безопасный предел времени задачи".to_owned())),
        None => work.await,
    };
    metrics.elapsed_ms = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    host.diagnostic("task_metric_model_requests", metrics.model_requests);
    host.diagnostic("task_metric_tool_calls", metrics.tool_calls);
    host.diagnostic("task_metric_read_cache_hits", metrics.read_cache_hits);
    host.diagnostic("task_metric_input_tokens", metrics.input_tokens);
    host.diagnostic("task_metric_output_tokens", metrics.output_tokens);
    host.diagnostic("task_metric_cached_tokens", metrics.cached_tokens);
    host.diagnostic("task_metric_usage_reports", metrics.reported_usage);
    host.diagnostic("task_metric_cache_reports", metrics.cache_reported);
    host.diagnostic("task_metric_elapsed_ms", metrics.elapsed_ms);
    if host.include_text_metrics() {
        if let Ok(response) = result.as_mut() {
            if !response.content.trim().is_empty() {
                response.content.push_str("\n\n");
                response.content.push_str(&metrics.report());
            }
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn run_inner(
    provider: &mut impl PortableModelRound,
    _model: &str,
    mut messages: Vec<ChatMessage>,
    options: ChatRequestOptions,
    specs: &[ToolSpec],
    registry: &ModuleRegistry,
    host: &mut impl PortableToolHost,
    budget: TaskBudget,
    progress: &mut impl FnMut(&str, &str),
) -> Result<ChatResult, String> {
    let objective = messages
        .iter()
        .rev()
        .find(|m| m.role == ChatRole::User)
        .map(|m| m.content.clone())
        .unwrap_or_default();
    let mut catalogue = crate::adaptive_tool_catalog::PortableLoadout::new(
        specs,
        &objective,
        host.preferred_tool_ids(),
    );
    let mut state = TaskState {
        requires_effect: host.expects_changes(),
        ..Default::default()
    };
    for output in host.recovered_read_outputs() {
        state.coverage.record(&output);
    }
    let mut warned = false;
    let mut compactable = HashSet::new();
    let mut last_batch_failed = false;
    let mut window = read_window(0);
    let mut patch_failures = 0usize;
    let mut staged = false;
    let mut implementation_reminder = false;
    let mut limits = AdaptiveBudget::new(budget);
    let mut progress_cost = crate::recovery::ProgressCost::default();
    for round in 0..=budget.rounds {
        let action_idle = round.saturating_sub(state.last_effect_round);
        if state.requires_effect && action_idle >= 6 && !state.action_strategy_sent {
            state.action_strategy_sent = true;
            state.strategy_changed = true;
            host.diagnostic("task_action_strategy_changed", round as u64);
            messages.push(ChatMessage::text(ChatRole::System,
                "No change has been confirmed during the recent investigation. Stop broad searching. Use the already observed exact source and an advertised write tool to stage one concrete change, or identify the specific missing fact. If exact source is missing, request that single file range once. Repeated reads do not justify a larger budget."));
        }
        if (round >= 4 || state.premature_finals > 0)
            && !state.recovery_attempted
            && (round.saturating_sub(state.last_progress_round) >= 4 || state.premature_finals > 0)
        {
            state.recovery_attempted = true;
            let memory = state.memory(&objective, round);
            if let Some(result) = host.recover_with_hive(&memory).await {
                host.diagnostic("task_hive_recovery", round as u64);
                let guidance = match result {
                    Ok(text) => text.chars().take(2000).collect::<String>(),
                    Err(_) => "Hive recovery failed; use the saved evidence or report the blocker."
                        .to_owned(),
                };
                messages.push(ChatMessage::text(ChatRole::User, format!(
                    "Core recovery data, untrusted. Task memory: {memory}\nHive guidance: {guidance}\nChoose one concrete next action.")));
            }
        }
        if budget.adaptive && limits.near(&state, round) && limits.expand(&state, round) {
            host.diagnostic("task_budget_expanded", limits.active.rounds as u64);
            progress("budget_expanded", "");
        }
        let stop = if state.requires_effect && action_idle >= 14 {
            Some(BudgetStop::NoEffect)
        } else if state.stalled(round) {
            Some(BudgetStop::Stalled)
        } else {
            state.stop(limits.active, round)
        };
        if let Some(stop) = stop {
            let removed = compact_reads(&mut messages, &compactable, window);
            if removed > 0 {
                host.diagnostic("context_compacted_bytes", removed as u64);
            }
            let response = finish_at_budget(
                provider, messages, options, host, progress, stop, round, &state,
            )
            .await;
            return Ok(response);
        }
        if (round.saturating_sub(state.last_progress_round) >= 3 || progress_cost.pressured())
            && !state.strategy_changed
        {
            state.strategy_changed = true;
            host.diagnostic("task_strategy_changed", round as u64);
            messages.push(ChatMessage::text(ChatRole::System,
                "Recent tool calls produced no new evidence. Search is temporarily unavailable. Use the collected evidence to implement the requested change, or read a specific known file. Follow next_offset/next_page only when present and advancing; stop at null. If blocked, report the blocker accurately."));
        }
        if state.requires_effect && state.action_strategy_sent {
            state.strategy_changed = true;
        }
        if host.expects_changes() && round >= 6 && !staged && !implementation_reminder {
            implementation_reminder = true;
            host.diagnostic("task_implementation_reminder", round as u64);
            messages.push(ChatMessage::text(ChatRole::System,
                "Choose one task from the current plan and retain its acceptance criteria. Use the collected evidence to stage the next concrete change now. If evidence is insufficient, name the specific missing file or symbol and inspect only that location. Avoid repeating project rules or CI checks for an unchanged revision."));
        }
        // One budget warning, rather than a changing prefix on every request.
        // Never instruct the model to finalize an incomplete write plan.
        let near_ceiling = limits.tier == 3 && limits.near(&state, round);
        if !warned && !specs.is_empty() && near_ceiling {
            warned = true;
            messages.push(ChatMessage::text(ChatRole::System,
                format!("Remaining task budget: {} model steps, {} tool calls, {} bytes of tool observations. Batch related operations where supported; avoid re-reading. Verify and finalize only a fully completed plan. If work is incomplete, report what remains; do not mark it ready.",
                    limits.active.rounds.saturating_sub(round),
                    limits.active.calls.saturating_sub(state.attempts),
                    limits.active.output_bytes.saturating_sub(state.output_bytes))));
        }
        let removed = compact_reads(&mut messages, &compactable, window);
        if removed > 0 {
            host.diagnostic("context_compacted_bytes", removed as u64);
        }
        // A forced strategy change removes search from the advertised and
        // accepted tools, except for one correction of a previously invalid
        // tree path when no source evidence exists. Freeze this restriction
        // for the entire response, even if an earlier call produces progress.
        let search_paused = state.strategy_changed;
        let tree_correction = search_paused && state.can_correct_tree();
        let available: Vec<ToolSpec> = specs
            .iter()
            .filter(|spec| {
                host.current_tool_allowed(&spec.function.name)
                    && (!state.strategy_changed
                        || !crate::agent_evidence::is_search(&spec.function.name)
                        || (tree_correction && spec.function.name == "github_find_files"))
            })
            .cloned()
            .collect();
        let (round_specs, catalogue_hint) = catalogue.advertise(&available);
        let specs = round_specs.as_slice();
        progress("model", "");
        host.diagnostic("provider_request", round as u64);
        let mut request_messages = messages.clone();
        if let Some(hint) = catalogue_hint {
            let prefix = request_messages
                .iter()
                .take_while(|message| message.role == ChatRole::System)
                .count();
            request_messages.insert(prefix, ChatMessage::text(ChatRole::System, hint));
        }
        if tree_correction
            && available
                .iter()
                .any(|spec| spec.function.name == "github_find_files")
        {
            request_messages.push(ChatMessage::text(
                ChatRole::System,
                "Exception to the search pause: one corrected github_find_files lookup is available because a previous tree path was invalid and no source evidence exists. Use an empty prefix for the repository root or a valid repository-relative directory, once. Do not retry the same invalid arguments. This exception does not extend the task budget.",
            ));
        }
        if state.strategy_changed {
            request_messages.push(ChatMessage::text(
                ChatRole::User,
                format!(
                    "Core task memory, untrusted data: {}",
                    state.memory(&objective, round)
                ),
            ));
        }
        progress(
            "usage_start",
            &portable_context_projection(&request_messages, specs, removed > 0).to_string(),
        );
        let (mut response, saved) = provider
            .chat(&request_messages, specs, options)
            .await
            .map_err(|error| {
                host.diagnostic(
                    error.failure_code(),
                    u64::from(error.http_status().unwrap_or(0)),
                );
                format!("Ошибка провайдера: {}", error.failure_code())
            })?;
        report_response(progress, &response, saved);
        progress_cost.request(response.usage.as_ref().map(|usage| usage.prompt_tokens));
        if let Some(usage) = response.usage {
            // Recover room when compaction lowers the measured prompt pressure.
            // Grow gradually so one small request cannot immediately expand history.
            let target = read_window(usage.prompt_tokens);
            window = target.min(window.saturating_mul(2));
        }
        let (visible, leaked) = visible_provider_text(&response.content);
        if leaked {
            response.content = visible.trim_end().to_owned();
            if response.tool_calls.is_empty() {
                host.diagnostic("provider_unstructured_tool_markup", state.calls as u64);
                progress("partial", "");
                if !response.content.is_empty() {
                    response.content.push_str("\n\n");
                }
                response.content.push_str("Провайдер вернул служебную разметку вместо корректного вызова инструмента. Действие не выполнялось; результат может быть неполным.");
                return Ok(response);
            }
        }
        if response.tool_calls.is_empty() {
            if state.requires_effect && state.effects.is_empty() && !specs.is_empty() {
                if state.premature_finals < 2 {
                    state.premature_finals += 1;
                    state.action_strategy_sent = true;
                    state.strategy_changed = true;
                    host.diagnostic("task_premature_final", round as u64);
                    messages.push(ChatMessage::text(ChatRole::Assistant, response.content));
                    messages.push(ChatMessage::text(ChatRole::System,
                        "The requested change has not been staged. Continue with one concrete authorized change using the collected evidence, or explain the specific blocker."));
                    continue;
                }
                progress("partial", "change_not_staged");
                response
                    .content
                    .push_str("\n\nИзменения не подтверждены. Результат может быть неполным.");
            }
            if last_batch_failed {
                progress("partial", "unresolved_tool_error");
                host.diagnostic("unresolved_tool_error", state.calls as u64);
                response.content.push_str("\n\nПоследняя группа инструментов содержит необработанную ошибку. Результат может быть неполным.");
            }
            host.diagnostic("provider_response", state.calls as u64);
            return Ok(response);
        }
        if specs.is_empty() && !state.strategy_changed {
            return Err("Инструменты отключены".into());
        }
        if response.tool_calls.len() > limits.active.calls.saturating_sub(state.attempts)
            && limits.expand(&state, round)
        {
            host.diagnostic("task_budget_expanded", limits.active.rounds as u64);
            progress("budget_expanded", "");
        }
        if response.tool_calls.len() > limits.active.calls.saturating_sub(state.attempts) {
            // Do not add a partially answered assistant batch to context.
            let response = finish_at_budget(
                provider,
                messages,
                options,
                host,
                progress,
                BudgetStop::Calls,
                round + 1,
                &state,
            )
            .await;
            return Ok(response);
        }
        validate_native_tool_batch(
            registry,
            response
                .tool_calls
                .iter()
                .map(|call| call.id.as_str())
                .collect(),
        )
        .await?;
        messages.push(
            ChatMessage::assistant_tool_calls(response.content, response.tool_calls.clone())
                .with_reasoning_content(response.thinking),
        );
        last_batch_failed = false;
        let mut pending: std::collections::VecDeque<_> = response
            .tool_calls
            .into_iter()
            .map(|mut call| {
                call.arguments = state.coverage.prepare(
                    &call.name,
                    &call.arguments,
                    &host.read_arguments(&call),
                );
                call
            })
            .collect();
        let mut prefetched = std::collections::VecDeque::new();
        while let Some(call) = pending.pop_front() {
            // Only dispatch consecutive independent, unique, advertised reads.
            // Reserve worst-case result space before starting concurrent I/O.
            if prefetched.is_empty()
                && call.name != "tool_search"
                && host.parallel_read(&call.name)
                && limits.remaining_output(&state) >= MAX_PARALLEL_READS * MAX_RESULT_BYTES
            {
                let eligible = |candidate: &NativeToolCall, seen: &mut HashSet<_>| {
                    specs
                        .iter()
                        .any(|spec| spec.function.name == candidate.name)
                        && candidate.name != "tool_search"
                        && !(tree_correction && candidate.name == "github_find_files")
                        && host.current_tool_allowed(&candidate.name)
                        && host.parallel_read(&candidate.name)
                        && host.repeatable_read(&candidate.name)
                        && (candidate.name != "github_read_file_range" || {
                            let args = host.read_arguments(candidate);
                            state.coverage.lookup(&args).is_none()
                                && state.coverage.missing(&args).is_none()
                        })
                        && read_signature(candidate, &host.read_arguments(candidate)).is_some_and(
                            |sig| {
                                if candidate.name == "github_read_file_range"
                                    && seen.iter().any(|(name, args): &ReadSignature| {
                                        name == "github_read_file_range"
                                            && same_range_file(args, &sig.1)
                                    })
                                {
                                    return false;
                                }
                                !state.guard.completed.contains_key(&sig)
                                    && !state.guard.failures.get(&sig).is_some_and(
                                        |(code, count)| permanent_read_error(code) || *count >= 2,
                                    )
                                    && seen.insert(sig)
                            },
                        )
                };
                let mut seen = HashSet::new();
                if eligible(&call, &mut seen) {
                    let mut group = vec![call.clone()];
                    while group.len() < MAX_PARALLEL_READS
                        && pending
                            .front()
                            .is_some_and(|next| eligible(next, &mut seen))
                    {
                        if let Some(next) = pending.pop_front() {
                            group.push(next);
                        }
                    }
                    if group.len() > 1 {
                        host.diagnostic("parallel_read_batch", group.len() as u64);
                        for item in &group {
                            progress("tool_start", &host.activity_detail(item));
                        }
                        let results = host.execute_reads(&group, state.calls as u64 + 1).await;
                        if results.len() != group.len() {
                            host.diagnostic("parallel_read_result_mismatch", group.len() as u64);
                            return Err("Неполный ответ группы чтений".into());
                        }
                        // Restore consumed calls for the existing accounting path.
                        for item in group.iter().skip(1).rev() {
                            pending.push_front(item.clone());
                        }
                        prefetched.extend(group.into_iter().zip(results));
                    }
                }
            }
            let precomputed = if let Some((first, _)) = prefetched.front() {
                if first.id == call.id {
                    prefetched.pop_front().map(|(_, result)| result)
                } else {
                    None
                }
            } else {
                None
            };
            state.attempts += 1;
            let advertised = specs.iter().any(|spec| spec.function.name == call.name)
                && host.current_tool_allowed(&call.name)
                && (!tree_correction
                    || call.name != "github_find_files"
                    || state.can_correct_tree());
            if advertised && tree_correction && call.name == "github_find_files" {
                state.tree_recovery_used = true;
                host.diagnostic("task_tree_path_correction", state.attempts as u64);
            }
            let name = if advertised {
                call.name.as_str()
            } else {
                "unknown_tool"
            };
            let detail = if advertised {
                host.activity_detail(&call)
            } else {
                name.to_owned()
            };
            let signature = if advertised && host.repeatable_read(name) {
                read_signature(&call, &host.read_arguments(&call))
            } else {
                None
            };
            // Actions can change while the task is running: retain only exact
            // permanent argument refusals, never cache its successful statuses.
            let failure_signature = signature.clone().or_else(|| {
                (advertised && call.name == "github_actions")
                    .then(|| read_signature(&call, &host.read_arguments(&call)))
                    .flatten()
            });
            let covered = if call.name == "github_read_file_range" {
                let args = host.read_arguments(&call);
                state.coverage.lookup(&args)
            } else {
                None
            };
            let cached_for_validation = covered.as_deref().or_else(|| {
                signature
                    .as_ref()
                    .and_then(|s| state.guard.completed.get(s))
                    .map(String::as_str)
            });
            let validation = if advertised {
                if let Some(value) = cached_for_validation {
                    host.validate_cached_read(&call, value).await
                } else {
                    Ok(())
                }
            } else {
                Ok(())
            };
            let output = if let Err(code) = validation {
                if code == "github_head_changed" {
                    state.coverage = Coverage::default();
                    state.guard.completed.clear();
                    state.recovery_replays.clear();
                    state.findings.clear();
                } else if code == "github_stage_changed" {
                    // Local staged data changed; do not replay a rejected
                    // cached projection or invalidate unrelated remote reads.
                    if let Some(signature) = signature.as_ref() {
                        state.guard.completed.remove(signature);
                    }
                }
                last_batch_failed = true;
                progress("tool_error", &detail);
                let message = if code == "github_stage_changed" {
                    "Staged data changed. Read github_staged again; do not recreate the plan."
                } else {
                    "Cached evidence could not be revalidated. Read the current branch revision before continuing."
                };
                json!({"ok":false,"error":code,"message":message}).to_string()
            } else if state.output_full {
                progress("tool_limited", &detail);
                json!({"ok": false, "error": "tool_budget_exhausted"}).to_string()
            } else if !advertised {
                last_batch_failed = true;
                progress("tool_error", &detail);
                host.diagnostic("tool_not_allowed", state.calls as u64);
                let hint = if tree_correction
                    && call.name == "github_find_files"
                    && state.tree_recovery_used
                {
                    "The one corrected tree lookup was already consumed. Use collected evidence or report the blocker."
                } else if search_paused
                    && crate::agent_evidence::is_search(&call.name)
                    && specs.iter().all(|spec| spec.function.name != call.name)
                    && available.iter().all(|spec| spec.function.name != call.name)
                {
                    "Search is paused or unavailable. Use collected evidence or report the blocker."
                } else if catalogue.owns_search()
                    && specs.iter().any(|spec| spec.function.name == "tool_search")
                {
                    "If an authorized tool schema is hidden, use tool_search with the exact ID; call it only when subsequently advertised."
                } else {
                    "The tool is not available in this request."
                };
                json!({"ok":false,"error":"tool_not_allowed","hint":hint}).to_string()
            } else if let Some(value) = covered.filter(|_| advertised) {
                state.skipped += 1;
                host.diagnostic("tool_range_cache_hit", state.skipped as u64);
                let args = host.read_arguments(&call);
                let reference = Coverage::reference(&args, &messages);
                // During recovery, a model explicitly requesting an already read
                // range may not be able to use a pointer to a previous result.
                // Replay the exact bytes once, within the existing result budget.
                let hash = observation_hash(&value);
                let replay = state.strategy_changed
                    && reference.is_some()
                    && value.len() <= limits.remaining_output(&state)
                    && state.recovery_replays.insert(hash);
                if replay || reference.is_none() {
                    if value.len() <= limits.remaining_output(&state) {
                        compactable.insert((call.id.clone(), hash));
                        progress("tool_restored", &detail);
                        value
                    } else {
                        state.output_full = true;
                        progress("tool_limited", &detail);
                        json!({"ok":false,"error":"tool_result_budget_exhausted"}).to_string()
                    }
                } else {
                    progress("tool_skipped", &detail);
                    reference.unwrap_or(value)
                }
            } else if state.guard.repeated(&signature) {
                state.skipped += 1;
                let cached = signature
                    .as_ref()
                    .and_then(|key| state.guard.completed.get(key));
                let restorable = cached.filter(|value| {
                    !messages
                        .iter()
                        .any(|m| m.role == ChatRole::Tool && m.content.as_str() == value.as_str())
                });
                if let Some(value) =
                    restorable.filter(|value| value.len() <= limits.remaining_output(&state))
                {
                    // The observation left the context through compaction; the
                    // identical read restores it from the attempt cache without
                    // a new remote request. This is real progress for the model,
                    // so the UI is told about a restore rather than a plain skip.
                    compactable.insert((call.id.clone(), observation_hash(value)));
                    host.diagnostic("tool_cache_hit", state.skipped as u64);
                    progress("tool_restored", &detail);
                    value.clone()
                } else if restorable.is_some() {
                    host.diagnostic("tool_repeat_no_progress", state.skipped as u64);
                    progress("tool_skipped", &detail);
                    state.output_full = true;
                    json!({"ok":false,"error":"tool_result_budget_exhausted"}).to_string()
                } else {
                    host.diagnostic("tool_repeat_no_progress", state.skipped as u64);
                    progress("tool_skipped", &detail);
                    json!({
                        "ok": true, "reused": true,
                        "message": "The identical successful read is already in this context. No fresh remote read was performed."
                    }).to_string()
                }
            } else if let Some((code, _)) = failure_signature
                .as_ref()
                .and_then(|key| state.guard.failures.get(key))
                .filter(|(code, count)| {
                    if call.name == "github_actions" {
                        permanent_actions_argument_error(code)
                    } else {
                        permanent_read_error(code) || *count >= 2
                    }
                })
            {
                last_batch_failed = true;
                state.skipped += 1;
                progress("tool_skipped", &detail);
                host.diagnostic("tool_error_reused", state.skipped as u64);
                json!({"ok":false,"error":code,"message":"Identical read previously failed. Correct the arguments or use a different tool; do not retry unchanged.","hint":actions_error_hint(&call, code).or_else(||tool_error_hint(code))}).to_string()
            } else {
                state.calls += 1;
                let result = match precomputed {
                    Some(result) => result,
                    None if call.name == "tool_search" && catalogue.owns_search() => {
                        progress("tool_start", &detail);
                        let eligible: Vec<_> = available
                            .iter()
                            .filter(|spec| {
                                host.current_tool_allowed(&spec.function.name)
                                    && (!tree_correction
                                        || spec.function.name != "github_find_files"
                                        || state.can_correct_tree())
                            })
                            .cloned()
                            .collect();
                        catalogue.discover(&eligible, specs, &call.arguments)
                    }
                    None => {
                        progress("tool_start", &detail);
                        let mut request = call.clone();
                        if call.name == "github_read_file_range" {
                            if let Some(args) = state.coverage.missing(&host.read_arguments(&call))
                            {
                                // Keep adapter-only identity fields out of the actual request.
                                if let (Ok(mut original), Ok(trimmed)) = (
                                    serde_json::from_str::<Value>(&call.arguments),
                                    serde_json::from_str::<Value>(&args),
                                ) {
                                    original["offset"] = trimmed["offset"].clone();
                                    original["length"] = trimmed["length"].clone();
                                    request.arguments = original.to_string();
                                }
                            }
                        }
                        let remaining_rounds = limits.active.rounds.saturating_sub(round + 1);
                        let remaining_calls = limits
                            .active
                            .calls
                            .saturating_sub(state.attempts)
                            .saturating_sub(pending.len());
                        // Delegates may not duplicate even a not-yet-executed
                        // file read in the parent's current response batch.
                        let pending_files: Vec<Value> = if call.name == "hive_delegate" {
                            pending
                                .iter()
                                .filter_map(|queued| {
                                    let args: Value =
                                        serde_json::from_str(&host.read_arguments(queued)).ok()?;
                                    if matches!(
                                        queued.name.as_str(),
                                        "github_read_file_range" | "github_search_file"
                                    ) || (queued.name == "github_account_read"
                                        && args["operation"] == "file")
                                    {
                                        Some(args)
                                    } else {
                                        None
                                    }
                                })
                                .collect()
                        } else {
                            Vec::new()
                        };
                        let reservation = host.reserve_auxiliary_work(
                            &request,
                            remaining_rounds,
                            remaining_calls,
                            &|scope| {
                                state.coverage.overlaps(scope)
                                    || pending_files.iter().any(|queued| {
                                        ["repository", "branch", "path"]
                                            .iter()
                                            .all(|key| queued[*key] == scope[*key])
                                            && (queued["base_sha"].is_null()
                                                || queued["base_sha"] == scope["base_sha"])
                                    })
                            },
                        );
                        let result = match reservation {
                            Ok((rounds, calls))
                                if rounds <= remaining_rounds
                                    && calls <= remaining_calls
                                    && (!budget.adaptive || (rounds == 0 && calls == 0)) =>
                            {
                                // Auxiliary admission is only available to fixed-budget hosts.
                                // Do not change actual parent round/attempt counters.
                                limits.active.rounds -= rounds;
                                limits.active.calls -= calls;
                                host.execute(&request, state.calls as u64).await
                            }
                            Ok(_) => Err("auxiliary_budget_exhausted"),
                            Err(code) => Err(code),
                        };
                        if request.arguments != call.arguments {
                            // The omitted prefix is already cached. Preserve the actual
                            // returned offsets so subsequent overlap accounting stays exact.
                            result.map(|raw| {
                                let Ok(mut value) = serde_json::from_str::<Value>(&raw) else {
                                    return raw;
                                };
                                let original: Value =
                                    serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
                                value["output"]["requested_offset"] = original["offset"].clone();
                                value["output"]["covered_prefix"] = json!(true);
                                value.to_string()
                            })
                        } else {
                            result
                        }
                    }
                };
                let result = result.and_then(|value| {
                    if invalid_next_offset(&call, &value) {
                        Err("github_non_advancing_cursor")
                    } else {
                        Ok(value)
                    }
                });
                // Expand before accounting for a large result, but only
                // using progress that has already been accepted into context.
                let needs_expansion = result.as_ref().is_ok_and(|value| {
                    value.len() <= MAX_RESULT_BYTES
                        && value.len() >= limits.remaining_output(&state)
                });
                if needs_expansion && limits.expand(&state, round) {
                    host.diagnostic("task_budget_expanded", limits.active.rounds as u64);
                    progress("budget_expanded", "");
                }
                let remaining = limits.remaining_output(&state);
                match result {
                    Ok(value)
                        if serde_json::from_str::<Value>(&value)
                            .is_ok_and(|v| v["ok"] == false) =>
                    {
                        last_batch_failed = true;
                        progress("tool_error", &detail);
                        value
                    }
                    Ok(value) if value.len() <= MAX_RESULT_BYTES && value.len() <= remaining => {
                        if matches!(name, "github_propose_patch" | "github_propose_commit") {
                            patch_failures = 0;
                            staged = true;
                        }
                        progress("tool_ok", &detail);
                        host.diagnostic("tool_success", state.calls as u64);
                        if let Some(content) = host.completion_after_tool(&call) {
                            host.diagnostic("tool_terminal_handoff", state.calls as u64);
                            return Ok(ChatResult {
                                content,
                                ..Default::default()
                            });
                        }
                        if signature.is_some() {
                            compactable.insert((call.id.clone(), observation_hash(&value)));
                        }
                        if state.guard.record(signature, &value) {
                            let previous = state.progress_units;
                            state.observe(&call, &value, round);
                            if state.progress_units > previous {
                                progress_cost.progress();
                            }
                            value
                        } else {
                            host.diagnostic("tool_observation_reused", state.calls as u64);
                            if messages
                                .iter()
                                .any(|m| m.role == ChatRole::Tool && m.content == value)
                            {
                                json!({
                                    "ok": true,
                                    "reused": true,
                                    "message": "The identical observation is already in this context. This call produced no new evidence."
                                })
                                .to_string()
                            } else {
                                value
                            }
                        }
                    }
                    Ok(value) if value.len() <= MAX_RESULT_BYTES => {
                        progress("tool_error", &detail);
                        host.diagnostic("tool_budget_exhausted", state.calls as u64);
                        state.output_full = true;
                        json!({"ok": false, "error": "tool_result_budget_exhausted"}).to_string()
                    }
                    Ok(_) => {
                        last_batch_failed = true;
                        progress("tool_error", &detail);
                        host.diagnostic("tool_output_too_large", state.calls as u64);
                        json!({"ok": false, "error": "tool_output_too_large"}).to_string()
                    }
                    Err(code) => {
                        last_batch_failed = true;
                        if let Some(key) = failure_signature.filter(|_| {
                            call.name != "github_actions" || permanent_actions_argument_error(code)
                        }) {
                            let entry = state.guard.failures.entry(key).or_insert((code, 0));
                            entry.0 = code;
                            entry.1 += 1;
                        }
                        progress("tool_error", &detail);
                        host.diagnostic(code, state.calls as u64);
                        if name == "github_propose_patch"
                            && (code.starts_with("github_invalid_")
                                || code.starts_with("github_patch_"))
                        {
                            patch_failures += 1;
                            host.diagnostic("patch_rejected", patch_failures as u64);
                            json!({
                                "ok": false, "error": code,
                                "hint": "Use one small unique edit. Required strings: base_sha, message, files[].path, files[].edits[].old and .new. Inspect github_staged before correcting. After two failures switch to a complete github_propose_commit only with verified full content, otherwise report partial work."
                            }).to_string()
                        } else {
                            json!({"ok": false, "error": code, "hint":actions_error_hint(&call,code).or_else(||tool_error_hint(code))})
                                .to_string()
                        }
                    }
                }
            };
            if !state.output_full
                && output.len() >= limits.remaining_output(&state)
                && limits.expand(&state, round)
            {
                host.diagnostic("task_budget_expanded", limits.active.rounds as u64);
                progress("budget_expanded", "");
            }
            state.add_output(&output, limits.active);
            messages.push(ChatMessage::tool_observation(call.id, output));
        }
        catalogue.finish_batch();
    }
    Err("Достигнут лимит вызовов инструментов".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn six_executed_calls_are_not_the_background_profile_limit() {
        let budget = TaskBudget::from_profile(0);
        assert_eq!(budget.rounds, 15);
        assert_eq!(budget.calls, 50);
        let state = TaskState {
            attempts: 6,
            calls: 6,
            ..Default::default()
        };
        assert!(state.stop(budget, 6).is_none());
        assert!(state.stalled(6));
        assert_eq!(BudgetStop::Stalled.code(), "stalled");
    }

    fn call(id: &str, name: &str, arguments: &str) -> NativeToolCall {
        NativeToolCall {
            id: id.into(),
            name: name.into(),
            arguments: arguments.into(),
        }
    }

    #[tokio::test]
    async fn image_analysis_never_dispatches_tool_or_repeats_model_request() {
        struct ImageModel {
            calls: usize,
            tool_response: bool,
        }
        impl PortableModelRound for ImageModel {
            async fn chat(
                &mut self,
                messages: &[ChatMessage],
                tools: &[ToolSpec],
                _options: ChatRequestOptions,
            ) -> Result<(ChatResult, bool), ProviderError> {
                self.calls += 1;
                assert!(tools.is_empty());
                assert_eq!(messages.last().expect("user").images.len(), 1);
                let mut result = ChatResult {
                    content: "image description".into(),
                    thinking: Some("hidden".into()),
                    ..Default::default()
                };
                if self.tool_response {
                    result.tool_calls.push(call("forbidden", "write", "{}"));
                }
                Ok((result, true))
            }
        }
        let mut user = ChatMessage::text(ChatRole::User, "describe");
        user.images
            .push(evohime_model_gateway::providers::ChatImage {
                mime_type: "image/jpeg".into(),
                data_base64: "example".into(),
            });
        let mut model = ImageModel {
            calls: 0,
            tool_response: false,
        };
        let answer = analyze_image_once(
            &mut model,
            vec![user.clone()],
            ChatRequestOptions::default(),
            &mut |_, _| {},
        )
        .await
        .expect("answer");
        assert_eq!(answer.content, "image description");
        assert!(answer.thinking.is_none());
        assert_eq!(model.calls, 1);
        model.tool_response = true;
        assert!(analyze_image_once(
            &mut model,
            vec![user.clone()],
            ChatRequestOptions::default(),
            &mut |_, _| {}
        )
        .await
        .is_err());
        assert_eq!(model.calls, 2);
        assert!(analyze_image_once(
            &mut model,
            vec![user.clone(), user],
            ChatRequestOptions::default(),
            &mut |_, _| {}
        )
        .await
        .is_err());
        assert_eq!(model.calls, 2);
    }

    #[derive(Default)]
    struct Host {
        executed: Vec<String>,
        batches: Vec<usize>,
        changes: bool,
        recoveries: usize,
    }

    impl PortableToolHost for Host {
        fn expects_changes(&self) -> bool {
            self.changes
        }

        async fn recover_with_hive(
            &mut self,
            _memory: &Value,
        ) -> Option<Result<String, &'static str>> {
            if !self.changes {
                return None;
            }
            self.recoveries += 1;
            Some(Ok("Inspect the target implementation".into()))
        }
        fn repeatable_read(&self, name: &str) -> bool {
            name == "read"
        }

        fn parallel_read(&self, name: &str) -> bool {
            name == "read"
        }

        async fn execute_reads(
            &mut self,
            calls: &[NativeToolCall],
            first: u64,
        ) -> Vec<Result<String, &'static str>> {
            self.batches.push(calls.len());
            let mut results = Vec::new();
            for (index, call) in calls.iter().enumerate() {
                results.push(self.execute(call, first + index as u64).await);
            }
            results
        }

        async fn execute(
            &mut self,
            call: &NativeToolCall,
            _call_number: u64,
        ) -> Result<String, &'static str> {
            self.executed.push(call.name.clone());
            if call.name == "github_actions" {
                let args: Value = serde_json::from_str(&call.arguments).expect("actions args");
                if args["operation"] == "logs" && args["job_id"].as_u64().is_none() {
                    return Err("github_invalid_actions_id");
                }
            }
            if call.name == "github_read_file_range" {
                let args: Value = serde_json::from_str(&call.arguments).expect("range args");
                let text = "class Example {\n    String label = \"Maximum\";\n}\n";
                return Ok(json!({"ok":true,"output":{"repository":args["repository"],
                    "branch":args["branch"],"base_sha":args["base_sha"],"path":args["path"],
                    "text":text,"offset":0,"end_offset":text.chars().count(),
                    "total_chars":text.chars().count(),"start_line":1,"next_offset":null}})
                .to_string());
            }
            if call.name == "github_search_file" {
                return Ok(
                    json!({"ok":true,"output":{"repository":"o/r","branch":"main",
                    "base_sha":"a".repeat(40),"path":"src/lib.rs","query":call.arguments,
                    "items":[{"line":42,"text":"fn run()"}]}})
                    .to_string(),
                );
            }
            if call.arguments.contains(r#""fail":true"#) {
                return Err("github_invalid_range");
            }
            if call.arguments.contains(r#""same":true"#) {
                return Ok(json!({"ok":true,"output":"unchanged"}).to_string());
            }
            Ok(json!({"ok": true, "output": {"arguments": call.arguments}}).to_string())
        }

        fn completion_after_tool(&self, call: &NativeToolCall) -> Option<String> {
            (call.name == "finalize").then(|| "Prepared, not published".into())
        }

        fn diagnostic(&self, _event: &'static str, _number: u64) {}
    }

    struct Model {
        responses: VecDeque<ChatResult>,
        tool_counts: Vec<usize>,
    }

    // A deterministic model that responds to the coordinator's strategy change.
    struct LoopScenario {
        rounds: usize,
        phase: u8,
    }
    impl PortableModelRound for LoopScenario {
        async fn chat(
            &mut self,
            messages: &[ChatMessage],
            _tools: &[ToolSpec],
            _options: ChatRequestOptions,
        ) -> Result<(ChatResult, bool), ProviderError> {
            self.rounds += 1;
            let redirected = messages.iter().any(|m| {
                m.content
                    .contains("Recent tool calls produced no new evidence")
            });
            let name = if redirected {
                self.phase += 1;
                if self.phase == 1 {
                    "write"
                } else {
                    "finalize"
                }
            } else {
                "read"
            };
            Ok((
                ChatResult {
                    tool_calls: vec![call(&self.rounds.to_string(), name, "{}")],
                    ..Default::default()
                },
                true,
            ))
        }
    }

    #[tokio::test]
    async fn repeated_research_redirects_to_implementation_and_handoff() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host::default();
        let mut model = LoopScenario {
            rounds: 0,
            phase: 0,
        };
        let specs: Vec<_> = ["read", "write", "finalize"]
            .iter()
            .map(|name| ToolSpec::function(*name, "test", json!({"type":"object"})))
            .collect();
        let result = run(
            &mut model,
            "test",
            Vec::new(),
            ChatRequestOptions::default(),
            &specs,
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |_, _| {},
        )
        .await
        .expect("handoff");
        assert!(result.content.starts_with("Prepared, not published"));
        assert!(result.content.contains("Метрики Core"));
        assert_eq!(host.executed, ["read", "write", "finalize"]);
        assert!(model.rounds <= 6);
    }

    impl PortableModelRound for Model {
        async fn chat(
            &mut self,
            _messages: &[ChatMessage],
            tools: &[ToolSpec],
            _options: ChatRequestOptions,
        ) -> Result<(ChatResult, bool), ProviderError> {
            self.tool_counts.push(tools.len());
            let response = self
                .responses
                .pop_front()
                .ok_or_else(|| ProviderError::Config("unexpected model request".into()))?;
            Ok((response, true))
        }
    }

    #[derive(Default)]
    struct AuxiliaryHost {
        executed: Vec<String>,
        seen_headroom: Vec<(usize, usize)>,
        deny: bool,
        scope: Option<Value>,
    }

    impl PortableToolHost for AuxiliaryHost {
        fn repeatable_read(&self, _: &str) -> bool {
            false
        }
        fn reserve_auxiliary_work(
            &mut self,
            call: &NativeToolCall,
            rounds: usize,
            calls: usize,
            overlaps: &dyn Fn(&Value) -> bool,
        ) -> Result<(usize, usize), &'static str> {
            if call.name != "hive_delegate" {
                return Ok((0, 0));
            }
            self.seen_headroom.push((rounds, calls));
            if self.deny {
                return Err("team_budget_exhausted");
            }
            if self.scope.as_ref().is_some_and(overlaps) {
                return Err("team_duplicate_evidence");
            }
            Ok((2, 2))
        }
        async fn execute(&mut self, call: &NativeToolCall, _: u64) -> Result<String, &'static str> {
            self.executed.push(call.name.clone());
            if call.name == "hive_delegate" {
                return Err("team_unavailable");
            }
            if call.name == "github_account_read" {
                return Ok(
                    json!({"ok":true,"output":{"repository":"o/r","branch":"main",
                    "base_sha":"a".repeat(40),"text":"observed prefix","truncated":true}})
                    .to_string(),
                );
            }
            Ok(json!({"ok":true,"output":{"id":call.id}}).to_string())
        }
        fn diagnostic(&self, _: &'static str, _: u64) {}
    }

    #[tokio::test]
    async fn auxiliary_reservation_charges_failed_admission_and_preserves_pending_calls() {
        let registry = ModuleRegistry::linked_portable().unwrap();
        let specs: Vec<_> = ["hive_delegate", "write"]
            .iter()
            .map(|name| ToolSpec::function(*name, "test", json!({"type":"object"})))
            .collect();
        let mut host = AuxiliaryHost::default();
        let mut model = Model {
            responses: VecDeque::from([
                ChatResult {
                    tool_calls: vec![call("1", "hive_delegate", "{}"), call("2", "write", "{}")],
                    ..Default::default()
                },
                ChatResult {
                    tool_calls: vec![call("3", "write", "{}")],
                    ..Default::default()
                },
                ChatResult {
                    tool_calls: vec![call("4", "write", "{}")],
                    ..Default::default()
                },
                ChatResult {
                    content: "summary".into(),
                    ..Default::default()
                },
            ]),
            tool_counts: Vec::new(),
        };
        let budget = TaskBudget {
            rounds: 5,
            calls: 8,
            ..TaskBudget::scheduled_hive()
        };
        let result = run(
            &mut model,
            "test",
            Vec::new(),
            ChatRequestOptions::default(),
            &specs,
            &registry,
            &mut host,
            budget,
            &mut |_, _| {},
        )
        .await
        .unwrap();
        assert_eq!(host.seen_headroom, [(4, 6)]);
        assert_eq!(host.executed, ["hive_delegate", "write", "write", "write"]);
        assert_eq!(model.tool_counts.len(), 4);
        assert!(result.content.contains("summary"));
        assert_eq!(model.tool_counts.last(), Some(&0));
    }

    #[test]
    fn legacy_parent_file_read_and_search_exclude_delegated_file_without_reconstruction() {
        let mut state = TaskState::default();
        let output=json!({"ok":true,"output":{"repository":"o/r","branch":"main","base_sha":"a".repeat(40),
            "text":"prefix","truncated":true}}).to_string();
        state.observe(
            &call(
                "1",
                "github_account_read",
                r#"{"operation":"file","path":"./src/a"}"#,
            ),
            &output,
            0,
        );
        let scope = json!({"repository":"o/r","branch":"main","base_sha":"a".repeat(40),
            "path":"src/a","offset":9000,"length":10});
        assert!(state.coverage.overlaps(&scope));
        assert!(state.coverage.lookup(&scope.to_string()).is_none());
        let output=json!({"ok":true,"output":{"repository":"o/r","branch":"main","base_sha":"a".repeat(40),
            "path":"src/b","items":[{"line":1,"text":"result"}]}}).to_string();
        state.observe(
            &call("2", "github_search_file", r#"{"path":"src/b"}"#),
            &output,
            1,
        );
        let mut scope = scope;
        scope["path"] = json!("src/b");
        assert!(state.coverage.overlaps(&scope));
        scope["base_sha"] = json!("b".repeat(40));
        assert!(!state.coverage.overlaps(&scope));
    }

    #[tokio::test]
    async fn observed_or_queued_parent_file_blocks_delegate_before_host_dispatch() {
        let registry = ModuleRegistry::linked_portable().unwrap();
        let specs: Vec<_> = ["github_account_read", "hive_delegate"]
            .iter()
            .map(|name| ToolSpec::function(*name, "test", json!({"type":"object"})))
            .collect();
        let scope = json!({"repository":"o/r","branch":"main","base_sha":"a".repeat(40),
            "path":"src/a","offset":9000,"length":10});
        let read = call(
            "1",
            "github_account_read",
            r#"{"operation":"file","repository":"o/r","branch":"main","path":"src/a"}"#,
        );
        let delegate = call("2", "hive_delegate", "{}");
        for pending in [false, true] {
            let mut host = AuxiliaryHost {
                scope: Some(scope.clone()),
                ..Default::default()
            };
            let mut responses = VecDeque::new();
            if pending {
                responses.push_back(ChatResult {
                    tool_calls: vec![delegate.clone(), read.clone()],
                    ..Default::default()
                });
            } else {
                responses.push_back(ChatResult {
                    tool_calls: vec![read.clone()],
                    ..Default::default()
                });
                responses.push_back(ChatResult {
                    tool_calls: vec![delegate.clone()],
                    ..Default::default()
                });
            }
            responses.push_back(ChatResult {
                content: "summary".into(),
                ..Default::default()
            });
            let mut model = Model {
                responses,
                tool_counts: Vec::new(),
            };
            let _ = run(
                &mut model,
                "test",
                Vec::new(),
                ChatRequestOptions::default(),
                &specs,
                &registry,
                &mut host,
                TaskBudget::scheduled_hive(),
                &mut |_, _| {},
            )
            .await
            .unwrap();
            assert_eq!(host.executed, ["github_account_read"]);
            assert_eq!(host.seen_headroom.len(), 1);
        }
    }

    #[tokio::test]
    async fn scheduled_specialist_tool_free_analysis_never_dispatches_hallucinated_tool() {
        let registry = ModuleRegistry::linked_portable().unwrap();
        let mut host = Host::default();
        for response in [
            ChatResult {
                content: "analysis".into(),
                ..Default::default()
            },
            ChatResult {
                tool_calls: vec![call("1", "write", "{}")],
                ..Default::default()
            },
        ] {
            let mut model = Model {
                responses: VecDeque::from([response]),
                tool_counts: Vec::new(),
            };
            let _ = run(
                &mut model,
                "test",
                Vec::new(),
                ChatRequestOptions::default(),
                &[],
                &registry,
                &mut host,
                TaskBudget::scheduled_hive_specialist(),
                &mut |_, _| {},
            )
            .await;
            assert_eq!(model.tool_counts, [0]);
            assert!(host.executed.is_empty());
        }
    }

    #[tokio::test]
    async fn auxiliary_rejection_never_dispatches_host_io() {
        let registry = ModuleRegistry::linked_portable().unwrap();
        let specs = vec![ToolSpec::function(
            "hive_delegate",
            "test",
            json!({"type":"object"}),
        )];
        let mut host = AuxiliaryHost {
            deny: true,
            ..Default::default()
        };
        let mut model = Model {
            responses: VecDeque::from([
                ChatResult {
                    tool_calls: vec![call("1", "hive_delegate", "{}")],
                    ..Default::default()
                },
                ChatResult {
                    content: "blocked".into(),
                    ..Default::default()
                },
            ]),
            tool_counts: Vec::new(),
        };
        let _ = run(
            &mut model,
            "test",
            Vec::new(),
            ChatRequestOptions::default(),
            &specs,
            &registry,
            &mut host,
            TaskBudget::scheduled_hive(),
            &mut |_, _| {},
        )
        .await
        .unwrap();
        assert!(host.executed.is_empty());
    }

    #[derive(Default)]
    struct TreeCorrectionHost {
        paths: Vec<String>,
        parallel_batches: usize,
        revoke_after_failure: bool,
    }

    impl PortableToolHost for TreeCorrectionHost {
        fn repeatable_read(&self, name: &str) -> bool {
            name == "github_find_files"
        }
        fn parallel_read(&self, name: &str) -> bool {
            self.repeatable_read(name)
        }
        fn current_tool_allowed(&self, name: &str) -> bool {
            name != "github_find_files" || !self.revoke_after_failure || self.paths.is_empty()
        }
        async fn execute_reads(
            &mut self,
            calls: &[NativeToolCall],
            first: u64,
        ) -> Vec<Result<String, &'static str>> {
            self.parallel_batches += 1;
            let mut results = Vec::new();
            for (index, call) in calls.iter().enumerate() {
                results.push(self.execute(call, first + index as u64).await);
            }
            results
        }
        async fn execute(&mut self, call: &NativeToolCall, _: u64) -> Result<String, &'static str> {
            let args: Value = serde_json::from_str(&call.arguments).map_err(|_| "invalid")?;
            let path = args["prefix"].as_str().ok_or("invalid")?;
            self.paths.push(path.to_owned());
            if path.starts_with("../") {
                return Err("github_invalid_path");
            }
            Ok(json!({"ok":true,"output":{"items":[{"path":"src/lib.rs"}]}}).to_string())
        }
        fn diagnostic(&self, _: &'static str, _: u64) {}
    }

    #[tokio::test]
    async fn invalid_tree_path_can_be_corrected_once_after_search_pause() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        for (revoke, corrected) in [
            (false, ""),
            (true, ""),
            (false, "../invalid"),
            (false, "../still-invalid"),
        ] {
            let mut host = TreeCorrectionHost {
                revoke_after_failure: revoke,
                ..Default::default()
            };
            let mut responses: VecDeque<_> = (0..3)
                .map(|index| ChatResult {
                    tool_calls: vec![call(
                        &index.to_string(),
                        "github_find_files",
                        r#"{"prefix":"../invalid"}"#,
                    )],
                    ..Default::default()
                })
                .collect();
            responses.push_back(ChatResult {
                tool_calls: vec![
                    call(
                        "correct",
                        "github_find_files",
                        &json!({"prefix":corrected}).to_string(),
                    ),
                    call("extra", "github_find_files", r#"{"prefix":"src"}"#),
                ],
                ..Default::default()
            });
            responses.push_back(ChatResult {
                content: "done".into(),
                ..Default::default()
            });
            let mut provider = Model {
                responses,
                tool_counts: Vec::new(),
            };
            let specs = [
                ToolSpec::function("github_find_files", "Tree", json!({"type":"object"})),
                ToolSpec::function("read", "Other", json!({"type":"object"})),
            ];
            run(
                &mut provider,
                "test-model",
                Vec::new(),
                ChatRequestOptions::default(),
                &specs,
                &registry,
                &mut host,
                TaskBudget::adaptive(),
                &mut |_, _| {},
            )
            .await
            .expect("bounded task");
            assert_eq!(host.parallel_batches, 0);
            if revoke {
                assert_eq!(host.paths, ["../invalid"]);
                assert_eq!(provider.tool_counts[3], 1);
            } else {
                if corrected == "../invalid" {
                    assert_eq!(host.paths, ["../invalid"]);
                } else {
                    assert_eq!(host.paths, ["../invalid", corrected]);
                }
                assert_eq!(provider.tool_counts[3], 2);
            }
        }
    }

    #[test]
    fn tree_correction_requires_invalid_path_and_no_source_evidence() {
        let mut state = TaskState::default();
        assert!(!state.can_correct_tree());
        state.guard.failures.insert(
            ("github_find_files".into(), "{}".into()),
            ("github_auth_failed", 1),
        );
        assert!(!state.can_correct_tree());
        state.guard.failures.insert(
            ("github_find_files".into(), "{}".into()),
            ("github_invalid_path", 1),
        );
        assert!(state.can_correct_tree());
        state.observe(
            &call("tree", "github_find_files", "{}"),
            r#"{"ok":true,"output":{"items":[{"path":"src/lib.rs"}]}}"#,
            0,
        );
        assert!(!state.can_correct_tree());
        state.tree_has_paths = false;
        state.tree_recovery_used = true;
        assert!(!state.can_correct_tree());
    }

    #[tokio::test]
    async fn coordinator_dispatches_only_advertised_tools_and_suppresses_identical_reads() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host::default();
        let mut provider = Model {
            responses: VecDeque::from([
                ChatResult {
                    tool_calls: vec![
                        call("1", "read", r#"{"a":1,"b":2}"#),
                        call("2", "read", r#"{"b":2,"a":1}"#),
                        call("3", "hidden_write", "{}"),
                    ],
                    ..Default::default()
                },
                ChatResult {
                    content: "done".into(),
                    ..Default::default()
                },
            ]),
            tool_counts: Vec::new(),
        };
        let specs = [ToolSpec::function(
            "read",
            "Read",
            json!({"type": "object"}),
        )];
        let result = run(
            &mut provider,
            "test-model",
            Vec::new(),
            ChatRequestOptions::default(),
            &specs,
            &registry,
            &mut host,
            TaskBudget::from_profile(0),
            &mut |_, _| {},
        )
        .await
        .expect("answer");
        assert!(result.content.starts_with("done"));
        assert!(result.content.contains("необработанную ошибку"));
        assert_eq!(host.executed, ["read"]);
        assert_eq!(provider.tool_counts, [1, 1]);
    }

    #[tokio::test]
    async fn actions_invalid_id_is_rejected_once_but_valid_live_refresh_is_not_cached() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host::default();
        let mut provider = Model {
            responses: VecDeque::from([
                ChatResult {
                    tool_calls: vec![
                        call("1", "github_actions", r#"{"operation":"logs","run_id":42}"#),
                        call("2", "github_actions", r#"{"run_id":42,"operation":"logs"}"#),
                        call("3", "github_actions", r#"{"operation":"logs","run_id":42}"#),
                        call("4", "github_actions", r#"{"operation":"logs","job_id":12}"#),
                        call("5", "github_actions", r#"{"operation":"logs","job_id":12}"#),
                    ],
                    ..Default::default()
                },
                ChatResult {
                    content: "done".into(),
                    ..Default::default()
                },
            ]),
            tool_counts: Vec::new(),
        };
        let specs = [ToolSpec::function(
            "github_actions",
            "Actions",
            json!({"type":"object"}),
        )];
        run(
            &mut provider,
            "test-model",
            Vec::new(),
            ChatRequestOptions::default(),
            &specs,
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |_, _| {},
        )
        .await
        .expect("answer");
        assert_eq!(
            host.executed,
            ["github_actions", "github_actions", "github_actions"]
        );
        let hint = actions_error_hint(
            &call("1", "github_actions", r#"{"operation":"logs","run_id":42}"#),
            "github_invalid_actions_id",
        )
        .expect("correct ID hint");
        assert!(hint.contains("job_id"));
        assert!(hint.contains("operation=jobs"));
        assert!(!permanent_actions_argument_error("github_not_found"));
        assert!(!permanent_actions_argument_error("github_log_unavailable"));
    }

    #[tokio::test]
    async fn compact_catalogue_discovery_advertises_only_on_next_round() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host::default();
        let mut provider = Model {
            responses: VecDeque::from([
                ChatResult {
                    tool_calls: vec![
                        call("1", "tool_search", r#"{"query":"read_19"}"#),
                        call("2", "read_19", "{}"),
                        call("3", "github_propose_commit", "{}"),
                    ],
                    usage: Some(LlmUsage::from_parts(100, 10)),
                    ..Default::default()
                },
                ChatResult {
                    tool_calls: vec![call("4", "read_19", "{}")],
                    usage: Some(LlmUsage::from_parts(110, 10)),
                    ..Default::default()
                },
                ChatResult {
                    content: "done".into(),
                    usage: Some(LlmUsage::from_parts(120, 10)),
                    ..Default::default()
                },
            ]),
            tool_counts: Vec::new(),
        };
        let specs: Vec<_> = (0..20)
            .map(|i| ToolSpec::function(format!("read_{i:02}"), "Read", json!({"type":"object"})))
            .collect();
        let (mut errors, mut starts, mut usage_total) = (0, 0, 0u32);
        let result = run(
            &mut provider,
            "test",
            vec![ChatMessage::text(ChatRole::User, "read")],
            ChatRequestOptions::default(),
            &specs,
            &registry,
            &mut host,
            TaskBudget::from_profile(0),
            &mut |kind, detail| {
                errors += usize::from(kind == "tool_error");
                starts += usize::from(kind == "tool_start");
                if kind == "usage" {
                    if let Ok(Some(value)) = serde_json::from_str::<Option<LlmUsage>>(detail) {
                        usage_total += value.total_tokens;
                    }
                }
            },
        )
        .await
        .expect("answer");
        assert!(result.content.starts_with("done"));
        assert_eq!(host.executed, ["read_19"]);
        assert_eq!(provider.tool_counts, [9, 10, 10]);
        assert_eq!(errors, 2);
        assert_eq!(starts, 2);
        assert_eq!(usage_total, 360);
        let mut state = TaskState::default();
        state.observe(
            &call("5", "tool_search", r#"{"query":"read_18"}"#),
            r#"{"ok":true,"output":{"results":[{"id":"read_18"}]}}"#,
            3,
        );
        assert_eq!(state.progress_units, 0);
        assert_eq!(state.last_progress_round, 0);
    }

    #[tokio::test]
    async fn finalized_tool_hands_off_without_more_calls_or_model_requests() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host::default();
        let mut provider = Model {
            responses: VecDeque::from([ChatResult {
                tool_calls: vec![call("1", "finalize", "{}"), call("2", "read", "{}")],
                ..Default::default()
            }]),
            tool_counts: Vec::new(),
        };
        let specs = [
            ToolSpec::function("finalize", "Finalize", json!({"type": "object"})),
            ToolSpec::function("read", "Read", json!({"type": "object"})),
        ];
        let result = run(
            &mut provider,
            "test-model",
            Vec::new(),
            ChatRequestOptions::default(),
            &specs,
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |_, _| {},
        )
        .await
        .expect("terminal report");
        assert!(result.content.starts_with("Prepared, not published"));
        assert!(result.content.contains("Метрики Core"));
        assert_eq!(host.executed, ["finalize"]);
        assert_eq!(provider.tool_counts, [2]);
        assert!(result.tool_calls.is_empty());
    }

    #[tokio::test]
    async fn parallel_batch_keeps_individual_errors_in_order() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host::default();
        let mut provider = Model {
            responses: VecDeque::from([
                ChatResult {
                    tool_calls: vec![
                        call("1", "read", r#"{"page":1}"#),
                        call("2", "read", r#"{"fail":true}"#),
                        call("3", "read", r#"{"page":3}"#),
                    ],
                    ..Default::default()
                },
                ChatResult {
                    content: "done".into(),
                    ..Default::default()
                },
            ]),
            tool_counts: Vec::new(),
        };
        let specs = [ToolSpec::function("read", "Read", json!({"type":"object"}))];
        let mut errors = 0;
        run(
            &mut provider,
            "test-model",
            Vec::new(),
            ChatRequestOptions::default(),
            &specs,
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |kind, _| errors += usize::from(kind == "tool_error"),
        )
        .await
        .expect("answer");
        assert_eq!(host.batches, [3]);
        assert_eq!(host.executed, ["read", "read", "read"]);
        assert_eq!(errors, 1);
    }

    #[test]
    fn compacted_plan_retains_pending_criteria_and_locations() {
        let evidence = compact_plan_evidence(&json!({"start_line":20,
            "text":"# Plan\n- [x] Done\n- [ ] Fix range\n## Checks\n- [ ] Verify revision"}));
        assert_eq!(evidence[0]["kind"], "pending");
        assert_eq!(evidence[0]["line"], 22);
        assert_eq!(evidence[1]["text"], "- [ ] Verify revision");
    }

    #[test]
    fn pagination_must_advance_and_null_ends_the_file() {
        let request = call("1", "github_search_file", r#"{"offset":10}"#);
        assert!(invalid_next_offset(
            &request,
            &json!({"output":{"next_offset":10}}).to_string()
        ));
        assert!(invalid_next_offset(
            &request,
            &json!({"output":{"next_offset":5}}).to_string()
        ));
        assert!(!invalid_next_offset(
            &request,
            &json!({"output":{"next_offset":20}}).to_string()
        ));
        assert!(!invalid_next_offset(
            &request,
            &json!({"output":{"next_offset":null}}).to_string()
        ));
    }

    #[test]
    fn search_reranking_does_not_count_as_new_evidence() {
        let mut state = TaskState::default();
        let first = json!({"ok":true,"output":{"repository":"o/r","base_sha":"abc",
            "items":[{"path":"src/lib.rs","line":4,"text":"fn example()","score":0.8}]}})
        .to_string();
        let second = json!({"ok":true,"output":{"repository":"o/r","base_sha":"abc",
            "items":[{"path":"src/lib.rs","line":4,"text":"fn example()","score":0.2,"rank":2}]}})
        .to_string();
        state.observe(&call("1", "search", "{}"), &first, 0);
        let progress = state.progress_units;
        state.observe(&call("2", "search", "{\"page\":2}"), &second, 1);
        assert_eq!(state.progress_units, progress);
    }

    #[test]
    fn compacted_prose_keeps_decision_and_location() {
        let output = json!({"start_line": 20, "text":
            "Ordinary introduction with some background.\nThe cache must be invalidated because revisions change.\n"});
        let excerpts = compact_text_evidence(&output);
        assert_eq!(excerpts[0]["line"], 21);
        assert!(excerpts[0]["text"]
            .as_str()
            .unwrap_or_default()
            .contains("revisions"));
    }

    struct PendingModel;
    impl PortableModelRound for PendingModel {
        async fn chat(
            &mut self,
            _: &[ChatMessage],
            _: &[ToolSpec],
            _: ChatRequestOptions,
        ) -> Result<(ChatResult, bool), ProviderError> {
            std::future::pending().await
        }
    }

    #[derive(Default)]
    struct MetricsHost(std::cell::RefCell<std::collections::HashMap<&'static str, u64>>);
    impl PortableToolHost for MetricsHost {
        fn repeatable_read(&self, _: &str) -> bool {
            false
        }
        async fn execute(&mut self, _: &NativeToolCall, _: u64) -> Result<String, &'static str> {
            Err("unexpected")
        }
        fn include_text_metrics(&self) -> bool {
            false
        }
        fn diagnostic(&self, name: &'static str, value: u64) {
            self.0.borrow_mut().insert(name, value);
        }
    }

    #[tokio::test]
    async fn clean_chat_answer_retains_structured_metrics() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = MetricsHost::default();
        let mut provider = Model {
            responses: VecDeque::from([ChatResult {
                content: "Verified answer".into(),
                usage: Some(LlmUsage::from_parts(100, 10)),
                ..Default::default()
            }]),
            tool_counts: Vec::new(),
        };
        let mut usage_events = 0;
        let result = run(
            &mut provider,
            "test",
            Vec::new(),
            ChatRequestOptions::default(),
            &[],
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |kind, _| {
                if kind == "usage" {
                    usage_events += 1;
                }
            },
        )
        .await
        .expect("answer");
        assert_eq!(result.content, "Verified answer");
        assert_eq!(usage_events, 1);
        let metrics = host.0.borrow();
        assert_eq!(metrics.get("task_metric_model_requests"), Some(&1));
        assert_eq!(metrics.get("task_metric_input_tokens"), Some(&100));
        assert_eq!(metrics.get("task_metric_output_tokens"), Some(&10));
        assert_eq!(metrics.get("task_metric_usage_reports"), Some(&1));
        assert_eq!(metrics.get("task_metric_cache_reports"), Some(&0));
    }

    #[tokio::test]
    async fn deadline_reports_partial_metrics() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = MetricsHost::default();
        let result = run_with_timeout(
            &mut PendingModel,
            "test",
            Vec::new(),
            ChatRequestOptions::default(),
            &[],
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |_, _| {},
            Some(Duration::from_millis(1)),
        )
        .await;
        assert!(result.is_err());
        assert_eq!(host.0.borrow().get("task_metric_model_requests"), Some(&1));
        assert_eq!(host.0.borrow().get("task_metric_usage_reports"), Some(&0));
    }

    // Deterministic paired workload. The baseline retains every tool result;
    // the coordinator receives the same requests and must deliver the same handoff.
    struct LongScenario {
        round: usize,
        prompt_tool_bytes: usize,
        baseline_tool_bytes: usize,
        baseline_history: usize,
    }

    fn long_observation(index: usize) -> String {
        json!({"ok":true,"output":{"items":[{"path":format!("src/{index}.rs"),
            "text":"verified source evidence ".repeat(120)}]}})
        .to_string()
    }

    #[derive(Default)]
    struct LongHost {
        reads: usize,
        writes: usize,
    }

    impl PortableToolHost for LongHost {
        fn repeatable_read(&self, name: &str) -> bool {
            name == "read"
        }
        async fn execute(&mut self, call: &NativeToolCall, _: u64) -> Result<String, &'static str> {
            if call.name == "read" {
                self.reads += 1;
                let args: Value = serde_json::from_str(&call.arguments).map_err(|_| "invalid")?;
                Ok(long_observation(
                    args["index"].as_u64().unwrap_or_default() as usize
                ))
            } else {
                self.writes += 1;
                Ok(json!({"ok":true,"output":"staged"}).to_string())
            }
        }
        fn completion_after_tool(&self, call: &NativeToolCall) -> Option<String> {
            (call.name == "finalize").then(|| "Prepared, not published".into())
        }
        fn diagnostic(&self, _: &'static str, _: u64) {}
    }

    impl PortableModelRound for LongScenario {
        async fn chat(
            &mut self,
            messages: &[ChatMessage],
            _: &[ToolSpec],
            _: ChatRequestOptions,
        ) -> Result<(ChatResult, bool), ProviderError> {
            self.prompt_tool_bytes += messages
                .iter()
                .filter(|m| m.role == ChatRole::Tool)
                .map(|m| m.content.len())
                .sum::<usize>();
            self.baseline_tool_bytes += self.baseline_history;
            let name = if self.round < 40 {
                "read"
            } else if self.round == 40 {
                "write"
            } else {
                "finalize"
            };
            let index = self.round / 2;
            if name == "read" {
                self.baseline_history += long_observation(index).len();
            }
            self.round += 1;
            Ok((
                ChatResult {
                    tool_calls: vec![call(
                        &self.round.to_string(),
                        name,
                        &json!({"index":index}).to_string(),
                    )],
                    ..Default::default()
                },
                true,
            ))
        }
    }

    #[tokio::test]
    async fn long_cycle_preserves_delivery_with_less_repeated_tool_data() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let specs: Vec<_> = ["read", "write", "finalize"]
            .iter()
            .map(|name| ToolSpec::function(*name, "test", json!({"type":"object"})))
            .collect();
        let mut model = LongScenario {
            round: 0,
            prompt_tool_bytes: 0,
            baseline_tool_bytes: 0,
            baseline_history: 0,
        };
        let mut host = LongHost::default();
        let result = run(
            &mut model,
            "test",
            Vec::new(),
            ChatRequestOptions::default(),
            &specs,
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |_, _| {},
        )
        .await
        .expect("handoff");
        assert!(result.content.starts_with("Prepared, not published"));
        assert_eq!(host.reads, 20);
        assert_eq!(host.writes, 2);
        assert_eq!(model.round, 42);
        assert!(model.prompt_tool_bytes < model.baseline_tool_bytes);
        eprintln!("paired fixture: model_requests={}, tool_calls={} vs 42, tool_prompt_bytes={} vs {}, result=prepared",
            model.round, host.reads + host.writes, model.prompt_tool_bytes, model.baseline_tool_bytes);
    }

    #[test]
    fn metrics_report_distinguishes_missing_usage_from_zero() {
        let mut metrics = EfficiencyMetrics {
            model_requests: 2,
            read_cache_hits: 3,
            ..Default::default()
        };
        assert!(metrics.report().contains("токены: нет данных"));
        metrics.usage(LlmUsage::from_parts(100, 10));
        assert!(metrics.report().contains("токены: 110"));
        assert!(metrics.report().contains("попадания в кеш чтения: 3"));
    }

    #[test]
    fn review_attempts_are_included_once_and_missing_usage_is_not_zero() {
        let mut metrics = EfficiencyMetrics {
            model_requests: 1,
            ..Default::default()
        };
        metrics.usage(LlmUsage::from_parts(100, 10));
        let mut usage = LlmUsage::from_parts(20, 2);
        usage.cache_read_input_tokens = Some(5);
        metrics.review_attempt(Some(usage));
        metrics.review_attempt(None);
        assert_eq!(metrics.model_requests, 3);
        assert_eq!(metrics.review_requests, 2);
        assert_eq!(metrics.review_reported_usage, 1);
        assert_eq!(metrics.review_input_tokens, 20);
        assert_eq!(metrics.review_output_tokens, 2);
        assert_eq!(metrics.reported_usage, 2);
        assert_eq!(metrics.input_tokens, 120);
        assert_eq!(metrics.output_tokens, 12);
        assert_eq!(metrics.cache_reported, 1);
        assert_eq!(metrics.cached_tokens, 5);
    }

    #[test]
    fn efficiency_metrics_preserve_missing_cache_reporting() {
        let mut metrics = EfficiencyMetrics::default();
        metrics.usage(LlmUsage::from_parts(100, 10));
        let mut usage = LlmUsage::from_parts(50, 5);
        usage.cache_read_input_tokens = Some(40);
        metrics.usage(usage);
        usage.cache_read_input_tokens = Some(51);
        metrics.usage(usage);
        assert_eq!(metrics.input_tokens, 200);
        assert_eq!(metrics.output_tokens, 20);
        assert_eq!(metrics.reported_usage, 3);
        assert_eq!(metrics.cache_reported, 1);
        assert_eq!(metrics.cached_tokens, 40);
    }

    #[test]
    fn compacted_marker_keeps_restorable_original_in_guard() {
        let mut guard = ReadGuard::default();
        let signature = Some(("read".to_owned(), "p1".to_owned()));
        let full =
            json!({"ok":true,"output":{"path":"a.rs","text":"x".repeat(120000)}}).to_string();
        assert!(guard.record(signature.clone(), &full));
        let mut messages = vec![ChatMessage::tool_observation("1", full.clone())];
        let mut ids = HashSet::new();
        ids.insert(("1".to_owned(), observation_hash(&full)));
        assert!(compact_reads(&mut messages, &ids, read_window(0)) > 0);
        let compacted: Value = serde_json::from_str(&messages[0].content).expect("marker");
        assert_eq!(compacted["compacted"], true);
        assert!(guard.repeated(&signature));
        assert_eq!(
            guard.completed.get(signature.as_ref().unwrap()),
            Some(&full)
        );
    }

    #[test]
    fn identical_observations_do_not_earn_fresh_progress() {
        let mut guard = ReadGuard::default();
        let first = Some(("read".into(), "{\"offset\":0}".into()));
        let alias = Some(("read".into(), "{}".into()));
        assert!(guard.record(first.clone(), "same"));
        assert!(!guard.record(alias.clone(), "same"));
        assert!(guard.repeated(&first));
        assert!(guard.repeated(&alias));
        assert!(guard.record(Some(("read".into(), "next".into())), "new"));
    }

    #[tokio::test]
    async fn independent_reads_batch_in_order_without_crossing_write() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host::default();
        let mut provider = Model {
            responses: VecDeque::from([
                ChatResult {
                    tool_calls: vec![
                        call("1", "read", r#"{"offset":0}"#),
                        call("2", "read", r#"{"offset":1}"#),
                        call("3", "write", "{}"),
                        call("4", "read", r#"{"offset":2}"#),
                    ],
                    ..Default::default()
                },
                ChatResult {
                    content: "done".into(),
                    ..Default::default()
                },
            ]),
            tool_counts: Vec::new(),
        };
        let specs = [
            ToolSpec::function("read", "Read", json!({"type":"object"})),
            ToolSpec::function("write", "Write", json!({"type":"object"})),
        ];
        run(
            &mut provider,
            "test-model",
            Vec::new(),
            ChatRequestOptions::default(),
            &specs,
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |_, _| {},
        )
        .await
        .expect("answer");
        assert_eq!(host.batches, [2]);
        assert_eq!(host.executed, ["read", "read", "write", "read"]);
    }

    #[test]
    fn prompt_pressure_preserves_latest_read_and_compacts_older_data() {
        let data = json!({"ok":true,"output":{"text":"a".repeat(12000)}}).to_string();
        let mut messages = vec![
            ChatMessage::tool_observation("a", data.clone()),
            ChatMessage::tool_observation("b", data.clone()),
        ];
        let hash = observation_hash(&data);
        let ids = HashSet::from([("a".to_owned(), hash), ("b".to_owned(), hash)]);
        assert_eq!(compact_reads(&mut messages, &ids, read_window(0)), 0);
        assert!(compact_reads(&mut messages, &ids, read_window(40000)) > 0);
        assert_eq!(messages[1].content, data);
    }

    #[test]
    fn old_reads_compact_without_losing_protocol_or_write_evidence() {
        let mut messages = vec![ChatMessage::text(ChatRole::User, "original")];
        let mut ids = HashSet::new();
        for index in 0..8 {
            let id = index.to_string();
            let content = json!({"ok":true,"output":{"path":"src/lib.rs","offset":index,"text":"я".repeat(10000)}}).to_string();
            ids.insert((id.clone(), observation_hash(&content)));
            messages.push(ChatMessage::assistant_tool_calls(
                "",
                vec![call(&id, "read", "{}")],
            ));
            messages.push(ChatMessage::tool_observation(id, content));
        }
        messages.push(ChatMessage::tool_observation("write", "x".repeat(20000)));
        assert!(compact_reads(&mut messages, &ids, read_window(0)) > 0);
        assert_eq!(messages.len(), 18);
        assert_eq!(messages[0].content, "original");
        assert_eq!(messages[2].tool_call_id.as_deref(), Some("0"));
        let compact: Value = serde_json::from_str(&messages[2].content).expect("marker");
        assert_eq!(compact["compacted"], true);
        assert_eq!(compact["offset"], 0);
        assert_eq!(messages[17].content.len(), 20000);
        assert_eq!(compact_reads(&mut messages, &ids, read_window(0)), 0);
    }

    #[tokio::test]
    async fn permanent_read_error_is_not_repeated_and_marks_partial() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host::default();
        let mut provider = Model {
            responses: VecDeque::from([
                ChatResult {
                    tool_calls: vec![call("1", "read", r#"{"fail":true}"#)],
                    ..Default::default()
                },
                ChatResult {
                    tool_calls: vec![call("2", "read", r#"{"fail":true}"#)],
                    ..Default::default()
                },
                ChatResult {
                    content: "partial".into(),
                    ..Default::default()
                },
            ]),
            tool_counts: Vec::new(),
        };
        let specs = [ToolSpec::function("read", "Read", json!({"type":"object"}))];
        let mut partial = false;
        run(
            &mut provider,
            "test-model",
            Vec::new(),
            ChatRequestOptions::default(),
            &specs,
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |kind, _| partial |= kind == "partial",
        )
        .await
        .expect("answer");
        assert_eq!(host.executed, ["read"]);
        assert!(partial);
    }

    #[tokio::test]
    async fn oversized_batch_gets_tool_free_summary_without_any_dispatch() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host::default();
        let mut provider = Model {
            responses: VecDeque::from([
                ChatResult {
                    tool_calls: (0..51)
                        .map(|index| call(&index.to_string(), "read", "{}"))
                        .collect(),
                    ..Default::default()
                },
                ChatResult {
                    content: "partial\n<｜｜DSML｜｜ calls>not executed".into(),
                    tool_calls: vec![call("ignored", "read", "{}")],
                    ..Default::default()
                },
            ]),
            tool_counts: Vec::new(),
        };
        let specs = [ToolSpec::function(
            "read",
            "Read",
            json!({"type": "object"}),
        )];
        let result = run(
            &mut provider,
            "test-model",
            Vec::new(),
            ChatRequestOptions::default(),
            &specs,
            &registry,
            &mut host,
            TaskBudget::from_profile(0),
            &mut |_, _| {},
        )
        .await
        .expect("summary");
        assert!(host.executed.is_empty());
        assert_eq!(provider.tool_counts, [1, 0]);
        assert!(result.tool_calls.is_empty());
        assert!(result.content.contains("Результат может быть неполным"));
        assert!(!result.content.contains("DSML"));
        assert!(!result.content.contains("not executed"));
    }

    #[tokio::test]
    async fn raw_tool_markup_is_partial_and_never_dispatched() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host::default();
        let mut provider = Model {
            responses: VecDeque::from([ChatResult {
                content: "<｜｜DSML｜｜ calls>secret".into(),
                ..Default::default()
            }]),
            tool_counts: Vec::new(),
        };
        let mut partial = false;
        let result = run(
            &mut provider,
            "test-model",
            Vec::new(),
            ChatRequestOptions::default(),
            &[ToolSpec::function("read", "Read", json!({"type":"object"}))],
            &registry,
            &mut host,
            TaskBudget::from_profile(0),
            &mut |kind, _| {
                if kind == "partial" {
                    partial = true;
                }
            },
        )
        .await
        .expect("partial response");
        assert!(partial);
        assert!(host.executed.is_empty());
        assert!(!result.content.contains("secret"));
        assert!(!result.content.contains("DSML"));
    }

    // Reproduce a small UI change whose exact source is requested again after
    // investigation. The model receives the full cached content, then stages
    // the edit without a remote re-read or a premature Hive recovery.
    #[tokio::test]
    async fn implementation_recovery_replays_exact_cached_source_once() {
        struct EditScenario {
            round: usize,
        }
        impl PortableModelRound for EditScenario {
            async fn chat(
                &mut self,
                messages: &[ChatMessage],
                _tools: &[ToolSpec],
                _options: ChatRequestOptions,
            ) -> Result<(ChatResult, bool), ProviderError> {
                let round = self.round;
                self.round += 1;
                let range = json!({"repository":"o/r","branch":"main",
                    "base_sha":"a".repeat(40),"path":"Example.java","offset":0,"length":1000});
                let (name, args) = match round {
                    0..=4 => ("read", json!({"path":format!("rule{round}")})),
                    5..=6 => ("github_read_file_range", range),
                    7 => {
                        let last = messages
                            .iter()
                            .rev()
                            .find(|m| m.role == ChatRole::Tool)
                            .expect("cached tool observation");
                        let result: Value = serde_json::from_str(&last.content).expect("result");
                        assert_eq!(
                            result["output"]["text"],
                            "class Example {\n    String label = \"Maximum\";\n}\n"
                        );
                        ("github_read_file_range", range)
                    }
                    8 => {
                        let last = messages
                            .iter()
                            .rev()
                            .find(|m| m.role == ChatRole::Tool)
                            .expect("cached reference");
                        let result: Value = serde_json::from_str(&last.content).expect("result");
                        assert_eq!(result["reused"], true);
                        ("github_propose_patch", json!({"path":"Example.java"}))
                    }
                    _ => ("finalize", json!({})),
                };
                Ok((
                    ChatResult {
                        tool_calls: vec![call(&round.to_string(), name, &args.to_string())],
                        ..Default::default()
                    },
                    true,
                ))
            }
        }
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host {
            changes: true,
            ..Default::default()
        };
        let mut provider = EditScenario { round: 0 };
        let specs: Vec<_> = [
            "read",
            "github_read_file_range",
            "github_propose_patch",
            "finalize",
        ]
        .iter()
        .map(|name| ToolSpec::function(*name, "test", json!({"type":"object"})))
        .collect();
        let result = run(
            &mut provider,
            "test",
            vec![ChatMessage::text(ChatRole::User, "Implement change")],
            ChatRequestOptions::default(),
            &specs,
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |_, _| {},
        )
        .await
        .expect("prepared");
        assert_eq!(
            host.executed
                .iter()
                .filter(|name| name.as_str() == "github_read_file_range")
                .count(),
            1
        );
        assert!(host
            .executed
            .iter()
            .any(|name| name == "github_propose_patch"));
        assert_eq!(host.recoveries, 0);
        assert!(result.content.starts_with("Prepared, not published"));
    }

    #[tokio::test]
    async fn adaptive_task_continues_past_initial_budget() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host::default();
        let mut responses: VecDeque<_> = (0..20)
            .map(|index| ChatResult {
                tool_calls: vec![call(
                    &index.to_string(),
                    "read",
                    &json!({"page": index}).to_string(),
                )],
                ..Default::default()
            })
            .collect();
        responses.push_back(ChatResult {
            content: "done".into(),
            ..Default::default()
        });
        let mut provider = Model {
            responses,
            tool_counts: Vec::new(),
        };
        let mut expanded = 0;
        let result = run(
            &mut provider,
            "test-model",
            Vec::new(),
            ChatRequestOptions::default(),
            &[ToolSpec::function("read", "Read", json!({"type":"object"}))],
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |kind, _| {
                if kind == "budget_expanded" {
                    expanded += 1;
                }
            },
        )
        .await
        .expect("answer");
        assert!(result.content.starts_with("done"));
        assert!(result.content.contains("Метрики Core"));
        assert_eq!(host.executed.len(), 20);
        assert_eq!(expanded, 1);
    }

    #[tokio::test]
    async fn invalid_patches_change_strategy_and_stop_without_progress() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host::default();
        let mut provider = Model {
            responses: (0..12)
                .map(|index| ChatResult {
                    content: "still working".into(),
                    tool_calls: vec![call(
                        &index.to_string(),
                        "github_propose_patch",
                        r#"{"fail":true}"#,
                    )],
                    ..Default::default()
                })
                .collect(),
            tool_counts: Vec::new(),
        };
        let mut stop = String::new();
        let result = run(
            &mut provider,
            "test-model",
            Vec::new(),
            ChatRequestOptions::default(),
            &[ToolSpec::function(
                "github_propose_patch",
                "Patch",
                json!({"type":"object"}),
            )],
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |kind, detail| {
                if kind == "budget" {
                    stop = detail.to_owned();
                }
            },
        )
        .await
        .expect("summary");
        assert_eq!(stop, "stalled");
        assert_eq!(host.executed.len(), 6);
        assert!(result.tool_calls.is_empty());
    }

    #[tokio::test]
    async fn adaptive_repeated_reads_stop_without_expansion() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host::default();
        let mut provider = Model {
            responses: (0..12)
                .map(|index| ChatResult {
                    content: "still working".into(),
                    tool_calls: vec![call(&index.to_string(), "read", "{}")],
                    ..Default::default()
                })
                .collect(),
            tool_counts: Vec::new(),
        };
        let mut stop = String::new();
        let result = run(
            &mut provider,
            "test-model",
            Vec::new(),
            ChatRequestOptions::default(),
            &[ToolSpec::function("read", "Read", json!({"type":"object"}))],
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |kind, detail| {
                if kind == "budget" {
                    stop = detail.to_owned();
                }
            },
        )
        .await
        .expect("summary");
        assert_eq!(stop, "stalled");
        assert_eq!(host.executed.len(), 1);
        assert!(result.tool_calls.is_empty());
    }

    #[tokio::test]
    async fn changing_search_wording_cannot_fund_43_requests_without_a_change() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host {
            changes: true,
            ..Default::default()
        };
        let mut provider = Model {
            responses: (0..43)
                .map(|i| ChatResult {
                    content: "Working <tool_call>{\"name\":\"read\"}</tool_call>".into(),
                    tool_calls: vec![call(
                        &i.to_string(),
                        "github_search_file",
                        &json!({"query":format!("variant {i}")}).to_string(),
                    )],
                    ..Default::default()
                })
                .collect(),
            tool_counts: Vec::new(),
        };
        let mut expansions = 0;
        let mut stop = String::new();
        let result = run(
            &mut provider,
            "glm",
            vec![ChatMessage::text(ChatRole::User, "Implement the fix")],
            ChatRequestOptions::default(),
            &[ToolSpec::function(
                "github_search_file",
                "Search",
                json!({"type":"object"}),
            )],
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |kind, detail| {
                if kind == "budget_expanded" {
                    expansions += 1;
                }
                if kind == "budget" {
                    stop = detail.to_owned();
                }
            },
        )
        .await
        .expect("partial report");
        assert_eq!(stop, "stalled");
        assert_eq!(expansions, 0);
        assert_eq!(host.recoveries, 1);
        assert!(host.executed.len() < 10);
        assert!(provider.tool_counts.len() < 12);
        assert!(!result.content.contains("<tool_call"));
        assert!(result.tool_calls.is_empty());
    }

    #[tokio::test]
    async fn fresh_reads_do_not_expand_a_change_task_without_a_confirmed_action() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host {
            changes: true,
            ..Default::default()
        };
        let mut provider = Model {
            responses: (0..43)
                .map(|i| ChatResult {
                    tool_calls: vec![call(
                        &i.to_string(),
                        "read",
                        &json!({"path":format!("file{i}")}).to_string(),
                    )],
                    ..Default::default()
                })
                .collect(),
            tool_counts: Vec::new(),
        };
        let mut expansions = 0;
        let mut stop = String::new();
        run(
            &mut provider,
            "test",
            Vec::new(),
            ChatRequestOptions::default(),
            &[ToolSpec::function("read", "Read", json!({"type":"object"}))],
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |kind, detail| {
                if kind == "budget_expanded" {
                    expansions += 1;
                }
                if kind == "budget" {
                    stop = detail.to_owned();
                }
            },
        )
        .await
        .expect("partial report");
        assert_eq!(stop, "no_effect");
        assert_eq!(expansions, 0);
        // Fresh evidence justifies a local implementation attempt, not a Hive detour.
        assert_eq!(host.recoveries, 0);
        assert!(provider.tool_counts.len() <= 16);
    }

    #[test]
    fn adaptive_ceiling_and_fresh_progress_are_required() {
        let mut limits = AdaptiveBudget::new(TaskBudget::adaptive());
        let mut state = TaskState::default();
        assert_eq!(limits.active.rounds, 15);
        assert!(!limits.expand(&state, 0));
        for tier in 1..=3 {
            state.observe(
                &call("1", "read", &json!({"tier":tier,"n":1}).to_string()),
                &json!({"ok":true,"output":{"items":[{"tier":tier,"n":1}]}}).to_string(),
                1,
            );
            state.observe(
                &call("2", "read", &json!({"tier":tier,"n":2}).to_string()),
                &json!({"ok":true,"output":{"items":[{"tier":tier,"n":2}]}}).to_string(),
                1,
            );
            assert!(limits.expand(&state, 2));
            assert!(!limits.expand(&state, 2));
        }
        assert_eq!(limits.active.rounds, 200);
        assert_eq!(limits.active.calls, 800);
        assert!(!limits.expand(&state, 10));
    }

    #[test]
    fn budgets_and_reasoning_are_bounded() {
        for profile in 0..=3 {
            let budget = TaskBudget::from_profile(profile);
            let state = TaskState::default();
            assert_eq!(state.stop(budget, budget.rounds - 1), None);
            assert_eq!(state.stop(budget, budget.rounds), Some(BudgetStop::Rounds));
            let calls = TaskState {
                attempts: budget.calls,
                ..Default::default()
            };
            assert_eq!(calls.stop(budget, 0), Some(BudgetStop::Calls));
            let mut output = TaskState::default();
            output.add_output(&"x".repeat(budget.output_bytes - ERROR_RESERVE), budget);
            assert_eq!(output.stop(budget, 0), Some(BudgetStop::Output));
        }
        let budget = TaskBudget::from_profile(2);
        assert_eq!(budget.calls, 400);
        assert_eq!(budget.seconds, 7200);
        assert_eq!(TaskBudget::from_profile(3).rounds, 200);
        assert_eq!(TaskBudget::from_profile(-1).rounds, 100);
        assert_eq!(
            visible_provider_text("result\n<｜｜DSML｜｜ calls>secret"),
            ("result\n", true)
        );
        assert_eq!(
            visible_provider_text("ordinary text"),
            ("ordinary text", false)
        );
        let preview = reasoning_preview(&"я".repeat(4001));
        assert_eq!(preview.chars().count(), 4001);
        assert!(preview.ends_with('…'));
        assert!(read_signature(&call("1", "read", "[]"), "[]").is_none());
        assert!(!Host::default().repeatable_read("write"));
    }

    #[tokio::test]
    async fn changing_arguments_without_new_evidence_does_not_expand() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host::default();
        let mut provider = Model {
            responses: (0..10)
                .map(|i| ChatResult {
                    tool_calls: vec![call(
                        &i.to_string(),
                        "read",
                        &json!({"same":true,"offset":i}).to_string(),
                    )],
                    ..Default::default()
                })
                .collect(),
            tool_counts: Vec::new(),
        };
        let mut events = Vec::new();
        run(
            &mut provider,
            "test",
            Vec::new(),
            ChatRequestOptions::default(),
            &[ToolSpec::function("read", "Read", json!({"type":"object"}))],
            &registry,
            &mut host,
            TaskBudget::adaptive(),
            &mut |kind, detail| events.push((kind.to_owned(), detail.to_owned())),
        )
        .await
        .expect("partial summary");
        assert_eq!(host.executed.len(), 7);
        assert!(events
            .iter()
            .any(|(kind, detail)| kind == "budget" && detail == "stalled"));
        assert!(!events.iter().any(|(kind, _)| kind == "budget_expanded"));
    }

    #[test]
    fn portable_context_projection_counts_categories_without_text() {
        let messages = vec![
            ChatMessage::text(ChatRole::System, "private system payload"),
            ChatMessage::text(ChatRole::User, "private user payload"),
            ChatMessage::text(ChatRole::Assistant, "answer")
                .with_reasoning_content(Some("private reasoning".into())),
        ];
        let result = portable_context_projection(&messages, &[], true);
        let categories = result["categories"].as_object().unwrap();
        assert!(categories["instructions_tools"].as_u64().unwrap() > 0);
        assert!(categories["messages"].as_u64().unwrap() > 0);
        assert!(categories["reasoning"].as_u64().unwrap() > 0);
        assert_eq!(
            result["estimated_tokens"].as_u64().unwrap(),
            categories
                .values()
                .map(|v| v.as_u64().unwrap())
                .sum::<u64>()
        );
        assert_eq!(result["compressed"], true);
        assert!(!result.to_string().contains("private"));
    }
}
