//! Shared read-only collectors for the hive snapshot and the EvaPulse daemon.
//!
//! Both the IPC projection and the background pulse need the same committed
//! inputs: the bounded `child.workflow` window, the persistent agent roles, and
//! the dispatch/usage observations of the active model route. Keeping the
//! collection here means the panel and the daemon can never disagree about the
//! budget or about which route is primary.

use std::collections::{BTreeMap, BTreeSet};

use evohime_hive_contract::{HiveJournalProvider, WorkspaceProvider};
use evohime_model_gateway::{ModelGatewayConfig, ProviderProfileId};
use serde::{Deserialize, Serialize};

use crate::state::{
    custom_daily_cost_nano_usd, deepseek_daily_cost_nano_usd, HiveObservation, HIVE_DAY_WINDOW_MS,
    HIVE_HOUR_WINDOW_MS, HIVE_MINUTE_WINDOW_MS,
};

/// Bounded replay window used for the hive projection.
pub const HIVE_REPLAY_WINDOW: u32 = 512;

/// Lifecycle state deserialized from `child.workflow` event payloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HiveChildState {
    /// Child request was created and validated.
    Created,
    /// Child request is waiting to run.
    Queued,
    /// Child execution is in progress.
    Running,
    /// Returned report is being checked against the contract.
    Validating,
    /// Checks passed but parent approval is still pending.
    WaitingParentAcceptance,
    /// Required checks passed and the parent approved the result.
    Accepted,
    /// Parent rejected the child report.
    Rejected,
    /// Child execution or report validation failed.
    Failed,
    /// Child execution was cancelled.
    Cancelled,
    /// Child lease or execution deadline expired.
    TimedOut,
    /// Owner or runtime aborted the child.
    Aborted,
    /// A required check failed and the result needs revision.
    RevisePlan,
}

/// Minimal local projection deserialized from `HiveEventRecord.payload`
/// without depending on Core's `ChildProjection` type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MinimalChildWorkflowPayload {
    /// Identifier of the delegated child task.
    pub child_task_id: String,
    /// Identifier of the parent task.
    pub parent_task_id: String,
    /// Role assigned to the child worker.
    pub role: String,
    /// Human-readable Russian name assigned to the child worker.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Current lifecycle state of the child task.
    pub state: HiveChildState,
    /// Whether the child task was moved to dead-letter.
    #[serde(default)]
    pub dead_letter: bool,
    /// Delegation depth of the child task.
    #[serde(default)]
    pub depth: u8,
    /// Number of sub-agents spawned by this worker.
    #[serde(default)]
    pub spawned_subagents: u32,
    /// Planned sub-agent ceiling for this worker.
    #[serde(default)]
    pub planned_ceiling: u32,
    /// Stable project world identifier owning this child task, when known.
    #[serde(default)]
    pub project_id: Option<String>,
}

/// Returns `"hive"` when an isolated Hive route is present and configured.
pub fn isolated_hive_route_name(config: Option<&ModelGatewayConfig>) -> Option<String> {
    let config = config?;
    config
        .routes
        .get("hive")
        .filter(|route| route.configured())
        .map(|_| "hive".to_owned())
}

/// Returns `"hive_fallback"` when an isolated Hive fallback route is present and configured.
pub fn isolated_hive_fallback_route_name(config: Option<&ModelGatewayConfig>) -> Option<String> {
    let config = config?;
    config
        .routes
        .get("hive_fallback")
        .filter(|route| route.configured())
        .map(|_| "hive_fallback".to_owned())
}

fn route_matches_profile(route: &evohime_model_gateway::ModelRouteConfig, profile: &str) -> bool {
    route
        .provider_profile_id
        .is_some_and(|id| id.as_str().eq_ignore_ascii_case(profile))
        || route.provider.as_str().eq_ignore_ascii_case(profile)
}

/// Resolves the isolated `"hive"` route when configured.
///
/// Hive never falls back to global chat routes or global provider API keys:
/// if the isolated `"hive"` route is missing or does not match the requested
/// `hive_provider_profile`, this returns `None`.
pub fn hive_route_name(
    config: Option<&ModelGatewayConfig>,
    hive_provider_profile: Option<&str>,
) -> Option<String> {
    let profile = hive_provider_profile
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let hive_route = isolated_hive_route_name(config)?;
    let matches_requested = match (profile, config.and_then(|c| c.routes.get(&hive_route))) {
        (Some(requested), Some(route)) => route_matches_profile(route, requested),
        _ => true,
    };
    matches_requested.then_some(hive_route)
}

/// Resolves the isolated `"hive_fallback"` route when configured.
pub fn hive_fallback_route_name(
    config: Option<&ModelGatewayConfig>,
    hive_fallback_provider_profile: Option<&str>,
) -> Option<String> {
    let profile = hive_fallback_provider_profile
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let fallback_route = isolated_hive_fallback_route_name(config)?;
    let matches_requested = match (profile, config.and_then(|c| c.routes.get(&fallback_route))) {
        (Some(requested), Some(route)) => route_matches_profile(route, requested),
        _ => true,
    };
    matches_requested.then_some(fallback_route)
}

fn effective_model_name(route_default: &str, override_model: Option<&str>) -> String {
    override_model
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| route_default.trim())
        .to_owned()
}

/// Reads the authoritative non-secret live Hive routes from Core when available.
/// The daemon startup config is only a fallback for offline/test adapters.
/// Never reapply startup environment credentials to a live Core route.
pub async fn effective_hive_gateway_config(
    journal: &dyn HiveJournalProvider,
    bootstrap: Option<&ModelGatewayConfig>,
    settings: &crate::settings::HiveSettings,
) -> Option<ModelGatewayConfig> {
    let live_config = journal.active_hive_gateway_config().await;
    let is_live = live_config.is_some();
    let mut config = live_config.or_else(|| bootstrap.cloned())?;
    if !is_live {
        config.apply_hive_route_overrides(
            settings.hive_provider_profile.as_deref(),
            settings.hive_model.as_deref(),
        );
        config.apply_hive_fallback_route_overrides(
            settings.hive_fallback_provider_profile.as_deref(),
            settings.hive_fallback_model.as_deref(),
        );
    }
    config.apply_hive_route_limits_with_schedule(
        "hive",
        settings.hive_provider_limits,
        settings.hive_daily_token_quota,
        settings.primary_reset_schedule(),
    );
    config.apply_hive_route_limits_with_schedule(
        "hive_fallback",
        settings.hive_fallback_provider_limits,
        settings.hive_fallback_daily_token_quota,
        settings.fallback_reset_schedule(),
    );
    config.apply_hive_request_interval(settings.hive_request_interval_ms);
    config.apply_hive_route_model_weights(
        "hive",
        settings
            .active_model_token_weights(false)
            .into_iter()
            .map(|(model, weights)| {
                (
                    model,
                    weights.token_multiplier,
                    weights.cache_token_multiplier,
                )
            }),
    );
    config.apply_hive_route_model_weights(
        "hive_fallback",
        settings
            .active_model_token_weights(true)
            .into_iter()
            .map(|(model, weights)| {
                (
                    model,
                    weights.token_multiplier,
                    weights.cache_token_multiplier,
                )
            }),
    );
    Some(config)
}

/// Reads the official LiteRouter quota state for Hive's isolated primary route.
///
/// The shared account client rejects custom endpoints and caches successful
/// responses for at least one minute, so this never leaks the credential to a
/// non-official origin and never polls on every daemon tick.
pub async fn hive_literouter_quota_state(
    config: Option<&ModelGatewayConfig>,
    hive_provider_profile: Option<&str>,
    hive_model: Option<&str>,
    now_ms: i64,
) -> Option<evohime_model_gateway::literouter_account::QuotaState> {
    let config = config?;
    let route_name = hive_route_name(Some(config), hive_provider_profile)?;
    let route = config.routes.get(&route_name)?;
    if route.provider != evohime_model_gateway::providers::ProviderKind::LiteRouter {
        return None;
    }
    let selected = hive_model
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let model = effective_model_name(&route.literouter.model, selected.as_deref());
    let snapshot = evohime_model_gateway::literouter_account::account_snapshot(&route.literouter)
        .await
        .ok()?;
    Some(evohime_model_gateway::literouter_account::quota_state(
        &snapshot.balance,
        &model,
        now_ms,
    ))
}

/// Collects configured provider limits and committed usage strictly for Hive's
/// own isolated `"hive"` route.
///
/// When Hive is not configured, global routes and global chat models are never
/// substituted: the returned observation leaves provider, model, and caps unset.
pub async fn build_hive_observation_for_hive(
    journal: &dyn HiveJournalProvider,
    gateway_config: Option<&ModelGatewayConfig>,
    workspace_provider: Option<&dyn WorkspaceProvider>,
    hive_provider_profile: Option<&str>,
    hive_model: Option<&str>,
    now_ms: i64,
) -> HiveObservation {
    let mut observation = HiveObservation {
        now_ms,
        ..HiveObservation::default()
    };
    let _shell_selected_model =
        workspace_provider.and_then(|provider| provider.selected_model_name());
    let (tasks_today, average_task_time_sec) = journal.task_metrics(now_ms).await;
    observation.tasks_today = tasks_today;
    observation.average_task_time_sec = average_task_time_sec;
    let Some(config) = gateway_config else {
        return observation;
    };
    let hive_profile = hive_provider_profile
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let route_name = hive_route_name(Some(config), hive_profile);
    let Some(route_name) = route_name else {
        return observation;
    };
    let Some(route) = config.routes.get(&route_name) else {
        return observation;
    };
    // The ledger records the transport kind, so dispatch counters must be
    // queried by that exact value. The vendor profile is the readable identity
    // and decides whether the DeepSeek tariff applies.
    let transport = route.provider.as_str();
    let profile = route.provider_profile_id;
    let provider = profile
        .map_or(transport, |profile| profile.as_str())
        .to_owned();
    // Hive uses only its own model override or the isolated `"hive"` route's
    // configured model; global chat model selection never leaks into Hive.
    let effective_selected = hive_model
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let model = effective_model_name(&route.literouter.model, effective_selected.as_deref());
    let limits = route.effective_limits(&model);
    observation.provider = provider;
    observation.model = model.clone();
    let day_start_ms = observation.now_ms.div_euclid(HIVE_DAY_WINDOW_MS) * HIVE_DAY_WINDOW_MS;
    if let Some(custom_pricing) = route
        .model_rate_limits
        .get(&model)
        .and_then(|cfg| cfg.pricing)
    {
        if let Ok(usage) = journal
            .model_usage_since(day_start_ms, transport, &model)
            .await
        {
            observation.daily_cost_nano_usd = custom_daily_cost_nano_usd(&custom_pricing, &usage);
            observation.daily_cost_available = observation.daily_cost_nano_usd.is_some();
        }
    } else if profile == Some(ProviderProfileId::DeepSeek) {
        if let Ok(usage) = journal
            .model_usage_since(day_start_ms, transport, &model)
            .await
        {
            observation.daily_cost_nano_usd = deepseek_daily_cost_nano_usd(&model, &usage);
            observation.daily_cost_available = observation.daily_cost_nano_usd.is_some();
        }
    }
    if let Some(quota) = route.daily_token_quota {
        observation.daily_token_quota = Some(quota);
        observation.quota_reset_utc_midnight = route.quota_reset_utc_midnight;
        let start_ms = route
            .effective_reset_schedule()
            .window_start_ms(observation.now_ms);
        if let Ok(used) = route_tokens_used(journal, route, start_ms, &route_name).await {
            observation.daily_tokens_used = used;
        }
    }
    observation.minute_cap = limits.rpm;
    observation.hour_cap = limits.rph;
    observation.four_hour_cap = limits.rp4h;
    observation.day_cap = limits.rpd;

    let per_model_limits = route
        .model_rate_limits
        .get(&model)
        .is_some_and(|entry| entry.enabled);
    let dispatch_model_scope = if per_model_limits { model.as_str() } else { "" };

    if let Ok(windows) = journal
        .model_dispatch_windows(
            transport,
            dispatch_model_scope,
            observation.now_ms,
            HIVE_MINUTE_WINDOW_MS,
            HIVE_HOUR_WINDOW_MS,
            HIVE_DAY_WINDOW_MS,
        )
        .await
    {
        observation.history_available = true;
        observation.requests_last_minute = u64::from(windows.last_minute);
        observation.requests_last_hour = u64::from(windows.last_hour);
        observation.requests_last_4_hours = u64::from(windows.last_4_hours);
        observation.requests_last_day = u64::from(windows.last_day);
        observation.oldest_minute_dispatch_ms = windows.oldest_minute_ms;
        observation.oldest_hour_dispatch_ms = windows.oldest_hour_ms;
        observation.oldest_4_hours_dispatch_ms = windows.oldest_4_hours_ms;
        observation.oldest_day_dispatch_ms = windows.oldest_day_ms;
    }

    if let Some(fallback_route) = config
        .routes
        .get("hive_fallback")
        .filter(|r| r.configured())
    {
        let fallback_transport = fallback_route.provider.as_str();
        let fallback_identity = fallback_route
            .provider_profile_id
            .map_or(fallback_transport, |p| p.as_str())
            .to_owned();
        if fallback_identity != observation.provider {
            observation.fallback_provider = Some(fallback_identity);
            let fb_model = fallback_route.literouter.model.trim();
            if !fb_model.is_empty() {
                observation.fallback_model = Some(fb_model.to_owned());
            }
            let fb_start_ms = fallback_route
                .effective_reset_schedule()
                .window_start_ms(observation.now_ms);
            let used = route_tokens_used(journal, fallback_route, fb_start_ms, "hive_fallback")
                .await
                .unwrap_or(0);
            observation.fallback_tokens_used = used;
            if let Some(quota) = fallback_route.daily_token_quota {
                observation.fallback_daily_token_quota = Some(quota);
                observation.fallback_quota_reset_utc_midnight =
                    fallback_route.quota_reset_utc_midnight;
                observation.fallback_tokens_remaining = Some(quota.saturating_sub(used));
            }
        }
    }

    observation
}

async fn route_tokens_used(
    journal: &dyn HiveJournalProvider,
    route: &evohime_model_gateway::config::ModelRouteConfig,
    start_ms: i64,
    route_scope: &str,
) -> Result<u64, evohime_hive_contract::HiveContractError> {
    if route.has_custom_token_weights() {
        let rows = journal
            .route_model_tokens_since(start_ms, route_scope)
            .await?;
        Ok(rows.into_iter().fold(0u64, |acc, row| {
            acc.saturating_add(route.weight_model_tokens(
                &row.model,
                row.prompt_tokens,
                row.completion_tokens,
                row.cached_prompt_tokens,
            ))
        }))
    } else {
        journal.route_tokens_since(start_ms, route_scope).await
    }
}

/// Replays the bounded child projection window.
///
/// Later records for the same child replace earlier ones; terminal projections
/// are retained so the pulse can report a failure that just happened.
pub async fn replay_hive_projections(
    journal: &dyn HiveJournalProvider,
) -> Vec<MinimalChildWorkflowPayload> {
    let records = journal
        .replay_recent_events_by_types(
            evohime_hive_contract::HIVE_PROJECTION_EVENT_TYPES,
            HIVE_REPLAY_WINDOW as usize,
        )
        .await
        .unwrap_or_default();
    let mut by_child: BTreeMap<String, MinimalChildWorkflowPayload> = BTreeMap::new();
    for record in records {
        if record.event_type == "child.workflow" {
            if let Ok(projection) =
                serde_json::from_slice::<MinimalChildWorkflowPayload>(&record.payload)
            {
                by_child.insert(projection.child_task_id.clone(), projection);
            }
            continue;
        }
        if let Some(terminal_state) = terminal_child_state_for_event(&record.event_type) {
            let terminal_task_id = resolve_event_task_id(&record.task_id, &record.payload);
            if let Some(terminal_task_id) = terminal_task_id {
                let parents: BTreeMap<String, String> = by_child
                    .values()
                    .map(|p| (p.child_task_id.clone(), p.parent_task_id.clone()))
                    .collect();
                for projection in by_child.values_mut() {
                    if !is_terminal_child_state(projection.state)
                        && (projection.child_task_id == terminal_task_id
                            || projection.parent_task_id == terminal_task_id
                            || projection_root_task(&projection.child_task_id, &parents)
                                == terminal_task_id)
                    {
                        projection.state = terminal_state;
                    }
                }
            }
        }
    }
    let parents: BTreeMap<String, String> = by_child
        .values()
        .map(|projection| {
            (
                projection.child_task_id.clone(),
                projection.parent_task_id.clone(),
            )
        })
        .collect();
    let roots: BTreeSet<String> = by_child
        .keys()
        .map(|child| projection_root_task(child, &parents))
        .collect();
    let hive_roots: BTreeSet<String> = journal
        .filter_hive_root_tasks(roots.into_iter().collect())
        .await
        .into_iter()
        .collect();
    by_child
        .into_values()
        .filter(|projection| {
            hive_roots.contains(&projection_root_task(&projection.child_task_id, &parents))
        })
        .collect()
}

/// Marks any non-terminal `child.workflow` projections left in the replay window
/// from a previous Core process as `Aborted` on startup.
///
/// Must run once during Core startup before new child tasks are spawned so that
/// orphaned `Running`/`Queued` records from a crash or update cannot appear as
/// active agents in a fresh session.
pub async fn reconcile_stale_hive_children_on_startup(journal: &dyn HiveJournalProvider) -> usize {
    let records = journal
        .replay_recent_events_by_types(
            evohime_hive_contract::HIVE_PROJECTION_EVENT_TYPES,
            HIVE_REPLAY_WINDOW as usize,
        )
        .await
        .unwrap_or_default();
    let mut by_child: BTreeMap<String, MinimalChildWorkflowPayload> = BTreeMap::new();
    for record in records {
        if record.event_type == "child.workflow" {
            if let Ok(projection) =
                serde_json::from_slice::<MinimalChildWorkflowPayload>(&record.payload)
            {
                by_child.insert(projection.child_task_id.clone(), projection);
            }
            continue;
        }
        if let Some(terminal_state) = terminal_child_state_for_event(&record.event_type) {
            if let Some(terminal_task_id) = resolve_event_task_id(&record.task_id, &record.payload)
            {
                let parents: BTreeMap<String, String> = by_child
                    .values()
                    .map(|p| (p.child_task_id.clone(), p.parent_task_id.clone()))
                    .collect();
                for projection in by_child.values_mut() {
                    if !is_terminal_child_state(projection.state)
                        && (projection.child_task_id == terminal_task_id
                            || projection.parent_task_id == terminal_task_id
                            || projection_root_task(&projection.child_task_id, &parents)
                                == terminal_task_id)
                    {
                        projection.state = terminal_state;
                    }
                }
            }
        }
    }
    let mut reconciled = 0usize;
    for mut projection in by_child.into_values() {
        if is_terminal_child_state(projection.state) {
            continue;
        }
        projection.state = HiveChildState::Aborted;
        if let Ok(bytes) = serde_json::to_vec(&projection) {
            let audit_task_id = if projection.parent_task_id.trim().is_empty() {
                projection.child_task_id.as_str()
            } else {
                projection.parent_task_id.as_str()
            };
            if journal
                .record_audit(audit_task_id, "child.workflow", &bytes)
                .await
                .is_ok()
            {
                reconciled += 1;
            }
        }
    }
    reconciled
}

/// Maps terminal task lifecycle events to the corresponding `HiveChildState`.
pub(crate) fn terminal_child_state_for_event(event_type: &str) -> Option<HiveChildState> {
    match event_type {
        "task.completed" => Some(HiveChildState::Accepted),
        "task.failed" => Some(HiveChildState::Failed),
        "task.stopped" => Some(HiveChildState::Cancelled),
        _ => None,
    }
}

/// Returns true when a child projection is already in a terminal state.
pub(crate) fn is_terminal_child_state(state: HiveChildState) -> bool {
    matches!(
        state,
        HiveChildState::Accepted
            | HiveChildState::Rejected
            | HiveChildState::Failed
            | HiveChildState::Cancelled
            | HiveChildState::TimedOut
            | HiveChildState::Aborted
    )
}

/// Extracts a task ID from the record header or falls back to the JSON payload.
pub(crate) fn resolve_event_task_id(record_task_id: &str, payload: &[u8]) -> Option<String> {
    let trimmed = record_task_id.trim();
    if !trimmed.is_empty() {
        return Some(trimmed.to_owned());
    }
    let value = serde_json::from_slice::<serde_json::Value>(payload).ok()?;
    if let Some(id) = value.get("task_id").and_then(|v| v.as_str()) {
        return Some(id.to_owned());
    }
    for variant in ["TaskCompleted", "TaskFailed", "TaskStopped", "ToolStarted"] {
        if let Some(id) = value
            .get(variant)
            .and_then(|inner| inner.get("task_id"))
            .and_then(|v| v.as_str())
        {
            return Some(id.to_owned());
        }
    }
    None
}

/// Resolves the task that started the whole child subtree.
pub(crate) fn projection_root_task(
    child_task_id: &str,
    parents: &BTreeMap<String, String>,
) -> String {
    let mut current = child_task_id;
    for _ in 0..8 {
        let Some(parent) = parents.get(current) else {
            return current.to_string();
        };
        if !parents.contains_key(parent) {
            return parent.clone();
        }
        current = parent;
    }
    current.to_string()
}

/// Lists active role profiles from the persistent agent registry.
pub async fn persistent_agent_roles(journal: &dyn HiveJournalProvider) -> Vec<String> {
    journal.persistent_agent_roles().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_hive_contract::{
        BoxFuture, HiveContractError, HiveDispatchWindows, HiveEventRecord, HiveModelUsage,
        HiveWorktreeLeaseRequest,
    };
    use std::collections::HashMap;

    struct MockJournal {
        events: Vec<HiveEventRecord>,
        hive_roots: Vec<String>,
    }

    impl HiveJournalProvider for MockJournal {
        fn latest_sequence(&self) -> BoxFuture<'_, i64> {
            Box::pin(async move { self.events.last().map_or(0, |e| e.sequence_id) })
        }

        fn replay_events(
            &self,
            after_sequence: i64,
            limit: usize,
        ) -> BoxFuture<'_, Result<Vec<HiveEventRecord>, HiveContractError>> {
            Box::pin(async move {
                Ok(self
                    .events
                    .iter()
                    .filter(|event| event.sequence_id > after_sequence)
                    .take(limit)
                    .cloned()
                    .collect())
            })
        }

        fn replay_recent_events_by_types<'a>(
            &'a self,
            event_types: &'a [&'a str],
            limit: usize,
        ) -> BoxFuture<'a, Result<Vec<HiveEventRecord>, HiveContractError>> {
            Box::pin(async move {
                let mut filtered: Vec<HiveEventRecord> = self
                    .events
                    .iter()
                    .filter(|event| event_types.contains(&event.event_type.as_str()))
                    .rev()
                    .take(limit)
                    .cloned()
                    .collect();
                filtered.reverse();
                Ok(filtered)
            })
        }

        fn record_audit<'a>(
            &'a self,
            _task_id: &'a str,
            _event_type: &'a str,
            _payload: &'a [u8],
        ) -> BoxFuture<'a, Result<(), HiveContractError>> {
            Box::pin(async { Ok(()) })
        }

        fn prune_signal_records<'a>(
            &'a self,
            _event_types: &'a [&'a str],
            _keep_limit: usize,
        ) -> BoxFuture<'a, ()> {
            Box::pin(async {})
        }

        fn load_hive_settings_json(
            &self,
        ) -> BoxFuture<'_, Result<Option<serde_json::Value>, HiveContractError>> {
            Box::pin(async { Ok(None) })
        }

        fn save_hive_settings_json<'a>(
            &'a self,
            _settings: &'a serde_json::Value,
        ) -> BoxFuture<'a, Result<(), HiveContractError>> {
            Box::pin(async { Ok(()) })
        }

        fn persistent_agent_roles(&self) -> BoxFuture<'_, Vec<String>> {
            Box::pin(async { Vec::new() })
        }

        fn task_metrics(&self, _now_ms: i64) -> BoxFuture<'_, (u32, u64)> {
            Box::pin(async { (0, 0) })
        }

        fn filter_hive_root_tasks(&self, roots: Vec<String>) -> BoxFuture<'_, Vec<String>> {
            Box::pin(async move {
                roots
                    .into_iter()
                    .filter(|root| self.hive_roots.contains(root))
                    .collect()
            })
        }

        fn model_dispatch_windows<'a>(
            &'a self,
            _provider: &'a str,
            _model: &'a str,
            _now_ms: i64,
            _minute_window_ms: i64,
            _hour_window_ms: i64,
            _day_window_ms: i64,
        ) -> BoxFuture<'a, Result<HiveDispatchWindows, HiveContractError>> {
            Box::pin(async { Ok(HiveDispatchWindows::default()) })
        }

        fn model_usage_since<'a>(
            &'a self,
            _start_ms: i64,
            _provider: &'a str,
            _model: &'a str,
        ) -> BoxFuture<'a, Result<Vec<HiveModelUsage>, HiveContractError>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn route_tokens_since<'a>(
            &'a self,
            _start_ms: i64,
            _route_scope: &'a str,
        ) -> BoxFuture<'a, Result<u64, HiveContractError>> {
            Box::pin(async { Ok(0) })
        }

        fn register_worktree_lease(&self, _request: HiveWorktreeLeaseRequest) -> BoxFuture<'_, ()> {
            Box::pin(async {})
        }

        fn has_active_workflow_run<'a>(&'a self, _task_id: &'a str) -> BoxFuture<'a, bool> {
            Box::pin(async { false })
        }

        fn mark_worktree_cleanup_pending<'a>(&'a self, _worktree_id: &'a str) -> BoxFuture<'a, ()> {
            Box::pin(async {})
        }
    }

    #[tokio::test]
    async fn replay_hive_projections_deserializes_minimal_payload_and_filters_roots() {
        let hive_payload = serde_json::json!({
            "child_task_id": "child-1",
            "parent_task_id": "eva-pulse-root-1",
            "role": "researcher",
            "state": "running",
            "depth": 1,
            "spawned_subagents": 1,
            "planned_ceiling": 2
        });
        let chat_payload = serde_json::json!({
            "child_task_id": "child-2",
            "parent_task_id": "chat-root-1",
            "role": "reviewer",
            "state": "running"
        });
        let journal = MockJournal {
            events: vec![
                HiveEventRecord {
                    sequence_id: 1,
                    task_id: "child-1".into(),
                    event_type: "child.workflow".into(),
                    payload: serde_json::to_vec(&hive_payload).expect("json"),
                    created_at_ms: 1000,
                },
                HiveEventRecord {
                    sequence_id: 2,
                    task_id: "child-2".into(),
                    event_type: "child.workflow".into(),
                    payload: serde_json::to_vec(&chat_payload).expect("json"),
                    created_at_ms: 1001,
                },
            ],
            hive_roots: vec!["eva-pulse-root-1".into()],
        };

        let projections = replay_hive_projections(&journal).await;
        assert_eq!(projections.len(), 1);
        assert_eq!(projections[0].child_task_id, "child-1");
        assert_eq!(projections[0].state, HiveChildState::Running);
    }

    #[tokio::test]
    async fn replay_hive_projections_marks_active_children_failed_when_root_fails() {
        let hive_payload = serde_json::json!({
            "child_task_id": "child-1",
            "parent_task_id": "eva-pulse-root-1",
            "role": "plan_verifier",
            "state": "running"
        });
        let journal = MockJournal {
            events: vec![
                HiveEventRecord {
                    sequence_id: 1,
                    task_id: "child-1".into(),
                    event_type: "child.workflow".into(),
                    payload: serde_json::to_vec(&hive_payload).expect("json"),
                    created_at_ms: 1000,
                },
                HiveEventRecord {
                    sequence_id: 2,
                    task_id: "eva-pulse-root-1".into(),
                    event_type: "task.failed".into(),
                    payload: br#"{"task_id":"eva-pulse-root-1","error":"bad_key"}"#.to_vec(),
                    created_at_ms: 1001,
                },
            ],
            hive_roots: vec!["eva-pulse-root-1".into()],
        };

        let projections = replay_hive_projections(&journal).await;
        assert_eq!(projections.len(), 1);
        assert_eq!(projections[0].state, HiveChildState::Failed);
    }

    #[tokio::test]
    async fn replay_hive_projections_retains_running_child_beyond_512_noise_events() {
        let hive_payload = serde_json::json!({
            "child_task_id": "child-long-1",
            "parent_task_id": "eva-pulse-root-1",
            "role": "researcher",
            "display_name": "Исследователь карты Улья",
            "state": "running"
        });
        let mut events = vec![HiveEventRecord {
            sequence_id: 1,
            task_id: "eva-pulse-root-1".into(),
            event_type: "child.workflow".into(),
            payload: serde_json::to_vec(&hive_payload).expect("json"),
            created_at_ms: 1000,
        }];
        for seq in 2..=650_i64 {
            events.push(HiveEventRecord {
                sequence_id: seq,
                task_id: "child-long-1".into(),
                event_type: "tool.started".into(),
                payload: br#"{"tool_name":"read"}"#.to_vec(),
                created_at_ms: 1000 + seq,
            });
        }
        let journal = MockJournal {
            events,
            hive_roots: vec!["eva-pulse-root-1".into()],
        };

        let projections = replay_hive_projections(&journal).await;
        assert_eq!(projections.len(), 1);
        assert_eq!(projections[0].child_task_id, "child-long-1");
        assert_eq!(projections[0].state, HiveChildState::Running);
    }

    #[tokio::test]
    async fn account_quota_lookup_rejects_non_official_endpoint_without_network() {
        let mut routes = HashMap::new();
        routes.insert(
            "hive".to_owned(),
            evohime_model_gateway::ModelRouteConfig::literouter(
                "hive-test-key",
                "http://localhost:1234",
                "model:free",
            ),
        );
        let config = ModelGatewayConfig {
            default_route: "hive".to_owned(),
            routes,
        };
        assert!(
            hive_literouter_quota_state(Some(&config), Some("literouter"), None, 1_000)
                .await
                .is_none()
        );
    }

    #[test]
    fn hive_route_name_uses_only_isolated_hive_route_never_global_routes() {
        let mut routes = HashMap::new();
        routes.insert(
            "hive".to_owned(),
            evohime_model_gateway::ModelRouteConfig::openai_compatible(
                "sk-hive",
                "https://api.rout.my/v1",
                "",
            )
            .with_provider_profile(ProviderProfileId::Rout, None),
        );
        routes.insert(
            "literouter".to_owned(),
            evohime_model_gateway::ModelRouteConfig::literouter(
                "lr-key",
                "https://api.literouter.com/v1",
                "glm-5.3-flash-cheap:free",
            ),
        );
        let config = ModelGatewayConfig {
            default_route: "literouter".to_owned(),
            routes,
        };

        assert_eq!(hive_route_name(Some(&config), Some("literouter")), None);
        assert_eq!(
            hive_route_name(Some(&config), Some("rout")).as_deref(),
            Some("hive")
        );
        assert_eq!(
            hive_route_name(Some(&config), None).as_deref(),
            Some("hive")
        );
    }

    #[tokio::test]
    async fn reconcile_stale_hive_children_marks_orphaned_running_child_aborted() {
        let journal = MockJournal {
            events: vec![HiveEventRecord {
                sequence_id: 1,
                task_id: "eva-pulse-root-1".into(),
                event_type: "child.workflow".into(),
                payload: br#"{"child_task_id":"child-stale","parent_task_id":"eva-pulse-root-1","role":"plan_reviewer","state":"running"}"#.to_vec(),
                created_at_ms: 1_000,
            }],
            hive_roots: vec!["eva-pulse-root-1".into()],
        };
        // MockJournal::record_audit is a no-op, so test with an interior-mutable journal:
        struct RecordingJournal {
            events: std::sync::Mutex<Vec<HiveEventRecord>>,
            hive_roots: Vec<String>,
        }
        impl HiveJournalProvider for RecordingJournal {
            fn latest_sequence(&self) -> BoxFuture<'_, i64> {
                Box::pin(async move {
                    self.events
                        .lock()
                        .expect("events lock")
                        .last()
                        .map_or(0, |e| e.sequence_id)
                })
            }
            fn replay_events(
                &self,
                _after_sequence: i64,
                _limit: usize,
            ) -> BoxFuture<'_, Result<Vec<HiveEventRecord>, HiveContractError>> {
                Box::pin(async move { Ok(self.events.lock().expect("events lock").clone()) })
            }
            fn record_audit<'a>(
                &'a self,
                task_id: &'a str,
                event_type: &'a str,
                payload: &'a [u8],
            ) -> BoxFuture<'a, Result<(), HiveContractError>> {
                let task_id = task_id.to_owned();
                let event_type = event_type.to_owned();
                let payload = payload.to_vec();
                Box::pin(async move {
                    let mut events = self.events.lock().expect("events lock");
                    let seq = events.last().map_or(1, |e| e.sequence_id + 1);
                    events.push(HiveEventRecord {
                        sequence_id: seq,
                        task_id,
                        event_type,
                        payload,
                        created_at_ms: 2_000,
                    });
                    Ok(())
                })
            }
            fn prune_signal_records<'a>(
                &'a self,
                _event_types: &'a [&'a str],
                _keep_limit: usize,
            ) -> BoxFuture<'a, ()> {
                Box::pin(async {})
            }
            fn load_hive_settings_json(
                &self,
            ) -> BoxFuture<'_, Result<Option<serde_json::Value>, HiveContractError>> {
                Box::pin(async { Ok(None) })
            }
            fn save_hive_settings_json<'a>(
                &'a self,
                _value: &'a serde_json::Value,
            ) -> BoxFuture<'a, Result<(), HiveContractError>> {
                Box::pin(async { Ok(()) })
            }
            fn filter_hive_root_tasks(&self, task_ids: Vec<String>) -> BoxFuture<'_, Vec<String>> {
                Box::pin(async move {
                    task_ids
                        .into_iter()
                        .filter(|id| self.hive_roots.contains(id))
                        .collect()
                })
            }
            fn persistent_agent_roles(&self) -> BoxFuture<'_, Vec<String>> {
                Box::pin(async { Vec::new() })
            }
            fn task_metrics(&self, _now_ms: i64) -> BoxFuture<'_, (u32, u64)> {
                Box::pin(async { (0, 0) })
            }
            fn model_dispatch_windows<'a>(
                &'a self,
                _provider: &'a str,
                _model: &'a str,
                _now_ms: i64,
                _minute_window_ms: i64,
                _hour_window_ms: i64,
                _day_window_ms: i64,
            ) -> BoxFuture<'a, Result<HiveDispatchWindows, HiveContractError>> {
                Box::pin(async { Ok(HiveDispatchWindows::default()) })
            }
            fn model_usage_since<'a>(
                &'a self,
                _start_ms: i64,
                _provider: &'a str,
                _model: &'a str,
            ) -> BoxFuture<'a, Result<Vec<HiveModelUsage>, HiveContractError>> {
                Box::pin(async { Ok(Vec::new()) })
            }
            fn route_tokens_since<'a>(
                &'a self,
                _start_ms: i64,
                _route_scope: &'a str,
            ) -> BoxFuture<'a, Result<u64, HiveContractError>> {
                Box::pin(async { Ok(0) })
            }
            fn register_worktree_lease(
                &self,
                _request: HiveWorktreeLeaseRequest,
            ) -> BoxFuture<'_, ()> {
                Box::pin(async {})
            }
            fn has_active_workflow_run<'a>(&'a self, _task_id: &'a str) -> BoxFuture<'a, bool> {
                Box::pin(async { false })
            }
            fn mark_worktree_cleanup_pending<'a>(
                &'a self,
                _worktree_id: &'a str,
            ) -> BoxFuture<'a, ()> {
                Box::pin(async {})
            }
        }

        let _ = journal;
        let recording = RecordingJournal {
            events: std::sync::Mutex::new(vec![HiveEventRecord {
                sequence_id: 1,
                task_id: "eva-pulse-root-1".into(),
                event_type: "child.workflow".into(),
                payload: br#"{"child_task_id":"child-stale","parent_task_id":"eva-pulse-root-1","role":"plan_reviewer","state":"running"}"#.to_vec(),
                created_at_ms: 1_000,
            }]),
            hive_roots: vec!["eva-pulse-root-1".into()],
        };

        let reconciled = reconcile_stale_hive_children_on_startup(&recording).await;
        assert_eq!(reconciled, 1);

        let projections = replay_hive_projections(&recording).await;
        assert_eq!(projections.len(), 1);
        assert_eq!(projections[0].state, HiveChildState::Aborted);
    }
}
