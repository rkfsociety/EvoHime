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

const MAX_SIGNATURE_BYTES: usize = 16 * 1024;
const MAX_RESULT_BYTES: usize = 32 * 1024;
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
    /// Whether a successful identical read may be suppressed in this turn.
    fn repeatable_read(&self, name: &str) -> bool;

    /// Whether a read has no dependency on another call in the same batch.
    fn parallel_read(&self, _name: &str) -> bool {
        false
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
    let marker = ["<｜｜DSML｜｜", "</｜｜DSML｜｜"]
        .iter()
        .filter_map(|marker| text.find(*marker))
        .min();
    match marker {
        Some(index) => (&text[..index], true),
        None => (text, false),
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
            "message": "Older observation omitted from context. Repeat the identical read to restore its cached full result; never use this marker as file content."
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
        ] {
            if let Some(field) = output.get(key) {
                metadata[key] = field.clone();
            }
        }
        let replacement = metadata.to_string();
        if replacement.len() < message.content.len() {
            removed += message.content.len() - replacement.len();
            message.content = replacement;
        }
    }
    removed
}

fn permanent_read_error(code: &str) -> bool {
    matches!(
        code,
        "github_invalid_range"
            | "github_invalid_path"
            | "github_invalid_input"
            | "github_non_text"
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BudgetStop {
    Rounds,
    Calls,
    Output,
    Stalled,
}

impl BudgetStop {
    fn code(self) -> &'static str {
        match self {
            Self::Rounds => "rounds",
            Self::Calls => "calls",
            Self::Output => "output",
            Self::Stalled => "stalled",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Rounds => "шагов модели",
            Self::Calls => "вызовов инструментов",
            Self::Output => "объёма результатов",
            Self::Stalled => "работы без прогресса",
        }
    }
}

#[derive(Default)]
struct TaskState {
    guard: ReadGuard,
    calls: usize,
    attempts: usize,
    skipped: usize,
    output_bytes: usize,
    output_full: bool,
    observed: HashSet<u64>,
    last_progress_round: usize,
}

impl TaskState {
    fn observe(&mut self, call: &NativeToolCall, output: &str, round: usize) {
        let mut hash = DefaultHasher::new();
        call.name.hash(&mut hash);
        if let Ok(value) = serde_json::from_str::<Value>(&call.arguments) {
            canonical_json(&value).to_string().hash(&mut hash);
        } else {
            call.arguments.hash(&mut hash);
        }
        output.hash(&mut hash);
        if self.observed.insert(hash.finish()) {
            self.last_progress_round = round + 1;
        }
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
        }
    }

    fn expand(&mut self, state: &TaskState, round: usize) -> bool {
        if self.tier >= 3
            || state.observed.len().saturating_sub(self.credited) < 2
            || round.saturating_sub(state.last_progress_round) > 2
        {
            return false;
        }
        self.tier += 1;
        self.credited = state.observed.len();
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
    host.diagnostic("tool_budget_exhausted", state.calls as u64);
    messages.insert(
        0,
        ChatMessage::text(
            ChatRole::System,
            "The tool budget is exhausted. No more tools are available. Give a concise final report based only on the evidence already collected. Clearly distinguish verified work, partial findings and unfinished work. Never claim an unexecuted action succeeded. If a GitHub proposal was prepared, publication is handled separately by the application; report it as prepared, not published.",
        ),
    );
    progress("usage_start", "");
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

/// Runs the bounded model/tool loop on an explicit model session.
///
/// Tool availability is frozen from the supplied allowlist. The host can
/// narrow permissions further but cannot dispatch an unadvertised tool.
#[allow(clippy::too_many_arguments)]
pub async fn run(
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
    let mut state = TaskState::default();
    let mut warned = false;
    let mut compactable = HashSet::new();
    let mut last_batch_failed = false;
    let mut window = read_window(0);
    let mut patch_failures = 0usize;
    let mut limits = AdaptiveBudget::new(budget);
    for round in 0..=budget.rounds {
        if budget.adaptive && limits.near(&state, round) && limits.expand(&state, round) {
            host.diagnostic("task_budget_expanded", limits.active.rounds as u64);
            progress("budget_expanded", "");
        }
        let stop = if patch_failures >= 3 || (budget.adaptive && state.stalled(round)) {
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
        // One budget warning, rather than a changing prefix on every request.
        // Never instruct the model to finalize an incomplete write plan.
        let near_ceiling = limits.tier == 3 && limits.near(&state, round);
        if !warned && !specs.is_empty() && near_ceiling {
            warned = true;
            messages.insert(0, ChatMessage::text(ChatRole::System,
                format!("Remaining task budget: {} model steps, {} tool calls, {} bytes of tool observations. Batch related operations where supported; avoid re-reading. Verify and finalize only a fully completed plan. If work is incomplete, report what remains; do not mark it ready.",
                    limits.active.rounds.saturating_sub(round),
                    limits.active.calls.saturating_sub(state.attempts),
                    limits.active.output_bytes.saturating_sub(state.output_bytes))));
        }
        let removed = compact_reads(&mut messages, &compactable, window);
        if removed > 0 {
            host.diagnostic("context_compacted_bytes", removed as u64);
        }
        progress("model", "");
        host.diagnostic("provider_request", round as u64);
        progress("usage_start", "");
        let (mut response, saved) =
            provider
                .chat(&messages, specs, options)
                .await
                .map_err(|error| {
                    host.diagnostic(
                        error.failure_code(),
                        u64::from(error.http_status().unwrap_or(0)),
                    );
                    format!("Ошибка провайдера: {}", error.failure_code())
                })?;
        report_response(progress, &response, saved);
        if let Some(usage) = response.usage {
            window = window.min(read_window(usage.prompt_tokens));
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
            if last_batch_failed {
                progress("partial", "unresolved_tool_error");
                host.diagnostic("unresolved_tool_error", state.calls as u64);
                response.content.push_str("\n\nПоследняя группа инструментов содержит необработанную ошибку. Результат может быть неполным.");
            }
            host.diagnostic("provider_response", state.calls as u64);
            return Ok(response);
        }
        if specs.is_empty() {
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
        let mut pending = std::collections::VecDeque::from(response.tool_calls);
        let mut prefetched = std::collections::VecDeque::new();
        while let Some(call) = pending.pop_front() {
            // Only dispatch consecutive independent, unique, advertised reads.
            // Reserve worst-case result space before starting concurrent I/O.
            if patch_failures < 3
                && prefetched.is_empty()
                && host.parallel_read(&call.name)
                && limits.remaining_output(&state) >= MAX_PARALLEL_READS * MAX_RESULT_BYTES
            {
                let eligible = |candidate: &NativeToolCall, seen: &mut HashSet<_>| {
                    specs
                        .iter()
                        .any(|spec| spec.function.name == candidate.name)
                        && host.parallel_read(&candidate.name)
                        && host.repeatable_read(&candidate.name)
                        && read_signature(candidate, &host.read_arguments(candidate)).is_some_and(
                            |sig| {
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
            let advertised = specs.iter().any(|spec| spec.function.name == call.name);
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
            let output = if patch_failures >= 3 || state.output_full {
                progress("tool_limited", &detail);
                json!({"ok": false, "error": "tool_budget_exhausted"}).to_string()
            } else if !advertised {
                last_batch_failed = true;
                progress("tool_error", &detail);
                host.diagnostic("tool_not_allowed", state.calls as u64);
                json!({"ok": false, "error": "tool_not_allowed"}).to_string()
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
            } else if let Some((code, _)) = signature
                .as_ref()
                .and_then(|key| state.guard.failures.get(key))
                .filter(|(code, count)| permanent_read_error(code) || *count >= 2)
            {
                last_batch_failed = true;
                state.skipped += 1;
                progress("tool_skipped", &detail);
                host.diagnostic("tool_error_reused", state.skipped as u64);
                json!({"ok":false,"error":code,"message":"Identical read previously failed. Correct the arguments or use a different tool; do not retry unchanged."}).to_string()
            } else {
                state.calls += 1;
                let result = match precomputed {
                    Some(result) => result,
                    None => {
                        progress("tool_start", &detail);
                        host.execute(&call, state.calls as u64).await
                    }
                };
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
                    Ok(value) if value.len() <= MAX_RESULT_BYTES && value.len() <= remaining => {
                        if matches!(name, "github_propose_patch" | "github_propose_commit") {
                            patch_failures = 0;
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
                            if budget.adaptive {
                                state.observe(&call, &value, round);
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
                        if let Some(key) = signature {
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
                            json!({"ok": false, "error": code}).to_string()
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
    }
    Err("Достигнут лимит вызовов инструментов".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    fn call(id: &str, name: &str, arguments: &str) -> NativeToolCall {
        NativeToolCall {
            id: id.into(),
            name: name.into(),
            arguments: arguments.into(),
        }
    }

    #[derive(Default)]
    struct Host {
        executed: Vec<String>,
        batches: Vec<usize>,
    }

    impl PortableToolHost for Host {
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
            if call.arguments.contains(r#""fail":true"#) {
                return Err("github_invalid_range");
            }
            Ok(json!({"ok": true, "arguments": call.arguments}).to_string())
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
        assert_eq!(result.content, "Prepared, not published");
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
        assert_eq!(result.content, "done");
        assert_eq!(host.executed.len(), 20);
        assert_eq!(expanded, 1);
    }

    #[tokio::test]
    async fn invalid_patches_stop_before_fourth_round() {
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
        assert_eq!(host.executed.len(), 3);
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

    #[test]
    fn adaptive_ceiling_and_fresh_progress_are_required() {
        let mut limits = AdaptiveBudget::new(TaskBudget::adaptive());
        let mut state = TaskState::default();
        assert_eq!(limits.active.rounds, 15);
        assert!(!limits.expand(&state, 0));
        for tier in 1..=3 {
            state.observe(
                &call("1", "read", &json!({"tier":tier,"n":1}).to_string()),
                "ok",
                1,
            );
            state.observe(
                &call("2", "read", &json!({"tier":tier,"n":2}).to_string()),
                "ok",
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
}
