use serde::{Deserialize, Serialize};

pub const CONTRACT_VERSION: u32 = 1;
pub const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
const FAILURE_TOKEN_MAX_CHARS: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationEventDraft {
    pub kind: String,
    pub category: String,
    pub persistence_class: String,
    pub sensitivity: String,
    pub authoritative_payload: Vec<u8>,
    pub renderer_payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RendererConversationEvent {
    pub schema_version: u32,
    pub conversation_id: String,
    pub event_id: String,
    pub sequence: u64,
    pub timestamp_ms: i64,
    pub kind: String,
    pub category: String,
    pub payload_json: Vec<u8>,
    pub correlation_id: String,
    pub causation_id: String,
    pub task_id: String,
    pub run_id: String,
    pub turn_id: String,
    pub client_message_id: String,
    pub persistence_class: String,
    pub sensitivity: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConversationEventError {
    #[error("conversation event payload is invalid")]
    InvalidPayload,
    #[error("conversation event payload exceeds bound")]
    PayloadTooLarge,
    #[error("conversation event type is unsupported")]
    UnsupportedEvent,
}

pub fn user_message_draft(content: &str) -> Result<ConversationEventDraft, ConversationEventError> {
    if content.is_empty() {
        return Err(ConversationEventError::InvalidPayload);
    }
    let authoritative = serde_json::json!({"content": content});
    draft(
        "user_message_accepted",
        "message",
        "durable",
        "user_content",
        authoritative,
    )
}

/// Identifier of the Queen's system conversation.
///
/// The IPC boundary uses it to assign the isolated Hive route, and the Hive
/// dashboard uses it to scope child-agent projections to its own world.
pub(crate) const HIVE_SYSTEM_CHAT_ID: &str = "hive-system-chat";

pub fn project_core_event(
    event_type: &str,
    payload: &[u8],
) -> Result<Vec<ConversationEventDraft>, ConversationEventError> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(ConversationEventError::PayloadTooLarge);
    }
    let parsed: serde_json::Value =
        serde_json::from_slice(payload).map_err(|_| ConversationEventError::InvalidPayload)?;
    let normalized = normalize_payload(parsed);
    let mut events = Vec::new();
    match event_type {
        "agent.message.delta" => events.push(draft(
            "assistant_message_delta",
            "message",
            "transient_stream",
            "user_content",
            normalized,
        )?),
        "task.completed" => {
            let message = normalized
                .get("final_message")
                .cloned()
                .unwrap_or(serde_json::Value::String(String::new()));
            events.push(draft(
                "assistant_message_finalized",
                "message",
                "durable",
                "user_content",
                serde_json::json!({"content": message}),
            )?);
            events.push(draft(
                "task_completed",
                "task",
                "durable",
                "internal",
                status_payload(&normalized),
            )?);
        }
        "task.failed" => {
            let diagnostics = failure_projection(&normalized);
            events.push(draft(
                "assistant_message_failed",
                "message",
                "durable",
                "internal",
                diagnostics.clone(),
            )?);
            events.push(draft(
                "task_failed",
                "error",
                "durable",
                "internal",
                diagnostics,
            )?);
        }
        "task.stopped" => events.push(draft(
            "task_stopped",
            "task",
            "durable",
            "internal",
            status_payload(&normalized),
        )?),
        "task.started" => {
            events.push(draft(
                "assistant_message_started",
                "message",
                "transient_stream",
                "internal",
                serde_json::json!({}),
            )?);
            events.push(draft(
                "task_started",
                "task",
                "durable",
                "internal",
                status_payload(&normalized),
            )?);
        }
        "tool.started" | "tool.output" => {
            let category = tool_category(&normalized);
            let normalized = if event_type == "tool.output" {
                tool_output_diagnostics(normalized)
            } else {
                normalized
            };
            events.push(draft(
                if event_type == "tool.started" {
                    "tool_started"
                } else {
                    "tool_output"
                },
                category,
                "compactable",
                "tool_content",
                normalized,
            )?);
        }
        "approval.required" => events.push(draft(
            "approval_required",
            "approval",
            "durable",
            "internal",
            normalized,
        )?),
        "approval.decision" => events.push(draft(
            "approval_decision",
            "approval",
            "durable",
            "internal",
            normalized,
        )?),
        "child.workflow" => events.push(draft(
            "child_run_summary",
            "child_run",
            "durable",
            "internal",
            child_summary(&normalized),
        )?),
        "model.context" | "model.usage" => events.push(draft(
            "usage_snapshot",
            "usage",
            "compactable",
            "internal",
            usage_summary(&normalized),
        )?),
        "model.trace" => events.push(draft(
            "model_trace",
            "model",
            "compactable",
            "internal",
            model_trace_summary(&normalized),
        )?),
        "memory.extraction" => events.push(draft(
            "memory_extraction_status",
            "memory",
            "compactable",
            "internal",
            memory_extraction_summary(&normalized)?,
        )?),
        "routing.terminal" | "routing.pending_approval" => events.push(draft(
            "backend_snapshot",
            "backend",
            "durable",
            "internal",
            status_payload(&normalized),
        )?),
        "workflow.progress" | "review.progress" | "revision.progress" => events.push(draft(
            "task_progress",
            "task",
            "compactable",
            "internal",
            normalized,
        )?),
        "workspace.index_progress" | "workspace.retrieval_progress" | "storage.progress" => events
            .push(draft(
                "file_activity",
                "file",
                "compactable",
                "internal",
                status_payload(&normalized),
            )?),
        value if value.starts_with("goal.") => events.push(draft(
            "goal_snapshot",
            "goal",
            "durable",
            "internal",
            status_payload(&normalized),
        )?),
        value if value.starts_with("artifact.") => events.push(draft(
            "artifact_snapshot",
            "artifact",
            "compactable",
            "internal",
            status_payload(&normalized),
        )?),
        "task.checkpoint" | "task.recovery" => events.push(draft(
            "recovery_snapshot",
            "recovery",
            "durable",
            "internal",
            status_payload(&normalized),
        )?),
        _ => {
            events.push(draft(
                "agent_status",
                "agent_status",
                "compactable",
                "internal",
                serde_json::json!({"source_event_type": event_type}),
            )?);
        }
    }
    Ok(events)
}

fn memory_extraction_summary(
    value: &serde_json::Value,
) -> Result<serde_json::Value, ConversationEventError> {
    const STAGES: &[&str] = &[
        "source",
        "extractor",
        "candidate",
        "finalization",
        "recovery",
    ];
    const STATUSES: &[&str] = &[
        "attempted",
        "skipped",
        "captured",
        "rejected",
        "duplicate",
        "conflict",
        "superseded",
        "deferred",
        "recovered",
        "committed",
        "stale",
        "failed",
    ];
    const ORIGINS: &[&str] = &["dialog", "ambient", "recovery"];
    let stage = value
        .get("stage")
        .and_then(serde_json::Value::as_str)
        .filter(|item| STAGES.contains(item))
        .ok_or(ConversationEventError::InvalidPayload)?;
    let status = value
        .get("status")
        .and_then(serde_json::Value::as_str)
        .filter(|item| STATUSES.contains(item))
        .ok_or(ConversationEventError::InvalidPayload)?;
    let origin = value
        .get("origin")
        .and_then(serde_json::Value::as_str)
        .filter(|item| ORIGINS.contains(item))
        .ok_or(ConversationEventError::InvalidPayload)?;
    let reason_code = value
        .get("reason_code")
        .and_then(serde_json::Value::as_str)
        .filter(|item| {
            !item.is_empty()
                && item.len() <= 64
                && item
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        });
    let source_id = value
        .get("source_id")
        .and_then(serde_json::Value::as_str)
        .filter(|item| {
            !item.is_empty()
                && item.len() <= 128
                && item
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-'))
        });
    let counter = |key: &str| {
        value
            .get(key)
            .and_then(serde_json::Value::as_u64)
            .filter(|count| *count <= 1_000_000)
            .map_or(0, |count| count as u32)
    };
    Ok(serde_json::json!({
        "stage": stage,
        "status": status,
        "origin": origin,
        "reason_code": reason_code,
        "source_id": source_id,
        "backlog": counter("backlog"),
        "conflict_count": counter("conflict_count"),
        "suppressed_reentry_count": counter("suppressed_reentry_count"),
    }))
}

pub fn renderer_event(
    event: &evohime_local_storage::domains::audit::StoredConversationEvent,
) -> Result<RendererConversationEvent, ConversationEventError> {
    serde_json::from_slice::<serde_json::Value>(&event.renderer_payload)
        .map_err(|_| ConversationEventError::InvalidPayload)?;
    Ok(RendererConversationEvent {
        schema_version: event.schema_version,
        conversation_id: event.conversation_id.clone(),
        event_id: event.event_id.clone(),
        sequence: event.sequence,
        timestamp_ms: event.timestamp_ms,
        kind: event.kind.clone(),
        category: event.category.clone(),
        payload_json: event.renderer_payload.clone(),
        correlation_id: event.correlation_id.clone().unwrap_or_default(),
        causation_id: event.causation_id.clone().unwrap_or_default(),
        task_id: event.task_id.clone().unwrap_or_default(),
        run_id: event.run_id.clone().unwrap_or_default(),
        turn_id: event.turn_id.clone().unwrap_or_default(),
        client_message_id: event.client_message_id.clone().unwrap_or_default(),
        persistence_class: event.persistence_class.clone(),
        sensitivity: event.sensitivity.clone(),
    })
}

fn draft(
    kind: &str,
    category: &str,
    persistence_class: &str,
    sensitivity: &str,
    authoritative: serde_json::Value,
) -> Result<ConversationEventDraft, ConversationEventError> {
    let local_policy = crate::sensitive_data_guardrails::default_policy("conversation_local");
    let authoritative = redact_projection(&local_policy, &authoritative)?;
    let authoritative_payload =
        serde_json::to_vec(&authoritative).map_err(|_| ConversationEventError::InvalidPayload)?;
    if authoritative_payload.len() > MAX_PAYLOAD_BYTES {
        return Err(ConversationEventError::PayloadTooLarge);
    }
    let policy = crate::sensitive_data_guardrails::default_policy("conversation_renderer");
    let renderer = redact_projection(&policy, &authoritative)?;
    let renderer_payload =
        serde_json::to_vec(&renderer).map_err(|_| ConversationEventError::InvalidPayload)?;
    Ok(ConversationEventDraft {
        kind: kind.into(),
        category: category.into(),
        persistence_class: persistence_class.into(),
        sensitivity: sensitivity.into(),
        authoritative_payload,
        renderer_payload,
    })
}

fn redact_projection(
    policy: &crate::sensitive_data_guardrails::PolicySnapshot,
    value: &serde_json::Value,
) -> Result<serde_json::Value, ConversationEventError> {
    match crate::sensitive_data_guardrails::redact_json(policy, value) {
        Ok((value, _)) => Ok(value),
        Err(crate::sensitive_data_guardrails::GuardrailError::Blocked(_)) => {
            Ok(serde_json::json!({"redacted": true, "reason": "sensitive_data_blocked"}))
        }
        Err(_) => Err(ConversationEventError::InvalidPayload),
    }
}

pub(crate) fn normalize_payload(value: serde_json::Value) -> serde_json::Value {
    let serde_json::Value::Object(object) = &value else {
        return value;
    };
    if object.len() == 1 {
        if let Some(inner) = object.values().next() {
            if inner.is_object() {
                return inner.clone();
            }
        }
    }
    value
}

fn tool_category(value: &serde_json::Value) -> &'static str {
    let tool = value
        .get("tool_name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    // Namespace, а не префикс с точкой: событие в журнале могло быть записано
    // до переименования и хранит старую форму.
    match evohime_tool_runtime::tool_namespace(tool) {
        "browser" => "browser",
        "filesystem" | "git" => "file",
        "shell" | "process" | "terminal" => "command",
        _ => "tool",
    }
}

// Keep stable diagnostics alongside the existing tool result. Raw output is
// handled by the normal conversation redaction; it is never copied into the
// diagnostic fields.
fn tool_output_diagnostics(mut value: serde_json::Value) -> serde_json::Value {
    let output = value
        .get("output")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let lower = output.to_ascii_lowercase();
    let failed = value.get("ok").and_then(serde_json::Value::as_bool) == Some(false)
        || lower.starts_with("tool execution failed")
        || lower.starts_with("resource not found")
        || lower.starts_with("permission denied");
    if !failed {
        return value;
    }
    let mut diagnostic_input = value.clone();
    if let Some(object) = diagnostic_input.as_object_mut() {
        object
            .entry("error")
            .or_insert_with(|| serde_json::json!(output));
    }
    let diagnostic = failure_projection(&diagnostic_input);
    if let Some(object) = value.as_object_mut() {
        object.insert("ok".into(), serde_json::Value::Bool(false));
        if let Some(fields) = diagnostic.as_object() {
            for (key, item) in fields {
                object.insert(key.clone(), item.clone());
            }
        }
    }
    value
}

fn status_payload(value: &serde_json::Value) -> serde_json::Value {
    let mut output = serde_json::Map::new();
    for key in [
        "task_id",
        "run_id",
        "status",
        "error",
        "stage",
        "completed",
        "total",
        // Plan 193.2: typed terminal outcome (`budget_exhausted`) must reach
        // the durable conversation trace instead of being dropped here.
        "terminal_status",
    ] {
        if let Some(item) = value.get(key) {
            output.insert(key.into(), item.clone());
        }
    }
    serde_json::Value::Object(output)
}

/// Preserve the typed terminal provider outcome before Display erases its code.
/// The TaskFailed wire shape is unchanged: for structured provider errors, stable
/// Core text and an already verified numeric status reach the conversation and journal.
pub(crate) fn terminal_agent_failure_summary(error: &crate::AgentRunError) -> String {
    use crate::AgentRunError;
    match error {
        AgentRunError::Provider(provider @ evohime_model_gateway::providers::ProviderError::ApiWithDiagnostics { .. }) => {
            let (code, message) = match provider.failure_code() {
                "provider_auth_rejected" => ("provider_auth_rejected", "Провайдер отклонил авторизацию"),
                "provider_quota_exhausted" => ("provider_quota_exhausted", "У провайдера закончилась квота или баланс"),
                "provider_model_not_found" => ("provider_model_not_found", "Модель недоступна у провайдера"),
                "provider_context_length_exceeded" => ("provider_context_length_exceeded", "Превышен размер контекста модели"),
                "provider_unsupported_parameter" => ("provider_unsupported_parameter", "Провайдер не поддерживает параметр запроса"),
                "provider_rate_limited" => ("provider_rate_limited", "Провайдер ограничил частоту запросов"),
                "provider_request_rejected" => ("provider_request_rejected", "Провайдер отклонил запрос"),
                "provider_timeout" => ("provider_timeout", "Провайдер не ответил вовремя"),
                "provider_unreachable" => ("provider_unreachable", "Нет связи с провайдером"),
                "provider_unavailable" => ("provider_unavailable", "Провайдер временно недоступен"),
                "provider_configuration" => ("provider_configuration", "Ошибка конфигурации провайдера"),
                "provider_stream" => ("provider_stream", "Не удалось прочитать ответ провайдера"),
                "provider_transport" => ("provider_transport", "Ошибка соединения с провайдером"),
                _ => ("provider_api", "Ошибка запроса к провайдеру"),
            };
            let status = provider.http_status().filter(|status| (100..=599).contains(status));
            match status {
                Some(status) => format!("{code}: {message} (HTTP {status})"),
                None => format!("{code}: {message}"),
            }
        }
        // This is the exact constant returned by HiveCodexError::Recovery,
        // not an attempt to infer recovery from arbitrary provider text.
        AgentRunError::Internal(message) if message == "hive_codex_recovery_required" => {
            "hive_codex_recovery_required: Сессия Codex требует сверки состояния; автоматический повтор запрещён".into()
        }
        _ => error.to_string(),
    }
}

/// Produces the only failure details allowed in a durable conversation trace.
///
/// The original error is useful inside Core diagnostics, but it is not a
/// stable or safe conversation payload: provider messages can contain URLs,
/// prompts, headers, or credentials. Prefer explicitly supplied bounded
/// tokens and otherwise classify the error into deterministic categories.
pub(crate) fn failure_projection(value: &serde_json::Value) -> serde_json::Value {
    let error = value
        .get("error")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let mut projection = serde_json::json!({
        "error_code": safe_failure_token(value, &["error_code"])
            .unwrap_or_else(|| classify_failure_error(error)),
        "source": safe_failure_token(value, &["source", "error_source"])
            .unwrap_or_else(|| classify_failure_source(error)),
        "operation": safe_failure_token(value, &["operation", "operation_name", "tool_name"])
            .unwrap_or_else(|| classify_failure_operation(error)),
    });
    if let Some(object) = projection.as_object_mut() {
        if object
            .get("error_code")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|code| code.starts_with("provider_"))
        {
            // A re-projection of an already sanitized durable event has no
            // raw error text. Retain its bounded numeric status as well.
            let status = value
                .get("http_status")
                .and_then(|value| value.as_u64())
                .and_then(|value| u16::try_from(value).ok())
                .filter(|status| (100..=599).contains(status))
                .or_else(|| safe_provider_http_status(error));
            if let Some(status) = status {
                object.insert("http_status".into(), serde_json::json!(status));
            }
        }
        for key in ["path_form", "path_scope", "path_boundary_reason"] {
            let token = safe_failure_token(value, &[key])
                .map(str::to_owned)
                .or_else(|| safe_error_token(error, key).map(str::to_owned));
            if let Some(token) = token {
                object.insert(key.into(), serde_json::Value::String(token));
            }
        }
    }
    projection
}

fn safe_failure_token<'a>(value: &'a serde_json::Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .filter_map(|key| value.get(*key).and_then(serde_json::Value::as_str))
        .map(str::trim)
        .find(|candidate| {
            !candidate.is_empty()
                && candidate.chars().count() <= FAILURE_TOKEN_MAX_CHARS
                && candidate.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.' | ':')
                })
                && !candidate.to_ascii_lowercase().contains("secret")
                && !candidate.to_ascii_lowercase().contains("token")
                && !candidate.to_ascii_lowercase().contains("password")
                && !candidate.to_ascii_lowercase().contains("bearer")
                && !candidate.to_ascii_lowercase().contains("sk-")
        })
}

fn safe_error_token<'a>(error: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("{key}=");
    error.split_whitespace().find_map(|part| {
        let value = part.strip_prefix(&prefix)?;
        let value = value
            .trim_matches(|character: char| matches!(character, ',' | ';' | '.' | ')' | ']' | '}'));
        is_safe_failure_token(value).then_some(value)
    })
}

fn is_safe_failure_token(candidate: &str) -> bool {
    !candidate.is_empty()
        && candidate.chars().count() <= FAILURE_TOKEN_MAX_CHARS
        && candidate.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.' | ':')
        })
        && !candidate.to_ascii_lowercase().contains("secret")
        && !candidate.to_ascii_lowercase().contains("token")
        && !candidate.to_ascii_lowercase().contains("password")
        && !candidate.to_ascii_lowercase().contains("bearer")
        && !candidate.to_ascii_lowercase().contains("sk-")
}

// Codex's private runtime and transport enums expose only these stable codes.
// Match the entire first token, never a substring of arbitrary provider text.
fn classify_codex_failure(error: &str) -> Option<&'static str> {
    let candidate = error
        .strip_prefix("agent runtime failed: ")
        .unwrap_or(error)
        .split(':')
        .next()?;
    Some(match candidate {
        "hive_codex_recovery_required" => "hive_codex_recovery_required",
        "hive_codex_storage_error" => "hive_codex_storage_error",
        "hive_codex_isolation_unavailable" => "hive_codex_isolation_unavailable",
        "hive_codex_invalid_tool_catalog" => "hive_codex_invalid_tool_catalog",
        "hive_codex_invalid_turn" => "hive_codex_invalid_turn",
        "hive_codex_turn_failed" => "hive_codex_turn_failed",
        "hive_codex_turn_interrupted" => "hive_codex_turn_interrupted",
        "hive_codex_input_limit" => "hive_codex_input_limit",
        "hive_codex_included_limit_reached" => "hive_codex_included_limit_reached",
        "hive_codex_limits_unavailable" => "hive_codex_limits_unavailable",
        "hive_codex_transport_closed" => "hive_codex_transport_closed",
        "hive_codex_protocol_error" => "hive_codex_protocol_error",
        "hive_codex_protocol_frame_limit" => "hive_codex_protocol_frame_limit",
        "hive_codex_protocol_capacity" => "hive_codex_protocol_capacity",
        "hive_codex_protocol_timeout" => "hive_codex_protocol_timeout",
        "hive_codex_rpc_rejected" => "hive_codex_rpc_rejected",
        _ => return None,
    })
}

fn classify_failure_error(error: &str) -> &'static str {
    let lower = error.to_ascii_lowercase();
    // Отказ egress-guardrail обязан сохранить причину: размер payload и
    // найденный секрет — разные события, и generic `task_failed` их скрывал.
    if lower.contains("task_timeout_drain_unknown") {
        "task_timeout_drain_unknown"
    } else if let Some(code) = classify_codex_failure(&lower) {
        code
    } else if lower.contains("sensitive_data_blocked") {
        "sensitive_data_blocked"
    } else if lower.contains("egress_payload_too_large") {
        "egress_payload_too_large"
    } else if lower.contains("egress_guardrail_unavailable") {
        "egress_guardrail_unavailable"
    } else if lower.contains("prompt strategy selection snapshot") && lower.contains("unavailable")
    {
        "prompt_strategy_snapshot_unavailable"
    } else if let Some(code) = classify_provider_failure(&lower) {
        code
    } else if lower.contains("err_blocked_by_client") {
        "client_blocked"
    } else if lower.contains("timeout") || lower.contains("timed out") {
        "timeout"
    } else if lower.contains("permission") || lower.contains("access denied") {
        "permission_denied"
    } else if lower.contains("cancel") || lower.contains("стоп") {
        "cancelled"
    } else if lower.contains("iteration limit") {
        "tool_iteration_limit"
    } else if lower.contains("hive_project_busy") {
        "hive_project_busy"
    } else if lower.contains("context assembly refused") {
        "budget_unavailable"
    } else if lower.contains("routing reroute approval was declined") {
        "reroute_approval_declined"
    } else if lower.contains("agent run lease was lost") {
        "run_lease_lost"
    } else if lower.contains("task checkpoint could not be persisted") {
        "checkpoint_persist_failed"
    } else if lower.contains("hive_workspace_unavailable") {
        "hive_workspace_unavailable"
    } else if lower.contains("request_source_changed") {
        "request_source_changed"
    } else if lower.contains("request_source_missing") {
        "request_source_missing"
    } else if lower.contains("hive_child_result_persist_failed") {
        "hive_child_result_persist_failed"
    } else if lower.contains("hive_workspace_path_misses") {
        "hive_workspace_path_misses"
    } else if lower.contains("git_push_history_diverged") {
        "git_push_history_diverged"
    } else if lower.contains("git_push_recovery_failed") {
        "git_push_recovery_failed"
    } else if lower.contains("tool_repeated_failures") {
        "tool_repeated_failures"
    } else if lower.contains("unknown hive role") {
        "hive_role_not_registered"
    } else if lower.contains("hive_delegate_agent") {
        "hive_delegation_failed"
    } else if lower.contains("agent runtime failed:") {
        "agent_runtime_failed"
    } else {
        "task_failed"
    }
}

/// Stable provider failure codes Core publishes for terminal model calls.
///
/// The codes are bounded tokens produced by `ProviderError::failure_code`, so a
/// conversation trace can explain a provider outage without storing the raw
/// provider message, URL or credential.
const PROVIDER_FAILURE_CODES: &[&str] = &[
    "provider_auth_rejected",
    "provider_quota_exhausted",
    "provider_model_not_found",
    "provider_context_length_exceeded",
    "provider_unsupported_parameter",
    "provider_rate_limited",
    "provider_request_rejected",
    "provider_timeout",
    "provider_unreachable",
    "provider_unavailable",
    "provider_configuration",
    "provider_stream",
    "provider_transport",
    "provider_api",
];

fn classify_provider_failure(error: &str) -> Option<&'static str> {
    PROVIDER_FAILURE_CODES
        .iter()
        .copied()
        .find(|code| error.contains(code))
        .or_else(|| {
            error
                .to_ascii_lowercase()
                .contains("provider unavailable")
                .then_some("provider_unavailable")
        })
}

fn safe_provider_http_status(error: &str) -> Option<u16> {
    error.split("HTTP ").skip(1).find_map(|suffix| {
        let digits = suffix.get(..3)?;
        if !digits.bytes().all(|byte| byte.is_ascii_digit())
            || suffix.as_bytes().get(3).is_some_and(u8::is_ascii_digit)
        {
            return None;
        }
        let status = digits.parse::<u16>().ok()?;
        (100..=599).contains(&status).then_some(status)
    })
}

fn classify_failure_source(error: &str) -> &'static str {
    if error.to_ascii_lowercase().contains("err_blocked_by_client") {
        "electron_transport"
    } else {
        "core"
    }
}

fn classify_failure_operation(error: &str) -> &'static str {
    let lower = error.to_ascii_lowercase();
    if lower.contains("err_blocked_by_client")
        && lower.contains("ollama")
        && (lower.contains("download") || lower.contains("installer"))
    {
        "ollama.download"
    } else if lower.contains("err_blocked_by_client") {
        "network.request"
    } else if let Some(code) = classify_codex_failure(&lower) {
        if code == "hive_codex_recovery_required" {
            "hive.codex.recovery"
        } else {
            "hive.codex.execute"
        }
    } else if lower.contains("hive_autonomous_preflight") || lower.contains("hive_project_busy") {
        "hive.admission"
    } else if lower.contains("request_source_changed") || lower.contains("request_source_missing") {
        "model.provenance"
    } else if lower.contains("hive_child_result_persist_failed") {
        "hive.child.persist"
    } else if lower.contains("hive_workspace_path_misses") {
        "hive.child.execute"
    } else if lower.contains("hive_workspace_unavailable")
        || lower.contains("hive_delegate_agent")
        || lower.contains("unknown hive role")
    {
        "hive.delegate"
    } else if lower.contains("task checkpoint could not be persisted") {
        "checkpoint.capture"
    } else if lower.contains("agent run lease was lost") {
        "run.heartbeat"
    } else {
        "task.execute"
    }
}

fn usage_summary(value: &serde_json::Value) -> serde_json::Value {
    let mut output = serde_json::Map::new();
    for key in [
        "task_id",
        "model",
        "estimated_tokens",
        "context_limit_tokens",
        "input_tokens",
        "output_tokens",
        "cache_tokens",
        "cost_micros",
        "cached_input_tokens",
        "billed_cost_nano_usd",
        "iteration",
        "max_iterations",
        "tool_calls_allowed",
        "terminal_reason",
        "source",
        "purpose",
    ] {
        if let Some(item) = value.get(key) {
            output.insert(key.into(), item.clone());
        }
    }
    if let Some(tools) = value.get("tools").and_then(serde_json::Value::as_array) {
        output.insert("tools_count".into(), (tools.len() as u64).into());
    }
    if let Some(context) = value.get("context") {
        output.insert("context".into(), context_projection_summary(context));
    }
    output
        .entry("source")
        .or_insert_with(|| serde_json::Value::String("main_model".into()));
    output.entry("input_tokens").or_insert_with(|| {
        value
            .get("estimated_tokens")
            .cloned()
            .unwrap_or(serde_json::Value::Null)
    });
    output
        .entry("output_tokens")
        .or_insert_with(|| serde_json::Value::Number(0.into()));
    serde_json::Value::Object(output)
}

/// Bounded, content-free context projection summary shared by runtime trace
/// payloads and durable conversation usage snapshots.
pub(crate) fn context_projection_summary(value: &serde_json::Value) -> serde_json::Value {
    let Some(object) = value.as_object() else {
        return serde_json::json!({});
    };
    let mut summary = serde_json::Map::new();
    for key in [
        "target_tokens",
        "soft_limit_tokens",
        "hard_limit_tokens",
        "mandatory_tokens",
        "selected_optional_tokens",
        "reserves_tokens",
        "categories",
        "compression",
        "ladder_levels_applied",
        "truncated",
        "fallback_estimator",
    ] {
        if let Some(item) = object.get(key) {
            summary.insert(key.into(), item.clone());
        }
    }
    if let Some(loadout) = object.get("loadout").and_then(serde_json::Value::as_object) {
        let mut bounded = serde_json::Map::new();
        for key in ["schema_tokens", "intent", "fallback"] {
            if let Some(item) = loadout.get(key) {
                bounded.insert(key.into(), item.clone());
            }
        }
        if let Some(tools) = loadout
            .get("tool_ids")
            .and_then(serde_json::Value::as_array)
        {
            bounded.insert("tool_count".into(), (tools.len() as u64).into());
        }
        summary.insert("loadout".into(), serde_json::Value::Object(bounded));
    }
    serde_json::Value::Object(summary)
}

/// Only exact canonical provider identities may reach persisted or redacted
/// ModelTrace projections. Arbitrary route keys and input strings never
/// become vendor labels.
pub(crate) fn model_trace_provider_summary(
    value: &serde_json::Value,
) -> serde_json::Map<String, serde_json::Value> {
    let mut output = serde_json::Map::new();
    let kind = value
        .get("provider_kind")
        .and_then(serde_json::Value::as_str)
        .filter(|&raw| {
            raw == "codex_cli"
                || evohime_model_gateway::providers::ProviderKind::parse(raw)
                    .is_some_and(|kind| kind.as_str() == raw)
        });
    if let Some(raw) = kind {
        output.insert(
            "provider_kind".into(),
            serde_json::Value::String(raw.into()),
        );
    }
    let profile = value
        .get("provider_profile_id")
        .and_then(serde_json::Value::as_str)
        .filter(|&raw| {
            kind == Some("openai_compatible")
                && evohime_model_gateway::ProviderProfileId::parse(raw)
                    .is_some_and(|profile| profile.as_str() == raw)
        });
    if let Some(raw) = profile {
        output.insert(
            "provider_profile_id".into(),
            serde_json::Value::String(raw.into()),
        );
    }
    output
}

fn model_trace_summary(value: &serde_json::Value) -> serde_json::Value {
    let mut output = model_trace_provider_summary(value);
    for key in [
        "task_id",
        "phase",
        "iteration",
        "model",
        "route",
        "message_count",
        "tool_count",
        "tool_call_count",
        "estimated_input_tokens",
        "input_tokens",
        "output_tokens",
        "cache_tokens",
        "request_id",
        "response_id",
        "content_bytes",
        "latency_ms",
        "content_sha256",
    ] {
        if let Some(item) = value.get(key) {
            output.insert(key.into(), item.clone());
        }
    }
    serde_json::Value::Object(output)
}

fn child_summary(value: &serde_json::Value) -> serde_json::Value {
    let projection = value.get("projection").unwrap_or(value);
    let mut output = serde_json::Map::new();
    for key in [
        "task_id",
        "child_id",
        "child_task_id",
        "parent_task_id",
        "project_id",
        "role",
        "state",
        "status",
        "duration_ms",
        "conversation_ref",
    ] {
        if let Some(item) = projection.get(key) {
            output.insert(key.into(), item.clone());
        }
    }
    serde_json::Value::Object(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_message_masks_secrets_before_local_persistence_and_renderer_projection() {
        let draft =
            user_message_draft("email roman@example.com token sk-12345678901234567890").unwrap();
        let authoritative: serde_json::Value =
            serde_json::from_slice(&draft.authoritative_payload).unwrap();
        let renderer: serde_json::Value = serde_json::from_slice(&draft.renderer_payload).unwrap();
        assert_ne!(
            authoritative["content"],
            "email roman@example.com token sk-12345678901234567890"
        );
        assert!(!authoritative["content"]
            .as_str()
            .unwrap()
            .contains("roman@example.com"));
        assert!(!authoritative["content"]
            .as_str()
            .unwrap()
            .contains("sk-12345678901234567890"));
        assert!(!renderer["content"]
            .as_str()
            .unwrap()
            .contains("roman@example.com"));
        assert!(!renderer["content"]
            .as_str()
            .unwrap()
            .contains("sk-12345678901234567890"));
    }

    #[test]
    fn iteration_limit_failures_keep_a_stable_error_code_in_the_redacted_projection() {
        let cases = [
            (
                "agent exceeded the tool iteration limit",
                "tool_iteration_limit",
            ),
            ("provider timeout", "timeout"),
            ("some other failure", "task_failed"),
            (
                "tool_repeated_failures: private detail",
                "tool_repeated_failures",
            ),
            (
                "git_push_history_diverged: private detail",
                "git_push_history_diverged",
            ),
            (
                "git_push_recovery_failed: private detail",
                "git_push_recovery_failed",
            ),
            (
                "agent runtime failed: internal detail",
                "agent_runtime_failed",
            ),
            ("context assembly refused (history)", "budget_unavailable"),
        ];
        for (error, expected) in cases {
            let projection = failure_projection(&serde_json::json!({ "error": error }));
            assert_eq!(projection["error_code"], expected, "{error}");
            assert_eq!(projection["source"], "core");
            assert_eq!(projection["operation"], "task.execute");
            assert!(
                !serde_json::to_string(&projection).unwrap().contains(error),
                "raw error text must stay out of the durable projection"
            );
        }
    }

    #[test]
    fn hive_admission_and_delegation_failures_keep_safe_operation() {
        for (error, code, operation) in [
            (
                "permission_denied hive_autonomous_preflight",
                "permission_denied",
                "hive.admission",
            ),
            ("hive_project_busy", "hive_project_busy", "hive.admission"),
            (
                "hive_workspace_unavailable: private path",
                "hive_workspace_unavailable",
                "hive.delegate",
            ),
            (
                "hive_child_result_persist_failed: private detail",
                "hive_child_result_persist_failed",
                "hive.child.persist",
            ),
            (
                "agent runtime failed: hive_workspace_path_misses",
                "hive_workspace_path_misses",
                "hive.child.execute",
            ),
            (
                "hive_delegate_agent failed: private detail",
                "hive_delegation_failed",
                "hive.delegate",
            ),
        ] {
            let projection = failure_projection(&serde_json::json!({ "error": error }));
            assert_eq!(projection["error_code"], code);
            assert_eq!(projection["operation"], operation);
            assert!(projection.get("error").is_none());
        }
    }

    #[test]
    fn typed_terminal_provider_failure_survives_display_and_safe_replay() {
        use evohime_model_gateway::providers::{ProviderError, ProviderErrorDiagnostic};

        let error = crate::AgentRunError::Provider(ProviderError::ApiWithDiagnostics {
            message: "provider request rejected".into(),
            error_code: "provider_quota_exhausted",
            status: 402,
            deferred_cooldown: None,
            diagnostics: Box::new(ProviderErrorDiagnostic {
                error_type: None,
                code: None,
                param: None,
                message: Some("private-provider-response".into()),
                request_id: None,
                response_body_bytes: 25,
                response_body_truncated: false,
                response_body_is_json: true,
                provider_attempts: 1,
            }),
        });
        let summary = terminal_agent_failure_summary(&error);
        assert!(summary.contains("provider_quota_exhausted"));
        assert!(summary.contains("HTTP 402"));
        assert!(!summary.contains("private-provider-response"));
        let projected = failure_projection(&serde_json::json!({"error": summary}));
        assert_eq!(projected["error_code"], "provider_quota_exhausted");
        assert_eq!(projected["http_status"], 402);
        assert_eq!(failure_projection(&projected), projected);
        assert!(failure_projection(
            &serde_json::json!({"error_code":"provider_api","http_status":999})
        )
        .get("http_status")
        .is_none());
    }

    #[test]
    fn codex_terminal_categories_survive_runtime_error_projection() {
        use crate::hive_codex_protocol::ProtocolError;
        use crate::hive_codex_session::HiveCodexError;
        for error in [
            HiveCodexError::Storage,
            HiveCodexError::Isolation,
            HiveCodexError::Catalog,
            HiveCodexError::Turn,
            HiveCodexError::Failed,
            HiveCodexError::Interrupted,
            HiveCodexError::Limit,
            HiveCodexError::IncludedLimit,
            HiveCodexError::LimitsUnavailable,
            HiveCodexError::Protocol(ProtocolError::Closed),
            HiveCodexError::Protocol(ProtocolError::Malformed),
            HiveCodexError::Protocol(ProtocolError::Oversized),
            HiveCodexError::Protocol(ProtocolError::Capacity),
            HiveCodexError::Protocol(ProtocolError::Timeout),
            HiveCodexError::Protocol(ProtocolError::Rejected),
        ] {
            let code = error.to_string();
            let runtime = crate::AgentRunError::Internal(code.clone());
            let projected = failure_projection(&serde_json::json!({
                "error": terminal_agent_failure_summary(&runtime)
            }));
            assert_eq!(projected["error_code"], code);
            assert_eq!(projected["operation"], "hive.codex.execute");
            assert_eq!(projected["source"], "core");
        }
        let forged = failure_projection(&serde_json::json!({
            "error": "agent runtime failed: unrelated hive_codex_input_limit text"
        }));
        assert_eq!(forged["error_code"], "agent_runtime_failed");
    }

    #[test]
    fn exact_codex_recovery_is_not_generic_runtime_failure() {
        let error = crate::AgentRunError::Internal("hive_codex_recovery_required".into());
        let projected = failure_projection(&serde_json::json!({
            "error": terminal_agent_failure_summary(&error)
        }));
        assert_eq!(projected["error_code"], "hive_codex_recovery_required");
        assert_eq!(projected["operation"], "hive.codex.recovery");
        let generic = crate::AgentRunError::Internal("unclassified internal error".into());
        assert_eq!(
            terminal_agent_failure_summary(&generic),
            generic.to_string()
        );
        let guardrail = crate::AgentRunError::Provider(
            evohime_model_gateway::providers::ProviderError::Api("egress_payload_too_large".into()),
        );
        assert_eq!(
            terminal_agent_failure_summary(&guardrail),
            guardrail.to_string()
        );
    }

    #[test]
    fn provider_failures_keep_their_stable_code_outside_the_raw_text() {
        let cases = [
            (
                "api error: provider_auth_rejected",
                "provider_auth_rejected",
            ),
            (
                "api error: provider_quota_exhausted",
                "provider_quota_exhausted",
            ),
            (
                "api error: provider_model_not_found",
                "provider_model_not_found",
            ),
            (
                "api error: provider_context_length_exceeded",
                "provider_context_length_exceeded",
            ),
            (
                "api error: provider_unsupported_parameter",
                "provider_unsupported_parameter",
            ),
            ("api error: provider_rate_limited", "provider_rate_limited"),
            ("api error: provider_timeout", "provider_timeout"),
            ("api error: provider_unreachable", "provider_unreachable"),
            ("api error: provider_unavailable", "provider_unavailable"),
            (
                "api error: provider_request_rejected",
                "provider_request_rejected",
            ),
            (
                "configuration error: provider_configuration",
                "provider_configuration",
            ),
        ];
        for (error, expected) in cases {
            let projection = failure_projection(&serde_json::json!({ "error": error }));
            assert_eq!(projection["error_code"], expected, "{error}");
            assert_eq!(projection["source"], "core");
            assert_eq!(projection["operation"], "task.execute");
        }
    }

    #[test]
    fn guardrail_failures_keep_their_stable_code_in_the_projection() {
        let cases = [
            (
                "model request failed: api error: sensitive_data_blocked",
                "sensitive_data_blocked",
            ),
            (
                "model request failed: api error: egress_payload_too_large",
                "egress_payload_too_large",
            ),
            (
                "model request failed: api error: egress_guardrail_unavailable",
                "egress_guardrail_unavailable",
            ),
        ];
        for (error, expected) in cases {
            let projection = failure_projection(&serde_json::json!({ "error": error }));
            assert_eq!(projection["error_code"], expected, "{error}");
            assert_eq!(projection["source"], "core");
            assert_eq!(projection["operation"], "task.execute");
            assert!(
                !serde_json::to_string(&projection).unwrap().contains(error),
                "raw error text must stay out of the durable projection"
            );
        }
    }

    #[test]
    fn tool_started_projection_keeps_bounded_arguments_and_masks_secrets() {
        let projected = project_core_event(
            "tool.started",
            br#"{"ToolStarted":{"task_id":"task-1","tool_name":"grep","arguments":"{\"path\":\"src\",\"query\":\"sk-12345678901234567890\"}"}}"#,
        )
        .unwrap();
        assert_eq!(projected.len(), 1);
        assert_eq!(projected[0].kind, "tool_started");
        assert_eq!(projected[0].category, "file");
        assert_eq!(projected[0].sensitivity, "tool_content");
        let payload: serde_json::Value =
            serde_json::from_slice(&projected[0].renderer_payload).expect("renderer JSON");
        assert_eq!(payload["tool_name"], "grep");
        let arguments = payload["arguments"].as_str().expect("arguments are text");
        assert!(arguments.contains("src"));
        assert!(!arguments.contains("sk-12345678901234567890"));
    }

    #[test]
    fn streaming_delta_is_transient_and_completion_is_authoritative_finalized() {
        let delta = project_core_event("agent.message.delta", br#"{"content":"part"}"#).unwrap();
        assert_eq!(delta.len(), 1);
        assert_eq!(delta[0].kind, "assistant_message_delta");
        assert_eq!(delta[0].persistence_class, "transient_stream");

        let completed = project_core_event(
            "task.completed",
            br#"{"final_message":"done","run_id":"run-1"}"#,
        )
        .unwrap();
        assert!(completed.iter().any(|event| {
            event.kind == "assistant_message_finalized" && event.persistence_class == "durable"
        }));
        assert!(completed.iter().any(|event| event.kind == "task_completed"));
    }

    #[test]
    fn tool_output_failure_keeps_safe_diagnostics_without_copying_raw_error() {
        let projected = project_core_event(
            "tool.output",
            br#"{"tool_name":"hive_delegate_agent","output":"tool execution failed: unknown Hive role 'private_role'"}"#,
        )
        .unwrap();
        let payload: serde_json::Value =
            serde_json::from_slice(&projected[0].renderer_payload).unwrap();
        assert_eq!(payload["ok"], false);
        assert_eq!(payload["error_code"], "hive_role_not_registered");
        assert_eq!(payload["source"], "core");
        assert!(payload.get("error").is_none());
        let success = tool_output_diagnostics(serde_json::json!({"output":"files inspected"}));
        assert!(success.get("error_code").is_none());
    }

    #[test]
    fn provenance_failure_survives_nested_hive_error_projection() {
        let projected = failure_projection(&serde_json::json!({
            "error": "hive_delegate_agent failed: agent runtime failed: context operation failed: REQUEST_SOURCE_CHANGED"
        }));
        assert_eq!(projected["error_code"], "request_source_changed");
        assert_eq!(projected["operation"], "model.provenance");
        assert!(projected.get("error").is_none());
    }

    #[test]
    fn child_workflow_projection_preserves_correlation_and_duration_without_content() {
        let projected = project_core_event(
            "child.workflow",
            br#"{"parent_task_id":"parent","child_task_id":"child","project_id":"project","role":"researcher","state":"accepted","duration_ms":123,"summary":"private report","arguments":"private inputs"}"#,
        )
        .unwrap();
        let payload: serde_json::Value =
            serde_json::from_slice(&projected[0].renderer_payload).unwrap();
        assert_eq!(payload["parent_task_id"], "parent");
        assert_eq!(payload["child_task_id"], "child");
        assert_eq!(payload["project_id"], "project");
        assert_eq!(payload["state"], "accepted");
        assert_eq!(payload["duration_ms"], 123);
        assert!(payload.get("summary").is_none());
        assert!(payload.get("arguments").is_none());
    }

    #[test]
    fn existing_activity_types_map_to_one_log_category_model() {
        let cases = [
            ("tool.output", "tool"),
            ("approval.required", "approval"),
            ("approval.decision", "approval"),
            ("child.workflow", "child_run"),
            ("workflow.progress", "task"),
            ("model.context", "usage"),
            ("task.failed", "error"),
            ("goal.updated", "goal"),
            ("artifact.saved", "artifact"),
            ("task.recovery", "recovery"),
        ];
        for (event_type, expected_category) in cases {
            let projected = project_core_event(event_type, br#"{}"#).unwrap();
            assert!(
                projected
                    .iter()
                    .any(|event| event.category == expected_category),
                "{event_type}"
            );
        }
    }

    #[test]
    fn model_trace_projection_keeps_lifecycle_metadata_without_content() {
        let projected = project_core_event(
            "model.trace",
            br#"{"task_id":"task-1","phase":"response","iteration":2,"model":"gpt-test","route":"literouter","provider_kind":"openai_compatible","provider_profile_id":"rout","message_count":4,"tool_count":8,"tool_call_count":1,"estimated_input_tokens":42,"input_tokens":50,"output_tokens":12,"request_id":"req-1","response_id":"resp-1","content_bytes":99,"latency_ms":123,"content_sha256":"abc"}"#,
        )
        .unwrap();
        assert_eq!(projected.len(), 1);
        assert_eq!(projected[0].kind, "model_trace");
        let payload: serde_json::Value =
            serde_json::from_slice(&projected[0].renderer_payload).expect("renderer JSON");
        assert_eq!(payload["phase"], "response");
        assert_eq!(payload["route"], "literouter");
        assert_eq!(payload["provider_kind"], "openai_compatible");
        assert_eq!(payload["provider_profile_id"], "rout");
        assert_eq!(payload["tool_call_count"], 1);
        assert_eq!(payload["content_sha256"], "abc");
        assert!(payload.get("content").is_none());
        assert!(payload.get("prompt").is_none());
    }

    #[test]
    fn model_trace_provider_projection_rejects_untrusted_aliases_and_raw_values() {
        for payload in [
            serde_json::json!({"provider_kind":"https://host.example", "provider_profile_id":"rout"}),
            serde_json::json!({"provider_kind":"sk-secret", "provider_profile_id":"rout"}),
            serde_json::json!({"provider_kind":"OpenAI", "provider_profile_id":"rout"}),
            serde_json::json!({"provider_kind":"codex_cli", "provider_profile_id":"rout"}),
            serde_json::json!({"provider_kind":"literouter", "provider_profile_id":"rout"}),
        ] {
            let projected = model_trace_provider_summary(&payload);
            assert!(!projected.contains_key("provider_profile_id"));
            if payload["provider_kind"] != "codex_cli" && payload["provider_kind"] != "literouter" {
                assert!(!projected.contains_key("provider_kind"));
            }
        }
        let projected = model_trace_provider_summary(&serde_json::json!({
            "provider_kind":"openai_compatible", "provider_profile_id":"https://host.example"
        }));
        assert_eq!(projected["provider_kind"], "openai_compatible");
        assert!(!projected.contains_key("provider_profile_id"));
    }

    #[test]
    fn model_context_projects_usage_fields_consumed_by_the_renderer() {
        let projected = project_core_event(
            "model.context",
            br#"{"model":"gpt-5","estimated_tokens":42,"context_limit_tokens":128000}"#,
        )
        .unwrap();
        let payload: serde_json::Value =
            serde_json::from_slice(&projected[0].renderer_payload).unwrap();
        assert_eq!(payload["source"], "main_model");
        assert_eq!(payload["input_tokens"], 42);
        assert_eq!(payload["output_tokens"], 0);
    }

    #[test]
    fn usage_projection_keeps_cache_and_bounded_context_categories() {
        let projected = project_core_event(
            "model.usage",
            br#"{"model":"gpt-5","input_tokens":100,"output_tokens":10,"cached_input_tokens":75,"billed_cost_nano_usd":123,"context":{"mandatory_tokens":10,"selected_optional_tokens":90,"reserves_tokens":5,"categories":[{"key":"files","tokens":80,"items":2,"sources":[{"source":"read","tokens":80,"items":2}]}],"compression":[{"summary_id":"s1","source_count":2,"compression_ratio_permille":250,"summarizer_version":"v1","fallback":false,"fallback_reason":null}],"loadout":{"schema_tokens":7,"intent":"read","tool_ids":["read"],"loadout_id":"l","rules_version":"1","matched_rule":null,"fallback":false}},"secret":"private"}"#,
        )
        .unwrap();
        let payload: serde_json::Value =
            serde_json::from_slice(&projected[0].renderer_payload).unwrap();
        assert_eq!(payload["cached_input_tokens"], 75);
        assert_eq!(payload["billed_cost_nano_usd"], 123);
        assert_eq!(payload["context"]["categories"][0]["key"], "files");
        assert_eq!(
            payload["context"]["categories"][0]["sources"][0]["source"],
            "read"
        );
        assert_eq!(payload["context"]["loadout"]["schema_tokens"], 7);
        assert_eq!(payload["context"]["compression"][0]["source_count"], 2);
        assert!(payload.get("secret").is_none());
        assert!(!serde_json::to_string(&payload).unwrap().contains("private"));
    }

    #[test]
    fn memory_extraction_projection_is_bounded_and_excludes_private_payloads() {
        let projected = project_core_event(
            "memory.extraction",
            br#"{"MemoryExtractionDiagnostic":{"task_id":"task-1","source_id":"sha256:abcd","origin":"dialog","stage":"finalization","status":"deferred","reason_code":"lease_busy","backlog":2,"conflict_count":1,"suppressed_reentry_count":0,"prompt":"private prompt","statement":"private memory body","model_output":"private output"}}"#,
        )
        .expect("valid bounded memory diagnostic");
        assert_eq!(projected.len(), 1);
        assert_eq!(projected[0].kind, "memory_extraction_status");
        assert_eq!(projected[0].category, "memory");
        assert_eq!(projected[0].persistence_class, "compactable");
        let payload: serde_json::Value =
            serde_json::from_slice(&projected[0].renderer_payload).expect("renderer JSON");
        assert_eq!(payload["stage"], "finalization");
        assert_eq!(payload["status"], "deferred");
        assert_eq!(payload["reason_code"], "lease_busy");
        assert_eq!(payload["backlog"], 2);
        assert_eq!(payload["conflict_count"], 1);
        assert!(payload.get("prompt").is_none());
        assert!(payload.get("statement").is_none());
        assert!(payload.get("model_output").is_none());
    }

    #[test]
    fn memory_extraction_projection_fails_closed_on_unknown_contract_values() {
        let projected = project_core_event(
            "memory.extraction",
            br#"{"MemoryExtractionDiagnostic":{"origin":"dialog","stage":"future_stage","status":"committed","backlog":0,"conflict_count":0,"suppressed_reentry_count":0}}"#,
        );
        assert_eq!(projected, Err(ConversationEventError::InvalidPayload));
    }

    #[test]
    fn failed_projection_persists_only_safe_diagnostics() {
        let projected = project_core_event(
            "task.failed",
            br#"{"error":"net::ERR_BLOCKED_BY_CLIENT https://provider.test/?token=secret path_form=absolute path_scope=outside_workspace path_boundary_reason=absolute_path_not_allowed","prompt":"private context","operation":"browser.navigate","source":"browser"}"#,
        )
        .unwrap();

        for event in projected {
            let payload: serde_json::Value =
                serde_json::from_slice(&event.renderer_payload).expect("renderer payload is JSON");
            assert_eq!(payload["error_code"], "client_blocked");
            assert_eq!(payload["source"], "browser");
            assert_eq!(payload["operation"], "browser.navigate");
            assert_eq!(payload["path_form"], "absolute");
            assert_eq!(payload["path_scope"], "outside_workspace");
            assert_eq!(payload["path_boundary_reason"], "absolute_path_not_allowed");
            assert!(payload.get("error").is_none());
            assert!(payload.get("prompt").is_none());
            let serialized = serde_json::to_string(&payload).unwrap();
            assert!(!serialized.contains("provider.test"));
            assert!(!serialized.contains("private context"));
        }
    }

    #[test]
    fn failed_projection_classifies_malformed_or_unsafe_metadata() {
        let projected = failure_projection(&serde_json::json!({
            "error_code": "https://provider.test/?token=secret",
            "source": "secret-token",
            "operation": "prompt with raw text",
            "error": "timeout while contacting provider"
        }));
        assert_eq!(projected["error_code"], "timeout");
        assert_eq!(projected["source"], "core");
        assert_eq!(projected["operation"], "task.execute");
    }

    #[test]
    fn failed_projection_preserves_prompt_strategy_snapshot_reason() {
        let projected = failure_projection(&serde_json::json!({
            "error": "model request failed: configuration error: prompt strategy selection snapshot is unavailable"
        }));

        assert_eq!(
            projected["error_code"],
            "prompt_strategy_snapshot_unavailable"
        );
        assert_eq!(projected["source"], "core");
        assert_eq!(projected["operation"], "task.execute");
        assert!(projected.get("error").is_none());
    }

    #[tokio::test]
    async fn hive_history_marks_answered_requests_without_chat_decisions() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("hive-approvals.db");
        let journal = crate::EventJournal::open(&path).unwrap();
        let chat = super::HIVE_SYSTEM_CHAT_ID;
        journal
            .accept_conversation_message(chat, "workspace", "eva-pulse-1", "client", "hello")
            .await
            .unwrap();
        for id in ["allowed", "denied", "pending"] {
            journal
                .record(&crate::CoreEvent::ApprovalRequired {
                    task_id: "eva-pulse-1".into(),
                    approval_id: id.into(),
                    tool_name: "shell_execute".into(),
                    permission: "ShellExecute".into(),
                    scope: "workspace".into(),
                    preview: evohime_permissions::ApprovalPreview {
                        kind: "command".into(),
                        summary: "Run command".into(),
                        command: None,
                        cwd: None,
                        path: None,
                        details: None,
                        truncated: false,
                    },
                })
                .await
                .unwrap();
        }
        for (id, granted) in [("allowed", true), ("denied", false)] {
            let payload = serde_json::json!({"approval_id": id, "granted": granted});
            journal
                .record_audit(
                    id,
                    "approval.decision",
                    &serde_json::to_vec(&payload).unwrap(),
                )
                .await
                .unwrap();
        }
        drop(journal);
        let journal = crate::EventJournal::open(&path).unwrap();
        let page = journal
            .conversation_history_after(chat, 1, 2)
            .await
            .unwrap();
        let resolved = |bytes: &[u8]| {
            serde_json::from_slice::<serde_json::Value>(bytes).unwrap()["resolved"] == true
        };
        assert_eq!(page.events.len(), 2);
        assert!(page
            .events
            .iter()
            .all(|event| resolved(&event.renderer_payload)));
        assert_eq!(page.newest_sequence, Some(3));
        assert!(page.has_newer);
        let page = journal
            .conversation_history_before(chat, u64::MAX, 3)
            .await
            .unwrap();
        assert_eq!(page.oldest_sequence, Some(2));
        assert_eq!(page.events.len(), 3);
        assert!(resolved(&page.events[0].renderer_payload));
        assert!(resolved(&page.events[1].renderer_payload));
        assert!(!resolved(&page.events[2].renderer_payload));
        let payload: serde_json::Value =
            serde_json::from_slice(&page.events[2].renderer_payload).unwrap();
        assert_eq!(payload["approval_id"], "pending");
    }

    #[tokio::test]
    async fn event_journal_projects_bound_task_events_and_recovers_after_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("conversation.db");
        let journal = crate::EventJournal::open(&path).unwrap();
        let (accepted, _) = journal
            .accept_conversation_message(
                "conversation-1",
                "workspace-1",
                "task-1",
                "client-1",
                "secret sk-12345678901234567890",
            )
            .await
            .unwrap();
        assert!(!accepted.deduplicated);
        journal
            .record(&crate::CoreEvent::AssistantDelta {
                task_id: "task-1".into(),
                content: "part".into(),
            })
            .await
            .unwrap();
        journal
            .record(&crate::CoreEvent::TaskCompleted {
                task_id: "task-1".into(),
                final_message: "done".into(),
                terminal_status: None,
            })
            .await
            .unwrap();

        let page = journal
            .conversation_history_after("conversation-1", 0, 10)
            .await
            .unwrap();
        assert_eq!(
            page.events
                .iter()
                .map(|event| event.sequence)
                .collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );
        assert_eq!(page.events[1].kind, "assistant_message_delta");
        assert_eq!(page.events[2].kind, "assistant_message_finalized");
        assert_eq!(page.events[3].kind, "task_completed");
        let renderer = String::from_utf8(page.events[0].renderer_payload.clone()).unwrap();
        assert!(!renderer.contains("sk-12345678901234567890"));
        drop(journal);

        let reopened = crate::EventJournal::open(&path).unwrap();
        let resumed = reopened
            .conversation_history_after("conversation-1", 2, 10)
            .await
            .unwrap();
        assert_eq!(
            resumed
                .events
                .iter()
                .map(|event| event.sequence)
                .collect::<Vec<_>>(),
            vec![3, 4]
        );
        let (retry, _) = reopened
            .accept_conversation_message(
                "conversation-1",
                "workspace-1",
                "task-retry",
                "client-1",
                "secret sk-12345678901234567890",
            )
            .await
            .unwrap();
        assert!(retry.deduplicated);
        assert_eq!(retry.task_id, "task-1");
    }

    #[tokio::test]
    async fn model_history_contains_prior_user_and_assistant_messages_but_not_current_prompt() {
        let directory = tempfile::tempdir().unwrap();
        let journal = crate::EventJournal::open(directory.path().join("model-history.db")).unwrap();
        let (first, _) = journal
            .accept_conversation_message(
                "conversation-model-history",
                "workspace-1",
                "task-1",
                "client-1",
                "earlier question",
            )
            .await
            .unwrap();
        journal
            .record(&crate::CoreEvent::TaskCompleted {
                task_id: first.task_id,
                final_message: "earlier answer".into(),
                terminal_status: None,
            })
            .await
            .unwrap();
        let (current, _) = journal
            .accept_conversation_message(
                "conversation-model-history",
                "workspace-1",
                "task-2",
                "client-2",
                "current request",
            )
            .await
            .unwrap();

        let history = journal
            .model_conversation_history_before("conversation-model-history", current.event.sequence)
            .await
            .unwrap();

        assert_eq!(history.len(), 2);
        assert_eq!(
            history[0].role,
            evohime_model_gateway::providers::ChatRole::User
        );
        assert_eq!(history[0].content, "earlier question");
        assert_eq!(
            history[1].role,
            evohime_model_gateway::providers::ChatRole::Assistant
        );
        assert_eq!(history[1].content, "earlier answer");
    }

    #[tokio::test]
    async fn event_projection_bundle_rolls_back_and_recovers_after_injected_failure() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("conversation-atomic.db");
        let journal = crate::EventJournal::open(&path).unwrap();
        journal
            .accept_conversation_message(
                "conversation-atomic",
                "workspace-atomic",
                "task-atomic",
                "client-atomic",
                "hello",
            )
            .await
            .unwrap();

        journal.fail_next_record_after_primary();
        let error = journal
            .record(&crate::CoreEvent::TaskCompleted {
                task_id: "task-atomic".into(),
                final_message: "done".into(),
                terminal_status: None,
            })
            .await
            .expect_err("injected failure must abort the transaction");
        assert!(error
            .to_string()
            .contains("injected journal failure after primary event"));
        drop(journal);

        let reopened = crate::EventJournal::open(&path).unwrap();
        let replay = reopened.replay(0, 20).await.unwrap();
        assert!(replay
            .iter()
            .all(|event| event.event_type != "task.completed"));
        let history = reopened
            .conversation_history_after("conversation-atomic", 0, 20)
            .await
            .unwrap();
        assert_eq!(history.events.len(), 1);
        assert_eq!(history.events[0].kind, "user_message_accepted");

        reopened
            .record(&crate::CoreEvent::TaskCompleted {
                task_id: "task-atomic".into(),
                final_message: "done".into(),
                terminal_status: None,
            })
            .await
            .unwrap();
        let recovered_history = reopened
            .conversation_history_after("conversation-atomic", 0, 20)
            .await
            .unwrap();
        assert_eq!(
            recovered_history
                .events
                .iter()
                .map(|event| event.kind.as_str())
                .collect::<Vec<_>>(),
            vec![
                "user_message_accepted",
                "assistant_message_finalized",
                "task_completed"
            ]
        );
    }
}
