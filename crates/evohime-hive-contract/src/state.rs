#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

//! Read-only aggregated snapshot contract of the Hive for the operations panel.

use evohime_model_gateway::ProviderLimits;
use serde::{Deserialize, Serialize};

use crate::settings::{
    HiveExecutionBackend, HiveProjectPermissions, HiveProviderRouteSettings, HiveSettings,
    DEFAULT_LLM_DISPATCH_INTERVAL_SECS, DEFAULT_LOCAL_OBSERVATION_INTERVAL_SECS,
};

/// Version of the serialized [`HiveStateSnapshot`] contract.
pub const HIVE_STATE_SCHEMA_VERSION: u32 = 9;
/// Name shown for the single queen in the local hive.
pub const DEFAULT_QUEEN_NAME: &str = "EvoHime";
/// Maximum number of departments rendered at once.
pub const MAX_HIVE_DEPARTMENTS: usize = 16;
/// Maximum number of active agents rendered at once.
pub const MAX_HIVE_ACTIVE_AGENTS: usize = 64;

/// One measured host resource value with explicit unit, provenance and freshness.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HiveHostMetric {
    /// Measurement value; absent when unavailable or stale.
    pub value: Option<f64>,
    /// Unit of the value (`percent` or `bytes` for current metrics).
    pub unit: String,
    /// OS API or collector that produced the measurement.
    pub source: String,
    /// Unix timestamp in milliseconds when the measurement was observed.
    pub observed_at_ms: i64,
    /// Maximum accepted age of this measurement in milliseconds.
    pub freshness_ms: u64,
    /// Availability and validity status.
    pub status: String,
}

/// Measured host resources collected inside Core; no UI-triggered sampling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HiveHostResources {
    /// Unix timestamp in milliseconds for this Core sample.
    pub observed_at_ms: i64,
    /// OS-measured aggregate CPU utilization percentage.
    pub cpu_percent: HiveHostMetric,
    /// Available physical RAM percentage, not RAM usage.
    pub memory_available_percent: HiveHostMetric,
    /// Total installed physical RAM in bytes.
    pub memory_total_bytes: HiveHostMetric,
    /// Physical RAM available to Core in bytes.
    pub memory_available_bytes: HiveHostMetric,
    /// Bytes available to Core as a percentage of data-volume capacity.
    pub storage_free_percent: HiveHostMetric,
    /// Total capacity of the volume containing Core's data directory in bytes.
    pub storage_total_bytes: HiveHostMetric,
    /// Bytes available to the current process on the data volume.
    pub storage_available_bytes: HiveHostMetric,
    /// Volume root containing Core's data directory.
    pub storage_volume: Option<String>,
    /// GPU utilization is not measured by Core; VRAM is not utilization.
    pub gpu_percent: Option<HiveHostMetric>,
}

/// Explicit unavailable state for a project queue without a complete Hive census.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiveProjectExecutionQueue {
    /// Whether Core has an authoritative complete queue census for this project.
    pub available: bool,
    /// Stable reason code; there are no count or priority fields when unavailable.
    pub reason: Option<String>,
}

impl HiveProjectExecutionQueue {
    /// Marks the queue unavailable without manufacturing zero counts.
    pub fn unavailable() -> Self {
        Self {
            available: false,
            reason: Some("authoritative_hive_queue_unavailable".into()),
        }
    }
}

/// Rolling window the per-model minute cap is enforced over, in milliseconds.
pub const HIVE_MINUTE_WINDOW_MS: i64 = 60_000;
/// Rolling window the per-model hourly cap is enforced over, in milliseconds.
pub const HIVE_HOUR_WINDOW_MS: i64 = 3_600_000;
/// Rolling window the per-model 4-hour cap is enforced over, in milliseconds.
pub const HIVE_FOUR_HOUR_WINDOW_MS: i64 = 4 * HIVE_HOUR_WINDOW_MS;
/// Rolling window the per-model daily cap is enforced over, in milliseconds.
pub const HIVE_DAY_WINDOW_MS: i64 = 86_400_000;

/// Start of the window a token quota is measured over.
///
/// `reset_utc_midnight` selects calendar days, otherwise the window rolls over
/// the last 24 hours.
pub fn quota_window_start_ms(now_ms: i64, reset_utc_midnight: bool) -> i64 {
    if reset_utc_midnight {
        now_ms.div_euclid(HIVE_DAY_WINDOW_MS) * HIVE_DAY_WINDOW_MS
    } else {
        now_ms.saturating_sub(HIVE_DAY_WINDOW_MS)
    }
}

/// Queen status: the hive is working.
pub const HIVE_QUEEN_ACTIVE: &str = "active";
/// Queen status: no child task is running.
pub const HIVE_QUEEN_IDLE: &str = "idle";
/// Queen status: the configured rolling request cap for the model is reached.
pub const HIVE_QUEEN_BUDGET_EXHAUSTED: &str = "budget_exhausted";
/// Autonomous observation cycle status: Level 1 observation is active.
pub const HIVE_OBSERVATION_OBSERVING: &str = "observing";
/// Autonomous observation cycle status: Level 2 LLM dispatch is waiting for limits/budget.
pub const HIVE_OBSERVATION_WAITING_FOR_LIMITS: &str = "waiting_for_limits";
/// Autonomous observation cycle status: Level 1 active, waiting for tasks or proactive evolution.
pub const HIVE_OBSERVATION_WAITING_FOR_TASKS: &str = "waiting_for_tasks";
/// Autonomous observation cycle status: observation loop is disabled.
pub const HIVE_OBSERVATION_DISABLED: &str = "disabled";
/// Autonomous observation cycle status: sleeping ONLY on `observation_failed` errors.
pub const HIVE_OBSERVATION_SLEEPING: &str = "sleeping";

/// Queen status line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiveQueenState {
    /// `active` while at least one child task is running, `idle` otherwise;
    /// `budget_exhausted` when the durable dispatch projection reaches a cap.
    pub status: String,
    /// Display name of the queen.
    pub name: String,
    /// Stable reason code for a non-working status, empty while working.
    pub reason: String,
    /// Unix milliseconds at which the blocking limit is known to reset.
    ///
    /// `None` when Core cannot compute the reset moment instead of guessing it.
    pub wake_at_ms: Option<i64>,
}

/// Aggregate counters shown above the department grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiveMetrics {
    /// Number of active agents in the snapshot.
    pub total_agents_online: u16,
    /// Number of child tasks currently in flight.
    pub active_tasks: u16,
    /// Number of tasks started during the current UTC day.
    pub tasks_today: u32,
    /// Mean wall-clock time of today's completed tasks, in seconds.
    pub average_task_time_sec: u64,
    /// Share of the queen-authored ceilings already used by spawned sub-agents.
    pub efficiency_percent: u8,
}

/// One role department with its current load and ceiling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiveDepartment {
    /// Role identifier aggregated across child projections.
    pub role: String,
    /// Agents of this role currently active.
    pub active_count: u16,
    /// Per-role ceiling derived from [`HiveSettings`].
    pub max_capacity: u16,
}

/// Подтверждённое состояние отдельной сессии, без текста и сырых событий.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HiveAgentSessionStatus {
    /// Сессия создаётся.
    Starting,
    /// Ожидается подтверждение или разрешённое действие.
    Waiting,
    /// Выполняется turn.
    Running,
    /// Подтверждённое успешное завершение.
    Completed,
    /// Подтверждённая ошибка.
    Failed,
    /// Подтверждённое прерывание.
    Interrupted,
    /// Нужна сверка результата; повтор запрещён.
    RecoveryRequired,
    /// Runtime недоступен.
    Unavailable,
}

/// Минимальная read-only информация о назначении; raw thread/turn ID, prompt,
/// путь, credentials и transcript намеренно исключены.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiveAgentSessionProjection {
    /// Backend конкретного назначения, а не глобальная настройка.
    pub backend: HiveExecutionBackend,
    /// Модель, закреплённая Core.
    pub model: String,
    /// Состояние из подтверждённых lifecycle-событий.
    pub status: HiveAgentSessionStatus,
    /// Момент резервирования, Unix milliseconds.
    pub started_at_ms: i64,
    /// Последнее подтверждённое событие, Unix milliseconds.
    pub updated_at_ms: i64,
}

/// Подтверждённое состояние допуска Codex по штатному account API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiveCodexAdmission {
    /// Штатный аккаунт и известный разрешённый включённый лимит.
    pub available: bool,
    /// Доступное состояние исчерпания лимита.
    pub limited: bool,
    /// Короткий безопасный код причины, без данных аккаунта.
    pub reason: String,
    /// Подтверждённое время следующей проверки, не гарантия восстановления.
    pub retry_at_ms: Option<i64>,
}

/// One active agent rendered in the inspector list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiveActiveAgent {
    /// Stable child-task identifier.
    pub id: String,
    /// Human-readable Russian name shown in the Hive UI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// Delegated role.
    pub role: String,
    /// Bounded description of the current lifecycle step.
    pub current_action: String,
    /// Nesting depth: 1 for a worker, 2 for a delegated sub-agent.
    pub depth: u8,
    /// Sub-agents this agent already spawned.
    pub spawned_subagents: u16,
    /// Queen-authored ceiling in force for this agent.
    pub ceiling: u16,
    /// Необязательная проекция; отсутствует у прежних API-агентов.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<HiveAgentSessionProjection>,
    /// Owning project identifier for isolating avatars by project sandbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
}

/// Task-flow counters rendered as progress bars.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiveTaskFlow {
    /// Active tasks overall.
    pub processing: u8,
    /// Tasks in analysis-oriented roles.
    pub analyzing: u8,
    /// Tasks in planning-oriented roles.
    pub generating_plan: u8,
}

/// Active fan-out limits from [`HiveSettings`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiveLimits {
    /// Per-worker sub-agent ceiling.
    pub max_subagents_per_worker: u16,
    /// Default maximum direct sub-agents for a project without an override. Zero means automatic.
    pub max_parallel_subagents: u32,
    /// Maximum assignments per native Codex batch enforced by the Core adapter, if confirmed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_cli_batch_limit: Option<u16>,
    /// Source of the reported Codex batch ceiling (not a provider quota).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_cli_batch_limit_reason: Option<HiveCodexBatchLimitReason>,
}

/// Origin of the native Codex batch ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HiveCodexBatchLimitReason {
    /// Limit imposed by the bounded Core adapter transport.
    Adapter,
}

/// Request budget actually enforced for the active model.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HiveBudget {
    /// Provider profile identifier shown to the user, without credentials.
    pub provider: String,
    /// Whether durable dispatch history was read successfully.
    pub history_available: bool,
    /// Model identifier the counters belong to.
    pub model: String,
    /// Dispatches observed in the rolling minute window.
    pub requests_last_minute: u32,
    /// Dispatches observed in the rolling hour window.
    pub requests_last_hour: u32,
    /// Dispatches observed in the rolling 4-hour window.
    #[serde(default)]
    pub requests_last_4_hours: u32,
    /// Dispatches observed in the rolling day window.
    pub requests_last_day: u32,
    /// Configured minute cap; `0` means no minute cap.
    pub minute_cap: u32,
    /// Configured hourly cap; `0` means no hourly cap.
    pub hour_cap: u32,
    /// Configured 4-hour cap; `0` means no 4-hour cap.
    #[serde(default)]
    pub four_hour_cap: u32,
    /// Configured daily cap; `0` means no daily cap.
    pub day_cap: u32,
    /// Unified effective provider request limits across rolling windows.
    #[serde(default)]
    pub limits: ProviderLimits,
    /// Whether the minute cap is reached.
    pub minute_exhausted: bool,
    /// Whether the hourly cap is reached.
    pub hour_exhausted: bool,
    /// Whether the 4-hour cap is reached.
    #[serde(default)]
    pub four_hour_exhausted: bool,
    /// Whether the daily cap is reached.
    pub day_exhausted: bool,
    /// Whether the daily DeepSeek cost projection was read and priced completely.
    pub daily_cost_available: bool,
    /// Estimated DeepSeek API cost for the current UTC day, in nano-USD.
    pub daily_cost_nano_usd: Option<u64>,
    /// Optional daily token quota for token-pooled providers (e.g. rout.my).
    #[serde(default)]
    pub daily_token_quota: Option<u64>,
    /// Remaining tokens in the current UTC day for `daily_token_quota`.
    #[serde(default)]
    pub daily_tokens_remaining: Option<u64>,
    /// Whether `daily_token_quota` resets at 00:00 UTC.
    #[serde(default)]
    pub quota_reset_utc_midnight: bool,
    /// Configured fallback token quota, if any.
    #[serde(default)]
    pub fallback_daily_token_quota: Option<u64>,
    /// Whether the fallback token quota resets at UTC midnight.
    #[serde(default)]
    pub fallback_quota_reset_utc_midnight: bool,
    /// Configured free fallback provider identifier (e.g. `routmy`), if any.
    #[serde(default)]
    pub fallback_provider: Option<String>,
    /// Configured model for the fallback provider route, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_model: Option<String>,
    /// Remaining daily tokens for the configured fallback provider, if known.
    #[serde(default)]
    pub fallback_tokens_remaining: Option<u64>,
    /// Total tokens recorded for the configured fallback provider during its reset window.
    #[serde(default)]
    pub fallback_tokens_used: u64,
}

impl HiveBudget {
    /// Whether any configured cap is reached.
    pub fn exhausted(&self) -> bool {
        self.minute_exhausted
            || self.hour_exhausted
            || self.four_hour_exhausted
            || self.day_exhausted
    }
}

/// Bounded, read-only observations published with the hive snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiveObservation {
    /// Provider profile identifier of the active route.
    pub provider: String,
    /// Whether durable dispatch history was read successfully.
    pub history_available: bool,
    /// Model identifier of the active route.
    pub model: String,
    /// Dispatches inside [`HIVE_MINUTE_WINDOW_MS`].
    pub requests_last_minute: u64,
    /// Dispatches inside [`HIVE_HOUR_WINDOW_MS`].
    pub requests_last_hour: u64,
    /// Dispatches inside [`HIVE_FOUR_HOUR_WINDOW_MS`].
    pub requests_last_4_hours: u64,
    /// Dispatches inside [`HIVE_DAY_WINDOW_MS`].
    pub requests_last_day: u64,
    /// Oldest dispatch still inside the minute window.
    pub oldest_minute_dispatch_ms: Option<i64>,
    /// Oldest dispatch still inside the hour window.
    pub oldest_hour_dispatch_ms: Option<i64>,
    /// Oldest dispatch still inside the 4-hour window.
    pub oldest_4_hours_dispatch_ms: Option<i64>,
    /// Oldest dispatch still inside the day window.
    pub oldest_day_dispatch_ms: Option<i64>,
    /// Configured hourly cap of the active model; `0` means unlimited.
    pub hour_cap: u32,
    /// Configured 4-hour cap of the active model; `0` means unlimited.
    pub four_hour_cap: u32,
    /// Configured minute cap of the active model; `0` means unlimited.
    pub minute_cap: u32,
    /// Configured daily cap of the active model; `0` means unlimited.
    pub day_cap: u32,
    /// Reference time used to compute rolling window boundaries.
    pub now_ms: i64,
    /// Whether current UTC-day DeepSeek usage was read and priced completely.
    pub daily_cost_available: bool,
    /// Estimated DeepSeek API cost for the current UTC day, in nano-USD.
    pub daily_cost_nano_usd: Option<u64>,
    /// Autonomous observation cycle status.
    pub observation_status: String,
    /// Unix milliseconds at which the daemon plans its next observation cycle.
    pub next_observation_at_ms: Option<i64>,
    /// Tasks started during the current UTC day according to durable Core events.
    pub tasks_today: u32,
    /// Mean duration of today's completed tasks, in seconds.
    pub average_task_time_sec: u64,
    /// Optional daily token quota of the active route.
    pub daily_token_quota: Option<u64>,
    /// Total tokens recorded for the active route during the current UTC day.
    pub daily_tokens_used: u64,
    /// Whether the active route's daily token quota resets at 00:00 UTC.
    pub quota_reset_utc_midnight: bool,
    /// Configured fallback token quota, if any.
    pub fallback_daily_token_quota: Option<u64>,
    /// Whether the fallback token quota resets at UTC midnight.
    pub fallback_quota_reset_utc_midnight: bool,
    /// Configured free fallback provider identifier, if any.
    pub fallback_provider: Option<String>,
    /// Configured model for the fallback provider route, if any.
    pub fallback_model: Option<String>,
    /// Remaining daily tokens for the configured fallback provider, if known.
    pub fallback_tokens_remaining: Option<u64>,
    /// Total tokens recorded for the configured fallback provider during its reset window.
    pub fallback_tokens_used: u64,
}

impl Default for HiveObservation {
    fn default() -> Self {
        Self {
            provider: String::new(),
            history_available: false,
            model: String::new(),
            requests_last_minute: 0,
            requests_last_hour: 0,
            requests_last_4_hours: 0,
            requests_last_day: 0,
            oldest_minute_dispatch_ms: None,
            oldest_hour_dispatch_ms: None,
            oldest_4_hours_dispatch_ms: None,
            oldest_day_dispatch_ms: None,
            hour_cap: 0,
            four_hour_cap: 0,
            minute_cap: 0,
            day_cap: 0,
            now_ms: 0,
            daily_cost_available: false,
            daily_cost_nano_usd: None,
            observation_status: HIVE_OBSERVATION_DISABLED.into(),
            next_observation_at_ms: None,
            tasks_today: 0,
            average_task_time_sec: 0,
            daily_token_quota: None,
            daily_tokens_used: 0,
            quota_reset_utc_midnight: false,
            fallback_daily_token_quota: None,
            fallback_quota_reset_utc_midnight: false,
            fallback_provider: None,
            fallback_model: None,
            fallback_tokens_remaining: None,
            fallback_tokens_used: 0,
        }
    }
}

/// One repository currently watched by Eva and the Hive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchedRepoProject {
    /// Absolute repository path configured in [`HiveSettings`].
    pub path: String,
    /// Current repository activity: `idle`, `scanning`, `working`, or `error`.
    pub status: String,
    /// Last successful scan time, when Core has one.
    pub last_scanned_at_ms: Option<i64>,
    /// Bounded description of the task currently working on this repository.
    pub current_task: Option<String>,
}

/// Current assessment of the persisted project Survey. A completed report is
/// evidence of accepted surveyed paths, not proof that every file was studied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HiveProjectSurveyPhase {
    /// No accepted project Survey exists.
    NotStudied,
    /// An admitted Survey is in flight for this project.
    Studying,
    /// Current Survey reported completion and its verified city map exists.
    Completed,
    /// Only a validated partial artifact or advisory map exists.
    Partial,
    /// An accepted map no longer matches the current project revision or basis.
    Stale,
}

/// Per-project world summary included in [`HiveStateSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiveProjectSummary {
    /// Stable project world identifier.
    pub project_id: String,
    /// Canonical absolute path to the project checkout.
    pub path: String,
    /// Display name of the project.
    pub name: String,
    /// Effective permissions, Self-Tools access, and Pulse opt-in for this project.
    pub permissions: HiveProjectPermissions,
    /// Explicit project parallel override; null inherits the saved default, zero is automatic.
    #[serde(default)]
    pub max_parallel_subagents: Option<u32>,
    /// Static upper bound of a direct batch, only when confirmed by Core.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_batch_ceiling: Option<u16>,
    /// User paused new assignments; active agents may finish safely.
    #[serde(default)]
    pub paused: bool,
    /// Queen state scoped to this project world.
    pub queen: HiveQueenState,
    /// Aggregate metrics scoped to this project world.
    pub metrics: HiveMetrics,
    /// Number of active agents currently running in this project world.
    #[serde(default)]
    pub active_agents_count: u16,
    /// Number of tasks in this project requiring user attention (delivery gate, failure, prompt).
    #[serde(default)]
    pub attention_count: u16,
    /// Estimated daily cost in nano-USD attributed to this project (observability only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daily_cost_nano_usd: Option<u64>,
    /// Dispatches recorded today for this project (observability only).
    #[serde(default)]
    pub requests_today: u32,
    /// Whether the project's latest Survey is stale or missing.
    #[serde(default)]
    pub survey_stale: bool,
    /// Authoritative Survey assessment; absent when the observation owner has no evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub survey_phase: Option<HiveProjectSurveyPhase>,
    /// Last successful Survey scan timestamp in Unix milliseconds, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_scanned_at_ms: Option<i64>,
}

/// Aggregated, serializable hive state for the operations panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HiveStateSnapshot {
    /// Version of this projection contract.
    pub schema_version: u32,
    /// Queen status line.
    pub queen: HiveQueenState,
    /// Aggregate counters.
    pub metrics: HiveMetrics,
    /// Departments aggregated by role.
    pub departments: Vec<HiveDepartment>,
    /// Active agents with their fan-out progress.
    pub active_agents: Vec<HiveActiveAgent>,
    /// Task-flow counters.
    pub task_flow: HiveTaskFlow,
    /// Active fan-out limits.
    pub limits: HiveLimits,
    /// Active request budget for the current model.
    pub budget: HiveBudget,
    /// Configured daily background-work budget in USD.
    pub daily_budget_usd: f64,
    /// Validated list of Git repositories watched by the hive.
    #[serde(default)]
    pub watched_repositories: Vec<WatchedRepoProject>,
    /// Per-project permissions explicitly configured by the user.
    #[serde(default)]
    pub project_permissions: std::collections::BTreeMap<String, HiveProjectPermissions>,
    /// Per-project world summaries for registered projects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<HiveProjectSummary>,
    /// Queue availability keyed by the exact registered Hive `project_id`.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub execution_queues: std::collections::BTreeMap<String, HiveProjectExecutionQueue>,
    /// Исполнитель Улья. Старые API-снимки не содержат этого поля.
    #[serde(
        default,
        skip_serializing_if = "HiveExecutionBackend::is_model_gateway"
    )]
    pub hive_execution_backend: HiveExecutionBackend,
    /// Выбранная Codex-модель независимо от API-профиля.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_codex_model: Option<String>,
    /// Уровень рассуждений независимой Codex-модели.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_codex_reasoning_effort: Option<String>,
    /// Допуск Codex отсутствует у обычного API режима.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_codex_status: Option<HiveCodexAdmission>,

    /// Isolated provider profile configured for the hive, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_provider_profile: Option<String>,
    /// Isolated model override configured for the hive, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_model: Option<String>,
    /// Isolated fallback provider profile configured for the hive, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_fallback_provider_profile: Option<String>,
    /// Isolated fallback model override configured for the hive, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_fallback_model: Option<String>,
    /// Configured global RPM/RPH/RPD request caps for the Hive provider.
    #[serde(default)]
    pub hive_provider_limits: ProviderLimits,
    /// Hive-only manual pacing floor in milliseconds; zero is automatic.
    #[serde(default)]
    pub hive_request_interval_ms: u64,
    /// Configured global RPM/RPH/RPD caps for the Hive fallback provider.
    #[serde(default)]
    pub hive_fallback_provider_limits: ProviderLimits,
    /// Daily token quota configured for the primary Hive route (`0` means unlimited).
    #[serde(default)]
    pub hive_daily_token_quota: u64,
    /// Daily token quota configured for the fallback Hive route (`0` means unlimited).
    #[serde(default)]
    pub hive_fallback_daily_token_quota: u64,
    /// Whether the primary route quota was explicitly configured.
    #[serde(default)]
    pub hive_token_quota_configured: bool,
    /// Whether the fallback route quota was explicitly configured.
    #[serde(default)]
    pub hive_fallback_token_quota_configured: bool,
    /// Whether the primary route token quota resets at UTC midnight.
    #[serde(default)]
    pub hive_quota_reset_utc_midnight: bool,
    /// Whether the fallback route token quota resets at UTC midnight.
    #[serde(default)]
    pub hive_fallback_quota_reset_utc_midnight: bool,
    /// Per-provider saved settings for the primary Hive route.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub hive_provider_configs: std::collections::BTreeMap<String, HiveProviderRouteSettings>,
    /// Per-provider saved settings for the fallback Hive route.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub hive_fallback_provider_configs:
        std::collections::BTreeMap<String, HiveProviderRouteSettings>,
    /// Whether route-level caps are provider defaults or model-specific values.
    #[serde(default)]
    pub hive_limit_settings_by_model: bool,
    /// Whether proactive evolution via the autonomous observation cycle is enabled.
    #[serde(default)]
    pub proactive_evolution_enabled: bool,
    /// Whether new autonomous admissions are paused independently of active work.
    #[serde(default)]
    pub autonomous_admission_paused: bool,
    /// Optional thinking / reasoning effort level applied to all Hive models that support it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_reasoning_effort: Option<String>,
    /// Optional maximum context window (tokens) applied to Hive models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_max_context_tokens: Option<u32>,
    /// Optional context compression threshold (tokens) applied to Hive models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_context_compression_tokens: Option<u32>,
    /// Interval between Level 1 local observation cycles, in seconds.
    #[serde(default = "default_snapshot_local_observation_interval_secs")]
    pub local_observation_interval_secs: u64,
    /// Interval between Level 2 LLM dispatch cycles, in seconds.
    #[serde(default = "default_snapshot_llm_dispatch_interval_secs")]
    pub llm_dispatch_interval_secs: u64,
    /// Autonomous observation cycle status (`observing`, `waiting_for_limits`, `waiting_for_tasks`, `disabled`, or `sleeping` on `observation_failed`).
    #[serde(default)]
    pub observation_status: String,
    /// Unix milliseconds at which the daemon plans its next observation cycle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_wake_at_ms: Option<i64>,
    /// Core-native host metrics; absent until the first retained sample.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_resources: Option<HiveHostResources>,
}

fn default_snapshot_local_observation_interval_secs() -> u64 {
    DEFAULT_LOCAL_OBSERVATION_INTERVAL_SECS
}

fn default_snapshot_llm_dispatch_interval_secs() -> u64 {
    DEFAULT_LLM_DISPATCH_INTERVAL_SECS
}

impl Default for HiveStateSnapshot {
    fn default() -> Self {
        let settings = HiveSettings::default();
        Self {
            schema_version: HIVE_STATE_SCHEMA_VERSION,
            queen: HiveQueenState {
                status: HIVE_QUEEN_IDLE.into(),
                name: DEFAULT_QUEEN_NAME.into(),
                reason: String::new(),
                wake_at_ms: None,
            },
            metrics: HiveMetrics::default(),
            departments: Vec::new(),
            active_agents: Vec::new(),
            task_flow: HiveTaskFlow::default(),
            limits: HiveLimits {
                max_subagents_per_worker: settings.effective_worker_ceiling().min(u16::MAX as u32)
                    as u16,
                max_parallel_subagents: settings.max_parallel_subagents,
                ..Default::default()
            },
            budget: HiveBudget::default(),
            daily_budget_usd: settings.daily_budget_usd,
            watched_repositories: Vec::new(),
            project_permissions: settings.project_permissions.clone(),
            projects: Vec::new(),
            execution_queues: std::collections::BTreeMap::new(),
            hive_execution_backend: HiveExecutionBackend::ModelGateway,
            hive_codex_model: None,
            hive_codex_reasoning_effort: None,
            hive_codex_status: None,
            hive_provider_profile: None,
            hive_model: None,
            hive_fallback_provider_profile: None,
            hive_fallback_model: None,
            hive_provider_limits: ProviderLimits::default(),
            hive_request_interval_ms: 0,
            hive_fallback_provider_limits: ProviderLimits::default(),
            hive_daily_token_quota: 0,
            hive_fallback_daily_token_quota: 0,
            hive_token_quota_configured: false,
            hive_fallback_token_quota_configured: false,
            hive_quota_reset_utc_midnight: false,
            hive_fallback_quota_reset_utc_midnight: false,
            hive_provider_configs: settings.effective_provider_configs(false),
            hive_fallback_provider_configs: settings.effective_provider_configs(true),
            hive_limit_settings_by_model: settings.hive_limit_settings_by_model,
            proactive_evolution_enabled: false,
            autonomous_admission_paused: false,
            hive_reasoning_effort: None,
            hive_max_context_tokens: None,
            hive_context_compression_tokens: None,
            local_observation_interval_secs: settings.local_observation_interval_secs,
            llm_dispatch_interval_secs: settings.llm_dispatch_interval_secs,
            observation_status: HIVE_OBSERVATION_DISABLED.into(),
            next_wake_at_ms: None,
            host_resources: None,
        }
    }
}

#[cfg(test)]
mod host_and_queue_contract_tests {
    use super::*;

    #[test]
    fn unavailable_queue_has_no_fabricated_counts_or_priorities() {
        let queue = HiveProjectExecutionQueue::unavailable();
        let value = serde_json::to_value(queue).expect("serialize queue availability");
        assert_eq!(value["available"], false);
        assert_eq!(value["reason"], "authoritative_hive_queue_unavailable");
        assert!(value.get("counts").is_none());
        assert!(value.get("items").is_none());
    }

    #[test]
    fn host_resource_and_queue_fields_are_explicitly_optional() {
        let snapshot = HiveStateSnapshot::default();
        assert!(snapshot.host_resources.is_none());
        assert!(snapshot.execution_queues.is_empty());
        let value = serde_json::to_value(snapshot).expect("serialize empty snapshot");
        assert!(value.get("host_resources").is_none());
        assert!(value.get("execution_queues").is_none());
    }
}
