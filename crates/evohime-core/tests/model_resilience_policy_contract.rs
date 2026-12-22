use evohime_core::model_resilience_policy::{
    builtin_policy, normalize_provider_error, AttemptOutcome, DataResidency,
    ModelResiliencePolicyRules, PolicyError,
};
use evohime_model_gateway::providers::ProviderError;

#[test]
fn contract_is_versioned_bounded_and_ephemeral() {
    let policy = builtin_policy();
    assert_eq!(policy.schema_version, 1);
    assert!(policy.validate().is_ok());
    assert_eq!(policy.canonical_hash().unwrap().len(), 64);
    assert!(policy.compatible_fallbacks().unwrap().is_empty());
    let rules = ModelResiliencePolicyRules {
        backoff_max_ms: 30_001,
        ..Default::default()
    };
    let invalid =
        evohime_core::model_resilience_policy::ModelResiliencePolicyDefinition { rules, ..policy };
    assert!(matches!(invalid.validate(), Err(PolicyError::Invalid(_))));
    const { assert!(evohime_local_storage::SCHEMA_VERSION >= 61) };
    assert_eq!(DataResidency::Any, DataResidency::Any);
}

#[test]
fn provider_details_are_normalized_and_unknown_is_fail_closed() {
    assert_eq!(
        normalize_provider_error(&ProviderError::Http("timeout".into())),
        evohime_model_gateway::FailureCategory::Timeout
    );
    assert_eq!(
        normalize_provider_error(&ProviderError::Api("429 rate limit".into())),
        evohime_model_gateway::FailureCategory::RateLimited
    );
    assert_eq!(
        normalize_provider_error(&ProviderError::Api("401: provider request failed".into())),
        evohime_model_gateway::FailureCategory::InvalidRequest
    );
    assert_eq!(
        normalize_provider_error(&ProviderError::Api("503: provider request failed".into())),
        evohime_model_gateway::FailureCategory::ServerError
    );
    assert_eq!(
        normalize_provider_error(&ProviderError::Api(
            "403: Too many concurrent requests".into()
        )),
        evohime_model_gateway::FailureCategory::RateLimited
    );
    assert_eq!(
        normalize_provider_error(&ProviderError::api_with_diagnostics(
            403,
            &evohime_model_gateway::providers::ProviderErrorDiagnostic {
                error_type: Some("rate_limit_error".into()),
                code: Some("concurrency_limit".into()),
                param: None,
                message: Some("rate limit exceeded".into()),
                request_id: None,
                response_body_bytes: 32,
                response_body_truncated: false,
                response_body_is_json: false,
                provider_attempts: 1,
            }
        )),
        evohime_model_gateway::FailureCategory::RateLimited
    );
    assert!(!evohime_model_gateway::FailureCategory::InvalidRequest.opens_circuit());
    let outcome = builtin_policy()
        .next_attempt(
            0,
            evohime_model_gateway::FailureCategory::Timeout,
            false,
            true,
        )
        .unwrap();
    assert_eq!(outcome.outcome, AttemptOutcome::UnknownOutcome);
}
