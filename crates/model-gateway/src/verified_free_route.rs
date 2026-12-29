//! Exact route restriction for an owner-authorized, verified-free chat run.
//! It grants no task admission; active-use pricing refresh keeps existing consent.
use super::{current_time_ms, ModelGateway, ProviderKind, ProviderProfileId, RoutePreflight};
use crate::providers::ProviderError;
use crate::tools::ChatResult;
use crate::ModelRouteConfig;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fmt, future::Future, pin::Pin, sync::Arc};

/// Core-owned asynchronous liveness check for a signed task's exact grant,
/// lineage and active gateway generation. No credentials enter this contract.
pub type VerifiedFreeRouteLiveness =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = bool> + Send + 'static>> + Send + Sync>;

/// Transport-private per-request fence; only a verified gateway can construct it.
#[derive(Clone)]
pub struct VerifiedFreeRouteFence {
    route: String,
    model: String,
    identity: String,
    original: Arc<dyn RoutePreflight>,
    liveness: Option<VerifiedFreeRouteLiveness>,
}

impl fmt::Debug for VerifiedFreeRouteFence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VerifiedFreeRouteFence")
    }
}

fn rejected() -> ProviderError {
    ProviderError::Config("verified_free_route_pin_rejected".into())
}

impl VerifiedFreeRouteFence {
    fn exact(&self, route: &str, model: Option<&str>, now_ms: u64) -> bool {
        self.exact_identity(route, model)
            && self
                .original
                .is_verified_free_route(&self.route, &self.model, now_ms)
    }

    fn exact_identity(&self, route: &str, model: Option<&str>) -> bool {
        route == self.route
            && model.is_none_or(|model| model == self.model)
            && self.original.verified_free_route_identity_matches(
                &self.route,
                &self.model,
                &self.identity,
            )
    }

    async fn require_live(&self) -> Result<(), ProviderError> {
        if let Some(check) = &self.liveness {
            if !tokio::time::timeout(std::time::Duration::from_secs(5), check())
                .await
                .unwrap_or(false)
            {
                return Err(ProviderError::Config(
                    "verified_free_task_authority_stale".into(),
                ));
            }
        }
        Ok(())
    }

    async fn refresh_if_stale(
        &self,
        route: &str,
        model: Option<&str>,
    ) -> Result<(), ProviderError> {
        if !self.exact_identity(route, model) {
            return Err(rejected());
        }
        self.require_live().await?;
        if !self.exact(route, model, current_time_ms()) {
            self.original
                .refresh_verified_free_route_async(&self.route, &self.model, &self.identity)
                .await?;
        }
        self.require_live().await?;
        self.require(route, model, current_time_ms())
    }

    /// Active-use refresh is allowed only by the original exact policy; final
    /// send still rechecks the fresh proof after completion.
    pub(crate) async fn check_send_async(&self, model: &str) -> Result<(), ProviderError> {
        self.refresh_if_stale(&self.route, Some(model)).await
    }

    /// Checks the exact resolved model immediately before any transport attempt.
    pub(crate) fn check_send(&self, model: &str) -> Result<(), ProviderError> {
        if self.exact(&self.route, Some(model), current_time_ms()) {
            Ok(())
        } else {
            Err(rejected())
        }
    }

    fn require(&self, route: &str, model: Option<&str>, now_ms: u64) -> Result<(), ProviderError> {
        if self.exact(route, model, now_ms) {
            Ok(())
        } else {
            Err(rejected())
        }
    }
}

impl RoutePreflight for VerifiedFreeRouteFence {
    fn check(&self, route: &str, model: Option<&str>, now_ms: u64) -> Result<(), ProviderError> {
        self.require(route, model, now_ms)?;
        // Signed work reaches the async preflight before polling a stream.
        // Do not call a potentially probing policy from a synchronous check
        // which cannot establish the signed task's current authority.
        if self.liveness.is_none() {
            self.original.check(route, Some(&self.model), now_ms)?;
        }
        self.require(route, model, current_time_ms())
    }

    fn check_for_request(
        &self,
        route: &str,
        model: Option<&str>,
        requires_tool_calls: bool,
        now_ms: u64,
    ) -> Result<(), ProviderError> {
        self.require(route, model, now_ms)?;
        if self.liveness.is_none() {
            self.original.check_for_request(
                route,
                Some(&self.model),
                requires_tool_calls,
                now_ms,
            )?;
        }
        self.require(route, model, current_time_ms())
    }

    fn check_for_request_async<'a>(
        &'a self,
        route: &'a str,
        model: Option<&'a str>,
        requires_tool_calls: bool,
        _now_ms: u64,
    ) -> Pin<Box<dyn Future<Output = Result<(), ProviderError>> + Send + 'a>> {
        Box::pin(async move {
            self.refresh_if_stale(route, model).await?;
            self.original
                .check_for_request_async(
                    route,
                    Some(&self.model),
                    requires_tool_calls,
                    current_time_ms(),
                )
                .await?;
            self.require_live().await?;
            self.require(route, model, current_time_ms())
        })
    }

    fn observe_success_async<'a>(
        &'a self,
        route: &'a str,
        model: Option<&'a str>,
        result: &'a ChatResult,
        now_ms: u64,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            if route == self.route && model.is_none_or(|value| value == self.model) {
                self.original
                    .observe_success_async(route, Some(&self.model), result, now_ms)
                    .await;
            }
        })
    }

    fn observe_stream_success_async<'a>(
        &'a self,
        route: &'a str,
        model: Option<&'a str>,
        now_ms: u64,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            if route == self.route && model.is_none_or(|value| value == self.model) {
                self.original
                    .observe_stream_success_async(route, Some(&self.model), now_ms)
                    .await;
            }
        })
    }

    fn requires_verified_free_route(&self) -> bool {
        true
    }
    fn prefers_verified_free_routes(&self) -> bool {
        true
    }

    fn verified_free_route_identity_matches(
        &self,
        route: &str,
        model: &str,
        identity: &str,
    ) -> bool {
        identity == self.identity && self.exact_identity(route, Some(model))
    }

    fn refresh_verified_free_route_async<'a>(
        &'a self,
        route: &'a str,
        model: &'a str,
        identity: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), ProviderError>> + Send + 'a>> {
        Box::pin(async move {
            if identity != self.identity {
                return Err(rejected());
            }
            self.refresh_if_stale(route, Some(model)).await
        })
    }

    fn is_verified_free_route(&self, route: &str, model: &str, now_ms: u64) -> bool {
        self.exact(route, Some(model), now_ms)
    }
}

impl ModelGateway {
    /// Computes a safe route identity from the trusted local route configuration.
    /// Opaque credential binding, not key bytes, participates in the digest.
    /// It is not a process generation or an authorization receipt.
    pub fn verified_free_route_identity_for_config(
        route: &str,
        config: &ModelRouteConfig,
    ) -> Result<String, ProviderError> {
        config.validate_provider_profile().map_err(|_| rejected())?;
        let binding = config
            .provider_credential_binding
            .as_deref()
            .ok_or_else(rejected)?;
        if route.is_empty()
            || matches!(route, "hive" | "hive_fallback")
            || config.provider_profile_id != Some(ProviderProfileId::Rout)
            || config.provider != ProviderKind::OpenAICompatible
            || config.literouter.base_url.trim_end_matches('/') != "https://api.rout.my/v1"
            || !crate::rout_pricing::is_exact_pricing_model_id(&config.literouter.model)
        {
            return Err(rejected());
        }
        let bytes = serde_json::to_vec(&(
            "verified-free-route-v1",
            route,
            "rout",
            "openai_compatible",
            config.literouter.base_url.trim_end_matches('/'),
            &config.literouter.model,
            binding,
        ))
        .map_err(|_| rejected())?;
        Ok(hex::encode(Sha256::digest(bytes)))
    }

    /// Returns the identity captured when this exact configured gateway was constructed.
    /// This does not refresh or prove pricing; callers must separately check live
    /// gateway generation and ownership before dispatch.
    pub fn verified_free_route_identity(
        &self,
        route: &str,
        model: &str,
    ) -> Result<String, ProviderError> {
        if self.route_model_name(route)? != model {
            return Err(rejected());
        }
        self.verified_free_route_identities
            .get(route)
            .cloned()
            .ok_or_else(rejected)
    }

    /// Attests this is the isolated, exact route gateway, with current proof.
    /// A regular global gateway with the same model never satisfies this guard.
    pub fn is_restricted_verified_free_route(&self, route: &str, model: &str) -> bool {
        if !self.verified_free_pin
            || self.verified_free_liveness.is_none()
            || self.routes.len() != 1
            || self.default_route != route
        {
            return false;
        }
        let Ok(identity) = self.verified_free_route_identity(route, model) else {
            return false;
        };
        self.route_preflight.as_ref().is_some_and(|gate| {
            gate.verified_free_route_identity_matches(route, model, &identity)
                && gate.is_verified_free_route(route, model, current_time_ms())
        })
    }

    /// Obtains fresh pricing for this exact route at active-use admission/dequeue.
    /// The original Core policy must authorize metadata refresh; no inference is used.
    pub async fn refresh_verified_free_route(
        &self,
        route: &str,
        model: &str,
    ) -> Result<(), ProviderError> {
        self.refresh_verified_free_route_inner(route, model, self.verified_free_liveness.clone())
            .await
    }

    /// Active-use price refresh for a signed task, guarded before and after GET.
    /// Existing restricted gateways keep their original guard.
    pub async fn refresh_verified_free_route_with_guard(
        &self,
        route: &str,
        model: &str,
        guard: VerifiedFreeRouteLiveness,
    ) -> Result<(), ProviderError> {
        if self.verified_free_pin {
            return Err(rejected());
        }
        self.refresh_verified_free_route_inner(route, model, Some(guard))
            .await
    }

    async fn refresh_verified_free_route_inner(
        &self,
        route: &str,
        model: &str,
        liveness: Option<VerifiedFreeRouteLiveness>,
    ) -> Result<(), ProviderError> {
        let identity = self.verified_free_route_identity(route, model)?;
        let original = self.route_preflight.clone().ok_or_else(rejected)?;
        let fence = VerifiedFreeRouteFence {
            route: route.to_owned(),
            model: model.to_owned(),
            identity,
            original,
            liveness,
        };
        fence.refresh_if_stale(route, Some(model)).await
    }

    /// Returns an isolated gateway for the exact configured Rout.my chat model.
    /// No other route, model override, image operation, or paid fallback can
    /// be used. The existing provider quota/pacing state is retained; the
    /// transport rechecks evidence after waits and before every HTTP attempt.
    /// The caller must enforce task ownership and current config generation,
    /// carry this gateway through all model purposes, and refresh pricing
    /// separately under authorized policy when necessary.
    pub fn restricted_verified_free_route(
        &self,
        route: &str,
        model: &str,
    ) -> Result<Self, ProviderError> {
        self.restricted_verified_free_route_inner(route, model, None)
    }

    /// Constructs the signed-task-only isolated gateway with its immutable
    /// Core liveness callback. The callback is checked before metadata refresh
    /// and after all transport pacing waits, before every HTTP send/retry.
    pub fn restricted_verified_free_route_with_guard(
        &self,
        route: &str,
        model: &str,
        guard: VerifiedFreeRouteLiveness,
    ) -> Result<Self, ProviderError> {
        self.restricted_verified_free_route_inner(route, model, Some(guard))
    }

    fn restricted_verified_free_route_inner(
        &self,
        route: &str,
        model: &str,
        liveness: Option<VerifiedFreeRouteLiveness>,
    ) -> Result<Self, ProviderError> {
        if self.verified_free_pin {
            return Err(rejected());
        }
        let identity = self.verified_free_route_identity(route, model)?;
        let provider = self.provider_for_route(route)?;
        if matches!(route, "hive" | "hive_fallback")
            || self.route_profile_id(route) != Some(ProviderProfileId::Rout)
            || provider.kind() != ProviderKind::OpenAICompatible
            || provider.base_url().trim_end_matches('/') != "https://api.rout.my/v1"
            || model.is_empty()
            || model != provider.model_name()
            || !crate::rout_pricing::is_exact_pricing_model_id(model)
        {
            return Err(rejected());
        }
        let original = self.route_preflight.clone().ok_or_else(rejected)?;
        let fence = VerifiedFreeRouteFence {
            route: route.to_owned(),
            model: model.to_owned(),
            identity: identity.clone(),
            original,
            liveness: liveness.clone(),
        };
        fence.check_send(model)?;
        let provider = provider.restrict_verified_free_route(fence.clone())?;
        let route_rate_limits = self
            .route_rate_limits
            .get(route)
            .map(|limits| HashMap::from([(route.to_owned(), limits.clone())]))
            .unwrap_or_default();
        Ok(Self {
            default_route: route.to_owned(),
            default_provider: provider.clone(),
            routes: HashMap::from([(route.to_owned(), provider)]),
            route_profiles: HashMap::from([(route.to_owned(), Some(ProviderProfileId::Rout))]),
            route_rate_limits,
            route_preflight: Some(Arc::new(fence)),
            verified_free_route_identities: HashMap::from([(route.to_owned(), identity)]),
            verified_free_pin: true,
            verified_free_liveness: liveness,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ModelGatewayConfig;
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Evidence(AtomicBool, String);
    impl RoutePreflight for Evidence {
        fn check(&self, _r: &str, _m: Option<&str>, _now: u64) -> Result<(), ProviderError> {
            Ok(())
        }
        fn verified_free_route_identity_matches(&self, r: &str, m: &str, identity: &str) -> bool {
            r == "rout" && m == "qwen/qwen4-35b" && identity == self.1
        }
        fn is_verified_free_route(&self, r: &str, m: &str, _now: u64) -> bool {
            r == "rout" && m == "qwen/qwen4-35b" && self.0.load(Ordering::SeqCst)
        }
    }
    fn gateway() -> (ModelGateway, Arc<Evidence>) {
        let rout = ModelRouteConfig::openai_compatible(
            "dummy-key",
            "https://api.rout.my/v1",
            "qwen/qwen4-35b",
        )
        .with_provider_profile(ProviderProfileId::Rout, None)
        .with_credential_binding(Some(
            "credential:00000000-0000-4000-8000-000000000001".into(),
        ));
        let paid = ModelRouteConfig::openai_compatible(
            "dummy-key",
            "https://api.openai.com/v1",
            "gpt-4o-mini",
        );
        let identity =
            ModelGateway::verified_free_route_identity_for_config("rout", &rout).unwrap();
        let evidence = Arc::new(Evidence(AtomicBool::new(true), identity));
        let gateway = ModelGateway::from_config(&ModelGatewayConfig {
            default_route: "paid".into(),
            routes: HashMap::from([("rout".into(), rout), ("paid".into(), paid)]),
        })
        .unwrap()
        .with_route_preflight(evidence.clone());
        (gateway, evidence)
    }
    #[test]
    fn exact_route_only_and_evidence_rechecked_without_global_changes() {
        let (original, evidence) = gateway();
        assert!(original
            .restricted_verified_free_route("paid", "gpt-4o-mini")
            .is_err());
        assert!(original
            .restricted_verified_free_route("rout", "qwen/qwen4-35b@fastest")
            .is_err());
        let unguarded = original
            .restricted_verified_free_route("rout", "qwen/qwen4-35b")
            .unwrap();
        assert!(!unguarded.is_restricted_verified_free_route("rout", "qwen/qwen4-35b"));
        let pinned = original
            .restricted_verified_free_route_with_guard(
                "rout",
                "qwen/qwen4-35b",
                Arc::new(|| Box::pin(async { true })),
            )
            .unwrap();
        assert_eq!(original.default_route_id(), "paid");
        assert_eq!(pinned.default_route_id(), "rout");
        assert_eq!(pinned.routes.len(), 1);
        assert!(pinned.is_restricted_verified_free_route("rout", "qwen/qwen4-35b"));
        assert!(!original.is_restricted_verified_free_route("rout", "qwen/qwen4-35b"));
        assert!(!pinned.is_restricted_verified_free_route("rout", "gpt-4o-mini"));

        assert_eq!(
            original
                .verified_free_route_identity("rout", "qwen/qwen4-35b")
                .unwrap(),
            pinned
                .verified_free_route_identity("rout", "qwen/qwen4-35b")
                .unwrap()
        );
        assert!(pinned.route_model_name("paid").is_err());
        assert!(pinned
            .image_output_capability_for_route("rout")
            .unwrap()
            .is_none());
        let gate = pinned.route_preflight.as_ref().unwrap();
        assert!(gate.check("rout", None, current_time_ms()).is_ok());
        assert!(gate.check("rout", Some(""), current_time_ms()).is_err());
        assert!(gate
            .check("rout", Some("gpt-4o-mini"), current_time_ms())
            .is_err());
        evidence.0.store(false, Ordering::SeqCst);
        assert!(!pinned.is_restricted_verified_free_route("rout", "qwen/qwen4-35b"));
        assert!(gate.check("rout", None, current_time_ms()).is_err());
        assert!(original
            .restricted_verified_free_route("rout", "qwen/qwen4-35b")
            .is_err());
    }
    #[tokio::test]
    async fn revoked_signed_task_refuses_metadata_and_transport_even_with_fresh_price() {
        let (original, _evidence) = gateway();
        let authority = Arc::new(AtomicBool::new(true));
        let check = Arc::clone(&authority);
        let guard: VerifiedFreeRouteLiveness = Arc::new(move || {
            let check = Arc::clone(&check);
            Box::pin(async move { check.load(Ordering::SeqCst) })
        });
        let pinned = original
            .restricted_verified_free_route_with_guard("rout", "qwen/qwen4-35b", guard.clone())
            .unwrap();
        authority.store(false, Ordering::SeqCst);
        assert!(matches!(
            original.refresh_verified_free_route_with_guard("rout", "qwen/qwen4-35b", guard).await,
            Err(ProviderError::Config(code)) if code == "verified_free_task_authority_stale"
        ));
        assert!(matches!(
            pinned.default_provider.chat_with_tools(None, &[], &[]).await,
            Err(ProviderError::Config(code)) if code == "verified_free_task_authority_stale"
        ));
    }

    #[tokio::test]
    async fn transport_fence_denies_revoked_evidence_without_refresh_authority() {
        let (original, evidence) = gateway();
        let unguarded = original
            .restricted_verified_free_route("rout", "qwen/qwen4-35b")
            .unwrap();
        assert!(!unguarded.is_restricted_verified_free_route("rout", "qwen/qwen4-35b"));
        let pinned = original
            .restricted_verified_free_route_with_guard(
                "rout",
                "qwen/qwen4-35b",
                Arc::new(|| Box::pin(async { true })),
            )
            .unwrap();
        evidence.0.store(false, Ordering::SeqCst);
        assert!(!pinned.is_restricted_verified_free_route("rout", "qwen/qwen4-35b"));
        let response = pinned
            .default_provider
            .chat_with_tools(None, &[], &[])
            .await;
        assert!(
            matches!(response, Err(ProviderError::Config(code)) if code == "verified_free_refresh_not_authorized")
        );
    }
}
