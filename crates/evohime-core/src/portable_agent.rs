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
use std::time::Duration;

const MAX_SIGNATURE_BYTES: usize = 16 * 1024;
const MAX_RESULT_BYTES: usize = 32 * 1024;
const ERROR_RESERVE: usize = 4096;

/// Frozen model and tool budget for a single task.
#[derive(Clone, Copy)]
pub struct TaskBudget {
    rounds: usize,
    calls: usize,
    output_bytes: usize,
    /// Maximum wall-clock time for the platform's enclosing task.
    pub seconds: u64,
}

impl TaskBudget {
    /// Resolves the supported short, normal and extended profiles.
    pub fn from_profile(profile: i32) -> Self {
        match profile {
            0 => Self {
                rounds: 5,
                calls: 20,
                output_bytes: 64 * 1024,
                seconds: 600,
            },
            1 => Self {
                rounds: 15,
                calls: 50,
                output_bytes: 256 * 1024,
                seconds: 1800,
            },
            _ => Self {
                rounds: 30,
                calls: 100,
                output_bytes: 512 * 1024,
                seconds: 3600,
            },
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

fn reasoning_preview(text: &str) -> String {
    let mut chars = text.chars();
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

#[derive(Default)]
struct ReadGuard {
    completed: HashSet<(String, String)>,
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

fn read_signature(call: &NativeToolCall, repeatable: bool) -> Option<(String, String)> {
    if !repeatable || call.arguments.len() > MAX_SIGNATURE_BYTES {
        return None;
    }
    let input: Value = serde_json::from_str(&call.arguments).ok()?;
    if !input.is_object() {
        return None;
    }
    Some((
        call.name.clone(),
        serde_json::to_string(&canonical_json(&input)).ok()?,
    ))
}

impl ReadGuard {
    fn repeated(&self, signature: &Option<(String, String)>) -> bool {
        signature
            .as_ref()
            .is_some_and(|value| self.completed.contains(value))
    }

    fn record(&mut self, signature: Option<(String, String)>) {
        if let Some(signature) = signature {
            self.completed.insert(signature);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BudgetStop {
    Rounds,
    Calls,
    Output,
}

impl BudgetStop {
    fn code(self) -> &'static str {
        match self {
            Self::Rounds => "rounds",
            Self::Calls => "calls",
            Self::Output => "output",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Rounds => "шагов модели",
            Self::Calls => "вызовов инструментов",
            Self::Output => "объёма результатов",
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
}

impl TaskState {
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
    model: &str,
    mut messages: Vec<ChatMessage>,
    options: ChatRequestOptions,
    specs: &[ToolSpec],
    registry: &ModuleRegistry,
    host: &mut impl PortableToolHost,
    budget: TaskBudget,
    progress: &mut impl FnMut(&str, &str),
) -> Result<ChatResult, String> {
    let mut state = TaskState::default();
    for round in 0..=budget.rounds {
        if let Some(stop) = state.stop(budget, round) {
            let response = finish_at_budget(
                provider, messages, options, host, progress, stop, round, &state,
            )
            .await;
            return Ok(response);
        }
        progress("model", "");
        if evohime_model_gateway::config::is_free_tier_model(model) {
            progress("pacing", "");
        }
        host.diagnostic("provider_request", round as u64);
        progress("usage_start", "");
        let (response, saved) =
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
        if response.tool_calls.is_empty() {
            host.diagnostic("provider_response", state.calls as u64);
            return Ok(response);
        }
        if specs.is_empty() {
            return Err("Инструменты отключены".into());
        }
        if response.tool_calls.len() > budget.calls.saturating_sub(state.attempts) {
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
        for call in response.tool_calls {
            state.attempts += 1;
            let advertised = specs.iter().any(|spec| spec.function.name == call.name);
            let name = if advertised {
                call.name.as_str()
            } else {
                "unknown_tool"
            };
            let signature = read_signature(&call, advertised && host.repeatable_read(name));
            let output = if state.output_full {
                progress("tool_limited", name);
                json!({"ok": false, "error": "tool_budget_exhausted"}).to_string()
            } else if !advertised {
                progress("tool_error", name);
                host.diagnostic("tool_not_allowed", state.calls as u64);
                json!({"ok": false, "error": "tool_not_allowed"}).to_string()
            } else if state.guard.repeated(&signature) {
                state.skipped += 1;
                host.diagnostic("tool_repeat_no_progress", state.skipped as u64);
                progress("tool_skipped", name);
                json!({
                    "ok": false,
                    "error": "tool_repeat_no_progress",
                    "message": "The identical successful read is already in this turn. Use that result or change the query/range; no fresh remote read was performed."
                })
                .to_string()
            } else {
                state.calls += 1;
                progress("tool_start", name);
                let result = host.execute(&call, state.calls as u64).await;
                let remaining =
                    (budget.output_bytes - ERROR_RESERVE).saturating_sub(state.output_bytes);
                match result {
                    Ok(value) if value.len() <= MAX_RESULT_BYTES && value.len() <= remaining => {
                        progress("tool_ok", name);
                        host.diagnostic("tool_success", state.calls as u64);
                        state.guard.record(signature);
                        value
                    }
                    Ok(value) if value.len() <= MAX_RESULT_BYTES => {
                        progress("tool_error", name);
                        host.diagnostic("tool_budget_exhausted", state.calls as u64);
                        state.output_full = true;
                        json!({"ok": false, "error": "tool_result_budget_exhausted"}).to_string()
                    }
                    Ok(_) => {
                        progress("tool_error", name);
                        host.diagnostic("tool_output_too_large", state.calls as u64);
                        json!({"ok": false, "error": "tool_output_too_large"}).to_string()
                    }
                    Err(code) => {
                        progress("tool_error", name);
                        host.diagnostic(code, state.calls as u64);
                        json!({"ok": false, "error": code}).to_string()
                    }
                }
            };
            state.add_output(&output, budget);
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
    }

    impl PortableToolHost for Host {
        fn repeatable_read(&self, name: &str) -> bool {
            name == "read"
        }

        async fn execute(
            &mut self,
            call: &NativeToolCall,
            _call_number: u64,
        ) -> Result<String, &'static str> {
            self.executed.push(call.name.clone());
            Ok("{\"ok\":true}".into())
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
        assert_eq!(result.content, "done");
        assert_eq!(host.executed, ["read"]);
        assert_eq!(provider.tool_counts, [1, 1]);
    }

    #[tokio::test]
    async fn oversized_batch_gets_tool_free_summary_without_any_dispatch() {
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let mut host = Host::default();
        let mut provider = Model {
            responses: VecDeque::from([
                ChatResult {
                    tool_calls: (0..21)
                        .map(|index| call(&index.to_string(), "read", "{}"))
                        .collect(),
                    ..Default::default()
                },
                ChatResult {
                    content: "partial".into(),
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
    }

    #[test]
    fn budgets_and_reasoning_are_bounded() {
        for profile in 0..=2 {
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
        assert_eq!(budget.calls, 100);
        assert_eq!(budget.seconds, 3600);
        let preview = reasoning_preview(&"я".repeat(4001));
        assert_eq!(preview.chars().count(), 4001);
        assert!(preview.ends_with('…'));
        assert!(read_signature(&call("1", "read", "[]"), true).is_none());
        assert!(read_signature(&call("1", "write", "{}"), false).is_none());
    }
}
