#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

//! Queen-owned safety ceiling for dynamic sub-agent fan-out.
//!
//! [`HiveSettings`] is deliberately *not* a plan. The queen decides how many
//! sub-agents a task needs; these values only bound that decision. Exceeding a
//! ceiling is rejected, but a default ceiling never means "spawn this many".
//!
//! Semantics of zero:
//! - `max_subagents_per_worker = 0` means "no per-worker ceiling": the worker
//!   ceiling is bounded by `max_total_subagents_per_workflow`;
//! - `max_parallel_subagents = 0` lets the queen select concurrency from task
//!   complexity and the active provider's configured request-rate budget;
//! - `max_total_subagents_per_workflow = 0` is invalid. This value is the last
//!   guard and must always stay positive.
//!
//! The settings are persisted through the existing metadata-only
//! `schema_agent_configurations` store under the `hive` scope, so this module
//! does not add a second configuration owner or a new database table.

use evohime_model_gateway::ProviderLimits;
use serde::{Deserialize, Serialize};

/// Per-project permissions configured by the user in the Hive dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiveProjectPermissions {
    /// Allow agents to read project files and Git history.
    #[serde(default = "default_project_read")]
    pub read: bool,
    /// Allow agents to create, edit, and delete project files.
    #[serde(default)]
    pub edit: bool,
    /// Allow agents to execute commands and tests.
    #[serde(default)]
    pub run_commands: bool,
    /// Allow agents to create Git commits.
    #[serde(default)]
    pub commit: bool,
    /// Allow agents to publish commits to a configured Git remote.
    #[serde(default)]
    pub push: bool,
    /// When Hive should publish verified commits for this project.
    #[serde(default)]
    pub git_push_policy: HiveGitPushPolicy,
    /// Allow agents in this project to use the autonomous workspace tools
    /// (`eva_workspace_*`) on this project's own checkout.
    #[serde(default)]
    pub allow_self_tools: bool,
    /// Allow Pulse autonomous cycles to observe and schedule tasks for this project.
    #[serde(default)]
    pub allow_autonomous_pulse: bool,
}

fn default_project_read() -> bool {
    true
}

impl Default for HiveProjectPermissions {
    fn default() -> Self {
        Self {
            read: true,
            edit: false,
            run_commands: false,
            commit: false,
            push: false,
            git_push_policy: HiveGitPushPolicy::Manual,
            allow_self_tools: false,
            allow_autonomous_pulse: false,
        }
    }
}

/// Project-level cadence for publishing Hive commits to Git.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HiveGitPushPolicy {
    /// Publish only when the user explicitly requests a push.
    #[default]
    Manual,
    /// Publish immediately after each successful Hive commit.
    AfterEachCommit,
    /// Publish after every success criterion in the active goal is verified.
    AfterGoalCompletion,
}

/// Registered project world owned by its own Queen in the Hive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiveProject {
    /// Stable project world identifier assigned on registration.
    pub project_id: String,
    /// Canonical absolute path to the project checkout or directory.
    pub path: String,
    /// Human-readable display name shown in the Hive UI.
    #[serde(default)]
    pub name: String,
    /// Per-project permissions, Self-Tools access, and autonomous Pulse opt-in.
    #[serde(default)]
    pub permissions: HiveProjectPermissions,
    /// Optional project-specific parallel child ceiling; None inherits the saved default and Some(0) is automatic.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_parallel_subagents: Option<u32>,
}

/// Maximum number of registered projects allowed in [`HiveSettings`].
pub const MAX_HIVE_PROJECTS_HARD_LIMIT: usize = 256;

/// Version of the persisted [`HiveSettings`] contract.
pub const HIVE_SETTINGS_SCHEMA_VERSION: u32 = 6;
const HIVE_PROJECT_PERMISSIONS_SCHEMA_VERSION: u32 = 3;
/// Default per-worker sub-agent ceiling.
pub const DEFAULT_MAX_SUBAGENTS_PER_WORKER: u32 = 16;
/// Default parallel cap. Zero lets the queen choose within the provider request budget.
pub const DEFAULT_MAX_PARALLEL_SUBAGENTS: u32 = 0;
/// Previous implicit default migrated to automatic mode by settings schema v6.
const LEGACY_DEFAULT_MAX_PARALLEL_SUBAGENTS: u64 = 4;
/// Default workflow-wide sub-agent guard.
pub const DEFAULT_MAX_TOTAL_SUBAGENTS_PER_WORKFLOW: u32 = 64;
/// Default maximum child delegation depth.
pub const DEFAULT_MAX_DELEGATION_DEPTH: u8 = 2;
/// Hard upper bound accepted for `max_delegation_depth`.
pub const MAX_DELEGATION_DEPTH_HARD_LIMIT: u8 = 8;
/// Hard upper bound accepted for any persisted sub-agent ceiling.
///
/// The value is an implementation guard against corrupt or hostile settings,
/// not a product default. Every hop-2 sub-agent is a bounded read-only task,
/// and the workflow-wide guard is normally much smaller than this limit.
pub const MAX_SUBAGENT_HARD_LIMIT: u32 = 256;
/// Storage scope used when persisting `HiveSettings` in the journal store.
pub const HIVE_SETTINGS_SCOPE: &str = "hive";
/// Default interval between Level 1 local observation cycles, in seconds.
pub const DEFAULT_LOCAL_OBSERVATION_INTERVAL_SECS: u64 = 60;
/// Lower bound accepted for the local observation interval, in seconds.
pub const MIN_LOCAL_OBSERVATION_INTERVAL_SECS: u64 = 10;
/// Upper bound accepted for the local observation interval, in seconds.
pub const MAX_LOCAL_OBSERVATION_INTERVAL_SECS: u64 = 300;
/// Default interval between Level 2 LLM dispatch cycles, in seconds.
pub const DEFAULT_LLM_DISPATCH_INTERVAL_SECS: u64 = 1_800;
/// Lower bound accepted for the LLM dispatch interval, in seconds.
pub const MIN_LLM_DISPATCH_INTERVAL_SECS: u64 = 300;
/// Upper bound accepted for the LLM dispatch interval, in seconds.
pub const MAX_LLM_DISPATCH_INTERVAL_SECS: u64 = 86_400;
/// Default daily spend ceiling shown and enforced by the hive, in USD.
pub const DEFAULT_DAILY_BUDGET_USD: f64 = 0.50;
/// Hard upper bound for the persisted daily budget, in USD.
pub const MAX_DAILY_BUDGET_USD: f64 = 10_000.0;

/// Bounded inputs the queen uses to pick a delegation ceiling.
///
/// The queen derives these values from the task itself (goal text, number of
/// independently inspectable areas, context items, grants). They are hints for
/// a deterministic ceiling, not a list of planned sub-agents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DelegationComplexity {
    /// Character count of the queen's goal/purpose text.
    pub goal_chars: usize,
    /// Number of context items the worker may pass to a sub-agent.
    pub context_items: usize,
    /// Number of read-only grants available for the sub-agent.
    pub grant_count: usize,
    /// Optional count of independent areas the queen identified.
    pub independent_areas: u32,
}

fn default_token_multiplier() -> f64 {
    1.0
}

/// Token weighting overrides for one model within a Hive provider route.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HiveModelTokenWeights {
    /// Multiplier applied to non-cached and output tokens (and base for cached tokens).
    #[serde(default = "default_token_multiplier", alias = "tokenMultiplier")]
    pub token_multiplier: f64,
    /// Multiplier applied to cache-read input tokens relative to normal tokens (`0.0` ignores cache).
    #[serde(default = "default_token_multiplier", alias = "cacheTokenMultiplier")]
    pub cache_token_multiplier: f64,
}

impl Default for HiveModelTokenWeights {
    fn default() -> Self {
        Self {
            token_multiplier: 1.0,
            cache_token_multiplier: 1.0,
        }
    }
}

impl HiveModelTokenWeights {
    /// Returns whether both multipliers are finite and within valid bounds.
    pub fn is_valid(self) -> bool {
        self.token_multiplier.is_finite()
            && (0.0..=100.0).contains(&self.token_multiplier)
            && self.cache_token_multiplier.is_finite()
            && (0.0..=10.0).contains(&self.cache_token_multiplier)
    }
}

/// Per-provider route settings stored for a specific primary or fallback Hive provider.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct HiveProviderRouteSettings {
    /// Optional model override for this provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Provider-level default request caps when no model-specific override exists.
    #[serde(default)]
    pub limits: ProviderLimits,
    /// Provider-level default token quota when no model override exists (`0` means unlimited).
    #[serde(default)]
    pub daily_token_quota: u64,
    /// Whether the provider-level token quota resets at UTC midnight.
    #[serde(default)]
    pub quota_reset_utc_midnight: bool,
    /// Provider-level daily reset schedule.
    #[serde(default)]
    pub reset_schedule: evohime_model_gateway::config::LimitResetSchedule,
    /// Whether the provider-level token quota was explicitly configured.
    #[serde(default)]
    pub token_quota_configured: bool,
    /// Per-model request and token quota overrides for this provider.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub model_settings: std::collections::BTreeMap<String, HiveProviderModelSettings>,
    /// Per-model token weighting overrides (`token_multiplier`, `cache_token_multiplier`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub model_token_weights: std::collections::BTreeMap<String, HiveModelTokenWeights>,
}

/// Request and token quota overrides for one model on a Hive provider route.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct HiveProviderModelSettings {
    /// User-defined request caps for this model.
    #[serde(default)]
    pub limits: ProviderLimits,
    /// Optional daily token quota for this model (`0` means unlimited).
    #[serde(default)]
    pub daily_token_quota: u64,
    /// Whether the token quota resets at UTC midnight.
    #[serde(default)]
    pub quota_reset_utc_midnight: bool,
    /// Daily reset schedule for this model.
    #[serde(default)]
    pub reset_schedule: evohime_model_gateway::config::LimitResetSchedule,
    /// Whether a token quota was explicitly configured.
    #[serde(default)]
    pub token_quota_configured: bool,
}

impl HiveProviderRouteSettings {
    /// Stores `settings` as a model override only when it differs from provider
    /// defaults or an override for that model already exists.
    pub fn save_model_settings(&mut self, model: &str, settings: HiveProviderModelSettings) {
        let has_override = self.model_settings.contains_key(model);
        let differs_from_provider_defaults = settings.limits != self.limits
            || settings.daily_token_quota != self.daily_token_quota
            || settings.quota_reset_utc_midnight != self.quota_reset_utc_midnight
            || settings.reset_schedule != self.reset_schedule
            || settings.token_quota_configured != self.token_quota_configured;
        if has_override || differs_from_provider_defaults {
            self.model_settings.insert(model.to_owned(), settings);
        }
    }
}

/// Исполнитель Улья, независимый от профилей API и их ключей.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HiveExecutionBackend {
    /// Существующий Model Gateway; используется также в старых настройках.
    #[default]
    ModelGateway,
    /// Локальный Codex app-server с отдельными назначениями агентов.
    CodexCli,
}

impl HiveExecutionBackend {
    /// Не добавляет новое поле в старый формат настроек и снимков для API.
    pub fn is_model_gateway(&self) -> bool {
        *self == Self::ModelGateway
    }
}

/// Safety ceiling for queen-driven sub-agent fan-out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HiveSettings {
    /// Version of the persisted settings contract.
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Per-worker ceiling. `0` means "no separate per-worker ceiling"; the
    /// workflow-wide guard still applies.
    pub max_subagents_per_worker: u32,
    /// User-selected maximum sub-agents kept in flight. Zero lets the queen
    /// choose according to task complexity and active provider request limits.
    pub max_parallel_subagents: u32,
    /// Hard workflow-wide guard. Must be positive.
    pub max_total_subagents_per_workflow: u32,
    /// Maximum child delegation depth allowed for Hive workers.
    #[serde(default = "default_max_delegation_depth")]
    pub max_delegation_depth: u8,
    /// Interval between Level 1 local observation cycles, in seconds.
    #[serde(default = "default_local_observation_interval_secs")]
    pub local_observation_interval_secs: u64,
    /// Interval between Level 2 LLM dispatch cycles, in seconds.
    #[serde(default = "default_llm_dispatch_interval_secs")]
    pub llm_dispatch_interval_secs: u64,
    /// Daily spend ceiling for background work, in USD.
    ///
    /// `0` means no budget at all: a background cycle must not start a task.
    #[serde(default = "default_daily_budget_usd")]
    pub daily_budget_usd: f64,
    /// Optional Git repositories watched by Queen observation cycle (legacy
    /// transport derived from `projects`).
    #[serde(default)]
    pub watched_repositories: Vec<String>,
    /// Explicit per-project permission overrides, keyed by validated checkout path.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub project_permissions: std::collections::BTreeMap<String, HiveProjectPermissions>,
    /// Registered Hive project worlds, each with a stable `project_id` and its own Queen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<HiveProject>,
    /// User-paused project identities. Pausing never changes project permissions.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub paused_project_ids: std::collections::BTreeSet<String>,
    /// Явный backend, не изменяющий сохранённые primary/fallback API profiles.
    #[serde(
        default,
        skip_serializing_if = "HiveExecutionBackend::is_model_gateway"
    )]
    pub hive_execution_backend: HiveExecutionBackend,
    /// Отдельный выбор Codex-модели (не профиль Model Gateway).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_codex_model: Option<String>,
    /// Отдельный уровень рассуждений Codex. None означает каталог по умолчанию.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_codex_reasoning_effort: Option<String>,

    /// Optional isolated provider profile for Hive (e.g. `"literouter"`, `"rout"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_provider_profile: Option<String>,
    /// Optional model override used specifically by Hive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_model: Option<String>,
    /// Optional isolated fallback provider profile for Hive (e.g. `"rout"`, `"literouter"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_fallback_provider_profile: Option<String>,
    /// Optional fallback model override used specifically by Hive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_fallback_model: Option<String>,
    /// User-defined request caps for the isolated primary Hive provider.
    #[serde(default)]
    pub hive_provider_limits: ProviderLimits,
    /// User-defined minimum start interval shared by both isolated Hive routes.
    /// Zero means automatic pacing from RPM.
    #[serde(default)]
    pub hive_request_interval_ms: u64,
    /// Optional daily token quota for the isolated primary Hive provider.
    #[serde(default)]
    pub hive_daily_token_quota: u64,
    /// Whether the primary token quota resets at UTC midnight.
    #[serde(default)]
    pub hive_quota_reset_utc_midnight: bool,
    /// Daily reset schedule for the isolated primary Hive provider.
    #[serde(default)]
    pub hive_reset_schedule: evohime_model_gateway::config::LimitResetSchedule,
    /// User-defined request caps for the isolated Hive fallback provider.
    #[serde(default)]
    pub hive_fallback_provider_limits: ProviderLimits,
    /// Optional daily token quota for the isolated Hive fallback provider.
    #[serde(default)]
    pub hive_fallback_daily_token_quota: u64,
    /// Whether the fallback token quota resets at UTC midnight.
    #[serde(default)]
    pub hive_fallback_quota_reset_utc_midnight: bool,
    /// Daily reset schedule for the isolated Hive fallback provider.
    #[serde(default)]
    pub hive_fallback_reset_schedule: evohime_model_gateway::config::LimitResetSchedule,
    /// Whether a primary token quota was explicitly configured by the user.
    #[serde(default)]
    pub hive_token_quota_configured: bool,
    /// Whether a fallback token quota was explicitly configured by the user.
    #[serde(default)]
    pub hive_fallback_token_quota_configured: bool,
    /// Whether the autonomous observation cycle may proactively pick uncompleted roadmap items when idle.
    #[serde(default)]
    pub proactive_evolution_enabled: bool,
    /// Pause admission of new autonomous cycles without cancelling accepted work.
    /// The legacy global enabled flag still owns explicit cancellation.
    #[serde(default)]
    pub autonomous_admission_paused: bool,
    /// Optional thinking / reasoning effort level applied to all Hive models that support it (`"off"`, `"low"`, `"medium"`, `"high"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_reasoning_effort: Option<String>,
    /// Optional maximum context window (tokens) applied to Hive models (`None` = automatic).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_max_context_tokens: Option<u32>,
    /// Optional context compression threshold (tokens) applied to Hive models (`None` = automatic).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hive_context_compression_tokens: Option<u32>,
    /// Per-provider saved settings for the primary Hive route, keyed by normalized provider profile.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub hive_provider_configs: std::collections::BTreeMap<String, HiveProviderRouteSettings>,
    /// Per-provider saved settings for the fallback Hive route, keyed by normalized provider profile.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub hive_fallback_provider_configs:
        std::collections::BTreeMap<String, HiveProviderRouteSettings>,
    /// Whether persisted route-level caps are provider defaults or selected-model values.
    #[serde(default)]
    pub hive_limit_settings_by_model: bool,
    /// Preserved unknown fields for forward-compatibility across schema versions.
    #[serde(
        flatten,
        default,
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub unknown_fields: std::collections::BTreeMap<String, serde_json::Value>,
}

fn default_schema_version() -> u32 {
    HIVE_SETTINGS_SCHEMA_VERSION
}

fn default_max_delegation_depth() -> u8 {
    DEFAULT_MAX_DELEGATION_DEPTH
}

fn default_local_observation_interval_secs() -> u64 {
    DEFAULT_LOCAL_OBSERVATION_INTERVAL_SECS
}

fn default_llm_dispatch_interval_secs() -> u64 {
    DEFAULT_LLM_DISPATCH_INTERVAL_SECS
}

fn default_daily_budget_usd() -> f64 {
    DEFAULT_DAILY_BUDGET_USD
}

impl Default for HiveSettings {
    fn default() -> Self {
        Self {
            schema_version: HIVE_SETTINGS_SCHEMA_VERSION,
            max_subagents_per_worker: DEFAULT_MAX_SUBAGENTS_PER_WORKER,
            max_parallel_subagents: DEFAULT_MAX_PARALLEL_SUBAGENTS,
            max_total_subagents_per_workflow: DEFAULT_MAX_TOTAL_SUBAGENTS_PER_WORKFLOW,
            max_delegation_depth: DEFAULT_MAX_DELEGATION_DEPTH,
            local_observation_interval_secs: DEFAULT_LOCAL_OBSERVATION_INTERVAL_SECS,
            llm_dispatch_interval_secs: DEFAULT_LLM_DISPATCH_INTERVAL_SECS,
            daily_budget_usd: DEFAULT_DAILY_BUDGET_USD,
            watched_repositories: Vec::new(),
            project_permissions: std::collections::BTreeMap::new(),
            projects: Vec::new(),
            paused_project_ids: std::collections::BTreeSet::new(),
            hive_execution_backend: HiveExecutionBackend::ModelGateway,
            hive_codex_model: None,
            hive_codex_reasoning_effort: None,
            hive_provider_profile: None,
            hive_model: None,
            hive_fallback_provider_profile: None,
            hive_fallback_model: None,
            hive_provider_limits: ProviderLimits::default(),
            hive_request_interval_ms: 0,
            hive_daily_token_quota: 0,
            hive_quota_reset_utc_midnight: false,
            hive_reset_schedule: evohime_model_gateway::config::LimitResetSchedule::default(),
            hive_fallback_provider_limits: ProviderLimits::default(),
            hive_fallback_daily_token_quota: 0,
            hive_fallback_quota_reset_utc_midnight: false,
            hive_fallback_reset_schedule:
                evohime_model_gateway::config::LimitResetSchedule::default(),
            hive_token_quota_configured: false,
            hive_fallback_token_quota_configured: false,
            proactive_evolution_enabled: false,
            autonomous_admission_paused: false,
            hive_reasoning_effort: None,
            hive_max_context_tokens: None,
            hive_context_compression_tokens: None,
            hive_provider_configs: std::collections::BTreeMap::new(),
            hive_fallback_provider_configs: std::collections::BTreeMap::new(),
            hive_limit_settings_by_model: true,
            unknown_fields: std::collections::BTreeMap::new(),
        }
    }
}

/// Explicit user control for autonomous cycle admission and cancellation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HiveAutonomyMode {
    /// Allow autonomous admissions under all existing project and provider gates.
    Run,
    /// Stop new autonomous admissions; leave already accepted assignments alone.
    Drain,
    /// Disable autonomy and use the existing cancellation path.
    Stop,
}

impl HiveSettings {
    /// Whether a new autonomous Queen cycle may be admitted (not an execution grant).
    pub fn can_admit_autonomous_cycle(&self) -> bool {
        self.proactive_evolution_enabled && !self.autonomous_admission_paused
    }

    /// Apply explicit user intent. A drain request never enables stopped autonomy.
    /// Legacy toggles and restarts must not clear a persisted admission pause.
    pub fn apply_autonomy_mode(&mut self, mode: HiveAutonomyMode) -> bool {
        match mode {
            HiveAutonomyMode::Run => {
                self.proactive_evolution_enabled = true;
                self.autonomous_admission_paused = false;
            }
            HiveAutonomyMode::Drain if self.proactive_evolution_enabled => {
                self.autonomous_admission_paused = true;
            }
            HiveAutonomyMode::Drain => return false,
            HiveAutonomyMode::Stop => {
                self.proactive_evolution_enabled = false;
                self.autonomous_admission_paused = false;
            }
        }
        true
    }

    /// Returns the effective daily reset schedule for the primary Hive provider.
    pub fn primary_reset_schedule(&self) -> evohime_model_gateway::config::LimitResetSchedule {
        let mut schedule = self.hive_reset_schedule;
        if self.hive_quota_reset_utc_midnight {
            schedule.enabled = true;
        }
        schedule
    }

    /// Returns the effective daily reset schedule for the fallback Hive provider.
    pub fn fallback_reset_schedule(&self) -> evohime_model_gateway::config::LimitResetSchedule {
        let mut schedule = self.hive_fallback_reset_schedule;
        if self.hive_fallback_quota_reset_utc_midnight {
            schedule.enabled = true;
        }
        schedule
    }

    /// Normalizes a Hive provider profile name into the canonical map key.
    ///
    /// For the primary route (`is_fallback = false`), an empty or omitted profile
    /// resolves to `"rout"`. For the fallback route (`is_fallback = true`), an
    /// empty or omitted profile returns `None` (disabled).
    pub fn normalize_provider_config_key(
        profile: Option<&str>,
        is_fallback: bool,
    ) -> Option<String> {
        let normalized = profile
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_ascii_lowercase);
        if is_fallback {
            normalized
        } else {
            Some(normalized.unwrap_or_else(|| "rout".to_owned()))
        }
    }

    /// Returns the saved provider-level configuration for the active route.
    fn active_provider_config_base(&self, is_fallback: bool) -> HiveProviderRouteSettings {
        let profile = if is_fallback {
            self.hive_fallback_provider_profile.as_deref()
        } else {
            self.hive_provider_profile.as_deref()
        };
        let stored = Self::normalize_provider_config_key(profile, is_fallback).and_then(|key| {
            if is_fallback {
                self.hive_fallback_provider_configs.get(&key)
            } else {
                self.hive_provider_configs.get(&key)
            }
        });
        if let Some(config) = stored {
            return config.clone();
        }
        if is_fallback {
            HiveProviderRouteSettings {
                model: self.hive_fallback_model.clone(),
                limits: self.hive_fallback_provider_limits,
                daily_token_quota: self.hive_fallback_daily_token_quota,
                quota_reset_utc_midnight: self.hive_fallback_quota_reset_utc_midnight,
                reset_schedule: self.hive_fallback_reset_schedule,
                token_quota_configured: self.hive_fallback_token_quota_configured,
                ..HiveProviderRouteSettings::default()
            }
        } else {
            HiveProviderRouteSettings {
                model: self.hive_model.clone(),
                limits: self.hive_provider_limits,
                daily_token_quota: self.hive_daily_token_quota,
                quota_reset_utc_midnight: self.hive_quota_reset_utc_midnight,
                reset_schedule: self.hive_reset_schedule,
                token_quota_configured: self.hive_token_quota_configured,
                ..HiveProviderRouteSettings::default()
            }
        }
    }

    /// Captures effective settings for the active primary or fallback model.
    pub fn active_provider_config(&self, is_fallback: bool) -> HiveProviderRouteSettings {
        let mut config = self.active_provider_config_base(is_fallback);
        config.model = if is_fallback {
            self.hive_fallback_model.clone()
        } else {
            self.hive_model.clone()
        };
        if let Some(model) = config.model.as_deref() {
            if let Some(model_settings) = config.model_settings.get(model) {
                config.limits = model_settings.limits;
                config.daily_token_quota = model_settings.daily_token_quota;
                config.quota_reset_utc_midnight = model_settings.quota_reset_utc_midnight;
                config.reset_schedule = model_settings.reset_schedule;
                config.token_quota_configured = model_settings.token_quota_configured;
            }
        }
        config
    }

    /// Applies a `HiveProviderRouteSettings` entry to the active primary or fallback fields.
    pub fn set_active_provider_config(
        &mut self,
        config: HiveProviderRouteSettings,
        is_fallback: bool,
    ) {
        if is_fallback {
            self.hive_fallback_model = config.model;
            self.hive_fallback_provider_limits = config.limits;
            self.hive_fallback_daily_token_quota = config.daily_token_quota;
            self.hive_fallback_quota_reset_utc_midnight = config.quota_reset_utc_midnight;
            self.hive_fallback_reset_schedule = config.reset_schedule;
            self.hive_fallback_token_quota_configured = config.token_quota_configured;
        } else {
            self.hive_model = config.model;
            self.hive_provider_limits = config.limits;
            self.hive_daily_token_quota = config.daily_token_quota;
            self.hive_quota_reset_utc_midnight = config.quota_reset_utc_midnight;
            self.hive_reset_schedule = config.reset_schedule;
            self.hive_token_quota_configured = config.token_quota_configured;
        }
    }

    /// Returns stored per-model token weights for the active primary or fallback provider.
    pub fn active_model_token_weights(
        &self,
        is_fallback: bool,
    ) -> std::collections::BTreeMap<String, HiveModelTokenWeights> {
        let profile = if is_fallback {
            self.hive_fallback_provider_profile.as_deref()
        } else {
            self.hive_provider_profile.as_deref()
        };
        Self::normalize_provider_config_key(profile, is_fallback)
            .and_then(|key| {
                if is_fallback {
                    self.hive_fallback_provider_configs.get(&key)
                } else {
                    self.hive_provider_configs.get(&key)
                }
            })
            .map(|cfg| cfg.model_token_weights.clone())
            .unwrap_or_default()
    }

    /// Saves the currently active primary or fallback route settings under its
    /// normalized provider profile key.
    pub fn sync_active_to_provider_config(&mut self, is_fallback: bool) {
        let profile = if is_fallback {
            self.hive_fallback_provider_profile.as_deref()
        } else {
            self.hive_provider_profile.as_deref()
        };
        let Some(key) = Self::normalize_provider_config_key(profile, is_fallback) else {
            return;
        };
        let (model, current) = if is_fallback {
            (
                self.hive_fallback_model.clone(),
                HiveProviderModelSettings {
                    limits: self.hive_fallback_provider_limits,
                    daily_token_quota: self.hive_fallback_daily_token_quota,
                    quota_reset_utc_midnight: self.hive_fallback_quota_reset_utc_midnight,
                    reset_schedule: self.hive_fallback_reset_schedule,
                    token_quota_configured: self.hive_fallback_token_quota_configured,
                },
            )
        } else {
            (
                self.hive_model.clone(),
                HiveProviderModelSettings {
                    limits: self.hive_provider_limits,
                    daily_token_quota: self.hive_daily_token_quota,
                    quota_reset_utc_midnight: self.hive_quota_reset_utc_midnight,
                    reset_schedule: self.hive_reset_schedule,
                    token_quota_configured: self.hive_token_quota_configured,
                },
            )
        };
        let configs = if is_fallback {
            &mut self.hive_fallback_provider_configs
        } else {
            &mut self.hive_provider_configs
        };
        let provider_config = configs.entry(key).or_default();
        provider_config.model = model.clone();
        if let Some(model) = model {
            // An explicit per-model override is kept in sync even when the
            // current values match the provider defaults.
            provider_config.save_model_settings(&model, current);
        } else {
            provider_config.limits = current.limits;
            provider_config.daily_token_quota = current.daily_token_quota;
            provider_config.quota_reset_utc_midnight = current.quota_reset_utc_midnight;
            provider_config.reset_schedule = current.reset_schedule;
            provider_config.token_quota_configured = current.token_quota_configured;
        }
    }

    /// Explicitly saves the active limits as an override for the selected model.
    pub fn save_active_model_limits(&mut self, is_fallback: bool) {
        let model = if is_fallback {
            self.hive_fallback_model.clone()
        } else {
            self.hive_model.clone()
        };
        let Some(model) = model else {
            self.sync_active_to_provider_config(is_fallback);
            return;
        };
        let profile = if is_fallback {
            self.hive_fallback_provider_profile.as_deref()
        } else {
            self.hive_provider_profile.as_deref()
        };
        let Some(key) = Self::normalize_provider_config_key(profile, is_fallback) else {
            return;
        };
        let settings = if is_fallback {
            HiveProviderModelSettings {
                limits: self.hive_fallback_provider_limits,
                daily_token_quota: self.hive_fallback_daily_token_quota,
                quota_reset_utc_midnight: self.hive_fallback_quota_reset_utc_midnight,
                reset_schedule: self.hive_fallback_reset_schedule,
                token_quota_configured: self.hive_fallback_token_quota_configured,
            }
        } else {
            HiveProviderModelSettings {
                limits: self.hive_provider_limits,
                daily_token_quota: self.hive_daily_token_quota,
                quota_reset_utc_midnight: self.hive_quota_reset_utc_midnight,
                reset_schedule: self.hive_reset_schedule,
                token_quota_configured: self.hive_token_quota_configured,
            }
        };
        let configs = if is_fallback {
            &mut self.hive_fallback_provider_configs
        } else {
            &mut self.hive_provider_configs
        };
        let config = configs.entry(key).or_default();
        config.model = Some(model.clone());
        config.model_settings.insert(model, settings);
    }

    /// Updates active settings for a model selection and persists that selection.
    pub fn select_active_model(&mut self, model: Option<String>, is_fallback: bool) {
        if is_fallback {
            self.hive_fallback_model = model;
        } else {
            self.hive_model = model;
        }
        self.save_active_model_selection(is_fallback);
        self.apply_active_model_settings(is_fallback);
    }

    /// Selects a provider configuration and restores that provider's selected
    /// model settings. Calling this for the primary route with `None` selects
    /// its default provider profile.
    pub fn select_provider_profile(&mut self, profile: Option<String>, is_fallback: bool) {
        let next_key = Self::normalize_provider_config_key(profile.as_deref(), is_fallback);
        if is_fallback {
            self.hive_fallback_provider_profile = profile;
        } else {
            self.hive_provider_profile = profile;
        }
        if let Some(key) = next_key.as_deref() {
            self.apply_provider_config_to_active(key, is_fallback);
        } else {
            self.set_active_provider_config(HiveProviderRouteSettings::default(), is_fallback);
        }
        self.apply_active_model_settings(is_fallback);
    }

    /// Loads saved per-provider settings for `key` into the active primary or
    /// fallback fields, falling back to defaults when none are stored yet.
    pub fn apply_provider_config_to_active(&mut self, key: &str, is_fallback: bool) {
        let mut config = if is_fallback {
            self.hive_fallback_provider_configs.get(key).cloned()
        } else {
            self.hive_provider_configs.get(key).cloned()
        }
        .unwrap_or_default();
        if config.model.is_none() {
            config.model = if is_fallback {
                self.hive_fallback_model.clone()
            } else {
                self.hive_model.clone()
            };
        }
        if let Some(model_settings) = config
            .model
            .as_deref()
            .and_then(|model| config.model_settings.get(model))
            .copied()
        {
            config.limits = model_settings.limits;
            config.daily_token_quota = model_settings.daily_token_quota;
            config.quota_reset_utc_midnight = model_settings.quota_reset_utc_midnight;
            config.reset_schedule = model_settings.reset_schedule;
            config.token_quota_configured = model_settings.token_quota_configured;
        }
        self.set_active_provider_config(config, is_fallback);
    }

    /// Returns the per-provider config map enriched with the currently active
    /// route's settings if that provider does not yet have an explicit entry.
    pub fn effective_provider_configs(
        &self,
        is_fallback: bool,
    ) -> std::collections::BTreeMap<String, HiveProviderRouteSettings> {
        let mut map = if is_fallback {
            self.hive_fallback_provider_configs.clone()
        } else {
            self.hive_provider_configs.clone()
        };
        let profile = if is_fallback {
            self.hive_fallback_provider_profile.as_deref()
        } else {
            self.hive_provider_profile.as_deref()
        };
        if let Some(key) = Self::normalize_provider_config_key(profile, is_fallback) {
            let mut config = if is_fallback {
                self.hive_fallback_provider_configs
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| self.active_provider_config_base(true))
            } else {
                self.hive_provider_configs
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| self.active_provider_config_base(false))
            };
            if config.model.is_none() {
                config.model = if is_fallback {
                    self.hive_fallback_model.clone()
                } else {
                    self.hive_model.clone()
                };
            }
            map.insert(key, config);
        }
        map
    }

    /// Applies the saved override for the selected model, or provider defaults
    /// when the model does not have a per-model override.
    pub fn apply_active_model_settings(&mut self, is_fallback: bool) {
        let mut config = self.active_provider_config_base(is_fallback);
        config.model = if is_fallback {
            self.hive_fallback_model.clone()
        } else {
            self.hive_model.clone()
        };
        if let Some(model_settings) = config
            .model
            .as_deref()
            .and_then(|model| config.model_settings.get(model))
            .copied()
        {
            config.limits = model_settings.limits;
            config.daily_token_quota = model_settings.daily_token_quota;
            config.quota_reset_utc_midnight = model_settings.quota_reset_utc_midnight;
            config.reset_schedule = model_settings.reset_schedule;
            config.token_quota_configured = model_settings.token_quota_configured;
        }
        self.set_active_provider_config(config, is_fallback);
    }

    /// Saves the selected model for the active provider without replacing its
    /// defaults or any model-specific overrides.
    pub fn save_active_model_selection(&mut self, is_fallback: bool) {
        let profile = if is_fallback {
            self.hive_fallback_provider_profile.as_deref()
        } else {
            self.hive_provider_profile.as_deref()
        };
        let Some(key) = Self::normalize_provider_config_key(profile, is_fallback) else {
            return;
        };
        let model = if is_fallback {
            self.hive_fallback_model.clone()
        } else {
            self.hive_model.clone()
        };
        if is_fallback {
            self.hive_fallback_provider_configs
                .entry(key)
                .or_default()
                .model = model;
        } else {
            self.hive_provider_configs.entry(key).or_default().model = model;
        }
    }

    fn migrate_legacy_model_settings(&mut self) {
        if self.hive_limit_settings_by_model {
            return;
        }
        Self::migrate_provider_config_models(&mut self.hive_provider_configs);
        Self::migrate_provider_config_models(&mut self.hive_fallback_provider_configs);
        self.migrate_legacy_active_route(false);
        self.migrate_legacy_active_route(true);
        self.hive_limit_settings_by_model = true;
    }

    /// Migrates route-level limits when Core receives an older settings record.
    pub fn migrate_legacy_model_settings_for_ipc(&mut self) {
        self.migrate_legacy_model_settings();
    }

    fn migrate_legacy_active_route(&mut self, is_fallback: bool) {
        let profile = if is_fallback {
            self.hive_fallback_provider_profile.as_deref()
        } else {
            self.hive_provider_profile.as_deref()
        };
        let (model, settings) = if is_fallback {
            (
                self.hive_fallback_model.clone(),
                HiveProviderModelSettings {
                    limits: self.hive_fallback_provider_limits,
                    daily_token_quota: self.hive_fallback_daily_token_quota,
                    quota_reset_utc_midnight: self.hive_fallback_quota_reset_utc_midnight,
                    reset_schedule: self.hive_fallback_reset_schedule,
                    token_quota_configured: self.hive_fallback_token_quota_configured,
                },
            )
        } else {
            (
                self.hive_model.clone(),
                HiveProviderModelSettings {
                    limits: self.hive_provider_limits,
                    daily_token_quota: self.hive_daily_token_quota,
                    quota_reset_utc_midnight: self.hive_quota_reset_utc_midnight,
                    reset_schedule: self.hive_reset_schedule,
                    token_quota_configured: self.hive_token_quota_configured,
                },
            )
        };
        let Some(key) = Self::normalize_provider_config_key(profile, is_fallback) else {
            return;
        };
        let configs = if is_fallback {
            &mut self.hive_fallback_provider_configs
        } else {
            &mut self.hive_provider_configs
        };
        let config = configs.entry(key).or_default();
        let selected = if let Some(model) = model {
            let mut selected = settings;
            // A legacy active snapshot without an explicit quota must not erase
            // a positive quota already saved for this exact provider and model.
            // An explicitly configured zero (unlimited) remains authoritative.
            if let Some(saved) = config.model_settings.get(&model).filter(|saved| {
                !selected.token_quota_configured
                    && selected.daily_token_quota == 0
                    && saved.daily_token_quota > 0
            }) {
                selected.daily_token_quota = saved.daily_token_quota;
                selected.quota_reset_utc_midnight = saved.quota_reset_utc_midnight;
                selected.reset_schedule = saved.reset_schedule;
                selected.token_quota_configured = saved.token_quota_configured;
            }
            config.model_settings.insert(model.clone(), selected);
            config.model = Some(model);
            selected
        } else {
            config.limits = settings.limits;
            config.daily_token_quota = settings.daily_token_quota;
            config.quota_reset_utc_midnight = settings.quota_reset_utc_midnight;
            config.reset_schedule = settings.reset_schedule;
            config.token_quota_configured = settings.token_quota_configured;
            config.model = None;
            HiveProviderModelSettings {
                limits: config.limits,
                daily_token_quota: config.daily_token_quota,
                quota_reset_utc_midnight: config.quota_reset_utc_midnight,
                reset_schedule: config.reset_schedule,
                token_quota_configured: config.token_quota_configured,
            }
        };
        if is_fallback {
            self.hive_fallback_provider_limits = selected.limits;
            self.hive_fallback_daily_token_quota = selected.daily_token_quota;
            self.hive_fallback_quota_reset_utc_midnight = selected.quota_reset_utc_midnight;
            self.hive_fallback_reset_schedule = selected.reset_schedule;
            self.hive_fallback_token_quota_configured = selected.token_quota_configured;
        } else {
            self.hive_provider_limits = selected.limits;
            self.hive_daily_token_quota = selected.daily_token_quota;
            self.hive_quota_reset_utc_midnight = selected.quota_reset_utc_midnight;
            self.hive_reset_schedule = selected.reset_schedule;
            self.hive_token_quota_configured = selected.token_quota_configured;
        }
    }

    fn migrate_provider_config_models(
        configs: &mut std::collections::BTreeMap<String, HiveProviderRouteSettings>,
    ) {
        for config in configs.values_mut() {
            let Some(model) = config
                .model
                .as_deref()
                .map(str::trim)
                .filter(|model| !model.is_empty())
                .map(str::to_owned)
            else {
                continue;
            };
            config
                .model_settings
                .entry(model)
                .or_insert(HiveProviderModelSettings {
                    limits: config.limits,
                    daily_token_quota: config.daily_token_quota,
                    quota_reset_utc_midnight: config.quota_reset_utc_midnight,
                    reset_schedule: config.reset_schedule,
                    token_quota_configured: config.token_quota_configured,
                });
            config.limits = ProviderLimits::default();
            config.daily_token_quota = 0;
            config.quota_reset_utc_midnight = false;
            config.reset_schedule = evohime_model_gateway::config::LimitResetSchedule::default();
            config.token_quota_configured = false;
        }
    }

    /// Validates persisted or freshly submitted settings.
    pub fn validate(&self) -> Result<(), HiveSettingsError> {
        if self.schema_version != HIVE_SETTINGS_SCHEMA_VERSION {
            return Err(HiveSettingsError::UnsupportedVersion(self.schema_version));
        }
        // Допускаем только идентификатор опубликованной модели, а не произвольный
        // путь/команду. Фактический каталог проверяется владельцем app-server.
        if self.hive_codex_model.as_deref().is_some_and(|model| {
            model.is_empty()
                || model.len() > 128
                || !model.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/')
                })
        }) || (self.hive_execution_backend == HiveExecutionBackend::CodexCli
            && self.hive_codex_model.is_none())
        {
            return Err(HiveSettingsError::InvalidCodexModel);
        }
        if self
            .hive_codex_reasoning_effort
            .as_deref()
            .is_some_and(|effort| {
                effort.is_empty()
                    || effort.len() > 32
                    || !effort
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            })
        {
            return Err(HiveSettingsError::InvalidCodexModel);
        }
        if self.max_subagents_per_worker > MAX_SUBAGENT_HARD_LIMIT {
            return Err(HiveSettingsError::PerWorkerAboveHardLimit {
                value: self.max_subagents_per_worker,
                limit: MAX_SUBAGENT_HARD_LIMIT,
            });
        }
        if self.max_total_subagents_per_workflow == 0 {
            return Err(HiveSettingsError::MissingWorkflowGuard);
        }
        if self.max_total_subagents_per_workflow > MAX_SUBAGENT_HARD_LIMIT {
            return Err(HiveSettingsError::TotalAboveHardLimit {
                value: self.max_total_subagents_per_workflow,
                limit: MAX_SUBAGENT_HARD_LIMIT,
            });
        }
        if self.max_delegation_depth == 0
            || self.max_delegation_depth > MAX_DELEGATION_DEPTH_HARD_LIMIT
        {
            return Err(HiveSettingsError::InvalidDelegationDepth {
                value: self.max_delegation_depth,
                min: 1,
                max: MAX_DELEGATION_DEPTH_HARD_LIMIT,
            });
        }
        if !(MIN_LOCAL_OBSERVATION_INTERVAL_SECS..=MAX_LOCAL_OBSERVATION_INTERVAL_SECS)
            .contains(&self.local_observation_interval_secs)
        {
            return Err(HiveSettingsError::InvalidObservationInterval {
                field: "local_observation_interval_secs",
                value: self.local_observation_interval_secs,
                min: MIN_LOCAL_OBSERVATION_INTERVAL_SECS,
                max: MAX_LOCAL_OBSERVATION_INTERVAL_SECS,
            });
        }
        if !(MIN_LLM_DISPATCH_INTERVAL_SECS..=MAX_LLM_DISPATCH_INTERVAL_SECS)
            .contains(&self.llm_dispatch_interval_secs)
        {
            return Err(HiveSettingsError::InvalidObservationInterval {
                field: "llm_dispatch_interval_secs",
                value: self.llm_dispatch_interval_secs,
                min: MIN_LLM_DISPATCH_INTERVAL_SECS,
                max: MAX_LLM_DISPATCH_INTERVAL_SECS,
            });
        }
        if !self.daily_budget_usd.is_finite()
            || self.daily_budget_usd < 0.0
            || self.daily_budget_usd > MAX_DAILY_BUDGET_USD
        {
            return Err(HiveSettingsError::InvalidDailyBudget {
                value: self.daily_budget_usd,
                max: MAX_DAILY_BUDGET_USD,
            });
        }
        if self.hive_daily_token_quota > 1_000_000_000_000
            || self.hive_fallback_daily_token_quota > 1_000_000_000_000
            || self.hive_request_interval_ms
                > evohime_model_gateway::config::RequestPacingConfig::MAX_INTERVAL_MS
        {
            return Err(HiveSettingsError::InvalidProviderLimit);
        }
        if !self.hive_reset_schedule.is_valid() || !self.hive_fallback_reset_schedule.is_valid() {
            return Err(HiveSettingsError::InvalidProviderLimit);
        }
        if [&self.hive_model, &self.hive_fallback_model]
            .into_iter()
            .flatten()
            .any(|model| {
                model.is_empty()
                    || model.chars().count() > 128
                    || model.contains('\0')
                    || model.chars().any(char::is_whitespace)
            })
        {
            return Err(HiveSettingsError::InvalidProviderLimit);
        }
        for entry in self
            .hive_provider_configs
            .values()
            .chain(self.hive_fallback_provider_configs.values())
        {
            if entry.daily_token_quota > 1_000_000_000_000
                || entry.model.as_deref().is_some_and(|model| {
                    model.is_empty()
                        || model.chars().count() > 128
                        || model.contains('\0')
                        || model.chars().any(char::is_whitespace)
                })
                || !entry.reset_schedule.is_valid()
                || entry.model_settings.len() > 256
                || entry.model_settings.iter().any(|(model, settings)| {
                    model.is_empty()
                        || model.chars().count() > 128
                        || model.contains('\0')
                        || model.chars().any(char::is_whitespace)
                        || settings.daily_token_quota > 1_000_000_000_000
                        || !settings.reset_schedule.is_valid()
                })
                || entry.model_token_weights.len() > 64
                || entry.model_token_weights.iter().any(|(model, weights)| {
                    model.is_empty()
                        || model.chars().count() > 128
                        || model.contains('\0')
                        || model.chars().any(char::is_whitespace)
                        || !weights.is_valid()
                })
            {
                return Err(HiveSettingsError::InvalidProviderLimit);
            }
        }
        for path in &self.watched_repositories {
            validate_stored_project_path(path)?;
        }
        if self.project_permissions.len() > MAX_HIVE_PROJECTS_HARD_LIMIT
            || self.project_permissions.keys().any(|path| {
                path.trim() != path
                    || path.len() > 4_096
                    || !std::path::Path::new(path).is_absolute()
            })
        {
            return Err(HiveSettingsError::InvalidProjectPath(
                "project permission paths must be bounded absolute paths".into(),
            ));
        }
        if self
            .project_permissions
            .values()
            .chain(self.projects.iter().map(|project| &project.permissions))
            .any(|permissions| {
                permissions.git_push_policy != HiveGitPushPolicy::Manual
                    && (!permissions.push || !permissions.commit)
            })
        {
            return Err(HiveSettingsError::AutomaticPushRequiresCommitAndPush);
        }
        if self.projects.len() > MAX_HIVE_PROJECTS_HARD_LIMIT {
            return Err(HiveSettingsError::InvalidProjectPath(format!(
                "registered project count {} exceeds limit {MAX_HIVE_PROJECTS_HARD_LIMIT}",
                self.projects.len()
            )));
        }
        let mut seen_ids = std::collections::BTreeSet::new();
        for (idx, project) in self.projects.iter().enumerate() {
            let trimmed_id = project.project_id.trim();
            if trimmed_id.is_empty() || trimmed_id != project.project_id || trimmed_id.len() > 128 {
                return Err(HiveSettingsError::InvalidProjectPath(
                    "project_id must be a bounded non-empty identifier".into(),
                ));
            }
            if !seen_ids.insert(trimmed_id) {
                return Err(HiveSettingsError::InvalidProjectPath(format!(
                    "duplicate project_id: {trimmed_id}"
                )));
            }
            validate_project_parallel_override(project.max_parallel_subagents)?;
            validate_stored_project_path(&project.path)?;
            if self.projects[..idx]
                .iter()
                .any(|other| paths_refer_to_same_repo(&other.path, &project.path))
            {
                return Err(HiveSettingsError::InvalidProjectPath(format!(
                    "duplicate project path: {}",
                    project.path
                )));
            }
        }
        if self
            .paused_project_ids
            .iter()
            .any(|id| !seen_ids.contains(id.as_str()))
        {
            return Err(HiveSettingsError::InvalidProjectPath(
                "paused project must be registered".into(),
            ));
        }
        Ok(())
    }

    /// Returns the watched repositories scanned by the observation cycle.
    pub fn external_watched_repositories(&self) -> Vec<String> {
        self.watched_repositories
            .iter()
            .map(|repo| repo.trim())
            .filter(|repo| !repo.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// Returns all unique workspace paths scanned by the observation cycle.
    pub fn all_workspace_paths(&self) -> Vec<&str> {
        let mut all: Vec<&str> = Vec::new();
        for repo in &self.watched_repositories {
            let trimmed = repo.trim();
            if !trimmed.is_empty()
                && !all
                    .iter()
                    .any(|existing| paths_refer_to_same_repo(existing, trimmed))
            {
                all.push(trimmed);
            }
        }
        all
    }

    /// Returns all registered project worlds configured in the Hive.
    pub fn projects(&self) -> &[HiveProject] {
        &self.projects
    }

    /// Whether this stable project identity is paused for new assignments.
    pub fn is_project_paused(&self, project_id: &str) -> bool {
        self.paused_project_ids.contains(project_id)
    }

    /// Change scheduling participation without changing a project's identity or permissions.
    ///
    /// # Errors
    ///
    /// Rejects an unknown project identifier.
    pub fn set_project_paused(
        &mut self,
        project_id: &str,
        paused: bool,
    ) -> Result<(), HiveSettingsError> {
        let project_id = project_id.trim();
        if self.project_by_id(project_id).is_none() {
            return Err(HiveSettingsError::InvalidProjectPath(format!(
                "unknown project_id: {project_id}"
            )));
        }
        if paused {
            self.paused_project_ids.insert(project_id.to_owned());
        } else {
            self.paused_project_ids.remove(project_id);
        }
        Ok(())
    }

    /// Preserve authoritative pause state when a regular settings writer posts an older snapshot.
    /// Changing a paused identity is rejected by Core storage rather than guessed from paths.
    pub fn preserve_project_pauses_from(&mut self, current: &Self) {
        self.paused_project_ids = self
            .projects
            .iter()
            .filter(|project| current.is_project_paused(&project.project_id))
            .map(|project| project.project_id.clone())
            .collect();
    }

    /// Finds a registered project by its stable `project_id`.
    pub fn project_by_id(&self, project_id: &str) -> Option<&HiveProject> {
        let target = project_id.trim();
        if target.is_empty() {
            return None;
        }
        self.projects
            .iter()
            .find(|project| project.project_id == target)
    }

    /// Finds a registered project whose canonical checkout matches `path`.
    pub fn project_by_path(&self, path: &str) -> Option<&HiveProject> {
        let canonical = canonicalize_project_path(path);
        self.projects.iter().find(|project| {
            paths_refer_to_same_repo(&project.path, path)
                || (!canonical.is_empty() && paths_refer_to_same_repo(&project.path, &canonical))
        })
    }

    /// Returns the effective permissions for a registered `project_id`, falling
    /// back to safe read-only defaults when unknown.
    pub fn effective_permissions_for_project(&self, project_id: &str) -> HiveProjectPermissions {
        self.project_by_id(project_id)
            .map(|project| project.permissions)
            .unwrap_or_default()
    }

    /// Returns the effective permissions for a checkout path, checking registered
    /// `projects` first and falling back to legacy `project_permissions`.
    pub fn effective_permissions_for_path(&self, path: &str) -> HiveProjectPermissions {
        if let Some(project) = self.project_by_path(path) {
            return project.permissions;
        }
        self.project_permissions
            .iter()
            .find(|(key, _)| paths_refer_to_same_repo(key, path))
            .map(|(_, permissions)| *permissions)
            .unwrap_or_default()
    }

    /// Registers a new project world after validating and canonicalizing its path.
    pub fn register_project(
        &mut self,
        path: &str,
        name: Option<&str>,
        permissions: HiveProjectPermissions,
    ) -> Result<&HiveProject, HiveSettingsError> {
        validate_project_directory(path)?;
        let canonical = canonicalize_project_path(path);
        if self
            .projects
            .iter()
            .any(|existing| paths_refer_to_same_repo(&existing.path, &canonical))
        {
            return Err(HiveSettingsError::InvalidProjectPath(format!(
                "project already registered: {canonical}"
            )));
        }
        if self.projects.len() >= MAX_HIVE_PROJECTS_HARD_LIMIT {
            return Err(HiveSettingsError::InvalidProjectPath(format!(
                "registered project count exceeds limit {MAX_HIVE_PROJECTS_HARD_LIMIT}"
            )));
        }
        let resolved_name = name
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| default_project_name(&canonical));
        let project = HiveProject {
            project_id: uuid::Uuid::new_v4().to_string(),
            path: canonical,
            name: resolved_name,
            permissions,
            max_parallel_subagents: None,
        };
        self.projects.push(project);
        self.sync_legacy_fields_from_projects();
        self.projects
            .last()
            .ok_or_else(|| HiveSettingsError::Serialization("registered project missing".into()))
    }

    /// Updates an existing registered project's path, display name, or permissions.
    pub fn update_project(
        &mut self,
        project_id: &str,
        path: Option<&str>,
        name: Option<&str>,
        permissions: Option<HiveProjectPermissions>,
    ) -> Result<&HiveProject, HiveSettingsError> {
        let target_idx = self
            .projects
            .iter()
            .position(|project| project.project_id == project_id.trim())
            .ok_or_else(|| {
                HiveSettingsError::InvalidProjectPath(format!("unknown project_id: {project_id}"))
            })?;
        if let Some(new_path) = path {
            validate_project_directory(new_path)?;
            let canonical = canonicalize_project_path(new_path);
            if self.projects.iter().enumerate().any(|(idx, existing)| {
                idx != target_idx && paths_refer_to_same_repo(&existing.path, &canonical)
            }) {
                return Err(HiveSettingsError::InvalidProjectPath(format!(
                    "duplicate project path: {canonical}"
                )));
            }
            self.projects[target_idx].path = canonical;
        }
        if let Some(new_name) = name {
            let trimmed = new_name.trim();
            self.projects[target_idx].name = if trimmed.is_empty() {
                default_project_name(&self.projects[target_idx].path)
            } else {
                trimmed.to_owned()
            };
        }
        if let Some(new_permissions) = permissions {
            self.projects[target_idx].permissions = new_permissions;
        }
        self.sync_legacy_fields_from_projects();
        Ok(&self.projects[target_idx])
    }

    /// Persist the exact registered project's override without altering its permissions or identity.
    ///
    /// # Errors
    ///
    /// Rejects an unknown project or a value exceeding the hard ceiling.
    pub fn set_project_max_parallel_subagents(
        &mut self,
        project_id: &str,
        value: Option<u32>,
    ) -> Result<(), HiveSettingsError> {
        validate_project_parallel_override(value)?;
        let project = self
            .projects
            .iter_mut()
            .find(|project| project.project_id == project_id)
            .ok_or_else(|| HiveSettingsError::InvalidProjectPath("unknown project_id".into()))?;
        project.max_parallel_subagents = value;
        Ok(())
    }

    /// The project override or the existing user-selected default.
    pub fn project_parallel_ceiling(&self, project_id: Option<&str>) -> u32 {
        project_id
            .and_then(|id| self.project_by_id(id))
            .and_then(|project| project.max_parallel_subagents)
            .unwrap_or(self.max_parallel_subagents)
    }

    /// Removes a registered project world by `project_id`, returning it if found.
    pub fn remove_project(&mut self, project_id: &str) -> Option<HiveProject> {
        let idx = self
            .projects
            .iter()
            .position(|project| project.project_id == project_id.trim())?;
        let removed = self.projects.remove(idx);
        self.paused_project_ids.remove(&removed.project_id);
        self.sync_legacy_fields_from_projects();
        Some(removed)
    }

    /// Keeps legacy `watched_repositories` and `project_permissions` fields in sync
    /// with `projects` so older readers observe consistent metadata.
    pub fn sync_legacy_fields_from_projects(&mut self) {
        self.watched_repositories = self
            .projects
            .iter()
            .map(|project| project.path.clone())
            .collect();
        self.project_permissions = self
            .projects
            .iter()
            .map(|project| (project.path.clone(), project.permissions))
            .collect();
    }

    /// Idempotently migrates legacy `eva_workspace_path` (preserved as an
    /// unknown field by older schemas), `watched_repositories`, and
    /// `project_permissions` entries into [`Self::projects`].
    pub fn migrate_legacy_projects(&mut self, source_schema_version: u32) {
        let eva_path = self
            .unknown_fields
            .get("eva_workspace_path")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        let repos = self.watched_repositories.clone();
        let proactive_enabled = self.proactive_evolution_enabled;
        let project_permissions = self.project_permissions.clone();
        let mut add_if_missing = |raw_path: &str, is_eva_checkout: bool| {
            let trimmed = raw_path.trim();
            if trimmed.is_empty() {
                return;
            }
            let canonical = canonicalize_project_path(trimmed);
            if self.projects.iter().any(|existing| {
                paths_refer_to_same_repo(&existing.path, trimmed)
                    || paths_refer_to_same_repo(&existing.path, &canonical)
            }) {
                return;
            }
            if self.projects.len() >= MAX_HIVE_PROJECTS_HARD_LIMIT {
                return;
            }
            let mut perms = project_permissions
                .iter()
                .find(|(key, _)| {
                    paths_refer_to_same_repo(key, trimmed)
                        || paths_refer_to_same_repo(key, &canonical)
                })
                .map(|(_, value)| *value)
                .unwrap_or_default();
            if is_eva_checkout {
                perms.allow_self_tools = true;
                perms.allow_autonomous_pulse = proactive_enabled;
            } else if source_schema_version < HIVE_PROJECT_PERMISSIONS_SCHEMA_VERSION {
                perms.allow_self_tools = false;
                perms.allow_autonomous_pulse = false;
            }
            let target_path = if canonical.is_empty() {
                trimmed.to_owned()
            } else {
                canonical
            };
            self.projects.push(HiveProject {
                project_id: uuid::Uuid::new_v4().to_string(),
                name: default_project_name(&target_path),
                path: target_path,
                permissions: perms,
                max_parallel_subagents: None,
            });
        };

        if let Some(eva_path) = eva_path.as_deref() {
            add_if_missing(eva_path, true);
        }
        for repo in repos {
            add_if_missing(&repo, false);
        }
        self.sync_legacy_fields_from_projects();
        self.schema_version = HIVE_SETTINGS_SCHEMA_VERSION;
    }

    fn reconcile_current_projects(&mut self) {
        let repos = self.watched_repositories.clone();
        for raw_path in repos {
            let trimmed = raw_path.trim();
            if trimmed.is_empty()
                || self
                    .projects
                    .iter()
                    .any(|project| paths_refer_to_same_repo(&project.path, trimmed))
                || self.projects.len() >= MAX_HIVE_PROJECTS_HARD_LIMIT
            {
                continue;
            }
            let canonical = canonicalize_project_path(trimmed);
            let permissions = self
                .project_permissions
                .iter()
                .find(|(path, _)| {
                    paths_refer_to_same_repo(path, trimmed)
                        || paths_refer_to_same_repo(path, &canonical)
                })
                .map(|(_, value)| *value)
                .unwrap_or_default();
            let path = if canonical.is_empty() {
                trimmed.to_owned()
            } else {
                canonical
            };
            self.projects.push(HiveProject {
                project_id: uuid::Uuid::new_v4().to_string(),
                name: default_project_name(&path),
                path,
                permissions,
                max_parallel_subagents: None,
            });
        }
    }

    /// Returns the effective per-worker ceiling.
    ///
    /// `0` means "no separate per-worker ceiling", so the workflow guard is
    /// used instead. The result is always positive.
    pub fn effective_worker_ceiling(&self) -> u32 {
        if self.max_subagents_per_worker == 0 {
            self.max_total_subagents_per_workflow
        } else {
            self.max_subagents_per_worker
        }
        .min(self.max_total_subagents_per_workflow)
    }

    /// Returns the queen's available parallel capacity.
    ///
    /// A positive setting is the user's preferred maximum. Zero is automatic.
    /// Model Gateway capacity uses the active API provider's request windows.
    /// Long windows are enforced by request admission, not converted into an
    /// artificial per-minute worker ceiling. Codex has independent admission.
    pub fn effective_parallel_limit(&self) -> u32 {
        self.effective_parallel_limit_for_backend(self.hive_execution_backend)
    }

    /// Returns capacity for the backend pinned to an already accepted workflow.
    /// This is a batch ceiling, not permission to spawn or an available quota.
    /// Codex CLI still passes its own provider admission and role/scope guards.
    pub fn effective_parallel_limit_for_backend(&self, backend: HiveExecutionBackend) -> u32 {
        self.effective_project_parallel_limit_for_backend(backend, None)
    }

    /// Static batch ceiling for the selected registered project and pinned backend.
    /// A positive override replaces only the saved default, never provider admission.
    pub fn effective_project_parallel_limit_for_backend(
        &self,
        backend: HiveExecutionBackend,
        project_id: Option<&str>,
    ) -> u32 {
        let configured = self.project_parallel_ceiling(project_id);
        if backend == HiveExecutionBackend::CodexCli {
            return if configured > 0 { configured } else { u32::MAX };
        }
        let limits = self.active_provider_config(false).limits;
        let provider_budget = [limits.rpm, limits.rph, limits.rp4h, limits.rpd]
            .into_iter()
            .filter(|limit| *limit > 0)
            .min()
            .unwrap_or(u32::MAX);
        if configured > 0 {
            configured.min(provider_budget)
        } else {
            provider_budget
        }
    }

    /// Rejects a queen-authored ceiling that exceeds the safety guard.
    pub fn ensure_worker_ceiling(&self, requested: u32) -> Result<u32, HiveSettingsError> {
        if requested == 0 || requested > self.effective_worker_ceiling() {
            return Err(HiveSettingsError::WorkerCeilingAboveLimit {
                requested,
                limit: self.effective_worker_ceiling(),
            });
        }
        Ok(requested)
    }

    /// Rejects an extension that would exceed the workflow-wide guard.
    pub fn ensure_workflow_capacity(
        &self,
        requested_ceiling: u32,
        already_spawned: u32,
    ) -> Result<u32, HiveSettingsError> {
        self.ensure_worker_ceiling(requested_ceiling)?;
        if already_spawned > self.max_total_subagents_per_workflow {
            return Err(HiveSettingsError::WorkflowGuarded {
                spawned: already_spawned,
                limit: self.max_total_subagents_per_workflow,
            });
        }
        let remaining = self
            .max_total_subagents_per_workflow
            .saturating_sub(already_spawned);
        if requested_ceiling > remaining {
            return Err(HiveSettingsError::WorkflowCeilingAboveRemaining {
                requested: requested_ceiling,
                remaining,
            });
        }
        Ok(requested_ceiling)
    }

    /// Picks a deterministic ceiling for one task.
    ///
    /// This is the queen's default heuristic when no explicit decision is
    /// available. It only shapes a *ceiling*: a worker is free to stop earlier
    /// and never has to use the returned number. The value is derived from
    /// bounded task hints:
    ///
    /// `1 + independent_areas/2 + context_items/8 + goal_chars/400`, clamped
    /// to `[1, effective_worker_ceiling()]`. A task with no independent areas
    /// and a short goal therefore gets a ceiling of one sub-agent, not the
    /// configured default.
    pub fn choose_delegation_ceiling(&self, complexity: DelegationComplexity) -> u32 {
        let independent = complexity.independent_areas.min(MAX_SUBAGENT_HARD_LIMIT);
        let derived = 1_u32
            .saturating_add(independent / 2)
            .saturating_add((complexity.context_items as u32) / 8)
            .saturating_add((complexity.goal_chars as u32) / 400);
        derived.clamp(1, self.effective_worker_ceiling())
    }

    /// Serializes settings after validating them.
    pub fn to_json(&self) -> Result<Vec<u8>, HiveSettingsError> {
        self.validate()?;
        serde_json::to_vec(self)
            .map_err(|error| HiveSettingsError::Serialization(error.to_string()))
    }

    /// Parses and validates settings loaded from durable storage, migrating
    /// legacy single-list records and v1/v2 `watched_repositories` +
    /// `eva_workspace_path` entries into `projects`. The legacy special
    /// "Eva sources" path has no setting anymore: its checkout registers as an
    /// ordinary project and the consumed key is dropped from unknown fields.
    pub fn from_json(bytes: &[u8]) -> Result<Self, HiveSettingsError> {
        let mut value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|error| HiveSettingsError::Serialization(error.to_string()))?;
        let mut source_schema_version = HIVE_SETTINGS_SCHEMA_VERSION;
        let mut migrate_model_limits = false;
        if let Some(map) = value.as_object_mut() {
            let has_eva_key = map.contains_key("eva_workspace_path");
            let has_projects = map
                .get("projects")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|items| !items.is_empty());
            if !has_eva_key && !has_projects {
                if let Some(serde_json::Value::Array(items)) = map.get_mut("watched_repositories") {
                    if let Some(first_str) = items
                        .first()
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                    {
                        items.remove(0);
                        map.insert(
                            "eva_workspace_path".to_owned(),
                            serde_json::Value::String(first_str),
                        );
                    }
                }
            }
            if let Some(legacy_interval) = map.remove("pulse_interval_secs") {
                if !map.contains_key("llm_dispatch_interval_secs") {
                    if let Some(secs) = legacy_interval.as_u64() {
                        let clamped = secs.clamp(
                            MIN_LLM_DISPATCH_INTERVAL_SECS,
                            MAX_LLM_DISPATCH_INTERVAL_SECS,
                        );
                        map.insert(
                            "llm_dispatch_interval_secs".to_owned(),
                            serde_json::json!(clamped),
                        );
                    }
                }
            }
            source_schema_version = map
                .get("schema_version")
                .and_then(serde_json::Value::as_u64)
                .map(|v| v as u32)
                .unwrap_or(1);
            migrate_model_limits = source_schema_version < HIVE_SETTINGS_SCHEMA_VERSION
                || map
                    .get("hive_limit_settings_by_model")
                    .and_then(serde_json::Value::as_bool)
                    != Some(true);
            if source_schema_version < HIVE_SETTINGS_SCHEMA_VERSION
                && map
                    .get("max_parallel_subagents")
                    .and_then(serde_json::Value::as_u64)
                    == Some(LEGACY_DEFAULT_MAX_PARALLEL_SUBAGENTS)
            {
                map.insert("max_parallel_subagents".to_owned(), serde_json::json!(0));
            }
            if source_schema_version > 0 && source_schema_version < HIVE_SETTINGS_SCHEMA_VERSION {
                map.insert(
                    "schema_version".to_owned(),
                    serde_json::json!(HIVE_SETTINGS_SCHEMA_VERSION),
                );
            }
        }
        let mut settings: Self = serde_json::from_value(value)
            .map_err(|error| HiveSettingsError::Serialization(error.to_string()))?;
        if migrate_model_limits {
            settings.migrate_legacy_model_settings();
        }
        let has_legacy_eva_path = settings
            .unknown_fields
            .get("eva_workspace_path")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|path| !path.trim().is_empty());
        if source_schema_version < HIVE_SETTINGS_SCHEMA_VERSION || has_legacy_eva_path {
            settings.migrate_legacy_projects(source_schema_version);
        } else {
            // Current-schema settings may still come from builds that saved
            // watched paths without their corresponding project worlds.
            settings.reconcile_current_projects();
        }
        // The legacy "Eva sources" setting has been consumed into `projects`;
        // drop it so it does not round-trip in persisted settings forever.
        settings.unknown_fields.remove("eva_workspace_path");
        settings.validate()?;
        Ok(settings)
    }

    /// Schema document stored next to the snapshot for future migrations.
    pub fn schema_json() -> Vec<u8> {
        serde_json::json!({
            "schema_version": HIVE_SETTINGS_SCHEMA_VERSION,
            "fields": [
                {"name": "projects", "type": "list_of_registered_project_worlds", "default": [], "max_parallel_subagents": {"optional": true, "null": "inherit_default", "zero": "automatic", "maximum": MAX_SUBAGENT_HARD_LIMIT}},
                {"name": "paused_project_ids", "type": "set_of_registered_project_ids", "default": []},
                {"name": "project_permissions", "type": "map_of_project_path_to_explicit_permissions", "default": {}},
                {"name": "project_permissions.git_push_policy", "type": "enum", "values": ["manual", "after_each_commit", "after_goal_completion"], "default": "manual"},
                {"name": "max_subagents_per_worker", "type": "u32", "zero": "unbounded_up_to_total"},
                {"name": "max_parallel_subagents", "type": "u32", "zero": "queen_decides_from_task_complexity_and_provider_limits"},
                {"name": "max_total_subagents_per_workflow", "type": "u32", "zero": "invalid"},
                {"name": "max_delegation_depth", "type": "u8", "default": DEFAULT_MAX_DELEGATION_DEPTH, "zero": "invalid"},
                {"name": "local_observation_interval_secs", "type": "u64", "default": DEFAULT_LOCAL_OBSERVATION_INTERVAL_SECS, "min": MIN_LOCAL_OBSERVATION_INTERVAL_SECS, "max": MAX_LOCAL_OBSERVATION_INTERVAL_SECS},
                {"name": "llm_dispatch_interval_secs", "type": "u64", "default": DEFAULT_LLM_DISPATCH_INTERVAL_SECS, "min": MIN_LLM_DISPATCH_INTERVAL_SECS, "max": MAX_LLM_DISPATCH_INTERVAL_SECS},
                {"name": "daily_budget_usd", "type": "f64", "zero": "no_background_task"},
                {"name": "watched_repositories", "type": "list_of_existing_project_directories", "default": []},
                {"name": "hive_execution_backend", "type": "enum", "values": ["model_gateway", "codex_cli"], "default": "model_gateway"},
                {"name": "hive_codex_model", "type": "optional_string", "default": null},
                {"name": "hive_codex_reasoning_effort", "type": "optional_string", "default": null},
                {"name": "hive_provider_profile", "type": "optional_string", "default": null},
                {"name": "hive_model", "type": "optional_string", "default": null},
                {"name": "hive_fallback_provider_profile", "type": "optional_string", "default": null},
                {"name": "hive_fallback_model", "type": "optional_string", "default": null},
                {"name": "hive_provider_limits", "type": "provider_limits", "default": {"rpm": 0, "rph": 0, "rp4h": 0, "rpd": 0}},
                {"name": "hive_request_interval_ms", "type": "u64", "default": 0, "zero": "auto"},
                {"name": "hive_daily_token_quota", "type": "u64", "default": 0},
                {"name": "hive_quota_reset_utc_midnight", "type": "bool", "default": false},
                {"name": "hive_fallback_provider_limits", "type": "provider_limits", "default": {"rpm": 0, "rph": 0, "rp4h": 0, "rpd": 0}},
                {"name": "hive_fallback_daily_token_quota", "type": "u64", "default": 0},
                {"name": "hive_fallback_quota_reset_utc_midnight", "type": "bool", "default": false},
                {"name": "hive_token_quota_configured", "type": "bool", "default": false},
                {"name": "hive_fallback_token_quota_configured", "type": "bool", "default": false},
                {"name": "hive_provider_configs.model_settings", "type": "provider_model_settings_map", "default": {}},
                {"name": "proactive_evolution_enabled", "type": "bool", "default": false},
                {"name": "autonomous_admission_paused", "type": "bool", "default": false}
            ],
            "note": "ceilings are safety guards, not a spawn plan",
            "max_child_depth": DEFAULT_MAX_DELEGATION_DEPTH
        })
        .to_string()
        .into_bytes()
    }
}

/// Fixed namespace UUID used to derive deterministic per-project permission session IDs.
const HIVE_PROJECT_SESSION_NAMESPACE: uuid::Uuid =
    uuid::Uuid::from_u128(0x4556_4f48_494d_4500_4849_5645_5052_4f4a);

/// Derives a stable permission session ID from a project's `project_id`.
///
/// Moving a project directory preserves `project_id`, so its permission session
/// and grants remain intact across directory moves.
pub fn permission_session_uuid_for_project(project_id: &str) -> uuid::Uuid {
    uuid::Uuid::new_v5(
        &HIVE_PROJECT_SESSION_NAMESPACE,
        project_id.trim().as_bytes(),
    )
}

/// Normalizes a project directory path into a canonical absolute form without
/// Windows UNC verbatim (`\\?\`) prefixes when possible.
pub fn canonicalize_project_path(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    match std::fs::canonicalize(trimmed) {
        Ok(canonical) => {
            let rendered = canonical.to_string_lossy();
            if let Some(stripped) = rendered.strip_prefix(r"\\?\UNC\") {
                format!(r"\\{stripped}")
            } else if let Some(stripped) = rendered.strip_prefix(r"\\?\") {
                stripped.to_owned()
            } else {
                rendered.into_owned()
            }
        }
        Err(_) => trimmed.to_owned(),
    }
}

/// Derives a default human-readable project name from the final path segment.
pub fn default_project_name(path: &str) -> String {
    std::path::Path::new(path.trim())
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| path.trim().to_owned())
}

/// Compares two repository paths for equality after normalizing slashes,
/// trimming trailing separators, and applying case-insensitive matching.
pub fn paths_refer_to_same_repo(left: &str, right: &str) -> bool {
    fn normalize(raw: &str) -> String {
        raw.trim()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_ascii_lowercase()
    }
    let a = normalize(left);
    let b = normalize(right);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let ca = normalize(&canonicalize_project_path(left));
    let cb = normalize(&canonicalize_project_path(right));
    !ca.is_empty() && ca == cb
}

// Persisted projects can become temporarily unavailable or move between launches.
// Keep their identity and permissions until the user explicitly updates them.
fn validate_project_parallel_override(value: Option<u32>) -> Result<(), HiveSettingsError> {
    if value.is_some_and(|value| value > MAX_SUBAGENT_HARD_LIMIT) {
        return Err(HiveSettingsError::InvalidProjectPath(format!(
            "project maximum parallel agents must be 0..={MAX_SUBAGENT_HARD_LIMIT}"
        )));
    }
    Ok(())
}

fn validate_stored_project_path(path: &str) -> Result<(), HiveSettingsError> {
    let trimmed = path.trim();
    if trimmed.is_empty()
        || trimmed.len() > 4_096
        || trimmed.contains('\0')
        || !std::path::Path::new(trimmed).is_absolute()
    {
        return Err(HiveSettingsError::InvalidProjectPath(format!(
            "project path must be a bounded absolute path: {trimmed}"
        )));
    }
    Ok(())
}

/// Validates that a newly selected Hive project path points to an existing absolute directory.
pub fn validate_project_directory(path: &str) -> Result<(), HiveSettingsError> {
    validate_stored_project_path(path)?;
    let trimmed = path.trim();
    let candidate = std::path::Path::new(trimmed);
    if !candidate.is_dir() {
        return Err(HiveSettingsError::InvalidProjectPath(format!(
            "project directory must be an existing absolute directory: {trimmed}"
        )));
    }
    Ok(())
}

/// Invalid hive safety settings.
#[derive(Debug, Clone, PartialEq)]
pub enum HiveSettingsError {
    /// A registered project path or permission entry is invalid.
    InvalidProjectPath(String),
    /// Automatic publication needs both project commit and push permissions.
    AutomaticPushRequiresCommitAndPush,
    /// The persisted contract version is not supported.
    UnsupportedVersion(u32),
    /// The per-worker ceiling exceeds the hard implementation limit.
    PerWorkerAboveHardLimit {
        /// Submitted value.
        value: u32,
        /// Hard implementation limit.
        limit: u32,
    },
    /// The workflow-wide guard was set to zero.
    MissingWorkflowGuard,
    /// The workflow-wide guard exceeds the hard implementation limit.
    TotalAboveHardLimit {
        /// Submitted value.
        value: u32,
        /// Hard implementation limit.
        limit: u32,
    },
    /// The delegation depth is zero or exceeds the hard limit.
    InvalidDelegationDepth {
        /// Submitted depth.
        value: u8,
        /// Minimum accepted depth.
        min: u8,
        /// Maximum accepted depth.
        max: u8,
    },
    /// A queen-authored ceiling exceeds the effective safety ceiling.
    WorkerCeilingAboveLimit {
        /// Requested ceiling.
        requested: u32,
        /// Effective safety ceiling.
        limit: u32,
    },
    /// The workflow-wide guard was already reached.
    WorkflowGuarded {
        /// Sub-agents already spawned in the workflow.
        spawned: u32,
        /// Workflow-wide guard.
        limit: u32,
    },
    /// The requested ceiling exceeds the remaining workflow capacity.
    WorkflowCeilingAboveRemaining {
        /// Requested ceiling.
        requested: u32,
        /// Remaining workflow capacity.
        remaining: u32,
    },
    /// An observation or LLM dispatch interval is outside the accepted range.
    InvalidObservationInterval {
        /// Settings field name.
        field: &'static str,
        /// Submitted interval in seconds.
        value: u64,
        /// Minimum accepted interval.
        min: u64,
        /// Maximum accepted interval.
        max: u64,
    },
    /// The daily budget is negative, non-finite, or above the hard bound.
    InvalidDailyBudget {
        /// Submitted budget in USD.
        value: f64,
        /// Hard upper bound.
        max: f64,
    },
    /// A provider request or daily token limit exceeds its hard safety bound.
    InvalidProviderLimit,
    /// Codex требует отдельный ограниченный идентификатор модели.
    InvalidCodexModel,
    /// The settings could not be serialized or parsed.
    Serialization(String),
}

impl std::fmt::Display for HiveSettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidProjectPath(message) => write!(f, "invalid project path: {message}"),
            Self::AutomaticPushRequiresCommitAndPush => {
                write!(
                    f,
                    "automatic Git push requires the project's Commit and Push permissions"
                )
            }
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported hive settings version: {version}")
            }
            Self::PerWorkerAboveHardLimit { value, limit } => {
                write!(f, "max_subagents_per_worker {value} exceeds {limit}")
            }
            Self::MissingWorkflowGuard => {
                write!(f, "max_total_subagents_per_workflow must be positive")
            }
            Self::TotalAboveHardLimit { value, limit } => {
                write!(
                    f,
                    "max_total_subagents_per_workflow {value} exceeds {limit}"
                )
            }
            Self::InvalidDelegationDepth { value, min, max } => {
                write!(f, "max_delegation_depth {value} is outside {min}..={max}")
            }
            Self::WorkerCeilingAboveLimit { requested, limit } => {
                write!(
                    f,
                    "delegation ceiling {requested} exceeds hive limit {limit}"
                )
            }
            Self::WorkflowGuarded { spawned, limit } => {
                write!(
                    f,
                    "workflow already spawned {spawned} sub-agents, guard is {limit}"
                )
            }
            Self::WorkflowCeilingAboveRemaining {
                requested,
                remaining,
            } => {
                write!(
                    f,
                    "delegation ceiling {requested} exceeds remaining workflow capacity {remaining}"
                )
            }
            Self::InvalidObservationInterval {
                field,
                value,
                min,
                max,
            } => {
                write!(f, "{field} {value} is outside {min}..={max}")
            }
            Self::InvalidDailyBudget { value, max } => {
                write!(f, "daily_budget_usd {value} is outside 0..={max}")
            }
            Self::InvalidProviderLimit => write!(f, "provider limit is outside the accepted range"),
            Self::InvalidCodexModel => write!(f, "invalid_hive_codex_model"),
            Self::Serialization(message) => {
                write!(f, "hive settings serialization failed: {message}")
            }
        }
    }
}

impl std::error::Error for HiveSettingsError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_mode_is_additive_and_requires_explicit_resume() {
        let bytes = HiveSettings::default().to_json().unwrap();
        let mut old: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        old.as_object_mut()
            .unwrap()
            .remove("autonomous_admission_paused");
        let mut settings = HiveSettings::from_json(&serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(!settings.autonomous_admission_paused);
        assert!(!settings.apply_autonomy_mode(HiveAutonomyMode::Drain));
        assert!(settings.apply_autonomy_mode(HiveAutonomyMode::Run));
        assert!(settings.can_admit_autonomous_cycle());
        assert!(settings.apply_autonomy_mode(HiveAutonomyMode::Drain));
        assert!(settings.proactive_evolution_enabled);
        assert!(!settings.can_admit_autonomous_cycle());
        let mut restored = HiveSettings::from_json(&settings.to_json().unwrap()).unwrap();
        assert!(restored.autonomous_admission_paused);
        // Legacy startup and reconnect manipulate only the old boolean.
        restored.proactive_evolution_enabled = false;
        restored.proactive_evolution_enabled = true;
        assert!(!restored.can_admit_autonomous_cycle());
        assert!(restored.apply_autonomy_mode(HiveAutonomyMode::Run));
        assert!(restored.can_admit_autonomous_cycle());
        assert!(restored.apply_autonomy_mode(HiveAutonomyMode::Stop));
        assert!(!restored.can_admit_autonomous_cycle());
        assert!(!restored.autonomous_admission_paused);
    }

    #[test]
    fn hive_codex_backend_is_additive_and_never_replaces_api_profiles() {
        let mut settings = HiveSettings {
            hive_provider_profile: Some("rout".into()),
            hive_model: Some("api-model".into()),
            ..HiveSettings::default()
        };
        let legacy = settings.to_json().unwrap();
        let value: serde_json::Value = serde_json::from_slice(&legacy).unwrap();
        assert!(value.get("hive_execution_backend").is_none());
        assert_eq!(
            HiveSettings::from_json(&legacy)
                .unwrap()
                .hive_execution_backend,
            HiveExecutionBackend::ModelGateway
        );
        settings.hive_execution_backend = HiveExecutionBackend::CodexCli;
        assert!(matches!(
            settings.validate(),
            Err(HiveSettingsError::InvalidCodexModel)
        ));
        settings.hive_codex_model = Some("codex-model".into());
        let restored = HiveSettings::from_json(&settings.to_json().unwrap()).unwrap();
        assert_eq!(
            restored.hive_execution_backend,
            HiveExecutionBackend::CodexCli
        );
        assert_eq!(restored.hive_codex_model.as_deref(), Some("codex-model"));
        assert_eq!(
            restored.hive_provider_profile,
            settings.hive_provider_profile
        );
        assert_eq!(restored.hive_model, settings.hive_model);
        settings.hive_codex_model = Some("bad model".into());
        assert!(matches!(
            settings.validate(),
            Err(HiveSettingsError::InvalidCodexModel)
        ));
    }

    #[test]
    fn paused_project_round_trips_without_changing_identity_or_permissions() {
        let directory = std::env::temp_dir();
        let mut settings = HiveSettings::default();
        let project = settings
            .register_project(
                &directory.to_string_lossy(),
                Some("test"),
                HiveProjectPermissions::default(),
            )
            .unwrap()
            .clone();
        assert!(!settings.is_project_paused(&project.project_id));
        let stale = settings.clone();
        settings
            .set_project_paused(&project.project_id, true)
            .unwrap();
        let restored = HiveSettings::from_json(&settings.to_json().unwrap()).unwrap();
        assert!(restored.is_project_paused(&project.project_id));
        assert_eq!(restored.projects(), std::slice::from_ref(&project));
        assert_eq!(restored.watched_repositories, stale.watched_repositories);
        let mut unrelated_write = stale.clone();
        unrelated_write.preserve_project_pauses_from(&restored);
        assert!(unrelated_write.is_project_paused(&project.project_id));
        settings
            .set_project_paused(&project.project_id, false)
            .unwrap();
        unrelated_write.preserve_project_pauses_from(&settings);
        assert!(!unrelated_write.is_project_paused(&project.project_id));
        assert!(settings.set_project_paused("missing", true).is_err());
    }

    #[test]
    fn old_parallel_defaults_migrate_to_queen_managed_mode() {
        let mut legacy = serde_json::to_value(HiveSettings::default()).unwrap();
        legacy["schema_version"] = serde_json::json!(5);
        legacy["max_parallel_subagents"] = serde_json::json!(4);
        let migrated = HiveSettings::from_json(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert_eq!(migrated.schema_version, HIVE_SETTINGS_SCHEMA_VERSION);
        assert_eq!(migrated.max_parallel_subagents, 0);
        assert_eq!(migrated.effective_parallel_limit(), u32::MAX);
    }

    #[test]
    fn automatic_parallel_capacity_uses_active_provider_windows() {
        let mut settings = HiveSettings {
            hive_provider_limits: ProviderLimits {
                rpm: 28,
                rph: 600,
                rp4h: 2_400,
                rpd: 20_000,
            },
            ..HiveSettings::default()
        };
        assert_eq!(settings.effective_parallel_limit(), 28);
        settings.max_parallel_subagents = 7;
        assert_eq!(settings.effective_parallel_limit(), 7);
        settings.max_parallel_subagents = 0;
        settings.hive_provider_limits = ProviderLimits::default();
        assert_eq!(settings.effective_parallel_limit(), u32::MAX);
    }

    #[test]
    fn codex_parallel_capacity_ignores_saved_gateway_windows_but_keeps_user_ceiling() {
        let mut settings = HiveSettings {
            max_parallel_subagents: 28,
            hive_provider_limits: ProviderLimits {
                rpm: 9,
                ..ProviderLimits::default()
            },
            ..HiveSettings::default()
        };
        assert_eq!(settings.effective_parallel_limit(), 9);
        settings.hive_execution_backend = HiveExecutionBackend::CodexCli;
        assert_eq!(settings.effective_parallel_limit(), 28);
        // An existing Gateway run retains the API limit after a settings change.
        assert_eq!(
            settings.effective_parallel_limit_for_backend(HiveExecutionBackend::ModelGateway),
            9
        );
        settings.hive_provider_limits.rpd = 1000;
        assert_eq!(settings.effective_parallel_limit(), 28);
        assert_eq!(
            settings.effective_parallel_limit_for_backend(HiveExecutionBackend::ModelGateway),
            9
        );
        settings.max_parallel_subagents = 0;
        assert_eq!(settings.effective_parallel_limit(), u32::MAX);
        assert_eq!(settings.effective_worker_ceiling(), 16);
        assert_eq!(settings.max_total_subagents_per_workflow, 64);
    }

    #[test]
    fn legacy_provider_limits_migrate_to_the_selected_model() {
        let mut payload = serde_json::to_value(HiveSettings::default()).expect("settings value");
        payload
            .as_object_mut()
            .expect("settings object")
            .remove("hive_limit_settings_by_model");
        payload["schema_version"] = serde_json::json!(4);
        payload["hive_provider_profile"] = serde_json::json!("rout");
        payload["hive_model"] = serde_json::json!("model-a");
        payload["hive_provider_limits"] = serde_json::json!({
            "rpm": 28,
            "rph": 1_680,
            "rp4h": 6_720,
            "rpd": 40_320
        });
        payload["hive_provider_configs"] = serde_json::json!({
            "rout": {
                "model": "model-a",
                "limits": { "rpm": 28, "rph": 1_680, "rp4h": 6_720, "rpd": 40_320 }
            }
        });

        let settings = HiveSettings::from_json(
            &serde_json::to_vec(&payload).expect("serialize legacy settings"),
        )
        .expect("migrate legacy settings");
        assert!(settings.hive_limit_settings_by_model);
        let route = settings
            .hive_provider_configs
            .get("rout")
            .expect("provider route");
        assert_eq!(route.model_settings["model-a"].limits.rpm, 28);
        assert_eq!(route.limits, ProviderLimits::default());
        assert_eq!(settings.hive_provider_limits.rpm, 28);

        let mut schema_five_payload =
            serde_json::to_value(settings.clone()).expect("settings value");
        schema_five_payload["hive_provider_configs"]["rout"]["model_settings"] =
            serde_json::Value::Object(serde_json::Map::new());
        schema_five_payload["hive_provider_configs"]["rout"]["limits"] =
            serde_json::json!({ "rpm": 19, "rph": 0, "rp4h": 0, "rpd": 0 });
        schema_five_payload["hive_provider_limits"] =
            serde_json::json!({ "rpm": 19, "rph": 0, "rp4h": 0, "rpd": 0 });
        schema_five_payload
            .as_object_mut()
            .expect("settings object")
            .remove("hive_limit_settings_by_model");
        let schema_five_settings = HiveSettings::from_json(
            &serde_json::to_vec(&schema_five_payload).expect("serialize settings"),
        )
        .expect("migrate schema-five route settings");
        assert_eq!(
            schema_five_settings.hive_provider_configs["rout"].model_settings["model-a"]
                .limits
                .rpm,
            19
        );
        assert_eq!(schema_five_settings.hive_provider_limits.rpm, 19);

        let mut switched = settings.clone();
        switched.hive_model = Some("model-b".into());
        switched.apply_active_model_settings(false);
        assert_eq!(switched.hive_provider_limits, ProviderLimits::default());

        switched.hive_provider_limits = ProviderLimits {
            rpm: 5,
            ..ProviderLimits::default()
        };
        switched.save_active_model_limits(false);
        switched.hive_model = Some("model-a".into());
        switched.apply_active_model_settings(false);
        assert_eq!(switched.hive_provider_limits.rpm, 28);
        switched.hive_model = Some("model-b".into());
        switched.apply_active_model_settings(false);
        assert_eq!(switched.hive_provider_limits.rpm, 5);
        switched.select_active_model(None, false);
        assert_eq!(switched.hive_provider_limits, ProviderLimits::default());
    }

    #[test]
    fn model_switch_restores_provider_defaults_and_model_overrides() {
        let mut settings = HiveSettings {
            hive_provider_profile: Some("rout".into()),
            hive_model: Some("model-a".into()),
            ..HiveSettings::default()
        };
        settings.hive_provider_configs.insert(
            "rout".into(),
            HiveProviderRouteSettings {
                model: Some("model-a".into()),
                limits: ProviderLimits {
                    rpm: 20,
                    ..ProviderLimits::default()
                },
                daily_token_quota: 900,
                model_settings: std::collections::BTreeMap::from([(
                    "model-a".into(),
                    HiveProviderModelSettings {
                        limits: ProviderLimits {
                            rpm: 11,
                            ..ProviderLimits::default()
                        },
                        daily_token_quota: 500,
                        token_quota_configured: true,
                        ..HiveProviderModelSettings::default()
                    },
                )]),
                ..HiveProviderRouteSettings::default()
            },
        );
        settings.hive_provider_limits.rpm = 11;
        settings.hive_daily_token_quota = 500;

        settings.hive_model = Some("model-b".into());
        settings.apply_active_model_settings(false);
        assert_eq!(settings.hive_provider_limits.rpm, 20);
        assert_eq!(settings.hive_daily_token_quota, 900);

        settings.hive_provider_limits.rpm = 7;
        settings.hive_daily_token_quota = 300;
        settings.save_active_model_limits(false);
        settings.hive_model = Some("model-a".into());
        settings.apply_active_model_settings(false);
        assert_eq!(settings.hive_provider_limits.rpm, 11);
        assert_eq!(settings.hive_daily_token_quota, 500);
        settings.hive_model = Some("model-b".into());
        settings.apply_active_model_settings(false);
        assert_eq!(settings.hive_provider_limits.rpm, 7);
        assert_eq!(settings.hive_daily_token_quota, 300);
    }

    #[test]
    fn explicit_model_values_equal_to_provider_defaults_are_still_saved_as_override() {
        let mut settings = HiveSettings {
            hive_provider_profile: Some("rout".into()),
            hive_model: Some("model-a".into()),
            ..HiveSettings::default()
        };
        let defaults = HiveProviderRouteSettings {
            model: Some("model-a".into()),
            limits: ProviderLimits {
                rpm: 10,
                ..ProviderLimits::default()
            },
            daily_token_quota: 100,
            token_quota_configured: true,
            ..HiveProviderRouteSettings::default()
        };
        settings
            .hive_provider_configs
            .insert("rout".into(), defaults);
        settings.apply_active_model_settings(false);
        settings.sync_active_to_provider_config(false);
        assert!(settings.hive_provider_configs["rout"]
            .model_settings
            .is_empty());

        settings.save_active_model_limits(false);
        let route = &settings.hive_provider_configs["rout"];
        assert_eq!(route.model_settings["model-a"].limits.rpm, 10);
        assert_eq!(route.model_settings["model-a"].daily_token_quota, 100);
        assert!(route.model_settings["model-a"].token_quota_configured);

        let route = settings.hive_provider_configs.get_mut("rout").unwrap();
        route.limits.rpm = 20;
        settings.apply_active_model_settings(false);
        assert_eq!(settings.hive_provider_limits.rpm, 10);
    }

    #[test]
    fn model_limits_are_independent_for_primary_and_fallback_routes() {
        let mut settings = HiveSettings {
            hive_provider_profile: Some("rout".into()),
            hive_model: Some("shared-model".into()),
            hive_fallback_provider_profile: Some("deepseek".into()),
            hive_fallback_model: Some("shared-model".into()),
            ..HiveSettings::default()
        };
        settings.hive_provider_limits.rpm = 12;
        settings.hive_fallback_provider_limits.rpm = 3;

        settings.save_active_model_limits(false);
        settings.save_active_model_limits(true);
        settings.hive_provider_limits.rpm = 0;
        settings.hive_fallback_provider_limits.rpm = 0;
        settings.apply_active_model_settings(false);
        settings.apply_active_model_settings(true);

        assert_eq!(settings.hive_provider_limits.rpm, 12);
        assert_eq!(settings.hive_fallback_provider_limits.rpm, 3);
        assert_eq!(
            settings.hive_provider_configs["rout"].model_settings["shared-model"]
                .limits
                .rpm,
            12
        );
        assert_eq!(
            settings.hive_fallback_provider_configs["deepseek"].model_settings["shared-model"]
                .limits
                .rpm,
            3
        );
    }

    #[test]
    fn legacy_route_limits_migrate_to_model_without_changing_other_providers() {
        let mut payload = serde_json::to_value(HiveSettings::default()).expect("settings value");
        payload
            .as_object_mut()
            .expect("settings object")
            .remove("hive_limit_settings_by_model");
        payload["schema_version"] = serde_json::json!(4);
        payload["hive_provider_profile"] = serde_json::json!("rout");
        payload["hive_model"] = serde_json::json!("model-a");
        payload["hive_provider_limits"] = serde_json::json!({
            "rpm": 28, "rph": 0, "rp4h": 0, "rpd": 0
        });
        payload["hive_provider_configs"] = serde_json::json!({
            "rout": {
                "model": "model-a",
                "limits": {"rpm": 28, "rph": 0, "rp4h": 0, "rpd": 0},
                "daily_token_quota": 1000
            },
            "other": {
                "model": "model-x",
                "limits": {"rpm": 9, "rph": 0, "rp4h": 0, "rpd": 0},
                "daily_token_quota": 700
            }
        });
        payload["hive_fallback_provider_profile"] = serde_json::json!("deepseek");
        payload["hive_fallback_model"] = serde_json::json!("fallback-a");
        payload["hive_fallback_provider_limits"] = serde_json::json!({
            "rpm": 4, "rph": 0, "rp4h": 0, "rpd": 0
        });
        payload["hive_fallback_daily_token_quota"] = serde_json::json!(600);

        let settings = HiveSettings::from_json(
            &serde_json::to_vec(&payload).expect("serialize legacy settings"),
        )
        .expect("migrate legacy settings");
        assert_eq!(settings.hive_provider_configs["rout"].limits.rpm, 0);
        assert_eq!(
            settings.hive_provider_configs["rout"].model_settings["model-a"]
                .limits
                .rpm,
            28
        );
        assert_eq!(
            settings.hive_fallback_provider_configs["deepseek"]
                .limits
                .rpm,
            0
        );
        assert_eq!(
            settings.hive_fallback_provider_configs["deepseek"].model_settings["fallback-a"]
                .limits
                .rpm,
            4
        );
        assert_eq!(settings.hive_provider_configs["other"].limits.rpm, 0);
        assert_eq!(
            settings.hive_provider_configs["other"].model_settings["model-x"]
                .limits
                .rpm,
            9
        );
        assert_eq!(settings.hive_provider_limits.rpm, 28);
        assert_eq!(settings.hive_daily_token_quota, 1000);
        assert_eq!(settings.hive_fallback_provider_limits.rpm, 4);
        assert_eq!(settings.hive_fallback_daily_token_quota, 600);

        // A legacy explicit zero is distinct from an absent/default flat quota.
        payload["hive_daily_token_quota"] = serde_json::json!(0);
        payload["hive_token_quota_configured"] = serde_json::json!(true);
        let explicit_zero = HiveSettings::from_json(
            &serde_json::to_vec(&payload).expect("serialize explicit zero"),
        )
        .expect("migrate explicit zero");
        assert_eq!(explicit_zero.hive_daily_token_quota, 0);
        assert!(explicit_zero.hive_token_quota_configured);
        assert_eq!(
            explicit_zero.hive_provider_configs["rout"].model_settings["model-a"].daily_token_quota,
            0
        );
        assert_eq!(explicit_zero.hive_fallback_daily_token_quota, 600);
    }

    #[test]
    fn provider_switch_restores_that_providers_model_and_limits() {
        let mut settings = HiveSettings::default();
        settings.hive_provider_configs.insert(
            "rout".into(),
            HiveProviderRouteSettings {
                model: Some("model-a".into()),
                model_settings: std::collections::BTreeMap::from([(
                    "model-a".into(),
                    HiveProviderModelSettings {
                        limits: ProviderLimits {
                            rpm: 24,
                            ..ProviderLimits::default()
                        },
                        ..HiveProviderModelSettings::default()
                    },
                )]),
                ..HiveProviderRouteSettings::default()
            },
        );
        settings.hive_provider_configs.insert(
            "deepseek".into(),
            HiveProviderRouteSettings {
                model: Some("deepseek-chat".into()),
                model_settings: std::collections::BTreeMap::from([(
                    "deepseek-chat".into(),
                    HiveProviderModelSettings {
                        limits: ProviderLimits {
                            rpm: 6,
                            ..ProviderLimits::default()
                        },
                        ..HiveProviderModelSettings::default()
                    },
                )]),
                ..HiveProviderRouteSettings::default()
            },
        );
        settings.hive_provider_profile = Some("rout".into());
        settings.hive_model = Some("model-a".into());
        settings.hive_provider_limits.rpm = 24;

        settings.select_provider_profile(Some("deepseek".into()), false);
        assert_eq!(settings.hive_model.as_deref(), Some("deepseek-chat"));
        assert_eq!(settings.hive_provider_limits.rpm, 6);
        settings.select_provider_profile(Some("rout".into()), false);
        assert_eq!(settings.hive_model.as_deref(), Some("model-a"));
        assert_eq!(settings.hive_provider_limits.rpm, 24);
    }

    #[test]
    fn legacy_project_permissions_default_git_push_policy_to_manual() {
        let permissions: HiveProjectPermissions =
            serde_json::from_value(serde_json::json!({"push": true}))
                .expect("deserialize legacy project permissions");
        assert!(permissions.push);
        assert_eq!(permissions.git_push_policy, HiveGitPushPolicy::Manual);
    }

    #[test]
    fn automatic_git_push_policy_requires_commit_and_push_permissions() {
        let mut settings = HiveSettings::default();
        settings.project_permissions.insert(
            std::env::temp_dir().to_string_lossy().into_owned(),
            HiveProjectPermissions {
                git_push_policy: HiveGitPushPolicy::AfterEachCommit,
                ..HiveProjectPermissions::default()
            },
        );

        assert!(matches!(
            settings.validate(),
            Err(HiveSettingsError::AutomaticPushRequiresCommitAndPush)
        ));
    }

    #[test]
    fn automatic_git_push_policy_accepts_explicit_commit_and_push_permissions() {
        let mut settings = HiveSettings::default();
        settings.project_permissions.insert(
            std::env::temp_dir().to_string_lossy().into_owned(),
            HiveProjectPermissions {
                commit: true,
                push: true,
                git_push_policy: HiveGitPushPolicy::AfterGoalCompletion,
                ..HiveProjectPermissions::default()
            },
        );

        assert!(settings.validate().is_ok());
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "evohime_hive_contract_{name}_{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn init_git_dir(dir: &std::path::Path) {
        let output = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir)
            .output()
            .expect("run git init");
        assert!(output.status.success(), "git init failed");
    }

    #[test]
    fn v2_settings_migration_preserves_old_capabilities_and_is_idempotent() {
        let eva_dir = temp_dir("eva");
        init_git_dir(&eva_dir);
        let watched_dir = temp_dir("watched");
        let eva_str = eva_dir.to_string_lossy().to_string();
        let watched_str = watched_dir.to_string_lossy().to_string();

        let v2_json = serde_json::json!({
            "schema_version": 2,
            "max_subagents_per_worker": 8,
            "max_parallel_subagents": 2,
            "max_total_subagents_per_workflow": 32,
            "eva_workspace_path": eva_str,
            "watched_repositories": [watched_str],
            "proactive_evolution_enabled": true,
            "project_permissions": {
                watched_str.clone(): {
                    "read": true,
                    "edit": true,
                    "run_commands": false,
                    "commit": false,
                    "push": false
                }
            }
        });
        let raw = serde_json::to_vec(&v2_json).expect("serialize v2");
        let mut settings = HiveSettings::from_json(&raw).expect("migrate v2");

        assert!(!settings.unknown_fields.contains_key("eva_workspace_path"));
        let roundtrip = settings.to_json().expect("serialize migrated");
        let reparsed: serde_json::Value = serde_json::from_slice(&roundtrip).expect("value");
        assert!(reparsed.get("eva_workspace_path").is_none());

        assert_eq!(settings.schema_version, HIVE_SETTINGS_SCHEMA_VERSION);
        assert_eq!(settings.projects.len(), 2);

        let eva_project = settings
            .project_by_path(&eva_str)
            .expect("eva project migrated");
        assert!(eva_project.permissions.allow_self_tools);
        assert!(eva_project.permissions.allow_autonomous_pulse);

        let watched_project = settings
            .project_by_path(&watched_str)
            .expect("watched project migrated");
        assert!(watched_project.permissions.read);
        assert!(watched_project.permissions.edit);
        assert!(!watched_project.permissions.allow_self_tools);
        assert!(!watched_project.permissions.allow_autonomous_pulse);

        // Idempotency: migrating again does not duplicate projects or change IDs.
        let ids_before: Vec<String> = settings
            .projects
            .iter()
            .map(|p| p.project_id.clone())
            .collect();
        settings.migrate_legacy_projects(2);
        let ids_after: Vec<String> = settings
            .projects
            .iter()
            .map(|p| p.project_id.clone())
            .collect();
        assert_eq!(ids_before, ids_after);

        let _ = std::fs::remove_dir_all(&eva_dir);
        let _ = std::fs::remove_dir_all(&watched_dir);
    }

    #[test]
    fn v2_settings_with_proactive_disabled_keeps_autonomous_pulse_off() {
        let eva_dir = temp_dir("eva_no_pulse");
        init_git_dir(&eva_dir);
        let eva_str = eva_dir.to_string_lossy().to_string();

        let v2_json = serde_json::json!({
            "schema_version": 2,
            "max_subagents_per_worker": 8,
            "max_parallel_subagents": 2,
            "max_total_subagents_per_workflow": 32,
            "eva_workspace_path": eva_str,
            "proactive_evolution_enabled": false
        });
        let raw = serde_json::to_vec(&v2_json).expect("serialize v2");
        let settings = HiveSettings::from_json(&raw).expect("migrate v2");
        let eva_project = settings
            .project_by_path(&eva_str)
            .expect("eva project migrated");
        assert!(eva_project.permissions.allow_self_tools);
        assert!(!eva_project.permissions.allow_autonomous_pulse);

        let _ = std::fs::remove_dir_all(&eva_dir);
    }

    #[test]
    fn v3_project_permissions_survive_v4_git_push_policy_migration() {
        let project_dir = temp_dir("v3_push_policy");
        let path = project_dir.to_string_lossy().to_string();
        let raw = serde_json::to_vec(&serde_json::json!({
            "schema_version": 3,
            "max_subagents_per_worker": 8,
            "max_parallel_subagents": 2,
            "max_total_subagents_per_workflow": 32,
            "projects": [{
                "project_id": "project-v3",
                "path": path,
                "name": "Existing project",
                "permissions": {
                    "read": true,
                    "edit": true,
                    "run_commands": true,
                    "commit": true,
                    "push": true,
                    "allow_self_tools": true,
                    "allow_autonomous_pulse": true
                }
            }]
        }))
        .expect("serialize v3 settings");

        let settings = HiveSettings::from_json(&raw).expect("migrate v3 settings");
        let project = settings
            .project_by_id("project-v3")
            .expect("existing project");
        assert_eq!(settings.schema_version, HIVE_SETTINGS_SCHEMA_VERSION);
        assert!(project.permissions.commit);
        assert!(project.permissions.push);
        assert!(project.permissions.allow_self_tools);
        assert!(project.permissions.allow_autonomous_pulse);
        assert_eq!(
            project.permissions.git_push_policy,
            HiveGitPushPolicy::Manual
        );

        let _ = std::fs::remove_dir_all(&project_dir);
    }

    #[test]
    fn forward_compat_preserves_unknown_fields() {
        let payload = serde_json::json!({
            "schema_version": HIVE_SETTINGS_SCHEMA_VERSION,
            "max_subagents_per_worker": 4,
            "max_parallel_subagents": 2,
            "max_total_subagents_per_workflow": 16,
            "future_flag": "keep_me"
        });
        let raw = serde_json::to_vec(&payload).expect("serialize");
        let settings = HiveSettings::from_json(&raw).expect("parse with unknown field");
        let roundtrip = settings.to_json().expect("re-serialize");
        let reparsed: serde_json::Value = serde_json::from_slice(&roundtrip).expect("value");
        assert_eq!(reparsed["future_flag"], serde_json::json!("keep_me"));
    }

    #[test]
    fn register_and_update_project_preserves_id_and_rejects_duplicates() {
        let dir_a = temp_dir("proj_a");
        let dir_b = temp_dir("proj_b");
        let path_a = dir_a.to_string_lossy().to_string();
        let path_b = dir_b.to_string_lossy().to_string();

        let mut settings = HiveSettings::default();
        let id = settings
            .register_project(&path_a, Some("Alpha"), HiveProjectPermissions::default())
            .expect("register")
            .project_id
            .clone();

        // Duplicate checkout path is rejected.
        assert!(settings
            .register_project(&path_a, Some("Dup"), HiveProjectPermissions::default())
            .is_err());

        // Moving directory updates path while preserving project_id.
        let updated = settings
            .update_project(&id, Some(&path_b), None, None)
            .expect("update path");
        assert_eq!(updated.project_id, id);
        assert!(paths_refer_to_same_repo(&updated.path, &path_b));

        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }

    #[test]
    fn project_parallel_overrides_roundtrip_without_changing_default_or_provider_limit() {
        let dir_a = temp_dir("parallel_a");
        let dir_b = temp_dir("parallel_b");
        let mut settings = HiveSettings {
            max_parallel_subagents: 4,
            hive_provider_limits: ProviderLimits {
                rpm: 9,
                ..Default::default()
            },
            ..HiveSettings::default()
        };
        let a = settings
            .register_project(&dir_a.to_string_lossy(), Some("A"), Default::default())
            .unwrap()
            .project_id
            .clone();
        let b = settings
            .register_project(&dir_b.to_string_lossy(), Some("B"), Default::default())
            .unwrap()
            .project_id
            .clone();
        assert_eq!(settings.project_parallel_ceiling(Some(&a)), 4);
        settings
            .set_project_max_parallel_subagents(&a, Some(28))
            .unwrap();
        settings
            .set_project_max_parallel_subagents(&b, Some(0))
            .unwrap();
        assert_eq!(settings.project_parallel_ceiling(Some(&a)), 28);
        assert_eq!(settings.project_parallel_ceiling(Some(&b)), 0);
        assert_eq!(
            settings.effective_project_parallel_limit_for_backend(
                HiveExecutionBackend::CodexCli,
                Some(&a)
            ),
            28
        );
        assert_eq!(
            settings.effective_project_parallel_limit_for_backend(
                HiveExecutionBackend::ModelGateway,
                Some(&a)
            ),
            9
        );
        let mut roundtrip = HiveSettings::from_json(&settings.to_json().unwrap()).unwrap();
        assert_eq!(roundtrip.max_parallel_subagents, 4);
        assert_eq!(
            roundtrip.project_by_id(&a).unwrap().max_parallel_subagents,
            Some(28)
        );
        assert_eq!(
            roundtrip.project_by_id(&b).unwrap().max_parallel_subagents,
            Some(0)
        );
        roundtrip.max_parallel_subagents = 28;
        roundtrip
            .set_project_max_parallel_subagents(&a, Some(8))
            .unwrap();
        roundtrip
            .set_project_max_parallel_subagents(&b, None)
            .unwrap();
        assert_eq!(roundtrip.project_parallel_ceiling(Some(&a)), 8);
        assert_eq!(roundtrip.project_parallel_ceiling(Some(&b)), 28);
        assert!(roundtrip
            .set_project_max_parallel_subagents("unknown", Some(2))
            .is_err());
        assert!(roundtrip
            .set_project_max_parallel_subagents(&a, Some(MAX_SUBAGENT_HARD_LIMIT + 1))
            .is_err());
        assert_eq!(roundtrip.project_parallel_ceiling(Some(&a)), 8);
        let _ = std::fs::remove_dir_all(&dir_a);
        let _ = std::fs::remove_dir_all(&dir_b);
    }
}
