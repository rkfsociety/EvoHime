//! OpenAI Responses API provider.
//!
//! This is deliberately separate from the Chat Completions provider: Codex
//! models are exposed through Responses, and the wire format for function
//! calls is different.

use crate::config::{LiteRouterConfig, ModelRateLimitConfig, RequestPacingConfig};
use crate::providers::{
    ChatFuture, ChatMessage, ChatRequestOptions, ChatRole, ModelProvider, ProviderError,
    ProviderKind, TokenStream,
};
use crate::rate_limit_signal::{
    clear_provider_rate_limit, record_quota_window_for, record_request_cooldown_for,
};
use crate::retry::{
    classify_rate_limit, compute_backoff, compute_backoff_with_retry_after, is_retryable_status,
    parse_rate_limit_delay, parse_retry_after_seconds, read_bounded_provider_error_body,
    RateLimitClass, RetryPolicy,
};
use crate::tools::{ChatResult, ChatStreamItem, LlmUsage, NativeToolCall, ToolSpec};
use async_stream::stream;
use futures_util::StreamExt;
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// Provider adapter for the OpenAI Responses API.
#[derive(Debug)]
pub struct OpenAIResponsesProvider {
    config: LiteRouterConfig,
    client: Client,
    retry: RetryPolicy,
    request_gate: Arc<Mutex<ResponsesRequestGate>>,
    pacing: RequestPacingConfig,
    model_rate_limits: HashMap<String, ModelRateLimitConfig>,
}

#[derive(Debug, Default)]
struct ResponsesRequestGate {
    last_request: Option<Instant>,
    model_requests: HashMap<String, VecDeque<(Instant, i64)>>,
}

impl OpenAIResponsesProvider {
    /// Creates the adapter with retry defaults loaded from the environment.
    pub fn new(config: LiteRouterConfig) -> Result<Self, ProviderError> {
        Self::with_retry(config, RetryPolicy::from_env())
    }

    /// Creates the adapter with an explicit retry policy and no request pacing.
    pub fn with_retry(config: LiteRouterConfig, retry: RetryPolicy) -> Result<Self, ProviderError> {
        Self::with_pacing(config, retry, RequestPacingConfig::disabled())
    }

    /// Creates the adapter with explicit retry and request pacing.
    pub fn with_pacing(
        config: LiteRouterConfig,
        retry: RetryPolicy,
        pacing: RequestPacingConfig,
    ) -> Result<Self, ProviderError> {
        Self::with_pacing_and_model_limits(config, retry, pacing, HashMap::new())
    }

    /// Creates the adapter with optional per-model request limits.
    pub fn with_pacing_and_model_limits(
        config: LiteRouterConfig,
        retry: RetryPolicy,
        pacing: RequestPacingConfig,
        model_rate_limits: HashMap<String, ModelRateLimitConfig>,
    ) -> Result<Self, ProviderError> {
        if config.api_key.trim().is_empty() {
            return Err(ProviderError::Config(
                "OpenAI Responses API key must not be empty".into(),
            ));
        }
        let client = crate::client_builder_with_identity()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|error| ProviderError::Http(error.to_string()))?;
        Ok(Self {
            config,
            client,
            retry,
            request_gate: Arc::new(Mutex::new(ResponsesRequestGate::default())),
            pacing: pacing.normalized(),
            model_rate_limits,
        })
    }

    async fn wait_for_request_slot(&self, model: &str) {
        let mut previous = self.request_gate.lock().await;
        let reset_schedule = self
            .model_rate_limits
            .get("*")
            .filter(|limits| limits.enabled)
            .or_else(|| {
                self.model_rate_limits
                    .get(model)
                    .filter(|limits| limits.enabled)
            })
            .map(ModelRateLimitConfig::reset_schedule)
            .unwrap_or_default();
        loop {
            let mut delay = crate::rate_limit_signal::request_cooldown_until_for(
                &self.config,
                model,
            )
            .map(|until| {
                Duration::from_millis(until.saturating_sub(super::current_unix_ms()).max(0) as u64)
            });
            let pacing_delay = self.pacing.interval_for_model(model).and_then(|interval| {
                previous.last_request.and_then(|started| {
                    let elapsed = started.elapsed();
                    (elapsed < interval).then_some(interval - elapsed)
                })
            });
            if let Some(wait) = pacing_delay {
                delay = Some(delay.map_or(wait, |current| current.max(wait)));
            }
            if let Some(limits) = self
                .model_rate_limits
                .get(model)
                .filter(|limits| limits.has_request_caps())
                .or_else(|| {
                    self.model_rate_limits
                        .get("*")
                        .filter(|limits| limits.has_request_caps())
                })
            {
                let now_instant = Instant::now();
                let now_ms = super::current_unix_ms();
                let key = if self
                    .model_rate_limits
                    .get(model)
                    .is_some_and(|limits| limits.has_request_caps())
                {
                    model
                } else {
                    "*"
                };
                let timestamps = previous.model_requests.entry(key.to_owned()).or_default();
                if let Some(wait) = super::compute_request_limit_delay(
                    timestamps,
                    limits,
                    reset_schedule,
                    now_instant,
                    now_ms,
                ) {
                    delay = Some(delay.map_or(wait, |current| current.max(wait)));
                }
            }
            if let Some(delay) = delay {
                drop(previous);
                tokio::time::sleep(delay).await;
                previous = self.request_gate.lock().await;
                continue;
            }
            let now = Instant::now();
            let now_ms = super::current_unix_ms();
            previous.last_request = Some(now);
            if self
                .model_rate_limits
                .get(model)
                .filter(|limits| limits.has_request_caps())
                .or_else(|| {
                    self.model_rate_limits
                        .get("*")
                        .filter(|limits| limits.has_request_caps())
                })
                .is_some()
            {
                previous
                    .model_requests
                    .entry(
                        if self
                            .model_rate_limits
                            .get(model)
                            .is_some_and(|limits| limits.has_request_caps())
                        {
                            model
                        } else {
                            "*"
                        }
                        .to_owned(),
                    )
                    .or_default()
                    .push_back((now, now_ms));
            }
            return;
        }
    }

    fn responses_url(&self) -> String {
        format!("{}/responses", self.config.base_url.trim_end_matches('/'))
    }

    async fn request(
        &self,
        model: &str,
        messages: &[ChatMessage],
        tools: Option<&[ToolSpec]>,
        stream: bool,
        options: ChatRequestOptions,
    ) -> Result<reqwest::Response, ProviderError> {
        if options.strict_single_attempt
            && (options.max_retries != Some(0)
                || options.max_output_tokens.is_none_or(|value| value == 0)
                || options.max_output_bytes.is_none_or(|value| value == 0))
        {
            return Err(ProviderError::Config(
                "strict_model_budget_unavailable".into(),
            ));
        }
        let strict_client = if options.strict_single_attempt {
            Some(
                crate::client_builder_with_identity()
                    .redirect(reqwest::redirect::Policy::none())
                    .retry(reqwest::retry::never())
                    .connect_timeout(Duration::from_secs(15))
                    .timeout(Duration::from_secs(120))
                    .build()
                    .map_err(|_| ProviderError::Config("strict_model_budget_unavailable".into()))?,
            )
        } else {
            None
        };
        let mut body = json!({
            "model": model,
            "input": messages.iter().map(response_input).collect::<Vec<_>>(),
            "tools": tools.map(|items| items.iter().map(response_tool).collect::<Vec<_>>()),
            "stream": stream,
            "store": false,
        });
        if let Some(effort) = options.reasoning_effort {
            let effort = effort.for_model(model);
            if effort != crate::providers::ReasoningEffort::Off {
                body["reasoning"] = json!({"effort": effort.as_api_str()});
            }
        }
        if let Some(max_output_tokens) = options.max_output_tokens {
            body["max_output_tokens"] = json!(max_output_tokens);
        }
        let max_retries = options.max_retries.unwrap_or(self.retry.max_retries);
        let mut attempt = 0_u32;
        loop {
            self.wait_for_request_slot(model).await;
            let reservation = crate::limit_windows::acquire_route(
                &self.config.base_url,
                &self.config.api_key,
                model,
                &self.model_rate_limits,
                crate::limit_windows::estimate_tokens(messages, options.max_output_tokens),
            )
            .await;
            let request_started = Instant::now();
            let response = strict_client
                .as_ref()
                .unwrap_or(&self.client)
                .post(self.responses_url())
                .bearer_auth(&self.config.api_key)
                .json(&body)
                .send()
                .await;
            if let Ok(response) = &response {
                crate::limit_windows::observe_headers(reservation.model_key(), response.headers());
            }
            match response {
                Ok(mut response) if response.status().is_success() => {
                    response.extensions_mut().insert(reservation);
                    clear_provider_rate_limit(&self.config, model, request_started);
                    return Ok(response);
                }
                Ok(response) => {
                    let status = response.status();
                    let reported_recovery =
                        crate::limit_windows::reported_recovery(response.headers());
                    let retry_after = parse_retry_after_seconds(response.headers());
                    let body = read_bounded_provider_error_body(response).await;
                    let mut diagnostics = body.diagnostics;
                    diagnostics.provider_attempts = attempt.saturating_add(1);
                    let rate_limit = classify_rate_limit(status, &body.text);
                    let request_window = crate::retry::request_rate_window(&body.text);
                    let definitive_quota =
                        crate::retry::is_definitive_quota_response_body(&body.text);
                    if let Some(class) = rate_limit {
                        let cooldown = retry_after
                            .filter(|delay| request_window.is_none() || !delay.is_zero())
                            .into_iter()
                            .chain(if request_window.is_some() {
                                crate::retry::request_window_recovery(&body.text)
                            } else {
                                parse_rate_limit_delay(&body.text)
                            })
                            .chain(reported_recovery.filter(|_| request_window.is_some()))
                            .max()
                            .unwrap_or_else(|| match class {
                                RateLimitClass::Exhausted => Duration::from_secs(86_400),
                                RateLimitClass::Transient
                                | RateLimitClass::Concurrency
                                | RateLimitClass::Unknown => {
                                    request_window.unwrap_or(Duration::from_secs(8))
                                }
                            });
                        diagnostics.error_type = Some("rate_limit_error".into());
                        diagnostics.code = Some(
                            match class {
                                RateLimitClass::Exhausted => "quota_exhausted",
                                RateLimitClass::Concurrency => "concurrency_limit",
                                RateLimitClass::Transient => "request_rate_limit",
                                RateLimitClass::Unknown => "rate_limit_exceeded",
                            }
                            .into(),
                        );
                        if class == RateLimitClass::Exhausted {
                            record_quota_window_for(
                                &self.config,
                                model,
                                if definitive_quota {
                                    cooldown.max(Duration::from_secs(86_400))
                                } else {
                                    cooldown
                                },
                            );
                            diagnostics.message = Some("provider quota exhausted".into());
                        } else {
                            record_request_cooldown_for(&self.config, model, cooldown);
                            diagnostics.message = Some("rate limit exceeded".into());
                            return Err(ProviderError::api_with_diagnostics(
                                status.as_u16(),
                                &diagnostics,
                            ));
                        }
                    }
                    if !definitive_quota && status.as_u16() == 429 && attempt < max_retries {
                        if let Some(delay) = reported_recovery {
                            tokio::time::sleep(delay).await;
                            attempt = attempt.saturating_add(1);
                            continue;
                        }
                    }
                    if rate_limit.is_none() && is_retryable_status(status) && attempt < max_retries
                    {
                        tokio::time::sleep(compute_backoff_with_retry_after(
                            attempt,
                            &self.retry,
                            retry_after,
                        ))
                        .await;
                        attempt = attempt.saturating_add(1);
                        continue;
                    }
                    return Err(ProviderError::api_with_diagnostics(
                        status.as_u16(),
                        &diagnostics,
                    ));
                }
                Err(error) if attempt < max_retries => {
                    tokio::time::sleep(compute_backoff(attempt, &self.retry, None)).await;
                    attempt = attempt.saturating_add(1);
                    let _ = error;
                }
                Err(error) => return Err(ProviderError::Http(error.to_string())),
            }
        }
    }
}

impl ModelProvider for OpenAIResponsesProvider {
    fn scoped_quota_recovery(&self, model: &str) -> Option<crate::QuotaRecovery> {
        Some(crate::rate_limit_signal::quota_recovery_for(
            &self.config,
            model,
        ))
    }

    fn scoped_request_cooldown(&self, model: &str) -> Option<Option<i64>> {
        Some(crate::rate_limit_signal::request_cooldown_until_for(
            &self.config,
            model,
        ))
    }

    fn kind(&self) -> ProviderKind {
        ProviderKind::OpenAIResponses
    }
    fn model_name(&self) -> &str {
        &self.config.model
    }
    fn base_url(&self) -> &str {
        &self.config.base_url
    }

    fn image_output_capability(&self) -> Option<crate::provider_contract::ImageOutputCapability> {
        crate::providers::image_output::is_official_openai_endpoint(&self.config.base_url)
            .then(crate::providers::image_output::openai_image_capability)
    }

    fn image_output_models(&self) -> crate::providers::ImageOutputCatalogFuture<'_> {
        if crate::providers::image_output::is_official_openai_endpoint(&self.config.base_url) {
            Box::pin(async { Ok(crate::providers::image_output::openai_image_models()) })
        } else {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    fn generate_image<'a>(
        &'a self,
        request: crate::provider_contract::ImageProviderRequest,
    ) -> crate::providers::ImageOutputFuture<'a> {
        Box::pin(crate::providers::image_output::generate_openai_image(
            &self.client,
            &self.config,
            request,
        ))
    }

    fn supports_structured_output(&self) -> bool {
        true
    }

    fn supports_tool_calls(&self) -> bool {
        true
    }

    fn stream_chat(&self, messages: &[ChatMessage]) -> TokenStream {
        self.stream_chat_with_model(&self.config.model, messages)
    }

    fn stream_chat_with_model(&self, model: &str, messages: &[ChatMessage]) -> TokenStream {
        let provider = Self {
            config: self.config.clone(),
            client: self.client.clone(),
            retry: self.retry.clone(),
            model_rate_limits: self.model_rate_limits.clone(),
            request_gate: Arc::clone(&self.request_gate),
            pacing: self.pacing,
        };
        let model = model.to_string();
        let messages = messages.to_vec();
        Box::pin(stream! {
            let response = match provider
                .request(&model, &messages, None, true, ChatRequestOptions::default())
                .await
            {
                Ok(response) => response,
                Err(error) => { yield Err(error); return; }
            };
            let mut buffer = String::new();
            let reservation = crate::limit_windows::response_reservation(&response);
            let mut bytes = response.bytes_stream();
            while let Some(chunk) = bytes.next().await {
                let chunk = match chunk {
                    Ok(chunk) => chunk,
                    Err(error) => { yield Err(ProviderError::Stream(error.to_string())); return; }
                };
                buffer.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(line) = take_sse_line(&mut buffer) {
                    if let Some(item) = parse_stream_event(&line) {
                        if let (Some(reservation), Ok(ChatStreamItem::Usage(usage))) = (&reservation, &item) {
                            reservation.record_usage(u64::from(usage.total_tokens));
                        }
                        yield item;
                    }
                }
            }
            if !buffer.trim().is_empty() {
                if let Some(item) = parse_stream_event(buffer.trim()) { yield item; }
            }
        })
    }

    fn chat_with_tools(
        &self,
        model: Option<&str>,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
    ) -> ChatFuture {
        let provider = Self {
            config: self.config.clone(),
            client: self.client.clone(),
            retry: self.retry.clone(),
            model_rate_limits: self.model_rate_limits.clone(),
            request_gate: Arc::clone(&self.request_gate),
            pacing: self.pacing,
        };
        let model = model
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(&self.config.model)
            .to_string();
        let messages = messages.to_vec();
        let tools = tools.to_vec();
        Box::pin(async move {
            let response = provider
                .request(
                    &model,
                    &messages,
                    Some(&tools),
                    false,
                    ChatRequestOptions::default(),
                )
                .await?;
            let reservation = crate::limit_windows::response_reservation(&response);
            let payload: Value = response
                .json()
                .await
                .map_err(|error| ProviderError::Api(error.to_string()))?;
            let result = parse_result(&payload);
            if let (Some(reservation), Some(usage)) = (&reservation, result.usage) {
                reservation.record_usage(u64::from(usage.total_tokens));
            }
            Ok(result)
        })
    }

    fn chat_with_tools_with_options(
        &self,
        model: Option<&str>,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        options: ChatRequestOptions,
    ) -> ChatFuture {
        let provider = Self {
            config: self.config.clone(),
            client: self.client.clone(),
            retry: self.retry.clone(),
            model_rate_limits: self.model_rate_limits.clone(),
            request_gate: Arc::clone(&self.request_gate),
            pacing: self.pacing,
        };
        let model = model
            .filter(|value| !value.trim().is_empty())
            .unwrap_or(&self.config.model)
            .to_string();
        let messages = messages.to_vec();
        let tools = tools.to_vec();
        Box::pin(async move {
            let response = provider
                .request(&model, &messages, Some(&tools), false, options)
                .await?;
            let reservation = crate::limit_windows::response_reservation(&response);
            let payload: Value = response
                .json()
                .await
                .map_err(|error| ProviderError::Api(error.to_string()))?;
            let result = parse_result(&payload);
            if let (Some(reservation), Some(usage)) = (&reservation, result.usage) {
                reservation.record_usage(u64::from(usage.total_tokens));
            }
            Ok(result)
        })
    }
}

fn response_input(message: &ChatMessage) -> Value {
    match message.role {
        ChatRole::Tool => {
            json!({ "type": "function_call_output", "call_id": message.tool_call_id, "output": message.content })
        }
        _ if message.images.is_empty() => {
            json!({ "role": message.role.as_str(), "content": message.content })
        }
        _ => {
            let mut content = vec![json!({"type":"input_text","text":message.content})];
            content.extend(message.images.iter().map(|image| {
                json!({
                    "type": "input_image",
                    "image_url": format!("data:{};base64,{}", image.mime_type, image.data_base64)
                })
            }));
            json!({ "role": message.role.as_str(), "content": content })
        }
    }
}

fn response_tool(tool: &ToolSpec) -> Value {
    // The declared name is already the canonical Core id, so it goes to the
    // provider unchanged and a returned call needs no reverse lookup.
    json!({ "type": "function", "name": tool.function.name, "description": tool.function.description, "parameters": tool.function.parameters, "strict": tool.function.strict.unwrap_or(false) })
}

fn parse_stream_event(line: &str) -> Option<Result<ChatStreamItem, ProviderError>> {
    let data = line.strip_prefix("data:")?.trim();
    if data == "[DONE]" {
        return None;
    }
    let value: Value = match serde_json::from_str(data) {
        Ok(value) => value,
        Err(error) => return Some(Err(ProviderError::Stream(error.to_string()))),
    };
    match value.get("type").and_then(Value::as_str) {
        Some("response.output_text.delta") => value
            .get("delta")
            .and_then(Value::as_str)
            .map(|text| Ok(ChatStreamItem::Delta(text.to_string()))),
        Some("response.reasoning_summary_text.delta") | Some("response.reasoning_text.delta") => {
            value
                .get("delta")
                .and_then(Value::as_str)
                .map(|text| Ok(ChatStreamItem::Thinking(text.to_string())))
        }
        Some("response.completed") => value
            .get("response")
            .map(|response| Ok(ChatStreamItem::Usage(parse_usage(response)))),
        Some("error") => Some(Err(ProviderError::Api(
            "Responses API returned an error event".into(),
        ))),
        _ => None,
    }
}

fn parse_result(payload: &Value) -> ChatResult {
    let mut result = ChatResult {
        usage: Some(parse_usage(payload)),
        ..ChatResult::default()
    };
    if result.usage.is_some_and(LlmUsage::is_empty) {
        result.usage = None;
    }
    for item in payload
        .get("output")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match item.get("type").and_then(Value::as_str) {
            Some("message") => {
                if let Some(content) = item.get("content").and_then(Value::as_array) {
                    for part in content {
                        if let Some(text) = part.get("text").and_then(Value::as_str) {
                            result.content.push_str(text);
                        }
                    }
                }
            }
            Some("function_call") => {
                let name = item.get("name").and_then(Value::as_str).unwrap_or_default();
                if !name.is_empty() {
                    result.tool_calls.push(NativeToolCall {
                        id: item
                            .get("call_id")
                            .or_else(|| item.get("id"))
                            .and_then(Value::as_str)
                            .unwrap_or("call")
                            .to_string(),
                        name: name.to_string(),
                        arguments: item
                            .get("arguments")
                            .and_then(Value::as_str)
                            .unwrap_or("{}")
                            .to_string(),
                    });
                }
            }
            _ => {}
        }
    }
    result
}

fn parse_usage(value: &Value) -> LlmUsage {
    let usage = value.get("usage").unwrap_or(value);
    let count = |value: Option<&Value>| {
        value
            .and_then(Value::as_u64)
            .map(|n| n.min(u32::MAX as u64) as u32)
    };
    let mut result = LlmUsage::from_parts(
        count(usage.get("input_tokens")).unwrap_or(0),
        count(usage.get("output_tokens")).unwrap_or(0),
    );
    result.cache_read_input_tokens = count(
        usage
            .get("input_tokens_details")
            .and_then(|v| v.get("cached_tokens")),
    );
    result.thinking_tokens = count(
        usage
            .get("output_tokens_details")
            .and_then(|v| v.get("reasoning_tokens")),
    );
    result
}

fn take_sse_line(buffer: &mut String) -> Option<String> {
    let end = buffer.find('\n')?;
    let line = buffer[..end].trim_end_matches('\r').to_string();
    buffer.drain(..=end);
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responses_usage_preserves_cached_and_reasoning_tokens() {
        let usage = parse_usage(&serde_json::json!({"usage": {
            "input_tokens": 100, "output_tokens": 20,
            "input_tokens_details": {"cached_tokens": 65},
            "output_tokens_details": {"reasoning_tokens": 8}
        }}));
        assert_eq!(usage.total_tokens, 120);
        assert_eq!(usage.cache_read_input_tokens, Some(65));
        assert_eq!(usage.thinking_tokens, Some(8));
    }

    #[test]
    fn parses_responses_text_delta() {
        let item =
            parse_stream_event("data: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}")
                .expect("event")
                .expect("ok");
        assert_eq!(item, ChatStreamItem::Delta("hi".into()));
    }

    #[test]
    fn response_tool_declaration_uses_provider_safe_name() {
        let tool = ToolSpec::function("read", "Read a file", json!({"type": "object"}));
        let value = response_tool(&tool);
        assert_eq!(value["name"], "read");
    }

    #[test]
    fn response_input_encodes_attached_images_as_input_image_parts() {
        let mut message = ChatMessage::text(ChatRole::User, "inspect this");
        message.images.push(crate::providers::ChatImage {
            mime_type: "image/jpeg".into(),
            data_base64: "anBn".into(),
        });
        let value = response_input(&message);
        assert_eq!(value["content"][0]["type"], "input_text");
        assert_eq!(value["content"][1]["type"], "input_image");
        assert_eq!(
            value["content"][1]["image_url"],
            "data:image/jpeg;base64,anBn"
        );
    }

    #[test]
    fn parses_function_call_output() {
        let value = json!({"output":[{"type":"function_call","call_id":"call_1","name":"git_status","arguments":"{}"}]});
        let result = parse_result(&value);
        assert_eq!(result.tool_calls[0].name, "git_status");
        assert_eq!(result.tool_calls[0].id, "call_1");
    }

    #[test]
    fn stream_error_event_does_not_expose_provider_message() {
        let result = parse_stream_event(
            r#"data: {"type":"error","message":"https://provider.test/?token=secret"}"#,
        );
        let error = result.expect("error event").expect_err("event must fail");
        assert!(!error.to_string().contains("provider.test"));
        assert!(!error.to_string().contains("secret"));
    }
}
