#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]
//! Model-provider routing, request contracts, retries, and structured outputs.
//!
//! The gateway selects providers from validated policy snapshots and exposes
//! typed outcomes while keeping provider-specific transport behind adapters.
//!
//! ```
//! use evohime_model_gateway::{ResponseContract, ResponseStrategy};
//! use serde_json::json;
//!
//! let contract = ResponseContract::new(
//!     "summary",
//!     1,
//!     json!({"type": "object", "required": ["text"]}),
//!     ResponseStrategy::Auto,
//! ).unwrap();
//! contract.validate_value(&json!({"text": "done"})).unwrap();
//! ```

/// Gateway configuration and per-model route settings.
pub mod config;
/// Shared provider limit accounting.
pub mod limit_windows;
/// Read-only account information and scheduling constraints from LiteRouter.
pub mod literouter_account;
/// Static ranking and fallback selection for free LiteRouter models.
pub mod model_ranker;
/// Shared monetary estimates for verified provider tariffs.
pub mod pricing;
/// Read-only provider-specific account and key quota projections.
pub mod provider_account;
/// Provider request, health, and route snapshot contracts.
pub mod provider_contract;
/// Provider adapter implementations.
pub mod providers;
/// Process-local provider rate-limit cooldown signals.
pub mod rate_limit_signal;
/// Retry behavior for transient provider failures.
pub mod retry;
/// Metadata-only account-scoped pricing observations from Rout.my.
pub mod rout_pricing;
/// Evaluation catalog used to select routing candidates.
pub mod routing_catalog;
/// Privacy and capability rules for candidate selection.
pub mod routing_policy;
/// Runtime coordinator for model routing and fallback.
pub mod routing_runtime;
/// Privacy-filtered routing decision and health traces.
pub mod routing_trace;
/// Validation contracts for structured model responses.
pub mod structured_response;
/// Tool call and chat response types exposed by the gateway.
pub mod tools;
/// Guarded single-route verified-free chat transport.
pub mod verified_free_route;

pub use crate::config::{
    ModelGatewayConfig, ModelRateLimitConfig, ModelRouteConfig, ProviderLimits, ProviderProfileId,
    TokenQuotaWeights,
};
pub use crate::model_ranker::{
    get_ranked_models, get_rout_ranked_models, next_available_model, next_available_rout_model,
    ROUT_DEFAULT_FREE_MODEL,
};
pub use crate::provider_contract::{
    classify_provider_error, excluded_candidates_summary, select_route_snapshot,
    select_route_snapshot_cached, AttemptTrace, CandidateEntry, CapabilityMetadata, CircuitState,
    ExecutionClass, FailureCategory, HealthStatus, ImageOutputCapability, ImageOutputModel,
    ImageOutputOperation, ImageProviderRequest, PolicyHashes, ProbeConfig, ProbeFailure,
    ProbeResult, ProviderImageOutput, RetryConfig, RoutePolicySnapshot, RunHealthOverlay,
    RunResult, RunTrace, SnapshotCandidateDecision, SnapshotError, SnapshotRouteDecision,
};
pub use crate::providers::ImageOutputFuture;
use crate::providers::{
    literouter::LiteRouterProvider, local::LocalProvider, mock::MockProvider,
    ollama::OllamaProvider, openai_compatible::OpenAICompatibleProvider,
    openai_responses::OpenAIResponsesProvider, ChatMessage, ModelProvider, ProviderError,
    ProviderKind, TokenStream,
};
pub use crate::providers::{ChatRequestOptions, ReasoningEffort};
pub use crate::rate_limit_signal::{
    clear_rate_limit, quota_recovery, quota_window_wait_duration, rate_limited_until,
    record_rate_limit, request_cooldown_until, request_cooldown_wait_duration,
    wait_for_any_request_cooldown, wait_for_request_cooldown, QuotaRecovery,
};
pub use crate::retry::RetryPolicy;
pub use crate::rout_pricing::{fetch_rout_pricing_observation, RoutPricingObservation};
pub use crate::routing_catalog::{CatalogError, CatalogStore, EvaluationCatalog, EvaluationRecord};
pub use crate::routing_policy::{PrivacyClass, RouteCandidate, RoutingRequest};
pub use crate::routing_runtime::{RoutingMode, RoutingRuntime, RuntimeError, RuntimeLimits};
pub use crate::routing_trace::{
    HealthState, PrivacyLabel, RoutingTrace, SafeNextAction, TerminalStatus, TraceCandidate,
};
pub use crate::structured_response::{
    ResponseContract, ResponseError, ResponseResult, ResponseStrategy,
    STRUCTURED_RESPONSE_SCHEMA_VERSION,
};
pub use crate::tools::{
    ChatResult, ChatStreamItem, FunctionSpec, LlmUsage, NativeToolCall, ToolSpec,
};
use async_stream::stream;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::Digest;
#[cfg(not(test))]
use std::sync::OnceLock;
use std::{
    collections::{BTreeMap, HashMap},
    future::Future,
    pin::Pin,
    sync::Arc,
    time::Duration,
};

/// Measured UTF-8 bytes produced by one model result, including reasoning
/// and structured tool calls, but not request text or provider metadata.
pub fn measured_chat_output_bytes(result: &ChatResult) -> usize {
    result.tool_calls.iter().fold(
        result
            .content
            .len()
            .saturating_add(result.thinking.as_ref().map_or(0, String::len)),
        |bytes, tool| {
            bytes
                .saturating_add(tool.id.len())
                .saturating_add(tool.name.len())
                .saturating_add(tool.arguments.len())
        },
    )
}

/// Default `User-Agent` header sent on all model-gateway HTTP requests.
pub const CLIENT_USER_AGENT: &str = concat!("EvoHime/", env!("CARGO_PKG_VERSION"));
/// Default `HTTP-Referer` attribution header sent on model-gateway requests.
pub const CLIENT_HTTP_REFERER: &str = "https://github.com/rkfsociety/EvoHime";
/// Default `X-Title` attribution header sent on model-gateway requests.
pub const CLIENT_X_TITLE: &str = "EvoHime";
/// Default `X-OpenRouter-Title` attribution header.
///
/// OpenRouter and compatible aggregators read this spelling first and keep
/// `X-Title` only as a backwards-compatible fallback, so both are sent.
pub const CLIENT_X_OPENROUTER_TITLE: &str = CLIENT_X_TITLE;

/// Returns a `reqwest::ClientBuilder` preconfigured with EvoHime client
/// identification headers (`User-Agent`, `HTTP-Referer`, `Referer`,
/// `X-Title`, and `X-OpenRouter-Title`).
pub fn client_builder_with_identity() -> reqwest::ClientBuilder {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::HeaderName::from_static("http-referer"),
        reqwest::header::HeaderValue::from_static(CLIENT_HTTP_REFERER),
    );
    // Aggregators disagree on which referer spelling they read: OpenRouter
    // uses the custom `HTTP-Referer`, while LiteRouter-style dashboards also
    // look at the standard `Referer` request header.
    headers.insert(
        reqwest::header::REFERER,
        reqwest::header::HeaderValue::from_static(CLIENT_HTTP_REFERER),
    );
    headers.insert(
        reqwest::header::HeaderName::from_static("x-title"),
        reqwest::header::HeaderValue::from_static(CLIENT_X_TITLE),
    );
    headers.insert(
        reqwest::header::HeaderName::from_static("x-openrouter-title"),
        reqwest::header::HeaderValue::from_static(CLIENT_X_OPENROUTER_TITLE),
    );
    reqwest::Client::builder()
        .user_agent(CLIENT_USER_AGENT)
        .default_headers(headers)
}

/// Maximum response bytes accepted when fetching a provider model catalog.
///
/// OpenAI-compatible aggregators publish large catalogues: OpenRouter's
/// `/models` response is around 0.8 MiB, while LiteRouter's response was
/// measured at 4.36 MiB (1,743 models) on 2026-11-11. The bound still rejects
/// unbounded or accidental stream responses, but it must leave room for real
/// catalogues and their growth.
pub const MAX_MODEL_CATALOG_BYTES: usize = 16 * 1024 * 1024;
/// Maximum number of model entries accepted from one provider catalog.
pub const MAX_MODEL_CATALOG_ENTRIES: usize = 4_096;
/// Maximum model identifier length accepted from catalog responses.
pub const MAX_MODEL_ID_CHARS: usize = 256;
/// Version of adapter-declared route capability claims.
pub const PROVIDER_CAPABILITY_CONTRACT_EPOCH: u64 = 1;

/// Exact route/model capability claims declared by the configured provider adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderCapabilitySnapshot {
    /// Stable route identifier.
    pub route_id: String,
    /// Exact model identifier supplied to this route.
    pub model_id: String,
    /// Configured provider adapter identity.
    pub provider_kind: String,
    /// Adapter capability contract epoch.
    pub capability_epoch: u64,
    /// Whether the adapter implements native tool calls.
    pub tool_calling: bool,
    /// Whether the adapter implements structured output.
    pub structured_output: bool,
    /// Context limit is unknown unless a model catalog supplies it.
    pub context_limit: Option<u64>,
}

impl ProviderCapabilitySnapshot {
    /// Returns a stable digest over the exact adapter, route and model claims.
    pub fn canonical_hash(&self) -> Result<String, serde_json::Error> {
        serde_json::to_vec(self)
            .map(|bytes| format!("sha256:{}", hex::encode(sha2::Sha256::digest(bytes))))
    }
}

// Ниже — хелперы политики маршрутизации, к которым обращается только ветка
// `#[cfg(not(test))]` в `chat_with_tools_with_policy_and_route`: в тестовой
// сборке крейта эта ветка выключена, поэтому и хелперы собираются вместе с
// ней, а не висят мёртвым кодом.
fn current_time_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(not(test))]
fn builtin_routing_catalog() -> Option<&'static EvaluationCatalog> {
    static CATALOG: OnceLock<Option<EvaluationCatalog>> = OnceLock::new();
    CATALOG
        .get_or_init(|| {
            load_runtime_catalog().or_else(|| {
                EvaluationCatalog::load_jsonl(include_str!("../resources/routing-v1.jsonl"), None)
                    .ok()
            })
        })
        .as_ref()
}

#[cfg(not(test))]
fn load_runtime_catalog() -> Option<EvaluationCatalog> {
    let mut paths = Vec::new();
    if let Ok(path) = std::env::var("EVOHIME_ROUTING_CATALOG") {
        if !path.trim().is_empty() {
            paths.push(std::path::PathBuf::from(path));
        }
    }
    if let Ok(data_dir) = std::env::var("EVOHIME_DATA_DIR") {
        paths.push(std::path::PathBuf::from(data_dir).join("routing/routing-v1.jsonl"));
    }
    if let Ok(executable) = std::env::current_exe() {
        if let Some(parent) = executable.parent() {
            paths.push(parent.join("routing/routing-v1.jsonl"));
            paths.push(parent.join("resources/routing-v1.jsonl"));
        }
    }
    paths
        .into_iter()
        .find_map(|path| EvaluationCatalog::load_file(&path, None).ok())
}

#[cfg(not(test))]
fn classify_failure(error: &ProviderError) -> FailureCategory {
    provider_contract::classify_provider_error(error)
}

fn route_failure_stops_fallback(category: FailureCategory) -> bool {
    matches!(
        category,
        FailureCategory::InvalidRequest | FailureCategory::RateLimited
    )
}

/// Stable lookup key for resolving a configured provider route in [`ModelGateway`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ProviderRouteKey {
    /// Transport/provider name (for example `"literouter"` or `"openai_compatible"`).
    pub provider: String,
    /// Optional vendor/profile identifier within the transport.
    pub profile_id: Option<String>,
}

/// Entry point for chat completions.
pub struct ModelGateway {
    default_route: String,
    default_provider: Arc<dyn ModelProvider>,
    routes: HashMap<String, Arc<dyn ModelProvider>>,
    route_profiles: HashMap<String, Option<ProviderProfileId>>,
    route_rate_limits: HashMap<String, HashMap<String, ModelRateLimitConfig>>,
    route_preflight: Option<Arc<dyn RoutePreflight>>,
    verified_free_route_identities: HashMap<String, String>,
    verified_free_pin: bool,
    verified_free_liveness: Option<verified_free_route::VerifiedFreeRouteLiveness>,
}

/// Core-owned gate evaluated after policy selection and immediately before a
/// provider call. The gateway owns transport; Core owns durable catalog and
/// credential/health lifecycle metadata.
pub trait RoutePreflight: Send + Sync {
    /// Checks that the selected route/model is still eligible immediately before dispatch.
    fn check(&self, route: &str, model: Option<&str>, now_ms: u64) -> Result<(), ProviderError>;

    /// Checks request-specific requirements before dispatch.
    ///
    /// Implementations that do not use capability evidence remain compatible
    /// through the default delegation to [`Self::check`].
    fn check_for_request(
        &self,
        route: &str,
        model: Option<&str>,
        requires_tool_calls: bool,
        now_ms: u64,
    ) -> Result<(), ProviderError> {
        let _ = requires_tool_calls;
        self.check(route, model, now_ms)
    }

    /// Performs request preflight when the policy owner needs asynchronous evidence work.
    fn check_for_request_async<'a>(
        &'a self,
        route: &'a str,
        model: Option<&'a str>,
        requires_tool_calls: bool,
        now_ms: u64,
    ) -> Pin<Box<dyn Future<Output = Result<(), ProviderError>> + Send + 'a>> {
        Box::pin(async move { self.check_for_request(route, model, requires_tool_calls, now_ms) })
    }

    /// Records only bounded usage metadata after a successful user request.
    fn observe_success_async<'a>(
        &'a self,
        _route: &'a str,
        _model: Option<&'a str>,
        _result: &'a ChatResult,
        _now_ms: u64,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }

    /// Records completion of a successful stream without retaining its content.
    fn observe_stream_success_async<'a>(
        &'a self,
        _route: &'a str,
        _model: Option<&'a str>,
        _now_ms: u64,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }

    /// Reports whether route policy requires verified-free candidates only.
    fn requires_verified_free_route(&self) -> bool {
        false
    }

    /// Reports whether verified-free candidates should rank ahead of paid routes.
    fn prefers_verified_free_routes(&self) -> bool {
        false
    }

    /// Verifies that the route policy belongs to the gateway's exact opaque credential/config identity.
    fn verified_free_route_identity_matches(
        &self,
        _route: &str,
        _model: &str,
        _identity: &str,
    ) -> bool {
        false
    }

    /// Refreshes an exact active-use Rout catalog only under previously authorized metadata policy.
    /// No default implementation may perform network work or relax a stale route.
    fn refresh_verified_free_route_async<'a>(
        &'a self,
        _route: &'a str,
        _model: &'a str,
        _identity: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), ProviderError>> + Send + 'a>> {
        Box::pin(async {
            Err(ProviderError::Config(
                "verified_free_refresh_not_authorized".into(),
            ))
        })
    }

    /// Checks the current route/model against authoritative free-access evidence.
    fn is_verified_free_route(&self, _route: &str, _model: &str, _now_ms: u64) -> bool {
        false
    }
}

/// Core callback invoked after route preflight and immediately before dispatch.
#[derive(Debug, Clone)]
pub struct PreparedRouteAttempt {
    /// Route-specific messages, with policy-critical system boundaries preserved by Core.
    pub messages: Vec<ChatMessage>,
    /// Final tool subset; it may be narrower than, never broader than, the original grant.
    pub tools: Vec<ToolSpec>,
    /// Immutable output contract, when Core selected structured output.
    pub structured_output: Option<crate::structured_response::ResponseContract>,
}

/// Core callback invoked after route preflight and immediately before dispatch.
pub trait RouteAttemptHook: Send + Sync {
    /// Prepares route-specific content while preserving the caller's tool ceiling.
    fn prepare<'a>(
        &'a self,
        capabilities: &'a ProviderCapabilitySnapshot,
        messages: &'a [ChatMessage],
        tools: &'a [ToolSpec],
    ) -> Pin<Box<dyn Future<Output = Result<PreparedRouteAttempt, ProviderError>> + Send + 'a>>;
}

/// Provider and route configuration exposed to the local desktop client.
#[derive(Debug, Clone, Serialize)]
pub struct ModelConfigResponse {
    /// Default provider identifier.
    pub provider: String,
    /// Default model identifier.
    pub model: String,
    /// Base endpoint for the default route.
    pub base_url: String,
    /// Whether the default route has the credentials/configuration it needs.
    pub configured: bool,
    /// Model identifiers discovered for the default provider.
    pub available_models: Vec<String>,
    /// Name of the route selected for default requests.
    pub default_route: String,
    /// Configured routes safe to expose to the desktop client.
    pub routes: Vec<ModelRouteResponse>,
}

/// User-visible summary of one configured model route.
#[derive(Debug, Clone, Serialize)]
pub struct ModelRouteResponse {
    /// Route name selected by callers.
    pub name: String,
    /// Provider identifier for this route.
    pub provider: String,
    /// Configured model identifier.
    pub model: String,
    /// Public provider endpoint, with credentials omitted.
    pub base_url: String,
    /// Whether the route is configured with required credentials.
    pub configured: bool,
    /// Models discovered for this route.
    pub available_models: Vec<String>,
    /// Billing classification used by the local UI.
    pub billing_mode: String,
    /// Wave 3B: Provider supports extended thinking
    pub supports_thinking: bool,
}

/// Provider result paired with the route decision and bounded attempt trace.
#[derive(Debug, Clone)]
pub struct PolicyChatResult {
    /// Route that produced the result.
    pub selected_route: String,
    /// Effective model identifier passed to that successful route dispatch.
    /// This is a request binding, not a claim about a provider's internal model.
    pub dispatched_model: String,
    /// Remaining route order available for fallback.
    pub fallback_chain: Vec<String>,
    /// Provider response from the selected route.
    pub result: ChatResult,
    /// Evaluated routing decision, when policy snapshot selection was used.
    pub decision: Option<SnapshotRouteDecision>,
    /// Digest of the route snapshot used for this request.
    pub snapshot_hash: Option<String>,
    /// Bounded route attempt trace, when collected.
    pub attempt_trace: Option<RunTrace>,
}

fn policy_route_order(
    selected: Option<&str>,
    fallback_chain: &[String],
    allow_fallback: bool,
    route_pin: Option<&str>,
) -> Result<Vec<String>, &'static str> {
    if let Some(route_pin) = route_pin {
        if selected != Some(route_pin) && !fallback_chain.iter().any(|route| route == route_pin) {
            return Err("pinned_route_not_eligible");
        }
        return Ok(vec![route_pin.to_owned()]);
    }
    let mut routes = selected.map(str::to_owned).into_iter().collect::<Vec<_>>();
    if allow_fallback {
        routes.extend(fallback_chain.iter().cloned());
    }
    Ok(routes)
}

#[derive(Debug, Deserialize)]
struct ProviderModelsResponse {
    data: Vec<ProviderModelEntry>,
}

#[derive(Debug, Deserialize)]
struct ProviderModelEntry {
    id: String,
    /// OpenAI-compatible aggregators report the context window here. Plain
    /// OpenAI does not, so the field stays optional and callers treat a missing
    /// window as "unknown", never as "unlimited".
    #[serde(default)]
    context_length: Option<u64>,
    #[serde(default)]
    top_provider: Option<ProviderModelTop>,
    #[serde(default)]
    is_available: serde_json::Value,
    #[serde(default)]
    endpoints: serde_json::Value,
    #[serde(default)]
    token_multiplier: serde_json::Value,
    /// Optional explicit model input metadata. Parse defensively: a malformed
    /// claim makes vision unknown, not the whole text catalog unusable.
    #[serde(default)]
    input_modalities: serde_json::Value,
    #[serde(default)]
    architecture: serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct ProviderModelTop {
    #[serde(default)]
    max_completion_tokens: Option<u64>,
}

pub(crate) async fn read_bounded_response(
    response: reqwest::Response,
    label: &str,
) -> Result<Vec<u8>, ProviderError> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_MODEL_CATALOG_BYTES as u64)
    {
        return Err(ProviderError::Api(format!(
            "{label} response exceeds size limit"
        )));
    }
    let mut bytes = Vec::with_capacity(
        response
            .content_length()
            .unwrap_or_default()
            .try_into()
            .unwrap_or(0)
            .min(MAX_MODEL_CATALOG_BYTES),
    );
    let mut stream = response.bytes_stream();
    use futures_util::StreamExt;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| ProviderError::Stream(error.to_string()))?;
        if bytes.len().saturating_add(chunk.len()) > MAX_MODEL_CATALOG_BYTES {
            return Err(ProviderError::Api(format!(
                "{label} response exceeds size limit"
            )));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// A model as the provider describes it: identifier plus the limits that decide
/// whether a request can fit at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCatalogEntry {
    /// Stable model identifier assigned by the provider.
    pub id: String,
    /// Advertised input context capacity, when known.
    pub context_tokens: Option<u32>,
    /// Advertised output token limit, when known.
    pub max_output_tokens: Option<u32>,
}

/// An actual input-image capability, separate from image generation/output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelImageInputState {
    /// Explicit provider metadata confirms image input for this model.
    Supported,
    /// The input modality or adapter explicitly excludes image input.
    Unsupported,
    /// The metadata is missing, malformed, contradictory or ambiguous.
    Unknown,
}

/// Bounded provenance for a model input-image decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelImageInputProvenance {
    /// Explicit input modalities on the model catalogue entry.
    CatalogInputModalities,
    /// Explicit input modalities on the model architecture.
    CatalogArchitectureInputModalities,
    /// An architecture modality descriptor distinguishes input from output.
    CatalogArchitectureModality,
    /// Multiple metadata fields agree on the result.
    CatalogConsistentMetadata,
    /// No usable model input modality was supplied.
    CatalogMissing,
    /// The observed modality metadata is malformed or unrecognized.
    CatalogInvalid,
    /// Input modality declarations disagree.
    CatalogConflict,
    /// Duplicate entries for the exact model disagree.
    DuplicateModelConflict,
    /// The configured adapter has no supported input-image wire format.
    AdapterUnsupported,
}

/// Scope is the exact item ID in the catalog fetched from one validated route.
/// A display hint is not a permission grant; execution must revalidate it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelImageInputCapability {
    /// Whether the selected model accepts image input.
    pub state: ModelImageInputState,
    /// Evidence used to determine the capability state.
    pub provenance: ModelImageInputProvenance,
}

impl ModelImageInputCapability {
    fn new(state: ModelImageInputState, provenance: ModelImageInputProvenance) -> Self {
        Self { state, provenance }
    }

    fn unknown(provenance: ModelImageInputProvenance) -> Self {
        Self::new(ModelImageInputState::Unknown, provenance)
    }

    /// True only for a positive, explicitly observed model capability.
    pub fn is_supported(self) -> bool {
        self.state == ModelImageInputState::Supported
    }
}

impl Default for ModelImageInputCapability {
    fn default() -> Self {
        Self::unknown(ModelImageInputProvenance::CatalogMissing)
    }
}

/// Only adapters whose existing chat wire serializes ChatMessage.images may
/// admit input images. Image-output support is deliberately not consulted.
pub fn chat_image_wire_supported(provider: ProviderKind) -> bool {
    matches!(
        provider,
        ProviderKind::LiteRouter | ProviderKind::OpenAICompatible | ProviderKind::OpenAIResponses
    )
}

fn missing_catalog_image_input(provider: ProviderKind) -> ModelImageInputCapability {
    if chat_image_wire_supported(provider) {
        ModelImageInputCapability::unknown(ModelImageInputProvenance::CatalogMissing)
    } else {
        ModelImageInputCapability::new(
            ModelImageInputState::Unsupported,
            ModelImageInputProvenance::AdapterUnsupported,
        )
    }
}

fn modality_list<'a>(values: impl Iterator<Item = &'a str>) -> Result<bool, ()> {
    let mut count = 0;
    let mut image = false;
    for value in values {
        count += 1;
        if count > 16 || value.len() > 32 {
            return Err(());
        }
        let value = value.trim().to_ascii_lowercase();
        if !matches!(
            value.as_str(),
            "text" | "image" | "audio" | "video" | "file" | "document"
        ) {
            return Err(());
        }
        image |= value == "image";
    }
    if count == 0 {
        Err(())
    } else {
        Ok(image)
    }
}

fn input_modalities(value: &serde_json::Value) -> Option<Result<bool, ()>> {
    if value.is_null() {
        return None;
    }
    Some((|| {
        let values = value.as_array().ok_or(())?;
        if values.is_empty() || values.len() > 16 {
            return Err(());
        }
        let texts = values
            .iter()
            .map(|value| value.as_str().ok_or(()))
            .collect::<Result<Vec<_>, _>>()?;
        modality_list(texts.into_iter())
    })())
}

fn architecture_modality(value: &serde_json::Value) -> Option<Result<bool, ()>> {
    if value.is_null() {
        return None;
    }
    Some((|| {
        let modality = value.as_str().ok_or(())?;
        if modality.len() > 128 {
            return Err(());
        }
        let (input, output) = modality.split_once("->").ok_or(())?;
        // An image appearing on the output side never implies vision input.
        let _ = modality_list(output.split('+'))?;
        modality_list(input.split('+'))
    })())
}

fn normalize_catalog_image_input(
    provider: ProviderKind,
    modalities: &serde_json::Value,
    architecture: &serde_json::Value,
) -> ModelImageInputCapability {
    use ModelImageInputProvenance as Provenance;
    use ModelImageInputState as State;
    if !chat_image_wire_supported(provider) {
        return missing_catalog_image_input(provider);
    }
    let mut observations = Vec::new();
    if let Some(value) = input_modalities(modalities) {
        observations.push((value, Provenance::CatalogInputModalities));
    }
    if !architecture.is_null() {
        let Some(architecture) = architecture.as_object() else {
            return ModelImageInputCapability::unknown(Provenance::CatalogInvalid);
        };
        if let Some(value) = architecture
            .get("input_modalities")
            .and_then(input_modalities)
        {
            observations.push((value, Provenance::CatalogArchitectureInputModalities));
        }
        if let Some(value) = architecture.get("modality").and_then(architecture_modality) {
            observations.push((value, Provenance::CatalogArchitectureModality));
        }
    }
    if observations.is_empty() {
        return ModelImageInputCapability::unknown(Provenance::CatalogMissing);
    }
    if observations.iter().any(|(value, _)| value.is_err()) {
        return ModelImageInputCapability::unknown(Provenance::CatalogInvalid);
    }
    let first = observations[0].0;
    if observations.iter().any(|(value, _)| *value != first) {
        return ModelImageInputCapability::unknown(Provenance::CatalogConflict);
    }
    let provenance = if observations.len() > 1 {
        Provenance::CatalogConsistentMetadata
    } else {
        observations[0].1
    };
    ModelImageInputCapability::new(
        if first == Ok(true) {
            State::Supported
        } else {
            State::Unsupported
        },
        provenance,
    )
}

/// Catalog entry with a provider-specific free-tier display hint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCatalogItem {
    /// Canonical catalog data.
    #[serde(flatten)]
    pub entry: ModelCatalogEntry,
    /// Catalog tier hint, not proof of zero billing.
    #[serde(default)]
    pub free_hint: bool,
    /// Explicit input-image modality for this exact route/model, or unknown.
    #[serde(default)]
    pub image_input: ModelImageInputCapability,
}

/// Redacted pricing observation from the fixed OpenRouter model-detail API.
///
/// Pricing strings and response bodies are discarded after normalization;
/// callers receive only model identity, the all-zero decision, and a digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRouterPricingObservation {
    /// Exact model identifier returned by the provider.
    pub model_id: String,
    /// Whether every declared charge dimension was an exact decimal zero.
    pub all_dimensions_zero: bool,
    /// Digest of normalized typed model pricing metadata.
    pub source_hash: String,
}

/// Safe, typed failure returned by the bounded OpenRouter pricing fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenRouterPricingError {
    /// Route is not the trusted OpenRouter profile or lacks a credential.
    InvalidConfiguration,
    /// Network transport failed before a response was received.
    Transport,
    /// OpenRouter rejected the request with an HTTP status.
    HttpStatus(u16),
    /// Response exceeded bounds or did not match the typed contract.
    InvalidResponse,
}

#[derive(Debug, Deserialize)]
struct OpenRouterModelDetailEnvelope {
    data: OpenRouterModelDetail,
}

#[derive(Debug, Deserialize)]
struct OpenRouterModelDetail {
    id: String,
    pricing: BTreeMap<String, String>,
}

/// Fetches and normalizes model pricing from OpenRouter's fixed profile only.
///
/// This endpoint is intentionally unavailable to custom endpoints and other
/// provider profiles. It never reads a model suffix as evidence.
pub async fn fetch_openrouter_model_pricing(
    route: &ModelRouteConfig,
    model_id: &str,
) -> Result<OpenRouterPricingObservation, OpenRouterPricingError> {
    route
        .validate_provider_profile()
        .map_err(|_| OpenRouterPricingError::InvalidConfiguration)?;
    if route.provider_profile_id != Some(ProviderProfileId::OpenRouter) {
        return Err(OpenRouterPricingError::InvalidConfiguration);
    }
    if route.literouter.api_key.is_empty() {
        return Err(OpenRouterPricingError::InvalidConfiguration);
    }
    let (author, slug) = model_id
        .split_once('/')
        .filter(|(author, slug)| {
            !author.is_empty()
                && !slug.is_empty()
                && !slug.contains('/')
                && model_id.len() <= MAX_MODEL_ID_CHARS
                && model_id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._:/-".contains(&byte))
        })
        .ok_or(OpenRouterPricingError::InvalidConfiguration)?;

    let mut url = reqwest::Url::parse("https://openrouter.ai/api/v1/model/")
        .map_err(|_| OpenRouterPricingError::InvalidConfiguration)?;
    url.path_segments_mut()
        .map_err(|_| OpenRouterPricingError::InvalidConfiguration)?
        .push(author)
        .push(slug);
    let client = client_builder_with_identity()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| OpenRouterPricingError::InvalidConfiguration)?;
    let response = client
        .get(url)
        .bearer_auth(&route.literouter.api_key)
        .send()
        .await
        .map_err(|_| OpenRouterPricingError::Transport)?;
    if !response.status().is_success() {
        return Err(OpenRouterPricingError::HttpStatus(
            response.status().as_u16(),
        ));
    }
    let body = read_bounded_response(response, "openrouter model pricing")
        .await
        .map_err(|_| OpenRouterPricingError::InvalidResponse)?;
    let detail = serde_json::from_slice::<OpenRouterModelDetailEnvelope>(&body)
        .map_err(|_| OpenRouterPricingError::InvalidResponse)?
        .data;
    normalize_openrouter_model_pricing(detail, model_id)
}

fn normalize_openrouter_model_pricing(
    detail: OpenRouterModelDetail,
    requested_model_id: &str,
) -> Result<OpenRouterPricingObservation, OpenRouterPricingError> {
    if detail.id != requested_model_id
        || detail.pricing.is_empty()
        || detail.pricing.len() > 32
        || !detail.pricing.contains_key("prompt")
        || !detail.pricing.contains_key("completion")
        || !detail.pricing.contains_key("request")
        || detail.pricing.iter().any(|(name, value)| {
            name.is_empty()
                || name.len() > 64
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
                || !valid_nonnegative_decimal(value)
        })
    {
        return Err(OpenRouterPricingError::InvalidResponse);
    }
    let all_dimensions_zero = detail.pricing.values().all(|value| {
        value
            .bytes()
            .filter(|byte| *byte != b'.')
            .all(|byte| byte == b'0')
    });
    let normalized = serde_json::to_vec(&(detail.id.as_str(), &detail.pricing))
        .map_err(|_| OpenRouterPricingError::InvalidResponse)?;
    let source_hash = hex::encode(sha2::Sha256::digest(normalized));
    Ok(OpenRouterPricingObservation {
        model_id: detail.id,
        all_dimensions_zero,
        source_hash,
    })
}

fn valid_nonnegative_decimal(value: &str) -> bool {
    if value.is_empty() || value.len() > 64 {
        return false;
    }
    let mut decimal_points = 0_u8;
    let mut digits = 0_u8;
    value.bytes().all(|byte| {
        if byte == b'.' {
            decimal_points = decimal_points.saturating_add(1);
            decimal_points <= 1
        } else if byte.is_ascii_digit() {
            digits = digits.saturating_add(1);
            true
        } else {
            false
        }
    }) && digits > 0
        && !value.starts_with('.')
        && !value.ends_with('.')
}

/// Fetches the provider's current model catalog without exposing the API key
/// to the desktop UI. The provider API is OpenAI-compatible and returns
/// `{ "data": [{ "id": "...", "context_length": 128000 }] }`.
pub async fn fetch_model_catalog(
    route: &ModelRouteConfig,
) -> Result<Vec<ModelCatalogEntry>, ProviderError> {
    Ok(fetch_model_catalog_with_tier(route)
        .await?
        .into_iter()
        .map(|item| item.entry)
        .collect())
}

/// Fetches the canonical catalog and provider-specific free-tier display hints.
///
/// Both platform shells use this transport and validation. Hints do not
/// authorize free-only spending or replace empirical pricing evidence.
pub async fn fetch_model_catalog_with_tier(
    route: &ModelRouteConfig,
) -> Result<Vec<ModelCatalogItem>, ProviderError> {
    route.validate_provider_profile()?;
    let wrap = |entries: Vec<ModelCatalogEntry>| {
        entries
            .into_iter()
            .map(|entry| ModelCatalogItem {
                entry,
                free_hint: false,
                image_input: missing_catalog_image_input(route.provider),
            })
            .collect()
    };
    if route.provider == ProviderKind::Ollama {
        return providers::ollama::fetch_installed_models(&route.literouter)
            .await
            .map(wrap);
    }
    if route.provider_profile_id == Some(ProviderProfileId::CloudflareWorkersAi) {
        let account_id = route
            .provider_account_id
            .as_deref()
            .ok_or_else(|| ProviderError::Config("provider profile account is required".into()))?;
        return providers::cloudflare_workers_ai::fetch_model_catalog(
            &route.literouter,
            account_id,
        )
        .await
        .map(wrap);
    }
    if route.provider == ProviderKind::Mock {
        return Ok(if route.literouter.model.is_empty() {
            Vec::new()
        } else {
            vec![ModelCatalogItem {
                entry: ModelCatalogEntry {
                    id: route.literouter.model.clone(),
                    context_tokens: None,
                    max_output_tokens: None,
                },
                free_hint: false,
                image_input: missing_catalog_image_input(route.provider),
            }]
        });
    }
    if route.literouter.api_key.is_empty() {
        return Err(ProviderError::Config(
            "provider API key is not configured".into(),
        ));
    }

    let url = format!("{}/models", route.literouter.base_url.trim_end_matches('/'));
    let client = client_builder_with_identity()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|error| ProviderError::Http(error.to_string()))?;
    let response = client
        .get(url)
        .bearer_auth(&route.literouter.api_key)
        .send()
        .await
        .map_err(|error| ProviderError::Http(error.to_string()))?;
    if !response.status().is_success() {
        let status = response.status();
        return Err(ProviderError::Api(format!(
            "provider model catalog request failed with HTTP {status}"
        )));
    }

    let body = read_bounded_response(response, "provider model catalog").await?;
    let payload = serde_json::from_slice::<ProviderModelsResponse>(&body)
        .map_err(|_| ProviderError::Api("provider model catalog response is invalid".into()))?;
    normalize_hosted_catalog(route, payload)
}

fn normalize_hosted_catalog(
    route: &ModelRouteConfig,
    payload: ProviderModelsResponse,
) -> Result<Vec<ModelCatalogItem>, ProviderError> {
    if payload.data.len() > MAX_MODEL_CATALOG_ENTRIES {
        return Err(ProviderError::Api(
            "provider model catalog contains too many entries".into(),
        ));
    }
    if payload.data.iter().any(|entry| {
        let id = entry.id.trim();
        id.chars().count() > MAX_MODEL_ID_CHARS || id.chars().any(char::is_control)
    }) {
        return Err(ProviderError::Api(
            "provider model catalog contains an invalid model id".into(),
        ));
    }
    let rout = route.provider_profile_id == Some(ProviderProfileId::Rout);
    let suffix_hint = route.provider == ProviderKind::LiteRouter
        || route.provider_profile_id == Some(ProviderProfileId::UnoRouter);
    let mut models: Vec<_> = payload
        .data
        .into_iter()
        .filter(|entry| !entry.id.trim().is_empty())
        .filter(|entry| {
            !rout
                || (entry.is_available.as_bool().unwrap_or(true)
                    && entry.endpoints.as_array().is_none_or(|endpoints| {
                        endpoints
                            .iter()
                            .any(|value| value.as_str() == Some("v1/chat/completions"))
                    }))
        })
        .map(|entry| {
            let free_hint = if rout {
                entry
                    .token_multiplier
                    .as_f64()
                    .or_else(|| entry.token_multiplier.as_str()?.parse::<f64>().ok())
                    == Some(0.0)
            } else {
                suffix_hint && config::is_free_tier_model(&entry.id)
            };
            let image_input = normalize_catalog_image_input(
                route.provider,
                &entry.input_modalities,
                &entry.architecture,
            );
            ModelCatalogItem {
                entry: ModelCatalogEntry {
                    id: entry.id.trim().to_string(),
                    context_tokens: entry.context_length.and_then(clamp_tokens),
                    max_output_tokens: entry
                        .top_provider
                        .and_then(|top| top.max_completion_tokens)
                        .and_then(clamp_tokens),
                },
                free_hint,
                image_input,
            }
        })
        .collect();
    models.sort_unstable_by(|left, right| left.entry.id.cmp(&right.entry.id));
    // The same exact ID must not become vision-capable due to arbitrary
    // ordering of contradictory/duplicate catalog rows.
    let mut unique: Vec<ModelCatalogItem> = Vec::with_capacity(models.len());
    for model in models {
        if let Some(previous) = unique
            .last_mut()
            .filter(|previous| previous.entry.id == model.entry.id)
        {
            if previous.image_input != model.image_input {
                previous.image_input = ModelImageInputCapability::unknown(
                    ModelImageInputProvenance::DuplicateModelConflict,
                );
            }
        } else {
            unique.push(model);
        }
    }
    Ok(unique)
}

fn confirmed_catalog_image_input(
    route: &ModelRouteConfig,
    model: &str,
    catalog: &[ModelCatalogItem],
) -> Result<ModelImageInputCapability, ProviderError> {
    if !chat_image_wire_supported(route.provider)
        || model.is_empty()
        || model != route.literouter.model
    {
        return Err(ProviderError::Config(
            "image input route/model is not supported".into(),
        ));
    }
    let mut matching = catalog.iter().filter(|entry| entry.entry.id == model);
    let capability = matching.next().map(|entry| entry.image_input);
    if matching.next().is_some() {
        return Err(ProviderError::Config(
            "image input capability is ambiguous".into(),
        ));
    }
    capability
        .filter(|capability| capability.is_supported())
        .ok_or_else(|| ProviderError::Config("image input capability is not confirmed".into()))
}

/// Revalidate the exact selected route and model against current provider
/// metadata before any user-selected image may enter an outbound model call.
/// Unknown/missing/unsupported capability fails closed without sending images.
pub async fn require_confirmed_model_image_input(
    route: &ModelRouteConfig,
    model: &str,
) -> Result<ModelImageInputCapability, ProviderError> {
    route.validate_provider_profile()?;
    if !chat_image_wire_supported(route.provider)
        || model.is_empty()
        || model != route.literouter.model
    {
        return Err(ProviderError::Config(
            "image input route/model is not supported".into(),
        ));
    }
    let (capability, _) = fetch_confirmed_model_image_catalog(route, model).await?;
    Ok(capability)
}

/// Returns one fresh, positively verified image-capability catalog observation.
/// This lets the existing portable session reuse the same provider metadata
/// for route preflight without a second discovery request.
///
/// # Errors
/// Returns an error when the exact route/model image support cannot be verified.
pub async fn fetch_confirmed_model_image_catalog(
    route: &ModelRouteConfig,
    model: &str,
) -> Result<(ModelImageInputCapability, Vec<ModelCatalogItem>), ProviderError> {
    route.validate_provider_profile()?;
    if !chat_image_wire_supported(route.provider)
        || model.is_empty()
        || model != route.literouter.model
    {
        return Err(ProviderError::Config(
            "image input route/model is not supported".into(),
        ));
    }
    let catalog = fetch_model_catalog_with_tier(route).await?;
    let capability = confirmed_catalog_image_input(route, model, &catalog)?;
    Ok((capability, catalog))
}

/// A window that does not fit `u32` is a provider bug, and a zero window would
/// make every request look impossible; both are reported as "unknown".
fn clamp_tokens(value: u64) -> Option<u32> {
    (value > 0).then(|| u32::try_from(value).unwrap_or(u32::MAX))
}

/// Fetches the configured route's current model identifiers.
pub async fn fetch_available_models(
    route: &ModelRouteConfig,
) -> Result<Vec<String>, ProviderError> {
    Ok(fetch_model_catalog(route)
        .await?
        .into_iter()
        .map(|entry| entry.id)
        .collect())
}

impl ModelGateway {
    /// Builds a gateway from validated route configuration.
    pub fn from_config(config: &ModelGatewayConfig) -> Result<Self, ProviderError> {
        // Desktop's named LiteRouter sibling routes exist only for exact
        // account/quota inspection in Core. They must never be selectable for
        // inference or policy fallback, even under Any/prefer-free routing.
        let inspection_only = |name: &str, route: &ModelRouteConfig| {
            name.starts_with("literouter-key-") && route.provider == ProviderKind::LiteRouter
        };
        if config
            .routes
            .get(&config.default_route)
            .is_some_and(|route| inspection_only(&config.default_route, route))
        {
            return Err(ProviderError::Config(
                "credential_inspection_route_not_dispatchable".into(),
            ));
        }
        if !config.routes.contains_key(&config.default_route) {
            return Err(ProviderError::Config(format!(
                "default model route '{}' not configured",
                config.default_route
            )));
        }
        for route in config.routes.values() {
            route.validate_provider_profile()?;
        }
        let mut routes = HashMap::new();
        let mut route_profiles = HashMap::new();
        let mut route_rate_limits = HashMap::new();
        let mut verified_free_route_identities = HashMap::new();
        for (name, route_config) in &config.routes {
            if inspection_only(name, route_config) {
                continue;
            }
            routes.insert(name.clone(), build_provider(name, route_config)?);
            if let Ok(identity) = Self::verified_free_route_identity_for_config(name, route_config)
            {
                verified_free_route_identities.insert(name.clone(), identity);
            }
            route_profiles.insert(name.clone(), route_config.provider_profile_id);
            if !route_config.model_rate_limits.is_empty() {
                route_rate_limits.insert(name.clone(), route_config.model_rate_limits.clone());
            }
        }

        let default_provider = routes
            .get(&config.default_route)
            .cloned()
            .ok_or_else(|| ProviderError::Config("default model route unavailable".into()))?;
        Ok(Self {
            default_route: config.default_route.clone(),
            default_provider,
            routes,
            route_profiles,
            route_rate_limits,
            route_preflight: None,
            verified_free_route_identities,
            verified_free_pin: false,
            verified_free_liveness: None,
        })
    }

    /// Builds a gateway around one provider for simple or test configurations.
    pub fn from_provider(provider: Arc<dyn ModelProvider>) -> Self {
        Self {
            default_route: "default".to_string(),
            default_provider: provider.clone(),
            routes: HashMap::from([("default".to_string(), provider)]),
            route_profiles: HashMap::new(),
            route_rate_limits: HashMap::new(),
            route_preflight: None,
            verified_free_route_identities: HashMap::new(),
            verified_free_pin: false,
            verified_free_liveness: None,
        }
    }

    /// Builds a gateway with an explicit default route and route/provider map.
    pub fn from_routes(
        default_route: impl Into<String>,
        routes: HashMap<String, Arc<dyn ModelProvider>>,
    ) -> Result<Self, ProviderError> {
        let default_route = default_route.into();
        let default_provider = routes.get(&default_route).cloned().ok_or_else(|| {
            ProviderError::Config(format!("unknown default route: {default_route}"))
        })?;
        Ok(Self {
            default_route,
            default_provider,
            routes,
            route_profiles: HashMap::new(),
            route_rate_limits: HashMap::new(),
            route_preflight: None,
            verified_free_route_identities: HashMap::new(),
            verified_free_pin: false,
            verified_free_liveness: None,
        })
    }

    /// Returns the configured per-model rate limits for the default route, if any.
    pub fn default_route_rate_limits(&self) -> Option<&HashMap<String, ModelRateLimitConfig>> {
        self.route_rate_limits.get(&self.default_route)
    }

    /// Adds a Core-owned gate checked after selection and before every provider call.
    pub fn with_route_preflight(mut self, preflight: Arc<dyn RoutePreflight>) -> Self {
        // A signed route's immutable guard cannot be replaced by a global policy.
        if !self.verified_free_pin {
            self.route_preflight = Some(preflight);
        }
        self
    }

    /// Loads route configuration from the process environment.
    pub fn try_from_env() -> Result<Self, ProviderError> {
        Self::from_config(&ModelGatewayConfig::from_env()?)
    }

    /// Builds a configuration response without waiting for catalog discovery.
    pub fn config_response(
        config: &ModelGatewayConfig,
    ) -> Result<ModelConfigResponse, ProviderError> {
        Self::config_response_with_models(config, &HashMap::new())
    }

    /// Builds a configuration response with discovered models grouped by route.
    pub fn config_response_with_models(
        config: &ModelGatewayConfig,
        available_models: &HashMap<String, Vec<String>>,
    ) -> Result<ModelConfigResponse, ProviderError> {
        let default_route = config.routes.get(&config.default_route).ok_or_else(|| {
            ProviderError::Config(format!(
                "default model route '{}' not configured",
                config.default_route
            ))
        })?;
        let mut routes: Vec<ModelRouteResponse> = config
            .routes
            .iter()
            .map(|(name, route)| ModelRouteResponse {
                name: name.clone(),
                provider: route.provider.as_str().to_string(),
                model: route.literouter.model.clone(),
                base_url: route.literouter.base_url.clone(),
                configured: route.configured(),
                available_models: available_models.get(name).cloned().unwrap_or_default(),
                billing_mode: if route.provider == ProviderKind::LiteRouter
                    && crate::config::is_free_tier_model(&route.literouter.model)
                {
                    "free".to_string()
                } else {
                    "paid".to_string()
                },
                supports_thinking: route.supports_thinking,
            })
            .collect();
        routes.sort_by(|left, right| left.name.cmp(&right.name));

        Ok(ModelConfigResponse {
            provider: default_route.provider.as_str().to_string(),
            model: default_route.literouter.model.clone(),
            base_url: default_route.literouter.base_url.clone(),
            configured: default_route.configured(),
            available_models: available_models
                .get(&config.default_route)
                .cloned()
                .unwrap_or_default(),
            default_route: config.default_route.clone(),
            routes,
        })
    }

    /// Returns the default model name configured for a specific route.
    pub fn route_model_name(&self, route: &str) -> Result<&str, ProviderError> {
        Ok(self.provider_for_route(route)?.model_name())
    }

    /// Scoped quota state for a pinned route. Unresolved routing retains the
    /// legacy conservative global observation until an exact route is known.
    pub fn quota_recovery_for_route(
        &self,
        route: Option<&str>,
        model: Option<&str>,
    ) -> QuotaRecovery {
        route
            .and_then(|route| self.provider_for_route(route).ok())
            .and_then(|provider| {
                let model = model
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| provider.model_name());
                provider.scoped_quota_recovery(model)
            })
            .unwrap_or_else(quota_recovery)
    }

    /// Wait only for the selected route's transient request window when its
    /// provider can prove the identity. This does not consume model timeout.
    pub async fn wait_for_route_request_cooldown(&self, route: Option<&str>, model: Option<&str>) {
        let Some(provider) = route.and_then(|route| self.provider_for_route(route).ok()) else {
            wait_for_any_request_cooldown().await;
            return;
        };
        let model = model
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| provider.model_name());
        loop {
            match provider.scoped_request_cooldown(model) {
                None => {
                    wait_for_any_request_cooldown().await;
                    return;
                }
                Some(None) => return,
                Some(Some(until)) => {
                    let now = crate::providers::current_unix_ms();
                    tokio::time::sleep(Duration::from_millis(
                        until.saturating_sub(now).max(1) as u64
                    ))
                    .await;
                }
            }
        }
    }

    /// Waits for provider-reported windows outside the model request deadline.
    pub async fn wait_for_route_capacity(&self, route: Option<&str>, model: Option<&str>) {
        if let Ok(provider) = self.provider_for_route(route.unwrap_or(&self.default_route)) {
            provider
                .wait_for_capacity(
                    model
                        .filter(|m| !m.is_empty())
                        .unwrap_or_else(|| provider.model_name()),
                )
                .await;
        }
    }

    /// Resolves a [`ProviderRouteKey`] to a configured route name.
    pub fn resolve_route_key(&self, key: &ProviderRouteKey) -> Result<String, ProviderError> {
        self.resolve_route(Some(key.provider.as_str()), key.profile_id.as_deref())?
            .ok_or_else(|| ProviderError::Config("provider_not_configured: empty route key".into()))
    }

    /// Resolves optional `(provider, profile_id)` session preferences to a configured route name.
    ///
    /// Returns `Ok(None)` when both inputs are absent or blank. Returns a
    /// `provider_not_configured` error when a non-empty provider or profile is requested
    /// that does not match any configured route in this gateway.
    pub fn resolve_route(
        &self,
        provider: Option<&str>,
        profile_id: Option<&str>,
    ) -> Result<Option<String>, ProviderError> {
        let requested_provider = provider.map(str::trim).filter(|value| !value.is_empty());
        let requested_profile = profile_id.map(str::trim).filter(|value| !value.is_empty());
        if requested_provider.is_none() && requested_profile.is_none() {
            return Ok(None);
        }

        let requested_kind = requested_provider.and_then(ProviderKind::parse);
        let matches_provider = |route_id: &str, candidate: &Arc<dyn ModelProvider>| -> bool {
            let Some(req_provider) = requested_provider else {
                return true;
            };
            route_id.eq_ignore_ascii_case(req_provider)
                || candidate.kind().as_str().eq_ignore_ascii_case(req_provider)
                || requested_kind.is_some_and(|kind| candidate.kind() == kind)
        };

        if let Some(req_profile) = requested_profile {
            let mut matching: Vec<&String> = self
                .routes
                .iter()
                .filter(|(route_id, candidate)| {
                    let profile_matches = self
                        .route_profiles
                        .get(*route_id)
                        .and_then(|profile| *profile)
                        .is_some_and(|profile| profile.as_str().eq_ignore_ascii_case(req_profile))
                        || route_id.eq_ignore_ascii_case(req_profile);
                    profile_matches && matches_provider(route_id, candidate)
                })
                .map(|(route_id, _)| route_id)
                .collect();
            matching.sort();
            if matching.contains(&&self.default_route) {
                return Ok(Some(self.default_route.clone()));
            }
            if let Some(route_id) = matching.first() {
                return Ok(Some((*route_id).clone()));
            }
            return Err(ProviderError::Config(format!(
                "provider_not_configured: provider={requested_provider:?}, profile_id={requested_profile:?}"
            )));
        }

        if let Some(default_provider) = self.routes.get(&self.default_route) {
            if matches_provider(&self.default_route, default_provider) {
                return Ok(Some(self.default_route.clone()));
            }
        }
        let mut matching: Vec<&String> = self
            .routes
            .iter()
            .filter(|(route_id, candidate)| matches_provider(route_id, candidate))
            .map(|(route_id, _)| route_id)
            .collect();
        matching.sort();
        if let Some(route_id) = matching.first() {
            return Ok(Some((*route_id).clone()));
        }

        Err(ProviderError::Config(format!(
            "provider_not_configured: provider={requested_provider:?}, profile_id={requested_profile:?}"
        )))
    }

    /// Returns the provider kind for the default route.
    pub fn provider_kind(&self) -> ProviderKind {
        self.default_provider.kind()
    }

    /// Requires Mock on the default and every fallback, without a live preflight hook.
    pub fn is_mock_only(&self) -> bool {
        self.default_provider.kind() == ProviderKind::Mock
            && self.route_preflight.is_none()
            && !self.routes.is_empty()
            && self
                .routes
                .values()
                .all(|provider| provider.kind() == ProviderKind::Mock)
    }

    /// Returns the provider kind for a named configured route.
    pub fn route_provider_kind(&self, route: &str) -> Result<ProviderKind, ProviderError> {
        Ok(self.provider_for_route(route)?.kind())
    }

    /// Reports whether a named route supports structured output.
    pub fn route_supports_structured_output(&self, route: &str) -> Result<bool, ProviderError> {
        Ok(self.provider_for_route(route)?.supports_structured_output())
    }

    /// Returns only the stable configured profile identifier for a route.
    /// This does not expose endpoint or credential data.
    pub fn route_profile_id(&self, route: &str) -> Option<ProviderProfileId> {
        self.route_profiles.get(route).copied().flatten()
    }

    /// Returns already observed exact per-model provider request caps for this route.
    /// No provider call is made; unavailable evidence remains empty.
    pub fn route_reported_request_limits(
        &self,
        route: &str,
        model: &str,
    ) -> Vec<crate::limit_windows::ReportedRequestLimit> {
        if model.trim().is_empty() {
            return Vec::new();
        }
        self.provider_for_route(route)
            .map(|provider| provider.reported_request_limits(model))
            .unwrap_or_default()
    }

    /// Returns adapter-declared capabilities for an exact route/model pair.
    pub fn route_capability_snapshot(
        &self,
        route: &str,
        model: Option<&str>,
    ) -> Result<ProviderCapabilitySnapshot, ProviderError> {
        let provider = self.provider_for_route(route)?;
        Ok(ProviderCapabilitySnapshot {
            route_id: route.to_owned(),
            model_id: self.resolve_model_name(route, model)?,
            provider_kind: provider.kind().as_str().to_owned(),
            capability_epoch: PROVIDER_CAPABILITY_CONTRACT_EPOCH,
            tool_calling: provider.supports_tool_calls(),
            structured_output: provider.supports_structured_output(),
            context_limit: None,
        })
    }

    /// Returns the configured model name for the default route.
    pub fn model_name(&self) -> &str {
        self.default_provider.model_name()
    }

    /// Resolves an optional request model against the route's configured default.
    pub fn resolve_model_name(
        &self,
        route: &str,
        model: Option<&str>,
    ) -> Result<String, ProviderError> {
        let provider = self.provider_for_route(route)?;
        Ok(model
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| provider.model_name())
            .to_string())
    }

    /// Returns the endpoint for the default route.
    pub fn base_url(&self) -> &str {
        self.default_provider.base_url()
    }

    /// Starts a streaming chat request using the default route.
    pub fn stream_chat(&self, messages: &[ChatMessage]) -> TokenStream {
        match self.stream_chat_for_route(&self.default_route, messages) {
            Ok(stream) => stream,
            Err(error) => Box::pin(stream! {
                yield Err(error);
            }),
        }
    }

    /// Starts a streaming request using a named route and its configured model.
    pub fn stream_chat_for_route(
        &self,
        route: &str,
        messages: &[ChatMessage],
    ) -> Result<TokenStream, ProviderError> {
        if let Some(preflight) = &self.route_preflight {
            preflight.check(route, None, current_time_ms())?;
        }
        self.dispatch_stream(route, None, messages)
    }

    /// Returns the configured default route identifier for Core-owned snapshots.
    pub fn default_route_id(&self) -> &str {
        &self.default_route
    }

    /// Returns a validated image-output capability for one configured route.
    pub fn image_output_capability_for_route(
        &self,
        route: &str,
    ) -> Result<Option<crate::provider_contract::ImageOutputCapability>, ProviderError> {
        let Some(capability) = self.provider_for_route(route)?.image_output_capability() else {
            return Ok(None);
        };
        if !capability.validate() {
            return Err(ProviderError::Config(
                "invalid_image_output_capability".into(),
            ));
        }
        Ok(Some(capability))
    }

    /// Returns provider-confirmed image models for one configured route.
    pub async fn image_output_models_for_route(
        &self,
        route: &str,
    ) -> Result<Vec<crate::provider_contract::ImageOutputModel>, ProviderError> {
        let provider = self.provider_for_route(route)?;
        let mut models = provider.image_output_models().await?;
        if models.len() > MAX_MODEL_CATALOG_ENTRIES || models.iter().any(|model| !model.validate())
        {
            return Err(ProviderError::Config(
                "invalid_image_output_model_catalog".into(),
            ));
        }
        models.sort_unstable_by(|left, right| left.id.cmp(&right.id));
        models.dedup_by(|left, right| left.id == right.id);
        Ok(models)
    }

    /// Returns capability only when this exact model is in the provider's image catalogue.
    pub async fn image_output_capability_for_model(
        &self,
        route: &str,
        model: &str,
    ) -> Result<Option<crate::provider_contract::ImageOutputCapability>, ProviderError> {
        Ok(self
            .image_output_models_for_route(route)
            .await?
            .into_iter()
            .find(|candidate| candidate.id == model)
            .map(|candidate| candidate.capability))
    }

    /// Validates one exact image model, request limits, privacy and route eligibility.
    pub async fn preflight_image_output_for_model(
        &self,
        route: &str,
        expected_epoch: Option<u64>,
        request: &crate::provider_contract::ImageProviderRequest,
    ) -> Result<crate::provider_contract::ImageOutputCapability, ProviderError> {
        let provider = self.provider_for_route(route)?;
        let capability = self
            .image_output_capability_for_model(route, &request.model)
            .await?
            .ok_or(if expected_epoch.is_some() {
                ProviderError::ImageCapabilityStale
            } else {
                ProviderError::Config("image_output_unsupported".into())
            })?;
        let route_is_cloud = provider.kind() != ProviderKind::Local
            && provider.kind() != ProviderKind::Ollama
            && provider.kind() != ProviderKind::Mock;
        let size_is_auto = request.width == 0 && request.height == 0;
        if !capability.validate()
            || expected_epoch.is_some_and(|epoch| capability.capability_epoch != epoch)
            || !capability.operations.contains(&request.operation)
            || !capability.mime_types.contains(&request.mime_type)
            || request.count == 0
            || request.count > capability.max_outputs
            || (!size_is_auto
                && (request.width == 0
                    || request.height == 0
                    || request.width > capability.max_width
                    || request.height > capability.max_height
                    || u64::from(request.width).saturating_mul(u64::from(request.height))
                        > capability.max_pixels))
            || request.required_privacy > capability.privacy_boundary
            || (route_is_cloud && !request.allow_cloud)
            || (capability.execution_class == ExecutionClass::Local && route_is_cloud)
            || (capability.execution_class == ExecutionClass::Cloud && !route_is_cloud)
        {
            if expected_epoch.is_some_and(|epoch| capability.capability_epoch != epoch) {
                return Err(ProviderError::ImageCapabilityStale);
            }
            return Err(ProviderError::ImagePreflightRejected);
        }
        if let Some(preflight) = &self.route_preflight {
            preflight.check(route, None, current_time_ms())?;
        }
        Ok(capability)
    }

    /// Validates route capability, privacy and live route eligibility before Core records dispatch.
    pub fn preflight_image_output_for_route(
        &self,
        route: &str,
        expected_epoch: Option<u64>,
        request: &crate::provider_contract::ImageProviderRequest,
    ) -> Result<crate::provider_contract::ImageOutputCapability, ProviderError> {
        let provider = self.provider_for_route(route)?;
        let capability = provider
            .image_output_capability()
            .ok_or(if expected_epoch.is_some() {
                ProviderError::ImageCapabilityStale
            } else {
                ProviderError::Config("image_output_unsupported".into())
            })?;
        let route_is_cloud = provider.kind() != ProviderKind::Local
            && provider.kind() != ProviderKind::Ollama
            && provider.kind() != ProviderKind::Mock;
        if !capability.validate()
            || expected_epoch.is_some_and(|epoch| capability.capability_epoch != epoch)
            || !capability.operations.contains(&request.operation)
            || !capability.mime_types.contains(&request.mime_type)
            || request.count == 0
            || request.count > capability.max_outputs
            || (request.width == 0) != (request.height == 0)
            || request.width > capability.max_width
            || request.height > capability.max_height
            || request.required_privacy > capability.privacy_boundary
            || (route_is_cloud && !request.allow_cloud)
            || (capability.execution_class == ExecutionClass::Local && route_is_cloud)
            || (capability.execution_class == ExecutionClass::Cloud && !route_is_cloud)
            || (request.width > 0
                && u64::from(request.width).saturating_mul(u64::from(request.height))
                    > capability.max_pixels)
        {
            if expected_epoch.is_some_and(|epoch| capability.capability_epoch != epoch) {
                return Err(ProviderError::ImageCapabilityStale);
            }
            return Err(ProviderError::Config(
                "image_request_outside_capability".into(),
            ));
        }
        if let Some(preflight) = &self.route_preflight {
            preflight.check(route, None, current_time_ms())?;
        }
        Ok(capability)
    }

    /// Calls an image-capable provider route after checking its declared bounds.
    ///
    /// This method does not fetch returned URLs: provider adapters return bytes
    /// only, and Core validates and decodes them before storing artifacts.
    pub async fn generate_image_for_route(
        &self,
        route: &str,
        request: crate::provider_contract::ImageProviderRequest,
    ) -> Result<Vec<crate::provider_contract::ProviderImageOutput>, ProviderError> {
        self.generate_image_for_route_at_epoch(route, None, request)
            .await
    }

    /// Dispatches only when the route still advertises the frozen capability epoch.
    pub async fn generate_image_for_route_at_epoch(
        &self,
        route: &str,
        expected_epoch: Option<u64>,
        request: crate::provider_contract::ImageProviderRequest,
    ) -> Result<Vec<crate::provider_contract::ProviderImageOutput>, ProviderError> {
        let provider = self.provider_for_route(route)?;
        self.preflight_image_output_for_model(route, expected_epoch, &request)
            .await
            .map_err(|error| match error {
                ProviderError::ImageCapabilityStale => ProviderError::ImageCapabilityStale,
                ProviderError::Config(code) if code == "image_output_unsupported" => {
                    ProviderError::Config(code)
                }
                _ => ProviderError::ImagePreflightRejected,
            })?;
        provider.generate_image(request).await
    }

    /// Starts a streaming request using an explicit route and model override.
    pub fn stream_chat_for_route_with_model(
        &self,
        route: &str,
        model: Option<&str>,
        messages: &[ChatMessage],
    ) -> Result<TokenStream, ProviderError> {
        if let Some(preflight) = &self.route_preflight {
            preflight.check(route, model, current_time_ms())?;
        }
        self.dispatch_stream(route, model, messages)
    }

    /// Streams a completion against the configured default route while using
    /// a per-request model override. Review orchestration uses this instead of
    /// mutating the shell-wide selected model, so concurrent review calls do
    /// not race with normal chat traffic.
    pub fn stream_chat_with_model(
        &self,
        model: &str,
        messages: &[ChatMessage],
    ) -> Result<TokenStream, ProviderError> {
        self.stream_chat_for_route_with_model(&self.default_route, Some(model), messages)
    }

    /// Executes a tool-enabled chat request on the named route and model.
    pub async fn chat_with_tools_for_route(
        &self,
        route: &str,
        model: Option<&str>,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
    ) -> Result<ChatResult, ProviderError> {
        if let Some(preflight) = &self.route_preflight {
            preflight
                .check_for_request_async(route, model, !tools.is_empty(), current_time_ms())
                .await?;
        }
        let result = self.dispatch_chat(route, model, messages, tools).await?;
        if let Some(preflight) = &self.route_preflight {
            preflight
                .observe_success_async(route, model, &result, current_time_ms())
                .await;
        }
        Ok(result)
    }

    /// Executes a bounded non-streaming request on one named route.
    ///
    /// The normal route preflight still runs before provider dispatch. Provider
    /// adapters that do not support the requested bounds may ignore them, so
    /// the caller must also validate the response and usage.
    pub async fn chat_with_tools_for_route_bounded(
        &self,
        route: &str,
        model: Option<&str>,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        options: ChatRequestOptions,
    ) -> Result<ChatResult, ProviderError> {
        if let Some(preflight) = &self.route_preflight {
            preflight
                .check_for_request_async(route, model, !tools.is_empty(), current_time_ms())
                .await?;
        }
        let result = self
            .dispatch_chat_with_options(route, model, messages, tools, options)
            .await?;
        if let Some(preflight) = &self.route_preflight {
            preflight
                .observe_success_async(route, model, &result, current_time_ms())
                .await;
        }
        Ok(result)
    }

    /// Единственная внутренняя граница к provider implementation. Provenance
    /// checkpoint располагается перед этим слоем; feature-код не получает
    /// `ModelProvider` или raw dispatch handle.
    fn dispatch_stream(
        &self,
        route: &str,
        model: Option<&str>,
        messages: &[ChatMessage],
    ) -> Result<TokenStream, ProviderError> {
        let provider = self.provider_for_route(route)?;
        let response = match model {
            Some(model) if !model.trim().is_empty() => {
                provider.stream_chat_with_model(model, messages)
            }
            _ => provider.stream_chat(messages),
        };
        let Some(preflight) = self.route_preflight.clone() else {
            return Ok(response);
        };
        let route = route.to_owned();
        let model = model.map(str::to_owned);
        Ok(Box::pin(stream! {
            // Streaming dispatch is synchronous at the API boundary, so the
            // quota check runs here, before the provider stream is polled and
            // before any network request can start.
            if let Err(error) = preflight
                .check_for_request_async(route.as_str(), model.as_deref(), false, current_time_ms())
                .await
            {
                yield Err(error);
                return;
            }
            let mut response = response;
            let mut has_content = false;
            let mut completed = true;
            while let Some(item) = response.next().await {
                match &item {
                    Ok(ChatStreamItem::Delta(chunk) | ChatStreamItem::Thinking(chunk))
                        if !chunk.trim().is_empty() => has_content = true,
                    Err(_) => completed = false,
                    _ => {}
                }
                yield item;
            }
            if completed && has_content {
                preflight
                    .observe_stream_success_async(&route, model.as_deref(), current_time_ms())
                    .await;
            }
        }))
    }

    async fn dispatch_chat(
        &self,
        route: &str,
        model: Option<&str>,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
    ) -> Result<ChatResult, ProviderError> {
        self.provider_for_route(route)?
            .chat_with_tools(model, messages, tools)
            .await
    }

    /// Only adapters that implement an actual explicit token bound and
    /// opt-in single HTTP attempt may execute a strict model budget.
    pub fn strict_model_budget_supported(&self, route: &str) -> bool {
        self.route_provider_kind(route).is_ok_and(|kind| {
            matches!(
                kind,
                ProviderKind::LiteRouter
                    | ProviderKind::OpenAICompatible
                    | ProviderKind::OpenAIResponses
            ) || (cfg!(test) && kind == ProviderKind::Mock)
        })
    }

    fn validate_strict_model_budget(
        &self,
        route: &str,
        options: ChatRequestOptions,
    ) -> Result<(), ProviderError> {
        if options.strict_single_attempt
            && (!self.strict_model_budget_supported(route)
                || options.max_retries != Some(0)
                || options.max_output_tokens.is_none_or(|value| value == 0)
                || options.max_output_bytes.is_none_or(|value| value == 0))
        {
            return Err(ProviderError::Config(
                "strict_model_budget_unavailable".into(),
            ));
        }
        Ok(())
    }

    async fn dispatch_chat_with_options(
        &self,
        route: &str,
        model: Option<&str>,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        options: ChatRequestOptions,
    ) -> Result<ChatResult, ProviderError> {
        self.validate_strict_model_budget(route, options)?;
        let result = self
            .provider_for_route(route)?
            .chat_with_tools_with_options(model, messages, tools, options)
            .await?;
        if options.strict_single_attempt
            && options
                .max_output_bytes
                .is_some_and(|limit| measured_chat_output_bytes(&result) > limit)
        {
            return Err(ProviderError::Config(
                "strict_model_output_budget_exceeded".into(),
            ));
        }
        Ok(result)
    }

    /// Policy entry point used by Core's agent loop. The caller supplies only
    /// classification/capability metadata; the route name is selected here.
    pub async fn chat_with_tools_with_policy(
        &self,
        mode: RoutingMode,
        request: &RoutingRequest,
        model: Option<&str>,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
    ) -> Result<ChatResult, ProviderError> {
        Ok(self
            .chat_with_tools_with_policy_and_route(mode, request, model, messages, tools)
            .await?
            .result)
    }

    /// Executes a tool-enabled request under route policy and returns selection evidence.
    pub async fn chat_with_tools_with_policy_and_route(
        &self,
        mode: RoutingMode,
        request: &RoutingRequest,
        model: Option<&str>,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
    ) -> Result<PolicyChatResult, ProviderError> {
        self.chat_with_tools_with_policy_and_route_hook(mode, request, model, messages, tools, None)
            .await
    }

    /// Executes policy routing with a Core-owned per-route preparation hook.
    pub async fn chat_with_tools_with_policy_and_route_hook(
        &self,
        mode: RoutingMode,
        request: &RoutingRequest,
        model: Option<&str>,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        hook: Option<&dyn RouteAttemptHook>,
    ) -> Result<PolicyChatResult, ProviderError> {
        self.chat_with_tools_with_policy_and_route_hook_options(
            mode,
            request,
            model,
            messages,
            tools,
            hook,
            ChatRequestOptions::default(),
            None,
        )
        .await
    }

    /// Executes policy routing with a Core-owned route hook and bounded provider options.
    #[allow(clippy::too_many_arguments)]
    pub async fn chat_with_tools_with_policy_and_route_hook_options(
        &self,
        mode: RoutingMode,
        request: &RoutingRequest,
        model: Option<&str>,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        hook: Option<&dyn RouteAttemptHook>,
        options: ChatRequestOptions,
        route_pin: Option<&str>,
    ) -> Result<PolicyChatResult, ProviderError> {
        if options.strict_single_attempt {
            let route = route_pin.ok_or_else(|| {
                ProviderError::Config("strict_model_budget_route_required".into())
            })?;
            self.validate_strict_model_budget(route, options)?;
        }
        // A signed restricted gateway refreshes only on actual model use, before
        // the routing snapshot can filter a now-expired exact candidate.
        if self.verified_free_pin {
            if route_pin.is_some_and(|pin| pin != self.default_route) {
                return Err(ProviderError::Config(
                    "verified_free_route_pin_rejected".into(),
                ));
            }
            self.refresh_verified_free_route(
                &self.default_route,
                model.unwrap_or_else(|| self.model_name()),
            )
            .await?;
        }
        #[cfg(not(test))]
        if request.task_class.is_some() || request.offline || request.estimated_input_tokens > 0 {
            let now_ms = current_time_ms();
            let snapshot = self
                .route_policy_snapshot_with_model(request, model, now_ms)
                .map_err(|error| ProviderError::Config(error.to_string()))?;
            let overlay = RunHealthOverlay::new(&snapshot.run_id);
            let decision = select_route_snapshot_cached(
                request,
                &snapshot,
                &overlay,
                builtin_routing_catalog(),
                0,
                now_ms,
            )
            .map_err(|error| ProviderError::Config(error.to_string()))?;
            let snapshot_hash = snapshot.round_trip_hash().ok();
            let policy_hash = snapshot_hash
                .clone()
                .unwrap_or_else(|| "snapshot-hash-unavailable".into());
            let mut trace = RunTrace::new(
                snapshot.run_id.clone(),
                policy_hash,
                snapshot.schema_version.clone(),
            );
            let routes = policy_route_order(
                decision.selected_route.as_deref(),
                &decision.fallback_chain,
                request.allow_fallback,
                route_pin,
            )
            .map_err(|reason| ProviderError::Config(reason.into()))?;
            let retry = RetryConfig::default();
            let mut last_error = None;
            let mut attempt_id = 1_u32;
            'routes: for route in routes.into_iter().take(retry.max_attempts as usize) {
                let route_attempt_limit = if request.allow_fallback && route_pin.is_none() {
                    retry.max_attempts_per_route
                } else {
                    1
                };
                for route_attempt in 0..route_attempt_limit {
                    let capability_epoch = snapshot
                        .candidates
                        .iter()
                        .find(|candidate| candidate.route_id == route)
                        .map(|candidate| candidate.capabilities.capability_epoch)
                        .unwrap_or_default();
                    let backoff = if attempt_id == 1 {
                        0
                    } else {
                        retry
                            .compute_backoff(attempt_id - 1, &snapshot.run_id, &route)
                            .as_millis() as u64
                    };
                    let selection_now_ms = snapshot.created_at.saturating_add(attempt_id as u64);
                    trace.add_attempt(AttemptTrace {
                        attempt_id,
                        now_ms: selection_now_ms,
                        route_id: route.clone(),
                        capability_epoch,
                        selection_reason: if attempt_id == 1 {
                            decision.reason_code.clone()
                        } else {
                            "fallback_after_provider_failure".into()
                        },
                        failure_category: None,
                        backoff_ms: backoff,
                        overlay_generation: overlay.generation(),
                    });
                    if backoff > 0 {
                        tokio::time::sleep(std::time::Duration::from_millis(backoff)).await;
                    }
                    let effective_model = (route == self.default_route
                        || route_pin == Some(route.as_str()))
                    .then_some(model)
                    .flatten();
                    if let Some(preflight) = &self.route_preflight {
                        if let Err(error) = preflight
                            .check_for_request_async(
                                &route,
                                effective_model,
                                !tools.is_empty(),
                                current_time_ms(),
                            )
                            .await
                        {
                            if let Some(attempt) = trace.attempts.last_mut() {
                                attempt.failure_category = Some(FailureCategory::InvalidRequest);
                            }
                            last_error = Some(error);
                            attempt_id = attempt_id.saturating_add(1);
                            if attempt_id > retry.max_attempts {
                                break 'routes;
                            }
                            break;
                        }
                    }
                    let prepared = if let Some(hook) = hook {
                        let capabilities =
                            self.route_capability_snapshot(&route, effective_model)?;
                        hook.prepare(&capabilities, messages, tools).await?
                    } else {
                        PreparedRouteAttempt {
                            messages: messages.to_vec(),
                            tools: tools.to_vec(),
                            structured_output: None,
                        }
                    };
                    if options.strict_single_attempt && prepared.structured_output.is_some() {
                        return Err(ProviderError::Config(
                            "strict_model_budget_strategy_unavailable".into(),
                        ));
                    }
                    let dispatched = match prepared.structured_output.as_ref() {
                        Some(contract) => {
                            self.structured_chat_once(
                                &route,
                                effective_model,
                                &prepared.messages,
                                contract,
                            )
                            .await
                        }
                        None => {
                            self.dispatch_chat_with_options(
                                &route,
                                effective_model,
                                &prepared.messages,
                                &prepared.tools,
                                options,
                            )
                            .await
                        }
                    };
                    match dispatched {
                        Ok(result) => {
                            if let Some(preflight) = &self.route_preflight {
                                preflight
                                    .observe_success_async(
                                        &route,
                                        effective_model,
                                        &result,
                                        current_time_ms(),
                                    )
                                    .await;
                            }
                            trace.set_result(RunResult::Success);
                            trace.circuit_opened_during_run = overlay.circuit_opened_during_run();
                            return Ok(PolicyChatResult {
                                dispatched_model: self
                                    .resolve_model_name(&route, effective_model)?,
                                selected_route: route,
                                fallback_chain: if request.allow_fallback && route_pin.is_none() {
                                    decision.fallback_chain.clone()
                                } else {
                                    Vec::new()
                                },
                                result,
                                decision: Some(decision),
                                snapshot_hash,
                                attempt_trace: Some(trace),
                            });
                        }
                        Err(error) => {
                            let category = classify_failure(&error);
                            if let Some(attempt) = trace.attempts.last_mut() {
                                attempt.failure_category = Some(category);
                            }
                            let _ = overlay.record_failure_at(
                                &route,
                                attempt_id,
                                category,
                                &retry,
                                snapshot.created_at.saturating_add(attempt_id as u64),
                            );
                            last_error = Some(error);
                            attempt_id = attempt_id.saturating_add(1);
                            // A rejected request or a provider rate/concurrency
                            // limit must keep the selected route, model and
                            // credential: Core waits for the cooldown and
                            // retries the same logical request instead of
                            // silently switching model or key.
                            if route_failure_stops_fallback(category) {
                                break 'routes;
                            }
                            if attempt_id > retry.max_attempts {
                                break 'routes;
                            }
                            if route_attempt + 1 >= retry.max_attempts_per_route {
                                break;
                            }
                        }
                    }
                }
            }
            trace.set_result(RunResult::RouteExhausted);
            return Err(last_error.unwrap_or_else(|| {
                // Routes were empty: surface every per-candidate reject
                // reason so the configuration error explains itself.
                ProviderError::Config(crate::excluded_candidates_summary(&decision))
            }));
        }
        let runtime = self
            .plan_route(mode, request, RuntimeLimits::default())
            .map_err(|error| ProviderError::Config(error.to_string()))?;
        let route = match route_pin {
            Some(route_pin)
                if runtime.decision().selected_route.as_deref() == Some(route_pin)
                    || runtime
                        .decision()
                        .fallback_chain
                        .iter()
                        .any(|route| route == route_pin) =>
            {
                route_pin
            }
            Some(_) => return Err(ProviderError::Config("pinned_route_not_eligible".into())),
            None => runtime
                .decision()
                .selected_route
                .as_deref()
                .ok_or_else(|| ProviderError::Config("routing policy selected no route".into()))?,
        };
        let effective_model = (route == self.default_route || route_pin == Some(route))
            .then_some(model)
            .flatten();
        if let Some(preflight) = &self.route_preflight {
            preflight
                .check_for_request_async(
                    route,
                    effective_model,
                    !tools.is_empty(),
                    current_time_ms(),
                )
                .await?;
        }
        let prepared = if let Some(hook) = hook {
            let capabilities = self.route_capability_snapshot(route, effective_model)?;
            hook.prepare(&capabilities, messages, tools).await?
        } else {
            PreparedRouteAttempt {
                messages: messages.to_vec(),
                tools: tools.to_vec(),
                structured_output: None,
            }
        };
        if options.strict_single_attempt && prepared.structured_output.is_some() {
            return Err(ProviderError::Config(
                "strict_model_budget_strategy_unavailable".into(),
            ));
        }
        let result = match prepared.structured_output.as_ref() {
            Some(contract) => {
                self.structured_chat_once(route, effective_model, &prepared.messages, contract)
                    .await?
            }
            None => {
                self.dispatch_chat_with_options(
                    route,
                    effective_model,
                    &prepared.messages,
                    &prepared.tools,
                    options,
                )
                .await?
            }
        };
        if let Some(preflight) = &self.route_preflight {
            preflight
                .observe_success_async(route, effective_model, &result, current_time_ms())
                .await;
        }
        Ok(PolicyChatResult {
            dispatched_model: self.resolve_model_name(route, effective_model)?,
            selected_route: route.to_owned(),
            fallback_chain: if request.allow_fallback && route_pin.is_none() {
                runtime.decision().fallback_chain.clone()
            } else {
                Vec::new()
            },
            result,
            decision: None,
            snapshot_hash: None,
            attempt_trace: None,
        })
    }

    /// Plans a route using the bounded routing contract (`routing_policy` /
    /// `routing_runtime`) instead of trusting a caller-supplied route name.
    /// This is the real entry point for policy-governed selection: mode
    /// (local-first/balanced/cloud-research/offline), capability/cost/
    /// latency/privacy filtering, and visible fallback are all decided by
    /// `RoutingRuntime::plan`, not by ad hoc string checks in this crate.
    pub fn plan_route(
        &self,
        mode: RoutingMode,
        request: &RoutingRequest,
        limits: RuntimeLimits,
    ) -> Result<RoutingRuntime, RuntimeError> {
        let candidates = self.route_candidates_for_request(request);
        RoutingRuntime::plan(mode, request, &candidates, limits)
    }

    /// Freezes eligible route candidates and policy inputs at the supplied time.
    pub fn route_policy_snapshot(
        &self,
        request: &RoutingRequest,
        now_ms: u64,
    ) -> Result<RoutePolicySnapshot, SnapshotError> {
        self.route_policy_snapshot_with_model(request, None, now_ms)
    }

    fn route_policy_snapshot_with_model(
        &self,
        request: &RoutingRequest,
        model_override: Option<&str>,
        now_ms: u64,
    ) -> Result<RoutePolicySnapshot, SnapshotError> {
        let candidates =
            self.route_candidates_for_request(request)
                .into_iter()
                .map(|candidate| {
                    let apply_override = candidate.route_id == self.default_route
                        || request.preferred_route.as_deref() == Some(candidate.route_id.as_str());
                    let model = if apply_override {
                        model_override
                            .map(str::trim)
                            .filter(|model| !model.is_empty())
                            .unwrap_or(&candidate.model)
                            .to_owned()
                    } else {
                        candidate.model
                    };
                    let execution_class = if self
                        .routes
                        .get(&candidate.route_id)
                        .is_some_and(|provider| provider.kind() == ProviderKind::Local)
                    {
                        ExecutionClass::Local
                    } else {
                        ExecutionClass::Cloud
                    };
                    let image_output = self
                        .routes
                        .get(&candidate.route_id)
                        .and_then(|provider| provider.image_output_capability())
                        .filter(crate::provider_contract::ImageOutputCapability::validate);
                    CandidateEntry {
                        route_id: candidate.route_id,
                        model,
                        capabilities: CapabilityMetadata {
                            schema_version: "capability-metadata-v1".into(),
                            provider_version: "gateway".into(),
                            capability_epoch: 1,
                            tool_calling: true,
                            structured_output: true,
                            context_limit: None,
                            streaming: true,
                            vision: false,
                            image_output,
                            execution_class,
                            privacy_boundary: crate::provider_contract::PrivacyClass::Internal,
                        },
                        initial_health:
                            crate::provider_contract::CandidateHealthSnapshot::unknown_at(now_ms),
                        cost_micros_per_1k_tokens: candidate.cost_micros_per_1k_tokens,
                        p95_latency_ms: candidate.p95_latency_ms,
                        privacy: crate::provider_contract::PrivacyClass::Internal,
                        fallback_rank: candidate.fallback_rank,
                    }
                })
                .collect();
        let preference = crate::provider_contract::UserPreference {
            preferred_order: request.preferred_route.clone().into_iter().collect(),
            avoid: Vec::new(),
        };
        RoutePolicySnapshot::new_at(
            format!("run-{now_ms}"),
            candidates,
            PolicyHashes::from_canonical_json(
                b"routing-v1",
                b"approval-v1",
                b"tools-v1",
                b"sandbox-v1",
                b"retry-v1",
            ),
            preference,
            None,
            now_ms,
        )
    }

    /// Returns the exact immutable routing snapshot commitment used by the
    /// policy dispatch path. Core calls this immediately before committing a
    /// model-request envelope and passes the same request to dispatch.
    /// Computes a provenance digest for the selected route snapshot.
    pub fn provenance_route_snapshot_hash(
        &self,
        request: &RoutingRequest,
    ) -> Result<String, ProviderError> {
        self.provenance_route_snapshot_hash_with_model(request, None)
    }

    /// Computes a provenance digest including an optional model override.
    pub fn provenance_route_snapshot_hash_with_model(
        &self,
        request: &RoutingRequest,
        model: Option<&str>,
    ) -> Result<String, ProviderError> {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        self.route_policy_snapshot_with_model(request, model, now_ms)
            .map_err(|error| ProviderError::Config(error.to_string()))?
            .round_trip_hash()
            .map_err(|error| ProviderError::Config(error.to_string()))
    }

    /// Streams a chat completion using a route chosen by the routing policy
    /// contract for the given mode, rather than a route name specified
    /// directly by the caller.
    pub fn stream_chat_with_policy(
        &self,
        mode: RoutingMode,
        request: &RoutingRequest,
        messages: &[ChatMessage],
    ) -> Result<TokenStream, ProviderError> {
        let mut runtime = self
            .plan_route(mode, request, RuntimeLimits::default())
            .map_err(|error| ProviderError::Config(error.to_string()))?;
        runtime
            .start()
            .map_err(|error| ProviderError::Config(error.to_string()))?;
        let route =
            runtime.decision().selected_route.clone().ok_or_else(|| {
                ProviderError::Config("routing policy selected no route".to_string())
            })?;
        self.stream_chat_for_route(&route, messages)
    }

    /// Builds routing-policy candidates from the configured routes.
    ///
    /// Only fields with a real, non-fabricated source in this crate are
    /// populated:
    /// - `route_id` / `model`: the configured route name and the
    ///   provider's model name.
    /// - `cost_micros_per_1k_tokens`: reuses the existing `:free` model-tier
    ///   convention (0 for free-tier models, 1 for paid) as a coarse cost
    ///   proxy, since no richer per-route billing metadata exists yet.
    /// - `available`: routes only enter `self.routes` after
    ///   `build_provider` succeeds (which itself requires a non-empty API
    ///   key for non-mock providers), so every route present is available.
    ///
    /// Two dimensions are intentionally left as neutral no-ops rather than
    /// invented: `p95_latency_ms` is always `0` (no latency telemetry is
    /// collected per route today) and `privacy` is always
    /// `PrivacyClass::Internal` (this crate has no per-route privacy
    /// classification and no local/on-device provider implementation, so
    /// `Public`/`Sensitive`/`Restricted` cannot be assigned meaningfully).
    /// `RoutingMode::LocalFirst`/`Offline` still work because
    /// `routing_runtime` classifies "local" routes by route id / model name
    /// substring, independent of this candidate metadata.
    #[cfg(test)]
    fn route_candidates(&self) -> Vec<RouteCandidate> {
        self.route_candidates_filtered(false)
    }

    fn route_candidates_for_request(&self, request: &RoutingRequest) -> Vec<RouteCandidate> {
        self.route_candidates_filtered(
            request.preferred_route.as_deref() == Some("hive")
                || request.preferred_route.as_deref() == Some("hive_fallback"),
        )
    }

    fn route_candidates_filtered(&self, hive_only: bool) -> Vec<RouteCandidate> {
        let mut route_ids: Vec<&String> = self
            .routes
            .keys()
            .filter(|route_id| {
                let is_hive = route_id.as_str() == "hive" || route_id.as_str() == "hive_fallback";
                if hive_only {
                    is_hive
                } else {
                    !is_hive || self.default_route == route_id.as_str()
                }
            })
            .collect();
        route_ids.sort();
        let now_ms = current_time_ms();
        let requires_verified_free = !hive_only
            && self
                .route_preflight
                .as_ref()
                .is_some_and(|preflight| preflight.requires_verified_free_route());
        let prefers_verified_free = !hive_only
            && self
                .route_preflight
                .as_ref()
                .is_some_and(|preflight| preflight.prefers_verified_free_routes());
        route_ids
            .into_iter()
            .filter_map(|route_id| {
                let provider = &self.routes[route_id];
                let model = provider.model_name().to_string();
                let verified_free = self.route_preflight.as_ref().is_some_and(|preflight| {
                    preflight.is_verified_free_route(route_id, &model, now_ms)
                });
                if requires_verified_free && !verified_free {
                    return None;
                }
                let cost_micros_per_1k_tokens = if prefers_verified_free {
                    if verified_free {
                        0
                    } else {
                        1
                    }
                } else if crate::config::is_free_tier_model(&model) {
                    0
                } else {
                    1
                };
                let mut capabilities = vec!["chat".to_string()];
                if provider
                    .image_output_capability()
                    .is_some_and(|capability| capability.validate())
                {
                    capabilities.push("image_output".to_string());
                }
                let fallback_rank = if route_id.as_str() == "hive_fallback" {
                    1
                } else {
                    0
                };
                Some(RouteCandidate {
                    route_id: route_id.clone(),
                    model,
                    capabilities,
                    cost_micros_per_1k_tokens,
                    p95_latency_ms: 0,
                    privacy: PrivacyClass::Internal,
                    available: true,
                    fallback_rank,
                })
            })
            .collect()
    }

    fn provider_for_route(&self, route: &str) -> Result<&Arc<dyn ModelProvider>, ProviderError> {
        self.routes
            .get(route)
            .ok_or_else(|| ProviderError::Config(format!("unknown model route: {route}")))
    }
}

/// Test helper — builds a gateway backed by `MockProvider`.
pub fn mock_gateway(chunks: Vec<String>) -> ModelGateway {
    ModelGateway::from_provider(Arc::new(MockProvider::new("mock-model", chunks)))
}

/// Minimum post-completion interval for free LiteRouter calls on Hive routes.
pub const HIVE_LITEROUTER_FREE_REQUEST_GAP: Duration = Duration::from_millis(7_500);

fn build_provider(
    name: &str,
    route: &ModelRouteConfig,
) -> Result<Arc<dyn ModelProvider>, ProviderError> {
    match route.provider {
        ProviderKind::LiteRouter => {
            let provider = LiteRouterProvider::with_pacing_and_model_limits(
                route.literouter.clone(),
                RetryPolicy::from_env(),
                route.request_pacing,
                route.model_rate_limits.clone(),
            )?;
            let provider = if matches!(name, "hive" | "hive_fallback") {
                provider.with_hive_free_retry_gap(HIVE_LITEROUTER_FREE_REQUEST_GAP)
            } else {
                provider
            };
            Ok(Arc::new(provider))
        }
        ProviderKind::OpenAICompatible => Ok(Arc::new(
            OpenAICompatibleProvider::with_pacing_and_model_limits(
                route.literouter.clone(),
                RetryPolicy::from_env(),
                route.request_pacing,
                route.model_rate_limits.clone(),
            )?,
        )),
        ProviderKind::OpenAIResponses => Ok(Arc::new(
            OpenAIResponsesProvider::with_pacing_and_model_limits(
                route.literouter.clone(),
                RetryPolicy::from_env(),
                route.request_pacing,
                route.model_rate_limits.clone(),
            )?,
        )),
        ProviderKind::Ollama => Ok(Arc::new(OllamaProvider::with_pacing_and_model_limits(
            route.literouter.clone(),
            route.request_pacing,
            route.model_rate_limits.clone(),
        )?)),
        ProviderKind::Local => {
            LocalProvider::validate_loopback(&route.literouter.base_url)?;
            let provider = if route.literouter.api_key.is_empty() {
                LocalProvider::with_benchmark_tool_capabilities(
                    route.literouter.clone(),
                    route.local_tool_capabilities.clone(),
                )?
            } else {
                LocalProvider::with_tool_capabilities(
                    route.literouter.clone(),
                    route.local_tool_capabilities.clone(),
                )?
            };
            Ok(Arc::new(provider))
        }
        ProviderKind::Mock => Ok(Arc::new(MockProvider::new(
            route.literouter.model.clone(),
            vec![],
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    #[test]
    fn rate_limit_keeps_the_selected_route_and_credential() {
        assert!(route_failure_stops_fallback(FailureCategory::RateLimited));
        assert!(route_failure_stops_fallback(
            FailureCategory::InvalidRequest
        ));
        assert!(!route_failure_stops_fallback(FailureCategory::ServerError));
        assert!(!route_failure_stops_fallback(FailureCategory::Timeout));
    }

    #[test]
    fn shared_catalog_preserves_rout_availability_and_tier_hints() {
        let route = ModelGatewayConfig::build_profile_route(
            "test-key".into(),
            Some("rout"),
            None,
            String::new(),
        );
        let data = serde_json::json!({"data": [
            {"id":"free", "token_multiplier":0, "endpoints":["v1/chat/completions"]},
            {"id":"paid","token_multiplier":1},
            {"id":"disabled","is_available":false},
            {"id":"image","endpoints":["v1/images/generations"]}
        ]});
        let catalog = normalize_hosted_catalog(
            &route,
            serde_json::from_value(data).expect("catalog fixture"),
        )
        .expect("catalog");
        assert_eq!(catalog.len(), 2);
        assert_eq!(catalog[0].entry.id, "free");
        assert!(catalog[0].free_hint);
        assert!(!catalog[1].free_hint);
    }

    #[test]
    fn catalog_image_input_requires_explicit_consistent_model_metadata() {
        use ModelImageInputProvenance as Provenance;
        use ModelImageInputState as State;
        let route = ModelGatewayConfig::build_profile_route(
            "test-key".into(),
            Some("rout"),
            None,
            "vision-model".into(),
        );
        let data = serde_json::json!({"data": [
            {"id":"vision-model","input_modalities":["text","image"]},
            {"id":"architecture-image","architecture":{"input_modalities":["text","image"]}},
            {"id":"modality-image","architecture":{"modality":"text+image->text"}},
            {"id":"image-output","architecture":{"modality":"text->image"}},
            {"id":"text-only","input_modalities":["text"]},
            {"id":"missing"},
            {"id":"malformed","input_modalities":"text+image"},
            {"id":"conflict","input_modalities":["text","image"],"architecture":{"modality":"text->text"}},
            {"id":"agree","input_modalities":["text","image"],"architecture":{"input_modalities":["image","text"],"modality":"text+image->text"}},
            {"id":"too-many","input_modalities": vec!["image"; 17]},
            {"id":"duplicate","input_modalities":["text","image"]},
            {"id":"duplicate","input_modalities":["text"]}
        ]});
        let catalog =
            normalize_hosted_catalog(&route, serde_json::from_value(data).unwrap()).unwrap();
        let capability = |id: &str| {
            catalog
                .iter()
                .find(|item| item.entry.id == id)
                .unwrap()
                .image_input
        };
        assert_eq!(
            capability("vision-model"),
            ModelImageInputCapability::new(State::Supported, Provenance::CatalogInputModalities)
        );
        assert_eq!(
            capability("architecture-image"),
            ModelImageInputCapability::new(
                State::Supported,
                Provenance::CatalogArchitectureInputModalities
            )
        );
        assert_eq!(
            capability("modality-image"),
            ModelImageInputCapability::new(
                State::Supported,
                Provenance::CatalogArchitectureModality
            )
        );
        assert_eq!(capability("image-output").state, State::Unsupported);
        assert_eq!(capability("text-only").state, State::Unsupported);
        assert_eq!(
            capability("missing"),
            ModelImageInputCapability::unknown(Provenance::CatalogMissing)
        );
        assert_eq!(
            capability("malformed"),
            ModelImageInputCapability::unknown(Provenance::CatalogInvalid)
        );
        assert_eq!(
            capability("too-many"),
            ModelImageInputCapability::unknown(Provenance::CatalogInvalid)
        );
        assert_eq!(
            capability("conflict"),
            ModelImageInputCapability::unknown(Provenance::CatalogConflict)
        );
        assert_eq!(
            capability("agree"),
            ModelImageInputCapability::new(State::Supported, Provenance::CatalogConsistentMetadata)
        );
        assert_eq!(
            capability("duplicate"),
            ModelImageInputCapability::unknown(Provenance::DuplicateModelConflict)
        );
        assert!(confirmed_catalog_image_input(&route, "vision-model", &catalog).is_ok());
        // A different positive model, name substring, or case change is not
        // authority to send an image to the selected model.
        assert!(confirmed_catalog_image_input(&route, "architecture-image", &catalog).is_err());
        assert!(confirmed_catalog_image_input(&route, "Vision-Model", &catalog).is_err());
        let unknown = ModelGatewayConfig::build_profile_route(
            "test-key".into(),
            Some("rout"),
            None,
            "missing".into(),
        );
        assert!(confirmed_catalog_image_input(&unknown, "missing", &catalog).is_err());
    }

    #[test]
    fn input_image_gate_only_admits_adapters_with_a_verified_image_wire_shape() {
        for provider in [
            ProviderKind::LiteRouter,
            ProviderKind::OpenAICompatible,
            ProviderKind::OpenAIResponses,
        ] {
            assert!(chat_image_wire_supported(provider));
            assert!(normalize_catalog_image_input(
                provider,
                &serde_json::json!(["text", "image"]),
                &serde_json::Value::Null,
            )
            .is_supported());
        }
        for provider in [
            ProviderKind::Ollama,
            ProviderKind::Local,
            ProviderKind::Mock,
        ] {
            assert!(!chat_image_wire_supported(provider));
            let capability = normalize_catalog_image_input(
                provider,
                &serde_json::json!(["text", "image"]),
                &serde_json::Value::Null,
            );
            assert_eq!(capability.state, ModelImageInputState::Unsupported);
            assert_eq!(
                capability.provenance,
                ModelImageInputProvenance::AdapterUnsupported
            );
        }
    }

    #[test]
    fn legacy_catalog_projection_without_image_metadata_remains_unknown() {
        let legacy: ModelCatalogItem = serde_json::from_value(serde_json::json!({
            "id": "legacy", "context_tokens": null, "max_output_tokens": null, "free_hint": false
        }))
        .unwrap();
        assert_eq!(legacy.image_input, ModelImageInputCapability::default());
        let projection = serde_json::to_value(legacy).unwrap();
        assert_eq!(projection["image_input"]["state"], "unknown");
        assert_eq!(projection["image_input"]["provenance"], "catalog_missing");
    }

    #[test]
    fn bounded_call_route_pin_is_exact_and_must_be_eligible() {
        let fallbacks = vec!["local-2".to_owned(), "local-3".to_owned()];
        assert_eq!(
            policy_route_order(Some("local-1"), &fallbacks, true, Some("local-2")),
            Ok(vec!["local-2".to_owned()]),
        );
        assert_eq!(
            policy_route_order(Some("local-1"), &fallbacks, false, None),
            Ok(vec!["local-1".to_owned()]),
        );
        assert_eq!(
            policy_route_order(Some("local-1"), &fallbacks, true, Some("cloud-1")),
            Err("pinned_route_not_eligible"),
        );
    }

    #[tokio::test]
    async fn chat_only_provider_reports_typed_image_unsupported() {
        let gateway = mock_gateway(vec![]);
        let route = gateway.default_route_id().to_owned();
        assert!(gateway
            .image_output_capability_for_route(&route)
            .expect("valid route")
            .is_none());
        let request = ImageProviderRequest {
            model: "mock-image".into(),
            operation: ImageOutputOperation::Generate,
            prompt: "a blue square".into(),
            width: 64,
            height: 64,
            count: 1,
            mime_type: "image/png".into(),
            required_privacy: PrivacyClass::Restricted,
            allow_cloud: false,
            input_images: Vec::new(),
            mask_image: None,
        };
        let error = match gateway.generate_image_for_route(&route, request).await {
            Err(error) => error,
            Ok(_) => panic!("mock provider unexpectedly generated images"),
        };
        assert!(error.to_string().contains("image_output_unsupported"));
    }

    fn pricing_detail(id: &str, pricing: &[(&str, &str)]) -> OpenRouterModelDetail {
        OpenRouterModelDetail {
            id: id.to_string(),
            pricing: pricing
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
        }
    }

    #[test]
    fn openrouter_pricing_requires_exact_zero_for_every_declared_dimension() {
        let zero = normalize_openrouter_model_pricing(
            pricing_detail(
                "author/model:free",
                &[
                    ("prompt", "0"),
                    ("completion", "0.000"),
                    ("request", "0"),
                    ("image", "0.0"),
                ],
            ),
            "author/model:free",
        )
        .expect("valid zero pricing");
        assert!(zero.all_dimensions_zero);
        assert_eq!(zero.source_hash.len(), 64);

        let paid = normalize_openrouter_model_pricing(
            pricing_detail(
                "author/model:free",
                &[("prompt", "0"), ("completion", "0"), ("request", "0.1")],
            ),
            "author/model:free",
        )
        .expect("valid paid dimension");
        assert!(!paid.all_dimensions_zero);
    }

    #[test]
    fn openrouter_pricing_rejects_missing_dimensions_identity_drift_and_bad_decimals() {
        assert!(normalize_openrouter_model_pricing(
            pricing_detail("author/model", &[("prompt", "0"), ("completion", "0")]),
            "author/model",
        )
        .is_err());
        assert!(normalize_openrouter_model_pricing(
            pricing_detail(
                "author/other",
                &[("prompt", "0"), ("completion", "0"), ("request", "0")],
            ),
            "author/model",
        )
        .is_err());
        for invalid in ["-0", "+0", "0e0", "NaN", "1.2.3", ".0", "0."] {
            assert!(normalize_openrouter_model_pricing(
                pricing_detail(
                    "author/model",
                    &[("prompt", invalid), ("completion", "0"), ("request", "0")],
                ),
                "author/model",
            )
            .is_err());
        }
    }

    #[test]
    fn builds_openai_compatible_route_as_distinct_provider() {
        let config = ModelGatewayConfig {
            default_route: "openai".to_string(),
            routes: HashMap::from([(
                "openai".to_string(),
                ModelRouteConfig::openai_compatible(
                    "sk-test",
                    "https://api.openai.com/v1",
                    "gpt-4o-mini",
                ),
            )]),
        };

        let gateway = ModelGateway::from_config(&config).expect("gateway");
        assert_eq!(
            gateway.route_provider_kind("openai").expect("route"),
            ProviderKind::OpenAICompatible
        );
    }

    fn policy_request() -> RoutingRequest {
        RoutingRequest {
            required_capabilities: vec!["chat".to_string()],
            max_cost_micros_per_1k_tokens: None,
            max_latency_ms: None,
            required_privacy: PrivacyClass::Internal,
            allow_fallback: true,
            preferred_route: None,
            task_class: None,
            offline: false,
            allow_cloud: true,
            estimated_input_tokens: 0,
            quality_delta: 0.05,
        }
    }

    struct FreeEvidencePreflight {
        strict: bool,
    }

    impl RoutePreflight for FreeEvidencePreflight {
        fn check(
            &self,
            _route: &str,
            _model: Option<&str>,
            _now_ms: u64,
        ) -> Result<(), ProviderError> {
            Ok(())
        }

        fn requires_verified_free_route(&self) -> bool {
            self.strict
        }

        fn prefers_verified_free_routes(&self) -> bool {
            !self.strict
        }

        fn is_verified_free_route(&self, route: &str, _model: &str, _now_ms: u64) -> bool {
            route == "confirmed"
        }
    }

    #[test]
    fn free_only_filters_unverified_candidates_and_prefer_free_ranks_only_evidence() {
        let routes = vec![
            ("advertised", "author/model:free"),
            ("confirmed", "author/model"),
            ("paid", "author/paid"),
        ];
        let prefer_free = gateway_with_routes(routes.clone())
            .with_route_preflight(Arc::new(FreeEvidencePreflight { strict: false }));
        let candidates = prefer_free.route_candidates();
        let by_route: HashMap<_, _> = candidates
            .iter()
            .map(|candidate| {
                (
                    candidate.route_id.as_str(),
                    candidate.cost_micros_per_1k_tokens,
                )
            })
            .collect();
        assert_eq!(by_route.get("confirmed"), Some(&0));
        assert_eq!(by_route.get("advertised"), Some(&1));

        let free_only = gateway_with_routes(routes)
            .with_route_preflight(Arc::new(FreeEvidencePreflight { strict: true }));
        let candidates = free_only.route_candidates();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].route_id, "confirmed");
    }

    fn gateway_with_routes(routes: Vec<(&str, &str)>) -> ModelGateway {
        let default_route = routes
            .iter()
            .find(|(route_id, _)| *route_id == "local")
            .or_else(|| routes.first())
            .map(|(route_id, _)| *route_id)
            .expect("at least one route exists");
        let routes = routes
            .into_iter()
            .map(|(route_id, model)| {
                (
                    route_id.to_string(),
                    Arc::new(MockProvider::new(model, vec![format!("{route_id}-chunk")]))
                        as Arc<dyn ModelProvider>,
                )
            })
            .collect();
        ModelGateway::from_routes(default_route, routes).expect("default route exists")
    }

    struct RejectingPreflight;

    impl RoutePreflight for RejectingPreflight {
        fn check(
            &self,
            _route: &str,
            _model: Option<&str>,
            _now_ms: u64,
        ) -> Result<(), ProviderError> {
            Err(ProviderError::Config("preflight_rejected".into()))
        }
    }

    struct RecordingRouteHook(std::sync::Mutex<Vec<String>>);

    impl RouteAttemptHook for RecordingRouteHook {
        fn prepare<'a>(
            &'a self,
            capabilities: &'a ProviderCapabilitySnapshot,
            messages: &'a [ChatMessage],
            tools: &'a [ToolSpec],
        ) -> Pin<Box<dyn Future<Output = Result<PreparedRouteAttempt, ProviderError>> + Send + 'a>>
        {
            Box::pin(async move {
                self.0
                    .lock()
                    .map_err(|_| ProviderError::Config("hook_lock_poisoned".into()))?
                    .push(capabilities.route_id.clone());
                Ok(PreparedRouteAttempt {
                    messages: messages.to_vec(),
                    tools: tools.to_vec(),
                    structured_output: None,
                })
            })
        }
    }

    #[tokio::test]
    async fn gateway_runs_route_preflight_before_provider_dispatch() {
        let gateway = gateway_with_routes(vec![("local", "local-model")])
            .with_route_preflight(Arc::new(RejectingPreflight));
        let error = gateway
            .chat_with_tools_with_policy_and_route(
                RoutingMode::Balanced,
                &policy_request(),
                None,
                &[ChatMessage::text(crate::providers::ChatRole::User, "hello")],
                &[],
            )
            .await
            .expect_err("preflight must reject before provider dispatch");
        assert!(matches!(error, ProviderError::Config(code) if code == "preflight_rejected"));
    }

    #[tokio::test]
    async fn route_hook_runs_after_selection_and_before_dispatch() {
        let gateway = gateway_with_routes(vec![("local", "local-model")]);
        let hook = RecordingRouteHook(std::sync::Mutex::new(Vec::new()));
        let result = gateway
            .chat_with_tools_with_policy_and_route_hook(
                RoutingMode::Balanced,
                &policy_request(),
                None,
                &[ChatMessage::text(crate::providers::ChatRole::User, "hello")],
                &[],
                Some(&hook),
            )
            .await
            .expect("dispatch after hook");
        assert_eq!(result.selected_route, "local");
        assert_eq!(
            *hook.0.lock().expect("hook calls"),
            vec!["local".to_owned()]
        );
    }

    struct ToolCallAwarePreflight;

    impl RoutePreflight for ToolCallAwarePreflight {
        fn check(
            &self,
            _route: &str,
            _model: Option<&str>,
            _now_ms: u64,
        ) -> Result<(), ProviderError> {
            Err(ProviderError::Config(
                "request_requirements_not_forwarded".into(),
            ))
        }

        fn check_for_request(
            &self,
            _route: &str,
            _model: Option<&str>,
            requires_tool_calls: bool,
            _now_ms: u64,
        ) -> Result<(), ProviderError> {
            if requires_tool_calls {
                Ok(())
            } else {
                Err(ProviderError::Config(
                    "tool_call_requirement_missing".into(),
                ))
            }
        }
    }

    #[tokio::test]
    async fn gateway_forwards_tool_call_requirement_to_route_preflight() {
        let gateway = gateway_with_routes(vec![("local", "local-model")])
            .with_route_preflight(Arc::new(ToolCallAwarePreflight));
        let tools = [ToolSpec::function(
            "example",
            "example tool",
            serde_json::json!({"type":"object","properties":{}}),
        )];
        let result = gateway
            .chat_with_tools_with_policy_and_route(
                RoutingMode::Balanced,
                &policy_request(),
                None,
                &[ChatMessage::text(crate::providers::ChatRole::User, "hello")],
                &tools,
            )
            .await
            .expect("tool requirement should reach preflight");
        assert_eq!(result.selected_route, "local");
    }

    #[test]
    fn policy_snapshot_uses_selected_model_for_default_route() {
        let gateway = gateway_with_routes(vec![("local", "")]);

        let snapshot = gateway
            .route_policy_snapshot_with_model(&policy_request(), Some("provider-model"), 1)
            .expect("selected model should make the snapshot valid");

        assert_eq!(snapshot.candidates[0].model, "provider-model");
        assert_eq!(
            snapshot.candidates[0].initial_health.status,
            HealthStatus::Unknown
        );
    }

    #[test]
    fn route_capabilities_are_adapter_declared_and_model_bound() {
        let gateway = gateway_with_routes(vec![("local", "configured-model")]);
        let snapshot = gateway
            .route_capability_snapshot("local", Some("selected-model"))
            .expect("adapter capability snapshot");
        assert_eq!(snapshot.model_id, "selected-model");
        assert_eq!(snapshot.provider_kind, "mock");
        assert!(snapshot.tool_calling);
        assert!(snapshot.structured_output);
        assert_eq!(snapshot.context_limit, None);
        assert!(snapshot.canonical_hash().is_ok());
    }

    #[test]
    fn policy_snapshot_reports_empty_model_as_model_error() {
        let gateway = gateway_with_routes(vec![("local", "")]);

        let error = gateway
            .route_policy_snapshot(&policy_request(), 1)
            .expect_err("empty configured model must be rejected");

        assert_eq!(
            error.to_string(),
            "invalid model name: model is empty or too long"
        );
    }

    #[test]
    fn local_first_plan_route_picks_local_provider_when_available() {
        let gateway = gateway_with_routes(vec![("local", "local-model"), ("cloud", "cloud-model")]);
        let runtime = gateway
            .plan_route(
                RoutingMode::LocalFirst,
                &policy_request(),
                RuntimeLimits::default(),
            )
            .expect("plan");
        assert_eq!(runtime.decision().selected_route.as_deref(), Some("local"));
        assert!(runtime.telemetry().fallback.is_none());
    }

    #[tokio::test]
    async fn local_first_falls_back_to_cloud_when_no_local_route_exists() {
        let gateway = gateway_with_routes(vec![("cloud", "cloud-model")]);
        let mut stream = gateway
            .stream_chat_with_policy(RoutingMode::LocalFirst, &policy_request(), &[])
            .expect("policy-selected stream");
        let first = stream.next().await.expect("chunk").expect("ok");
        assert_eq!(first, ChatStreamItem::Delta("cloud-chunk".to_string()));

        // Re-plan directly to inspect the visible fallback telemetry.
        let runtime = gateway
            .plan_route(
                RoutingMode::LocalFirst,
                &policy_request(),
                RuntimeLimits::default(),
            )
            .expect("plan");
        assert_eq!(runtime.decision().selected_route.as_deref(), Some("cloud"));
        assert_eq!(
            runtime
                .telemetry()
                .fallback
                .as_ref()
                .map(|notice| notice.reason.as_str()),
            Some("local_route_unavailable")
        );
    }

    #[test]
    fn policy_denies_route_when_no_candidate_satisfies_required_capability() {
        let gateway = gateway_with_routes(vec![("local", "local-model"), ("cloud", "cloud-model")]);
        let request = RoutingRequest {
            required_capabilities: vec!["vision".to_string()],
            max_cost_micros_per_1k_tokens: None,
            max_latency_ms: None,
            required_privacy: PrivacyClass::Internal,
            allow_fallback: true,
            preferred_route: None,
            task_class: None,
            offline: false,
            allow_cloud: true,
            estimated_input_tokens: 0,
            quality_delta: 0.05,
        };
        let runtime = gateway
            .plan_route(RoutingMode::Balanced, &request, RuntimeLimits::default())
            .expect("plan runs even when denied");
        assert_eq!(runtime.decision().selected_route, None);

        let result = gateway.stream_chat_with_policy(RoutingMode::Balanced, &request, &[]);
        assert!(matches!(result, Err(ProviderError::Config(_))));
    }

    #[tokio::test]
    async fn policy_chat_does_not_leak_default_route_model_override_to_alternate_route() {
        struct RecordingProvider {
            model: String,
            seen_model: std::sync::Arc<std::sync::Mutex<Option<Option<String>>>>,
        }

        impl ModelProvider for RecordingProvider {
            fn kind(&self) -> ProviderKind {
                ProviderKind::LiteRouter
            }

            fn model_name(&self) -> &str {
                &self.model
            }

            fn base_url(&self) -> &str {
                "https://api.literouter.com/v1"
            }

            fn stream_chat(&self, _messages: &[ChatMessage]) -> crate::providers::TokenStream {
                Box::pin(futures_util::stream::empty())
            }

            fn chat_with_tools(
                &self,
                model: Option<&str>,
                _messages: &[ChatMessage],
                tools: &[ToolSpec],
            ) -> crate::providers::ChatFuture {
                *self.seen_model.lock().expect("lock") = Some(model.map(str::to_owned));
                let content = if tools.is_empty() {
                    "ok"
                } else {
                    r#"{"complete":true}"#
                };
                Box::pin(async move {
                    Ok(ChatResult {
                        content: content.into(),
                        thinking: None,
                        tool_calls: Vec::new(),
                        usage: None,
                    })
                })
            }
        }

        let default_seen = std::sync::Arc::new(std::sync::Mutex::new(None));
        let hive_seen = std::sync::Arc::new(std::sync::Mutex::new(None));
        let mut routes: HashMap<String, Arc<dyn ModelProvider>> = HashMap::new();
        routes.insert(
            "default".into(),
            Arc::new(RecordingProvider {
                model: "openai/gpt-6-luna".into(),
                seen_model: default_seen.clone(),
            }),
        );
        routes.insert(
            "hive".into(),
            Arc::new(RecordingProvider {
                model: "llama-3.3-70b-instruct-turbo-free".into(),
                seen_model: hive_seen.clone(),
            }),
        );
        let gateway = ModelGateway::from_routes("default", routes).expect("gateway");
        let mut request = policy_request();
        request.preferred_route = Some("hive".into());

        let result = gateway
            .chat_with_tools_with_policy_and_route(
                RoutingMode::Balanced,
                &request,
                Some("openai/gpt-6-luna"),
                &[ChatMessage::text(crate::providers::ChatRole::User, "ping")],
                &[],
            )
            .await
            .expect("hive chat succeeds");

        assert_eq!(result.selected_route, "hive");
        assert_eq!(result.dispatched_model, "llama-3.3-70b-instruct-turbo-free");
        assert_eq!(*hive_seen.lock().expect("lock"), Some(None));
        assert_eq!(*default_seen.lock().expect("lock"), None);

        let contract = crate::structured_response::ResponseContract::new(
            "route-review",
            1,
            serde_json::json!({"type":"object","required":["complete"],"properties":{"complete":{"type":"boolean"}}}),
            crate::structured_response::ResponseStrategy::Auto,
        )
        .expect("contract");
        let review = gateway
            .structured_response(
                &result.selected_route,
                Some(&result.dispatched_model),
                &[],
                &contract,
            )
            .await
            .expect("review on the actual alternate route");
        assert_eq!(review.value["complete"], true);
        assert_eq!(
            *hive_seen.lock().expect("lock"),
            Some(Some("llama-3.3-70b-instruct-turbo-free".into()))
        );
        assert_eq!(*default_seen.lock().expect("lock"), None);
    }

    #[tokio::test]
    async fn hive_route_request_never_falls_back_to_global_routes_when_unconfigured() {
        let mut routes: HashMap<String, Arc<dyn ModelProvider>> = HashMap::new();
        routes.insert(
            "default".into(),
            Arc::new(MockProvider::new(
                "global-model:free",
                vec!["global".into()],
            )),
        );
        routes.insert(
            "rout".into(),
            Arc::new(MockProvider::new("rout-model:free", vec!["rout".into()])),
        );
        let gateway = ModelGateway::from_routes("default", routes).expect("gateway");
        let mut request = policy_request();
        request.allow_fallback = true;
        request.preferred_route = Some("hive".into());

        let outcome = gateway
            .chat_with_tools_with_policy_and_route(
                RoutingMode::Balanced,
                &request,
                None,
                &[ChatMessage::text(crate::providers::ChatRole::User, "ping")],
                &[],
            )
            .await;

        assert!(
            outcome.is_err(),
            "unconfigured hive must not dispatch to global routes"
        );
    }

    #[tokio::test]
    async fn hive_and_global_routes_stay_mutually_isolated_regardless_of_cost() {
        let mut routes: HashMap<String, Arc<dyn ModelProvider>> = HashMap::new();
        routes.insert(
            "default".into(),
            Arc::new(MockProvider::new(
                "global-paid-model",
                vec!["global".into()],
            )),
        );
        routes.insert(
            "hive".into(),
            Arc::new(MockProvider::new("hive-model:free", vec!["hive".into()])),
        );
        let gateway = ModelGateway::from_routes("default", routes).expect("gateway");

        // Regular chat request must not pick the isolated "hive" route even when hive is cheaper.
        let mut global_request = policy_request();
        global_request.allow_fallback = true;
        global_request.preferred_route = None;
        let global_result = gateway
            .chat_with_tools_with_policy_and_route(
                RoutingMode::Balanced,
                &global_request,
                None,
                &[ChatMessage::text(crate::providers::ChatRole::User, "ping")],
                &[],
            )
            .await
            .expect("global request succeeds");
        assert_eq!(global_result.selected_route, "default");
        assert!(global_result.fallback_chain.is_empty());

        // Hive request must stay strictly on "hive" with no global fallback chain.
        let mut hive_request = policy_request();
        hive_request.allow_fallback = true;
        hive_request.preferred_route = Some("hive".into());
        let hive_result = gateway
            .chat_with_tools_with_policy_and_route(
                RoutingMode::Balanced,
                &hive_request,
                None,
                &[ChatMessage::text(crate::providers::ChatRole::User, "ping")],
                &[],
            )
            .await
            .expect("hive request succeeds");
        assert_eq!(hive_result.selected_route, "hive");
        assert!(hive_result.fallback_chain.is_empty());
    }

    #[test]
    fn named_literouter_inspection_credentials_never_become_inference_routes() {
        let config = ModelGatewayConfig {
            default_route: "literouter".into(),
            routes: HashMap::from([
                (
                    "literouter".into(),
                    ModelRouteConfig::literouter(
                        "fixture-key",
                        "https://api.literouter.com/v1",
                        "fixture/model",
                    ),
                ),
                (
                    "literouter-key-other".into(),
                    ModelRouteConfig::literouter(
                        "fixture-other",
                        "https://api.literouter.com/v1",
                        "fixture/model",
                    ),
                ),
            ]),
        };
        let gateway = ModelGateway::from_config(&config).unwrap();
        assert_eq!(
            gateway.route_model_name("literouter").unwrap(),
            "fixture/model"
        );
        assert!(gateway.route_model_name("literouter-key-other").is_err());
        assert!(gateway
            .resolve_route(Some("literouter-key-other"), None)
            .is_err());
        assert!(!gateway
            .route_candidates()
            .iter()
            .any(|route| route.route_id == "literouter-key-other"));
        // The configuration remains available for exact account inspection.
        assert!(config.routes.contains_key("literouter-key-other"));
        let invalid = ModelGatewayConfig {
            default_route: "literouter-key-other".into(),
            ..config
        };
        assert!(ModelGateway::from_config(&invalid).is_err());
    }

    #[test]
    fn resolve_route_supports_provider_and_profile_keys() {
        let mut routes = HashMap::new();
        routes.insert(
            "default".to_string(),
            Arc::new(MockProvider::new("mock-default", vec!["ok".into()]))
                as Arc<dyn ModelProvider>,
        );
        routes.insert(
            "alt".to_string(),
            Arc::new(MockProvider::new("mock-alt", vec!["ok".into()])) as Arc<dyn ModelProvider>,
        );
        let mut gateway = ModelGateway::from_routes("default", routes).expect("valid routes");
        gateway
            .route_profiles
            .insert("alt".to_string(), Some(ProviderProfileId::OpenAi));
        assert_eq!(
            gateway.route_profile_id("alt"),
            Some(ProviderProfileId::OpenAi)
        );
        assert_eq!(gateway.route_profile_id("default"), None);
        assert_eq!(gateway.route_profile_id("missing"), None);
        assert!(gateway
            .route_reported_request_limits("missing", "test:free")
            .is_empty());
        assert!(gateway
            .route_reported_request_limits("alt", "test:free")
            .is_empty());

        assert_eq!(gateway.resolve_route(None, None).expect("empty"), None);
        assert_eq!(
            gateway
                .resolve_route(Some("mock"), None)
                .expect("default mock route"),
            Some("default".to_string())
        );
        assert_eq!(
            gateway
                .resolve_route_key(&ProviderRouteKey {
                    provider: "mock".to_string(),
                    profile_id: Some("openai".to_string()),
                })
                .expect("profile route"),
            "alt"
        );
        let err = gateway
            .resolve_route(Some("openai_compatible"), None)
            .expect_err("unconfigured provider fails");
        assert!(err.to_string().contains("provider_not_configured"));
    }

    #[tokio::test]
    async fn pinned_alternate_route_receives_session_model_override() {
        struct RecordingProvider {
            model: String,
            seen_models: Arc<std::sync::Mutex<Vec<Option<String>>>>,
        }

        impl ModelProvider for RecordingProvider {
            fn kind(&self) -> ProviderKind {
                ProviderKind::LiteRouter
            }

            fn model_name(&self) -> &str {
                &self.model
            }

            fn base_url(&self) -> &str {
                "https://api.literouter.com/v1"
            }

            fn stream_chat(&self, _messages: &[ChatMessage]) -> crate::providers::TokenStream {
                Box::pin(futures_util::stream::empty())
            }

            fn chat_with_tools(
                &self,
                model: Option<&str>,
                _messages: &[ChatMessage],
                _tools: &[ToolSpec],
            ) -> crate::providers::ChatFuture {
                self.seen_models
                    .lock()
                    .expect("lock")
                    .push(model.map(str::to_owned));
                Box::pin(async {
                    Ok(ChatResult {
                        content: "ok".into(),
                        thinking: None,
                        tool_calls: Vec::new(),
                        usage: None,
                    })
                })
            }
        }

        let seen_models = Arc::new(std::sync::Mutex::new(Vec::<Option<String>>::new()));
        let seen_default = Arc::new(std::sync::Mutex::new(Vec::<Option<String>>::new()));
        let mut routes = HashMap::new();
        routes.insert(
            "default".to_string(),
            Arc::new(RecordingProvider {
                model: "default-model".to_string(),
                seen_models: seen_default.clone(),
            }) as Arc<dyn ModelProvider>,
        );
        routes.insert(
            "alt".to_string(),
            Arc::new(RecordingProvider {
                model: "alt-default-model".to_string(),
                seen_models: seen_models.clone(),
            }) as Arc<dyn ModelProvider>,
        );
        let gateway = ModelGateway::from_routes("default", routes).expect("valid routes");

        let mut request = RoutingRequest {
            required_capabilities: vec!["chat".to_string()],
            max_cost_micros_per_1k_tokens: None,
            max_latency_ms: None,
            required_privacy: PrivacyClass::Internal,
            allow_fallback: false,
            preferred_route: Some("alt".into()),
            task_class: None,
            offline: false,
            allow_cloud: true,
            estimated_input_tokens: 0,
            quality_delta: 0.05,
        };
        request.preferred_route = Some("alt".into());
        let result = gateway
            .chat_with_tools_with_policy_and_route_hook_options(
                RoutingMode::Balanced,
                &request,
                Some("alt-session-model"),
                &[ChatMessage::text(crate::providers::ChatRole::User, "ping")],
                &[],
                None,
                ChatRequestOptions::default(),
                Some("alt"),
            )
            .await
            .expect("pinned route succeeds");

        assert_eq!(result.selected_route, "alt");
        assert_eq!(result.dispatched_model, "alt-session-model");
        assert_eq!(
            seen_models.lock().expect("lock").as_slice(),
            &[Some("alt-session-model".to_string())]
        );
        assert!(seen_default.lock().expect("lock").is_empty());
    }
}
