use crate::config::{
    LiteRouterConfig, ModelRateLimitConfig, ProviderProfileId, RequestPacingConfig,
};
use crate::model_ranker::get_ranked_models;
use crate::providers::{
    ChatFuture, ChatMessage, ChatRequestOptions, ModelProvider, ProviderError, ProviderKind,
    ThinkingConfig, TokenStream,
};
#[cfg(test)]
use crate::rate_limit_signal::clear_rate_limit;
use crate::rate_limit_signal::{
    clear_provider_rate_limit, record_known_quota_window_for, record_quota_window_for,
    record_request_cooldown_for,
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
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

/// Serializes requests and remembers the pacing interval the provider demands.
#[derive(Debug, Default)]
struct RequestGate {
    /// Shared by streaming and non-streaming calls to the same endpoint.
    rejected_cache_keys: HashSet<String>,
    /// Start time of the most recent request.
    last_request: Option<Instant>,
    /// Interval learned from a provider rate-limit reply.
    min_interval: Option<Duration>,
    /// Rolling request timestamps keyed by exact model id.
    model_requests: HashMap<String, VecDeque<(Instant, i64)>>,
}

/// LiteRouter — OpenAI-compatible provider.
///
/// API docs: `docs/providers/literouter.md`
#[derive(Debug)]
pub struct LiteRouterProvider {
    config: LiteRouterConfig,
    client: Client,
    retry: RetryPolicy,
    reasoning_effort: Option<&'static str>,
    request_gate: Arc<Mutex<RequestGate>>,
    pacing: RequestPacingConfig,
    model_rate_limits: HashMap<String, ModelRateLimitConfig>,
    /// Safe default when no explicit per-model concurrency limit is set.
    default_concurrency_limit: u32,
    hive_free_retry_gap: Option<Duration>,
    verified_free_fence: Option<crate::verified_free_route::VerifiedFreeRouteFence>,
}

impl LiteRouterProvider {
    // Billing lookup is read-only and restricted to the official API origin.
    // A separate client disables redirects so credentials cannot cross origins.
    async fn billed_cost(&self, id: Option<&str>) -> Option<u64> {
        if self.config.api_key.is_empty()
            || self.config.base_url.trim_end_matches('/') != "https://api.literouter.com/v1"
        {
            return None;
        }
        let id = id.filter(|id| {
            !id.is_empty()
                && id.len() <= 200
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })?;
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(3))
            .build()
            .ok()?;
        let response = client
            .get("https://api.literouter.com/v1/generation")
            .query(&[("id", id)])
            .bearer_auth(&self.config.api_key)
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let mut body = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.ok()?;
            if body.len().saturating_add(chunk.len()) > 64 * 1024 {
                return None;
            }
            body.extend_from_slice(&chunk);
        }
        let value: Value = serde_json::from_slice(&body).ok()?;
        billed_cost_from_generation(&value)
    }

    /// Extra room added to a pacing hint reported by the provider.
    const RATE_LIMIT_INTERVAL_MARGIN: Duration = Duration::from_millis(250);
    /// Delay for a rate-limit reply that carries no hint and no `Retry-After`.
    const RATE_LIMIT_FALLBACK_DELAY: Duration = Duration::from_secs(8);

    /// Creates a LiteRouter adapter using retry defaults from the environment.
    pub fn new(config: LiteRouterConfig) -> Result<Self, ProviderError> {
        Self::with_retry(config, RetryPolicy::from_env())
    }

    /// Creates a LiteRouter adapter with an explicit retry policy.
    pub fn with_retry(config: LiteRouterConfig, retry: RetryPolicy) -> Result<Self, ProviderError> {
        Self::with_pacing(
            config,
            retry,
            RequestPacingConfig::for_provider(ProviderKind::LiteRouter),
        )
    }

    /// Creates a LiteRouter adapter with explicit retry and request pacing.
    pub fn with_pacing(
        config: LiteRouterConfig,
        retry: RetryPolicy,
        pacing: RequestPacingConfig,
    ) -> Result<Self, ProviderError> {
        Self::with_pacing_and_model_limits(config, retry, pacing, HashMap::new())
    }

    /// Creates an adapter with independent optional limits for exact model IDs.
    pub fn with_pacing_and_model_limits(
        config: LiteRouterConfig,
        retry: RetryPolicy,
        pacing: RequestPacingConfig,
        model_rate_limits: HashMap<String, ModelRateLimitConfig>,
    ) -> Result<Self, ProviderError> {
        if config.api_key.is_empty() {
            return Err(ProviderError::Config(
                "LiteRouter API key must not be empty".to_string(),
            ));
        }

        Self::build(config, retry, None, pacing, model_rate_limits, 1)
    }

    pub(crate) fn with_model_limits_without_auth_with_reasoning_effort(
        config: LiteRouterConfig,
        retry: RetryPolicy,
        reasoning_effort: &'static str,
        pacing: RequestPacingConfig,
        model_rate_limits: HashMap<String, ModelRateLimitConfig>,
    ) -> Result<Self, ProviderError> {
        Self::build(
            config,
            retry,
            Some(reasoning_effort),
            pacing,
            model_rate_limits,
            0,
        )
    }

    /// Creates a loopback-only local adapter without attaching an API credential.
    pub(crate) fn with_pacing_without_auth(
        config: LiteRouterConfig,
        retry: RetryPolicy,
        pacing: RequestPacingConfig,
        model_rate_limits: HashMap<String, ModelRateLimitConfig>,
    ) -> Result<Self, ProviderError> {
        if !config.api_key.is_empty() {
            return Err(ProviderError::Config(
                "unauthenticated local route must not contain a credential".into(),
            ));
        }
        Self::build(config, retry, None, pacing, model_rate_limits, 0)
    }

    /// Disables the implicit LiteRouter concurrency queue for a generic wrapper.
    pub(crate) fn without_default_concurrency_limit(mut self) -> Self {
        self.default_concurrency_limit = 0;
        self
    }

    fn build(
        config: LiteRouterConfig,
        retry: RetryPolicy,
        reasoning_effort: Option<&'static str>,
        pacing: RequestPacingConfig,
        model_rate_limits: HashMap<String, ModelRateLimitConfig>,
        default_concurrency_limit: u32,
    ) -> Result<Self, ProviderError> {
        // Core owns the request/task deadlines. Keep only a bounded connection
        // setup so a refused or unreachable endpoint fails promptly.
        let client = crate::client_builder_with_identity()
            .connect_timeout(Duration::from_secs(15))
            .build()
            .map_err(|error| ProviderError::Http(error.to_string()))?;

        Ok(Self {
            config,
            client,
            retry,
            reasoning_effort,
            request_gate: Arc::new(Mutex::new(RequestGate::default())),
            pacing: pacing.normalized(),
            model_rate_limits,
            default_concurrency_limit,
            hive_free_retry_gap: None,
            verified_free_fence: None,
        })
    }

    pub(crate) fn with_verified_free_fence(
        &self,
        fence: crate::verified_free_route::VerifiedFreeRouteFence,
    ) -> Result<Self, ProviderError> {
        fence.check_send(self.config.model.as_str())?;
        let client = crate::client_builder_with_identity()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .build()
            .map_err(|_| ProviderError::Config("verified_free_transport_unavailable".into()))?;
        Ok(Self {
            config: self.config.clone(),
            client,
            retry: self.retry.clone(),
            reasoning_effort: self.reasoning_effort,
            request_gate: Arc::clone(&self.request_gate),
            pacing: self.pacing,
            model_rate_limits: self.model_rate_limits.clone(),
            default_concurrency_limit: self.default_concurrency_limit,
            hive_free_retry_gap: None,
            verified_free_fence: Some(fence),
        })
    }

    pub(crate) fn is_verified_free_restricted(&self) -> bool {
        self.verified_free_fence.is_some()
    }

    /// Keeps retries within one Hive model call from bypassing the Core cooldown.
    pub(crate) fn with_hive_free_retry_gap(mut self, gap: Duration) -> Self {
        self.hive_free_retry_gap = Some(gap);
        self
    }

    fn hive_retry_deadline(&self, model: &str) -> Option<tokio::time::Instant> {
        self.hive_free_retry_gap
            .filter(|_| crate::config::is_free_tier_model(model))
            .map(|gap| tokio::time::Instant::now() + gap)
    }

    /// Returns the provider configuration held by this adapter.
    pub fn config(&self) -> &LiteRouterConfig {
        &self.config
    }

    pub(crate) fn image_http_client(&self) -> &Client {
        &self.client
    }

    /// Returns the configured retry policy.
    pub fn retry_policy(&self) -> &RetryPolicy {
        &self.retry
    }

    /// Returns the chat-completions endpoint derived from the configured base URL.
    pub fn chat_completions_url(&self) -> String {
        self.config.chat_completions_url()
    }

    fn concurrency_limit_for(&self, model: &str) -> u32 {
        self.model_limits_for(model)
            .map(|limits| limits.concurrency_limit)
            .filter(|limit| *limit > 0)
            .unwrap_or(self.default_concurrency_limit)
    }

    /// Exponential delay for repeated provider limit replies without a hint.
    ///
    /// Production policies grow from 0.5 to 5 seconds (capped by the usual
    /// 8-second fallback); short test policies keep their tiny delay so
    /// regression tests stay deterministic and fast.
    fn adaptive_limit_delay(&self, attempt: u32) -> Duration {
        if self.retry.max_delay < Duration::from_millis(250) {
            if self.retry.max_retries == 0 {
                return Duration::from_secs(1);
            }
            return compute_backoff(attempt.saturating_add(1), &self.retry, None);
        }
        let factor = 2u32.saturating_pow(attempt.saturating_add(1).min(16));
        let base = self.retry.base_delay.max(Duration::from_millis(250));
        let scaled = base
            .checked_mul(factor)
            .unwrap_or(Self::RATE_LIMIT_FALLBACK_DELAY);
        scaled
            .min(self.retry.max_delay.max(Duration::from_secs(5)))
            .min(Self::RATE_LIMIT_FALLBACK_DELAY)
    }

    fn resolve_initial_model(&self, explicit_model: Option<&str>) -> String {
        if let Some(model) = explicit_model.map(str::trim).filter(|m| !m.is_empty()) {
            return model.to_owned();
        }
        let configured = self.config.model.trim();
        if !configured.is_empty() {
            return configured.to_owned();
        }
        get_ranked_models().into_iter().next().unwrap_or_default()
    }

    async fn send_chat_request(
        &self,
        model: &str,
        messages: &[ChatMessage],
        tools: Option<&[ToolSpec]>,
        stream: bool,
    ) -> Result<reqwest::Response, ProviderError> {
        self.send_chat_request_internal(
            model,
            messages,
            tools,
            stream,
            None,
            ChatRequestOptions::default(),
        )
        .await
    }

    async fn send_chat_request_with_thinking(
        &self,
        model: &str,
        messages: &[ChatMessage],
        tools: Option<&[ToolSpec]>,
        thinking: Option<ThinkingConfig>,
    ) -> Result<reqwest::Response, ProviderError> {
        self.send_chat_request_internal(
            model,
            messages,
            tools,
            true,
            thinking,
            ChatRequestOptions::default(),
        )
        .await
    }

    async fn send_chat_request_with_options(
        &self,
        model: &str,
        messages: &[ChatMessage],
        tools: Option<&[ToolSpec]>,
        options: ChatRequestOptions,
    ) -> Result<reqwest::Response, ProviderError> {
        self.send_chat_request_internal(model, messages, tools, false, None, options)
            .await
    }

    async fn send_chat_request_internal(
        &self,
        model: &str,
        messages: &[ChatMessage],
        tools: Option<&[ToolSpec]>,
        stream: bool,
        thinking: Option<ThinkingConfig>,
        options: ChatRequestOptions,
    ) -> Result<reqwest::Response, ProviderError> {
        let current_model = self.resolve_initial_model(Some(model));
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
                    .https_only(self.verified_free_fence.is_some())
                    .redirect(reqwest::redirect::Policy::none())
                    .retry(reqwest::retry::never())
                    .connect_timeout(Duration::from_secs(15))
                    .build()
                    .map_err(|_| ProviderError::Config("strict_model_budget_unavailable".into()))?,
            )
        } else {
            None
        };
        if let Some(fence) = &self.verified_free_fence {
            fence.check_send_async(&current_model).await?;
            fence.check_send(&current_model)?;
        }
        let tools = tools.map(wire_tools);
        let has_tools = tools.as_ref().is_some_and(|specs| !specs.is_empty());
        let is_deepseek = self
            .config
            .base_url
            .to_ascii_lowercase()
            .contains("deepseek")
            || current_model.to_ascii_lowercase().contains("deepseek");
        let (effective_thinking, effective_reasoning_effort) = match options
            .reasoning_effort
            .map(|effort| effort.for_model(&current_model))
        {
            Some(crate::providers::ReasoningEffort::Off) if is_deepseek => (
                Some(ThinkingConfig {
                    kind: "disabled".into(),
                    budget_tokens: None,
                }),
                None,
            ),
            Some(crate::providers::ReasoningEffort::Max) if is_deepseek => (
                Some(ThinkingConfig {
                    kind: "enabled".into(),
                    budget_tokens: None,
                }),
                Some("max"),
            ),
            Some(
                crate::providers::ReasoningEffort::Low
                | crate::providers::ReasoningEffort::Medium
                | crate::providers::ReasoningEffort::High,
            ) if is_deepseek => (
                Some(ThinkingConfig {
                    kind: "enabled".into(),
                    budget_tokens: None,
                }),
                None,
            ),
            Some(effort) => (thinking, Some(effort.as_api_str())),
            None => (thinking, self.reasoning_effort),
        };
        let mut body = ChatCompletionRequest {
            prompt_cache_key: None,
            model: current_model.clone(),
            messages: messages.iter().map(ApiMessage::from_chat_message).collect(),
            stream,
            stream_options: stream.then_some(StreamOptions {
                include_usage: true,
            }),
            tools,
            tool_choice: if has_tools {
                Some(Value::String("auto".into()))
            } else {
                None
            },
            thinking: effective_thinking,
            reasoning_effort: effective_reasoning_effort,
            max_tokens: options.max_output_tokens,
        };

        let max_retries = options.max_retries.unwrap_or(self.retry.max_retries);

        let mut attempt: u32 = 0;
        let mut provider_attempts: u32 = 0;
        let mut stripped_reasoning_param = false;
        let mut retry_not_before = None;
        loop {
            if let Some(deadline) = retry_not_before.take() {
                tokio::time::sleep_until(deadline).await;
            }
            // Count every provider attempt, including retries, against the
            // free-tier budget and spread requests across the hour.
            self.wait_for_request_slot(&current_model).await;
            let reservation = crate::limit_windows::acquire_route(
                &self.config.base_url,
                &self.config.api_key,
                &current_model,
                &self.model_rate_limits,
                crate::limit_windows::estimate_tokens(messages, options.max_output_tokens),
            )
            .await;
            body.model = current_model.clone();
            crate::literouter_account::wait_for_credits(&self.config, &current_model).await;
            let free_slot =
                crate::literouter_account::acquire_free(&self.config, &current_model).await;
            let concurrency_limit = self.concurrency_limit_for(&current_model);
            let concurrency_lease = if concurrency_limit > 0 {
                Some(
                    crate::limit_windows::acquire_concurrency(
                        &self.config.base_url,
                        &self.config.api_key,
                        concurrency_limit,
                    )
                    .await,
                )
            } else {
                None
            };
            body.prompt_cache_key = prompt_cache_key(&current_model, messages);
            if body.prompt_cache_key.is_some()
                && self
                    .request_gate
                    .lock()
                    .await
                    .rejected_cache_keys
                    .contains(&current_model)
            {
                body.prompt_cache_key = None;
            }
            let mut request = strict_client
                .as_ref()
                .unwrap_or(&self.client)
                .post(self.config.chat_completions_url());
            if !self.config.api_key.is_empty() {
                request = request.bearer_auth(&self.config.api_key);
            }
            // Final pricing fence follows all potentially long quota, RPM and
            // concurrency waits. Every retry re-enters this boundary.
            if let Some(fence) = &self.verified_free_fence {
                fence.check_send_async(&current_model).await?;
                fence.check_send(&current_model)?;
            }
            let request_started = Instant::now();
            provider_attempts = provider_attempts.saturating_add(1);
            let send_result = request.json(&body).send().await;

            if let Ok(response) = &send_result {
                crate::limit_windows::observe_headers(reservation.model_key(), response.headers());
            }
            match send_result {
                Ok(mut response) if response.status().is_success() => {
                    if let Some(slot) = free_slot {
                        response.extensions_mut().insert(Arc::new(slot));
                    }
                    if let Some(lease) = concurrency_lease {
                        crate::limit_windows::record_concurrency_success(
                            &self.config.base_url,
                            &self.config.api_key,
                        );
                        response.extensions_mut().insert(Arc::new(lease));
                    }
                    response.extensions_mut().insert(reservation);
                    // Only this credential/model's earlier observations are
                    // resolved; don't erase other or concurrent failures.
                    clear_provider_rate_limit(&self.config, &current_model, request_started);
                    return Ok(response);
                }
                Ok(response) => {
                    drop(free_slot);
                    let status = response.status();
                    let reported_recovery =
                        crate::limit_windows::reported_recovery(response.headers());
                    let retry_after = parse_retry_after_seconds(response.headers());
                    let error_body = read_bounded_provider_error_body(response).await;
                    // This also covers compatibility retries.
                    retry_not_before = self.hive_retry_deadline(&current_model);
                    let mut diagnostics = error_body.diagnostics;
                    diagnostics.provider_attempts = provider_attempts;
                    let text = error_body.text;
                    if !options.strict_single_attempt
                        && matches!(status.as_u16(), 400 | 422)
                        && body.prompt_cache_key.is_some()
                        && text.to_ascii_lowercase().contains("prompt_cache_key")
                    {
                        self.request_gate
                            .lock()
                            .await
                            .rejected_cache_keys
                            .insert(current_model.clone());
                        continue;
                    }
                    if !options.strict_single_attempt
                        && status.as_u16() == 400
                        && !stripped_reasoning_param
                        && (body.reasoning_effort.is_some() || body.thinking.is_some())
                    {
                        let lower = text.to_ascii_lowercase();
                        if lower.contains("reasoning_effort")
                            || (lower.contains("thinking") && !lower.contains("reasoning_content"))
                        {
                            body.reasoning_effort = None;
                            body.thinking = None;
                            stripped_reasoning_param = true;
                            continue;
                        }
                    }
                    // Retain only fixed safe classification hints. Raw provider
                    // text is discarded before constructing any user-visible error.
                    let rate_limit_hint = classify_rate_limit(status, &text);
                    let quota_hint = text.to_ascii_lowercase().contains("quota");
                    let cloudflare_code = cloudflare_typed_error_code(&self.config.base_url, &text);
                    let rate_limit = rate_limit_hint;
                    if let Some(class) = rate_limit {
                        diagnostics.error_type = Some("rate_limit_error".into());
                        diagnostics.message = Some("rate limit exceeded".into());
                        diagnostics.code = Some(
                            match class {
                                RateLimitClass::Exhausted => "quota_exhausted",
                                RateLimitClass::Concurrency => "concurrency_limit",
                                RateLimitClass::Transient => "request_rate_limit",
                                RateLimitClass::Unknown => "rate_limit_exceeded",
                            }
                            .into(),
                        );
                    } else if status.as_u16() == 400 {
                        diagnostics.error_type = Some("invalid_request_error".into());
                    }
                    // Carry a bounded internal hint for legacy safe wording
                    // selection; never attach the provider's raw body.
                    if quota_hint && matches!(rate_limit, Some(RateLimitClass::Exhausted)) {
                        diagnostics.code = Some("quota_exhausted".into());
                    }
                    // The provider may state how long its tier needs between
                    // messages; both this retry and later requests honor it.
                    let request_window = crate::retry::request_rate_window(&text);
                    let definitive_quota = crate::retry::is_definitive_quota_response_body(&text);
                    // A long recovery window is not a permanent per-request pacing interval.
                    let pacing_hint = if request_window.is_none() {
                        parse_rate_limit_delay(&text)
                    } else {
                        None
                    };
                    if cloudflare_code.is_some() {
                        diagnostics.code = cloudflare_code.map(|code| code.to_string());
                        diagnostics.error_type = Some("cloudflare_workers_ai_error".into());
                        return Err(ProviderError::api_with_diagnostics(
                            status.as_u16(),
                            &diagnostics,
                        ));
                    }
                    let defer_to_core = options.defer_known_request_cooldown
                        && !options.strict_single_attempt
                        && max_retries > 0
                        && !diagnostics.response_body_truncated
                        && crate::retry::known_request_cooldown(status, &text);
                    let adaptive_delay = self.adaptive_limit_delay(attempt);
                    let mut model_cooldown = None;
                    let mut deferred_witness = None;
                    if let Some(class) = rate_limit {
                        // Publish the cooldown before returning: background
                        // work must sleep instead of repeating the failed
                        // request. The signal is process-local and bounded.
                        let hinted_delay = pacing_hint
                            .into_iter()
                            .chain(
                                retry_after
                                    .filter(|delay| request_window.is_none() || !delay.is_zero()),
                            )
                            .chain(crate::retry::request_window_recovery(&text))
                            .chain(
                                reported_recovery
                                    .filter(|_| request_window.is_some() || defer_to_core),
                            )
                            .max();
                        let mut cooldown = hinted_delay.unwrap_or(match class {
                            RateLimitClass::Exhausted => Duration::from_secs(86_400),
                            RateLimitClass::Concurrency
                            | RateLimitClass::Transient
                            | RateLimitClass::Unknown => request_window.unwrap_or(adaptive_delay),
                        });
                        // A zero recovery hint cannot create a busy Core replay.
                        if defer_to_core {
                            if cooldown.is_zero() {
                                cooldown = adaptive_delay.max(Duration::from_millis(1));
                            }
                            if let Some(deadline) = retry_not_before {
                                cooldown = cooldown.max(
                                    deadline.saturating_duration_since(tokio::time::Instant::now()),
                                );
                            }
                        }
                        if matches!(class, RateLimitClass::Exhausted) {
                            if definitive_quota {
                                // A provider reset header is not evidence that billing
                                // or token exhaustion has recovered. Do not query another
                                // quota endpoint or schedule an automatic retry.
                                cooldown = cooldown.max(Duration::from_secs(86_400));
                                record_quota_window_for(&self.config, &current_model, cooldown);
                            } else if let Some(deadline) =
                                crate::literouter_account::known_recovery_deadline(
                                    &self.config,
                                    &current_model,
                                )
                                .await
                            {
                                let remaining =
                                    deadline.saturating_sub(super::current_unix_ms()).max(1) as u64;
                                cooldown = cooldown.max(Duration::from_millis(remaining));
                                record_known_quota_window_for(
                                    &self.config,
                                    &current_model,
                                    deadline,
                                );
                            } else {
                                record_quota_window_for(&self.config, &current_model, cooldown);
                            }
                        } else {
                            if matches!(class, RateLimitClass::Concurrency) {
                                crate::limit_windows::record_concurrency_error(
                                    &self.config.base_url,
                                    &self.config.api_key,
                                    cooldown,
                                );
                            }
                            if defer_to_core {
                                deferred_witness =
                                    crate::rate_limit_signal::record_verified_request_cooldown_for(
                                        &self.config,
                                        &current_model,
                                        cooldown,
                                    );
                                if deferred_witness.is_none() {
                                    // Preserve the legacy observation, but no
                                    // witness means Core cannot safely replay.
                                    record_request_cooldown_for(
                                        &self.config,
                                        &current_model,
                                        cooldown,
                                    );
                                }
                            } else {
                                record_request_cooldown_for(&self.config, &current_model, cooldown);
                            }
                        }
                        model_cooldown = Some(cooldown);
                    }
                    drop(concurrency_lease);
                    if defer_to_core {
                        if let Some(hint) = pacing_hint {
                            self.learn_request_interval(hint).await;
                        }
                        // This request has already published its cooldown and
                        // released its provider lease. A pinned Core caller
                        // owns the bounded wait, cancellation and next attempt.
                        // Do not sleep or resend inside the model timeout.
                        diagnostics.code = Some(
                            if matches!(rate_limit, Some(RateLimitClass::Concurrency)) {
                                "concurrency_limit_deferred"
                            } else {
                                "request_rate_limit_deferred"
                            }
                            .into(),
                        );
                        return Err(ProviderError::api_with_deferred_cooldown(
                            status.as_u16(),
                            &diagnostics,
                            deferred_witness,
                        ));
                    }
                    if !definitive_quota
                        && request_window.is_none()
                        && status.as_u16() == 429
                        && attempt < max_retries
                    {
                        if let Some(delay) = reported_recovery {
                            tokio::time::sleep(delay).await;
                            attempt = attempt.saturating_add(1);
                            continue;
                        }
                    }
                    if matches!(rate_limit, Some(RateLimitClass::Exhausted)) {
                        return Err(ProviderError::api_with_diagnostics(
                            status.as_u16(),
                            &diagnostics,
                        ));
                    }
                    if let Some(hint) = pacing_hint {
                        self.learn_request_interval(hint).await;
                    }
                    let rate_limit_retryable = matches!(
                        rate_limit,
                        Some(
                            RateLimitClass::Transient
                                | RateLimitClass::Concurrency
                                | RateLimitClass::Unknown
                        )
                    );
                    let rate_limit_cap = if matches!(rate_limit, Some(RateLimitClass::Unknown)) {
                        max_retries.min(2)
                    } else {
                        max_retries
                    };
                    if (is_retryable_status(status) || rate_limit_retryable)
                        && attempt < rate_limit_cap
                    {
                        if rate_limit_retryable {
                            tokio::time::sleep(model_cooldown.unwrap_or(adaptive_delay)).await;
                            attempt = attempt.saturating_add(1);
                            continue;
                        }
                        let delay =
                            compute_backoff_with_retry_after(attempt, &self.retry, retry_after);
                        tokio::time::sleep(delay).await;
                        attempt = attempt.saturating_add(1);
                        continue;
                    }
                    return Err(ProviderError::api_with_diagnostics(
                        status.as_u16(),
                        &diagnostics,
                    ));
                }
                Err(error) => {
                    drop(free_slot);
                    drop(concurrency_lease);
                    retry_not_before = self.hive_retry_deadline(&current_model);
                    if attempt < max_retries {
                        let delay = compute_backoff(attempt, &self.retry, None);
                        tokio::time::sleep(delay).await;
                        attempt = attempt.saturating_add(1);
                        continue;
                    }
                    return Err(ProviderError::Http(error.to_string()));
                }
            }
        }
    }

    /// Whether a rolling cap is actually configured for this model.
    fn tracks_model_limits(&self, model: &str) -> bool {
        self.model_limits_for(model)
            .is_some_and(ModelRateLimitConfig::has_request_caps)
    }

    fn model_limits_for(&self, model: &str) -> Option<&ModelRateLimitConfig> {
        self.model_rate_limits
            .get(model)
            .filter(|limits| limits.enabled)
            .or_else(|| {
                self.model_rate_limits
                    .get("*")
                    .filter(|limits| limits.enabled)
            })
    }

    fn request_limit_key<'a>(&self, model: &'a str) -> &'a str {
        if self
            .model_rate_limits
            .get(model)
            .is_some_and(|limits| limits.enabled)
        {
            model
        } else {
            "*"
        }
    }

    fn reset_schedule_for(&self, model: &str) -> crate::config::LimitResetSchedule {
        self.model_rate_limits
            .get("*")
            .filter(|limits| limits.enabled)
            .or_else(|| {
                self.model_rate_limits
                    .get(model)
                    .filter(|limits| limits.enabled)
            })
            .map(ModelRateLimitConfig::reset_schedule)
            .unwrap_or_default()
    }

    async fn wait_for_request_slot(&self, model: &str) {
        let mut gate = self.request_gate.lock().await;
        if !self.tracks_model_limits(model) {
            // Timestamps for a model without an active cap are not a budget:
            // dropping them keeps a disabled or removed limit from leaving
            // stale rolling history behind.
            gate.model_requests.remove(model);
        }
        let reset_schedule = self.reset_schedule_for(model);
        loop {
            let mut delay = crate::rate_limit_signal::request_cooldown_until_for(
                &self.config,
                model,
            )
            .map(|until| {
                Duration::from_millis(until.saturating_sub(super::current_unix_ms()).max(0) as u64)
            });
            let pacing_delay = self.pacing.interval_for_model(model).and_then(|base| {
                let interval = gate.min_interval.map_or(base, |learned| learned.max(base));
                gate.last_request
                    .and_then(|previous| interval.checked_sub(previous.elapsed()))
            });
            if let Some(wait) = pacing_delay {
                delay = Some(delay.map_or(wait, |current| current.max(wait)));
            }
            if let Some(limits) = self
                .model_limits_for(model)
                .filter(|limits| limits.has_request_caps())
            {
                let now_instant = Instant::now();
                let now_ms = super::current_unix_ms();
                let timestamps = gate
                    .model_requests
                    .entry(self.request_limit_key(model).to_owned())
                    .or_default();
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
                drop(gate);
                tokio::time::sleep(delay).await;
                gate = self.request_gate.lock().await;
                continue;
            }
            let now = Instant::now();
            let now_ms = crate::providers::current_unix_ms();
            gate.last_request = Some(now);
            if self.tracks_model_limits(model) {
                gate.model_requests
                    .entry(self.request_limit_key(model).to_owned())
                    .or_default()
                    .push_back((now, now_ms));
            }
            return;
        }
    }

    /// Widens the request pacing after the provider reports the interval its
    /// tier requires, so models without a `:free` suffix stop colliding with
    /// the tier window. A route with pacing disabled does not learn a pacing
    /// interval: the provider hint still delays the current retry only.
    async fn learn_request_interval(&self, hint: Duration) {
        if !self.pacing.enabled {
            return;
        }
        let interval = hint.saturating_add(Self::RATE_LIMIT_INTERVAL_MARGIN);
        let mut gate = self.request_gate.lock().await;
        gate.min_interval = Some(
            gate.min_interval
                .map_or(interval, |current| current.max(interval)),
        );
    }
}

/// Returns a documented Cloudflare Workers AI error code without retaining its
/// response message or any other provider-supplied text.
fn cloudflare_typed_error_code(base_url: &str, body: &str) -> Option<u64> {
    let normalized_base_url = base_url.trim_end_matches('/');
    let account_id = normalized_base_url
        .strip_prefix("https://api.cloudflare.com/client/v4/accounts/")?
        .strip_suffix("/ai/v1")?;
    if ProviderProfileId::cloudflare_base_url(account_id).as_deref() != Some(normalized_base_url) {
        return None;
    }

    let payload = serde_json::from_str::<Value>(body).ok()?;
    if payload.get("success").and_then(Value::as_bool) != Some(false) {
        return None;
    }
    let errors = payload.get("errors")?.as_array()?;
    if errors.len() != 1 {
        return None;
    }
    match errors[0].get("code")?.as_u64()? {
        code @ (5035 | 3036) => Some(code),
        _ => None,
    }
}

// A routing hint, not a cache lookup. Hash the stable leading system messages
// with boundaries so different policies do not share a routing hint.
fn prompt_cache_key(model: &str, messages: &[ChatMessage]) -> Option<String> {
    use sha2::{Digest, Sha256};
    let id = model.strip_prefix("openai/").unwrap_or(model);
    let system = messages.first()?;
    if !id.starts_with("gpt-")
        || system.role != crate::providers::ChatRole::System
        || system.content.is_empty()
    {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(model.as_bytes());
    hash.update([0]);
    // Route by the stable leading policy. Later system messages can contain
    // transient budget reminders and recovered context. The provider still
    // checks the actual token prefix before reusing cached input.
    let bytes = system.content.as_bytes();
    let count = bytes.len().min(16 * 1024);
    hash.update((count as u64).to_le_bytes());
    hash.update(&bytes[..count]);
    Some(hex::encode(hash.finalize()))
}

/// Adapts Core tool declarations to the OpenAI-compatible wire shape.
///
/// The function name is the Core tool id and is sent unchanged: ids already
/// match `^[a-z][a-z0-9_]*$`, which is what OpenAI and DeepSeek require. Only
/// Core-owned metadata and schema keywords the upstream rejects are removed.
/// The request may be translated to Gemini, whose function declarations reject
/// the common `additionalProperties` keyword.
fn wire_tools(specs: &[ToolSpec]) -> Vec<ToolSpec> {
    specs
        .iter()
        .cloned()
        .map(|mut spec| {
            spec.function.manifest_hash = None;
            strip_gemini_unsupported_schema_fields(&mut spec.function.parameters);
            spec
        })
        .collect()
}

fn strip_gemini_unsupported_schema_fields(value: &mut Value) {
    match value {
        Value::Object(object) => {
            object.remove("additionalProperties");
            for child in object.values_mut() {
                strip_gemini_unsupported_schema_fields(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_gemini_unsupported_schema_fields(item);
            }
        }
        _ => {}
    }
}

impl ModelProvider for LiteRouterProvider {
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
        ProviderKind::LiteRouter
    }

    fn model_name(&self) -> &str {
        &self.config.model
    }

    fn base_url(&self) -> &str {
        &self.config.base_url
    }

    fn wait_for_capacity<'a>(
        &'a self,
        model: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(crate::literouter_account::wait_for_windows(
            &self.config,
            model,
        ))
    }

    fn reported_request_limits(
        &self,
        model: &str,
    ) -> Vec<crate::limit_windows::ReportedRequestLimit> {
        crate::literouter_account::cached_model_request_limits(&self.config, model)
    }

    fn image_output_capability(&self) -> Option<crate::provider_contract::ImageOutputCapability> {
        crate::providers::image_output::is_openrouter_endpoint(&self.config.base_url).then(|| {
            crate::providers::image_output::shared_image_capability("openrouter-image-api/v1")
        })
    }

    fn image_output_models(&self) -> crate::providers::ImageOutputCatalogFuture<'_> {
        Box::pin(crate::providers::image_output::fetch_shared_image_models(
            &self.client,
            &self.config,
        ))
    }

    fn generate_image<'a>(
        &'a self,
        request: crate::provider_contract::ImageProviderRequest,
    ) -> crate::providers::ImageOutputFuture<'a> {
        Box::pin(crate::providers::image_output::generate_shared_image(
            &self.client,
            &self.config,
            request,
        ))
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
            reasoning_effort: self.reasoning_effort,
            model_rate_limits: self.model_rate_limits.clone(),
            request_gate: Arc::clone(&self.request_gate),
            pacing: self.pacing,
            default_concurrency_limit: self.default_concurrency_limit,
            hive_free_retry_gap: self.hive_free_retry_gap,
            verified_free_fence: self.verified_free_fence.clone(),
        };
        let request_messages = messages.to_vec();
        let model = model.to_string();

        Box::pin(stream! {
            let mut response = match provider
                .send_chat_request(&model, &request_messages, None, true)
                .await
            {
                Ok(response) => response,
                Err(error) => {
                    yield Err(error);
                    return;
                }
            };

            let mut buffer = String::new();
            let mut generation_id = None;
            let mut generation_cost = None;
            let reservation = crate::limit_windows::response_reservation(&response);
            let _free_slot = response.extensions_mut().remove::<Arc<crate::literouter_account::FreeSlot>>();
            let mut byte_stream = response.bytes_stream();

            while let Some(chunk) = byte_stream.next().await {
                let chunk = match chunk {
                    Ok(chunk) => chunk,
                    Err(error) => {
                        yield Err(ProviderError::Stream(error.to_string()));
                        return;
                    }
                };

                buffer.push_str(&String::from_utf8_lossy(&chunk));

                let mut consumed = 0usize;
                while let Some((next, parsed)) = take_sse_line(&buffer, consumed) {
                    if let Some(id) = stream_generation_id(&buffer[consumed..next]) {
                        generation_id = Some(id);
                    }
                    consumed = next;
                    if let Some(result) = parsed {
                        let mut result = result;
                        if let Ok(ChatStreamItem::Usage(usage)) = &mut result {
                            if generation_cost.is_none() {
                                generation_cost = Some(provider.billed_cost(generation_id.as_deref()).await);
                            }
                            usage.billed_cost_nano_usd = generation_cost.flatten();
                            if let Some(reservation) = &reservation {
                                reservation.record_usage(u64::from(usage.total_tokens));
                            }
                        }
                        yield result;
                    }
                }
                if consumed > 0 {
                    buffer.drain(..consumed);
                }
            }

            if !buffer.trim().is_empty() {
                if let Some(mut result) = parse_sse_line(buffer.trim()) {
                    if let Ok(ChatStreamItem::Usage(usage)) = &mut result {
                        if generation_cost.is_none() {
                            generation_cost = Some(provider.billed_cost(generation_id.as_deref()).await);
                        }
                        usage.billed_cost_nano_usd = generation_cost.flatten();
                    }
                    yield result;
                }
            }
        })
    }

    fn stream_with_thinking(
        &self,
        messages: &[ChatMessage],
        thinking: Option<ThinkingConfig>,
        tools: Option<&[ToolSpec]>,
    ) -> TokenStream {
        let provider = Self {
            config: self.config.clone(),
            client: self.client.clone(),
            retry: self.retry.clone(),
            reasoning_effort: self.reasoning_effort,
            model_rate_limits: self.model_rate_limits.clone(),
            request_gate: Arc::clone(&self.request_gate),
            pacing: self.pacing,
            default_concurrency_limit: self.default_concurrency_limit,
            hive_free_retry_gap: self.hive_free_retry_gap,
            verified_free_fence: self.verified_free_fence.clone(),
        };
        let model = self.resolve_initial_model(None);
        let request_messages = messages.to_vec();
        let tools = tools.map(|t| t.to_vec());

        Box::pin(stream! {
            let mut response = match provider
                .send_chat_request_with_thinking(&model, &request_messages, tools.as_deref(), thinking)
                .await
            {
                Ok(response) => response,
                Err(error) => {
                    yield Err(error);
                    return;
                }
            };

            let mut buffer = String::new();
            let mut generation_id = None;
            let mut generation_cost = None;
            let reservation = crate::limit_windows::response_reservation(&response);
            let _free_slot = response.extensions_mut().remove::<Arc<crate::literouter_account::FreeSlot>>();
            let mut byte_stream = response.bytes_stream();

            while let Some(chunk) = byte_stream.next().await {
                let chunk = match chunk {
                    Ok(chunk) => chunk,
                    Err(error) => {
                        yield Err(ProviderError::Stream(error.to_string()));
                        return;
                    }
                };

                buffer.push_str(&String::from_utf8_lossy(&chunk));

                let mut consumed = 0usize;
                while let Some((next, parsed)) = take_sse_line(&buffer, consumed) {
                    if let Some(id) = stream_generation_id(&buffer[consumed..next]) {
                        generation_id = Some(id);
                    }
                    consumed = next;
                    if let Some(result) = parsed {
                        let mut result = result;
                        if let Ok(ChatStreamItem::Usage(usage)) = &mut result {
                            if generation_cost.is_none() {
                                generation_cost = Some(provider.billed_cost(generation_id.as_deref()).await);
                            }
                            usage.billed_cost_nano_usd = generation_cost.flatten();
                            if let Some(reservation) = &reservation {
                                reservation.record_usage(u64::from(usage.total_tokens));
                            }
                        }
                        yield result;
                    }
                }
                if consumed > 0 {
                    buffer.drain(..consumed);
                }
            }

            if !buffer.trim().is_empty() {
                if let Some(mut result) = parse_sse_line(buffer.trim()) {
                    if let Ok(ChatStreamItem::Usage(usage)) = &mut result {
                        if generation_cost.is_none() {
                            generation_cost = Some(provider.billed_cost(generation_id.as_deref()).await);
                        }
                        usage.billed_cost_nano_usd = generation_cost.flatten();
                    }
                    yield result;
                }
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
            reasoning_effort: self.reasoning_effort,
            model_rate_limits: self.model_rate_limits.clone(),
            request_gate: Arc::clone(&self.request_gate),
            pacing: self.pacing,
            default_concurrency_limit: self.default_concurrency_limit,
            hive_free_retry_gap: self.hive_free_retry_gap,
            verified_free_fence: self.verified_free_fence.clone(),
        };
        let model = self.resolve_initial_model(model);
        let request_messages = messages.to_vec();
        let tools = tools.to_vec();

        Box::pin(async move {
            let mut attempt = 0;
            loop {
                let mut response = provider
                    .send_chat_request(&model, &request_messages, Some(&tools), false)
                    .await?;
                let reservation = crate::limit_windows::response_reservation(&response);
                let _free_slot = response
                    .extensions_mut()
                    .remove::<Arc<crate::literouter_account::FreeSlot>>();
                match response.json::<CompletionResponse>().await {
                    Ok(payload) => {
                        let cost = provider.billed_cost(payload.id.as_deref()).await;
                        let mut result = payload.into_chat_result();
                        if let Some(usage) = result.usage.as_mut() {
                            usage.billed_cost_nano_usd = cost;
                            if let Some(reservation) = &reservation {
                                reservation.record_usage(u64::from(usage.total_tokens));
                            }
                        }
                        return Ok(result);
                    }
                    Err(error) if attempt < provider.retry.max_retries => {
                        let delay = compute_backoff(attempt, &provider.retry, None);
                        tokio::time::sleep(delay).await;
                        attempt = attempt.saturating_add(1);
                        let _ = error;
                    }
                    Err(error) => return Err(ProviderError::Api(error.to_string())),
                }
            }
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
            reasoning_effort: self.reasoning_effort,
            model_rate_limits: self.model_rate_limits.clone(),
            request_gate: Arc::clone(&self.request_gate),
            pacing: self.pacing,
            default_concurrency_limit: self.default_concurrency_limit,
            hive_free_retry_gap: self.hive_free_retry_gap,
            verified_free_fence: self.verified_free_fence.clone(),
        };
        let model = self.resolve_initial_model(model);
        let request_messages = messages.to_vec();
        let tools = tools.to_vec();

        Box::pin(async move {
            let mut response = provider
                .send_chat_request_with_options(&model, &request_messages, Some(&tools), options)
                .await?;
            let reservation = crate::limit_windows::response_reservation(&response);
            let _free_slot = response
                .extensions_mut()
                .remove::<Arc<crate::literouter_account::FreeSlot>>();
            let payload = response
                .json::<CompletionResponse>()
                .await
                .map_err(|_| ProviderError::Api("provider response is invalid".into()))?;
            let cost = provider.billed_cost(payload.id.as_deref()).await;
            let mut result = payload.into_chat_result();
            if let Some(usage) = result.usage.as_mut() {
                usage.billed_cost_nano_usd = cost;
                if let Some(reservation) = &reservation {
                    reservation.record_usage(u64::from(usage.total_tokens));
                }
            }
            Ok(result)
        })
    }
}

#[derive(Debug, serde::Serialize)]
struct ChatCompletionRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt_cache_key: Option<String>,
    model: String,
    messages: Vec<ApiMessage>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<StreamOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<ToolSpec>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<crate::providers::ThinkingConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
}

#[derive(Debug, serde::Serialize)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Debug, serde::Serialize)]
struct ApiMessage {
    role: String,
    content: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_content: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<ApiRequestToolCall>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
}

#[derive(Debug, serde::Serialize)]
struct ApiRequestToolCall {
    id: String,
    #[serde(rename = "type")]
    kind: &'static str,
    function: ApiRequestFunction,
}

#[derive(Debug, serde::Serialize)]
struct ApiRequestFunction {
    name: String,
    arguments: String,
}

impl ApiMessage {
    fn from_chat_message(message: &ChatMessage) -> Self {
        Self {
            role: message.role.as_str().to_string(),
            content: if message.images.is_empty() {
                serde_json::Value::String(message.content.clone())
            } else {
                let mut parts =
                    vec![serde_json::json!({"type":"text","text":message.content.clone()})];
                parts.extend(message.images.iter().map(|image| serde_json::json!({
                    "type": "image_url",
                    "image_url": {"url": format!("data:{};base64,{}", image.mime_type, image.data_base64)}
                })));
                serde_json::Value::Array(parts)
            },
            reasoning_content: message.reasoning_content.clone(),
            tool_calls: message
                .tool_calls
                .iter()
                .map(|call| ApiRequestToolCall {
                    id: call.id.clone(),
                    kind: "function",
                    function: ApiRequestFunction {
                        name: call.name.replace('.', "_"),
                        arguments: call.arguments.clone(),
                    },
                })
                .collect(),
            tool_call_id: message.tool_call_id.clone(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct StreamChunk {
    #[serde(default)]
    choices: Vec<StreamChoice>,
    #[serde(default)]
    usage: Option<ApiUsage>,
}

#[derive(Debug, Deserialize)]
struct StreamChoice {
    #[serde(default)]
    delta: StreamDelta,
}

#[derive(Debug, Deserialize, Default)]
struct StreamDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CompletionResponse {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    choices: Vec<CompletionChoice>,
    #[serde(default)]
    usage: Option<ApiUsage>,
}

fn billed_cost_from_generation(value: &Value) -> Option<u64> {
    let data = value.get("data").unwrap_or(value);
    let usd = data.get("total_cost")?.as_f64()?;
    let nano = usd * 1_000_000_000.0;
    (nano.is_finite() && nano >= 0.0 && nano < u64::MAX as f64).then_some(nano.round() as u64)
}

#[derive(Debug, Deserialize)]
struct CompletionChoice {
    #[serde(default)]
    message: CompletionMessage,
}

#[derive(Debug, Deserialize, Default)]
struct CompletionMessage {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<ApiToolCall>,
}

#[derive(Debug, Deserialize)]
struct ApiToolCall {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<ApiFunctionCall>,
}

#[derive(Debug, Deserialize)]
struct ApiFunctionCall {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ApiUsage {
    #[serde(default)]
    prompt_tokens: u32,
    #[serde(default)]
    completion_tokens: u32,
    #[serde(default)]
    total_tokens: u32,
    #[serde(default)]
    prompt_cache_hit_tokens: Option<u32>,
    #[serde(default)]
    cache_read_input_tokens: Option<u32>,
    #[serde(default)]
    prompt_tokens_details: Option<ApiPromptTokenDetails>,
    #[serde(default)]
    completion_tokens_details: Option<ApiCompletionTokenDetails>,
    #[serde(default)]
    cache_creation_input_tokens: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
struct ApiPromptTokenDetails {
    #[serde(default)]
    cached_tokens: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
struct ApiCompletionTokenDetails {
    #[serde(default)]
    reasoning_tokens: Option<u32>,
}

impl ApiUsage {
    fn into_llm_usage(self) -> LlmUsage {
        let cache_read_input_tokens = self
            .prompt_cache_hit_tokens
            .or_else(|| {
                self.prompt_tokens_details
                    .and_then(|details| details.cached_tokens)
            })
            .or(self.cache_read_input_tokens);
        let mut usage = LlmUsage {
            prompt_tokens: self.prompt_tokens,
            completion_tokens: self.completion_tokens,
            total_tokens: self.total_tokens,
            cache_creation_input_tokens: self.cache_creation_input_tokens,
            cache_read_input_tokens,
            thinking_tokens: self
                .completion_tokens_details
                .and_then(|details| details.reasoning_tokens),
            billed_cost_nano_usd: None,
        };
        if usage.total_tokens == 0 {
            usage.total_tokens = usage.prompt_tokens.saturating_add(usage.completion_tokens);
        }
        usage
    }
}

impl CompletionResponse {
    fn into_chat_result(self) -> ChatResult {
        let usage = self
            .usage
            .map(ApiUsage::into_llm_usage)
            .filter(|u| !u.is_empty());
        let message = self
            .choices
            .into_iter()
            .next()
            .map(|choice| choice.message)
            .unwrap_or_default();
        let tool_calls = message
            .tool_calls
            .into_iter()
            .enumerate()
            .filter_map(|(index, call)| {
                let function = call.function?;
                let name = function.name?.trim().to_string();
                if name.is_empty() {
                    return None;
                }
                Some(NativeToolCall {
                    id: call
                        .id
                        .filter(|value| !value.trim().is_empty())
                        .unwrap_or_else(|| format!("call_{index}")),
                    name,
                    arguments: function.arguments.unwrap_or_else(|| "{}".into()),
                })
            })
            .collect();
        ChatResult {
            content: message.content.unwrap_or_default(),
            thinking: message.thinking.or(message.reasoning_content),
            tool_calls,
            usage,
        }
    }
}

fn take_sse_line(
    buffer: &str,
    start: usize,
) -> Option<(usize, Option<Result<ChatStreamItem, ProviderError>>)> {
    let end = start + buffer.get(start..)?.find('\n')?;
    let next = end + 1;
    let line = buffer.get(start..end)?.trim_end_matches('\r');
    Some((next, parse_sse_line(line)))
}

fn stream_generation_id(line: &str) -> Option<String> {
    let data = line.trim().strip_prefix("data:")?.trim();
    let value: Value = serde_json::from_str(data).ok()?;
    value.get("id")?.as_str().map(str::to_owned)
}

fn parse_sse_line(line: &str) -> Option<Result<ChatStreamItem, ProviderError>> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }

    let data = line.strip_prefix("data:")?.trim();
    if data == "[DONE]" {
        return None;
    }

    let chunk: StreamChunk = match serde_json::from_str(data) {
        Ok(chunk) => chunk,
        Err(error) => return Some(Err(ProviderError::Stream(error.to_string()))),
    };

    if let Some(usage) = chunk.usage {
        let usage = usage.into_llm_usage();
        if !usage.is_empty() {
            return Some(Ok(ChatStreamItem::Usage(usage)));
        }
    }

    if let Some(choice) = chunk.choices.first() {
        // Handle thinking chunks (Wave 3B: extended reasoning)
        if let Some(thinking) = choice
            .delta
            .thinking
            .clone()
            .or_else(|| choice.delta.reasoning_content.clone())
        {
            if !thinking.is_empty() {
                return Some(Ok(ChatStreamItem::Thinking(thinking)));
            }
        }

        // Handle content chunks
        if let Some(content) = choice.delta.content.clone() {
            if !content.is_empty() {
                return Some(Ok(ChatStreamItem::Delta(content)));
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_cost_is_optional_and_validated() {
        assert_eq!(
            billed_cost_from_generation(&serde_json::json!({"data":{"total_cost":0.0000033}})),
            Some(3300)
        );
        assert_eq!(
            billed_cost_from_generation(&serde_json::json!({"data":{"total_cost":-1}})),
            None
        );
        assert_eq!(
            billed_cost_from_generation(&serde_json::json!({"error":"unavailable"})),
            None
        );
        assert_eq!(
            stream_generation_id("data: {\"id\":\"gen-123\"}"),
            Some("gen-123".into())
        );
        assert_eq!(stream_generation_id("data: [DONE]"), None);
    }
    use crate::providers::ChatMessage;
    use crate::tools::{NativeToolCall, ToolSpec};
    use serde_json::json;

    #[test]
    fn creates_provider_with_config() {
        let provider = LiteRouterProvider::new(LiteRouterConfig {
            api_key: "lr_test".to_string(),
            base_url: "https://api.literouter.com/v1".to_string(),
            model: "deepseek:free".to_string(),
        })
        .expect("provider created");

        assert_eq!(provider.kind(), ProviderKind::LiteRouter);
        assert_eq!(provider.model_name(), "deepseek:free");
        assert_eq!(
            provider.chat_completions_url(),
            "https://api.literouter.com/v1/chat/completions"
        );
    }

    #[test]
    fn chat_completion_encodes_attached_images_as_data_urls() {
        let mut message = ChatMessage::text(crate::providers::ChatRole::User, "inspect this");
        message.images.push(crate::providers::ChatImage {
            mime_type: "image/png".into(),
            data_base64: "cG5n".into(),
        });
        let wire =
            serde_json::to_value(ApiMessage::from_chat_message(&message)).expect("serialize");
        assert_eq!(wire["content"][0]["text"], "inspect this");
        assert_eq!(
            wire["content"][1]["image_url"]["url"],
            "data:image/png;base64,cG5n"
        );
    }

    #[tokio::test]
    async fn rolling_limits_are_model_scoped_and_disabled_by_default() {
        let pacing = RequestPacingConfig::disabled();
        let mut limits = HashMap::new();
        limits.insert(
            "model-a".to_owned(),
            ModelRateLimitConfig {
                enabled: true,
                rpm: 1,
                rph: 0,
                rp4h: 0,
                rpd: 0,
                daily_token_quota: None,
                quota_reset_utc_midnight: false,
                ..ModelRateLimitConfig::default()
            },
        );
        let provider = LiteRouterProvider::with_pacing_and_model_limits(
            LiteRouterConfig {
                api_key: "key".into(),
                base_url: "https://api.literouter.com/v1".into(),
                model: "model-a".into(),
            },
            RetryPolicy::default(),
            pacing,
            limits,
        )
        .expect("provider created");
        {
            let mut gate = provider.request_gate.lock().await;
            let now = Instant::now();
            let now_ms = crate::providers::current_unix_ms();
            gate.model_requests
                .entry("model-a".into())
                .or_default()
                .push_back((now, now_ms));
            gate.model_requests
                .entry("model-b".into())
                .or_default()
                .push_back((now, now_ms));
        }
        provider.wait_for_request_slot("model-b").await;
        let gate = provider.request_gate.lock().await;
        assert_eq!(gate.model_requests["model-a"].len(), 1);
        assert!(!gate.model_requests.contains_key("model-b"));
        assert_eq!(provider.model_rate_limits["model-a"].rpm, 1);
    }

    #[tokio::test]
    async fn rolling_rp4h_cap_blocks_when_four_hour_limit_is_reached() {
        let mut limits = HashMap::new();
        limits.insert(
            "model-4h".to_owned(),
            ModelRateLimitConfig {
                enabled: true,
                rpm: 0,
                rph: 0,
                rp4h: 1,
                rpd: 0,
                daily_token_quota: None,
                quota_reset_utc_midnight: false,
                ..ModelRateLimitConfig::default()
            },
        );
        assert!(limits["model-4h"].has_request_caps());
        assert_eq!(
            limits["model-4h"].request_windows()[2],
            (1, Duration::from_secs(4 * 3_600))
        );

        let provider = LiteRouterProvider::with_pacing_and_model_limits(
            LiteRouterConfig {
                api_key: "key".into(),
                base_url: "https://api.literouter.com/v1".into(),
                model: "model-4h".into(),
            },
            RetryPolicy::default(),
            RequestPacingConfig::disabled(),
            limits,
        )
        .expect("provider created");

        provider.wait_for_request_slot("model-4h").await;
        let blocked = tokio::time::timeout(
            Duration::from_millis(40),
            provider.wait_for_request_slot("model-4h"),
        )
        .await;
        assert!(
            blocked.is_err(),
            "second request inside 4h window must wait until rp4h cap expires"
        );
    }

    #[test]
    fn scheduled_reset_clears_all_limits_before_boundary() {
        let mut limits = ModelRateLimitConfig::default();
        limits.enabled = true;
        limits.rpm = 1;
        limits.rph = 1;
        limits.rp4h = 1;
        limits.rpd = 1;
        limits.reset_schedule_enabled = true;
        limits.reset_time_minutes = 3 * 60; // 03:00 in provider timezone
        limits.reset_utc_offset_hours = 2; // UTC +2 -> 01:00 UTC

        let schedule = limits.reset_schedule();
        // 2026-11-24 00:30:00 UTC (before 01:00 UTC) and 01:15:00 UTC (after 01:00 UTC).
        let boundary_ms = 1_795_482_000_000i64; // 01:00:00 UTC boundary check via window_start_ms
        let after_reset_ms = schedule.window_start_ms(boundary_ms) + 60_000;
        let before_reset_ms = schedule.window_start_ms(boundary_ms) - 60_000;

        let now_inst = Instant::now();
        let mut timestamps = VecDeque::from([(now_inst, before_reset_ms)]);
        let delay = super::super::compute_request_limit_delay(
            &mut timestamps,
            &limits,
            schedule,
            now_inst,
            after_reset_ms,
        );
        assert!(
            delay.is_none(),
            "request recorded before scheduled reset must be cleared"
        );
        assert!(timestamps.is_empty());
    }

    #[test]
    fn rejects_empty_api_key() {
        let error = LiteRouterProvider::new(LiteRouterConfig {
            api_key: String::new(),
            base_url: "https://api.literouter.com/v1".to_string(),
            model: "deepseek:free".to_string(),
        })
        .expect_err("empty key rejected");

        assert!(error.to_string().contains("API key"));
    }

    #[test]
    fn extracts_only_known_cloudflare_codes_from_the_trusted_profile() {
        let base_url = ProviderProfileId::cloudflare_base_url("0123456789abcdef0123456789abcdef")
            .expect("valid account id");
        let body = r#"{"success":false,"errors":[{"code":5035,"message":"private provider detail"}],"messages":[]}"#;

        assert_eq!(cloudflare_typed_error_code(&base_url, body), Some(5035));
        assert_eq!(
            cloudflare_typed_error_code(
                &base_url,
                r#"{"success":false,"errors":[{"code":3036,"message":"daily free allocation exhausted"}]}"#
            ),
            Some(3036)
        );
        assert_eq!(
            cloudflare_typed_error_code("https://api.cloudflare.com.evil/ai/v1", body),
            None
        );
        assert_eq!(
            cloudflare_typed_error_code(
                &base_url,
                r#"{"success":false,"errors":[{"code":9999,"message":"ignore"}]}"#
            ),
            None
        );
        assert_eq!(
            cloudflare_typed_error_code(
                &base_url,
                r#"{"success":false,"errors":[{"code":5035},{"code":3036}]}"#
            ),
            None
        );
        assert_eq!(
            cloudflare_typed_error_code(&base_url, r#"{"success":true,"errors":[{"code":5035}]}"#),
            None
        );
    }

    #[test]
    fn serializes_assistant_tool_call_and_tool_observation_messages() {
        let call = NativeToolCall {
            id: "call-1".into(),
            name: "read".into(),
            arguments: r#"{"path":"src/lib.rs"}"#.into(),
        };
        let assistant = ChatMessage::assistant_tool_calls("", vec![call.clone()]);
        let observation = ChatMessage::tool_observation("call-1", r#"{"ok":true}"#);

        let assistant_payload = ApiMessage::from_chat_message(&assistant);
        let observation_payload = ApiMessage::from_chat_message(&observation);

        assert_eq!(assistant_payload.role, "assistant");
        assert_eq!(assistant_payload.tool_calls[0].id, "call-1");
        assert_eq!(assistant_payload.tool_calls[0].function.name, "read");
        assert_eq!(
            assistant_payload.tool_calls[0].function.arguments,
            call.arguments
        );
        assert_eq!(observation_payload.role, "tool");
        assert_eq!(observation_payload.tool_call_id.as_deref(), Some("call-1"));
        assert_eq!(observation_payload.content, r#"{"ok":true}"#);
    }

    #[test]
    fn reasoning_content_round_trips_from_response_to_follow_up_request() {
        let parsed: CompletionResponse = serde_json::from_value(json!({
            "choices": [{
                "message": {
                    "content": "",
                    "reasoning_content": "checking README first",
                    "tool_calls": [{
                        "id": "call-ds-1",
                        "function": {
                            "name": "read",
                            "arguments": "{\"path\":\"README.md\"}"
                        }
                    }]
                }
            }]
        }))
        .expect("completion response parses");
        let chat_result = parsed.into_chat_result();
        assert_eq!(
            chat_result.thinking.as_deref(),
            Some("checking README first")
        );

        let follow_up =
            ChatMessage::assistant_tool_calls(chat_result.content, chat_result.tool_calls)
                .with_reasoning_content(chat_result.thinking);
        let wire = serde_json::to_value(ApiMessage::from_chat_message(&follow_up))
            .expect("api message serializes");
        assert_eq!(wire["reasoning_content"], "checking README first");
    }

    #[test]
    fn wire_tools_keep_the_core_tool_id_and_strip_provider_unsafe_metadata() {
        let mut spec = ToolSpec::function(
            "read",
            "Read a file",
            json!({"type": "object", "properties": {}, "additionalProperties": false}),
        );
        spec.function.manifest_hash = Some("sha256:test".into());

        let wire = wire_tools(&[spec]);

        // The wire name equals the Core id: no separator rewriting, so a
        // provider-returned call needs no reverse mapping.
        assert_eq!(wire[0].function.name, "read");
        assert!(wire[0].function.manifest_hash.is_none());
        assert!(wire[0]
            .function
            .parameters
            .get("additionalProperties")
            .is_none());
    }

    #[test]
    fn completion_request_serializes_a_bounded_output_token_limit() {
        let request = ChatCompletionRequest {
            prompt_cache_key: None,
            model: "author/model".into(),
            messages: Vec::new(),
            stream: false,
            stream_options: None,
            tools: None,
            tool_choice: None,
            thinking: None,
            reasoning_effort: Some("none"),
            max_tokens: Some(8),
        };
        let value = serde_json::to_value(request).expect("request serialization");
        assert_eq!(value["max_tokens"], 8);
        assert_eq!(value["reasoning_effort"], "none");
        assert_eq!(value["stream"], false);
        assert!(value.get("prompt_cache_key").is_none());
    }

    #[test]
    fn cache_routing_follows_the_system_prefix_across_hive_turns() {
        use crate::providers::ChatRole;
        let mut messages = vec![
            ChatMessage::text(ChatRole::System, "policy"),
            ChatMessage::text(ChatRole::User, "first"),
        ];
        let key = prompt_cache_key("openai/gpt-6-luna@0512", &messages).expect("GPT key");
        messages[1].content = "next".into();
        messages.insert(1, ChatMessage::text(ChatRole::System, "transient reminder"));
        assert_eq!(
            prompt_cache_key("openai/gpt-6-luna@0512", &messages),
            Some(key.clone())
        );
        assert_eq!(prompt_cache_key("deepseek-flash", &messages), None);
        messages[0].content = "other policy".into();
        assert_ne!(
            prompt_cache_key("openai/gpt-6-luna@0512", &messages),
            Some(key)
        );
    }

    #[test]
    fn distinguishes_unreported_cache_from_explicit_zero() {
        for (json, expected) in [
            (r#"{}"#, None),
            (r#"{"cache_read_input_tokens":0}"#, Some(0)),
            (
                r#"{"prompt_tokens":20,"cache_read_input_tokens":12}"#,
                Some(12),
            ),
        ] {
            let usage: ApiUsage = serde_json::from_str(json).expect("usage");
            assert_eq!(usage.into_llm_usage().cache_read_input_tokens, expected);
        }
    }

    #[test]
    fn parses_sse_delta() {
        let result = parse_sse_line(r#"data: {"choices":[{"delta":{"content":"Hi"}}]}"#)
            .expect("parsed")
            .expect("ok");

        assert_eq!(result, ChatStreamItem::Delta("Hi".into()));
    }

    #[test]
    fn parses_sse_usage_chunk() {
        let result = parse_sse_line(
            r#"data: {"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":34,"total_tokens":46}}"#,
        )
        .expect("parsed")
        .expect("ok");

        assert_eq!(
            result,
            ChatStreamItem::Usage(LlmUsage {
                prompt_tokens: 12,
                completion_tokens: 34,
                total_tokens: 46,
                ..Default::default()
            })
        );
    }

    #[test]
    fn parses_completion_reasoning_and_cache_creation_usage() {
        let usage: ApiUsage = serde_json::from_str(r#"{"prompt_tokens":100,"completion_tokens":20,"cache_creation_input_tokens":30,"completion_tokens_details":{"reasoning_tokens":7}}"#).expect("usage");
        let usage = usage.into_llm_usage();
        assert_eq!(usage.total_tokens, 120);
        assert_eq!(usage.cache_creation_input_tokens, Some(30));
        assert_eq!(usage.thinking_tokens, Some(7));
    }

    #[test]
    fn parses_deepseek_prompt_cache_hit_usage() {
        let result = parse_sse_line(
            r#"data: {"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":20,"total_tokens":120,"prompt_tokens_details":{"cached_tokens":65},"prompt_cache_hit_tokens":65,"prompt_cache_miss_tokens":35}}"#,
        )
        .expect("parsed")
        .expect("ok");

        assert_eq!(
            result,
            ChatStreamItem::Usage(LlmUsage {
                prompt_tokens: 100,
                completion_tokens: 20,
                total_tokens: 120,
                cache_read_input_tokens: Some(65),
                ..Default::default()
            })
        );
    }

    #[test]
    fn parses_cached_tokens_fallback_when_top_level_cache_field_is_missing() {
        let response: CompletionResponse = serde_json::from_str(
            r#"{"choices":[],"usage":{"prompt_tokens":40,"completion_tokens":2,"total_tokens":42,"prompt_tokens_details":{"cached_tokens":12}}}"#,
        )
        .expect("usage parses");
        assert_eq!(
            response
                .into_chat_result()
                .usage
                .map(|usage| usage.cache_read_input_tokens),
            Some(Some(12))
        );
    }

    #[test]
    fn ignores_done_marker() {
        assert!(parse_sse_line("data: [DONE]").is_none());
    }

    #[test]
    fn completion_response_extracts_tool_calls_and_usage() {
        let payload = CompletionResponse {
            id: None,
            choices: vec![CompletionChoice {
                message: CompletionMessage {
                    content: Some(String::new()),
                    thinking: None,
                    reasoning_content: None,
                    tool_calls: vec![ApiToolCall {
                        id: Some("call_1".into()),
                        function: Some(ApiFunctionCall {
                            name: Some("read".into()),
                            arguments: Some(r#"{"path":"README.md"}"#.into()),
                        }),
                    }],
                },
            }],
            usage: Some(ApiUsage {
                prompt_tokens: 100,
                completion_tokens: 20,
                total_tokens: 120,
                prompt_cache_hit_tokens: None,
                cache_read_input_tokens: None,
                prompt_tokens_details: None,
                completion_tokens_details: None,
                cache_creation_input_tokens: None,
            }),
        };
        let result = payload.into_chat_result();
        assert!(result.content.is_empty());
        assert_eq!(result.tool_calls.len(), 1);
        assert_eq!(result.tool_calls[0].name, "read");
        assert!(result.tool_calls[0].arguments.contains("README.md"));
        assert_eq!(
            result.usage,
            Some(LlmUsage {
                prompt_tokens: 100,
                completion_tokens: 20,
                total_tokens: 120,
                ..Default::default()
            })
        );
    }

    #[test]
    fn tool_spec_serializes_openai_shape() {
        let spec = ToolSpec::function(
            "read",
            "Read a file",
            json!({"type":"object","properties":{"path":{"type":"string"}}}),
        );
        let value = serde_json::to_value(&spec).expect("serialize");
        assert_eq!(value["type"], "function");
        assert_eq!(value["function"]["name"], "read");
    }

    #[test]
    fn strips_additional_properties_only_for_gemini_tools() {
        let mut schema = json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "nested": {
                    "type": "object",
                    "additionalProperties": false
                }
            }
        });
        strip_gemini_unsupported_schema_fields(&mut schema);
        assert!(schema.get("additionalProperties").is_none());
        assert!(schema["properties"]["nested"]
            .get("additionalProperties")
            .is_none());
    }

    #[test]
    fn paces_free_and_paid_models_when_pacing_is_enabled() {
        let pacing = RequestPacingConfig {
            enabled: true,
            interval_ms: 8_000,
            free_interval_ms: 18_948,
        };
        assert_eq!(
            pacing.interval_for_model("some-model:free"),
            Some(Duration::from_millis(18_948))
        );
        assert_eq!(
            pacing.interval_for_model("gemini-3.1-flash-lite-thinking"),
            Some(Duration::from_millis(8_000))
        );
        assert_eq!(
            RequestPacingConfig::for_provider(ProviderKind::LiteRouter)
                .interval_for_model("some-model:free"),
            None
        );
    }

    #[tokio::test]
    async fn unsupported_cache_hint_is_retried_once_and_remembered() {
        use crate::providers::ChatRole;
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(|req: &wiremock::Request| {
                let body = req.body_json::<Value>().expect("request");
                if body.get("prompt_cache_key").is_some() {
                    ResponseTemplate::new(400)
                        .set_body_json(json!({"error":{"message":"unsupported prompt_cache_key"}}))
                } else {
                    ResponseTemplate::new(200)
                        .set_body_json(json!({"choices":[{"message":{"content":"ok"}}]}))
                }
            })
            .expect(3)
            .mount(&server)
            .await;
        let provider = LiteRouterProvider::with_pacing(
            LiteRouterConfig {
                api_key: "lr_test".into(),
                base_url: server.uri(),
                model: "gpt-4o".into(),
            },
            RetryPolicy::default(),
            RequestPacingConfig::disabled(),
        )
        .expect("provider");
        for _ in 0..2 {
            let messages = [
                ChatMessage::text(ChatRole::System, "policy"),
                ChatMessage::text(ChatRole::User, "hello"),
            ];
            let result = provider
                .chat_with_tools(Some("gpt-4o"), &messages, &[])
                .await
                .expect("fallback");
            assert_eq!(result.content, "ok");
        }
    }

    #[tokio::test]
    async fn pinned_core_cooldown_is_returned_before_adapter_resend() {
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(429)
                    .insert_header("Retry-After", "4")
                    .set_body_json(json!({"error":{"message":"RPM limit exceeded"}})),
            )
            .expect(1)
            .mount(&server)
            .await;
        let model = "pinned-core-cooldown-fixture";
        let provider = LiteRouterProvider::with_pacing(
            LiteRouterConfig {
                api_key: "lr_test_core_cooldown".into(),
                base_url: server.uri(),
                model: model.into(),
            },
            RetryPolicy::default(),
            RequestPacingConfig::disabled(),
        )
        .expect("provider");
        let before_request_ms = super::super::current_unix_ms();
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            provider.chat_with_tools_with_options(
                Some(model),
                &[],
                &[],
                ChatRequestOptions {
                    defer_known_request_cooldown: true,
                    ..Default::default()
                },
            ),
        )
        .await;
        let cooldown = crate::rate_limit_signal::request_cooldown_until(model);
        let exact_wait = result
            .as_ref()
            .ok()
            .and_then(|response| response.as_ref().err())
            .and_then(ProviderError::deferred_request_cooldown_wait);
        // The global registry is shared by other provider tests.
        clear_rate_limit(model);
        let error = result
            .expect("must not sleep inside the adapter")
            .expect_err("rate limit");
        assert_eq!(error.failure_code(), "provider_rate_limited");
        let diagnostics = error.diagnostics().expect("bounded diagnostics");
        assert_eq!(
            diagnostics.code.as_deref(),
            Some("request_rate_limit_deferred")
        );
        assert_eq!(diagnostics.provider_attempts, 1);
        assert!(cooldown.is_some_and(|deadline| deadline >= before_request_ms + 4_000));
        assert!(exact_wait.is_some_and(|wait| !wait.is_zero()));
        assert!(error.deferred_request_cooldown_wait().is_none());
    }

    #[tokio::test]
    async fn zero_retry_and_strict_requests_do_not_transfer_cooldown_replay() {
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

        for (model, strict) in [
            ("zero-retry-cooldown-fixture", false),
            ("strict-cooldown-fixture", true),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(
                    ResponseTemplate::new(429)
                        .insert_header("Retry-After", "1")
                        .set_body_json(json!({"error":{"message":"RPM limit exceeded"}})),
                )
                .expect(1)
                .mount(&server)
                .await;
            let provider = LiteRouterProvider::with_pacing(
                LiteRouterConfig {
                    api_key: "lr_test_zero_cooldown".into(),
                    base_url: server.uri(),
                    model: model.into(),
                },
                RetryPolicy::default(),
                RequestPacingConfig::disabled(),
            )
            .expect("provider");
            let result = provider
                .chat_with_tools_with_options(
                    Some(model),
                    &[],
                    &[],
                    ChatRequestOptions {
                        max_retries: Some(0),
                        max_output_tokens: strict.then_some(32),
                        max_output_bytes: strict.then_some(128),
                        strict_single_attempt: strict,
                        defer_known_request_cooldown: true,
                        ..Default::default()
                    },
                )
                .await;
            clear_rate_limit(model);
            let error = result.expect_err("rate limit with no adapter retries");
            assert_eq!(error.failure_code(), "provider_rate_limited");
            let diagnostics = error.diagnostics().expect("bounded diagnostics");
            assert_eq!(diagnostics.code.as_deref(), Some("request_rate_limit"));
            assert_eq!(diagnostics.provider_attempts, 1);
            assert!(error.deferred_request_cooldown_wait().is_none());
        }
    }

    #[tokio::test]
    async fn strict_budget_never_resends_rejected_cache_hint() {
        use crate::providers::ChatRole;
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(|req: &wiremock::Request| {
                let body = req.body_json::<Value>().expect("request");
                assert!(body.get("prompt_cache_key").is_some());
                assert_eq!(body["max_tokens"], 32);
                ResponseTemplate::new(400)
                    .set_body_json(json!({"error":{"message":"unsupported prompt_cache_key"}}))
            })
            .expect(1)
            .mount(&server)
            .await;
        let provider = LiteRouterProvider::with_pacing(
            LiteRouterConfig {
                api_key: "lr_test_strict".into(),
                base_url: server.uri(),
                model: "gpt-4o".into(),
            },
            RetryPolicy::default(),
            RequestPacingConfig::disabled(),
        )
        .expect("provider");
        let result = provider
            .chat_with_tools_with_options(
                Some("gpt-4o"),
                &[
                    ChatMessage::text(ChatRole::System, "policy"),
                    ChatMessage::text(ChatRole::User, "hello"),
                ],
                &[],
                ChatRequestOptions {
                    max_output_tokens: Some(32),
                    max_output_bytes: Some(128),
                    max_retries: Some(0),
                    strict_single_attempt: true,
                    ..Default::default()
                },
            )
            .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn strict_budget_does_not_follow_redirect() {
        use wiremock::{
            matchers::{method, path},
            Mock, MockServer, ResponseTemplate,
        };
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(
                ResponseTemplate::new(307)
                    .insert_header("Location", format!("{}/redirect", server.uri())),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(path("/redirect"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;
        let provider = LiteRouterProvider::with_pacing(
            LiteRouterConfig {
                api_key: "lr_test_strict_redirect".into(),
                base_url: server.uri(),
                model: "fixture-model".into(),
            },
            RetryPolicy::default(),
            RequestPacingConfig::disabled(),
        )
        .expect("provider");
        let result = provider
            .chat_with_tools_with_options(
                Some("fixture-model"),
                &[],
                &[],
                ChatRequestOptions {
                    max_output_tokens: Some(32),
                    max_output_bytes: Some(128),
                    max_retries: Some(0),
                    strict_single_attempt: true,
                    ..Default::default()
                },
            )
            .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn hive_free_compatibility_retry_waits_after_error_response() {
        use crate::providers::ChatRole;
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let arrivals = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = Arc::clone(&arrivals);
        let response_delay = Duration::from_millis(30);
        let gap = Duration::from_millis(50);
        Mock::given(method("POST"))
            .respond_with(move |req: &wiremock::Request| {
                recorded.lock().expect("arrivals").push(Instant::now());
                let body = req.body_json::<Value>().expect("request");
                if body.get("prompt_cache_key").is_some() {
                    ResponseTemplate::new(400)
                        .set_body_json(json!({"error":{"message":"unsupported prompt_cache_key"}}))
                        .set_delay(response_delay)
                } else {
                    ResponseTemplate::new(200)
                        .set_body_json(json!({"choices":[{"message":{"content":"ok"}}]}))
                }
            })
            .expect(2)
            .mount(&server)
            .await;
        let provider = LiteRouterProvider::with_pacing(
            LiteRouterConfig {
                api_key: "lr_test".into(),
                base_url: server.uri(),
                model: "gpt-4o-hive-test:free".into(),
            },
            RetryPolicy::none(),
            RequestPacingConfig::disabled(),
        )
        .expect("provider")
        .with_hive_free_retry_gap(gap);
        assert!(provider.hive_retry_deadline("gpt-4o").is_none());
        let messages = [
            ChatMessage::text(ChatRole::System, "policy"),
            ChatMessage::text(ChatRole::User, "hello"),
        ];
        let result = provider
            .chat_with_tools(None, &messages, &[])
            .await
            .expect("compatibility retry");
        assert_eq!(result.content, "ok");
        let arrivals = arrivals.lock().expect("arrivals");
        assert_eq!(arrivals.len(), 2);
        assert!(arrivals[1] - arrivals[0] >= response_delay + gap);
    }

    #[tokio::test]
    async fn literouter_does_not_switch_model_after_429() {
        use crate::providers::ChatRole;
        use wiremock::matchers::{body_partial_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let ranked = get_ranked_models();
        for model in &ranked {
            clear_rate_limit(model);
        }
        let first = ranked.first().expect("ranked model").clone();
        let second = ranked.get(1).expect("second ranked model").clone();

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .and(body_partial_json(json!({ "model": first })))
            .respond_with(
                ResponseTemplate::new(429)
                    .set_body_json(json!({"error": {"message": "rate limit exceeded"}})),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .and(body_partial_json(json!({ "model": second })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "choices": [{ "message": { "content": "must-not-switch" } }]
            })))
            .expect(0)
            .mount(&server)
            .await;

        let provider = LiteRouterProvider::with_pacing(
            LiteRouterConfig {
                api_key: "lr_test".into(),
                base_url: server.uri(),
                model: String::new(),
            },
            RetryPolicy::none(),
            RequestPacingConfig::disabled(),
        )
        .expect("provider created");

        let error = provider
            .chat_with_tools(None, &[ChatMessage::text(ChatRole::User, "hello")], &[])
            .await
            .expect_err("rate limit is returned on the same model");
        assert_eq!(error.failure_code(), "provider_rate_limited");
        assert_eq!(error.http_status(), Some(429));
        clear_rate_limit(&first);
        assert!(crate::rate_limit_signal::request_cooldown_until(&first).is_none());
    }

    #[test]
    fn adaptive_concurrency_delay_grows_and_stays_bounded() {
        let provider = LiteRouterProvider::with_pacing(
            LiteRouterConfig {
                api_key: "lr_test".into(),
                base_url: "https://api.literouter.com/v1".into(),
                model: "paid-model".into(),
            },
            RetryPolicy {
                max_retries: 4,
                base_delay: Duration::from_millis(250),
                max_delay: Duration::from_secs(5),
            },
            RequestPacingConfig::disabled(),
        )
        .expect("provider");
        let first = provider.adaptive_limit_delay(0);
        let second = provider.adaptive_limit_delay(1);
        let bounded = provider.adaptive_limit_delay(16);
        assert_eq!(first, Duration::from_millis(500));
        assert_eq!(second, Duration::from_millis(1000));
        assert!(bounded <= Duration::from_secs(5));
        assert!(second > first);
        let no_retry = LiteRouterProvider::with_pacing(
            LiteRouterConfig {
                api_key: "lr_test".into(),
                base_url: "https://api.literouter.com/v1".into(),
                model: "paid-model".into(),
            },
            RetryPolicy::none(),
            RequestPacingConfig::disabled(),
        )
        .expect("provider");
        assert!(no_retry.adaptive_limit_delay(0) >= Duration::from_millis(1));
    }
}
