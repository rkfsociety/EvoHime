//! Authenticated loopback adapter for a supervisor-owned local SLM.
//!
//! The adapter deliberately has a separate configuration type: a local
//! capability is not a cloud API key and is never copied into shell state.

use super::{ChatMessage, ModelProvider, ProviderError, ProviderKind, TokenStream};
use crate::config::LiteRouterConfig;
use crate::providers::literouter::LiteRouterProvider;
use crate::retry::RetryPolicy;
use crate::tools::{NativeToolCall, ToolSpec};
use std::collections::HashMap;
use std::time::Duration;

/// Lifetime of one supervisor-issued local provider capability.
pub const LOCAL_SESSION_TTL_MS: u64 = 30_000;
/// Connection timeout for a local-provider request.
pub const LOCAL_CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// Overall timeout for a local-provider request.
pub const LOCAL_TOTAL_TIMEOUT: Duration = Duration::from_secs(30);
/// Tool IDs the isolated live benchmark may expose to a local model.
pub const BENCHMARK_READ_ONLY_TOOL_IDS: &[&str] =
    &["read", "read_many", "glob", "grep", "file_stat"];

/// Tool identity and argument contract advertised by the local model service.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LocalToolCapability {
    /// Stable tool name.
    pub name: String,
    /// Tool schema version used when approval is required.
    pub version: String,
    /// JSON Schema object describing accepted arguments.
    pub arguments_schema: serde_json::Value,
    /// Whether Core must obtain approval before dispatching this tool.
    pub requires_approval: bool,
}

/// Versioned capabilities reported by a supervisor-owned local model.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LocalCapabilityMetadata {
    /// Capability metadata schema identifier.
    pub schema_version: String,
    /// Stable local model identifier.
    pub model_id: String,
    /// Monotonic capability revision.
    pub capability_epoch: u64,
    /// Whether the local provider supports request cancellation.
    pub cancellation: bool,
    /// Tool contracts exposed by the local model.
    pub tools: Vec<LocalToolCapability>,
}

/// Bounded request capability issued by the supervisor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSessionCapability {
    token_hash: [u8; 32],
    /// Request identifier to which this one-use capability is bound.
    pub request_id: String,
    /// Expected service audience for redemption.
    pub audience: String,
    expires_at_ms: u64,
    redeemed: bool,
}

impl ProviderSessionCapability {
    /// Issues a time-bounded, request-bound capability from supervisor token bytes.
    pub fn issue(token: &[u8], request_id: impl Into<String>, now_ms: u64) -> Self {
        use sha2::{Digest, Sha256};
        let mut hash = [0; 32];
        hash.copy_from_slice(&Sha256::digest(token));
        Self {
            token_hash: hash,
            request_id: request_id.into(),
            audience: "local-provider".into(),
            expires_at_ms: now_ms.saturating_add(LOCAL_SESSION_TTL_MS),
            redeemed: false,
        }
    }

    /// Redeems this capability once when token, request, audience, and time match.
    pub fn redeem(
        &mut self,
        token: &[u8],
        request_id: &str,
        audience: &str,
        now_ms: u64,
    ) -> Result<(), ProviderError> {
        use sha2::{Digest, Sha256};
        let actual = Sha256::digest(token);
        if self.redeemed
            || now_ms > self.expires_at_ms
            || request_id != self.request_id
            || audience != self.audience
            || !constant_time_eq(actual.as_slice(), &self.token_hash)
        {
            return Err(ProviderError::Config("provider_session_invalid".into()));
        }
        self.redeemed = true;
        Ok(())
    }
}

/// Provider adapter constrained to supervisor-authenticated loopback service.
#[derive(Debug)]
pub struct LocalProvider {
    inner: LiteRouterProvider,
    capability: LocalCapabilityMetadata,
    enforce_tool_capability: bool,
}

impl LocalProvider {
    /// Creates the adapter and requires a nonempty supervisor session capability.
    pub fn new(config: LiteRouterConfig) -> Result<Self, ProviderError> {
        Self::with_tool_capabilities(config, Vec::new())
    }

    /// Creates the adapter with an explicit local tool capability allowlist.
    pub fn with_tool_capabilities(
        config: LiteRouterConfig,
        tools: Vec<LocalToolCapability>,
    ) -> Result<Self, ProviderError> {
        if config.api_key.trim().is_empty() {
            return Err(ProviderError::Config(
                "local provider session capability is missing".into(),
            ));
        }
        Self::validate_loopback(&config.base_url)?;
        let capability = local_capability_metadata(&config, tools)?;
        let enforce_tool_capability = !capability.tools.is_empty();
        let inner = LiteRouterProvider::with_pacing(
            config,
            RetryPolicy::none(),
            crate::config::RequestPacingConfig::disabled(),
        )?;
        Ok(Self {
            inner,
            capability,
            enforce_tool_capability,
        })
    }

    /// Creates a credential-free local benchmark adapter with a read-only allowlist.
    pub fn with_benchmark_tool_capabilities(
        config: LiteRouterConfig,
        tools: Vec<LocalToolCapability>,
    ) -> Result<Self, ProviderError> {
        Self::validate_loopback(&config.base_url)?;
        if !config.api_key.is_empty()
            || tools.is_empty()
            || tools.iter().any(|tool| {
                tool.requires_approval
                    || !BENCHMARK_READ_ONLY_TOOL_IDS.contains(&tool.name.as_str())
            })
        {
            return Err(ProviderError::Config(
                "local_benchmark_capability_invalid".into(),
            ));
        }
        let capability = local_capability_metadata(&config, tools)?;
        let inner = LiteRouterProvider::with_pacing_without_auth(
            config,
            RetryPolicy::none(),
            crate::config::RequestPacingConfig::disabled(),
            HashMap::new(),
        )?;
        Ok(Self {
            inner,
            capability,
            enforce_tool_capability: true,
        })
    }

    /// Returns the currently validated local capability metadata.
    pub fn capability(&self) -> &LocalCapabilityMetadata {
        &self.capability
    }

    /// Validates capability schema, model identity, revision, and tool declarations.
    pub fn validate_capability(capability: &LocalCapabilityMetadata) -> Result<(), ProviderError> {
        if capability.schema_version.split('-').next_back() != Some("v1")
            || capability.model_id.trim().is_empty()
            || capability.capability_epoch == 0
        {
            return Err(ProviderError::Config("capability_probe_failed".into()));
        }
        let mut names = std::collections::BTreeSet::new();
        for tool in &capability.tools {
            if tool.name.trim().is_empty()
                || !names.insert(&tool.name)
                || !tool.arguments_schema.is_object()
                || (tool.requires_approval && tool.version.trim().is_empty())
            {
                return Err(ProviderError::Config("capability_probe_failed".into()));
            }
        }
        Ok(())
    }

    /// Checks a native tool call against an advertised local tool schema.
    pub fn validate_tool_call(&self, call: &NativeToolCall) -> Result<(), ProviderError> {
        if call.id.trim().is_empty() || call.name.trim().is_empty() {
            return Err(ProviderError::Config("tool_call_malformed".into()));
        }
        let args: serde_json::Value = serde_json::from_str(&call.arguments)
            .map_err(|_| ProviderError::Config("tool_call_malformed".into()))?;
        if !args.is_object() {
            return Err(ProviderError::Config("tool_call_malformed".into()));
        }
        let Some(capability) = self
            .capability
            .tools
            .iter()
            .find(|tool| tool.name == call.name)
        else {
            return Err(ProviderError::Config("tool_call_malformed".into()));
        };
        if capability.requires_approval && capability.version.is_empty() {
            return Err(ProviderError::Config("tool_call_malformed".into()));
        }
        if !schema_accepts_object(&capability.arguments_schema, &args) {
            return Err(ProviderError::Config("tool_call_malformed".into()));
        }
        Ok(())
    }

    /// Rejects endpoints that are not plain HTTP on a loopback host.
    pub fn validate_loopback(base_url: &str) -> Result<(), ProviderError> {
        let url = reqwest::Url::parse(base_url)
            .map_err(|_| ProviderError::Config("loopback_policy_violation".into()))?;
        let host = url.host_str().unwrap_or_default();
        if url.scheme() != "http" || !matches!(host, "localhost" | "127.0.0.1" | "::1") {
            return Err(ProviderError::Config("loopback_policy_violation".into()));
        }
        Ok(())
    }
}

fn local_capability_metadata(
    config: &LiteRouterConfig,
    tools: Vec<LocalToolCapability>,
) -> Result<LocalCapabilityMetadata, ProviderError> {
    let mut names = std::collections::BTreeSet::new();
    if tools.len() > 32
        || tools.iter().any(|tool| {
            tool.name.trim().is_empty()
                || !names.insert(tool.name.as_str())
                || !tool.arguments_schema.is_object()
                || tool.version.trim().is_empty()
        })
    {
        return Err(ProviderError::Config(
            "local_tool_capability_invalid".into(),
        ));
    }
    Ok(LocalCapabilityMetadata {
        schema_version: "local-capability-v1".into(),
        model_id: config.model.clone(),
        capability_epoch: 1,
        cancellation: true,
        tools,
    })
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0u8, |difference, (a, b)| difference | (a ^ b))
        == 0
}

fn schema_accepts_object(schema: &serde_json::Value, value: &serde_json::Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    if schema
        .get("type")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|kind| kind != "object")
    {
        return false;
    }
    if let Some(required) = schema.get("required").and_then(serde_json::Value::as_array) {
        if required
            .iter()
            .filter_map(serde_json::Value::as_str)
            .any(|name| !object.contains_key(name))
        {
            return false;
        }
    }
    if let Some(properties) = schema
        .get("properties")
        .and_then(serde_json::Value::as_object)
    {
        for (name, definition) in properties {
            if let Some(actual) = object.get(name) {
                if let Some(kind) = definition.get("type").and_then(serde_json::Value::as_str) {
                    let valid = match kind {
                        "string" => actual.is_string(),
                        "boolean" => actual.is_boolean(),
                        "number" | "integer" => actual.is_number(),
                        "object" => actual.is_object(),
                        "array" => actual.is_array(),
                        _ => true,
                    };
                    if !valid {
                        return false;
                    }
                }
            }
        }
    }
    true
}

impl ModelProvider for LocalProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Local
    }
    fn model_name(&self) -> &str {
        self.inner.model_name()
    }
    fn base_url(&self) -> &str {
        self.inner.base_url()
    }

    fn supports_tool_calls(&self) -> bool {
        self.inner.supports_tool_calls()
            && (!self.enforce_tool_capability || !self.capability.tools.is_empty())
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
    ) -> super::ChatFuture {
        if !self.enforce_tool_capability {
            return self.inner.chat_with_tools(model, messages, tools);
        }
        let capabilities = self.capability.clone();
        let tools = tools.to_vec();
        let response = self.inner.chat_with_tools(model, messages, &tools);
        Box::pin(async move {
            validate_tool_declarations(&capabilities, &tools)?;
            let response = response.await?;
            for call in &response.tool_calls {
                validate_capability_call(&capabilities, call)?;
            }
            Ok(response)
        })
    }

    fn chat_with_tools_with_options(
        &self,
        model: Option<&str>,
        messages: &[ChatMessage],
        tools: &[ToolSpec],
        options: super::ChatRequestOptions,
    ) -> super::ChatFuture {
        if !self.enforce_tool_capability {
            return self
                .inner
                .chat_with_tools_with_options(model, messages, tools, options);
        }
        let capabilities = self.capability.clone();
        let tools = tools.to_vec();
        let response = self
            .inner
            .chat_with_tools_with_options(model, messages, &tools, options);
        Box::pin(async move {
            validate_tool_declarations(&capabilities, &tools)?;
            let response = response.await?;
            for call in &response.tool_calls {
                validate_capability_call(&capabilities, call)?;
            }
            Ok(response)
        })
    }
}

fn validate_tool_declarations(
    capability: &LocalCapabilityMetadata,
    tools: &[ToolSpec],
) -> Result<(), ProviderError> {
    for tool in tools {
        let allowed = capability
            .tools
            .iter()
            .find(|allowed| allowed.name == tool.function.name)
            .ok_or_else(|| ProviderError::Config("local_tool_not_permitted".into()))?;
        if allowed.arguments_schema != tool.function.parameters {
            return Err(ProviderError::Config("local_tool_schema_mismatch".into()));
        }
    }
    Ok(())
}

fn validate_capability_call(
    capability: &LocalCapabilityMetadata,
    call: &NativeToolCall,
) -> Result<(), ProviderError> {
    if call.id.trim().is_empty() || call.name.trim().is_empty() {
        return Err(ProviderError::Config("tool_call_malformed".into()));
    }
    let args: serde_json::Value = serde_json::from_str(&call.arguments)
        .map_err(|_| ProviderError::Config("tool_call_malformed".into()))?;
    if !args.is_object() {
        return Err(ProviderError::Config("tool_call_malformed".into()));
    }
    let Some(tool) = capability.tools.iter().find(|tool| tool.name == call.name) else {
        return Err(ProviderError::Config("local_tool_not_permitted".into()));
    };
    if !schema_accepts_object(&tool.arguments_schema, &args) {
        return Err(ProviderError::Config("tool_call_malformed".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capability_is_single_use_and_request_bound() {
        let mut capability = ProviderSessionCapability::issue(b"secret", "r1", 100);
        assert!(capability
            .redeem(b"secret", "r1", "local-provider", 30_099)
            .is_ok());
        assert!(capability
            .redeem(b"secret", "r1", "local-provider", 30_099)
            .is_err());
    }
    #[test]
    fn rejects_non_loopback() {
        assert!(LocalProvider::validate_loopback("http://10.0.0.2:1234/v1").is_err());
        assert!(LocalProvider::validate_loopback("http://127.0.0.1:1234/v1").is_ok());
    }

    #[test]
    fn malformed_and_unknown_tool_calls_are_rejected() {
        let provider = LocalProvider::new(LiteRouterConfig {
            api_key: "cap".into(),
            base_url: "http://127.0.0.1:1/v1".into(),
            model: "slm".into(),
        })
        .unwrap();
        assert!(provider
            .validate_tool_call(&NativeToolCall {
                id: "".into(),
                name: "x".into(),
                arguments: "{}".into()
            })
            .is_err());
        assert!(provider
            .validate_tool_call(&NativeToolCall {
                id: "1".into(),
                name: "x".into(),
                arguments: "[]".into()
            })
            .is_err());
    }

    #[test]
    fn local_tool_calls_require_an_explicit_matching_capability() {
        let schema = serde_json::json!({
            "type":"object",
            "required":["path"],
            "properties":{"path":{"type":"string"}}
        });
        let provider = LocalProvider::with_tool_capabilities(
            LiteRouterConfig {
                api_key: "ephemeral-session".into(),
                base_url: "http://127.0.0.1:1/v1".into(),
                model: "slm".into(),
            },
            vec![LocalToolCapability {
                name: "read".into(),
                version: "tool/v1".into(),
                arguments_schema: schema.clone(),
                requires_approval: false,
            }],
        )
        .unwrap();
        assert!(provider.supports_tool_calls());
        assert!(validate_tool_declarations(
            &provider.capability,
            &[ToolSpec::function("read", "read a file", schema.clone())]
        )
        .is_ok());
        assert!(validate_tool_declarations(
            &provider.capability,
            &[ToolSpec::function("bash", "run a command", schema)]
        )
        .is_err());
        assert!(provider
            .validate_tool_call(&NativeToolCall {
                id: "call-1".into(),
                name: "read".into(),
                arguments: r#"{"path":"notes.txt"}"#.into(),
            })
            .is_ok());
        assert!(provider
            .validate_tool_call(&NativeToolCall {
                id: "call-2".into(),
                name: "bash".into(),
                arguments: "{}".into(),
            })
            .is_err());
    }

    #[test]
    fn benchmark_local_route_is_credential_free_and_loopback_only() {
        let tool = LocalToolCapability {
            name: "read".into(),
            version: "tool/v1".into(),
            arguments_schema: serde_json::json!({"type":"object"}),
            requires_approval: false,
        };
        let provider = LocalProvider::with_benchmark_tool_capabilities(
            LiteRouterConfig {
                api_key: String::new(),
                base_url: "http://127.0.0.1:1/v1".into(),
                model: "slm".into(),
            },
            vec![tool.clone()],
        )
        .unwrap();
        assert!(provider.supports_tool_calls());
        assert!(LocalProvider::with_benchmark_tool_capabilities(
            LiteRouterConfig {
                api_key: String::new(),
                base_url: "http://10.0.0.2:1/v1".into(),
                model: "slm".into(),
            },
            vec![tool],
        )
        .is_err());
    }
}
