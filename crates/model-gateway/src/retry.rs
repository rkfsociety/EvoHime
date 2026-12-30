//! LLM HTTP retry / backoff (Stage 7.16).
//!
//! Retries the initial chat-completions request only (before SSE tokens).
//! Honors `Retry-After` (delta-seconds) when present.
//!
//! Env:
//! - `EVOHIME_LLM_MAX_RETRIES` (default 3) — retries after the first attempt
//! - `EVOHIME_LLM_RETRY_BASE_MS` (default 250)
//! - `EVOHIME_LLM_RETRY_MAX_MS` (default 5000)

use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};
use reqwest::StatusCode;
use serde_json::Value;
use std::time::Duration;

pub(crate) const MAX_RATE_LIMIT_BODY_BYTES: usize = 16 * 1024;

/// Retry bounds applied to initial provider requests before streaming begins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Number of retries after the first failed attempt.
    pub max_retries: u32,
    /// Initial exponential backoff delay.
    pub base_delay: Duration,
    /// Maximum delay between attempts.
    pub max_delay: Duration,
}

/// Classification for provider responses indicating rate limiting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateLimitClass {
    /// A temporary rate limit for which retry may succeed.
    Transient,
    /// Provider rejected the request because too many requests were in flight.
    Concurrency,
    /// Provider quota or billing limit is exhausted.
    Exhausted,
    /// Response does not establish whether the limit is temporary or exhausted.
    Unknown,
}

/// Markers that identify an exhausted quota or billing limit.
///
/// `"limit exceeded"` is intentionally absent: providers also describe a
/// temporary pacing limit as "rate limit exceeded", and treating that phrase
/// as an exhausted quota disables the retry that would recover from it.
const QUOTA_MARKERS: &[&str] = &[
    "quota",
    "daily limit",
    "monthly limit",
    "hourly limit",
    "billing",
    "insufficient credit",
    "out of credit",
    "credit balance",
    "credit limit",
    "exhausted",
];

/// Markers that identify a concurrency / in-flight request limit.
///
/// LiteRouter answers an over-eager client with HTTP `403` and
/// `"Too many concurrent requests"` instead of `429`. The status alone looks
/// like an authorization rejection, so the provider body must decide.
const CONCURRENCY_MARKERS: &[&str] = &[
    "too many concurrent",
    "too many simultaneous",
    "too many parallel",
    "concurrent request",
    "concurrent limit",
    "concurrency limit",
    "max concurrency",
    "maximum concurrency",
    "simultaneous request",
    "parallel request limit",
    "in-flight request",
    "inflight request",
];

/// Markers that identify a temporary pacing or request-frequency limit.
const TRANSIENT_MARKERS: &[&str] = &[
    "retry",
    "temporar",
    "second",
    "minute",
    "cooldown",
    "wait",
    "slow down",
];

/// Markers that identify a request-frequency limit in a provider response.
const RATE_LIMIT_BODY_MARKERS: &[&str] = &[
    "rate limit",
    "rate_limit",
    "too many requests",
    "request rate",
    "requests per",
    "request(s) every",
    "between messages",
    "retry in",
    "retry after",
    "slow down",
    "cooldown",
    "temporarily limited",
];

/// Upper bound applied to a provider-supplied pacing hint.
const MAX_RATE_LIMIT_DELAY_SECS: u64 = 86_400;

fn contains_any(lower: &str, markers: &[&str]) -> bool {
    markers.iter().any(|marker| lower.contains(marker))
}

// Explicit request-frequency windows are not billing quotas. Keep bare "daily
// limit" or "quota" conservative, and never override explicit billing/token
// markers even when a response also mentions a request-frequency window.
const PERMANENT_QUOTA_MARKERS: &[&str] = &[
    "billing",
    "insufficient credit",
    "out of credit",
    "credit balance",
    "credit limit",
    "insufficient_quota",
    "payment required",
    "spending limit",
    "monthly limit",
    "monthly quota",
    "token quota",
    "tokens quota",
    "token budget",
    "token balance",
];

fn definitive_quota(lower: &str) -> bool {
    contains_any(lower, PERMANENT_QUOTA_MARKERS)
}

// Token-rate restrictions are deliberately outside plan 208. Their failure
// prevents inference of a request-frequency window from accompanying metadata,
// but preserves the previous token/unknown classification and recovery path.
fn token_rate_failure(lower: &str) -> bool {
    lower.split([';', ',', '\n']).any(|clause| {
        let words: Vec<&str> = clause
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|word| !word.is_empty())
            .collect();
        words.iter().enumerate().any(|(index, word)| {
            let marker_len = if matches!(*word, "tpm" | "tpd") {
                1
            } else if *word == "tokens"
                && words.get(index + 1) == Some(&"per")
                && words
                    .get(index + 2)
                    .is_some_and(|word| matches!(*word, "minute" | "day"))
            {
                3
            } else if matches!(*word, "token" | "tokens") && words.get(index + 1) == Some(&"limit")
            {
                2
            } else {
                return false;
            };
            let rest = &words[index + marker_len..];
            let failure =
                |word: &str| matches!(word, "exceeded" | "reached" | "exhausted" | "depleted");
            rest.first().is_some_and(|word| failure(word))
                || (rest
                    .first()
                    .is_some_and(|word| matches!(*word, "limit" | "quota" | "budget" | "rate"))
                    && rest.iter().take(3).any(|word| failure(word)))
        })
    })
}

/// True only for definite out-of-scope billing/token or longer quota errors.
/// Unlike ambiguous quota text, these errors must not retry on a reset hint.
pub(crate) fn is_definitive_quota_response_body(body: &str) -> bool {
    definitive_quota(&body.to_ascii_lowercase())
}

fn request_window_seconds(lower: &str) -> Option<u64> {
    if !contains_any(
        lower,
        &[
            "limit",
            "quota",
            "exceeded",
            "reached",
            "exhausted",
            "too many",
            "cooldown",
        ],
    ) {
        return None;
    }
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    if definitive_quota(lower)
        || token_rate_failure(lower)
        || contains_any(
            lower,
            &[
                "invalid api key",
                "invalid_api_key",
                "authentication failed",
                "unauthorized",
            ],
        )
    {
        return None;
    }
    for (seconds, abbreviation, phrases) in [
        (
            86_400,
            "rpd",
            &[
                "requests per day",
                "requests/day",
                "requests_per_day",
                "daily request limit",
                "daily requests limit",
                "request limit per day",
                "daily request quota",
            ][..],
        ),
        (
            14_400,
            "rp4h",
            &[
                "requests per 4 hours",
                "requests per four hours",
                "requests/4h",
                "requests_per_4_hours",
                "4-hour request limit",
                "four-hour request limit",
            ][..],
        ),
        (
            3_600,
            "rph",
            &[
                "requests per hour",
                "requests/hour",
                "requests_per_hour",
                "hourly request limit",
                "hourly requests limit",
                "request limit per hour",
                "hourly request quota",
            ][..],
        ),
        (
            60,
            "rpm",
            &[
                "requests per minute",
                "requests/minute",
                "requests_per_minute",
                "minute request limit",
                "request limit per minute",
            ][..],
        ),
    ] {
        if words.contains(&abbreviation) || contains_any(lower, phrases) {
            return Some(seconds);
        }
    }
    None
}

/// An explicit request-frequency window, not a token or billing quota.
/// Used as a conservative cooldown only when the provider gives no recovery hint.
pub(crate) fn request_rate_window(body: &str) -> Option<Duration> {
    request_window_seconds(&body.to_ascii_lowercase()).map(Duration::from_secs)
}

/// Parse a recovery hint for an explicit request window, not a learned
/// inter-request interval. A missing hint uses the conservative window fallback.
pub(crate) fn request_window_recovery(body: &str) -> Option<Duration> {
    request_rate_window(body)?;
    let lower = body.to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
        .filter(|token| !token.is_empty())
        .collect();
    let mut recovery = None;
    for (index, token) in tokens.iter().enumerate() {
        let marker = index >= 2
            && matches!(
                tokens[index - 2],
                "retry" | "reset" | "resets" | "recover" | "available"
            )
            && matches!(tokens[index - 1], "in" | "after");
        if !marker {
            continue;
        }
        let token = token.trim_end_matches('.');
        let digits = token.bytes().take_while(u8::is_ascii_digit).count();
        let Ok(value) = token[..digits].parse::<u64>() else {
            continue;
        };
        let unit = if digits == token.len() {
            tokens.get(index + 1).copied().unwrap_or_default()
        } else {
            &token[digits..]
        };
        let multiplier = match unit {
            "s" | "sec" | "secs" | "second" | "seconds" => 1,
            "m" | "min" | "mins" | "minute" | "minutes" => 60,
            "h" | "hr" | "hrs" | "hour" | "hours" => 3_600,
            "d" | "day" | "days" => 86_400,
            _ => continue,
        };
        let delay = Duration::from_secs(
            value
                .saturating_mul(multiplier)
                .min(MAX_RATE_LIMIT_DELAY_SECS),
        );
        if !delay.is_zero() {
            recovery = Some(recovery.map_or(delay, |current: Duration| current.max(delay)));
        }
    }
    recovery
}

/// Reports whether a response body explicitly describes a concurrency limit.
pub fn is_concurrency_limit_response_body(body: &str) -> bool {
    contains_any(&body.to_ascii_lowercase(), CONCURRENCY_MARKERS)
}

/// Reports whether a response body explicitly describes a request-rate limit.
pub fn is_rate_limit_response_body(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    contains_any(&lower, RATE_LIMIT_BODY_MARKERS)
        || contains_any(&lower, CONCURRENCY_MARKERS)
        || request_window_seconds(&lower).is_some()
}

pub(crate) fn is_quota_response_body(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    definitive_quota(&lower)
        || (request_window_seconds(&lower).is_none() && contains_any(&lower, QUOTA_MARKERS))
}

/// Classifies a provider status/body as a known rate limit, when applicable.
pub fn classify_rate_limit(status: StatusCode, body: &str) -> Option<RateLimitClass> {
    let lower = body.to_ascii_lowercase();
    let concurrency = contains_any(&lower, CONCURRENCY_MARKERS);
    let request_window = request_window_seconds(&lower).is_some();
    let rate_body = contains_any(&lower, RATE_LIMIT_BODY_MARKERS) || concurrency || request_window;
    let quota_body = is_quota_response_body(&lower);
    let rate_limited = status == StatusCode::TOO_MANY_REQUESTS
        || (status == StatusCode::FORBIDDEN && (rate_body || quota_body));
    if !rate_limited {
        return None;
    }
    if quota_body {
        Some(RateLimitClass::Exhausted)
    } else if concurrency {
        Some(RateLimitClass::Concurrency)
    } else if request_window || contains_any(&lower, TRANSIENT_MARKERS) {
        Some(RateLimitClass::Transient)
    } else {
        Some(RateLimitClass::Unknown)
    }
}

/// A narrow subset of rate-limit classification eligible for Core-owned
/// cooldown scheduling. Generic retry words and token/billing/auth failures
/// are not evidence of a request-frequency or concurrency window.
pub(crate) fn known_request_cooldown(status: StatusCode, body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    if definitive_quota(&lower)
        || token_rate_failure(&lower)
        // Mixed token-window metadata is not evidence for this new deferral.
        // Leave the previous classifier/recovery path in charge of it.
        || lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| matches!(word, "tpm" | "tpd"))
        || contains_any(
            &lower,
            &[
                "token limit",
                "tokens limit",
                "tokens per minute",
                "tokens per day",
                "invalid api key",
                "invalid_api_key",
                "invalid credential",
                "invalid token",
                "invalid_token",
                "expired token",
                "token expired",
                "authentication",
                "unauthorized",
                "not authorized",
                "authorization failed",
                "permission denied",
                "access denied",
            ],
        )
    {
        return false;
    }
    match classify_rate_limit(status, body) {
        Some(RateLimitClass::Concurrency) => true,
        Some(RateLimitClass::Transient) => {
            request_window_seconds(&lower).is_some()
                || (lower.contains("between messages")
                    && parse_rate_limit_delay(body).is_some_and(|delay| !delay.is_zero()))
        }
        _ => false,
    }
}

/// Extracts the provider's own pacing hint from a rate-limit body.
///
/// LiteRouter answers an over-eager client with
/// `"Rate limit exceeded for your tier (7 seconds between messages)"`, so the
/// minimum delay between requests is taken from the message when present.
pub fn parse_rate_limit_delay(body: &str) -> Option<Duration> {
    let lower = body.to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
        .filter(|token| !token.is_empty())
        .collect();
    for (index, token) in tokens.iter().enumerate() {
        let token = token.trim_end_matches('.');
        let digits = token.bytes().take_while(u8::is_ascii_digit).count();
        let Ok(value) = token[..digits].parse::<u64>() else {
            continue;
        };
        let unit = if digits == token.len() {
            tokens.get(index + 1).copied().unwrap_or_default()
        } else if index > 0 && matches!(tokens[index - 1], "in" | "after") {
            &token[digits..]
        } else {
            continue;
        };
        let seconds = if matches!(unit, "s" | "sec" | "secs" | "second" | "seconds") {
            value
        } else if matches!(unit, "m" | "min" | "mins" | "minute" | "minutes") {
            value.saturating_mul(60)
        } else {
            continue;
        };
        return Some(Duration::from_secs(seconds.min(MAX_RATE_LIMIT_DELAY_SECS)));
    }
    None
}

/// Reads a bounded provider error body for classification and structured diagnostics.
///
/// Raw body text is returned only to the adapter for in-memory rate-limit
/// classification. Diagnostics retain bounded fields only, and provider error
/// bodies cannot make allocation unbounded.
pub(crate) struct BoundedProviderErrorBody {
    pub(crate) text: String,
    pub(crate) diagnostics: crate::providers::ProviderErrorDiagnostic,
}

pub(crate) async fn read_bounded_provider_error_body(
    response: reqwest::Response,
) -> BoundedProviderErrorBody {
    let request_id = response
        .headers()
        .get("x-request-id")
        .or_else(|| response.headers().get("request-id"))
        .or_else(|| response.headers().get("x-ds-trace-id"))
        .or_else(|| response.headers().get("cf-ray"))
        .and_then(safe_request_id);
    let declared_body_bytes = response.content_length();
    let mut body = Vec::with_capacity(
        declared_body_bytes
            .unwrap_or_default()
            .try_into()
            .unwrap_or(0)
            .min(MAX_RATE_LIMIT_BODY_BYTES),
    );
    let mut stream = response.bytes_stream();
    let mut truncated = false;
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            // A partial body cannot establish a definite cooldown reason.
            truncated = true;
            break;
        };
        let remaining = MAX_RATE_LIMIT_BODY_BYTES.saturating_sub(body.len());
        if remaining == 0 {
            truncated = !chunk.is_empty();
            break;
        }
        let accepted = chunk.len().min(remaining);
        body.extend_from_slice(&chunk[..accepted]);
        if accepted < chunk.len() {
            truncated = true;
            break;
        }
    }
    let text = String::from_utf8_lossy(&body).into_owned();
    let truncated =
        truncated || declared_body_bytes.is_some_and(|declared| declared > body.len() as u64);
    let diagnostics = provider_error_diagnostics(&text, body.len(), truncated, request_id);
    BoundedProviderErrorBody { text, diagnostics }
}

fn provider_error_diagnostics(
    text: &str,
    body_bytes: usize,
    truncated: bool,
    request_id: Option<String>,
) -> crate::providers::ProviderErrorDiagnostic {
    let parsed = serde_json::from_str::<Value>(text).ok();
    let error = parsed
        .as_ref()
        .and_then(|value| value.get("error"))
        .unwrap_or_else(|| parsed.as_ref().unwrap_or(&Value::Null));
    let request_id = request_id.or_else(|| {
        parsed
            .as_ref()
            .and_then(|value| value.get("request_id"))
            .and_then(Value::as_str)
            .and_then(|value| {
                (!value.is_empty()
                    && value.len() <= 128
                    && value.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                    }))
                .then(|| value.to_owned())
            })
    });
    crate::providers::ProviderErrorDiagnostic {
        error_type: json_string(error, "type"),
        code: json_scalar_string(error, "code"),
        param: json_scalar_string(error, "param"),
        message: json_string(error, "message"),
        request_id,
        response_body_bytes: body_bytes,
        response_body_truncated: truncated,
        response_body_is_json: parsed.is_some(),
        provider_attempts: 0,
    }
}

fn json_string(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|value| value.chars().take(512).collect())
}

fn json_scalar_string(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(|value| match value {
        Value::String(value) => Some(value.chars().take(128).collect()),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    })
}

fn safe_request_id(value: &HeaderValue) -> Option<String> {
    let value = value.to_str().ok()?;
    (!value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')))
    .then(|| value.to_owned())
}

#[cfg(test)]
mod provider_error_body_tests {
    use super::*;
    use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn bounded_reader_extracts_diagnostics_without_retaining_unknown_body_fields() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(400)
                    .insert_header("x-request-id", "req_safe-123")
                    .set_body_raw(
                        r#"{"error":{"type":"invalid_request_error","code":"context_length_exceeded","param":"messages","message":"too many tokens"},"debug":"do not copy"}"#,
                        "application/json",
                    ),
            )
            .mount(&server)
            .await;
        let response = reqwest::Client::new()
            .get(server.uri())
            .send()
            .await
            .expect("mock response");

        let bounded = read_bounded_provider_error_body(response).await;
        assert!(bounded.text.contains("do not copy"));
        assert_eq!(
            bounded.diagnostics.code.as_deref(),
            Some("context_length_exceeded")
        );
        assert_eq!(
            bounded.diagnostics.request_id.as_deref(),
            Some("req_safe-123")
        );
        let unsafe_header = HeaderValue::from_static("req/with?secret=1");
        assert!(safe_request_id(&unsafe_header).is_none());
    }
}

impl RetryPolicy {
    /// Loads bounded retry settings from the `EVOHIME_LLM_*` environment variables.
    pub fn from_env() -> Self {
        Self {
            max_retries: env_u32("EVOHIME_LLM_MAX_RETRIES", 3),
            base_delay: Duration::from_millis(env_u64("EVOHIME_LLM_RETRY_BASE_MS", 250).max(1)),
            max_delay: Duration::from_millis(env_u64("EVOHIME_LLM_RETRY_MAX_MS", 5_000).max(1)),
        }
    }

    /// Creates a policy that disables retries.
    pub fn none() -> Self {
        Self {
            max_retries: 0,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(1),
        }
    }

    /// Creates a short-delay policy for deterministic tests.
    pub fn for_tests(max_retries: u32) -> Self {
        Self {
            max_retries,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(50),
        }
    }
}

impl Default for RetryPolicy {
    /// Documented retry defaults, independent of the current environment.
    fn default() -> Self {
        Self {
            max_retries: 3,
            base_delay: Duration::from_millis(250),
            max_delay: Duration::from_millis(5_000),
        }
    }
}

/// Reports whether an HTTP status is eligible for an initial-request retry.
pub fn is_retryable_status(status: StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 429 | 500 | 502 | 503 | 504)
}

/// Parse `Retry-After` as bounded delta-seconds. HTTP-date forms are ignored (use backoff).
pub fn parse_retry_after_seconds(headers: &HeaderMap) -> Option<Duration> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    let seconds: u64 = value.parse().ok()?;
    Some(Duration::from_secs(seconds.min(MAX_RATE_LIMIT_DELAY_SECS)))
}

/// Delay before the next attempt. `attempt` is 0-based (0 = first retry after failure).
pub fn compute_backoff(
    attempt: u32,
    policy: &RetryPolicy,
    retry_after: Option<Duration>,
) -> Duration {
    if let Some(retry_after) = retry_after {
        return clamp_delay(retry_after, policy);
    }
    let factor = 2u32.saturating_pow(attempt.min(16));
    let scaled = policy
        .base_delay
        .checked_mul(factor)
        .unwrap_or(policy.max_delay);
    clamp_delay(scaled, policy)
}

/// Delay using the provider's full `Retry-After` hint, without the local retry cap.
pub fn compute_backoff_with_retry_after(
    attempt: u32,
    policy: &RetryPolicy,
    retry_after: Option<Duration>,
) -> Duration {
    retry_after.unwrap_or_else(|| compute_backoff(attempt, policy, None))
}

fn clamp_delay(delay: Duration, policy: &RetryPolicy) -> Duration {
    if delay > policy.max_delay {
        policy.max_delay
    } else if delay.is_zero() {
        Duration::from_millis(1)
    } else {
        delay
    }
}

fn env_u32(name: &str, default: u32) -> u32 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[test]
    fn retryable_statuses() {
        assert!(is_retryable_status(StatusCode::TOO_MANY_REQUESTS));
        assert!(is_retryable_status(StatusCode::SERVICE_UNAVAILABLE));
        assert!(is_retryable_status(StatusCode::GATEWAY_TIMEOUT));
        assert!(!is_retryable_status(StatusCode::BAD_REQUEST));
        assert!(!is_retryable_status(StatusCode::UNAUTHORIZED));
    }

    #[test]
    fn only_explicit_request_windows_or_concurrency_are_deferred_to_core() {
        for body in [
            "RPD quota exceeded; reset in 10 minutes",
            "Too many requests; RPM limit reached",
            "Request limit per hour reached",
            "RP4H limit exceeded",
            "Rate limit exceeded for your tier (7 seconds between messages)",
        ] {
            assert!(known_request_cooldown(StatusCode::TOO_MANY_REQUESTS, body));
        }
        assert!(known_request_cooldown(
            StatusCode::FORBIDDEN,
            "Too many concurrent requests"
        ));
        for body in [
            "",
            "Too many requests",
            "Retry after 8 seconds",
            "TPM limit exceeded; retry in 8 seconds",
            "RPM limit exceeded (TPM metadata also present)",
            "Token limit hit; RPM limit reached",
            "Token quota exhausted; RPM limit exceeded",
            "Billing limit; retry in 8 seconds",
            "Unauthorized; retry after resetting API key",
            "Invalid API key; RPM limit reached",
            "Invalid credentials; RPM limit reached",
            "Permission denied; too many concurrent requests",
        ] {
            assert!(!known_request_cooldown(
                StatusCode::TOO_MANY_REQUESTS,
                body
            ));
            assert!(!known_request_cooldown(StatusCode::FORBIDDEN, body));
        }
        assert!(!known_request_cooldown(
            StatusCode::UNAUTHORIZED,
            "RPM limit reached"
        ));
    }

    #[test]
    fn extracts_only_bounded_openai_error_fields() {
        let body = r#"{"error":{"type":"invalid_request_error","code":"context_length_exceeded","param":"messages","message":"Request too large"},"debug":"must not persist"}"#;
        let diagnostic =
            provider_error_diagnostics(body, body.len(), false, Some("req_123".into()));
        assert_eq!(
            diagnostic.error_type.as_deref(),
            Some("invalid_request_error")
        );
        assert_eq!(diagnostic.code.as_deref(), Some("context_length_exceeded"));
        assert_eq!(diagnostic.param.as_deref(), Some("messages"));
        assert_eq!(diagnostic.message.as_deref(), Some("Request too large"));
        assert_eq!(diagnostic.request_id.as_deref(), Some("req_123"));
        assert!(diagnostic.response_body_is_json);
        assert!(!diagnostic.response_body_truncated);
        let serialized = serde_json::to_string(&diagnostic).expect("diagnostics serialize");
        assert!(!serialized.contains("must not persist"));
    }

    #[test]
    fn malformed_or_truncated_error_body_retains_read_metadata() {
        let diagnostic = provider_error_diagnostics("not-json", 16_384, true, None);
        assert_eq!(diagnostic.response_body_bytes, 16_384);
        assert!(diagnostic.response_body_truncated);
        assert!(!diagnostic.response_body_is_json);
        assert!(diagnostic.message.is_none());
    }

    #[test]
    fn classifies_quota_and_ambiguous_rate_limits() {
        assert_eq!(
            classify_rate_limit(StatusCode::TOO_MANY_REQUESTS, "quota exceeded"),
            Some(RateLimitClass::Exhausted)
        );
        assert_eq!(
            classify_rate_limit(StatusCode::FORBIDDEN, "temporary rate limit; retry later"),
            Some(RateLimitClass::Transient)
        );
        assert_eq!(
            classify_rate_limit(StatusCode::TOO_MANY_REQUESTS, "rate limit"),
            Some(RateLimitClass::Unknown)
        );
    }

    #[test]
    fn classifies_403_concurrency_body_before_auth() {
        assert_eq!(
            classify_rate_limit(StatusCode::FORBIDDEN, "Too many concurrent requests"),
            Some(RateLimitClass::Concurrency)
        );
        assert_eq!(
            classify_rate_limit(
                StatusCode::FORBIDDEN,
                r#"{"error":{"message":"Too many concurrent requests. Retry in 3 seconds."}}"#
            ),
            Some(RateLimitClass::Concurrency)
        );
        assert_eq!(
            classify_rate_limit(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many concurrent requests"
            ),
            Some(RateLimitClass::Concurrency)
        );
        assert_eq!(
            classify_rate_limit(StatusCode::FORBIDDEN, "Invalid API key"),
            None
        );
        assert_eq!(
            classify_rate_limit(StatusCode::FORBIDDEN, "quota exhausted for this key"),
            Some(RateLimitClass::Exhausted)
        );
        assert!(is_concurrency_limit_response_body(
            "too many concurrent requests"
        ));
        assert!(is_rate_limit_response_body("Too many concurrent requests"));
        assert!(!is_rate_limit_response_body("invalid api key"));
    }

    #[test]
    fn classifies_tier_pacing_limit_as_transient() {
        assert_eq!(
            classify_rate_limit(
                StatusCode::FORBIDDEN,
                "[LiteRouter] Rate limit exceeded for your tier (7 seconds between messages). \
                 You can upgrade your tier to reduce the cooldown period.",
            ),
            Some(RateLimitClass::Transient)
        );
    }

    #[test]
    fn explicit_request_windows_are_not_billing_quota() {
        for (body, seconds) in [
            ("Daily request limit reached (requests per day)", 86_400),
            ("RPD quota exhausted", 86_400),
            ("Hourly limit reached: requests/hour", 3_600),
            ("RP4H limit exceeded", 14_400),
            ("rate_limit_rpm", 60),
            ("RPD limit exceeded; TPM 200000", 86_400),
        ] {
            for status in [StatusCode::TOO_MANY_REQUESTS, StatusCode::FORBIDDEN] {
                assert_eq!(
                    classify_rate_limit(status, body),
                    Some(RateLimitClass::Transient)
                );
            }
            assert!(is_rate_limit_response_body(body));
            assert!(!is_quota_response_body(body));
            assert_eq!(
                request_rate_window(body),
                Some(Duration::from_secs(seconds))
            );
        }
        for body in [
            "Daily limit reached",
            "quota exhausted",
            "Billing quota exhausted; plan allows 100 requests per day",
            "insufficient_quota: daily request limit exhausted",
            "Token quota exhausted, RPM limit also shown",
            "TPD quota exceeded; RPD limit details",
            "payment required, requests per day",
        ] {
            assert_eq!(
                classify_rate_limit(StatusCode::TOO_MANY_REQUESTS, body),
                Some(RateLimitClass::Exhausted)
            );
            assert!(is_quota_response_body(body));
            assert_eq!(request_rate_window(body), None);
        }
        assert_eq!(
            classify_rate_limit(StatusCode::FORBIDDEN, "Invalid API key; RPD limit shown"),
            None
        );
        assert_eq!(
            classify_rate_limit(StatusCode::UNAUTHORIZED, "RPD quota exhausted"),
            None
        );
    }

    #[test]
    fn only_definitive_quota_blocks_reset_hint_recovery() {
        for body in [
            "Payment required, requests per day",
            "Token quota exhausted; RPM limit shown",
            "Token budget exhausted",
            "Token balance exhausted",
        ] {
            assert!(is_definitive_quota_response_body(body));
            for status in [StatusCode::TOO_MANY_REQUESTS, StatusCode::FORBIDDEN] {
                assert_eq!(
                    classify_rate_limit(status, body),
                    Some(RateLimitClass::Exhausted)
                );
            }
        }
        assert!(!is_definitive_quota_response_body("daily limit reached"));
        assert!(!is_definitive_quota_response_body(
            "RPD limit exceeded; TPM 200000"
        ));
        assert!(!is_definitive_quota_response_body("TPM 200000"));
        for body in [
            "TPM limit exceeded",
            "TPD limit exceeded",
            "TPM limit exceeded; RPM limit shown",
            "token limit exceeded; RPD limit shown",
        ] {
            assert!(!is_definitive_quota_response_body(body));
            assert_eq!(request_rate_window(body), None);
            assert_eq!(
                classify_rate_limit(StatusCode::TOO_MANY_REQUESTS, body),
                Some(RateLimitClass::Unknown)
            );
        }
        let body = "tokens per minute limit reached; RPD limit shown";
        assert!(!is_definitive_quota_response_body(body));
        assert_eq!(request_rate_window(body), None);
        assert_eq!(
            classify_rate_limit(StatusCode::TOO_MANY_REQUESTS, body),
            Some(RateLimitClass::Transient)
        );
        for body in ["TPD quota exceeded; RPD limit shown", "TPD exhausted"] {
            assert!(!is_definitive_quota_response_body(body));
            assert_eq!(request_rate_window(body), None);
            assert_eq!(
                classify_rate_limit(StatusCode::TOO_MANY_REQUESTS, body),
                Some(RateLimitClass::Exhausted)
            );
        }
    }

    #[test]
    fn request_window_recovery_is_bounded_and_not_request_pacing() {
        assert_eq!(
            request_window_recovery("RPD quota exhausted; resets in 2 hours"),
            Some(Duration::from_secs(7_200))
        );
        assert_eq!(
            request_window_recovery("RP4H limit exceeded; retry after 45s"),
            Some(Duration::from_secs(45))
        );
        assert_eq!(
            request_window_recovery("RPH limit reached; reset in 10 days"),
            Some(Duration::from_secs(MAX_RATE_LIMIT_DELAY_SECS))
        );
        assert_eq!(
            request_window_recovery("RPD quota exhausted; 100 requests per day"),
            None
        );
        assert_eq!(
            request_window_recovery("Billing quota exhausted; retry in 2 hours"),
            None
        );
        assert_eq!(
            request_window_recovery("RPM limit exceeded; retry in 0s"),
            None
        );
    }

    #[test]
    fn keeps_real_quota_limits_exhausted() {
        assert_eq!(
            classify_rate_limit(
                StatusCode::TOO_MANY_REQUESTS,
                "quota exceeded for this billing period",
            ),
            Some(RateLimitClass::Exhausted)
        );
        assert_eq!(
            classify_rate_limit(StatusCode::TOO_MANY_REQUESTS, "daily limit reached"),
            Some(RateLimitClass::Exhausted)
        );
    }

    #[test]
    fn parses_provider_pacing_hint() {
        assert_eq!(
            parse_rate_limit_delay(
                "[LiteRouter] Rate limit exceeded for your tier (7 seconds between messages)"
            ),
            Some(Duration::from_secs(7))
        );
        assert_eq!(
            parse_rate_limit_delay("try again in 2 minutes"),
            Some(Duration::from_secs(120))
        );
        assert_eq!(parse_rate_limit_delay("slow down"), None);
        assert_eq!(
            parse_rate_limit_delay("Too many requests. The free tier allows 1 request(s) every 1 min per account. Nothing is used up, retry in 45s."),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            parse_rate_limit_delay("retry in 45s."),
            Some(Duration::from_secs(45))
        );
        assert_eq!(
            parse_rate_limit_delay("retry in 2min"),
            Some(Duration::from_secs(120))
        );
        assert_eq!(
            parse_rate_limit_delay("model v4.1 supports 100m tokens"),
            None
        );
    }

    #[test]
    fn parses_retry_after_delta_seconds() {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static("2"));
        assert_eq!(
            parse_retry_after_seconds(&headers),
            Some(Duration::from_secs(2))
        );
    }

    #[test]
    fn retry_after_hint_is_not_shortened_by_local_backoff_maximum() {
        let policy = RetryPolicy {
            max_retries: 3,
            base_delay: Duration::from_millis(250),
            max_delay: Duration::from_secs(5),
        };
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static("30"));
        assert_eq!(
            compute_backoff_with_retry_after(0, &policy, parse_retry_after_seconds(&headers)),
            Duration::from_secs(30)
        );
    }

    #[test]
    fn ignores_http_date_retry_after() {
        let mut headers = HeaderMap::new();
        headers.insert(
            RETRY_AFTER,
            HeaderValue::from_static("Wed, 21 Oct 2015 07:28:00 GMT"),
        );
        assert_eq!(parse_retry_after_seconds(&headers), None);
    }

    #[test]
    fn backoff_grows_and_caps() {
        let policy = RetryPolicy {
            max_retries: 5,
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_millis(300),
        };
        assert_eq!(
            compute_backoff(0, &policy, None),
            Duration::from_millis(100)
        );
        assert_eq!(
            compute_backoff(1, &policy, None),
            Duration::from_millis(200)
        );
        assert_eq!(
            compute_backoff(2, &policy, None),
            Duration::from_millis(300)
        );
        assert_eq!(
            compute_backoff(0, &policy, Some(Duration::from_secs(1))),
            Duration::from_millis(300)
        );
    }
}
