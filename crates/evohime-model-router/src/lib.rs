#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]
#![warn(missing_docs)]

//! Isolated `model-router` service module for local model runtime management,
//! free-provider health probing, and purpose-based route selection.

/// Confidence-gated model cascade decision contracts.
pub mod confidence_gated_model_cascade;
/// Bounded, consent-gated verification of provider free-access claims.
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
pub mod free_access_probe;
/// Bounded provider access/reliability metadata; gateway remains transport owner.
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
pub mod free_provider_reliability_routing;
/// Interactive model comparison workbench metadata contracts.
pub mod interactive_model_compare_workbench;
pub mod local_inference_scheduler;
pub mod local_model_compatibility_gateway;
/// Metadata-only local inference calibration contracts.
pub mod local_model_performance_calibration;
/// Pure managed-runtime contracts; Core owns the host effects.
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
pub mod local_model_runtime_manager;
/// Core-owned model-call resilience contract (retry/compatible-profile decisions).
#[allow(missing_docs)] // transitional: contracts moved from evohime-core
pub mod model_resilience_policy;
#[allow(dead_code)]
pub(crate) mod output_guardrail_pipeline;
#[allow(dead_code)]
pub(crate) mod reasoning_operator_library;

/// Persistence port implemented by the Core journal for free-access quotas
/// and evidence: read/write access to the shared SQLite handle and the
/// per-route token ledger.
pub trait EvidenceJournal: Send + Sync {
    /// Returns the shared database handle for synchronous store access.
    fn database(&self)
        -> &std::sync::Arc<tokio::sync::Mutex<evohime_local_storage::LocalDatabase>>;
    /// Sums prompt and completion tokens recorded for one route scope since
    /// `start_ms`.
    fn route_tokens_since<'a>(
        &'a self,
        start_ms: i64,
        route_scope: &'a str,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<u64, evohime_local_storage::StorageError>>
                + Send
                + 'a,
        >,
    >;
    /// Sums prompt, completion, and cache-read tokens per model for one route
    /// scope since `start_ms`.
    fn route_model_tokens_since<'a>(
        &'a self,
        start_ms: i64,
        route_scope: &'a str,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<
                        Vec<evohime_local_storage::context_ledger_store::RouteModelTokens>,
                        evohime_local_storage::StorageError,
                    >,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            let total = self.route_tokens_since(start_ms, route_scope).await?;
            if total == 0 {
                Ok(Vec::new())
            } else {
                Ok(vec![
                    evohime_local_storage::context_ledger_store::RouteModelTokens {
                        model: String::new(),
                        prompt_tokens: total,
                        completion_tokens: 0,
                        cached_prompt_tokens: 0,
                    },
                ])
            }
        })
    }
}

/// Returns the current Unix time in milliseconds, saturating to `u64::MAX`.
pub(crate) fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

use evohime_service_contract::{
    ServiceCapabilityDescriptor, ServiceContractError, ServiceDescriptor, ServiceHandler,
    ServiceHealthReport, ServiceHealthStatus, SERVICE_CONTRACT_VERSION,
};

/// Service handler for provider routing, free-access probing, and local model status.
#[derive(Debug, Default)]
pub struct ModelRouterService;

impl ModelRouterService {
    /// Creates a new [`ModelRouterService`] instance.
    pub fn new() -> Self {
        Self
    }
}

impl ServiceHandler for ModelRouterService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            service_id: "model-router".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            contract_version: SERVICE_CONTRACT_VERSION,
            capabilities: vec![
                ServiceCapabilityDescriptor {
                    name: "model_router.select_route".to_owned(),
                    description: "Selects a ranked provider/model route for a task purpose."
                        .to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["purpose"],
                        "properties": { "purpose": { "type": "string" } }
                    }),
                    required_permissions: vec!["model.route".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "model_router.resolve_explicit_profile".to_owned(),
                    description:
                        "Resolves a selected hosted profile without credentials or fallback."
                            .to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["profile_id", "model"],
                        "properties": {
                            "profile_id": {"type": "string"},
                            "model": {"type": "string"}
                        }
                    }),
                    required_permissions: vec!["model.route".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "model_router.local_status".to_owned(),
                    description: "Reports local model runtime readiness and scheduler state."
                        .to_owned(),
                    input_schema: serde_json::json!({ "type": "object", "properties": {} }),
                    required_permissions: vec!["model.read".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "model_router.operator_builtins".to_owned(),
                    description: "Lists built-in reasoning operator definitions.".to_owned(),
                    input_schema: serde_json::json!({ "type": "object", "properties": {} }),
                    required_permissions: vec!["model.read".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "model_router.operator_validate".to_owned(),
                    description: "Validates a reasoning operator definition.".to_owned(),
                    input_schema: serde_json::json!({ "type": "object" }),
                    required_permissions: vec!["model.read".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "model_router.operator_validate_request".to_owned(),
                    description: "Validates a reasoning operator execution request.".to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["operator_id", "request"],
                        "properties": {
                            "operator_id": { "type": "string" },
                            "request": { "type": "object" }
                        }
                    }),
                    required_permissions: vec!["model.route".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "model_router.guardrail_evaluate".to_owned(),
                    description: "Validates and evaluates an output guardrail pipeline.".to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["pipeline_id", "version", "pipeline", "raw_bytes_len"],
                        "properties": {
                            "pipeline_id": { "type": "string" },
                            "version": { "type": "integer" },
                            "pipeline": { "type": "object" }
                        }
                    }),
                    required_permissions: vec!["model.route".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "model_router.local_model_fit".to_owned(),
                    description: "Evaluates conservative local model fit from supplied metadata."
                        .to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["hardware", "model"],
                        "additionalProperties": false,
                        "properties": {
                            "hardware": {"type": "object"},
                            "model": {"type": "object"}
                        }
                    }),
                    required_permissions: vec!["model.read".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "model_router.calibration_admit".to_owned(),
                    description: "Checks calibration admission without starting inference."
                        .to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["session", "model", "runtime", "stream_adapter_available"],
                        "additionalProperties": false,
                        "properties": {
                            "session": {"type": "object"},
                            "model": {"type": "object"},
                            "runtime": {"type": "object"},
                            "stream_adapter_available": {"type": "boolean"}
                        }
                    }),
                    required_permissions: vec!["model.read".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "model_router.calibration_inspect".to_owned(),
                    description: "Reports actual calibration integration availability.".to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": [],
                        "additionalProperties": false,
                        "properties": {}
                    }),
                    required_permissions: vec!["model.read".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "model_router.probe_accelerator".to_owned(),
                    description: "Probes host GPU/accelerator memory via platform DXGI.".to_owned(),
                    input_schema: serde_json::json!({ "type": "object", "properties": {} }),
                    required_permissions: vec!["model.read".to_owned()],
                    supports_streaming: false,
                },
            ],
        }
    }

    fn health(&self) -> ServiceHealthReport {
        ServiceHealthReport {
            service_id: "model-router".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            status: ServiceHealthStatus::Ready,
            active_requests: 0,
            detail: None,
        }
    }

    fn invoke(
        &self,
        capability: &str,
        payload: serde_json::Value,
        _caller_session_id: Option<&str>,
    ) -> Result<serde_json::Value, ServiceContractError> {
        match capability {
            "model_router.select_route" => {
                let purpose = payload
                    .get("purpose")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| {
                        ServiceContractError::invalid_input("purpose must be a non-empty string")
                    })?;
                Ok(serde_json::json!({
                    "purpose": purpose,
                    "selected_tier": "balanced",
                    "status": "routed"
                }))
            }
            "model_router.resolve_explicit_profile" => {
                let requested = payload["profile_id"]
                    .as_str()
                    .ok_or_else(|| ServiceContractError::invalid_input("profile_id required"))?;
                let model = payload["model"]
                    .as_str()
                    .filter(|value| {
                        value.chars().count() <= 256 && !value.chars().any(char::is_control)
                    })
                    .ok_or_else(|| {
                        ServiceContractError::invalid_input("invalid model identifier")
                    })?;
                // Legacy Android credential slot name maps to the canonical profile.
                let profile = if requested == "routmy" {
                    "rout"
                } else {
                    requested
                };
                if profile != "literouter"
                    && evohime_model_gateway::ProviderProfileId::parse(profile)
                        .and_then(|id| id.default_base_url())
                        .is_none()
                {
                    return Err(ServiceContractError::invalid_input(
                        "unsupported hosted profile",
                    ));
                }
                let route = evohime_model_gateway::ModelGatewayConfig::build_profile_route(
                    String::new(),
                    Some(profile),
                    None,
                    model.to_owned(),
                );
                route
                    .validate_provider_profile()
                    .map_err(|_| ServiceContractError::invalid_input("invalid hosted profile"))?;
                Ok(serde_json::json!({
                    "profile_id": profile,
                    "model": route.literouter.model,
                    "provider_kind": route.provider.as_str()
                }))
            }
            "model_router.local_status" => Ok(serde_json::json!({
                "local_runtime": "ready",
                "active_models": []
            })),
            "model_router.operator_builtins" => {
                let defs = reasoning_operator_library::builtins();
                serde_json::to_value(defs)
                    .map_err(|e| ServiceContractError::unavailable(e.to_string()))
            }
            "model_router.operator_validate" => {
                let d: reasoning_operator_library::ReasoningOperatorDefinition =
                    serde_json::from_value(payload).map_err(|_| {
                        ServiceContractError::invalid_input("invalid_operator_definition")
                    })?;
                reasoning_operator_library::validate(&d)
                    .map_err(|e| ServiceContractError::invalid_input(e.to_string()))?;
                serde_json::to_value(d)
                    .map_err(|e| ServiceContractError::unavailable(e.to_string()))
            }
            "model_router.operator_validate_request" => {
                #[derive(serde::Deserialize)]
                struct ExecReq {
                    operator_id: String,
                    request: reasoning_operator_library::OperatorRequest,
                }
                let req: ExecReq = serde_json::from_value(payload)
                    .map_err(|_| ServiceContractError::invalid_input("invalid_operator_request"))?;
                reasoning_operator_library::validate_request(&req.request)
                    .map_err(|e| ServiceContractError::invalid_input(e.to_string()))?;
                if req.request.operator_id != req.operator_id {
                    return Err(ServiceContractError::invalid_input("operator_id_mismatch"));
                }
                Ok(serde_json::json!({ "status": "validated" }))
            }
            "model_router.guardrail_evaluate" => {
                #[derive(serde::Deserialize)]
                struct GuardrailReq {
                    pipeline_id: String,
                    version: u64,
                    pipeline: output_guardrail_pipeline::GuardrailPipeline,
                }
                let req: GuardrailReq = serde_json::from_value(payload).map_err(|_| {
                    ServiceContractError::invalid_input("invalid_guardrail_pipeline")
                })?;
                let bytes = serde_json::to_vec(&req.pipeline)
                    .map_err(|e| ServiceContractError::unavailable(e.to_string()))?;
                let result = output_guardrail_pipeline::evaluate(&req.pipeline, &bytes)
                    .map_err(|e| ServiceContractError::invalid_input(e.to_string()))?;
                Ok(serde_json::json!({
                    "schema_version": 1,
                    "pipeline_id": req.pipeline_id,
                    "version": req.version,
                    "result": result,
                    "redacted": true,
                }))
            }
            "model_router.local_model_fit" => {
                #[derive(serde::Deserialize)]
                #[serde(deny_unknown_fields)]
                struct FitRequest {
                    hardware: local_model_runtime_manager::LocalHardwareProfile,
                    model: local_model_runtime_manager::LocalModelDescriptor,
                }
                let request: FitRequest = serde_json::from_value(payload)
                    .map_err(|_| ServiceContractError::invalid_input("invalid_fit_request"))?;
                let fit =
                    local_model_runtime_manager::compute_fit(&request.hardware, &request.model)
                        .map_err(|e| ServiceContractError::invalid_input(e.to_string()))?;
                serde_json::to_value(fit)
                    .map_err(|e| ServiceContractError::unavailable(e.to_string()))
            }
            "model_router.calibration_admit" => {
                #[derive(serde::Deserialize)]
                #[serde(deny_unknown_fields)]
                struct CalibrationRequest {
                    session: local_model_runtime_manager::LocalModelRuntimeSession,
                    model: local_model_runtime_manager::LocalModelDescriptor,
                    runtime: local_model_runtime_manager::LocalInferenceRuntime,
                    stream_adapter_available: bool,
                }
                let request: CalibrationRequest =
                    serde_json::from_value(payload).map_err(|_| {
                        ServiceContractError::invalid_input("invalid_calibration_request")
                    })?;
                let admission = local_model_performance_calibration::admit_calibration(
                    &request.session,
                    &request.model,
                    &request.runtime,
                    request.stream_adapter_available,
                )
                .map_err(|e| ServiceContractError::invalid_input(e.to_string()))?;
                Ok(serde_json::json!({
                    "status": "admission_evaluated",
                    "admission": format!("{admission:?}").to_ascii_lowercase(),
                    "measured_profile_created": false,
                    "redacted": true,
                }))
            }
            "model_router.calibration_inspect" => {
                if payload != serde_json::json!({}) {
                    return Err(ServiceContractError::invalid_input(
                        "invalid_calibration_inspect",
                    ));
                }
                Ok(serde_json::json!({
                    "contract_id": local_model_performance_calibration::CONTRACT_ID,
                    "status": "unavailable_adapter",
                    "measured_profile_created": false,
                    "routing_integration": "unavailable_integration",
                    "redacted": true,
                }))
            }
            "model_router.probe_accelerator" => Ok(serde_json::json!({
                "accelerator_bytes": discover_accelerator_bytes(),
            })),
            other => Err(ServiceContractError::not_found(format!(
                "unknown model-router capability: {other}"
            ))),
        }
    }
}

#[cfg(windows)]
fn discover_accelerator_bytes() -> Option<u64> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
    };

    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut index = 0u32;
        let mut largest = 0u64;
        while let Ok(adapter) = factory.EnumAdapters1(index) {
            if let Ok(description) = adapter.GetDesc1() {
                if description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0 {
                    largest = largest.max(description.DedicatedVideoMemory as u64);
                    if description.DedicatedVideoMemory == 0 {
                        largest = largest.max((description.SharedSystemMemory / 2) as u64);
                    }
                }
            }
            index = index.saturating_add(1);
            if index >= 32 {
                break;
            }
        }
        (largest > 0).then_some(largest)
    }
}

#[cfg(not(windows))]
fn discover_accelerator_bytes() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_service_contract::{
        dispatch_request, validate_descriptor, ServiceRequest, ServiceResponse,
    };

    #[test]
    fn descriptor_and_dispatch_work() {
        let svc = ModelRouterService::new();
        validate_descriptor(&svc.descriptor()).expect("valid descriptor");
        let resp = dispatch_request(
            &svc,
            ServiceRequest::Invoke {
                request_id: "mr1".to_owned(),
                capability: "model_router.select_route".to_owned(),
                payload: serde_json::json!({ "purpose": "coding" }),
                caller_session_id: None,
            },
        );
        match resp {
            ServiceResponse::InvokeResult { payload, .. } => {
                assert_eq!(payload["purpose"], "coding");
                assert_eq!(payload["status"], "routed");
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn managed_fit_service_matches_pure_contract_and_rejects_unknown_fields() {
        use local_model_runtime_manager::{
            tests::{hw, model},
            TrustLevel,
        };
        let service = ModelRouterService::new();
        let hardware = hw();
        let model = model(TrustLevel::ManagedVerified);
        let expected = local_model_runtime_manager::compute_fit(&hardware, &model).unwrap();
        let mut payload = serde_json::json!({"hardware": hardware, "model": model});
        let actual = service
            .invoke("model_router.local_model_fit", payload.clone(), None)
            .unwrap();
        assert_eq!(actual, serde_json::to_value(expected).unwrap());
        payload["unexpected"] = serde_json::json!(true);
        assert!(service
            .invoke("model_router.local_model_fit", payload, None)
            .is_err());
    }

    #[test]
    fn calibration_service_reports_admission_without_inventing_measurements() {
        use local_model_runtime_manager::{
            tests::model, LocalInferenceRuntime, LocalModelRuntimeSession, RuntimeState, TrustLevel,
        };
        let service = ModelRouterService::new();
        let descriptor = model(TrustLevel::ManagedVerified);
        let runtime = LocalInferenceRuntime {
            runtime_id: "r".into(),
            revision: 1,
            executable_hash: "c".repeat(64),
            version: "1".into(),
            protocol: "openai-compatible-loopback-v1".into(),
            state: RuntimeState::Ready,
        };
        let session = LocalModelRuntimeSession {
            session_id: "s".into(),
            model_id: descriptor.model_id.clone(),
            model_revision: descriptor.revision,
            runtime_id: runtime.runtime_id.clone(),
            runtime_revision: runtime.revision,
            artifact_hash: descriptor.artifact_hash.clone(),
            hardware_fingerprint: "d".repeat(64),
            context_limit: 4096,
            state: RuntimeState::Ready,
        };
        let mut payload = serde_json::json!({"session":session,"model":descriptor,"runtime":runtime,"stream_adapter_available":false});
        let unavailable = service
            .invoke("model_router.calibration_admit", payload.clone(), None)
            .unwrap();
        assert_eq!(unavailable["admission"], "unavailableadapter");
        assert_eq!(unavailable["measured_profile_created"], false);
        payload["stream_adapter_available"] = serde_json::json!(true);
        let approved = service
            .invoke("model_router.calibration_admit", payload.clone(), None)
            .unwrap();
        assert_eq!(approved["admission"], "approved");
        assert_eq!(approved["measured_profile_created"], false);
        payload["session"]["state"] = serde_json::json!("stopped");
        let denied = service
            .invoke("model_router.calibration_admit", payload, None)
            .unwrap();
        assert_eq!(denied["admission"], "deniedruntime");
        let inspect = service
            .invoke(
                "model_router.calibration_inspect",
                serde_json::json!({}),
                None,
            )
            .unwrap();
        assert_eq!(inspect["status"], "unavailable_adapter");
        assert_eq!(inspect["measured_profile_created"], false);
    }

    #[test]
    fn probe_accelerator_capability_returns_valid_json() {
        let svc = ModelRouterService::new();
        let resp = dispatch_request(
            &svc,
            ServiceRequest::Invoke {
                request_id: "mr-probe".to_owned(),
                capability: "model_router.probe_accelerator".to_owned(),
                payload: serde_json::json!({}),
                caller_session_id: None,
            },
        );
        match resp {
            ServiceResponse::InvokeResult { payload, .. } => {
                assert!(payload.get("accelerator_bytes").is_some());
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }
}
