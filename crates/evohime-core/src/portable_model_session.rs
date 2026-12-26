//! Explicit, credential-scoped model session for embedded clients.
//!
//! The gateway owns provider transport and the router owns catalog preflight.
//! Core records context metadata and actual usage in its existing journal.
//! This is not a replacement for the complete ToolAgent provenance pipeline.

use crate::free_provider_reliability_routing::{
    catalog_content_hash, classify_catalog_error, new_provider_catalog_cache,
    provider_catalog_scope_key, CatalogFailureCode, ProviderCatalogCache,
    ProviderCatalogRoutePreflight, ProviderCatalogSnapshot, ProviderCatalogState, ProviderProfile,
};
use crate::EventJournal;
use evohime_context_budget::{
    estimator::{EstimatorDrift, FallbackEstimator, TokenEstimator},
    hash::{sha256_hex, ContentForm},
    ledger::{
        ContextLedgerEntry, ContextLedgerUsage, LedgerOutcome, SelectedItemRecord,
        CONTEXT_LEDGER_SCHEMA_VERSION,
    },
};
use evohime_local_storage::domains::receipts::{DispatchTrafficScope, ScopedDispatchBinding};
use evohime_model_gateway::{
    providers::{ChatMessage, ChatRequestOptions, ProviderError},
    ChatResult, ModelGateway, ModelGatewayConfig, ModelRouteConfig, ToolSpec,
};
use std::sync::Arc;

/// One explicit route, with no silent provider fallback or shared credential cache.
pub struct PortableModelSession {
    gateway: ModelGateway,
    route: ModelRouteConfig,
    catalog: ProviderCatalogCache,
    journal: EventJournal,
    task_id: String,
    session_id: String,
    traffic_scope: DispatchTrafficScope,
    catalog_observed: bool,
    image_input_confirmed: bool,
}

impl PortableModelSession {
    /// Attaches a portable ordinary-chat session to an explicit selected route.
    pub fn new(
        route_id: &str,
        route: ModelRouteConfig,
        journal: EventJournal,
        task_id: String,
        session_id: String,
    ) -> Result<Self, ProviderError> {
        Self::new_scoped(
            route_id,
            route,
            journal,
            task_id,
            session_id,
            DispatchTrafficScope::Chat,
        )
    }

    /// Attaches the shared router preflight and a scope set by the trusted Core
    /// or platform owner, never inferred from chat names or the prompt.
    pub fn new_scoped(
        route_id: &str,
        route: ModelRouteConfig,
        journal: EventJournal,
        task_id: String,
        session_id: String,
        traffic_scope: DispatchTrafficScope,
    ) -> Result<Self, ProviderError> {
        let config = ModelGatewayConfig {
            default_route: route_id.to_owned(),
            routes: std::collections::HashMap::from([(route_id.to_owned(), route.clone())]),
        };
        let catalog = new_provider_catalog_cache();
        let preflight = ProviderCatalogRoutePreflight::new(config.clone(), catalog.clone())
            .with_quota_journal(journal.clone());
        let gateway = ModelGateway::from_config(&config)?.with_route_preflight(Arc::new(preflight));
        Ok(Self {
            gateway,
            route,
            catalog,
            journal,
            task_id,
            session_id,
            traffic_scope,
            catalog_observed: false,
            image_input_confirmed: false,
        })
    }

    /// Returns the owner-established scope for delegated child sessions.
    pub fn traffic_scope(&self) -> DispatchTrafficScope {
        self.traffic_scope
    }

    async fn record_reported_limits(
        &self,
        evidence: &[evohime_model_gateway::limit_windows::ReportedRequestLimit],
    ) {
        let binding = ScopedDispatchBinding {
            scope: self.traffic_scope,
            provider: self.route.provider.as_str(),
            route: self.gateway.default_route_id(),
            profile: self
                .route
                .provider_profile_id
                .map(|profile| profile.as_str()),
            model: &self.route.literouter.model,
        };
        if self
            .journal
            .record_reported_route_limits(binding, evidence)
            .await
            .is_err()
        {
            tracing::warn!(target: "model.limits", "portable reported request limit evidence was not persisted");
        }
    }

    async fn observe_catalog(&mut self) -> Result<(), ProviderError> {
        if self.catalog_observed {
            return Ok(());
        }
        let profile = ProviderProfile::from_route_config(&self.route)
            .map_err(|error| ProviderError::Config(error.into()))?;
        let fetched = evohime_model_gateway::fetch_model_catalog(&self.route).await;
        let now = crate::task_memory::now_millis();
        let expires = now.saturating_add(24 * 60 * 60 * 1000);
        let snapshot = match fetched {
            Ok(entries) => {
                let hash = catalog_content_hash(&entries)
                    .map_err(|error| ProviderError::Config(error.into()))?;
                ProviderCatalogSnapshot::fresh_from_catalog(
                    &profile, &entries, 1, hash, now, expires,
                )
            }
            Err(error) => {
                let code = classify_catalog_error(&error);
                let state = match code {
                    CatalogFailureCode::CredentialRejected => {
                        ProviderCatalogState::CredentialRejected
                    }
                    CatalogFailureCode::DiscoveryUnsupported => {
                        ProviderCatalogState::DiscoveryUnsupported
                    }
                    // As in the shared preflight, absence of an observation is
                    // advisory, not evidence that the explicit model is unavailable.
                    _ => {
                        self.catalog_observed = true;
                        return Ok(());
                    }
                };
                let hash = catalog_content_hash(&[])
                    .map_err(|error| ProviderError::Config(error.into()))?;
                ProviderCatalogSnapshot::failure(&profile, 1, hash, state, code, now, expires)
            }
        }
        .map_err(|error| ProviderError::Config(error.into()))?;
        self.catalog
            .write()
            .map_err(|_| ProviderError::Config("provider_catalog_lock_failed".into()))?
            .insert(provider_catalog_scope_key(&profile), snapshot);
        self.catalog_observed = true;
        Ok(())
    }

    /// Confirms image input against the exact route before accepting a user image turn.
    /// The same catalog observation is used for ordinary route preflight.
    /// Only the next model round can consume this confirmation.
    ///
    /// # Errors
    /// Returns an error if image support, catalog metadata or preflight cannot be verified.
    pub async fn confirm_image_input(&mut self) -> Result<(), ProviderError> {
        self.image_input_confirmed = false;
        let (_, catalog) = evohime_model_gateway::fetch_confirmed_model_image_catalog(
            &self.route,
            &self.route.literouter.model,
        )
        .await?;
        let entries: Vec<_> = catalog.into_iter().map(|item| item.entry).collect();
        let profile = ProviderProfile::from_route_config(&self.route)
            .map_err(|error| ProviderError::Config(error.into()))?;
        let hash =
            catalog_content_hash(&entries).map_err(|error| ProviderError::Config(error.into()))?;
        let now = crate::task_memory::now_millis();
        let snapshot = ProviderCatalogSnapshot::fresh_from_catalog(
            &profile,
            &entries,
            1,
            hash,
            now,
            now.saturating_add(24 * 60 * 60 * 1000),
        )
        .map_err(|error| ProviderError::Config(error.into()))?;
        self.catalog
            .write()
            .map_err(|_| ProviderError::Config("provider_catalog_lock_failed".into()))?
            .insert(provider_catalog_scope_key(&profile), snapshot);
        self.catalog_observed = true;
        self.image_input_confirmed = true;
        Ok(())
    }

    fn consume_image_confirmation(
        &mut self,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
    ) -> Result<(), ProviderError> {
        let confirmed = std::mem::take(&mut self.image_input_confirmed);
        if messages.iter().any(|message| !message.images.is_empty())
            && (!confirmed || !tools.is_empty())
        {
            return Err(ProviderError::Config(
                "image input requires a confirmed tool-free route".into(),
            ));
        }
        Ok(())
    }

    /// Sends a single logical request and records reported usage.
    ///
    /// The boolean is false if post-response accounting could not be saved.
    /// A valid response is never retried solely because its accounting failed.
    pub async fn chat(
        &mut self,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        options: ChatRequestOptions,
    ) -> Result<(ChatResult, bool), ProviderError> {
        self.consume_image_confirmation(messages, tools)?;
        self.observe_catalog().await?;
        let route_id = self.gateway.default_route_id();
        let model = self.route.literouter.model.as_str();
        let provider = self
            .route
            .provider_profile_id
            .map_or_else(|| self.route.provider.as_str(), |profile| profile.as_str());
        let ledger = request_ledger(
            &self.task_id,
            &self.session_id,
            provider,
            model,
            messages,
            tools,
            options.max_output_tokens,
        )?;
        self.journal
            .record_context_ledger(&ledger)
            .await
            .map_err(|_| ProviderError::Config("context_ledger_write_failed".into()))?;
        let result = self
            .gateway
            .chat_with_tools_for_route_bounded(route_id, Some(model), messages, tools, options)
            .await;
        // The adapter may have fetched its ordinary account balance while
        // acquiring the free request slot. Record that cached evidence even
        // on provider failure without issuing another request or changing it.
        let evidence = self.gateway.route_reported_request_limits(route_id, model);
        self.record_reported_limits(&evidence).await;
        let result = result?;
        let saved = if let Some(usage) = result.usage {
            let drift =
                EstimatorDrift::measure(ledger.estimated_prompt_tokens, usage.prompt_tokens);
            self.journal
                .record_context_usage(&ContextLedgerUsage {
                    billed_cost_nano_usd: usage.billed_cost_nano_usd,
                    ledger_id: ledger.id,
                    actual_prompt_tokens: usage.prompt_tokens,
                    actual_completion_tokens: usage.completion_tokens,
                    cache_read_input_tokens: usage.cache_read_input_tokens,
                    estimator_drift: drift.relative,
                    recorded_at: crate::task_memory::now_millis() as i64,
                    route_scope: route_id.to_owned(),
                })
                .await
                .is_ok()
        } else {
            // Missing usage stays missing: never fabricate zero tokens.
            true
        };
        Ok((result, saved))
    }
}

fn request_ledger(
    task_id: &str,
    session_id: &str,
    provider: &str,
    model: &str,
    messages: &[ChatMessage],
    tools: &[ToolSpec],
    max_output_tokens: Option<u32>,
) -> Result<ContextLedgerEntry, ProviderError> {
    let estimator = FallbackEstimator;
    let mut selected_items = Vec::new();
    let mut estimated = 0u32;
    for message in messages {
        let data = serde_json::to_string(message)
            .map_err(|_| ProviderError::Config("context_encoding_failed".into()))?;
        let tokens = estimator
            .estimate_content(&ContentForm::Binary(data.as_bytes()))
            .saturating_add(estimator.message_overhead());
        estimated = estimated.saturating_add(tokens);
        selected_items.push(SelectedItemRecord {
            id: format!("message:{}", sha256_hex(&data)),
            estimated_tokens: tokens,
        });
    }
    for tool in tools {
        let data = serde_json::to_string(tool)
            .map_err(|_| ProviderError::Config("tool_schema_encoding_failed".into()))?;
        let tokens = estimator.estimate_tool_schema(&data);
        estimated = estimated.saturating_add(tokens);
        selected_items.push(SelectedItemRecord {
            id: format!("tool:{}", sha256_hex(&data)),
            estimated_tokens: tokens,
        });
    }
    let id = uuid::Uuid::now_v7().to_string();
    let mut ledger = ContextLedgerEntry {
        id: id.clone(),
        schema_version: CONTEXT_LEDGER_SCHEMA_VERSION,
        task_id: task_id.to_owned(),
        session_id: session_id.to_owned(),
        model_call_id: id,
        created_at: crate::task_memory::now_millis() as i64,
        provider: provider.to_owned(),
        model: model.to_owned(),
        profile_version: "portable-explicit-v1".into(),
        profile_snapshot: serde_json::json!({"route": "explicit", "model": model}).to_string(),
        tokenizer_version: estimator.version().into(),
        normalizer_version: "serialized-json-v1".into(),
        strategy_version: "portable-unchanged-context-v1".into(),
        mandatory_tokens: estimated,
        selected_optional_tokens: 0,
        reserves_tokens: max_output_tokens.unwrap_or(0),
        estimated_prompt_tokens: estimated,
        selected_items,
        dropped_items: Vec::new(),
        mandatory_parts: Vec::new(),
        ladder_levels_applied: Vec::new(),
        compression: Vec::new(),
        loadout: None,
        fallback_estimator: true,
        replan_of: None,
        outcome: LedgerOutcome::Sent,
        budget_unavailable: None,
        context_ledger_hash: String::new(),
    };
    ledger.finalize_hash();
    Ok(ledger)
}

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_model_gateway::providers::ChatRole;

    #[test]
    fn ledger_contains_ordered_hashes_not_raw_messages() {
        let first = ChatMessage::text(ChatRole::User, "private first");
        let second = ChatMessage::text(ChatRole::Assistant, "private second");
        let build = |messages: &[ChatMessage]| {
            request_ledger(
                "turn",
                "chat",
                "deepseek",
                "deepseek-flash",
                messages,
                &[],
                None,
            )
            .expect("ledger")
        };
        let ledger = build(&[first.clone(), second.clone()]);
        let reversed = build(&[second, first]);
        assert_ne!(ledger.context_ledger_hash, reversed.context_ledger_hash);
        assert!(ledger.estimated_prompt_tokens > 0);
        assert!(ledger.fallback_estimator);
        assert!(!serde_json::to_string(&ledger)
            .unwrap()
            .contains("private first"));
    }

    #[test]
    fn image_confirmation_is_one_use_and_tool_free_without_network() {
        let directory = tempfile::tempdir().expect("tempdir");
        let journal = EventJournal::open(directory.path().join("evohime.db")).expect("journal");
        let route =
            ModelRouteConfig::literouter("fixture-key", "https://api.literouter.com/v1", "fixture");
        let mut session =
            PortableModelSession::new("fixture", route, journal, "turn".into(), "chat".into())
                .expect("session");
        let mut message = ChatMessage::text(ChatRole::User, "image");
        message
            .images
            .push(evohime_model_gateway::providers::ChatImage {
                mime_type: "image/jpeg".into(),
                data_base64: "private-image-bytes".into(),
            });
        let messages = [message];
        assert!(session.consume_image_confirmation(&messages, &[]).is_err());
        session.image_input_confirmed = true;
        assert!(session
            .consume_image_confirmation(
                &messages,
                &[ToolSpec::function(
                    "write",
                    "Write",
                    serde_json::json!({"type":"object"})
                )]
            )
            .is_err());
        assert!(session.consume_image_confirmation(&messages, &[]).is_err());
        session.image_input_confirmed = true;
        assert!(session.consume_image_confirmation(&messages, &[]).is_ok());
        assert!(session.consume_image_confirmation(&messages, &[]).is_err());
        let ledger = request_ledger("turn", "chat", "provider", "model", &messages, &[], None)
            .expect("ledger");
        assert!(!serde_json::to_string(&ledger)
            .unwrap()
            .contains("private-image-bytes"));
    }

    #[tokio::test]
    async fn portable_sessions_record_evidence_in_their_explicit_scope() {
        use evohime_model_gateway::limit_windows::{ReportedRequestLimit, ReportedRequestWindow};
        let directory = tempfile::tempdir().expect("tempdir");
        let journal = EventJournal::open(directory.path().join("evohime.db")).expect("journal");
        let route = ModelRouteConfig::literouter(
            "fixture-key",
            "https://api.literouter.com/v1",
            "fixture:free",
        );
        let chat = PortableModelSession::new(
            "fixture",
            route.clone(),
            journal.clone(),
            "chat-turn".into(),
            "chat".into(),
        )
        .expect("chat");
        let hive = PortableModelSession::new_scoped(
            "fixture",
            route.clone(),
            journal.clone(),
            "hive-turn".into(),
            "job".into(),
            DispatchTrafficScope::Hive,
        )
        .expect("hive");
        assert_eq!(chat.traffic_scope(), DispatchTrafficScope::Chat);
        assert_eq!(hive.traffic_scope(), DispatchTrafficScope::Hive);
        let evidence = |limit| {
            [ReportedRequestLimit {
                window: ReportedRequestWindow::Rph,
                limit,
                observed_at_ms: 123,
            }]
        };
        chat.record_reported_limits(&evidence(30)).await;
        hive.record_reported_limits(&evidence(40)).await;
        let database = journal.database().lock().await;
        let load = |scope| {
            evohime_local_storage::model_rate_limit_estimates_store::load_route_estimates(
                database.connection(),
                ScopedDispatchBinding {
                    scope,
                    provider: route.provider.as_str(),
                    route: "fixture",
                    profile: route.provider_profile_id.map(|profile| profile.as_str()),
                    model: "fixture:free",
                },
            )
            .expect("stored evidence")
        };
        assert_eq!(load(DispatchTrafficScope::Chat)[0].limit_value, 30);
        assert_eq!(load(DispatchTrafficScope::Hive)[0].limit_value, 40);
    }
}
