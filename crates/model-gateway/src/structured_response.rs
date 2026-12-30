//! Schema-first model output with provider-native and synthetic-tool fallback.

use crate::providers::ProviderError;
use crate::{ChatMessage, ChatResult, ModelGateway, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Schema version for structured response contracts.
pub const STRUCTURED_RESPONSE_SCHEMA_VERSION: u32 = 1;
/// Maximum serialized bytes accepted for one output schema.
pub const MAX_SCHEMA_BYTES: usize = 64 * 1024;
/// Maximum identifier length for a structured response contract.
pub const MAX_CONTRACT_ID_BYTES: usize = 128;
/// Maximum repair attempts after invalid model output.
pub const MAX_REPAIR_ATTEMPTS: u32 = 2;
/// Maximum total provider attempts including initial request and repairs.
pub const MAX_TOTAL_ATTEMPTS: u32 = 3;

/// Supported methods for requesting constrained model output.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResponseStrategy {
    /// Select a supported strategy from route capabilities.
    Auto,
    /// Require the provider's native structured-output mode.
    ProviderNative,
    /// Encode the schema as a synthetic function tool call.
    SyntheticTool,
}

/// Immutable structured-output contract with schema and strategy metadata.
/// Versioned schema and strategy used to constrain one model response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResponseContract {
    /// Contract schema version.
    pub schema_version: u32,
    /// Stable caller-provided contract identifier.
    pub contract_id: String,
    /// Monotonic contract revision.
    pub revision: u64,
    /// JSON Schema object describing accepted output.
    pub schema: Value,
    /// Provider-native or synthetic strategy policy.
    pub strategy: ResponseStrategy,
    /// Digest of the contract with this field cleared.
    pub contract_hash: String,
}

/// Parsed model value and evidence describing how it satisfied the contract.
/// Validated model output paired with the contract that accepted it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResponseResult {
    /// Identifier of the response contract.
    pub contract_id: String,
    /// Digest of the response contract.
    pub contract_hash: String,
    /// Strategy that produced the validated value.
    pub strategy: ResponseStrategy,
    /// Number of provider attempts consumed.
    pub attempts: u32,
    /// Parsed output value that passed schema validation.
    pub value: Value,
}

/// Contract, parsing, validation, or provider failure during structured generation.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ResponseError {
    /// Contract schema version is not supported by this crate.
    #[error("unsupported structured response version: {0}")]
    UnsupportedVersion(u32),
    /// Contract schema or identifier is malformed or exceeds a bound.
    #[error("structured response schema is invalid: {0}")]
    Schema(String),
    /// Provider output could not be parsed as the required JSON value.
    #[error("structured response parse failed")]
    Parse,
    /// Parsed output does not satisfy the contract schema.
    #[error("structured response validation failed: {0}")]
    Validation(String),
    /// Provider returned more than one synthetic structured result.
    #[error("multiple structured outputs returned")]
    Multiple,
    /// The selected route does not support the required response strategy.
    #[error("structured response strategy is unsupported")]
    Unsupported,
    /// Invalid output exhausted the configured repair attempts.
    #[error("structured response repair limit exceeded")]
    RepairLimit,
    /// Provider request failed while generating structured output.
    #[error("provider unavailable: {0}")]
    Provider(String),
}

impl ResponseContract {
    /// Creates a validated contract and computes its content hash.
    pub fn new(
        id: impl Into<String>,
        revision: u64,
        schema: Value,
        strategy: ResponseStrategy,
    ) -> Result<Self, ResponseError> {
        let mut value = Self {
            schema_version: STRUCTURED_RESPONSE_SCHEMA_VERSION,
            contract_id: id.into(),
            revision,
            schema,
            strategy,
            contract_hash: String::new(),
        };
        value.validate_schema()?;
        value.contract_hash = value.compute_hash()?;
        Ok(value)
    }
    /// Computes the contract digest with the self-referential hash field cleared.
    pub fn compute_hash(&self) -> Result<String, ResponseError> {
        let mut copy = self.clone();
        copy.contract_hash.clear();
        let bytes =
            serde_json::to_vec(&copy).map_err(|_| ResponseError::Schema("contract_json".into()))?;
        Ok(hex::encode(Sha256::digest(bytes)))
    }
    /// Validates schema bounds, contract identity, and any stored digest.
    pub fn validate_schema(&self) -> Result<(), ResponseError> {
        if self.schema_version != STRUCTURED_RESPONSE_SCHEMA_VERSION {
            return Err(ResponseError::UnsupportedVersion(self.schema_version));
        }
        if !valid_contract_id(&self.contract_id) {
            return Err(ResponseError::Schema("contract_id".into()));
        }
        let bytes =
            serde_json::to_vec(&self.schema).map_err(|_| ResponseError::Schema("json".into()))?;
        if bytes.len() > MAX_SCHEMA_BYTES || !self.schema.is_object() {
            return Err(ResponseError::Schema("root_or_size".into()));
        }
        if !self.contract_hash.is_empty()
            && (self.contract_hash.len() != 64
                || !self
                    .contract_hash
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit())
                || self.contract_hash != self.compute_hash()?)
        {
            return Err(ResponseError::Schema("contract_hash".into()));
        }
        Ok(())
    }
    /// Checks a parsed model value against supported JSON Schema constraints.
    pub fn validate_value(&self, value: &Value) -> Result<(), ResponseError> {
        self.validate_schema()?;
        if self
            .schema
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("object")
            == "object"
            && !value.is_object()
        {
            return Err(ResponseError::Validation("root_type".into()));
        }
        if let Some(required) = self.schema.get("required").and_then(Value::as_array) {
            for name in required.iter().filter_map(Value::as_str) {
                if value.get(name).is_none() {
                    return Err(ResponseError::Validation(format!("required:{name}")));
                }
            }
        }
        if let (Some(properties), Some(object)) = (
            self.schema.get("properties").and_then(Value::as_object),
            value.as_object(),
        ) {
            for (name, rule) in properties {
                if let (Some(actual), Some(kind)) =
                    (object.get(name), rule.get("type").and_then(Value::as_str))
                {
                    let valid = match kind {
                        "string" => actual.is_string(),
                        "number" => actual.is_number(),
                        "integer" => actual.as_i64().is_some(),
                        "boolean" => actual.is_boolean(),
                        "array" => actual.is_array(),
                        "object" => actual.is_object(),
                        _ => true,
                    };
                    if !valid {
                        return Err(ResponseError::Validation(format!("type:{name}")));
                    }
                }
            }
        }
        Ok(())
    }
}

fn valid_contract_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_CONTRACT_ID_BYTES
        && value == value.trim()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

impl ModelGateway {
    /// Performs one route-bound structured-output attempt for policy routing.
    /// Invalid output is returned as a bounded API error so the route owner can
    /// apply its existing fallback and provenance behavior.
    pub(crate) async fn structured_chat_once(
        &self,
        route: &str,
        model: Option<&str>,
        messages: &[ChatMessage],
        contract: &ResponseContract,
    ) -> Result<ChatResult, ProviderError> {
        contract
            .validate_schema()
            .map_err(|_| ProviderError::Config("invalid structured output contract".into()))?;
        let native_supported = self.route_supports_structured_output(route).map_err(|_| {
            ProviderError::Config("structured output capability unavailable".into())
        })?;
        let strategy = match contract.strategy {
            ResponseStrategy::SyntheticTool => ResponseStrategy::SyntheticTool,
            ResponseStrategy::ProviderNative if native_supported => {
                ResponseStrategy::ProviderNative
            }
            ResponseStrategy::ProviderNative => {
                return Err(ProviderError::Config(
                    "structured output unsupported".into(),
                ))
            }
            ResponseStrategy::Auto if native_supported => ResponseStrategy::ProviderNative,
            ResponseStrategy::Auto => ResponseStrategy::SyntheticTool,
        };
        let mut tool = ToolSpec::function(
            "__evohime_structured_output",
            "Return the contract value.",
            contract.schema.clone(),
        );
        tool.function.strict = Some(strategy == ResponseStrategy::ProviderNative);
        let result = self
            .chat_with_tools_for_route(route, model, messages, std::slice::from_ref(&tool))
            .await?;
        let calls = result
            .tool_calls
            .iter()
            .filter(|call| call.name == tool.function.name)
            .collect::<Vec<_>>();
        if calls.len() > 1 {
            return Err(ProviderError::Api("structured output repeated".into()));
        }
        let raw = calls
            .first()
            .map(|call| call.arguments.as_str())
            .or_else(|| (!result.content.trim().is_empty()).then_some(result.content.as_str()))
            .ok_or_else(|| ProviderError::Api("structured output missing".into()))?;
        let value: Value = serde_json::from_str(raw)
            .map_err(|_| ProviderError::Api("structured output invalid".into()))?;
        contract
            .validate_value(&value)
            .map_err(|_| ProviderError::Api("structured output invalid".into()))?;
        let content = serde_json::to_string(&value)
            .map_err(|_| ProviderError::Api("structured output invalid".into()))?;
        Ok(ChatResult {
            content,
            thinking: None,
            tool_calls: Vec::new(),
            usage: result.usage,
        })
    }

    /// Requests a schema-constrained response and validates the returned JSON value.
    pub async fn structured_response(
        &self,
        route: &str,
        model: Option<&str>,
        messages: &[ChatMessage],
        contract: &ResponseContract,
    ) -> Result<ResponseResult, ResponseError> {
        self.structured_response_observed(route, model, messages, contract, |_| {})
            .await
    }

    /// Like `structured_response`, with numeric usage observed for every returned
    /// gateway attempt, including rejected output and errors. Missing usage is
    /// reported as `None`; validation before a request does not emit an attempt.
    /// Gateway attempts are not a count of internal HTTP retries.
    pub async fn structured_response_observed(
        &self,
        route: &str,
        model: Option<&str>,
        messages: &[ChatMessage],
        contract: &ResponseContract,
        observe: impl FnMut(Option<crate::LlmUsage>),
    ) -> Result<ResponseResult, ResponseError> {
        self.structured_response_observed_with_options(
            route, model, messages, contract, None, observe,
        )
        .await
        .map(|(response, _)| response)
    }

    /// Requests the same exact-route schema response with optional immutable
    /// request options. Existing callers retain the original dispatch path
    /// when no options are supplied.
    pub async fn structured_response_observed_with_options(
        &self,
        route: &str,
        model: Option<&str>,
        messages: &[ChatMessage],
        contract: &ResponseContract,
        options: Option<crate::ChatRequestOptions>,
        mut observe: impl FnMut(Option<crate::LlmUsage>),
    ) -> Result<(ResponseResult, usize), ResponseError> {
        contract.validate_schema()?;
        let native_supported = self
            .route_supports_structured_output(route)
            .map_err(|_| ResponseError::Provider("provider_route_not_configured".into()))?;
        let strategy = match contract.strategy {
            ResponseStrategy::SyntheticTool => ResponseStrategy::SyntheticTool,
            ResponseStrategy::ProviderNative if native_supported => {
                ResponseStrategy::ProviderNative
            }
            ResponseStrategy::ProviderNative => return Err(ResponseError::Unsupported),
            ResponseStrategy::Auto if native_supported => ResponseStrategy::ProviderNative,
            ResponseStrategy::Auto => ResponseStrategy::SyntheticTool,
        };
        let mut tool = ToolSpec::function(
            "__evohime_structured_output",
            "Return the contract value.",
            contract.schema.clone(),
        );
        tool.function.strict = Some(strategy == ResponseStrategy::ProviderNative);
        let max_attempts = if options.is_some_and(|value| value.strict_single_attempt) {
            1
        } else {
            MAX_TOTAL_ATTEMPTS
        };
        for attempt in 1..=max_attempts {
            let result = if let Some(options) = options {
                self.chat_with_tools_for_route_bounded(
                    route,
                    model,
                    messages,
                    std::slice::from_ref(&tool),
                    options,
                )
                .await
            } else {
                self.chat_with_tools_for_route(route, model, messages, std::slice::from_ref(&tool))
                    .await
            };
            observe(result.as_ref().ok().and_then(|result| result.usage));
            let result = result
                .map_err(|error| ResponseError::Provider(provider_error_code(&error).into()))?;
            let output_bytes = crate::measured_chat_output_bytes(&result);
            let calls = result
                .tool_calls
                .iter()
                .filter(|call| call.name == tool.function.name)
                .collect::<Vec<_>>();
            if calls.len() > 1 {
                return Err(ResponseError::Multiple);
            }
            let raw = calls
                .first()
                .map(|call| call.arguments.clone())
                .or_else(|| (!result.content.trim().is_empty()).then_some(result.content))
                .ok_or(ResponseError::Parse)?;
            let value: Value = serde_json::from_str(&raw).map_err(|_| ResponseError::Parse)?;
            if contract.validate_value(&value).is_ok() {
                return Ok((
                    ResponseResult {
                        contract_id: contract.contract_id.clone(),
                        contract_hash: contract.contract_hash.clone(),
                        strategy,
                        attempts: attempt,
                        value,
                    },
                    output_bytes,
                ));
            }
        }
        Err(ResponseError::RepairLimit)
    }
}

fn provider_error_code(error: &ProviderError) -> &'static str {
    match error {
        ProviderError::Config(code) => match code.as_str() {
            "provider_route_not_configured" => "provider_route_not_configured",
            "provider_credential_not_configured" => "provider_credential_not_configured",
            "provider_profile_invalid" => "provider_profile_invalid",
            "provider_model_not_configured" => "provider_model_not_configured",
            "provider_catalog_lock_failed" => "provider_catalog_lock_failed",
            "provider_model_capability_unsupported" => "provider_model_capability_unsupported",
            "provider_catalog_expired" => "provider_catalog_expired",
            "provider_model_not_found" => "provider_model_not_found",
            "provider_catalog_stale" => "provider_catalog_stale",
            "provider_credential_rejected" => "provider_credential_rejected",
            "provider_catalog_unavailable" => "provider_catalog_unavailable",
            "free_access_not_verified" => "free_access_not_verified",
            "verified_free_route_pin_rejected" => "verified_free_route_pin_rejected",
            "verified_free_refresh_not_authorized" => "verified_free_refresh_not_authorized",
            "verified_free_task_authority_stale" => "verified_free_task_authority_stale",
            "verified_free_catalog_refresh_unverified" => {
                "verified_free_catalog_refresh_unverified"
            }
            "free_access_fallback_not_allowed" => "free_access_fallback_not_allowed",
            "provider_quota_usage_unavailable" => "provider_quota_usage_unavailable",
            "provider_quota_exhausted" => "provider_quota_exhausted",
            _ => "provider_configuration",
        },
        ProviderError::Http(_) => "provider_http",
        ProviderError::Api(_) => "provider_api",
        ProviderError::ApiWithDiagnostics { .. } => error.failure_code(),
        ProviderError::Stream(_) => "provider_stream",
        ProviderError::ImagePreflightRejected => "image_preflight_rejected",
        ProviderError::ImageCapabilityStale => "image_capability_stale",
        ProviderError::AllModelsExhausted => "all_models_exhausted",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn hash_and_validation_are_deterministic() {
        let c = ResponseContract::new(
            "demo",
            1,
            json!({"type":"object","required":["ok"],"properties":{"ok":{"type":"boolean"}}}),
            ResponseStrategy::Auto,
        )
        .unwrap();
        assert_eq!(c.compute_hash().unwrap(), c.contract_hash);
        assert!(c.validate_value(&json!({"ok":true})).is_ok());
        assert!(matches!(
            c.validate_value(&json!({})),
            Err(ResponseError::Validation(_))
        ));
    }

    #[test]
    fn provider_failures_are_projected_to_stable_codes() {
        let cases = [
            (
                ProviderError::Config("https://provider.test/?token=secret".into()),
                "provider_configuration",
            ),
            (
                ProviderError::Config("free_access_not_verified".into()),
                "free_access_not_verified",
            ),
            (
                ProviderError::Config("provider_model_capability_unsupported".into()),
                "provider_model_capability_unsupported",
            ),
            (
                ProviderError::Config("provider_quota_usage_unavailable".into()),
                "provider_quota_usage_unavailable",
            ),
            (
                ProviderError::Config("verified_free_route_pin_rejected".into()),
                "verified_free_route_pin_rejected",
            ),
            (
                ProviderError::Config("verified_free_refresh_not_authorized".into()),
                "verified_free_refresh_not_authorized",
            ),
            (
                ProviderError::Config("verified_free_catalog_refresh_unverified".into()),
                "verified_free_catalog_refresh_unverified",
            ),
            (
                ProviderError::Config("verified_free_task_authority_stale".into()),
                "verified_free_task_authority_stale",
            ),
            (
                ProviderError::Config("verified_free_refresh_not_authorized token=secret".into()),
                "provider_configuration",
            ),
            (
                ProviderError::Config("free_access_not_verified token=secret".into()),
                "provider_configuration",
            ),
            (
                ProviderError::Http("provider body with secret".into()),
                "provider_http",
            ),
            (
                ProviderError::Api("raw provider response".into()),
                "provider_api",
            ),
            (
                ProviderError::Stream("raw stream diagnostics".into()),
                "provider_stream",
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(provider_error_code(&error), expected);
            assert!(!provider_error_code(&error).contains("secret"));
        }
    }

    #[test]
    fn contract_metadata_rejects_url_like_ids_and_invalid_hashes() {
        assert!(matches!(
            ResponseContract::new(
                "https://provider.test/?prompt=secret",
                1,
                json!({"type":"object"}),
                ResponseStrategy::Auto,
            ),
            Err(ResponseError::Schema(value)) if value == "contract_id"
        ));

        let mut contract = ResponseContract::new(
            "safe.contract",
            1,
            json!({"type":"object"}),
            ResponseStrategy::Auto,
        )
        .expect("contract");
        contract.contract_hash = "z".repeat(64);
        assert_eq!(
            contract.validate_schema(),
            Err(ResponseError::Schema("contract_hash".into()))
        );
    }

    #[tokio::test]
    async fn policy_structured_attempt_returns_only_schema_validated_json() {
        let provider = crate::providers::mock::MockProvider::with_tool_call_sequence(
            "mock-model",
            vec![crate::ChatResult {
                content: String::new(),
                thinking: None,
                tool_calls: vec![crate::NativeToolCall {
                    id: "call-1".into(),
                    name: "__evohime_structured_output".into(),
                    arguments: r#"{"ok":true}"#.into(),
                }],
                usage: Some(crate::LlmUsage {
                    prompt_tokens: 10,
                    completion_tokens: 3,
                    total_tokens: 13,
                    ..Default::default()
                }),
            }],
        );
        let gateway = ModelGateway::from_provider(std::sync::Arc::new(provider));
        let contract = ResponseContract::new(
            "demo",
            1,
            json!({"type":"object","required":["ok"],"properties":{"ok":{"type":"boolean"}}}),
            ResponseStrategy::Auto,
        )
        .expect("contract");
        let route = gateway.default_route_id().to_owned();
        let result = gateway
            .structured_chat_once(&route, None, &[], &contract)
            .await
            .expect("validated result");
        assert_eq!(result.content, r#"{"ok":true}"#);
        assert!(result.tool_calls.is_empty());
        assert_eq!(result.usage.expect("usage").total_tokens, 13);
    }

    #[tokio::test]
    async fn exact_route_review_fails_closed_then_accepts_valid_review_when_eligible() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};

        struct ReviewGate {
            reject_tools: AtomicBool,
            observed: Mutex<Vec<(String, Option<String>, bool)>>,
        }
        impl crate::RoutePreflight for ReviewGate {
            fn check(
                &self,
                _route: &str,
                _model: Option<&str>,
                _now_ms: u64,
            ) -> Result<(), ProviderError> {
                Ok(())
            }

            fn check_for_request(
                &self,
                route: &str,
                model: Option<&str>,
                requires_tool_calls: bool,
                _now_ms: u64,
            ) -> Result<(), ProviderError> {
                self.observed.lock().expect("lock").push((
                    route.to_owned(),
                    model.map(str::to_owned),
                    requires_tool_calls,
                ));
                if requires_tool_calls && self.reject_tools.load(Ordering::SeqCst) {
                    Err(ProviderError::Config("free_access_not_verified".into()))
                } else {
                    Ok(())
                }
            }
        }

        let provider = crate::providers::mock::MockProvider::with_tool_call_sequence(
            "route-model",
            vec![
                crate::ChatResult {
                    content: "primary answer".into(),
                    thinking: None,
                    tool_calls: Vec::new(),
                    usage: None,
                },
                crate::ChatResult {
                    content: r#"{"complete":true,"reason":"confirmed","missing_requirements":[]}"#
                        .into(),
                    thinking: None,
                    tool_calls: Vec::new(),
                    usage: None,
                },
            ],
        );
        let gate = Arc::new(ReviewGate {
            reject_tools: AtomicBool::new(true),
            observed: Mutex::new(Vec::new()),
        });
        let gateway =
            ModelGateway::from_provider(Arc::new(provider)).with_route_preflight(gate.clone());
        let route = gateway.default_route_id().to_owned();
        let model = gateway
            .resolve_model_name(&route, Some("exact-model"))
            .expect("model");
        let primary = gateway
            .chat_with_tools_for_route(&route, Some(&model), &[], &[])
            .await
            .expect("tool-free primary answer");
        assert_eq!(primary.content, "primary answer");
        let contract = ResponseContract::new(
            "task-delivery-review",
            1,
            json!({
                "type":"object", "required":["complete","reason","missing_requirements"],
                "properties":{"complete":{"type":"boolean"},"reason":{"type":"string"},
                    "missing_requirements":{"type":"array","items":{"type":"string"}}},
                "additionalProperties":false
            }),
            ResponseStrategy::Auto,
        )
        .expect("contract");

        let rejected = gateway
            .structured_response(&route, Some(&model), &[], &contract)
            .await;
        assert_eq!(
            rejected,
            Err(ResponseError::Provider("free_access_not_verified".into()))
        );
        gate.reject_tools.store(false, Ordering::SeqCst);
        let accepted = gateway
            .structured_response(&route, Some(&model), &[], &contract)
            .await
            .expect("same exact route/model now eligible");
        assert_eq!(accepted.value["complete"], true);
        assert!(accepted.value["missing_requirements"]
            .as_array()
            .expect("list")
            .is_empty());
        assert_eq!(
            gate.observed.lock().expect("lock").as_slice(),
            &[
                (route.clone(), Some(model.clone()), false),
                (route.clone(), Some(model.clone()), true),
                (route, Some(model), true),
            ]
        );
    }

    #[tokio::test]
    async fn exact_structured_review_preserves_model_and_reasoning_options() {
        use crate::providers::{ChatFuture, ModelProvider, ProviderKind, TokenStream};
        use std::sync::{Arc, Mutex};

        struct RecordingProvider {
            calls: Mutex<Vec<(String, crate::ChatRequestOptions)>>,
            content: &'static str,
        }

        impl ModelProvider for RecordingProvider {
            fn kind(&self) -> ProviderKind {
                ProviderKind::Mock
            }

            fn model_name(&self) -> &str {
                "other-default"
            }

            fn base_url(&self) -> &str {
                "mock://specialist-review"
            }

            fn stream_chat(&self, _messages: &[ChatMessage]) -> TokenStream {
                Box::pin(futures_util::stream::empty())
            }

            fn chat_with_tools_with_options(
                &self,
                model: Option<&str>,
                _messages: &[ChatMessage],
                _tools: &[ToolSpec],
                options: crate::ChatRequestOptions,
            ) -> ChatFuture {
                self.calls
                    .lock()
                    .unwrap()
                    .push((model.unwrap().to_owned(), options));
                let content = self.content;
                Box::pin(async move {
                    Ok(ChatResult {
                        content: content.into(),
                        ..ChatResult::default()
                    })
                })
            }
        }

        let provider = Arc::new(RecordingProvider {
            calls: Mutex::new(Vec::new()),
            content: r#"{"ok":true}"#,
        });
        let gateway = ModelGateway::from_provider(provider.clone());
        let contract = ResponseContract::new(
            "specialist-review",
            1,
            json!({"type":"object","required":["ok"],"properties":{"ok":{"type":"boolean"}}}),
            ResponseStrategy::Auto,
        )
        .expect("contract");
        let options = crate::ChatRequestOptions {
            reasoning_effort: Some(crate::ReasoningEffort::High),
            max_output_tokens: Some(32),
            max_output_bytes: Some(128),
            max_retries: Some(0),
            strict_single_attempt: true,
            defer_known_request_cooldown: false,
        };
        let response = gateway
            .structured_response_observed_with_options(
                gateway.default_route_id(),
                Some("exact-model"),
                &[],
                &contract,
                Some(options),
                |_| {},
            )
            .await
            .expect("exact options path");
        assert_eq!(response.0.value["ok"], true);
        assert!(response.1 > 0);
        assert_eq!(
            provider.calls.lock().unwrap().as_slice(),
            &[("exact-model".to_owned(), options)]
        );

        let invalid = Arc::new(RecordingProvider {
            calls: Mutex::new(Vec::new()),
            content: "{}",
        });
        let invalid_gateway = ModelGateway::from_provider(invalid.clone());
        assert_eq!(
            invalid_gateway
                .structured_response_observed_with_options(
                    invalid_gateway.default_route_id(),
                    Some("exact-model"),
                    &[],
                    &contract,
                    Some(options),
                    |_| {},
                )
                .await,
            Err(ResponseError::RepairLimit),
        );
        assert_eq!(invalid.calls.lock().unwrap().len(), 1);
        let short = crate::ChatRequestOptions {
            max_output_bytes: Some(4),
            ..options
        };
        assert!(gateway
            .structured_response_observed_with_options(
                gateway.default_route_id(),
                Some("exact-model"),
                &[],
                &contract,
                Some(short),
                |_| {},
            )
            .await
            .is_err());
        assert_eq!(provider.calls.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn review_observes_usage_before_validation_and_preserves_unknown_usage() {
        let provider = crate::providers::mock::MockProvider::with_tool_call_sequence(
            "mock-model",
            vec![
                crate::ChatResult {
                    content: "{}".into(),
                    thinking: None,
                    tool_calls: Vec::new(),
                    usage: Some(crate::LlmUsage::from_parts(10, 3)),
                },
                crate::ChatResult {
                    content: r#"{"ok":true}"#.into(),
                    thinking: None,
                    tool_calls: Vec::new(),
                    usage: None,
                },
                crate::ChatResult {
                    content: "not json".into(),
                    thinking: None,
                    tool_calls: Vec::new(),
                    usage: Some(crate::LlmUsage::from_parts(20, 4)),
                },
            ],
        );
        let gateway = ModelGateway::from_provider(std::sync::Arc::new(provider));
        let contract = ResponseContract::new(
            "demo",
            1,
            json!({"type":"object","required":["ok"],"properties":{"ok":{"type":"boolean"}}}),
            ResponseStrategy::Auto,
        )
        .expect("contract");
        let route = gateway.default_route_id().to_owned();
        let mut observed = Vec::new();
        let result = gateway
            .structured_response_observed(&route, None, &[], &contract, |usage| {
                observed.push(usage);
            })
            .await
            .expect("valid second response");
        assert_eq!(result.attempts, 2);
        assert_eq!(observed.len(), 2);
        assert_eq!(observed[0].expect("usage").total_tokens, 13);
        assert!(observed[1].is_none());
        let result = gateway
            .structured_response_observed(&route, None, &[], &contract, |usage| {
                observed.push(usage);
            })
            .await;
        assert!(matches!(result, Err(ResponseError::Parse)));
        assert_eq!(observed.len(), 3);
        assert_eq!(observed[2].expect("failed parse usage").total_tokens, 24);
    }
}
