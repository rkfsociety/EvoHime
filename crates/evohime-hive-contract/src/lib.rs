#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]
#![warn(missing_docs)]

//! Minimal boundary traits, error types, and DTOs between `evohime-hive` and
//! `evohime-core`.
//!
//! `evohime-hive` depends only on this contract crate; `evohime-core` implements
//! these traits to supply durable journal access, task dispatch, and workspace
//! configuration without exposing Core internals to the Hive.

use std::future::Future;
use std::pin::Pin;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Shared typed Survey city blueprint and structural validation.
pub mod city_blueprint;
/// Bounded composable termination condition algebra.
pub mod composable_termination_conditions;
pub mod control;
pub mod honeycomb;
/// Project-scoped manual specialist bindings and immutable assignment evidence.
pub mod project_specialists;
pub mod pulse_boundary;
pub mod settings;
pub mod state;
/// Bounded team coordination policies and strategy contracts.
pub mod team_coordination_policies;
/// Bounded team coordinator contract and routing proposals.
pub mod team_coordinator;
/// Bounded team resource budget contracts and validation.
pub mod team_resource_budget;
/// Bounded team SOP protocol contracts and session state machine.
pub mod team_sop_protocols;

pub use settings::HiveProjectPermissions;

/// Boxed `Send` future used for object-safe async contract traits.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Typed error returned across the `evohime-hive` / `evohime-core` boundary.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HiveContractError {
    /// Durable journal or configuration storage operation failed.
    #[error("hive storage error: {0}")]
    Storage(String),
    /// Coordinator failed to accept or dispatch a Hive task.
    #[error("hive dispatch error: {0}")]
    Dispatch(String),
    /// Serialization or deserialization across the boundary failed.
    #[error("hive serialization error: {0}")]
    Serialization(String),
    /// Caller supplied invalid or out-of-bounds contract input.
    #[error("hive invalid input: {0}")]
    InvalidInput(String),
    /// Required Core capability or route is currently unavailable.
    #[error("hive dependency unavailable: {0}")]
    Unavailable(String),
}

/// Minimal projection of a durable journal event needed by Hive observers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiveEventRecord {
    /// Monotonic journal sequence identifier.
    pub sequence_id: i64,
    /// Task identifier associated with the event.
    pub task_id: String,
    /// Machine-readable event type (e.g. `child.workflow`, `eva_pulse.signal.accepted`).
    pub event_type: String,
    /// Raw JSON payload bytes.
    pub payload: Vec<u8>,
    /// Event timestamp in Unix milliseconds.
    pub created_at_ms: i64,
}

/// Aggregated token usage for a single model within one Hive route scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiveRouteModelTokens {
    /// Model identifier from the immutable context ledger, or empty when unknown.
    pub model: String,
    /// Total prompt tokens recorded for this model (including cached tokens).
    pub prompt_tokens: u64,
    /// Total completion tokens recorded for this model.
    pub completion_tokens: u64,
    /// Total cache-read input tokens recorded for this model, clamped to prompt tokens per row.
    pub cached_prompt_tokens: u64,
}

/// Minimal request to start a Hive-owned task via the Core coordinator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiveTaskDispatchRequest {
    /// Hive-owned task identifier (for example, `eva-pulse-<uuid>`).
    pub task_id: String,
    /// Prompt or instruction for the coordinator/Queen.
    pub prompt: String,
    /// Optional workspace root override.
    pub workspace_root: Option<String>,
    /// Original registered project root, retained when `workspace_root` becomes a task worktree.
    #[serde(default)]
    pub project_root: Option<String>,
    /// Stable project world identifier owning this Hive task, when known.
    #[serde(default)]
    pub project_id: Option<String>,
    /// Isolated route hint (for example, `"hive"` or `"hive_fallback"`).
    pub preferred_route_hint: Option<String>,
}

/// Request to record a detached Git worktree lease allocated for a Hive task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiveWorktreeLeaseRequest {
    /// Sanitized worktree identifier.
    pub worktree_id: String,
    /// Task identifier owning the worktree lease.
    pub task_id: String,
    /// Base repository root path.
    pub base_root: String,
    /// Branch mode (e.g. `"detached"`).
    pub branch: String,
    /// Relative worktree directory reference (e.g. `.evohime/worktrees/<id>`).
    pub root_ref: String,
    /// Resolved base commit hash.
    pub base_commit: String,
}

/// Rolling dispatch window counts and oldest request timestamps for a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HiveDispatchWindows {
    /// Requests dispatched in the last 60 seconds.
    pub last_minute: u32,
    /// Requests dispatched in the last hour.
    pub last_hour: u32,
    /// Requests dispatched in the last 4 hours.
    #[serde(default)]
    pub last_4_hours: u32,
    /// Requests dispatched in the last 24 hours.
    pub last_day: u32,
    /// Oldest dispatch timestamp inside the minute window, if any.
    pub oldest_minute_ms: Option<i64>,
    /// Oldest dispatch timestamp inside the hour window, if any.
    pub oldest_hour_ms: Option<i64>,
    /// Oldest dispatch timestamp inside the 4-hour window, if any.
    #[serde(default)]
    pub oldest_4_hours_ms: Option<i64>,
    /// Oldest dispatch timestamp inside the day window, if any.
    pub oldest_day_ms: Option<i64>,
}

/// Bounded per-request token usage record for daily cost estimation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiveModelUsage {
    /// Request dispatch timestamp in Unix milliseconds.
    pub request_at: i64,
    /// Prompt tokens consumed by the request.
    pub prompt_tokens: u32,
    /// Completion tokens produced by the response.
    pub completion_tokens: u32,
    /// Cached prompt tokens read, if reported by the provider.
    pub cache_read_input_tokens: Option<u32>,
}

/// Event types required to reconstruct active and terminal Hive child workflow projections.
pub const HIVE_PROJECTION_EVENT_TYPES: &[&str] = &[
    "child.workflow",
    "task.completed",
    "task.failed",
    "task.stopped",
];

/// Durable journal and settings operations required by the Hive.
pub trait HiveJournalProvider: Send + Sync {
    /// Returns the latest committed journal sequence number.
    fn latest_sequence(&self) -> BoxFuture<'_, i64>;

    /// Replays up to `limit` journal events starting after `after_sequence`.
    fn replay_events(
        &self,
        after_sequence: i64,
        limit: usize,
    ) -> BoxFuture<'_, Result<Vec<HiveEventRecord>, HiveContractError>>;

    /// Replays up to `limit` most recent journal events matching any of `event_types`,
    /// ordered oldest-first.
    fn replay_recent_events_by_types<'a>(
        &'a self,
        event_types: &'a [&'a str],
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<HiveEventRecord>, HiveContractError>> {
        Box::pin(async move {
            if event_types.is_empty() || limit == 0 {
                return Ok(Vec::new());
            }
            let latest = self.latest_sequence().await;
            let window = i64::try_from(limit).unwrap_or(i64::MAX);
            let after = latest.saturating_sub(window.saturating_sub(1));
            let records = self.replay_events(after, limit).await?;
            Ok(records
                .into_iter()
                .filter(|record| event_types.contains(&record.event_type.as_str()))
                .collect())
        })
    }

    /// Records an audit event for a Hive task or dead-letter record.
    fn record_audit<'a>(
        &'a self,
        task_id: &'a str,
        event_type: &'a str,
        payload: &'a [u8],
    ) -> BoxFuture<'a, Result<(), HiveContractError>>;

    /// Prunes old signal audit records, keeping at most `keep_limit` per type.
    fn prune_signal_records<'a>(
        &'a self,
        event_types: &'a [&'a str],
        keep_limit: usize,
    ) -> BoxFuture<'a, ()>;

    /// Loads serialized `HiveSettings` JSON from the durable configuration store.
    fn load_hive_settings_json(
        &self,
    ) -> BoxFuture<'_, Result<Option<serde_json::Value>, HiveContractError>>;

    /// Подтверждённый CORE-снимок Codex без передачи исходных RPC или credentials.
    fn codex_runtime_snapshot(&self) -> BoxFuture<'_, Option<state::HiveStateSnapshot>> {
        Box::pin(async { None })
    }

    /// Returns only non-secret live Hive route metadata owned by Core.
    /// A missing implementation lets offline adapters use their bootstrap config.
    fn active_hive_gateway_config(
        &self,
    ) -> BoxFuture<'_, Option<evohime_model_gateway::ModelGatewayConfig>> {
        Box::pin(async { None })
    }

    /// Persists serialized `HiveSettings` JSON into the durable configuration store.
    fn save_hive_settings_json<'a>(
        &'a self,
        settings: &'a serde_json::Value,
    ) -> BoxFuture<'a, Result<(), HiveContractError>>;

    /// Returns active persistent agent role identifiers.
    fn persistent_agent_roles(&self) -> BoxFuture<'_, Vec<String>>;

    /// Returns `(tasks_today, average_task_time_sec)` for the UTC day of `now_ms`.
    fn task_metrics(&self, now_ms: i64) -> BoxFuture<'_, (u32, u64)>;

    /// Filters `roots` down to task identifiers belonging to the Hive world.
    fn filter_hive_root_tasks(&self, roots: Vec<String>) -> BoxFuture<'_, Vec<String>>;

    /// Returns rolling dispatch window counters for `(provider, model)` at `now_ms`.
    fn model_dispatch_windows<'a>(
        &'a self,
        provider: &'a str,
        model: &'a str,
        now_ms: i64,
        minute_window_ms: i64,
        hour_window_ms: i64,
        day_window_ms: i64,
    ) -> BoxFuture<'a, Result<HiveDispatchWindows, HiveContractError>>;

    /// Loads bounded usage rows for `(provider, model)` since `start_ms`.
    fn model_usage_since<'a>(
        &'a self,
        start_ms: i64,
        provider: &'a str,
        model: &'a str,
    ) -> BoxFuture<'a, Result<Vec<HiveModelUsage>, HiveContractError>>;

    /// Sums total tokens recorded for `route_scope` since `start_ms`.
    fn route_tokens_since<'a>(
        &'a self,
        start_ms: i64,
        route_scope: &'a str,
    ) -> BoxFuture<'a, Result<u64, HiveContractError>>;

    /// Sums prompt, completion, and cache-read tokens per model for `route_scope` since `start_ms`.
    fn route_model_tokens_since<'a>(
        &'a self,
        start_ms: i64,
        route_scope: &'a str,
    ) -> BoxFuture<'a, Result<Vec<HiveRouteModelTokens>, HiveContractError>> {
        Box::pin(async move {
            let total = self.route_tokens_since(start_ms, route_scope).await?;
            if total == 0 {
                Ok(Vec::new())
            } else {
                Ok(vec![HiveRouteModelTokens {
                    model: String::new(),
                    prompt_tokens: total,
                    completion_tokens: 0,
                    cached_prompt_tokens: 0,
                }])
            }
        })
    }

    /// Records a newly created Hive task worktree lease in durable storage.
    fn register_worktree_lease(&self, request: HiveWorktreeLeaseRequest) -> BoxFuture<'_, ()>;

    /// Returns whether `task_id` still owns an active workflow run.
    fn has_active_workflow_run<'a>(&'a self, task_id: &'a str) -> BoxFuture<'a, bool>;

    /// Transitions a cleaned worktree lease to `cleanup_pending`.
    fn mark_worktree_cleanup_pending<'a>(&'a self, worktree_id: &'a str) -> BoxFuture<'a, ()>;
}

/// Task dispatch seam implemented by Core's `TaskCoordinator`.
pub trait HiveCoordinator: Send + Sync {
    /// Dispatches a new Hive-owned task into the Core execution pipeline.
    fn dispatch_task(
        &self,
        request: HiveTaskDispatchRequest,
    ) -> BoxFuture<'_, Result<(), HiveContractError>>;

    /// Cancels a previously dispatched Hive-owned task and its child runs.
    fn cancel_task(&self, _task_id: String) -> BoxFuture<'_, Result<(), HiveContractError>> {
        Box::pin(async { Ok(()) })
    }
}

/// Provides model selection state for the Hive.
pub trait WorkspaceProvider: Send + Sync {
    /// Returns the currently selected model name, if any.
    fn selected_model_name(&self) -> Option<String>;
}

/// Optional structured logging sink so Hive does not depend on `StructuredLogger`.
pub trait HiveTelemetrySink: Send + Sync {
    /// Emits a structured log record from the Hive daemon.
    fn log_event(&self, level: &str, event: &str, fields: serde_json::Value);
}
