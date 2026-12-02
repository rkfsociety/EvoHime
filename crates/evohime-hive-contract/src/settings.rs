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
//! - `max_parallel_subagents = 0` means "no separate parallel ceiling": the
//!   parallel limit is bounded by the effective worker ceiling;
//! - `max_total_subagents_per_workflow = 0` is invalid. This value is the last
//!   guard and must always stay positive.
//!
//! The settings are persisted through the existing metadata-only
//! `schema_agent_configurations` store under the `hive` scope, so this module
//! does not add a second configuration owner or a new database table.

use std::process::Stdio;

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
    /// Allow agents in this project to use Self-Tools (`eva_workspace_*`).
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
            allow_self_tools: false,
            allow_autonomous_pulse: false,
        }
    }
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
}

/// Maximum number of registered projects allowed in [`HiveSettings`].
pub const MAX_HIVE_PROJECTS_HARD_LIMIT: usize = 256;

/// Version of the persisted [`HiveSettings`] contract.
pub const HIVE_SETTINGS_SCHEMA_VERSION: u32 = 3;
/// Default per-worker sub-agent ceiling.
pub const DEFAULT_MAX_SUBAGENTS_PER_WORKER: u32 = 16;
/// Default number of sub-agents a worker may keep in flight.
pub const DEFAULT_MAX_PARALLEL_SUBAGENTS: u32 = 4;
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
/// Hard upper bound accepted for the parallel sub-agent ceiling.
pub const MAX_PARALLEL_HARD_LIMIT: u32 = 32;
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

/// Per-provider route settings stored for a specific primary or fallback Hive provider.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HiveProviderRouteSettings {
    /// Optional model override for this provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// User-defined request caps for this provider.
    #[serde(default)]
    pub limits: ProviderLimits,
    /// Optional daily token quota for this provider (`0` means unlimited).
    #[serde(default)]
    pub daily_token_quota: u64,
    /// Whether the token quota resets at UTC midnight.
    #[serde(default)]
    pub quota_reset_utc_midnight: bool,
    /// Daily reset schedule for this provider.
    #[serde(default)]
    pub reset_schedule: evohime_model_gateway::config::LimitResetSchedule,
    /// Whether a token quota was explicitly configured.
    #[serde(default)]
    pub token_quota_configured: bool,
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
    /// Maximum sub-agents one worker keeps in flight. `0` means "no separate
    /// parallel ceiling"; the effective worker ceiling still applies.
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
    /// Optional isolated Git checkout of EvoHime used for self-development.
    #[serde(default)]
    pub eva_workspace_path: Option<String>,
    /// Optional external Git repositories watched by Queen observation cycle.
    #[serde(default)]
    pub watched_repositories: Vec<String>,
    /// Explicit per-project permission overrides, keyed by validated checkout path.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub project_permissions: std::collections::BTreeMap<String, HiveProjectPermissions>,
    /// Registered Hive project worlds, each with a stable `project_id` and its own Queen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<HiveProject>,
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
            eva_workspace_path: None,
            watched_repositories: Vec::new(),
            project_permissions: std::collections::BTreeMap::new(),
            projects: Vec::new(),
            hive_provider_profile: None,
            hive_model: None,
            hive_fallback_provider_profile: None,
            hive_fallback_model: None,
            hive_provider_limits: ProviderLimits::default(),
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
            hive_reasoning_effort: None,
            hive_max_context_tokens: None,
            hive_context_compression_tokens: None,
            hive_provider_configs: std::collections::BTreeMap::new(),
            hive_fallback_provider_configs: std::collections::BTreeMap::new(),
            unknown_fields: std::collections::BTreeMap::new(),
        }
    }
}

impl HiveSettings {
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

    /// Captures the currently active primary or fallback route settings as a
    /// `HiveProviderRouteSettings` snapshot.
    pub fn active_provider_config(&self, is_fallback: bool) -> HiveProviderRouteSettings {
        if is_fallback {
            HiveProviderRouteSettings {
                model: self.hive_fallback_model.clone(),
                limits: self.hive_fallback_provider_limits,
                daily_token_quota: self.hive_fallback_daily_token_quota,
                quota_reset_utc_midnight: self.hive_fallback_quota_reset_utc_midnight,
                reset_schedule: self.hive_fallback_reset_schedule,
                token_quota_configured: self.hive_fallback_token_quota_configured,
            }
        } else {
            HiveProviderRouteSettings {
                model: self.hive_model.clone(),
                limits: self.hive_provider_limits,
                daily_token_quota: self.hive_daily_token_quota,
                quota_reset_utc_midnight: self.hive_quota_reset_utc_midnight,
                reset_schedule: self.hive_reset_schedule,
                token_quota_configured: self.hive_token_quota_configured,
            }
        }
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
        let active = self.active_provider_config(is_fallback);
        if is_fallback {
            self.hive_fallback_provider_configs.insert(key, active);
        } else {
            self.hive_provider_configs.insert(key, active);
        }
    }

    /// Loads saved per-provider settings for `key` into the active primary or
    /// fallback fields, falling back to defaults when none are stored yet.
    pub fn apply_provider_config_to_active(&mut self, key: &str, is_fallback: bool) {
        let config = if is_fallback {
            self.hive_fallback_provider_configs
                .get(key)
                .cloned()
                .unwrap_or_default()
        } else {
            self.hive_provider_configs
                .get(key)
                .cloned()
                .unwrap_or_default()
        };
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
            map.insert(key, self.active_provider_config(is_fallback));
        }
        map
    }

    /// Validates persisted or freshly submitted settings.
    pub fn validate(&self) -> Result<(), HiveSettingsError> {
        if self.schema_version != HIVE_SETTINGS_SCHEMA_VERSION {
            return Err(HiveSettingsError::UnsupportedVersion(self.schema_version));
        }
        if self.max_subagents_per_worker > MAX_SUBAGENT_HARD_LIMIT {
            return Err(HiveSettingsError::PerWorkerAboveHardLimit {
                value: self.max_subagents_per_worker,
                limit: MAX_SUBAGENT_HARD_LIMIT,
            });
        }
        if self.max_parallel_subagents > MAX_PARALLEL_HARD_LIMIT {
            return Err(HiveSettingsError::ParallelAboveHardLimit {
                value: self.max_parallel_subagents,
                limit: MAX_PARALLEL_HARD_LIMIT,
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
        {
            return Err(HiveSettingsError::InvalidProviderLimit);
        }
        if !self.hive_reset_schedule.is_valid() || !self.hive_fallback_reset_schedule.is_valid() {
            return Err(HiveSettingsError::InvalidProviderLimit);
        }
        for entry in self
            .hive_provider_configs
            .values()
            .chain(self.hive_fallback_provider_configs.values())
        {
            if entry.daily_token_quota > 1_000_000_000_000 || !entry.reset_schedule.is_valid() {
                return Err(HiveSettingsError::InvalidProviderLimit);
            }
        }
        if let Some(eva_path) = self.eva_workspace_path() {
            validate_eva_workspace_path(eva_path)?;
        }
        for path in &self.watched_repositories {
            validate_project_directory(path)?;
        }
        if self.project_permissions.len() > MAX_HIVE_PROJECTS_HARD_LIMIT
            || self.project_permissions.keys().any(|path| {
                path.trim() != path
                    || path.len() > 4_096
                    || !std::path::Path::new(path).is_absolute()
            })
        {
            return Err(HiveSettingsError::InvalidEvaWorkspace(
                "project permission paths must be bounded absolute paths".into(),
            ));
        }
        if self.projects.len() > MAX_HIVE_PROJECTS_HARD_LIMIT {
            return Err(HiveSettingsError::InvalidEvaWorkspace(format!(
                "registered project count {} exceeds limit {MAX_HIVE_PROJECTS_HARD_LIMIT}",
                self.projects.len()
            )));
        }
        let mut seen_ids = std::collections::BTreeSet::new();
        for (idx, project) in self.projects.iter().enumerate() {
            let trimmed_id = project.project_id.trim();
            if trimmed_id.is_empty() || trimmed_id != project.project_id || trimmed_id.len() > 128 {
                return Err(HiveSettingsError::InvalidEvaWorkspace(
                    "project_id must be a bounded non-empty identifier".into(),
                ));
            }
            if !seen_ids.insert(trimmed_id) {
                return Err(HiveSettingsError::InvalidEvaWorkspace(format!(
                    "duplicate project_id: {trimmed_id}"
                )));
            }
            validate_project_directory(&project.path)?;
            if self.projects[..idx]
                .iter()
                .any(|other| paths_refer_to_same_repo(&other.path, &project.path))
            {
                return Err(HiveSettingsError::InvalidEvaWorkspace(format!(
                    "duplicate project path: {}",
                    project.path
                )));
            }
        }
        Ok(())
    }

    /// Returns the isolated Eva self-development repository path, if configured.
    pub fn eva_workspace_path(&self) -> Option<&str> {
        self.eva_workspace_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
    }

    /// Returns external watched repositories excluding `eva_workspace_path`.
    pub fn external_watched_repositories(&self) -> Vec<String> {
        let eva = self.eva_workspace_path();
        self.watched_repositories
            .iter()
            .filter(|repo| {
                let trimmed = repo.trim();
                !trimmed.is_empty()
                    && !eva.is_some_and(|eva_path| paths_refer_to_same_repo(trimmed, eva_path))
            })
            .cloned()
            .collect()
    }

    /// Returns all unique workspace paths scanned by the observation cycle (`eva_workspace_path`
    /// first when configured, followed by external `watched_repositories`).
    pub fn all_workspace_paths(&self) -> Vec<&str> {
        let mut all = Vec::new();
        if let Some(eva_path) = self.eva_workspace_path() {
            all.push(eva_path);
        }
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
            return Err(HiveSettingsError::InvalidEvaWorkspace(format!(
                "project already registered: {canonical}"
            )));
        }
        if self.projects.len() >= MAX_HIVE_PROJECTS_HARD_LIMIT {
            return Err(HiveSettingsError::InvalidEvaWorkspace(format!(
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
                HiveSettingsError::InvalidEvaWorkspace(format!("unknown project_id: {project_id}"))
            })?;
        if let Some(new_path) = path {
            validate_project_directory(new_path)?;
            let canonical = canonicalize_project_path(new_path);
            if self.projects.iter().enumerate().any(|(idx, existing)| {
                idx != target_idx && paths_refer_to_same_repo(&existing.path, &canonical)
            }) {
                return Err(HiveSettingsError::InvalidEvaWorkspace(format!(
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

    /// Removes a registered project world by `project_id`, returning it if found.
    pub fn remove_project(&mut self, project_id: &str) -> Option<HiveProject> {
        let idx = self
            .projects
            .iter()
            .position(|project| project.project_id == project_id.trim())?;
        let removed = self.projects.remove(idx);
        self.sync_legacy_fields_from_projects();
        Some(removed)
    }

    /// Keeps legacy `watched_repositories` and `project_permissions` fields in sync
    /// with `projects` so older readers observe consistent metadata.
    pub fn sync_legacy_fields_from_projects(&mut self) {
        let eva = self.eva_workspace_path().map(str::to_owned);
        self.watched_repositories = self
            .projects
            .iter()
            .filter(|project| {
                !eva.as_deref()
                    .is_some_and(|eva_path| paths_refer_to_same_repo(&project.path, eva_path))
            })
            .map(|project| project.path.clone())
            .collect();
        self.project_permissions = self
            .projects
            .iter()
            .map(|project| (project.path.clone(), project.permissions))
            .collect();
    }

    /// Idempotently migrates legacy `eva_workspace_path`, `watched_repositories`,
    /// and `project_permissions` entries into [`Self::projects`].
    pub fn migrate_legacy_projects(&mut self, source_schema_version: u32) {
        let eva_path = self.eva_workspace_path().map(str::to_owned);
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
            if is_eva_checkout && source_schema_version < HIVE_SETTINGS_SCHEMA_VERSION {
                perms.allow_self_tools = true;
                perms.allow_autonomous_pulse = proactive_enabled;
            } else if !is_eva_checkout && source_schema_version < HIVE_SETTINGS_SCHEMA_VERSION {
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
            });
        };

        if let Some(eva_path) = eva_path.as_deref() {
            add_if_missing(eva_path, true);
        }
        for repo in repos {
            add_if_missing(&repo, false);
        }
        self.schema_version = HIVE_SETTINGS_SCHEMA_VERSION;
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

    /// Returns the effective number of sub-agents kept in flight.
    ///
    /// `0` means "no separate parallel ceiling"; the effective worker ceiling
    /// is used instead. The result is always at least one so sequential work
    /// remains possible even for a one-slot ceiling.
    pub fn effective_parallel_limit(&self) -> u32 {
        let parallel = if self.max_parallel_subagents == 0 {
            self.effective_worker_ceiling()
        } else {
            self.max_parallel_subagents
        };
        parallel.max(1).min(self.effective_worker_ceiling())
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

    /// Parses and validates settings loaded from durable storage, keeping
    /// `eva_workspace_path` separate from `watched_repositories`, migrating
    /// legacy single-list records and v1/v2 `watched_repositories` +
    /// `eva_workspace_path` entries into `projects`.
    pub fn from_json(bytes: &[u8]) -> Result<Self, HiveSettingsError> {
        let mut value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|error| HiveSettingsError::Serialization(error.to_string()))?;
        let mut source_schema_version = HIVE_SETTINGS_SCHEMA_VERSION;
        if let Some(map) = value.as_object_mut() {
            let has_eva_key = map.contains_key("eva_workspace_path");
            if !has_eva_key {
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
            if source_schema_version > 0 && source_schema_version < HIVE_SETTINGS_SCHEMA_VERSION {
                map.insert(
                    "schema_version".to_owned(),
                    serde_json::json!(HIVE_SETTINGS_SCHEMA_VERSION),
                );
            }
        }
        let mut settings: Self = serde_json::from_value(value)
            .map_err(|error| HiveSettingsError::Serialization(error.to_string()))?;
        if let Some(eva_path) = settings.eva_workspace_path().map(str::to_owned) {
            settings
                .watched_repositories
                .retain(|repo| !paths_refer_to_same_repo(repo, &eva_path));
        }
        if source_schema_version < HIVE_SETTINGS_SCHEMA_VERSION {
            settings.migrate_legacy_projects(source_schema_version);
        }
        settings.validate()?;
        Ok(settings)
    }

    /// Schema document stored next to the snapshot for future migrations.
    pub fn schema_json() -> Vec<u8> {
        serde_json::json!({
            "schema_version": HIVE_SETTINGS_SCHEMA_VERSION,
            "fields": [
                {"name": "projects", "type": "list_of_registered_project_worlds", "default": []},
                {"name": "project_permissions", "type": "map_of_project_path_to_explicit_permissions", "default": {}},
                {"name": "max_subagents_per_worker", "type": "u32", "zero": "unbounded_up_to_total"},
                {"name": "max_parallel_subagents", "type": "u32", "zero": "unbounded_up_to_worker_ceiling"},
                {"name": "max_total_subagents_per_workflow", "type": "u32", "zero": "invalid"},
                {"name": "max_delegation_depth", "type": "u8", "default": DEFAULT_MAX_DELEGATION_DEPTH, "zero": "invalid"},
                {"name": "local_observation_interval_secs", "type": "u64", "default": DEFAULT_LOCAL_OBSERVATION_INTERVAL_SECS, "min": MIN_LOCAL_OBSERVATION_INTERVAL_SECS, "max": MAX_LOCAL_OBSERVATION_INTERVAL_SECS},
                {"name": "llm_dispatch_interval_secs", "type": "u64", "default": DEFAULT_LLM_DISPATCH_INTERVAL_SECS, "min": MIN_LLM_DISPATCH_INTERVAL_SECS, "max": MAX_LLM_DISPATCH_INTERVAL_SECS},
                {"name": "daily_budget_usd", "type": "f64", "zero": "no_background_task"},
                {"name": "eva_workspace_path", "type": "optional_existing_git_directory", "default": null},
                {"name": "watched_repositories", "type": "list_of_existing_project_directories", "default": []},
                {"name": "hive_provider_profile", "type": "optional_string", "default": null},
                {"name": "hive_model", "type": "optional_string", "default": null},
                {"name": "hive_fallback_provider_profile", "type": "optional_string", "default": null},
                {"name": "hive_fallback_model", "type": "optional_string", "default": null},
                {"name": "hive_provider_limits", "type": "provider_limits", "default": {"rpm": 0, "rph": 0, "rp4h": 0, "rpd": 0}},
                {"name": "hive_daily_token_quota", "type": "u64", "default": 0},
                {"name": "hive_quota_reset_utc_midnight", "type": "bool", "default": false},
                {"name": "hive_fallback_provider_limits", "type": "provider_limits", "default": {"rpm": 0, "rph": 0, "rp4h": 0, "rpd": 0}},
                {"name": "hive_fallback_daily_token_quota", "type": "u64", "default": 0},
                {"name": "hive_fallback_quota_reset_utc_midnight", "type": "bool", "default": false},
                {"name": "hive_token_quota_configured", "type": "bool", "default": false},
                {"name": "hive_fallback_token_quota_configured", "type": "bool", "default": false},
                {"name": "proactive_evolution_enabled", "type": "bool", "default": false}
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
    !a.is_empty() && a == b
}

/// Validates that an ordinary Hive project path is absolute and points to an existing directory.
pub fn validate_project_directory(path: &str) -> Result<(), HiveSettingsError> {
    let trimmed = path.trim();
    let candidate = std::path::Path::new(trimmed);
    if trimmed.is_empty() || !candidate.is_absolute() || !candidate.is_dir() {
        return Err(HiveSettingsError::InvalidEvaWorkspace(format!(
            "project directory must be an existing absolute directory: {trimmed}"
        )));
    }
    Ok(())
}

/// Validates that an Eva self-development workspace path is absolute, exists,
/// and points to a Git repository root.
pub fn validate_eva_workspace_path(path: &str) -> Result<(), HiveSettingsError> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(HiveSettingsError::InvalidEvaWorkspace(
            "path must not be empty".into(),
        ));
    }
    let candidate = std::path::Path::new(trimmed);
    if !candidate.is_absolute() {
        return Err(HiveSettingsError::InvalidEvaWorkspace(
            "path must be absolute".into(),
        ));
    }
    if !candidate.is_dir() {
        return Err(HiveSettingsError::InvalidEvaWorkspace(format!(
            "eva workspace directory does not exist: {trimmed}"
        )));
    }
    let git_check = std::process::Command::new("git")
        .args(["-C", trimmed, "rev-parse", "--show-toplevel"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    let Ok(git_output) = git_check else {
        return Err(HiveSettingsError::InvalidEvaWorkspace(format!(
            "directory is not a Git repository: {trimmed}"
        )));
    };
    if !git_output.status.success() {
        return Err(HiveSettingsError::InvalidEvaWorkspace(format!(
            "directory is not a Git repository: {trimmed}"
        )));
    }
    Ok(())
}

/// Invalid hive safety settings.
#[derive(Debug, Clone, PartialEq)]
pub enum HiveSettingsError {
    /// The configured isolated self-development checkout is invalid.
    InvalidEvaWorkspace(String),
    /// The persisted contract version is not supported.
    UnsupportedVersion(u32),
    /// The per-worker ceiling exceeds the hard implementation limit.
    PerWorkerAboveHardLimit {
        /// Submitted value.
        value: u32,
        /// Hard implementation limit.
        limit: u32,
    },
    /// The parallel ceiling exceeds the hard implementation limit.
    ParallelAboveHardLimit {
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
    /// The settings could not be serialized or parsed.
    Serialization(String),
}

impl std::fmt::Display for HiveSettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidEvaWorkspace(message) => write!(f, "invalid eva workspace: {message}"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported hive settings version: {version}")
            }
            Self::PerWorkerAboveHardLimit { value, limit } => {
                write!(f, "max_subagents_per_worker {value} exceeds {limit}")
            }
            Self::ParallelAboveHardLimit { value, limit } => {
                write!(f, "max_parallel_subagents {value} exceeds {limit}")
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
}
