use crate::config::{LiteRouterConfig, ModelRateLimitConfig, RequestPacingConfig};
use crate::providers::{
    ChatFuture, ChatMessage, ChatRequestOptions, ModelProvider, ProviderError, ProviderKind,
    TokenStream,
};
use crate::retry::RetryPolicy;
use crate::tools::ToolSpec;
use std::collections::HashMap;
/// Standalone OpenAI-compatible provider.
///
/// It deliberately shares the proven wire implementation with LiteRouter while
/// exposing its own provider identity and configuration path.
#[derive(Debug)]
pub struct OpenAICompatibleProvider {
    inner: super::literouter::LiteRouterProvider,
}

impl OpenAICompatibleProvider {
    /// Creates the adapter with retry defaults loaded from the environment.
    pub fn new(config: LiteRouterConfig) -> Result<Self, ProviderError> {
        Self::with_retry(config, RetryPolicy::from_env())
    }

    /// Creates the adapter with an explicit retry policy.
    ///
    /// Request pacing is disabled: unlike LiteRouter, a generic
    /// OpenAI-compatible endpoint has no known tier window to respect.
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
        if config.api_key.is_empty() {
            return Err(ProviderError::Config(
                "OpenAI-compatible API key must not be empty".to_string(),
            ));
        }
        Ok(Self {
            inner: super::literouter::LiteRouterProvider::with_pacing_and_model_limits(
                config,
                retry,
                pacing,
                model_rate_limits,
            )?
            .without_default_concurrency_limit(),
        })
    }

    /// Returns the endpoint, model, and credential configuration.
    pub fn config(&self) -> &LiteRouterConfig {
        self.inner.config()
    }

    /// Returns the configured retry policy.
    pub fn retry_policy(&self) -> &RetryPolicy {
        self.inner.retry_policy()
    }

    /// Returns the `/chat/completions` URL for this provider.
    pub fn chat_completions_url(&self) -> String {
        self.inner.chat_completions_url()
    }
}

impl ModelProvider for OpenAICompatibleProvider {
    fn restrict_verified_free_route(
        &self,
        fence: crate::verified_free_route::VerifiedFreeRouteFence,
    ) -> Result<std::sync::Arc<dyn ModelProvider>, ProviderError> {
        Ok(std::sync::Arc::new(Self {
            inner: self.inner.with_verified_free_fence(fence)?,
        }))
    }

    fn scoped_quota_recovery(&self, model: &str) -> Option<crate::QuotaRecovery> {
        self.inner.scoped_quota_recovery(model)
    }

    fn scoped_request_cooldown(&self, model: &str) -> Option<Option<i64>> {
        self.inner.scoped_request_cooldown(model)
    }

    fn kind(&self) -> ProviderKind {
        ProviderKind::OpenAICompatible
    }

    fn model_name(&self) -> &str {
        self.inner.model_name()
    }

    fn base_url(&self) -> &str {
        self.inner.base_url()
    }

    fn image_output_capability(&self) -> Option<crate::provider_contract::ImageOutputCapability> {
        if self.inner.is_verified_free_restricted() {
            return None;
        }
        if crate::providers::image_output::is_official_openai_endpoint(self.base_url()) {
            Some(crate::providers::image_output::openai_image_capability())
        } else {
            self.inner.image_output_capability()
        }
    }

    fn image_output_models(&self) -> crate::providers::ImageOutputCatalogFuture<'_> {
        if self.inner.is_verified_free_restricted() {
            return Box::pin(async { Ok(Vec::new()) });
        }
        if crate::providers::image_output::is_official_openai_endpoint(self.base_url()) {
            Box::pin(async { Ok(crate::providers::image_output::openai_image_models()) })
        } else {
            self.inner.image_output_models()
        }
    }

    fn generate_image<'a>(
        &'a self,
        request: crate::provider_contract::ImageProviderRequest,
    ) -> crate::providers::ImageOutputFuture<'a> {
        if self.inner.is_verified_free_restricted() {
            return Box::pin(async {
                Err(ProviderError::Config(
                    "verified_free_image_unsupported".into(),
                ))
            });
        }
        if crate::providers::image_output::is_official_openai_endpoint(self.base_url()) {
            Box::pin(crate::providers::image_output::generate_openai_image(
                self.inner.image_http_client(),
                self.inner.config(),
                request,
            ))
        } else {
            self.inner.generate_image(request)
        }
    }

    fn supports_tool_calls(&self) -> bool {
        self.inner.supports_tool_calls()
    }

    fn stream_chat(&self, messages: &[ChatMessage]) -> TokenStream {
        self.inner.stream_chat(messages)
    }

    fn stream_chat_with_model(&self, model: &str, messages: &[ChatMessage]) -> TokenStream {
        self.inner.stream_chat_with_model(model, messages)
    }

    fn chat_with_tools(
        &self,
        model: Option<&str>,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
    ) -> ChatFuture {
        self.inner.chat_with_tools(model, messages, tools)
    }

    fn chat_with_tools_with_options(
        &self,
        model: Option<&str>,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        options: ChatRequestOptions,
    ) -> ChatFuture {
        self.inner
            .chat_with_tools_with_options(model, messages, tools, options)
    }
}

#[cfg(test)]
mod tests {
    use super::{ModelProvider, OpenAICompatibleProvider};
    use crate::config::LiteRouterConfig;
    use crate::providers::ProviderKind;

    #[test]
    fn has_distinct_openai_compatible_provider_kind() {
        let provider = OpenAICompatibleProvider::new(LiteRouterConfig {
            api_key: "sk-test".to_string(),
            base_url: "https://api.openai.com/v1".to_string(),
            model: "gpt-4o-mini".to_string(),
        })
        .expect("provider");

        assert_eq!(provider.kind(), ProviderKind::OpenAICompatible);
        assert_eq!(provider.model_name(), "gpt-4o-mini");
        assert_eq!(provider.base_url(), "https://api.openai.com/v1");
    }

    #[test]
    fn rejects_empty_openai_compatible_key_with_provider_specific_error() {
        let error = OpenAICompatibleProvider::new(LiteRouterConfig {
            api_key: String::new(),
            base_url: "https://api.openai.com/v1".to_string(),
            model: "gpt-4o-mini".to_string(),
        })
        .expect_err("empty key rejected");

        assert!(error.to_string().contains("OpenAI-compatible API key"));
    }
}
